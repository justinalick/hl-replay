---
name: simulate-fills
description: Use when the user asks whether, when or at what queue place a hypothetical Hyperliquid order would have filled on Oxford L4 data (BTC, ETH, SOL, December 2025), using the hl-replay MCP tools.
argument-hint: "[stem] [bid|ask] [size] [block]"
---

Use the hl-replay MCP tools in this order.

1. `load_window` with the stem of the three Oxford files (for example `data/oxford_h0/btc_20251201_00`), or `fixture` for the three-minute BTC sample bundled with hl-replay 0.4.1 and later. It reconciles the window or refuses it. If it refuses, stop and report the reason: never estimate fills from data that did not reconcile. If the files are missing, offer the fetch-oxford skill.
2. `book` around the block of interest to choose a block and a price. `block` is a running count inside the window, not a chain height.
3. `simulate_order` for fills, status, size ahead at entry and PnL; `queue_position` for the block-by-block place in the queue. Latency is in blocks and at least 1.

When reporting, give the numbers as this model's output and state the limits that bear on them, in plain words:

- Size ahead is a lower bound. Resting orders the data never touches are invisible, so a real order could have waited longer.
- The queue model's zero-mismatch check replays history against the data the model is built from. That shows consistency, not out-of-sample accuracy.
- In-block labels behind post-only ordering are provisional (issue 30 on GitHub).
- Nobody reacts to the hypothetical order, and without `impact` it takes nothing from the historical book.

A status of `rejected` means Hyperliquid would reject the order (5 significant figures, price decimals, or the $10 minimum notional); say which rule and suggest a valid order.

$ARGUMENTS
