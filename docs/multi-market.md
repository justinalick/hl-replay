# Several markets and HIP-3 in one replay

Hyperliquid's node writes every coin, HIP-3 markets included, into the same
hourly files. hyperghost can replay any set of them together.

## Why one book per market

Order ids are "not reliably unique across coins"
([Dwellir raw book diffs spec](https://www.dwellir.com/docs/hyperliquid/stream_raw_book_diffs)).
A book keyed by oid alone would merge two coins' orders. So
`multi::MultiReplay` holds one `Replay`, with its own `Book`, per market, and
looks an order up by `(coin, oid)`. Each coin's book is matched on its own,
so replaying them together gives every book exactly the states a one-coin
replay gives. `MultiReplay` only adds the order: lowest block height first,
then block time, then the order you listed the markets in. If any market
lacks heights (as Oxford does), all markets use block time and then the
order you listed them in from the first missing height onward. Align the
recordings and their starting books before comparing prices. The step is
allocation-free (`tests/alloc.rs` replays three books with the same oids).

## Market rules come from Hyperliquid, not from constants

Save the metadata once:

```sh
scripts/fetch_markets.sh markets/        # perpDexs.json, meta.json, meta_<dex>.json
```

Then:

```rust
use hyperghost::market::Markets;

let markets = Markets::from_info_dir("markets")?;
let chosen = markets.select(&["BTC", "xyz:TSLA"])?; // unknown names are refused
```

What is read, per market:

| Field | Source | Used for |
|-|-|-|
| `szDecimals` | `meta` universe | lot size, and price decimals `6 - szDecimals` |
| `maxLeverage`, `marginMode`, `isDelisted` | `meta` universe | reported, not simulated |
| `growthMode` | `meta` universe (HIP-3) | cuts the normal fee, or rebate, by 90% |
| `deployerFeeScale` | `meta` universe (HIP-3; older responses had one per dex in `perpDexs`, used as a fallback) | the HIP-3 deployer's fee share |
| asset id | position in `perpDexs` and `meta` | `100000 + 10000 * dex_index + index_in_meta` for HIP-3 ([asset ids](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/asset-ids)) |

Two rules are protocol constants, the same for every perp, and are not in the
metadata: at most 5 significant figures in a fractional price, and a minimum
order value of 10 (in the dex's collateral). `Market::check_order` applies
both.

`Market::perp(coin, sz_decimals)` builds a market without metadata, for data
that has none (the Oxford coins). It sets no deployer fee.

## Fees on HIP-3 markets

`Market::fees(base)` takes your normal maker and taker rates and returns what
you pay on that market and the deployer's part of it, by the rule in
Hyperliquid's [HIP-3 deployer actions](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/hip-3-deployer-actions)
page (`SetDeployerFees`) and the formula on its
[fees](https://hyperliquid.gitbook.io/hyperliquid-docs/trading/fees) page.
Growth mode first makes `x` a tenth, a fee and a rebate alike. Then for a fee
`x > 0` and scale `s`: with `s <= 1` you pay `x + s*x`, of which `s*x` goes to
the deployer; with `s > 1` you pay `2*s*x`, half to the deployer. A rebate is
split, not increased. The unit tests check every row of Hyperliquid's table
and its formula for what a user pays.

`Pnl::of_fills_on(fills, side_of, base, &market)` includes the deployer's
share in `fees` and reports it alone in `deployer_fees`.

Assumptions, stated because the docs don't settle them: a growth-mode rebate
is split between the protocol and the deployer as any other rebate is;
collateral is not "aligned" (the docs say no aligned quote asset exists on
mainnet).

## Reading the node files

`node::NodeReader::many(&[(coin, scale), ...]).read_many(diffs, fills)` reads
every chosen coin in one pass over the all-coin files. Reconcile each coin
against its own checkpoints with `node::verified_replay`, then hand the
replays to `MultiReplay::new`. `tests/multi_market.rs` does this on synthetic
files in which oids 1, 2 and 5 rest in both SOL and a HIP-3 market, and
`tests/hip3_fixture.rs` on real data: 10,000 blocks of `xyz:GOLD` from our own
node (`tests/fixtures/node_hip3`, pseudonymized) rebuild the node's next
checkpoint exactly, and replayed together with the SOL node fixture each
market's per-block digest equals its digest alone.

## Still can't do

- Rest hypothetical orders on several markets in one simulation. A strategy can
  quote one market and hedge with taker orders on another
  ([outside-prices.md](outside-prices.md)); quoting on both needs one run per
  market.
- Model cross-market effects: margin shared across coins, liquidations, open
  interest caps.

## Python

```python
import hyperghost

m = hyperghost.Markets("markets/")          # saved by scripts/fetch_markets.sh
m.get("xyz:TSLA")                          # sz_decimals, asset, dex, fee scale...
f = m.fees("xyz:TSLA", maker=0.00015, taker=0.00045)
# Load each coin with NodeReplay(coin=..., sz_decimals=m.get(coin)["sz_decimals"]),
# and pass f["maker"], f["taker"] to simulate(maker_fee=..., taker_fee=...).
```
