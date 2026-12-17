# Synthetic market metadata

Hand-written in the shape of Hyperliquid's `perpDexs` and `meta` info
responses (field names from the info-endpoint docs). The values are
illustrative, not a copy of mainnet: the main dex lists only BTC, ETH and
SOL, so their asset ids are 0, 1 and 2 here, not mainnet's. `xyz` is a
made-up HIP-3 dex with a zero deployer address. Save your own with
`scripts/fetch_markets.sh`.
