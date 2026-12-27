#!/usr/bin/env bash
# Save Hyperliquid's market metadata for hyperghost's Markets::from_info_dir:
# perpDexs.json, meta.json (main dex) and meta_<dex>.json for each HIP-3 dex.
# Usage: scripts/fetch_markets.sh OUT_DIR [INFO_URL]
# INFO_URL defaults to the public API (testnet: https://api.hyperliquid-testnet.xyz/info).
set -euo pipefail
out=${1:?usage: fetch_markets.sh OUT_DIR [INFO_URL]}
url=${2:-https://api.hyperliquid.xyz/info}
mkdir -p "$out"
post() { curl -sSf -X POST "$url" -H 'Content-Type: application/json' -d "$1"; }
post '{"type":"perpDexs"}' > "$out/perpDexs.json"
post '{"type":"meta"}' > "$out/meta.json"
python3 -c 'import json,sys; [print(d["name"]) for d in json.load(open(sys.argv[1]))[1:] if d]' \
  "$out/perpDexs.json" | while read -r dex; do
  post "{\"type\":\"meta\",\"dex\":\"$dex\"}" > "$out/meta_$dex.json"
done
echo "saved $(ls "$out" | wc -l) files to $out"
