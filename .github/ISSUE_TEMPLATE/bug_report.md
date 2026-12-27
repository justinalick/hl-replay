---
name: Bug report
about: Something hyperghost does wrong (a crash, a wrong result, a refused input that should load)
title: ""
labels: bug
---

<!--
Before posting: do NOT paste wallet addresses, API keys, signing keys,
vendor data (for example Hydromancer or 0xArchive files) or private
order exports. Replace addresses with placeholders such as 0x…01, and
machine paths with <data>. For model limits (fills that differ from the
exchange's), use the "Fill model discrepancy" template instead.
Security problems: see SECURITY.md, do not open an issue.
-->

## What happened

<!-- What you ran, what you expected, what you got. Paste the full error. -->

## Version

- hyperghost: <!-- `hyperghost --version`, or `python -c "import hyperghost; print(hyperghost.__version__)"` -->
- Installed from: <!-- crates.io (`cargo install --locked`), PyPI wheel, source checkout at commit ... -->
- Features: <!-- default, tools, server -->
- OS and architecture:
- Rust or Python version:

## Data source

<!-- One of: the bundled fixtures; your own node (which streams: diffs,
fills, order statuses; checkpoint source: compute-l4-snapshots or the info
server); the Oxford L4 dataset (coin, date, hour); an `extract` archive;
another source (say which, but do not attach its files). -->

## Verification output

<!-- For node data, the output of `hyperghost check <dir> --checkpoints <dir> --json`.
From Python, the `report` dict of the replay (`print(r.report)`).
Remove the `root` path and anything that names you or your machine. -->

```json

```

## Minimal reproduction

<!-- Best: a command or a few lines of Python on the bundled fixtures
(`tests/fixtures/` in a checkout, or `hyperghost.fixture_paths()`,
`hyperghost.node_fixture_paths()`, `hyperghost.node_fixture_dir()` after
`pip install hyperghost`), so anyone can run it. If it only happens on your
data, say which block range and coin, and what is special about it. -->

```

```
