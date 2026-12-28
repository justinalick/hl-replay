#!/bin/bash
# Node and hyperghost setup (as ubuntu).
set -e
cd ~; . ~/env.sh
curl -sSf https://sh.rustup.rs | sh -s -- -y -q --profile minimal
git clone -q https://github.com/justinalick/hyperghost ~/src && git -C ~/src checkout -q "$REV"
~/.cargo/bin/cargo install -q --locked --path ~/src --features server
sudo install -m 755 ~/.cargo/bin/hyperghost /usr/local/bin/hyperghost
mkdir -p ~/l4
# The published unit, with this box's user, paths and markets only.
sed -e 's/^User=hl$/User=ubuntu/' -e 's#/home/hl/#/home/ubuntu/#g' \
    -e 's/--market SOL=2 --market xyz:GOLD=4/--market BTC=5 --market ETH=4 --market SOL=2 --market xyz:GOLD=4/' \
    ~/src/deploy/hyperghost-serve.service | sudo tee /etc/systemd/system/hyperghost-serve.service >/dev/null
sudo systemctl daemon-reload
# The published crontab lines, but keeping 4 hours: every stream of every coin is written.
cat > ~/cron <<'C'
15 * * * * find /home/ubuntu/hl/data/node_*_by_block/hourly -type f ! -name '*.gz' -mmin +90 -exec nice gzip -1 {} \;
45 * * * * find /home/ubuntu/hl/data/node_*_by_block/hourly -type f -mmin +240 -delete
*/20 * * * * find /home/ubuntu/hl/data/periodic_abci_states /home/ubuntu/hl/data/replica_cmds -type f -mmin +120 -delete 2>/dev/null
C
crontab ~/cron
echo '{"chain": "Mainnet"}' > ~/visor.json
curl -sf https://binaries.hyperliquid.xyz/Mainnet/hl-visor > ~/hl-visor && chmod a+x ~/hl-visor
curl -sf https://raw.githubusercontent.com/hyperliquid-dex/node/main/pub_key.asc > pub_key.asc
gpg -q --import pub_key.asc
curl -sf https://binaries.hyperliquid.xyz/Mainnet/hl-visor.asc > hl-visor.asc
gpg --verify hl-visor.asc hl-visor 2>&1 | grep -q 'Good signature'
cat > ~/run.tmp <<'R'
#!/bin/bash
exec ~/hl-visor run-non-validator --write-raw-book-diffs --write-fills --write-order-statuses --batch-by-block --serve-info >> ~/node.log 2>&1
R
chmod +x ~/run.tmp; touch ~/node.log; mv ~/run.tmp ~/run.sh
~/restart.sh
