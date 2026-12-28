# Security policy

## Reporting a vulnerability

Report it privately through GitHub's private vulnerability reporting: open <https://github.com/justinalick/hyperghost/security/advisories/new> (the repository's **Security** tab, then **Report a vulnerability**). Please do not open a public issue, pull request or discussion for it.

This needs private vulnerability reporting to be enabled in the repository's settings (**Settings**, **Code security**, **Private vulnerability reporting**). If the **Report a vulnerability** button is missing, open a public issue that asks for a private contact and says nothing about the problem itself.

Include the version (`hyperghost --version`, or `hyperghost.__version__`), how to reproduce it (ideally with a small crafted input file, not real trading data), and what an attacker gains. Do not include wallet addresses, keys or vendor data.

This is a volunteer-maintained project. The maintainer aims to acknowledge reports promptly, but there is no guaranteed response time. A fix, when one is made, goes into a patch of the latest minor version, and the advisory is published with it, crediting you unless you ask otherwise.

## Scope

hyperghost reads files and network input it does not control. These are in scope:

- **Parsers of untrusted files:** node by-block files (diffs, fills, order statuses, `.gz` and `.zst`), L4 checkpoints (JSON and Parquet), Oxford files, `extract` archives and their manifest, replica command files, market metadata, fills exports and other inputs to `review`, `matching --verify` and the other execution tools, and `.npy` files. A crafted file that causes memory corruption, unbounded memory or CPU use far out of proportion to its size, a write outside the output directory, or code execution is a vulnerability. A file that is refused with an error is not.
- **The websocket server** (`hyperghost serve`, feature `server`): anything a client can do beyond reading the books it is meant to serve, such as crashing or stalling the server for other clients, or reading files.
- **The live follower** (`hyperghost live`, `hyperghost.Live`): symlink or path tricks in the watched directories, deleting a file it did not write (it deletes only the info-server snapshots it took), and the info-server request it makes.
- **The MCP server** (`hyperghost-mcp`): anything a tool call can do beyond its four documented read-only tools, such as writing files or running code. It loads the files a caller names, by design; a crafted file there falls under the parsers above.
- **Export and extract writers:** replacing or following files outside the destination.
- **Packaging:** the published crate, wheels and sdist (for example, a dependency with a known vulnerability).

## Not a vulnerability

- The simulation's modeling limits: fills that differ from what the exchange would have done, invisible queue, no market reaction, priority-fee assumptions and the other caveats in [docs/limits.md](docs/limits.md) and [docs/fidelity.md](docs/fidelity.md). Report a disagreement with real fills with the "Fill model discrepancy" issue template instead.
- Running a command on files you created yourself and getting a refusal or a slow run on a very large input.
- Exposing `serve` beyond the default loopback address: it has no authentication, by design ([docs/server.md](docs/server.md)).
- Findings in `examples/`, `scripts/`, `study/` or `xval/`, which are not shipped.

## Supported versions

Only the latest minor release gets fixes, security fixes included (the one marked **Latest** on the [releases page](https://github.com/justinalick/hyperghost/releases)).
