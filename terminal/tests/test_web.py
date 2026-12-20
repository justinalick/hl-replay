import json
from contextlib import closing
from threading import Thread
from urllib.request import urlopen

from hl_market import store, web


def test_view(tmp_path):
    path = tmp_path / "tape"
    with closing(store.open_db(path, True)) as db:
        store.append(db, [("xyz:GOLD", "gap", 1, None, {})])
    with web.server(web.Tape(path), 0) as http:
        Thread(target=http.serve_forever, daemon=True).start()
        try:
            base = f"http://127.0.0.1:{http.server_port}"
            assert json.load(urlopen(base + "/meta"))["coins"] == ["xyz:GOLD"]
            assert (
                len(json.load(urlopen(base + "/data?coin=xyz%3AGOLD"))["events"]) == 1
            )
            assert (
                json.load(urlopen(base + "/data?coin=xyz%3AGOLD&after=1"))["events"]
                == []
            )
        finally:
            http.shutdown()
