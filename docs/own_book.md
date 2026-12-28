# Executable depth and self-crosses

    from hyperghost.own_book import Owner, OwnBook
    owners = {1: Owner("desk", "quote"), 2: Owner("outside", "other")}
    book = OwnBook([("ask", 10, 1, 3), ("ask", 10, 2, 5)], owners, {"desk"})
    result = book.sweep(Owner("desk", "hedge"), "bid", 10, 4, taker_ppm=100)
    assert result.canceled[0].oid == 1 and result.fills[0].size == 4

Pass Live.l4(coin) tuples or OwnBook.from_frame(replay.book_at(block=h),
owners, desk_accounts). Scope the private OID map to that market and
cut. Normalize addresses consistently. Mark verified external orders
explicitly. Absent mappings remain unknown. Never infer ownership from
pseudonymized public fixtures.

levels("public") includes all orders. levels("external") excludes desk and
unknown size. orders("unknown") exposes gaps. The IOC walks the public
queue in priority order and consumes only this scenario copy. A same-account
maker cancels without a fill or fee under
[venue prevention](https://hyperliquid.gitbook.io/hyperliquid-docs/trading/self-trade-prevention).
Other desk accounts can match and carry the internal flag. An unknown
crossing order stops simulation after the known prefix. Do not treat a
partial result with unknown_oid as a complete fill estimate. Use a new
copy for independent scenarios. No market response or maker fees modeled.
