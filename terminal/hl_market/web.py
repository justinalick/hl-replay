"""Loopback-only tape viewer. No remote resources or writes."""

import json
import os
import threading
from contextlib import closing, nullcontext
from functools import wraps
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

from .scanner import CLOCKS, DEFAULT, Scanner, load_rules
from .store import open_db, read

ROOT = Path(__file__).parent
ASSETS = {
    "/": ("index.html", "text/html"),
    "/chart.js": ("chart.js", "text/javascript"),
    "/player.js": ("player.js", "text/javascript"),
    "/style.css": ("style.css", "text/css"),
}


def same_tape(method):
    """Don't mix a viewer's cursor and alerts with a new tape at the same path."""
    @wraps(method)
    def checked(self, *args, **kwargs):
        def verify():
            try:
                identity = self.identity
                if identity is not None and os.path.samestat(identity, Path(self.path).stat()):
                    return
            except FileNotFoundError:
                pass
            # A rejected read may already have advanced the shared scanner.
            # Never resume that viewer, even if the old path is restored.
            self.identity = None
            raise ValueError("tape changed, restart the viewer")

        # A second live request must not see scanner updates until the
        # first request has either verified its read or retired the tape.
        # Replay requests have no shared live scanner.
        with getattr(self, "lock", nullcontext()):
            verify()
            try:
                return method(self, *args, **kwargs)
            finally:
                verify()

    return checked


class Tape:
    def __init__(self, path, rules=DEFAULT, clock="auto", suppress_catchup=False):
        self.path = path
        self.identity = Path(path).stat()
        self.clock = clock
        self.engine = Scanner(rules, clock, suppress_catchup)
        self.alerts = []
        self.cursor = 0
        self.lock = threading.RLock()
        with closing(open_db(path)) as db:
            self.coins = [
                r[0]
                for r in db.execute("SELECT DISTINCT coin FROM events ORDER BY coin")
            ]
        if not self.coins:
            raise ValueError("start recording first")

    @same_tape
    def data(self, coin, after):
        if coin not in self.coins:
            raise ValueError("unknown coin")
        with closing(open_db(self.path)) as db:
            with self.lock:
                rows = read(db, self.cursor, limit=20000) if self.engine.rules else []
                for e in rows:
                    self.alerts.extend(self.engine.step(e))
                if rows:
                    self.cursor = rows[-1]["seq"]
                self.alerts = self.alerts[-80:]
                alerts = list(self.alerts)
            if not after:
                row = db.execute(
                    "SELECT seq FROM events WHERE coin=? ORDER BY seq DESC LIMIT 1 OFFSET 3999",
                    (coin,),
                ).fetchone()
                if row:
                    after = row[0] - 1
            return {"events": read(db, after, coin=coin, limit=4000), "alerts": alerts}

    @same_tape
    def api(self, path, q):
        if path == "/analysis":
            from .observatory import panel

            return panel(self, q)
        if path == "/orders":
            from .l4 import details

            return details(self, q)
        if path == "/meta":
            return {"coins": self.coins, "mode": "live"}
        if path == "/data":
            return self.data(q["coin"][0], int(q.get("after", ["0"])[0]))
        raise ValueError("unknown route")


def server(tape, port):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            if self.headers.get("Host") not in {
                f"{h}:{self.server.server_port}" for h in ("localhost", "127.0.0.1")
            }:
                return self.send_error(403)
            url = urlsplit(self.path)
            try:
                if url.path in ASSETS:
                    name, mime = ASSETS[url.path]
                    body = (ROOT / name).read_bytes()
                else:
                    mime = "application/json"
                    body = json.dumps(
                        tape.api(url.path, parse_qs(url.query)), allow_nan=False
                    ).encode()
            except (ValueError, KeyError, IndexError):
                return self.send_error(400)
            self.send_response(200)
            self.send_header("Content-Type", mime + "; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.send_header(
                "Content-Security-Policy",
                "default-src 'self'; frame-ancestors 'none'; object-src 'none'",
            )
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(body)

    return ThreadingHTTPServer(("127.0.0.1", port), Handler)


def serve(tape, port):
    with server(tape, port) as http:
        print(f"http://127.0.0.1:{http.server_port}", flush=True)
        http.serve_forever()


def register(commands):
    p = commands.add_parser("live", help="View a growing tape on localhost")
    p.add_argument("db")
    p.add_argument("--port", type=int, default=8765)
    p.add_argument("--rules")
    p.add_argument("--clock", choices=CLOCKS, default="auto")
    p.add_argument("--suppress-catchup", action="store_true")
    p.set_defaults(run=run_live)


def run_live(args):
    rules = load_rules(args.rules)
    serve(Tape(args.db, rules, args.clock, args.suppress_catchup), args.port)
