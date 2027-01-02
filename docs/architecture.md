# Architecture

How data moves through the repository, and which module relies on which. For why it is built this way, see the [design notes](../DESIGN.md).

## Data flow

An arrow means "feeds", along the main routes. A dashed arrow means only part of the box is used.

<!-- flow -->

```mermaid
flowchart TB
  subgraph DATA["Data in"]
    NODE["Node output files<br/>and checkpoints"]
    OXF["Public L4 datasets<br/>December 2025, July 2026"]
    RUN["Running node<br/>files still growing"]
    WS["Hyperliquid's<br/>websocket"]
  end
  subgraph CORE["Rust core, src/"]
    READ["<b>Read</b><br/>source.rs, node.rs, oxford/"]
    GATE{{"<b>Verify</b><br/>node.rs, reconcile.rs<br/>a mismatch stops the run"}}
    REPLAY["<b>Replay</b><br/>replay.rs, book.rs<br/>post-only, cancels, takers"]
    SIM["<b>Simulate orders</b><br/>sim.rs, delays.rs, priority.rs"]
    STRAT["<b>Run a strategy</b><br/>strategy.rs, market.rs"]
    LIVE["<b>Live book</b><br/>live.rs<br/>compared with node snapshots"]
  end
  subgraph USE["Built on the core, src/"]
    INSPECT["<b>Inspect files</b><br/>check.rs, manifest.rs"]
    STUDY["<b>Studies</b><br/>study.rs, latency.rs, toxicity.rs,<br/>queue_value.rs, predict/, relabel.rs"]
    TEST["<b>Test the fills</b><br/>fidelity.rs, fill_test.rs,<br/>own.rs, order_latency.rs"]
    EXPORT["<b>Export</b><br/>hftbacktest.rs, snapshot.rs,<br/>extract.rs"]
    FEED["<b>Feeds</b><br/>server.rs, native.rs, monitor.rs"]
  end
  subgraph DOOR["Ways in"]
    EX(["Rust examples<br/>and study scripts"])
    CLI(["hyperghost command<br/>src/cli/"])
    PY(["Python package<br/>python/"])
    MCP(["MCP server, plugin<br/>mcp/, plugin/"])
    TERM(["Market terminal<br/>terminal/"])
    REHEARSE(["Order rehearsal<br/>live/<br/>cannot send an order"])
    VIEW(["Browser viewer<br/>viewer/, clip.rs"])
  end

  NODE --> READ
  OXF --> READ
  RUN --> LIVE
  WS --> TERM
  WS --> REHEARSE
  READ --> GATE --> REPLAY --> SIM --> STRAT
  READ --> INSPECT
  REPLAY --> STUDY
  REPLAY --> EXPORT
  REPLAY --> VIEW
  SIM --> STUDY
  SIM --> TEST
  SIM -. "queue rules" .-> LIVE
  LIVE --> FEED
  INSPECT --> CLI
  STUDY --> EX
  STUDY -. "order odds" .-> CLI
  TEST --> CLI
  TEST --> PY
  EXPORT --> CLI
  EXPORT --> PY
  FEED --> CLI
  STRAT --> PY
  LIVE --> PY
  PY --> MCP
  PY -. "node books" .-> TERM
  PY -. "live blocks" .-> REHEARSE

  classDef data fill:#e8eef7,stroke:#4a6fa5,color:#111
  classDef core fill:#fff4dc,stroke:#c08a1e,color:#111
  classDef gate fill:#fbdcd6,stroke:#c0432b,color:#111,stroke-width:3px
  classDef use fill:#e3f3e6,stroke:#3f8f56,color:#111
  classDef door fill:#eee6f7,stroke:#7a55a8,color:#111
  class NODE,OXF,RUN,WS data
  class READ,REPLAY,SIM,STRAT,LIVE core
  class GATE gate
  class INSPECT,STUDY,TEST,EXPORT,FEED use
  class EX,CLI,PY,MCP,TERM,REHEARSE,VIEW door
```

Not in the chart:

- **Building blocks** of the core: `num.rs` (prices and sizes), `event.rs`, `levels.rs` and `price_index.rs` (levels by price), `oidmap.rs` (orders by id), `unpack.rs` (a limit on how far a file may unpack).
- **Several markets in one run**: `multi.rs` for Rust programs, `portfolio.py` and the modules that import it for Python.
- **Offline tools of the command**: `execution_cost.rs` (what a size costs on a book snapshot), `review.rs` (your own fills export), `benchmark.rs` (checks the published benchmark), `unique_map.rs` (refuses a JSON file that repeats a key).

<!-- end flow -->

## Rust modules

An arrow means "relies on". Modules that import each other share a red box. An arrow is left out when a longer path already shows it: every module at the start of a path relies on all that follow. Tests do not count.

<!-- rust: written by scripts/make_architecture.py -->

43 modules with 210 direct imports between them, drawn as 49 arrows.

