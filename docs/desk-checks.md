# Desk checks

Ten small Python modules for someone who already runs a strategy. They check
records you hand them and answer yes, no or unknown. None of them connects to
an exchange, signs anything, or sends, cancels or changes an order.

Any account records you pass in stay on your machine. Keep them outside a
checkout of this repository. The tests here use made-up accounts and orders.
None of this has been tried on a live desk, so treat the limits and hold times
in the examples as placeholders.

| Question | Module |
|---|---|
| Do my fills, orders and balances agree with my system and the venue? | [`account`](account-recovery.md) |
| Where could my position end up if any mix of open orders fills? | [`exposure`](shadow-limits.md) |
| After a stop, are my quotes really gone, and did any go out late? | [`withdrawal`](withdrawal.md) |
| How much trading happened while my feed was late? | [`availability`](activity-availability.md) |
| What were a HIP-3 market's rules at this block, as I knew them then? | [`market_history`](market_history.md) |
| Is there margin and open interest for this order, and still at the fill? | [`admission`](admission.md) |
| Is the book too old once clock error is counted? | [`clock_guard`](clock_guard.md) |
| Does a second feed say my book is frozen? | [`feed_veto`](feed_veto.md) |
| Which results came from a bad stretch, and what are they when redone? | [`repair`](repair.md) |
| Would my cancels get through the venue's request limits? | [`gateway`](gateway.md) |

`clock_guard` adds clock error to the frame check in [live books](live.md) and
does not replace it.
