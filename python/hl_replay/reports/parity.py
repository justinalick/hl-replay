from ..shadow import parity as run


def failed(result):
    return result["state"] != "books_and_fills_match"


__all__ = ["run"]
