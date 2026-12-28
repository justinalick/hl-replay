# Releasing

Treat every upload as permanent. PyPI never accepts the same file name twice. crates.io does not let a published version be replaced: an owner can yank it, and can delete the crate only under the conditions of its [usage policy](https://crates.io/policies). So everything below that can fail is made to fail before anything is uploaded.

## What guards a release

`.github/workflows/release.yml` runs on a version tag. Without the upload, it also runs on `main` when anything that goes into a wheel changes, and on a pull request that changes the version or how a wheel is built.

- The tag must be `vX.Y.Z` and nothing else. `v0.1.2-rc1` or `vtest` does not start it.
- `scripts/check_version.sh` must find the same version in `Cargo.toml`, `python/Cargo.toml` (the package and its `hyperghost` dependency), `python/pyproject.toml`, `python/hyperghost/__init__.py`, `Cargo.lock`, `xval/Cargo.lock` and `CITATION.cff`, and the tag must name that version.
- The tagged commit must be on `main`.
- Each of the five wheels (Linux x86_64 and aarch64, macOS arm64 and x86_64, Windows x64) is built and installed on a runner that can run it, and must pass the Python tests there. The Intel Mac wheel is built on Apple silicon and tested under Rosetta. The sdist is built, installed from source, and must pass them too.
- Each wheel must carry both license files.
- Only then does the publish job upload to PyPI, with trusted publishing: no token is stored in the repository.

Wheels come from this workflow only. Never upload one built on a personal machine: maturin writes a list of the build's dependencies into each wheel, and that list records the directory the build ran in.

## One-time setup

1. crates.io: an API token from <https://crates.io/settings/tokens>, in `CARGO_REGISTRY_TOKEN` or given to `cargo login`.
2. PyPI: a trusted publisher at <https://pypi.org/manage/account/publishing/> for project `hyperghost`, owner `justinalick`, repository `hyperghost`, workflow `release.yml`, environment `pypi`, and a `pypi` environment under the repository's Settings, Environments.

## Each release

1. Set the new version in the places `scripts/check_version.sh` reads (run `cargo check` to update `Cargo.lock`, and `cargo metadata --format-version 1 --manifest-path xval/Cargo.toml > /dev/null` to update `xval/Cargo.lock`; in `CITATION.cff` set `date-released` too), and add its section to `CHANGELOG.md`. Say there if the release breaks the API.
2. Open a pull request. CI and the release workflow must both be green on it. Changing `Cargo.toml` makes both run on every system, Mac included, which an ordinary pull request does not.
3. Bring the commit to `main`, and wait for CI and the release workflow to be green there.
4. Tag it: `git tag -a vX.Y.Z -m "hyperghost vX.Y.Z" && git push origin vX.Y.Z`. Wait for the release workflow to finish. It publishes the wheels and the sdist to PyPI.
5. `cargo publish --dry-run`, then `cargo publish`, from the tagged commit.
6. Write the GitHub release from the changelog section.

If the workflow stops before its publish job, nothing was uploaded: fix the cause on `main`, delete the tag, and tag again. If a published version turns out to be wrong, yank it (`cargo yank --version X.Y.Z`, and "Yank" under the release's options on PyPI) and release the fix under the next version number.
