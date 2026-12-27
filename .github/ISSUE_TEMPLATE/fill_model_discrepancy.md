---
name: Fill model discrepancy
about: Your real fills and the simulator's fills for the same orders disagree
title: "Fill discrepancy: "
labels: fill-model
---

<!--
Read first: docs/fidelity.md (how well the simulator predicts orders it has
not seen, with measured recall), docs/own-orders.md (how to replay your own
orders as twins and read the report) and docs/limits.md (the caveats attached
to every simulation result). Many differences are documented limits, for
example fills that need flow your own order attracted, an invisible queue on
Oxford data, or priority fees.

Privacy: do NOT post wallet addresses, oids with prices from
`--json --per-order`, vendor data or private exports. The default
`own-orders` text and JSON contain no address, oid or price, so they are
safe to paste. Replace any address with a placeholder.
-->

## What disagrees

<!-- For example: "our ALO bids at the touch filled about twice as often as
their twins at k = 1", or "the twin filled where the real order did not". -->

## Own-orders summary

<!-- The output of `hyperghost own-orders <dir> --checkpoints <dir> --market COIN=N --users-file <file> [--sent sent.csv]`
(text or `--json`, without `--per-order`), or `own.summary` from
`NodeReplay.own_orders(...)` in Python. -->

```

```

## Setup

- hyperghost version:
- Data: <!-- own node or Oxford; coin; block range or date and hour -->
- Order types: <!-- ALO, GTC, IOC; did any pay for priority? -->
- Send times given (`--sent`): <!-- yes / no -->
- Order statuses recorded: <!-- yes / no -->
- Caveat codes on the result, if you used `simulate`: <!-- [c["code"] for c in sim.caveats] -->

## Which caveat or documented limit you think does not explain it

<!-- If one does, say why you think the size is larger than documented. -->
