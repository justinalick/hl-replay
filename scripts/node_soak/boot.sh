#!/bin/bash
# EC2 user-data (root). The box terminates itself: shutdown behaviour is "terminate".
shutdown -h +1680
# The timer does not survive a reboot, so a rebooted server ends at once.
printf '#!/bin/sh\nshutdown -h now\n' > /var/lib/cloud/scripts/per-boot/end.sh; chmod +x /var/lib/cloud/scripts/per-boot/end.sh
exec > >(tee -a /var/log/soak-boot.log) 2>&1
export DEBIAN_FRONTEND=noninteractive
U=/home/ubuntu
{ echo "BUCKET=__BUCKET__"; echo "PREFIX=__PREFIX__"; echo "REV=__REV__"; echo "BOOT=$(date +%s)"; } > $U/env.sh
systemctl disable --now apt-daily.timer apt-daily-upgrade.timer unattended-upgrades # they restart services
for n in 1 2 3 4 5; do
  apt-get -qq -o DPkg::Lock::Timeout=300 update && apt-get -qq -o DPkg::Lock::Timeout=300 install -y zstd jq tmux unzip git build-essential python3 >/dev/null && break; sleep 20
done
snap install aws-cli --classic || { curl -sf https://awscli.amazonaws.com/awscli-exe-linux-x86_64.zip -o /tmp/a.zip && unzip -q /tmp/a.zip -d /tmp && /tmp/aws/install; }
__FILES__
chmod +x $U/*.sh; touch $U/agent.log; chown -R ubuntu:ubuntu $U
systemd-run --unit=soakagent --uid=ubuntu --gid=ubuntu -p KillMode=process -p Restart=always -p RestartSec=30 \
  -p WorkingDirectory=$U -p StandardOutput=append:$U/agent.log -p StandardError=append:$U/agent.log /bin/bash $U/agent.sh
