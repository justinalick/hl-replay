# hl-replay plugin for Claude Code

Starts the [hl-replay MCP server](../mcp) (with `uvx`, so [uv](https://docs.astral.sh/uv/) must be installed) and adds two skills:

- `/hl-replay:simulate-fills`: load a verified window, read the book, simulate an order, and report the result with the model's limits.
- `/hl-replay:fetch-oxford`: cut one hour of one coin from the Oxford L4 dataset with `scripts/extract_oxford_fixture.py`.

Install:

```
/plugin marketplace add justinalick/hl-replay
/plugin install hl-replay@hl-replay
```

Relative data paths resolve against the project directory.
