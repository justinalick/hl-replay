# hyperghost plugin for Claude Code

Starts the [hyperghost MCP server](../mcp) (with `uvx`, so [uv](https://docs.astral.sh/uv/) must be installed) and adds two skills:

- `/hyperghost:simulate-fills`: load a verified window, read the book, simulate an order, and report the result with the model's limits.
- `/hyperghost:fetch-oxford`: cut one hour of one coin from the Oxford L4 dataset with `scripts/extract_oxford_fixture.py`.

Install:

```
/plugin marketplace add justinalick/hyperghost
/plugin install hyperghost@hyperghost
```

Relative data paths resolve against the project directory.