```mermaid
flowchart TB
  m_benchmark["benchmark"]
  m_book["book"]
  m_check_source["check + source"]
  m_cli["cli"]
  m_clip["clip"]
  m_delays["delays"]
  m_event["event"]
  m_execution_cost["execution_cost"]
  m_extract["extract"]
  m_fidelity["fidelity"]
  m_fill_test["fill_test"]
  m_hftbacktest["hftbacktest"]
  m_latency["latency"]
  m_levels["levels"]
  m_live_native["live + native"]
  m_manifest["manifest"]
  m_market_strategy["market + strategy"]
  m_monitor["monitor"]
  m_multi["multi"]
  m_node_oxford_reconcile_sim["node + oxford + reconcile + sim"]
  m_num["num"]
  m_oidmap["oidmap"]
  m_order_latency_own["order_latency + own"]
  m_predict["predict"]
  m_price_index["price_index"]
  m_priority["priority"]
  m_queue_value["queue_value"]
  m_relabel["relabel"]
  m_replay["replay"]
  m_review["review"]
  m_server["server"]
  m_snapshot["snapshot"]
  m_study["study"]
  m_toxicity["toxicity"]
  m_unique_map["unique_map"]
  m_unpack["unpack"]
  m_book --> m_levels
  m_check_source --> m_market_strategy
  m_cli --> m_benchmark
  m_cli --> m_execution_cost
  m_cli --> m_extract
  m_cli --> m_fill_test
  m_cli --> m_hftbacktest
  m_cli --> m_manifest
  m_cli --> m_order_latency_own
  m_cli --> m_predict
  m_cli --> m_review
  m_cli --> m_server
  m_clip --> m_replay
  m_event --> m_num
  m_execution_cost --> m_snapshot
  m_extract --> m_check_source
  m_fidelity --> m_priority
  m_fill_test --> m_fidelity
  m_fill_test --> m_snapshot
  m_hftbacktest --> m_check_source
  m_latency --> m_market_strategy
  m_latency --> m_study
  m_levels --> m_event
  m_live_native --> m_check_source
  m_manifest --> m_check_source
  m_manifest --> m_snapshot
  m_manifest --> m_unique_map
  m_market_strategy --> m_priority
  m_monitor --> m_live_native
  m_multi --> m_market_strategy
  m_node_oxford_reconcile_sim --> m_delays
  m_node_oxford_reconcile_sim --> m_oidmap
  m_node_oxford_reconcile_sim --> m_price_index
  m_node_oxford_reconcile_sim --> m_replay
  m_node_oxford_reconcile_sim --> m_unpack
  m_order_latency_own --> m_check_source
  m_order_latency_own --> m_fidelity
  m_predict --> m_study
  m_price_index --> m_event
  m_priority --> m_node_oxford_reconcile_sim
  m_queue_value --> m_node_oxford_reconcile_sim
  m_relabel --> m_replay
  m_replay --> m_book
  m_review --> m_unique_map
  m_server --> m_monitor
  m_server --> m_snapshot
  m_snapshot --> m_node_oxford_reconcile_sim
  m_study --> m_node_oxford_reconcile_sim
  m_toxicity --> m_study
  classDef plain fill:#e8eef7,stroke:#4a6fa5,color:#111
  classDef ring fill:#fbdcd6,stroke:#c0432b,color:#111
  classDef main fill:#fff4dc,stroke:#c08a1e,color:#111
  class m_benchmark plain
  class m_book plain
  class m_check_source ring
  class m_cli plain
  class m_clip plain
  class m_delays plain
  class m_event plain
  class m_execution_cost plain
  class m_extract plain
  class m_fidelity plain
  class m_fill_test plain
  class m_hftbacktest plain
  class m_latency plain
  class m_levels plain
  class m_live_native ring
  class m_manifest plain
  class m_market_strategy ring
  class m_monitor plain
  class m_multi plain
  class m_node_oxford_reconcile_sim ring
  class m_num plain
  class m_oidmap plain
  class m_order_latency_own ring
  class m_predict plain
  class m_price_index plain
  class m_priority plain
  class m_queue_value plain
  class m_relabel plain
  class m_replay plain
  class m_review plain
  class m_server plain
  class m_snapshot plain
  class m_study plain
  class m_toxicity plain
  class m_unique_map plain
  class m_unpack plain
```

<!-- end rust -->

## Python modules

An arrow means "imports". A dashed import runs only when a function needs it, or serves type hints.

<!-- python: written by scripts/make_architecture.py -->

Not drawn, because they import no other module of the package and none imports them: `capacity`, `clock_guard`, `deadline`, `deadman`, `discovery`, `execution_trace`, `feed_veto`, `frame_ring`, `freshness`, `gateway`, `hedged_ledger`, `order_flow`, `own_book`, `queue_decision`, `queue_survival`, `quote_optimizer`, `reference_tape`, `repair`, `rolling_fees`.

