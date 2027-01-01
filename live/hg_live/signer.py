"""Testnet signature rehearsal. The worker discards signatures after verification.
Only the provider descriptor, public address and verified receipts cross IPC.
"""

import json
import multiprocessing
from dataclasses import asdict
from threading import Lock

import msgpack
from eth_account import Account
from eth_account.messages import encode_typed_data
from eth_utils import keccak

from .feed import address
from .gateway import Instrument
from .providers import Provider, _resolve
from .strategy import Intent, integer


def message(action, vault, nonce, expiry):
    # Hyperliquid L1 testnet phantom agent, msgpack field order is significant.
    packet = (
        msgpack.packb(action)
        + nonce.to_bytes(8, "big")
        + (
            bytes([0])
            if vault is None
            else bytes([1]) + bytes.fromhex(address(vault)[2:])
        )
        + bytes([0])
        + expiry.to_bytes(8, "big")
    )
    connection = keccak(packet)
    typed = encode_typed_data(
        domain_data={
            "name": "Exchange",
            "version": "1",
            "chainId": 1337,
            "verifyingContract": "0x" + "0" * 40,
        },
        message_types={
            "Agent": [
                {"name": "source", "type": "string"},
                {"name": "connectionId", "type": "bytes32"},
            ]
        },
        message_data={"source": "b", "connectionId": connection},
    )
    return connection.hex(), typed


def _worker(pipe, instrument, vault, ceiling, source):
    # Do not send exception strings, tracebacks, wallet objects or signed bytes.
    try:
        wallet = _resolve(source)
        public = address(wallet.address)
        if not callable(wallet.sign_message):
            raise TypeError
    except BaseException:
        pipe.send_bytes(b"")
        pipe.close()
        return
    pipe.send_bytes(public.encode("ascii"))
    last = 0
    try:
        while True:
            raw = pipe.recv_bytes(1 << 20)
            if not raw:
                break
            try:
                req = json.loads(raw)
                actions = [Intent(**a) for a in req["actions"]]
                nonce = integer(req["nonce"], 1)
                expiry = integer(req["expiry"], 1)
                if (
                    nonce <= last
                    or not 0 < expiry - nonce <= 5000
                    or sum(abs(a.lots) * a.price for a in actions) > ceiling
                ):
                    raise ValueError
                wire = instrument.batch(actions)
                digest, payload = message(wire, vault, nonce, expiry)
                signed = wallet.sign_message(payload)
                if (
                    Account.recover_message(payload, signature=signed.signature).lower()
                    != public
                ):
                    raise ValueError
                last = nonce
                pipe.send_bytes(
                    json.dumps(
                        dict(signer=public, digest=digest, nonce=nonce, expiry=expiry)
                    ).encode()
                )
            except BaseException:
                pipe.send_bytes(b"null")
    except EOFError:
        pass
    finally:
        pipe.close()


