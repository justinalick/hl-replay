# Which benchmark inputs can I verify?

After installing the Python wheel with these reports, run

```sh
python -m hl_replay.benchmark --html > benchmark.html
python -m hl_replay.benchmark --csv > hours.csv
python -m hl_replay.benchmark --inputs > inventory.csv
python -m hl_replay.benchmark --verify extracts
```

Open benchmark.html offline. Expect 120 historical volume observations and a **separate** set of three short fixture markouts. Simulated volume divided by real volume can exceed 100% because of excess fills. No systematic adverse selection conclusion follows from the short windows.

For Python use `from hl_replay.benchmark import benchmark` and call `benchmark("verify", directory="extracts")`. An empty directory reports 360 missing files. A damaged file appears under mismatches. CLI verification exits 1 on incomplete or damaged inventories and 2 on invalid arguments. SHA-256 identifies compressed bytes. Recompression may change the hash.

The source is the published study at e6e2f1b, using [Oxford L4](https://doi.org/10.5281/zenodo.18184441) by Albers, Cucuringu, Howison and Shestopaloff under CC BY 4.0. Contributors can regenerate the CSVs with `python scripts/public_inventory.py` from the project root. The HTML remains a frozen snapshot.