```mermaid
flowchart TB
  p___main__["__main__"]
  p__contrasts["_contrasts"]
  p__hours["_hours"]
  p__july2026["_july2026"]
  p_account["account"]
  p_admission["admission"]
  p_availability["availability"]
  p_backtest["backtest"]
  p_basis["basis"]
  p_caveats["caveats"]
  p_cli["cli"]
  p_competition["competition"]
  p_conditional["conditional"]
  p_congestion["congestion"]
  p_data["data"]
  p_delays["delays"]
  p_depth_hedge["depth_hedge"]
  p_event_replay["event_replay"]
  p_execution["execution"]
  p_exposure["exposure"]
  package["<b>hyperghost</b><br/>python/hyperghost/__init__.py"]
  p_kit["kit"]
  p_lifecycle["lifecycle"]
  p_liquidation["liquidation"]
  p_market_history["market_history"]
  p_metrics["metrics"]
  p_outside["outside"]
  p_policies["policies"]
  p_portfolio["portfolio"]
  p_portfolio_margin["portfolio_margin"]
  p_portfolio_stress["portfolio_stress"]
  p_research["research"]
  p_selection["selection"]
  p_shadow["shadow"]
  p_spot["spot"]
  p_synthetic["synthetic"]
  p_twap["twap"]
  p_unwind["unwind"]
  p_withdrawal["withdrawal"]
  p_mcp["mcp/"]
  p_terminal["terminal/"]
  native["<b>_hyperghost</b><br/>compiled Rust, python/src/"]
  crate["<b>Rust crate</b><br/>src/"]
  p___main__ --> p_execution
  p___main__ --> package
  p___main__ --> p_policies
  p___main__ --> p_research
  p___main__ --> p_selection
  p___main__ --> p_shadow
  p__hours --> native
  p__hours --> p__july2026
  p__hours -.-> p_data
  p__hours --> package
  p__july2026 -.-> p_data
  p_admission --> p_market_history
  p_availability -.-> package
  p_backtest --> p__hours
  p_backtest --> p__july2026
  p_backtest --> package
  p_backtest --> p_kit
  p_cli --> native
  p_competition --> p_portfolio
  p_conditional --> p_portfolio
  p_congestion --> p_delays
  p_data -.-> p__hours
  p_data --> p__july2026
  p_data -.-> package
  p_delays --> native
  p_depth_hedge --> p_event_replay
  p_event_replay --> p_outside
  p_execution --> native
  p_execution -.-> p_research
  p_exposure --> native
  p_exposure --> p_account
  package --> native
  package --> p_caveats
  package --> p_delays
  package --> p_execution
  p_kit --> p__hours
  p_kit -.-> p_data
  p_kit --> package
  p_lifecycle --> p_portfolio
  p_liquidation --> p_portfolio
  p_metrics -.-> package
  p_outside --> native
  p_outside --> p_delays
  p_outside --> package
  p_policies -.-> p__contrasts
  p_portfolio --> native
  p_portfolio_margin --> p_portfolio
  p_portfolio_stress --> p_portfolio
  p_research --> p_execution
  p_research --> package
  p_selection --> p_execution
  p_selection -.-> package
  p_selection --> p_research
  p_spot --> package
  p_spot --> p_portfolio
  p_synthetic --> p_basis
  p_twap --> p_portfolio
  p_unwind --> p_depth_hedge
  p_unwind --> p_event_replay
  p_withdrawal --> p_account
  p_mcp --> package
  p_terminal -.-> package
  native --> crate
  classDef plain fill:#e8eef7,stroke:#4a6fa5,color:#111
  classDef ring fill:#fbdcd6,stroke:#c0432b,color:#111
  classDef main fill:#fff4dc,stroke:#c08a1e,color:#111
  class p___main__ plain
  class p__contrasts plain
  class p__hours plain
  class p__july2026 plain
  class p_account plain
  class p_admission plain
  class p_availability plain
  class p_backtest plain
  class p_basis plain
  class p_caveats plain
  class p_cli plain
  class p_competition plain
  class p_conditional plain
  class p_congestion plain
  class p_data plain
  class p_delays plain
  class p_depth_hedge plain
  class p_event_replay plain
  class p_execution plain
  class p_exposure plain
  class p_kit plain
  class p_lifecycle plain
  class p_liquidation plain
  class p_market_history plain
  class p_metrics plain
  class p_outside plain
  class p_policies plain
  class p_portfolio plain
  class p_portfolio_margin plain
  class p_portfolio_stress plain
  class p_research plain
  class p_selection plain
  class p_shadow plain
  class p_spot plain
  class p_synthetic plain
  class p_twap plain
  class p_unwind plain
  class p_withdrawal plain
  class p_mcp plain
  class p_terminal plain
  class package main
  class native,crate ring
```

<!-- end python -->

## Keeping it current

`python3 -I scripts/make_architecture.py` redraws the two module charts from the code. The data-flow chart is drawn by hand; the script fails if it names a file that is gone or leaves out a Rust module or a top-level Python project.
