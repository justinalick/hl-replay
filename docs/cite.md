# How to cite

If you use hyperghost in published work, cite the software version you used.
The release metadata lives in
[CITATION.cff](https://github.com/justinalick/hyperghost/blob/main/CITATION.cff),
and GitHub's "Cite this repository" button turns it into APA or BibTeX.

```bibtex
@software{hyperghost,
  author  = {Alick, Justin},
  title   = {hyperghost: execution simulator for Hyperliquid's order-by-order (L4) book},
  url     = {https://github.com/justinalick/hyperghost},
  version = {0.14.0},
  year    = {2026},
  license = {MIT OR Apache-2.0}
}
```

If your result uses the Oxford L4 data, cite that dataset as well:

```bibtex
@misc{albers2026openbook,
  author    = {Albers, J. and Cucuringu, M. and Howison, S. and Shestopaloff, A. Y.},
  title     = {An Open Book: Level 4 Order Book Data from the Hyperliquid Exchange},
  year      = {2026},
  publisher = {Zenodo},
  doi       = {10.5281/zenodo.18184441},
  note      = {CC BY 4.0. Accompanying paper: SSRN 6465720}
}
```

If it uses the July 2026 data:

```bibtex
@misc{zhai2026level4,
  author    = {Zhai, D.},
  title     = {Hyperliquid Perpetual Futures Level-4 Limit Order Book Dataset},
  year      = {2026},
  publisher = {Zenodo},
  doi       = {10.5281/zenodo.24563234},
  note      = {CC BY 4.0. Companion paper: arXiv:2608.04373}
}
```

## Make the result reproducible

A citation names the code. These steps let a reader rerun it.

1. **Record the version.** `hyperghost.__version__` gives the version; every
   `Simulation.assumptions` dict also records it, with the latency, fees and
   fill rules used.
2. **Record the data.** For the Oxford and July 2026 data, record the
   coin and hour you passed to the fetcher. For an archive built with `scripts/build_dataset.py`, record the
   `manifest.json` sha256. For your own node, record the block range and
   the checkpoints that `check` verified.
3. **Save the sweep config.** `kit.sweep` returns `config_sha256` and
   `variants_tried`. Publish both with the held-out result. See
   [the research kit](kit.md).
4. **State the limits next to the result:**
   - Fills lean conservative.
   - Other traders do not react.
   - Priority-fee orders are tested on two hours of one evening
     ([result](fidelity-paid.md)).

   See [limits](limits.md).
