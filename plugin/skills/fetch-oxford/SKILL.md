---
name: fetch-oxford
description: Use when the user needs Oxford L4 Hyperliquid files (BTC, ETH or SOL, December 2025) on disk for hyperghost, such as one hour of one coin.
argument-hint: "[coin] [yyyymmdd] [hour]"
disable-model-invocation: true
---

Fetch one hour of one coin from the Oxford L4 dataset (Albers, Cucuringu, Howison, Shestopaloff; Zenodo record 18184441, doi:10.5281/zenodo.18184441, CC BY 4.0) with the extraction script in the hyperghost repository. It reads only the byte ranges it needs from Zenodo; nothing is downloaded whole.

1. Confirm coin (BTC, ETH or SOL), date (20251201 to 20251231) and hour (0 to 23) with the user. Defaults: BTC, 20251201, 0.
2. If the repository is not already checked out, clone it: `git clone --depth 1 https://github.com/justinalick/hyperghost`.
3. Run from the repository root, with `--seconds 3590` (3600 overruns the statuses member):

   ```
   python3 -I scripts/extract_oxford_fixture.py --coin BTC --date 20251201 --hour 0 --seconds 3590 --out data/oxford_btc_20251201_00
   ```

   It needs Python 3.9+ and curl, writes a few hundred MB for a BTC hour, and can take several minutes.
4. Hand the stem it printed (for example `data/oxford_btc_20251201_00/btc_20251201_00`) to `load_window`.

The files are a modified extract (trader ids removed) under CC BY 4.0: anything shared from them must credit the authors and the DOI. Do not commit them to a repository.

$ARGUMENTS
