#!/bin/bash
# Node watchdog, start of the measured 24 hours, 10-minute copies to S3,
# cost guard, end. Once `serve` has started this never touches it.
export PATH=/snap/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin AWS_DEFAULT_REGION=ap-northeast-1 TERM=xterm
cd ~ || exit 1
. ~/env.sh
DEST=s3://$BUCKET/$PREFIX; D=~/hl/data; ST=~/state; mkdir -p $ST ~/out ~/keep
SYNC_MIN=180       # give up if the node is not in sync by then
RUN_SECS=86400     # the measured run
HARD_MIN=1640      # 27 h 20 min after boot, before the shutdown timer
EGRESS_CAP_GB=525  # with 28 h of server: under $100 even if all of it is internet traffic
log(){ echo "$(date -u +%FT%TZ) $*"; }
get(){ cat $ST/$1 2>/dev/null; }
num(){ local v; v=$(get $1); echo "${v:-0}"; }
put(){ echo "$2" > $ST/$1; }
IFACE=$(ip route show default | awk '{print $5; exit}')

save(){ zstd -q -f "$1" -o "$1.zst" && timeout 120 aws s3 cp "$1.zst" "$DEST/keep/$(basename "$1").zst" --only-show-errors; rm -f "$1" "$1.zst"; }

why(){ # what the node and the server were doing before a restart
  local f; f=~/keep/node-$(date -u +%H%M%S).txt
  { uptime; free -m; ss -tn | grep -c ':400[12]'; ps aux --sort=-%cpu | head -n 8 | cut -c1-160; sudo dmesg | tail -n 30; tail -c 5000000 ~/node.log; } > "$f" 2>&1
  save "$f"
}

stops(){ # the raw lines around each block that stopped serving, once
  local b s f k
  for b in $(sudo journalctl -u hyperghost-serve --no-pager -o cat | grep STOPPED | grep -oE 'block [0-9]+:' | grep -oE '[0-9]+' | sort -u); do
    grep -qx "$b" $ST/stops 2>/dev/null && continue
    echo "$b" >> $ST/stops; log "saving blocks around $b"
    for s in raw_book_diffs fills order_statuses; do
      f=~/keep/$b.$s
      for k in $(find $D/node_${s}_by_block/hourly -type f ! -name '*.gz' -mmin -90); do
        nice grep -aE "\"block_number\":($((b-1))|$b|$((b+1)))," "$k"
      done > "$f"
      save "$f"
    done
  done
}

node_restart(){ log "node restart: $1"; why; ~/restart.sh >> ~/restart.log 2>&1; put last_restart $(date +%s); put restarts $(( $(num restarts) + 1 )); }

probe(){ # "block lag_seconds" from the newest raw-diffs hour file
  local f l bt bn
  f=$(ls -t $D/node_raw_book_diffs_by_block/hourly/*/* 2>/dev/null | grep -v gz | head -1); [ -n "$f" ] || return 1
  l=$(tail -n1 "$f" 2>/dev/null | head -c 3000)
  bt=$(grep -oE '"block_time":"[^"]*"' <<<"$l" | head -1 | cut -d'"' -f4)
  bn=$(grep -oE '"block_number":[0-9]+' <<<"$l" | head -1 | cut -d: -f2)
  [ -n "$bn" ] && [ -n "$bt" ] || return 1
  echo "$bn $(( $(date +%s) - $(date -u -d "$bt" +%s) ))"
}

copy(){
  journalctl -u hyperghost-serve --no-pager -o short-iso > ~/out/serve.log 2>/dev/null || sudo journalctl -u hyperghost-serve --no-pager -o short-iso > ~/out/serve.log
  systemctl show hyperghost-serve -p NRestarts,ActiveState,MemoryPeak > ~/out/unit.txt
  cp ~/agent.log ~/out/agent.log
  tail -c 20000000 ~/node.log > ~/out/node.log
  jq -n --arg now "$(date -u +%FT%TZ)" --arg block "$BN" --arg lag_s "$LAG" --arg started "$(get started)" --arg tx_gb "$tx" \
    --arg node_restarts "$(num restarts)" --arg disk "$(df -h / | awk 'NR==2{print $3"/"$2}')" --arg end "$(get end)" '$ARGS.named' > ~/out/status.json
  for f in ~/out/*; do zstd -q -f "$f" -o /tmp/up.zst && aws s3 cp /tmp/up.zst "$DEST/$(basename "$f").zst" --only-show-errors; done
}

finish(){ log "end: $1"; put end "$1"; copy; flock -w 300 $ST/lock true; sudo shutdown -h now; sleep 900; }

log "agent start"; i=0
while true; do
  now=$(date +%s); up=$(( (now - BOOT) / 60 )); i=$((i+1))
  tx=$(( $(cat /sys/class/net/$IFACE/statistics/tx_bytes) / 1000000000 ))
  if [ ! -s ~/run.sh ]; then
    log setup; rm -rf ~/src; ~/setup.sh > ~/setup.log 2>&1; log "setup rc=$?"; cp ~/setup.log ~/out/
    put last_restart $(date +%s); put prog_at $(date +%s)
  fi
  echo "$(date -u +%FT%TZ) $(cut -d' ' -f1-3 /proc/loadavg) $(awk '/MemAvailable/{print $2}' /proc/meminfo) $(ss -tn | grep -c ':400[12]')" >> ~/out/sys.log
  [ -n "$(get started)" ] && { flock -n 9 && stops; } 9> $ST/lock &
  BN=; LAG=; p=$(probe) && read -r BN LAG <<<"$p"
  # A node catching up reports blocks in its log before it writes any out.
  at="$BN $(tail -c 300000 ~/node.log 2>/dev/null | grep -a 'applied block' | tail -n 1 | cksum)"
  [ "$at" = "$(get prog)" ] || { put prog "$at"; put prog_at $now; }
  since_r=$(( now - $(num last_restart) )); since_p=$(( now - $(num prog_at) ))
  if [ -z "$BN" ] && [ $since_r -ge 420 ] && tail -n 300 ~/node.log | grep -aq 'could not read abci state' \
    && ! grep -aqE 'saved initial local abci state|initializing with local abci_state' ~/node.log; then
    node_restart "no state from its peers after ${since_r}s"
  elif [ $since_p -ge 480 ] && [ $since_r -ge 1200 ]; then node_restart "no progress for ${since_p}s"; fi
  if [ -z "$(get started)" ] && [ -n "$LAG" ] && [ "$LAG" -lt 110 ]; then
    n=$(( $(num steady) + 1 )); put steady $n
    if [ $n -ge 10 ]; then # ten minutes near the tip
      sudo systemctl enable --now hyperghost-serve; put started $now; log "serve started at block $BN, lag ${LAG}s"
      nohup sh -c 'while :; do python3 ~/src/scripts/live_watch.py --coin BTC --coin ETH --coin SOL --coin xyz:GOLD --out ~/out/watch.jsonl; sleep 5; done' >> ~/watch.err 2>&1 &
    fi
  elif [ -z "$(get started)" ]; then put steady 0; fi
  [ -z "$(get started)" ] && [ $up -ge $SYNC_MIN ] && finish "not in sync after $SYNC_MIN min"
  [ -n "$(get started)" ] && [ $(( now - $(get started) )) -ge $RUN_SECS ] && finish "24 hours done"
  [ $tx -ge $EGRESS_CAP_GB ] && finish "traffic cap, $tx GB"
  [ $up -ge $HARD_MIN ] && finish "time limit"
  [ $((i % 10)) -eq 0 ] && copy
  sleep 60
done
