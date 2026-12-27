# Plan: rerun the two in-block studies with labels from the sort rule (issue 30)

Committed before any hour of the 681-hour sample has been run with the new labels. Nothing above "Addendum" is edited afterwards.

Data: Albers, Cucuringu, Howison, Shestopaloff, Oxford L4 dataset, doi:10.5281/zenodo.18184441, CC BY 4.0.

## The problem

The cancel-first study ([cancel-first.md](cancel-first.md)) and the post-only-first one ([priority-rules.md](priority-rules.md)) need to know which part of a block's sort each event ran in. Two of the labels the Oxford join gives are partly wrong ([issue 30](https://github.com/justinalick/hyperghost/issues/30)): the cancel half of a modify, and post-only orders sent in one action with a GTC or IOC order. The true labels come from the node's ordered actions, which are held for two hours only (BTC, 2025-12-01 00:00 and 01:00 UTC). Pulling them for more hours costs money: about $9 for ten sampled hours, about $210 for all.

## The method

`relabel::one_run`: Hyperliquid runs a block as one sorted pass, so take every block that way and change the fewest labels that make it one. Fills and other taker events keep their label, and a post-only add never becomes a cancel. Only labels change; no event moves, and the book is the same.

## What was already known when this was written

On the two hours with true labels (they are not in the 681):

| | wrong Oxford labels | put right | changed wrongly | blocks relabeled exactly |
|---|---:|---:|---:|---:|
| 00:00 | 561 | 547 | 6 | 409 of 422 |
| 01:00 | 234 | 233 | 0 | 176 of 177 |

and the studies on those hours, with `examples/relabeled_study.rs`:

| share of traded size | Oxford labels | true labels | labels from the sort |
|---|---:|---:|---:|
| 00:00, cancel-first | 18.33% | 18.66% | 18.66% |
| 01:00, cancel-first | 17.03% | 17.04% | 17.04% |
| 00:00, post-only first | 18.87% | 19.36% | 19.37% |
| 01:00, post-only first | 18.11% | 18.16% | 18.16% |

Every markout gap at 1, 10 and 60 s is within 0.01 bps of the one with true labels.

## The run

The same 681 coin-hours, from the same files (SHA-256 checked against `docs/m9-hours.tsv`), with `scripts/sorted_labels_run.py`. The sums are pooled by the unchanged `scripts/m9_pooled.py` and `scripts/priority_rules.py`, with the draws and seeds used for 0.4.0.

- The new figures replace the published ones whatever way they move, with the old ones beside them.
- For each of the four headline figures (each study's pooled share and 1 s gap) the report gives the shift, and whether it is below half the half-width of the published 95% interval, the threshold ROADMAP M21 set.
- The post-only figure stops being called provisional if at least 95% of the split blocks become one run and check 2 below passes. Otherwise it stays provisional and the report says why.

## Two checks

1. **Same code.** Without `--one-run` the examples give the published sums for an hour, to the digit.
2. **Labels the sort cannot show.** A wrong label in a block that already looks sorted is not found by this method. On the two hours, every 40th such block is matched to the node's actions (`examples/split_blocks.rs` with `40`, then `scripts/m19_explain.py`). It passes if fewer than 0.1% of those blocks' events carry a wrong label. The rate is reported either way.

## Addendum

2026-12-27, after the run. Results: [sorted-labels.md](sorted-labels.md).

- Check 1 passed. Check 2 passed as written (124 of 217,031 events, 0.057%), but its script counts events it could not match. The report gives a full check of every block on matched events instead, and this plan's table of labels put right counts guesses too, for the same reason.
- Departure: the BTC hours were run on two machines, the ETH and SOL hours on one. The published sums come from one machine, where a wrapper around the plan's script only chose the order of the hours. The extracts were made by three programs (the plan's script on CPython, the same script on PyPy, a Rust port used for some BTC hours). Every extract was accepted only with the SHA-256 in `docs/m9-hours.tsv`, so the programs cannot differ in what the studies read.
