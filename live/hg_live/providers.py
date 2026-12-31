"""Signer configuration contains locators only. Resolution runs in the worker."""

import importlib
import os
import re
import stat
from dataclasses import dataclass, field
from pathlib import Path
from typing import Protocol

from eth_account import Account
from eth_account.messages import SignableMessage


class Signature(Protocol):
    signature: bytes


class Wallet(Protocol):
    address: str

    def sign_message(self, message: SignableMessage) -> Signature: ...


@dataclass(frozen=True, slots=True)
class Provider:
    """Select a trusted key source, never a private key or credential object."""

    kind: str = "temporary"
    locator: str = field(default="", repr=False)

    def __post_init__(self):
        name = r"[a-zA-Z_][a-zA-Z0-9_]*"
        if type(self.locator) is not str:
            raise TypeError("expected a provider locator")
        if self.kind == "temporary" and self.locator == "":
            return
        if self.kind == "environment" and re.fullmatch(name, self.locator):
            return
        if self.kind == "file" and Path(self.locator).is_absolute():
            return
        if self.kind == "factory" and re.fullmatch(
            rf"{name}(?:[.]{name})*:{name}", self.locator
        ):
            return
        raise ValueError("invalid signer provider")

    @classmethod
    def env(cls, name="HYPERGHOST_TESTNET_AGENT_KEY"):
        return cls("environment", name)

    @classmethod
    def file(cls, path):
        return cls("file", os.fspath(Path(path).expanduser().absolute()))

    @classmethod
    def factory(cls, entrypoint):
        """Import a trusted module:factory in the child. No arguments are passed."""
        return cls("factory", entrypoint)


def _read_file(path):
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    try:
        st = os.fstat(fd)
        if (
            not stat.S_ISREG(st.st_mode)
            or st.st_uid != os.geteuid()
            or st.st_mode & 0o077
            or st.st_size > 128
        ):
            raise PermissionError("expected an owner-only key file")
        return os.read(fd, 129).decode("ascii").strip()
    finally:
        os.close(fd)


def _resolve(source: Provider) -> Wallet:
    if source.kind == "temporary":
        return Account.create()
    if source.kind == "factory":
        module, func = source.locator.split(":")
        return getattr(importlib.import_module(module), func)()
    if source.kind == "environment":
        key = os.environ.pop(source.locator)
    elif source.kind == "file":
        key = _read_file(source.locator)
    else:
        raise ValueError("unsupported provider")
    if not re.fullmatch(r"(?:0x)?[0-9a-fA-F]{64}", key):
        raise ValueError("invalid signing key")
    return Account.from_key(key)
