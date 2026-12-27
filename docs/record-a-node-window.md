# Record a short node window

**Try the free data first.** [July 2026](data.md#an-hour-of-july-2026) has ten perps with priority fees and downloads in one call, no account. You need your own recording for any other date, for a HIP-3 market, or for a book checked against the exchange's own checkpoints. It costs about $10 for a few hours, and only the time limit in step 1 caps the bill. The trip: rent a server for a few hours, run a Hyperliquid non-validator node, keep its files, shut the server down. This page is the whole trip.

**What was and was not checked.** The hyperghost commands below (`check`, `extract`, the replay) run in CI on the bundled fixtures. The node commands are those of the node's own README ([hyperliquid-dex/node](https://github.com/hyperliquid-dex/node), read 2026-12-24). The setup, the peer file, the run command, the file layout and the checkpoint command were run on a rented server on 2026-12-24 for a two-hour recording, and the notes below say where that run differed from the README. Checking and extracting that recording with the commands in steps 4 and 5 is not reported here yet. Prices are rough and change: check them before you rent. If the node's README disagrees with this page, the README wins.

## 1. Rent

| What | Why |
|---|---|
| 16 vCPU, 128 GB RAM, 500 GB SSD | The node README's minimum for a non-validator |
| Ubuntu 24.04 | "Only Ubuntu 24.04 is supported" (node README) |
| Ports 4001 and 4002 open to the public | Gossip. Without them the node is deprioritized by its peers |
| Tokyo, if you care about timing | The README recommends it for the lowest latency. For a replay any region works |

A server of that size costs about $1 an hour on demand at the large clouds (an AWS `r6i.4xlarge` lists at $1.01 in US East, more in Tokyo), and about a third of that on spot or preemptible pricing. A spot server can be taken away at any moment: one of ours was reclaimed 8 minutes after launch (2026-12-24). Copy each finished hour file and each checkpoint off the server as soon as it is complete (to object storage, every ten minutes or so), and a reclaimed server costs you only the hour in progress. Add a few cents an hour for the disk, the provider's egress price for what the node itself uploads to its peers (about 20 GB an hour on that run, which cost more than twice the server once the free allowance was used), and the provider's egress price for whatever you download at the end (see step 5: extract first, so that it is megabytes).

Budget **4 to 6 hours** for a 2-hour window: the node must sync before it writes anything useful. One of this project's sessions cost about $2.60 in total and took 50 minutes to sync because peers were full ([notes](https://github.com/justinalick/hyperghost/blob/main/docs/reviews/m25-decision.md)); other operators report nodes stuck for days ([node #179](https://github.com/hyperliquid-dex/node/issues/179)). Set a hard time limit before you start (for example `sudo shutdown -h +360`, and a billing alert), so that a stuck node cannot run up a bill. On AWS, also launch with `--instance-initiated-shutdown-behavior terminate`: by default a shut-down server is only stopped, and its disk keeps costing money.

## 2. Run the node

On the server, as a normal user:

```text
echo '{"chain": "Mainnet"}' > ~/visor.json
curl https://binaries.hyperliquid.xyz/Mainnet/hl-visor > ~/hl-visor && chmod a+x ~/hl-visor
# Verify the binary before you run it: the node README gives the public key and the two gpg commands
# (gpg --import pub_key.asc; gpg --verify hl-visor.asc hl-visor).

# Required on Mainnet: at least one peer in ~/override_gossip_config.json, or the node never syncs.
# List peers that were recently available:
curl -X POST --header "Content-Type: application/json" --data '{ "type": "gossipRootIps" }' https://api.hyperliquid.xyz/info
# and write one or more of them (the README also lists root peers run by validators):
echo '{ "root_node_ips": [{"Ip": "1.2.3.4"}, {"Ip": "5.6.7.8"}], "try_new_peers": true, "chain": "Mainnet", "reserved_peer_ips": [] }' > ~/override_gossip_config.json

~/hl-visor run-non-validator --write-raw-book-diffs --write-fills --write-order-statuses --batch-by-block
```

Run it under `tmux`, `screen` or a systemd unit so it survives your SSH session. Put the command in a small script (`exec ~/hl-visor run-non-validator ...`) and start that: on our run the visor would not start when the command line of the shell above it contained the visor's own name, as `tmux new -d 'hl-visor ...'` does. The four flags are what hyperghost reads: one line per block of book diffs, fills and order statuses. Add `--serve-info` if you want checkpoints on demand (step 3, second way).

The node is live when its log shows `applied block <height>` lines at the chain's pace. It may never reach the chain's newest block: on two of our runs (2026-12-17 and 2026-12-24) the node held steady 70 to 75 seconds behind. That changes nothing in the files, which hold the same blocks written later, so start counting once the lag is steady and do not wait for it to reach zero. From then on it writes one file per stream per hour:

```text
~/hl/data/node_raw_book_diffs_by_block/hourly/{date}/{hour}
~/hl/data/node_fills_by_block/hourly/{date}/{hour}
~/hl/data/node_order_statuses_by_block/hourly/{date}/{hour}
```

`{date}` is `20261224` and `{hour}` has no leading zero (`hourly/20261224/8`).

The peer file is not optional: the node README says "To run a non-validator on Mainnet, there must be at least one IP address in `~/override_gossip_config.json`". The addresses above are placeholders. The shape shown is the one that worked on our 2026-12-24 run: every root peer from the README plus those the `gossipRootIps` request returned, `try_new_peers` true and an empty `reserved_peer_ips`. On that run the first start produced no blocks for seven minutes; a restart with a freshly fetched peer list did, six minutes later. A restart makes the node write some blocks a second time (about 8,770 repeated lines in one hour file for us), which `hyperghost check` reports and the directory loader reads through (step 4).

Watch the disk. The README says the network writes about 100 GB of logs a day; these three streams for a few hours are a small part of that, but a 500 GB disk fills within days.

## 3. Make checkpoints

A replay starts from one full book (an L4 checkpoint) and is checked against every later one. You need **at least two**, and the window you can replay is the blocks between the first and the last. The node saves its state every 10,000 blocks (about 12 minutes), so record for at least half an hour after it goes live. The first saved state after a start can fall between those heights (ours came at 1269265000, then 1269270000, then 1269280000), so list the directory and use the heights that are there.

```text
mkdir -p ~/l4_checkpoints
ls ~/hl/data/periodic_abci_states/*/            # {height}.rmp, one per 10,000 blocks
./hl-node --chain Mainnet compute-l4-snapshots \
    ~/hl/data/periodic_abci_states/20261216/1260150000.rmp ~/l4_checkpoints/1260150000.json
```

Repeat for each saved state in your window, and name each output by its height: the file does not record its own block. `hl-node` is downloaded by `hl-visor`; on our 2026-12-24 run it sat at `~/hl-node`, beside the visor; `find ~ -name hl-node` if it is elsewhere. Wait until a state file is about a minute old before you read it, so that the node has finished writing it. The second way (an info-server `fileSnapshot` at the current height) and the naming rules are in [Making checkpoints](usage.md#making-checkpoints).

## 4. Check the result

Still on the server (`pip install hyperghost` needs Python 3.9 or later, no Rust):

```text
hyperghost check ~/hl/data --checkpoints ~/l4_checkpoints
```

It lists the block windows that are safe to replay, and every gap or repeated block: node writers lose and repeat blocks without logging an error ([check.md](check.md)). A window is good when it lies between two checkpoints and the report shows no problem inside it. If there is none, keep recording until one more saved state appears, or pick the clean part.

Then replay it. Every checkpoint must match the rebuilt book exactly, order by order and in queue order, or the load fails:

```python
import hyperghost
r = hyperghost.NodeReplay.from_node_dir("~/hl/data", "~/l4_checkpoints", "SOL", 2)   # 2 = SOL's szDecimals
# Up to 0.10.1 a leading ~ is not expanded here: pass os.path.expanduser("~/hl/data") and so on.
print(r.report)   # blocks, events, checkpoints_checked, ...
```

`szDecimals` comes from the exchange's `meta` request; the usage guide's [Install](usage.md#install) section has the requests. `checkpoints_checked` of 1 or more with no error is the pass.

## 5. Keep the window, drop the server

Raw files hold every coin. Cut out the coins and blocks you want; `extract` replays the result against the checkpoints before it reports success ([extract.md](extract.md)):

```text
hyperghost extract ~/hl/data --checkpoints ~/l4_checkpoints \
    --market BTC --market SOL --from 1260150001 --to 1260190000 --out ~/archive/window
```

On the bundled fixture, 12 minutes of one coin shrink from 41.4 MB of lines to 2.9 MB. Copy `~/archive/window` to your own machine (`scp -r`, `rsync`), replay it there with `hyperghost.NodeReplay.from_archive(path, "SOL")`, and only then delete the server **and its disk**: a stopped server's disk keeps billing.

## What you now have, and what you must not do with it

- A verified window of current-rules L4 data with order statuses, in the node's own format: everything in the [usage guide](usage.md) works on it.
- **The files carry real trader addresses.** Treat them as private. If you want to share a window, read [Build and share an archive](build-an-archive.md) first: it pseudonymizes, and the [privacy note](dataset.md#privacy) explains why that is still not anonymous.
- Nothing from before the node went live. A node records from the moment it syncs; history has to come from someone who recorded it.
