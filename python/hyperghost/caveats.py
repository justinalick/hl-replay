"""What a simulation result cannot tell you, derived from what it rests on.

:func:`caveats` maps a :attr:`Simulation.assumptions` dict to a short list
of ``{"code", "text", "doc"}`` dicts. It is a pure function: the same
assumptions always give the same caveats, in the same order. Every code is
explained, with its trigger and the evidence behind it, in
``docs/limits.md`` (the ``doc`` field is that page and the code's anchor).

The rules follow what the repository's evidence establishes and nothing
more. In particular:

- No caveat says Oxford fills are an upper bound: that claim was withdrawn
  (``docs/corrections.md``). Orders an Oxford window never touches shift the
  queue position the simulator reports, but changed no resting order's
  predicted fills (0 of 1,155,257, ``docs/fidelity.md``).
- Priority-fee caveats depend on the simulated window's block times against
  the fee launch (:data:`PRIORITY_FEES_LIVE_NS`) and on whether rates were
  supplied, not on where the data came from.
- Input-level counters (``assumptions["verification"]["input_counts"]``)
  are never read here: they describe the files as loaded, not the
  simulated window.
"""

from __future__ import annotations

__all__ = ["CODES", "PRIORITY_FEES_LIVE_NS", "caveats"]

# Start of the UTC day order priority fees went live on mainnet
# (2026-04-13); the same constant as ``src/sim.rs``.
PRIORITY_FEES_LIVE_NS = 1_776_038_400_000_000_000

_DOC = "docs/limits.md#"

# Markets the held-out fill tests measured (docs/fidelity.md, fidelity-node.md,
# fidelity-july.md).
_MEASURED = ("BTC", "ETH", "SOL")

# Every code this module can emit, in the order it emits them.
CODES = (
    "fills_err_low",
    "no_reaction",
    "latency_in_blocks",
    "delays_drawn",
    "cancel_timing_counterfactual",
    "queue_ahead_incomplete",
    "order_types_guessed",
    "priority_fees_unpaid",
    "priority_rates_partial",
    "priority_rates_supplied",
    "priority_outside_fee_era",
    "outside_prices",
    "hedge_at_the_touch",
)


def _c(code: str, text: str) -> dict:
    return {"code": code, "text": text, "doc": _DOC + code}


def caveats(assumptions: dict) -> list[dict]:
    """The caveats that apply to a result with these ``assumptions``.

    Returns an empty list for an empty dict (a :class:`Simulation` built
    without assumptions).
    """
    if not assumptions:
        return []
    opts = assumptions.get("options", {})
    ver = assumptions.get("verification", {})
    prio = assumptions.get("priority", {})
    if assumptions.get("market") in _MEASURED:
        fills = (
            "Predicted fills of resting orders err low: on held-out real BTC, ETH and SOL "
            "orders the simulator recovered 60% to 64% of real maker fill notional (64.1% "
            "on ten days of July 2026, single days 55% to 71%; 61.2% on Oxford December "
            "2025; 60.3% on two days of node data, December 2026), with the miss "
            "largest at the front of a new level and for GTC orders that rest. That is a "
            "floor, not the share of your own fills found: hiding a real order also deletes "
            "the trades that hit it."
        )
    else:
        fills = (
            "Predicted fills of resting orders err low. The fill model was measured on "
            "BTC, ETH and SOL (60% to 64% of real maker fill notional recovered) and on "
            "seven other perps (56.8% [53.3, 60.4]). On the one HIP-3 market tried, "
            "xyz:GOLD, two days gave 23.9% and 77.0%: too thin to rely on, so on other "
            "markets it may err further low."
        )
    out = [_c("fills_err_low", fills)]
    if opts.get("impact"):
        out.append(_c(
            "no_reaction",
            "Impact mode is first order only: simulated orders take size from the "
            "historical book, but no trader reacts to them.",
        ))
    elif opts.get("flow") == "shared":
        out.append(_c(
            "no_reaction",
            "Simulated orders never change the historical book and nobody reacts to "
            "them. Open orders share what traded, each lot filling one of them. "
            "Orders that take do not: two can take the same resting size unless "
            "impact=True.",
        ))
    else:  # flow="per_order", or a result from 0.13.0 or earlier
        out.append(_c(
            "no_reaction",
            "Simulated orders never change the historical book and nobody reacts to "
            "them. Each is filled on its own, so several open at once on one side can "
            "fill on the same traded size and together fill too much; "
            "flow=\"shared\" gives each lot to one of them.",
        ))
    latency = opts.get("latency")
    if isinstance(latency, int) and latency > 1:
        out.append(_c(
            "latency_in_blocks",
            f"latency={latency} counts blocks that touch the coin, not milliseconds: "
            f"at least {latency} chain blocks, and longer in wall-clock time when the "
            "coin is quiet.",
        ))
    delays = opts.get("delays")
    if delays:
        if delays.get("run_ms") is not None:
            out.append(_c(
                "delays_drawn",
                f"Order delays are drawn from measured ones, seed {delays.get('seed')}: this is "
                "one possible run, not the expected result. Run many seeds. Their range shows "
                "delay luck on this window only, not market risk, and the draws do not know "
                "when this window was busy.",
            ))
        else:
            out.append(_c(
                "latency_in_blocks",
                "The delays count blocks that touch the coin, not milliseconds: at least as many "
                "chain blocks, and longer in wall-clock time when the coin is quiet.",
            ))
    if opts.get("cancel_timing") == "after_takers":
        out.append(_c(
            "cancel_timing_counterfactual",
            "cancel_timing='after_takers' runs simulated cancels after the block's "
            "takers: a counterfactual, not Hyperliquid's rule.",
        ))
    if ver.get("full_seed_book") is False:
        out.append(_c(
            "queue_ahead_incomplete",
            "The window starts with only the resting orders some event in it touches, "
            "so the reported size ahead is a lower bound. On held-out data this changed "
            "no resting order's predicted fills (0 of 1,155,257), but it can matter for "
            "simulated takers and for post-only rejection.",
        ))
    if ver.get("order_statuses") is False:
        out.append(_c(
            "order_types_guessed",
            "At least one window lacks order statuses. Historical adds of unknown type are taken "
            "as post-only, which sets where they run inside their block.",
        ))
    out.extend(_priority(prio))
    out.extend(_outside(assumptions.get("outside")))
    return out


