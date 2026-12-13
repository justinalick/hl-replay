# hl-replay

hl-replay is an open-source execution simulator for Hyperliquid's order-by-order (L4) book. It models per-block batch matching with cancel and post-only priority, exact queue position, latency measured in blocks, and fill simulation for your own orders. The core is written in Rust with Python bindings. Benchmarks are reproducible on the open Oxford L4 dataset (Albers, Cucuringu, Howison, Shestopaloff, 2026, CC BY 4.0).

## Status

Week 1 of 4. Not usable yet.

## Roadmap

Five milestones to v0.1 (M0 to M4): design and fixtures, ingest and book, deterministic replay and matching, fill simulation, and ship. See [ROADMAP.md](ROADMAP.md) for acceptance criteria and the locked backlog.

## Data

Test fixtures come only from self-generated data or from the Oxford dataset, with attribution. No vendor data is redistributed.

Oxford dataset: J. Albers, M. Cucuringu, S. Howison, A. Y. Shestopaloff, "An Open Book: Level 4 Order Book Data from the Hyperliquid Exchange," SSRN 6465720 (2026). Data: [doi:10.5281/zenodo.18184441](https://doi.org/10.5281/zenodo.18184441), licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
