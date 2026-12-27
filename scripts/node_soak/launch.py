#!/usr/bin/env python3
"""One on-demand AWS server for the 24-hour run on a real node, and its removal.

  launch.py --profile P --bucket B --rev SHA --restart restart.sh plan|launch|status|teardown

`plan` changes nothing. `launch` costs money: about $75 to $100, mostly what
the node uploads to its peers. The server deletes itself and its disk when it
shuts down, which it does after 28 hours at the latest. The logs, the metrics
and the comparisons go to the bucket, which must exist. So do the node's log and
its lines for the blocks around a stop, which have trader addresses: keep the
bucket private. The rest of the node's data never leaves the server.

restart.sh is yours: it starts the node, or stops and starts it again, by
running ~/run.sh, with the peers you trust (docs/record-a-node-window.md).
Needs boto3.
"""
import argparse, base64, gzip, json, pathlib, sys, time
import boto3
from botocore.exceptions import ClientError

p = argparse.ArgumentParser()
p.add_argument("--profile", required=True); p.add_argument("--bucket", required=True)
p.add_argument("--rev", required=True); p.add_argument("--restart", required=True)
p.add_argument("--prefix", default="soak-24h", help="folder in the bucket; a new one keeps an earlier run's results")
p.add_argument("--tag", default="hyperghost-soak"); p.add_argument("--type", default="r6a.4xlarge")
p.add_argument("--az", default="ap-northeast-1a"); p.add_argument("--ami", default="ami-007f48aa12f9dbe17")
p.add_argument("--boundary", help="permissions boundary policy for the role, if your account needs one"); p.add_argument("--role-prefix", default="")
p.add_argument("--label", action="append", default=[], help="KEY=VALUE tag for everything created; repeat it")
p.add_argument("action", choices=["plan", "launch", "status", "teardown"])
a = p.parse_args()
s = boto3.Session(profile_name=a.profile, region_name="ap-northeast-1")
ec2, iam, s3 = s.client("ec2"), s.client("iam"), s.client("s3")
here, role, prefix = pathlib.Path(__file__).parent, a.role_prefix + a.tag, a.prefix
tags = [{"Key": "Name", "Value": a.tag}] + [dict(zip(("Key", "Value"), x.split("=", 1))) for x in a.label]
mine = [{"Name": "tag:Name", "Values": [a.tag]}]


def boxes():
    r = ec2.describe_instances(Filters=mine + [{"Name": "instance-state-name", "Values": ["pending", "running", "stopping", "stopped", "shutting-down"]}])
    return [i for x in r["Reservations"] for i in x["Instances"]]


def user_data():
    files = {"setup.sh": here / "setup.sh", "agent.sh": here / "agent.sh", "restart.sh": pathlib.Path(a.restart)}
    lines = [f"echo {base64.b64encode(gzip.compress(f.read_bytes(), 9)).decode()} | base64 -d | gunzip > $U/{n}" for n, f in files.items()]
    b = (here / "boot.sh").read_text()
    for k, v in {"__BUCKET__": a.bucket, "__PREFIX__": prefix, "__REV__": a.rev, "__FILES__": "\n".join(lines)}.items():
        assert b.count(k) == 1, k
        b = b.replace(k, v)
    assert len(b) < 16000, f"user-data is {len(b)} bytes"
    return b


def gone(f, **k):
    try: f(**k); print("deleted", next(iter(k.values())))
    except ClientError as e:
        c = e.response["Error"]["Code"]
        print("-", next(iter(k.values())), c)
        return c in ("NoSuchEntity", "InvalidGroup.NotFound")
    return True


ud = user_data()
if a.action == "plan":
    print(f"{a.type} on demand, {a.az}, {a.ami}, 600 GB gp3 deleted with it, user-data {len(ud)} bytes, role {role}, s3 prefix {prefix}/")
    print("already there:", [i["InstanceId"] for i in boxes()])
    try:
        ec2.run_instances(DryRun=True, ImageId=a.ami, InstanceType=a.type, MinCount=1, MaxCount=1, UserData=ud,
            Placement={"AvailabilityZone": a.az}, InstanceInitiatedShutdownBehavior="terminate",
            BlockDeviceMappings=[{"DeviceName": "/dev/sda1", "Ebs": {"VolumeSize": 600, "VolumeType": "gp3", "DeleteOnTermination": True}}])
    except ClientError as e:
        print("dry run:", e.response["Error"]["Code"])  # DryRunOperation = it would have been allowed
