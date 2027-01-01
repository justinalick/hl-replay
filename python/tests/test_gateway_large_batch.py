from hyperghost.gateway import Account, Batch, Budget, simulate


def test_mixed_reply_checks_client_flags_without_pairwise_scans():
    class Client(str):
        comparisons = 0
        __hash__ = str.__hash__

        def __eq__(self, other):
            Client.comparisons += 1
            return super().__eq__(other)

    clients = tuple(Client(i) for i in range(2048))
    # Both flags apply to the first client. Rejection takes precedence.
    batch = Batch(0, "maker", "desk", "order", clients, 1,
                  errors=clients[::3], restricted=clients[:-1])
    result = simulate(Budget("test"), {"desk": Account(capacity=3000)}, [batch], 1)
    expected = []
    opened = set()
    for i, client in enumerate(clients):
        if i % 3 == 0:
            status = "rejected"
        elif len(opened) >= 1000 and i != len(clients) - 1:
            status = "open_limit"
        else:
            opened.add(client)
            status = "open"
        expected.append((client, status))
    assert result["results"][0].outcomes == tuple(expected)
    assert result["open"]["desk"] == opened
    assert len(opened) == 1001
    assert Client.comparisons < 10 * len(clients)
