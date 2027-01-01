# Prove withdrawal independently of the supervisor

Construct hyperghost.withdrawal.InhibitAudit(request_ns, baseline) at the
external supervisor's stop request using a reconciled account cut aligned
to the request, including all pending submissions. Record acknowledge(now),
cancel(now, client) and disposition(now, client, status) as events arrive.
Use one monotonic clock in nanoseconds. No signature or venue action occurs.

Call observe(now, report, scheduled_cancel_ns=deadline) with each fresh
post-request reconciliation. Map the optional scheduled cancel deadline
to the same clock. A negative remaining duration means the deadline has
passed. It never proves that any order was removed. During a disconnect
report an incomplete cut with issues and withhold clearance until recovery.
Pass the original `DropCopy` report through unchanged. Its optional
`disputed_orders` and `disputed_fills` fields include records seen only
in the OMS or venue at the same account, market and watermark.
`disputed_pending` records the source, pending order and lots already
executed in that source. This includes orders awaiting cancellation.
The audit adds executed lots to absolute leaves
for each observation and keeps the smallest total as the client limit.
A later clean cut must account for these too. If the sources assign two different
venue IDs to one client, rebuild the audit from verified records. One
terminal order cannot account for both IDs. The same holds for an execution
whose size, or a finished order whose final state, a source later corrects:
the audit does not clear on the corrected record.
Keep these private, as with the journal itself.
Expire old evidence on feed silence in the external supervisor.

The output separates elapsed time to acknowledgment, submissions and replies,
signed fills added since the baseline, orders missing from the baseline,
gross working lots, time to the first verified clear cut of the current uninterrupted clear period, and flatness.
Clear time includes observation delay. A flat account may have live orders.
A clear account may have inventory. Unknown lots and positions are null.
Use cumulative history from the same checkpoint throughout. Without an
aligned baseline, late reports cannot be attributed to the stop reliably.

Check post_inhibit_orders first. The baseline holds every pending submission,
so any order listed there was sent after the stop request, even if it has
since filled or been canceled and the account reads clear. The tests use
made-up orders.