elif a.action == "launch":
    if boxes(): sys.exit("a server with this tag already exists")
    trust = {"Version": "2012-10-17", "Statement": [{"Effect": "Allow", "Principal": {"Service": "ec2.amazonaws.com"}, "Action": "sts:AssumeRole"}]}
    acct = s.client("sts").get_caller_identity()["Account"]
    bound = {"PermissionsBoundary": f"arn:aws:iam::{acct}:policy/{a.boundary}"} if a.boundary else {}
    iam.create_role(RoleName=role, AssumeRolePolicyDocument=json.dumps(trust), Tags=tags, **bound)
    iam.put_role_policy(RoleName=role, PolicyName="write-results", PolicyDocument=json.dumps({"Version": "2012-10-17", "Statement": [
        {"Effect": "Allow", "Action": "s3:PutObject", "Resource": f"arn:aws:s3:::{a.bucket}/{prefix}/*"}]}))
    iam.create_instance_profile(InstanceProfileName=role, Tags=tags)
    iam.add_role_to_instance_profile(InstanceProfileName=role, RoleName=role)
    vpc = ec2.describe_vpcs(Filters=[{"Name": "is-default", "Values": ["true"]}])["Vpcs"][0]["VpcId"]
    sg = ec2.create_security_group(GroupName=a.tag, Description="node gossip in, nothing else", VpcId=vpc,
        TagSpecifications=[{"ResourceType": "security-group", "Tags": tags}])["GroupId"]
    ec2.authorize_security_group_ingress(GroupId=sg, IpPermissions=[{"IpProtocol": "tcp", "FromPort": 4001, "ToPort": 4002, "IpRanges": [{"CidrIp": "0.0.0.0/0"}]}])
    time.sleep(12)  # the instance profile takes a moment to be visible to EC2
    i = ec2.run_instances(ImageId=a.ami, InstanceType=a.type, MinCount=1, MaxCount=1, UserData=ud, SecurityGroupIds=[sg],
        Placement={"AvailabilityZone": a.az}, IamInstanceProfile={"Name": role}, InstanceInitiatedShutdownBehavior="terminate",
        MetadataOptions={"HttpTokens": "required"},
        BlockDeviceMappings=[{"DeviceName": "/dev/sda1", "Ebs": {"VolumeSize": 600, "VolumeType": "gp3", "DeleteOnTermination": True}}],
        TagSpecifications=[{"ResourceType": t, "Tags": tags} for t in ("instance", "volume", "network-interface")])["Instances"][0]
    print("launched", i["InstanceId"], i["LaunchTime"])
elif a.action == "status":
    for i in boxes(): print(i["InstanceId"], i["InstanceType"], i["State"]["Name"], i.get("InstanceLifecycle", "on-demand"), i["LaunchTime"])
    for o in s3.list_objects_v2(Bucket=a.bucket, Prefix=prefix + "/").get("Contents", []): print(o["Key"], o["Size"], o["LastModified"])
else:
    ids = [i["InstanceId"] for i in boxes()]
    if ids:
        ec2.terminate_instances(InstanceIds=ids); ec2.get_waiter("instance_terminated").wait(InstanceIds=ids); print("terminated", ids)
    gone(iam.remove_role_from_instance_profile, InstanceProfileName=role, RoleName=role)
    gone(iam.delete_instance_profile, InstanceProfileName=role)
    gone(iam.delete_role_policy, RoleName=role, PolicyName="write-results")
    gone(iam.delete_role, RoleName=role)
    gone(ec2.delete_security_group, GroupName=a.tag)
    left = ec2.describe_volumes(Filters=mine)["Volumes"]
    print("disks left:", [v["VolumeId"] for v in left])
