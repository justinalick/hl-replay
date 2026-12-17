# Synthetic market metadata

Hand-written in the shape of Hyperliquid's `perpDexs` and `meta` info
responses (field names from the info-endpoint docs). The values are
illustrative, not a copy of mainnet: the main dex lists only BTC, ETH and
SOL, so their asset ids are 0, 1 and 2 here, not mainnet's. `xyz` stands in
for the HIP-3 dex of that name, with a zero deployer address and only three
assets; `xyz:GOLD`'s `szDecimals` of 4 is mainnet's (it matches
`tests/fixtures/node_hip3`). Save your own with
`scripts/fetch_markets.sh`.