class Signer:
    def __init__(
        self,
        journal,
        instrument,
        ceiling,
        *,
        provider=Provider(),
        expected_signer=None,
        subaccount=False,
    ):
        if type(provider) is not Provider or type(subaccount) is not bool:
            raise TypeError("use a Provider descriptor and a boolean subaccount flag")
        self.provider = provider
        self.expected = (
            address(expected_signer) if expected_signer is not None else None
        )
        self.vault = journal.account if subaccount else None
        if instrument.symbol != journal.market or type(instrument) is not Instrument:
            raise ValueError("wrong instrument")
        self.j, self.instrument = journal, instrument
        self.ceiling = integer(ceiling, 1)
        self.lock = Lock()
        journal.initialize("""
        CREATE TABLE IF NOT EXISTS nonces(signer TEXT PRIMARY KEY, last INTEGER, retired INTEGER);
        CREATE UNIQUE INDEX IF NOT EXISTS one_key ON nonces(retired) WHERE retired=0;
        CREATE TABLE IF NOT EXISTS signing_session(id INTEGER PRIMARY KEY CHECK(id=1), generation INTEGER, subaccount INTEGER);
        """)
        self.proc = None
        self.rotate()

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()

    def rotate(self):
        with self.lock:
            self._close()
            ctx = multiprocessing.get_context("spawn")
            self.pipe, other = ctx.Pipe()
            self.proc = ctx.Process(
                target=_worker,
                args=(other, self.instrument, self.vault, self.ceiling, self.provider),
                daemon=True,
            )
            self.proc.start()
            other.close()
            try:
                if not self.pipe.poll(30):
                    raise TimeoutError("signer startup")
                identity = self.pipe.recv_bytes(42)
                if not identity:
                    raise PermissionError("signer provider unavailable")
                self.address = address(identity.decode("ascii"))
                if self.expected is not None and self.address != self.expected:
                    raise PermissionError("unexpected signer")
                with self.j.tx() as db:
                    session = db.execute(
                        "SELECT generation,subaccount FROM signing_session"
                    ).fetchone()
                    if session and session[1] != int(self.vault is not None):
                        raise PermissionError("journal target changed")
                    self.generation = (session[0] if session else 0) + 1
                    db.execute(
                        "INSERT OR REPLACE INTO signing_session VALUES(1,?,?)",
                        (self.generation, int(self.vault is not None)),
                    )
                    db.execute(
                        "UPDATE nonces SET retired=1 WHERE signer<>?", (self.address,)
                    )
                    db.execute(
                        "INSERT OR IGNORE INTO nonces VALUES(?,0,0)", (self.address,)
                    )
                    if db.execute(
                        "SELECT retired FROM nonces WHERE signer=?", (self.address,)
                    ).fetchone()[0]:
                        raise PermissionError("retired signer")
                    self.j.write(
                        db,
                        "signer_session",
                        dict(
                            signer=self.address,
                            generation=self.generation,
                            subaccount=self.vault is not None,
                        ),
                    )
            except BaseException:
                self._close()
                raise

    def _close(self):
        if self.proc is not None:
            self.pipe.close()
            self.proc.join(2)
            if self.proc.is_alive():
                self.proc.terminate()
                self.proc.join()
            self.proc = None

    def close(self):
        with self.lock:
            self._close()

    def rehearse(self, actions, epoch, wall_ms, expiry, mono):
        """Consume a durable unique nonce before IPC, even on timeout."""
        actions = tuple(actions)
        wire = self.instrument.batch(actions)
        integer(epoch)
        integer(wall_ms, 1)
        integer(expiry, 1)
        integer(mono, 1)
        with self.lock:
            with self.j.tx() as db:
                c = db.execute("SELECT * FROM control").fetchone()
                key = db.execute(
                    "SELECT last FROM nonces,signing_session WHERE signer=? AND retired=0 AND generation=?",
                    (self.address, self.generation),
                ).fetchone()
                if (
                    self.proc is None
                    or not key
                    or c["epoch"] != epoch
                    or (c["stopped"] and wire["type"] == "order")
                ):
                    raise PermissionError("inactive")
                for a in actions:
                    o = db.execute(
                        "SELECT * FROM orders WHERE client=?", (a.client,)
                    ).fetchone()
                    if (
                        not o
                        or mono >= a.deadline_ns
                        or not o["leaves"]
                        or (
                            a.kind == "order"
                            and (
                                o["state"] != "reserved"
                                or (o["qty"], o["price"], o["deadline"], o["strategy"])
                                != (a.lots, a.price, a.deadline_ns, a.strategy)
                            )
                        )
                    ):
                        raise PermissionError("no exact reservation")
                nonce = max(key[0] + 1, wall_ms)
                if not nonce < expiry <= wall_ms + 5000:
                    raise PermissionError("expired")
                digest, _ = message(wire, self.vault, nonce, expiry)
                db.execute(
                    "UPDATE nonces SET last=? WHERE signer=?", (nonce, self.address)
                )
                self.j.write(
                    db,
                    "rehearsal",
                    dict(
                        nonce=nonce,
                        signer=self.address,
                        digest=digest,
                        expiry=expiry,
                        epoch=epoch,
                    ),
                )
            payload = dict(
                actions=[asdict(a) for a in actions], nonce=nonce, expiry=expiry
            )
            self.pipe.send_bytes(json.dumps(payload).encode())
            if not self.pipe.poll(10):
                self._close()
                raise TimeoutError("unknown signature outcome")
            receipt = json.loads(self.pipe.recv_bytes(1024))
            if receipt != dict(
                signer=self.address, nonce=nonce, digest=digest, expiry=expiry
            ):
                raise PermissionError("signer rejected request")
            with self.j.tx() as db:
                if not db.execute(
                    """SELECT 1 FROM control,nonces,signing_session WHERE epoch=? AND
                    signer=? AND retired=0 AND generation=?""",
                    (epoch, self.address, self.generation),
                ).fetchone():
                    raise PermissionError("authority changed")
            return receipt
