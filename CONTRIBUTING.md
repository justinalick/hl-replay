# Contributing

## Before the first commit

Install the secret scan as a pre-commit hook. The configuration is in `.pre-commit-config.yaml` and pins gitleaks 8.30.1.

```sh
pipx install pre-commit   # or: pip install pre-commit
pre-commit install
```

Every `git commit` then runs gitleaks on the staged changes and stops the commit if it finds a key, token or other secret. To scan the whole history by hand: `pre-commit run gitleaks --all-files` for the working tree, or `gitleaks git .` for every commit.

CI runs the same scan on the full history for every push to `main` and every pull request (`.github/workflows/ci.yml`, job `gitleaks`), so a commit made without the hook still fails there.

## Before a push

CI fails on any of these, so run them first:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps
```

CI on a pull request skips the Mac jobs unless the change touches something that differs on a Mac, and the Rust jobs when only documentation changed (`scripts/ci_scope.sh`). A push to `main` runs everything on Linux, macOS and Windows.

The tests need Rust 1.91.1 or later; the libraries build on 1.88 (CI checks both).

The tests of live mode (`tests/live_fixture.rs`) give up after 20 seconds without progress. On a machine under heavy load, allow more: `HYPERGHOST_TEST_DEADLINE_S=60 cargo test --test live_fixture`.

## Data

No vendor data, API keys, wallet addresses or machine paths in code, tests, fixtures or commit messages. Fixtures come only from:

- the Oxford L4 dataset (CC BY 4.0): `tests/fixtures/oxford`, with its [ATTRIBUTION.md](tests/fixtures/oxford/ATTRIBUTION.md);
- the project's own mainnet node, in the two node fixtures the maintainer approved: SOL in `tests/fixtures/node` (ROADMAP M26) and the HIP-3 market xyz:GOLD in `tests/fixtures/node_hip3` (ROADMAP M30). Every user address in them is replaced by a sequential pseudonym; each README says how they were cut and gives their SHA-256 sums. Adding node data beyond these needs the maintainer's approval first;
- hand-written or generated data: `tests/fixtures/markets` (synthetic market metadata), `tests/fixtures/blocks_500.jsonl.zst` (synthetic blocks), `tests/fixtures/block_manifest` (seven hand-written blocks), and anything the tests generate.

## Breaking changes

A change that removes or renames a public name, flag, field or file, changes a signature or the meaning of an output field, or makes accepted input fail goes under a **Breaking** heading in the CHANGELOG. A change to replay or simulation output updates the golden digest in `tests/replay_fixture.rs` in the same commit, with the reason, and goes under **Changed results**.

## Security

Report vulnerabilities privately, as [SECURITY.md](SECURITY.md) describes, not in a public issue or pull request.
