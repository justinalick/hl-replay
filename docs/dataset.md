# 2026 data

**hyperghost distributes no 2026 node dataset, and none is planned.** It fetches one that someone else published.

What you can use:

- **July 2026, no node:** D. Zhai's open dataset, ten perps, with priority fees: `hyperghost.data.fetch_july_2026` ([how, and what it lacks](data.md#an-hour-of-july-2026)).
- **December 2025, no node:** the public Oxford L4 dataset, fetched with `hyperghost.data.fetch_oxford` ([data sources](data.md)). It predates priority fees.
- **Two 12-minute samples from December 2026,** bundled with the package: SOL and the HIP-3 market xyz:GOLD (`hyperghost.node_fixture_paths()`).
- **Anything else: your own node.** That is the only source for other dates, HIP-3 markets and books checked against the exchange's. [Record a short node window](record-a-node-window.md) is the whole trip, corrected from a real recording on 2026-12-24.
- **Sharing a window you recorded:** [Build and share an archive](build-an-archive.md). `hyperghost.data.fetch_node(market, day, dest, base_url=...)` reads such an archive from a mirror or a directory; it has no default address.

## Privacy

**Pseudonymized is not anonymized.** Hyperliquid is a public chain. Its public API and explorers show every trade with both addresses, its time, price and size, and each fill here keeps time, price, size, side and the order and trade ids. Anyone who matches one fill of a pseudonym to a public trade learns the address behind it, and with it everything that pseudonym did in the archive. The pseudonyms only stop casual linking. They do not stop linking across archives either: once a pseudonym in each archive is matched to the same public address, the two are linked.

If you share an archive of your own recording ([Build and share an archive](build-an-archive.md)):

- Leave out any market you trade yourself. `scripts/build_dataset.py` refuses any market on a private exclusion list, read from `HL_DATASET_EXCLUDE` and kept out of git, and will not run without it. Names match ignoring case, and a name without a dex prefix matches that market in every dex.
- Leave out your own addresses in every market. The script also reads a private address list, `HL_DATASET_EXCLUDE_ADDRESSES` (kept out of git; required, an empty string if there are none), and any event of one of those addresses fails the build.
- Never publish or commit a raw recording: only archives built by the script, after its leak scan.
- Add no wallet-level labels.
- Check the terms of the host you upload to, and Hyperliquid's, yourself. Nothing here is legal advice.
