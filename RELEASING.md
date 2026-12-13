# Releasing

Publishing cannot be undone (crates.io and PyPI keep every version), so the maintainer runs these steps.

One-time setup:

1. crates.io: `cargo login` with an API token from <https://crates.io/settings/tokens>.
2. PyPI: add a pending trusted publisher at <https://pypi.org/manage/account/publishing/> for project `hl-replay`, owner `justinalick`, repository `hl-replay`, workflow `release.yml`, environment `pypi`. Then create the `pypi` environment under the repository's Settings, Environments.

Each release:

1. Confirm CI is green on `main` and the version in `Cargo.toml`, `python/Cargo.toml` and `python/pyproject.toml` matches.
2. `cargo publish --dry-run`, then `cargo publish`.
3. `git tag -a vX.Y.Z -m "hl-replay vX.Y.Z" && git push origin vX.Y.Z`. The tag runs `.github/workflows/release.yml`, which builds wheels for Linux, macOS and Windows plus the sdist, and publishes them to PyPI.