def _outside(outside: dict | None) -> list[dict]:
    """For results of ``hyperghost.outside.simulate``."""
    if not outside:
        return []
    out = []
    blocks = outside.get("blocks_capped") or 0
    ms = lambda v: f"{v:,.0f}" if v >= 100 else f"{v:.3g}"
    if outside.get("feeds"):
        worst = max((f.get("longest_silence_ms") or 0 for f in outside["feeds"].values()), default=0)
        text = (
            "Outside prices are placed by the receive times given, which nothing here can check: "
            "a recording whose clock runs behind the node's shows prices too early. The longest a "
            f"strategy went on one message was {worst / 1000:.1f} s."
        )
        for name, f in outside["feeds"].items():
            if f.get("moved_rows"):
                text += (
                    f" In feed {name!r}, {f['moved_rows']} of {f['messages']} messages were received before "
                    f"the venue stamped them, by up to {ms(f['moved_max_ms'])} ms, and were moved to the "
                    "venue's time: the two clocks do not quite agree."
                )
        moved = outside.get("blocks_moved") or 0
        if moved:
            text += (
                f" The node wrote {moved} blocks before their own stamp, so they count as seen at the "
                "stamp: its clock runs behind the chain's."
            )
        if blocks:
            text += (
                f" In {blocks} blocks an order would have landed before the node had written the "
                "block it reacted to, so prices there stop earlier: with many of them, latency is "
                "too short for this node."
            )
        out.append(_c("outside_prices", text))
    if outside.get("hedges"):
        text = (
            "Hedges are taker orders filled at the best quote after a constant delay, with no price "
            "impact and no reaction. Both legs' cash is added as one currency, and funding, margin "
            "and transfers are left out."
        )
        if not all(h.get("sizes_known") for h in outside["hedges"].values()):
            text += " A feed without sizes fills any size at the touch."
        out.append(_c("hedge_at_the_touch", text))
    return out


def _priority(prio: dict) -> list[dict]:
    vs = prio.get("window_vs_cutover")
    own = prio.get("own_rate_bps") or 0
    own_taker = prio.get("own_taker_rate_bps") or 0
    if vs == "before" and prio.get("alo_rates_supplied"):
        paid = (
            f"Simulated post-only orders are charged the {own:g} bp placement fee and "
            "placed ahead of the orders at their level that rested less than 400 ms "
            "earlier and paid less, "
            if own > 0 else "Simulated post-only orders are sorted against the supplied "
            "rates in the 400 ms window, "
        )
        return [_c(
            "priority_outside_fee_era",
            "The whole window is before priority fees went live (2026-04-13), but "
            "alo_rates were supplied: " + paid + "which Hyperliquid did not do then. "
            "Fills and fees here describe the rule applied to old data, not what "
            "happened.",
        )]
    if vs not in ("after", "straddles"):
        return []
    span = (
        "Part of the window is before priority fees went live (2026-04-13); the taker "
        "rule below applies from then on"
        + (", but the supplied rates apply to the whole window. "
           if prio.get("alo_rates_supplied") else ". ")
        if vs == "straddles" else ""
    )
    takers = (
        "simulated GTC and IOC orders trade after the real takers of blocks where one "
        "paid a fee"
        if prio.get("paid_takers") == "from_node_fills"
        else "simulated GTC and IOC orders trade after the real takers of every block, "
        "since the data does not say which takers paid"
    )
    if own_taker > 0:
        takers = takers.replace("GTC and IOC", "GTC") + (
            f", while simulated IOC orders pay {own_taker:g} bp: they arrive sooner by "
            "Hyperliquid's documented average (about 45 ms per bp), not a measured one, "
            "and rank among the real takers of their block as if sent when those were, "
            "which overstates their edge over takers that paid nothing"
        )
    rates = prio.get("alo_rates")
    if not prio.get("alo_rates_supplied"):
        return [_c(
            "priority_fees_unpaid",
            span + ("Simulated post-only orders pay" if own_taker > 0 else "Simulated orders pay")
            + " no priority fee: " + takers + ", and for 400 ms "
            "after a post-only order rests, only adds the data shows paying "
            "(insertBefore) go ahead of it, a lower bound on what does. Pass alo_rates "
            "to model post-only priority from the rates real orders paid.",
        )]
    pay = (
        f"Simulated post-only orders pay {own:g} bp; fills of orders that pay for "
        "priority were checked against real ones on two hours of one evening only. "
        if own > 0 else "Simulated post-only orders pay no fee. "
    )
    if (not isinstance(rates, dict) or rates.get("covers_window") is not True
            or not rates.get("orders")):
        return [_c(
            "priority_rates_partial",
            span + "The supplied rates are not known to cover the simulated window: "
            "their block times do not span it, or they hold no post-only orders. Real "
            "post-only orders they do not list count as unpaid. " + pay
            + "Also, " + takers + ".",
        )]
    return [_c(
        "priority_rates_supplied",
        span + "Post-only priority uses the supplied rates. A real post-only order missing "
        "from them counts as unpaid unless the data shows it jumping the queue, and "
        "coverage is checked by block time only, not order by order. " + pay + "Also, " + takers + ".",
    )]
