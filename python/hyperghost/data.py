"""What public data hyperghost can read, and a fetcher for it that needs no node.

::

    from hyperghost import data
    import hyperghost

    for source in data.coverage():
        print(source["name"], source["start"], source["end"])

    paths = data.fetch_july_2026("SOL", "2026-07-25T07:00Z", dest="july")
    r = hyperghost.OxfordReplay(*paths, coin="SOL")

Two public datasets have L4 data with order statuses, both CC BY 4.0 on
Zenodo, and each has a fetcher that reads one window straight from there and
writes the three files :class:`hyperghost.OxfordReplay` takes:

- :func:`fetch_july_2026`: ten perps, July 2026, with priority fees (Zhai,
  doi:10.5281/zenodo.24563234).
- :func:`fetch_oxford`: BTC, ETH and SOL, December 2025, before priority
  fees (Albers, Cucuringu, Howison, Shestopaloff,
  doi:10.5281/zenodo.18184441).

Any other month, any HIP-3 market, and books checked against the node's own
need your own node (``docs/usage.md``, ``docs/live.md``,
``docs/extract.md``). See ``docs/data.md``.

Standard library only. The logic of ``fetch_oxford`` is a port of
``scripts/extract_oxford_fixture.py`` in the repository (which uses curl):
both must give the same bytes for the same window.
"""

from __future__ import annotations

import calendar
import gzip
import hashlib
import json
import os
import re
import shutil
import struct
import tempfile
import zlib
from contextlib import closing, contextmanager
from datetime import datetime, timedelta, timezone
from pathlib import Path
from typing import TYPE_CHECKING

# lzma, urllib.request and http.client are imported where they are used:
# some source-built Pythons lack _lzma, and `import hyperghost` must not need it.

__all__ = ["FetchError", "DatasetError", "coverage", "fetch_july_2026", "fetch_july_2026_hours", "july_2026_stretches",
           "july_2026_days", "fetch_july_2026_rejected", "fetch_oxford", "fetch_node", "node_segments",
           "KNOWN_BAD_HOURS", "OXFORD_COINS", "OXFORD_DOI", "ZENODO_BASE", "NODE_DATASET_URL", "JULY_2026_COINS",
           "JULY_2026_DOI"]

from . import _july2026
from ._july2026 import COINS as JULY_2026_COINS, DOI as JULY_2026_DOI

if TYPE_CHECKING:
    from ._hours import Stretches

# Version of the shape of the fetch manifest and of coverage() entries.
SCHEMA = 1

OXFORD_RECORD = 18184441
OXFORD_DOI = "10.5281/zenodo.18184441"
ZENODO_BASE = f"https://zenodo.org/api/records/{OXFORD_RECORD}/files/"
OXFORD_COINS = ("BTC", "ETH", "SOL")
# Book diffs and order statuses: every hour of December 2025 (DESIGN.md 2.1,
# docs/m9-analysis-plan.md; the archives are named *_202512).
OXFORD_FIRST_HOUR = datetime(2025, 12, 1, 0, tzinfo=timezone.utc)
OXFORD_LAST_HOUR = datetime(2025, 12, 31, 23, tzinfo=timezone.utc)
# The priority-fee cutover (docs/usage.md, docs/priority-fees.md).
PRIORITY_FEES_FROM = "2026-04-13"
# An hour's status file ends a little before the next hour's first block, so
# a window must stop short of the full hour (plugin/skills/fetch-oxford).
MAX_WINDOW_SECONDS = 3590
# Hours whose source files are faulty, from docs/m9-hours.tsv (rows
# `excluded:*`, the same hours for BTC, ETH and SOL). Only the 10 days
# sampled by the cancel-first study were checked; other days may hold more.
KNOWN_BAD_HOURS = {
    ("20251209", 11): "member_ends_early",
    ("20251209", 12): "statuses_out_of_order",
    ("20251212", 17): "member_ends_early",
    ("20251212", 18): "member_ends_early",
    ("20251218", 14): "statuses_out_of_order",
    ("20251218", 15): "statuses_out_of_order",
    ("20251218", 16): "crossed_book",
    ("20251221", 13): "statuses_out_of_order",
    ("20251221", 14): "statuses_out_of_order",
    ("20251221", 15): "member_ends_early",
    ("20251230", 18): "statuses_out_of_order",
    ("20251230", 19): "statuses_out_of_order",
    ("20251230", 20): "member_ends_early",
}
_BAD_REASONS = {
    "member_ends_early": "the hour's source member ends before the hour does",
    "statuses_out_of_order": "the hour's order statuses are not sorted by time",
    "crossed_book": "the replayed book crosses (bid at or above ask) in this hour",
}
ATTRIBUTION = (
    "J. Albers, M. Cucuringu, S. Howison, A. Y. Shestopaloff, \"An Open Book: Level 4 "
    "Order Book Data from the Hyperliquid Exchange\", Zenodo, 2026, "
    "doi:10.5281/zenodo.18184441 (paper: SSRN 6465720). Licensed CC BY 4.0 "
    "(https://creativecommons.org/licenses/by/4.0/). Modified: see the manifest's "
    "\"transformations\". The authors do not endorse hyperghost."
)
TRANSFORMATIONS = [
    "Order statuses: only the chosen coin's accepted-orders member for the hour is read; only "
    "records from the member's first record to the window's cutoff are kept; records whose "
    "status never touches the book (statusId 0, 3, 6, 8, 15, 17: rejections) are dropped. Kept "
    "records are the original 54-byte records, byte for byte. They keep the dataset's numeric userId.",
    "Book diffs: only records of the chosen coin are kept, up to the first diff that happened "
    "past the window; the `user` field (an Ethereum address) is removed from every record. Other "
    "fields keep their original values and key order.",
    "Trades: only the chosen coin's records from the start of the hour's trade file to the end "
    "of the window are kept. Removed: `user`, `start_pos` and `cloid` of both `side_info` entries, "
    "the transaction `hash` and `trade_dir_override`. Kept fields (coin, side, time, px, sz, and "
    "oid and twap_id of both sides) keep their original values and key order.",
    "All three files are re-compressed with gzip (no file name, mtime 0).",
]

_RECORD = struct.Struct("<QIBBBIIQIiBBBBBBBII")  # DESIGN.md 2.2
_REJECTED = frozenset({0, 3, 6, 8, 15, 17})
_TRADE_KEYS = ("coin", "side", "time", "px", "sz")
_SIDE_INFO_KEYS = ("oid", "twap_id")
_TIME = re.compile(rb'"time":"([^"]+)"')
_USER = re.compile(rb'\{"user":"0x[0-9a-fA-F]*",')
_CHUNK = 1 << 16
_LATE_CUT_NS = 10 * 10**9
_LOOKAHEAD_NS = 30 * 10**9
_MAX_TAR_HOPS = 800
# Archive sizes in bytes (DESIGN.md 2.1, docs/m9-analysis-plan.md section 6).
_STATUS_ARCHIVE_BYTES = {"BTC": 19_268_354_932, "ETH": 12_100_000_000, "SOL": 6_300_000_000}


class FetchError(RuntimeError):
    """The server, the network or the data did not give a complete window.
    No output file is left behind when this is raised."""


class DatasetError(FetchError):
    """The dataset itself does not have the window: blocks were lost, or a
    file is out of order. Trying again gives the same."""


def coverage() -> list[dict]:
    """What data hyperghost can read without a node, and what needs one.

    A list of JSON-safe dicts, one per source, each with ``"schema": 1``
    (the shape may gain keys; a key's meaning changes only with the schema
    number). Times are UTC, ISO 8601, inclusive. Sources: the Oxford L4
    dataset (:func:`fetch_oxford`), the July 2026 dataset
    (:func:`fetch_july_2026`), the fixtures bundled with the package, and
    your own node, the only source for everything else.
    """
    oxford = {
        "source": "oxford",
        "name": "Oxford L4 dataset (Albers, Cucuringu, Howison, Shestopaloff)",
        "coins": list(OXFORD_COINS),
        "start": "2025-12-01T00:00:00Z",
        "end": "2025-12-31T23:59:59Z",
        "notes": [
            "Book diffs, order statuses and trades for every hour of December 2025. Hour files "
            "are split by block time: the 00:00 file of 2025-12-01 starts at 2025-11-30T23:59:59.867Z.",
            "Matching as Hyperliquid ran in December 2025: no priority fees, no ALO priority.",
            "fetch_oxford reads one window of up to 3590 s from the start of one UTC hour.",
            "Some hours have faults in the dataset's files. fetch_oxford refuses the 13 known ones "
            "(known_bad_hours, the same for all three coins; found in the 10 days sampled by the "
            "cancel-first study, docs/m9-hours.tsv); other faulty hours fail during the fetch or in "
            "OxfordReplay.",
            "Order statuses are xz streams: reaching an hour means reading the coin's archive from "
            "the start of the month (up to 19.3 GB for BTC on 2025-12-31). See docs/data.md.",
        ],
        "known_bad_hours": [
            {"date": d, "hour": h, "reason": r} for (d, h), r in sorted(KNOWN_BAD_HOURS.items())
        ],
        "doi": OXFORD_DOI,
        "url": f"https://doi.org/{OXFORD_DOI}",
        "license": "CC-BY-4.0",
        "license_url": "https://creativecommons.org/licenses/by/4.0/",
        "attribution": ATTRIBUTION,
        "fetch": "hyperghost.data.fetch_oxford",
        "replay": "hyperghost.OxfordReplay",
        "status_archive_bytes": dict(_STATUS_ARCHIVE_BYTES),
    }
    july = {
        "source": "july_2026",
        "name": "Hyperliquid Level-4 order flow, July 2026 (Zhai)",
        "coins": list(JULY_2026_COINS),
        "start": "2026-07-01T00:00:00Z",
        "end": "2026-07-31T06:59:59Z",
        "notes": [
            "Book diffs, order statuses and trades for 706 hours of July 2026, from the author's own node. "
            "fetch_july_2026 refuses the hours with no files and the hours whose files end early "
            "(unavailable_hours).",
            "Use hours from 2026-07-18T08:00Z on. Priority fees were live all month, but the earlier book diffs do "
            "not say which orders paid for their queue place (insertBefore): many of those hours fail to replay, "
            "and queue places in the others can be wrong.",
            "No checkpoints: a window starts with only the resting orders that something in it touches, as in "
            "the Oxford data.",
        ],
        "unavailable_hours": _july2026.unavailable_hours(),
        "doi": JULY_2026_DOI,
        "url": f"https://doi.org/{JULY_2026_DOI}",
        "license": "CC-BY-4.0",
        "license_url": "https://creativecommons.org/licenses/by/4.0/",
        "attribution": _july2026.ATTRIBUTION,
        "fetch": "hyperghost.data.fetch_july_2026",
        "replay": "hyperghost.OxfordReplay",
    }
    bundled = [
        {
            "source": "bundled",
            "name": "Oxford BTC fixture (3 minutes)",
            "coins": ["BTC"],
            "start": "2025-11-30T23:59:59.867476878Z",
            "end": "2025-12-01T00:02:59.857930023Z",
            "paths": "hyperghost.fixture_paths()",
            "replay": "hyperghost.OxfordReplay(*hyperghost.fixture_paths())",
            "license": "CC-BY-4.0",
            "attribution": ATTRIBUTION,
            "notes": ["What was changed: hyperghost/fixture/ATTRIBUTION.md in the package."],
        },
        {
            "source": "bundled",
            "name": "Node SOL fixture (10,000 blocks, about 12 minutes)",
            "coins": ["SOL"],
            "start": "2026-12-16T19:16:30.97Z",
            "end": "2026-12-16T19:28:19.42Z",
            "blocks": [1_260_150_001, 1_260_160_000],
            "paths": "hyperghost.node_fixture_paths()",
            "replay": "hyperghost.NodeReplay(**hyperghost.node_fixture_paths())",
            "notes": ["Recorded by the hyperghost maintainers' own node; addresses replaced by "
                      "pseudonyms (hyperghost/fixture/node/README.md)."],
        },
        {
            "source": "bundled",
            "name": "Node xyz:GOLD fixture (HIP-3, 10,000 blocks, with order statuses)",
            "coins": ["xyz:GOLD"],
            "start": "2026-12-17T03:43:00Z",
            "end": "2026-12-17T03:54:59Z",
            "blocks": [1_260_580_001, 1_260_590_000],
            "paths": "hyperghost.node_fixture_paths(\"xyz:GOLD\")",
            "replay": "hyperghost.NodeReplay(**hyperghost.node_fixture_paths(\"xyz:GOLD\"))",
            "notes": ["Times to the minute; hyperghost/fixture/node_hip3/README.md has the exact span."],
        },
    ]
    node = {
        "source": "your node",
        "name": "Your own Hyperliquid non-validator node",
        "coins": "any perp or HIP-3 market",
        "start": None,
        "end": None,
        "notes": [
            "Any time outside December 2025 and July 2026, any market outside those datasets, and any "
            "replay checked against the node's own books needs your own node (docs/dataset.md).",
            "A node records from when you start it; it cannot fetch the past.",
        ],
        "docs": ["docs/record-a-node-window.md", "docs/usage.md#from-your-node", "docs/live.md", "docs/extract.md"],
        "replay": "hyperghost.NodeReplay",
    }
    out = [oxford, july, *bundled, node]
    for entry in out:
        entry["schema"] = SCHEMA
    return out


def fetch_oxford(
    coin: str,
    start: datetime | str,
    *,
    minutes: int = 60,
    dest: str | os.PathLike[str],
    base_url: str = ZENODO_BASE,
    timeout: float = 60.0,
    compresslevel: int = 9,
    max_bytes: int | None = None,
) -> tuple[str, str, str]:
    """Fetch one window of the Oxford L4 dataset; return (diffs, statuses, trades).

    The tuple has the shape of :func:`hyperghost.fixture_paths`: pass it to
    ``hyperghost.OxfordReplay(*paths, coin=coin)``.

    ``coin`` is ``"BTC"``, ``"ETH"`` or ``"SOL"``. ``start`` is the start of
    one UTC hour of December 2025, as a ``datetime`` or an ISO 8601 string
    (``"2025-12-09T14:00Z"``); a naive value is taken as UTC. The window
    starts at the hour file's first order status (block time, which can be
    a moment before the hour) and lasts ``minutes`` (1 to 60), capped at
    3590 s: the hour's status file must hold a status past the window.

    Checked before any network request, each raising ``ValueError`` (or
    ``TypeError`` for a ``start`` of the wrong type): the coin, ``minutes``,
    ``max_bytes``, that ``start`` is the start of an hour inside the
    dataset (the message names what is available), and that the hour is not
    one of :data:`KNOWN_BAD_HOURS`. Also before any request: whether the
    window was fetched into ``dest`` before: that set is returned as it is
    if its manifest records the same schema, writer, coin, hour, window and
    source URLs and its files match their SHA-256; otherwise
    :class:`FetchError`, and nothing is overwritten. Then, only when a
    download is needed, that this Python has the ``lzma`` module
    (:class:`FetchError` if not). Not
    checked in advance: whether the hour's data is complete and consistent
    (found while streaming, or by ``OxfordReplay``), and free disk space.

    Nothing is downloaded whole: the book diff and trade members are found
    by reading tar headers with HTTP range requests and only the bytes up to
    the window's end are read. The order statuses come from an xz stream,
    which must be read from the start of the coin's archive to the hour:
    late-month hours read gigabytes (up to 19.3 GB for BTC on 2025-12-31,
    hours at Zenodo's 0.4 to 2 MB/s), and a failed fetch starts over: there
    is no resume. ``max_bytes`` aborts the fetch once more than that many
    bytes have been downloaded. For many or late hours, use
    ``scripts/mirror_oxford.py`` from a checkout. See ``docs/data.md``.

    The files go to ``dest/<coin>_<yyyymmdd>_<hh>_<seconds>s/``, named as
    ``scripts/extract_oxford_fixture.py`` names them, with a
    ``<coin>_<yyyymmdd>_<hh>_manifest.json`` (schema 1: source URLs, DOI,
    license, attribution, changes made, window, SHA-256 of each file). They
    are written into a temporary directory in ``dest`` and published with
    one directory rename. Any failure, including a server that ignores
    ``Range``, a short body or ``max_bytes``, raises :class:`FetchError`
    and leaves no new file and no change to a previous fetch. The data is
    CC BY 4.0: anything you share from it must credit the authors and the
    DOI and say it was modified.
    """
    coin, hour_start, seconds = _validate(coin, start, minutes)
    if max_bytes is not None and (isinstance(max_bytes, bool) or not isinstance(max_bytes, int)
                                  or max_bytes <= 0):
        raise ValueError(f"max_bytes must be a positive integer or None, not {max_bytes!r}")
    dest = Path(dest)
    date = hour_start.strftime("%Y%m%d")
    hour = hour_start.hour
    base = base_url if base_url.endswith("/") else base_url + "/"
    urls = {
        "order_statuses": base + f"{coin.lower()}_orders_{date[:6]}.tar.xz/content",
        "book_diffs": base + f"book_diffs_{date[:6]}.tar/content",
        "trades": base + f"trades_{date[:4]}_{date[4:6]}.tar/content",
    }
    stem = f"{coin.lower()}_{date}_{hour:02d}"
    names = {
        "book_diffs": f"{stem}_book_diffs.jsonl.gz",
        "order_statuses": f"{stem}_order_statuses.bin.gz",
        "trades": f"{stem}_trades.jsonl.gz",
        "manifest": f"{stem}_manifest.json",
    }
    final = dest / f"{stem}_{seconds}s"
    # What a set on disk must record to stand in for this request.
    expect = {"coin": coin, "date": date, "hour": hour, "window_seconds": seconds,
              "urls": [urls["order_statuses"], urls["book_diffs"], urls["trades"]]}

    def result(d):
        return (str(d / names["book_diffs"]), str(d / names["order_statuses"]), str(d / names["trades"]))

    if final.exists():
        _check_existing(final, names, expect)
        return result(final)

    # Only a download needs lzma: a set already on disk is reused without it.
    try:
        import lzma
    except ImportError as e:
        raise FetchError("this Python has no lzma module (_lzma), which fetch_oxford needs to read the "
                         "order-status archives; use a Python built with liblzma") from e
    from http.client import HTTPException


    dest.mkdir(parents=True, exist_ok=True)
    http = _Http(timeout, max_bytes)
    staged = Path(tempfile.mkdtemp(prefix=f".{final.name}.", suffix=".tmp", dir=dest))
    paths = {k: staged / n for k, n in names.items()}
    try:
        st = _stream_statuses(http, urls["order_statuses"], f"{date}/{coin.lower()}_{hour:02d}.data.gz",
                              seconds, paths["order_statuses"], compresslevel)
        if not st["opens"]:
            raise FetchError("no open order status in the window")
        tr = _stream_trades(http, urls["trades"], f"{date}/{hour}.gz", coin, st["cutoff"],
                            paths["trades"], compresslevel)
        df = _stream_diffs(http, urls["book_diffs"], f"{date}/ex{hour}.gz", coin, max(st["opens"]),
                           st["entries"], st["terminal"], tr["fills"], tr["late"],
                           paths["book_diffs"], compresslevel)
        # A triggered order (status 9) enters the book as a new diff too, so
        # the last new diff's time comes from either status.
        last_open = st["entered"].get(df["last_new_oid"], 0)
        if st["cutoff"] - last_open > _LATE_CUT_NS:
            raise FetchError(
                f"diffs stop at a {df['stopped_at']} {(st['cutoff'] - last_open) / 1e9:.1f} s before the "
                f"cutoff (last new oid {df['last_new_oid']}): taken as data missing from this hour, so the "
                "window is refused (docs/data.md, known limitations)")

        manifest = {
            "schema": SCHEMA,
            "source": {
                "name": "Oxford L4 dataset",
                "doi": OXFORD_DOI,
                "record": OXFORD_RECORD,
                "license": "CC-BY-4.0",
                "license_url": "https://creativecommons.org/licenses/by/4.0/",
                "attribution": ATTRIBUTION,
                "urls": [urls["order_statuses"], urls["book_diffs"], urls["trades"]],
            },
            "transformations": TRANSFORMATIONS,
            "written_by": "hyperghost.data.fetch_oxford",
            "coin": coin,
            "date": date,
            "hour": hour,
            "window_seconds": seconds,
            "status_ts_first_ns": st["t_first"],
            "status_ts_cutoff_ns": st["cutoff"],
            "max_open_oid_in_window": max(st["opens"]),
            "bytes_downloaded": http.bytes,
            "requests": http.requests,
            "book_diffs": {
                "file": names["book_diffs"],
                "sha256": _sha256(paths["book_diffs"]),
                "records": df["records"],
                "by_kind": df["by_kind"],
                "non_monotone_new_oids": df["non_monotone_new_oids"],
                "stopped_at": df["stopped_at"],
                "oids_touched_before_new": df["oids_touched_before_new"],
                "source_url": urls["book_diffs"],
                "source_member": f"{date}/ex{hour}.gz",
                "source_tar_offset": df["offset"],
                "source_member_bytes": df["size"],
            },
            "order_statuses": {
                "file": names["order_statuses"],
                "sha256": _sha256(paths["order_statuses"]),
                "records": st["records"],
                "record_bytes": _RECORD.size,
                "dropped_status_ids": sorted(_REJECTED),
                "source_url": urls["order_statuses"],
                "source_member": f"{date}/{coin.lower()}_{hour:02d}.data.gz",
            },
            "trades": {
                "file": names["trades"],
                "sha256": _sha256(paths["trades"]),
                "records": tr["records"],
                "records_with_twap_id": tr["twap"],
                "removed_fields": ["hash", "trade_dir_override", "side_info.user",
                                   "side_info.start_pos", "side_info.cloid"],
                "source_url": urls["trades"],
                "source_member": f"{date}/{hour}.gz",
                "source_tar_offset": tr["offset"],
                "source_member_bytes": tr["size"],
            },
        }
        paths["manifest"].write_text(json.dumps(manifest, indent=2, allow_nan=False) + "\n", encoding="utf-8")
        try:
            # One rename publishes all four files. It fails, and changes
            # nothing, if another fetch published the same window first.
            _set_default_modes(staged)
            os.rename(staged, final)
        except OSError:
            if not final.is_dir():
                raise
            _check_existing(final, names, expect)  # a concurrent fetch won; use its set
            shutil.rmtree(staged, ignore_errors=True)
    except BaseException as e:
        shutil.rmtree(staged, ignore_errors=True)
        wrap = (OSError, HTTPException, lzma.LZMAError, zlib.error, ValueError, KeyError, TypeError,
                StopIteration, AttributeError, IndexError)
        if isinstance(e, wrap) and not isinstance(e, FetchError):
            raise FetchError(f"fetch failed, nothing written: {type(e).__name__}: {e}") from e
        raise
    return result(final)


def fetch_july_2026(
    coin: str,
    start: datetime | str,
    *,
    minutes: int = 60,
    dest: str | os.PathLike[str],
    base_url: str = _july2026.BASE,
    timeout: float = 60.0,
    compresslevel: int = 6,
    max_bytes: int | None = None,
) -> tuple[str, str, str]:
    """Fetch one window of the July 2026 L4 dataset; return (diffs, statuses, trades).

    No account, no node and no key: the data is D. Zhai's open dataset on
    Zenodo (doi:10.5281/zenodo.24563234, CC BY 4.0). Pass the tuple to
    ``hyperghost.OxfordReplay(*paths, coin=coin)``.

    ``coin`` is one of :data:`JULY_2026_COINS`. ``start`` is the start of a
    UTC hour from 2026-07-01 00:00 to 2026-07-31 06:00, as a ``datetime`` or
    an ISO 8601 string. The window is cut by block time, always
    between two blocks, and its edges can be up to 10 seconds off, where a
    file of the dataset starts or ends. The files are named by when the
    dataset's node wrote them, and on busy days that node was up to an hour
    or more behind, so a window can need more than one file.

    Pick an hour from 2026-07-18 08:00 on. Earlier files do not say which
    orders paid for their queue place, so many of those hours fail
    ``OxfordReplay``'s checks and queue places in the rest can be wrong; an
    earlier ``start`` gives a ``UserWarning``.

    One hour is three range requests: the coin's order statuses, and the
    book diffs and trades of all ten coins. The diffs are most of it, 20 to
    120 MB; a shorter window downloads less. ``max_bytes`` aborts the fetch
    once more than that many bytes have been downloaded.

    Raises ``ValueError`` before any request for a coin, time or hour the
    dataset does not have (its node was down for 38 hours) or whose source
    file ends early (``coverage()`` lists both), and :class:`FetchError`
    when the server, the network or the data does not give the whole window.
    Files are published, reused and checked as :func:`fetch_oxford` does:
    ``dest/<coin>_<yyyymmdd>_<hh>_<seconds>s/`` with a manifest, all or
    nothing.

    The dataset has no checkpoints. ``OxfordReplay`` checks the window
    against its order statuses and trades, not against the exchange's book,
    and an order that rests untouched through the window is not seen
    (``docs/limits.md``). Credit the author and the DOI in anything you
    share from it, and say it was modified.
    """
    return _july2026.fetch(coin, start, minutes, dest, base_url, timeout, compresslevel, max_bytes)


def fetch_july_2026_hours(
    coins: str | list[str],
    start: datetime | str,
    hours: int = 24,
    *,
    dest: str | os.PathLike[str],
    parallel: int = 4,
    progress=None,
    base_url: str = _july2026.BASE,
    timeout: float = 60.0,
    compresslevel: int = 6,
) -> dict:
    """Fetch many whole hours of the July 2026 dataset, for one coin or
    several, and carry on where an earlier call stopped.

    ``hours`` counts UTC hours from ``start``. Each becomes the directory
    :func:`fetch_july_2026` writes. The book diffs and trades, most of the
    download, hold all ten coins: ask for every coin you want in one call,
    and they are read once. Up to ``parallel`` hours download at a time.

    Hours already in ``dest`` are checked and kept. A connection that fails
    is tried again three times; if hours are still missing at the end this
    raises :class:`FetchError`, and calling it again fetches only those. An
    hour that the dataset does not have, or has with lost blocks, does not
    fail the rest: it is listed in the result, and a small note in ``dest``
    keeps the reason.

    ``progress`` is called with one line of text per hour, for instance
    ``print``. Returns ``{"coins", "hours", "fetched", "left_out"}``, where
    ``left_out`` lists ``{"hour", "coin", "reason"}``. Replay the hours with
    :func:`july_2026_stretches`, or give them to ``kit.sweep`` and
    ``hyperghost.backtest`` as windows (:func:`july_2026_days`).
    """
    return _july2026.fetch_hours(coins, start, hours, dest, parallel, progress, base_url, timeout, compresslevel)


def july_2026_stretches(coin: str, start: datetime | str, hours: int = 24, *,
                        dest: str | os.PathLike[str]) -> Stretches:
    """Fetched hours of the July 2026 dataset, joined where they can be.

    Iterating gives one :class:`Stretch` after another, each a series of
    verified one-hour windows that a run can cross::

        for stretch in data.july_2026_stretches("SOL", "2026-07-19", 24, dest="july"):
            sim = hyperghost.simulate_segments(stretch, MyQuoter(), latency=2)

    The dataset has no snapshots of the book, so an hour alone starts with
    only the orders it later touches. Two hours are joined only when

    - no block between them is missing,
    - every older order the second one touches is on the book the first one
      ended with, at the same price and with the same size, and
    - the second one passes all of :class:`hyperghost.OxfordReplay`'s checks
      on that book, so every fill in it takes the first order in the queue.

    Orders that rest through the first hours and are first touched later are
    in the book from the start: a stretch replays as its hours loaded in one
    piece would, with one hour in memory. Where hours cannot be joined a new
    stretch begins, and an hour that fails its checks alone is left out.
    ``runs`` and ``left_out`` of the returned object say what happened, once
    it has been iterated over.

    Still not seen: an order that no hour of the stretch touches. The queue
    ahead stays a lower bound (``docs/limits.md``).
    """
    from ._hours import Stretches

    return Stretches(coin, start, hours, dest)


def july_2026_days(coin: str, first: str, last: str, *, dest: str | os.PathLike[str]) -> list[dict]:
    """One window per UTC day from ``first`` to ``last`` (both included, as
    ``"2026-07-19"``), for the ``windows``, ``train`` and ``test`` of the
    backtest configs or the ``steps`` of ``backtest.walk_forward``."""
    a, b = _parse_start(first), _parse_start(last)
    if (a.hour, a.minute, b.hour, b.minute) != (0, 0, 0, 0) or b < a:
        raise ValueError("first and last must be UTC days, in order")
    return [{"label": f"{a + timedelta(days=k):%Y-%m-%d}", "july_2026": _july2026.check_coin(coin),
             "start": f"{a + timedelta(days=k):%Y-%m-%dT%H:%MZ}", "hours": 24, "dir": os.fspath(dest)}
            for k in range((b - a).days + 1)]


def fetch_july_2026_rejected(
    coin: str,
    start: datetime | str,
    *,
    dest: str | os.PathLike[str],
    base_url: str = _july2026.BASE,
    timeout: float = 60.0,
    compresslevel: int = 6,
    max_bytes: int | None = None,
) -> str:
    """Fetch one hour of the orders the exchange rejected; return the file's path.

    From the same dataset as :func:`fetch_july_2026`, which leaves them out
    because they never reach the book. The file holds the orders whose
    status ends in "Rejected" (post-only orders that would have crossed, IOC
    orders with nothing to match, orders over a margin or position limit),
    one 54-byte record each, gzipped, in the layout of the order-status
    file. The dataset's ``mapdir.tar.xz`` names the status numbers. No
    replay reads this file.

    One range request, from about 0.03 MB (PUMP) to 26 MB (BTC) on average.
    The other arguments and errors are those of :func:`fetch_july_2026`.
    """
    return _july2026.fetch(coin, start, 60, dest, base_url, timeout, compresslevel, max_bytes, rejected=True)[0]


# hyperghost distributes no node dataset (docs/dataset.md), so fetch_node has
# no default address: it reads archives that someone else hosts or built.
NODE_DATASET_URL = None
NODE_ARCHIVES = ()
_NODE_FORMAT = "hyperghost-dataset"
_OLD_NODE_FORMAT = "hl-replay-dataset"  # as written up to 0.12.0
_NODE_STREAMS = ("diffs", "fills", "statuses")


_SAFE_NAME = re.compile(r"[A-Za-z0-9_][A-Za-z0-9._-]*")


def _node_files(manifest, name):
    """Check the one-to-one mapping between intervals, checkpoints and files."""
    by = {stream: [] for stream in (*_NODE_STREAMS, "checkpoint")}
    paths = {"manifest.json"}
    try:
        lo, hi = manifest["from_block"], manifest["to_block"]
        if type(lo) is not int or type(hi) is not int or lo > hi:
            raise ValueError("invalid block bounds")
        for f in manifest["files"]:
            path = f["path"]
            if not isinstance(path, str) or not _SAFE_NAME.fullmatch(path):
                raise ValueError(f"unsafe path {path!r}")
            if path in paths:
                raise ValueError(f"repeated or reserved path {path!r}")
            paths.add(path)
            stream = f["stream"]
            keys = ("height",) if stream == "checkpoint" else ("from", "to")
            if any(type(f[key]) is not int for key in keys):
                raise ValueError(f"invalid block number for {path}")
            by[stream].append(f)
        for stream, rows in by.items():
            key = "height" if stream == "checkpoint" else "from"
            rows.sort(key=lambda f: f[key])
        heights = [f["height"] for f in by["checkpoint"]]
        if (len(heights) < 2 or heights[0] != lo - 1 or heights[-1] != hi
                or any(a >= b for a, b in zip(heights, heights[1:]))):
            raise ValueError("checkpoints do not bound the archive")
        expected = [(a + 1, b) for a, b in zip(heights, heights[1:])]
        for stream in _NODE_STREAMS:
            if stream == "statuses" and not by[stream]:
                continue
            if [(f["from"], f["to"]) for f in by[stream]] != expected:
                raise ValueError(f"{stream} do not cover the checkpoint intervals exactly once")
    except (KeyError, ValueError, TypeError) as e:
        raise FetchError(f"{name}/manifest.json has an invalid archive layout: {e}") from e
    return [f for rows in by.values() for f in rows]


@contextmanager
def _node_publish_lock(out):
    """Serialize only filesystem commits. Downloads may overlap."""
    if os.name == "nt":
        import msvcrt

        # O_TEMPORARY shares deletion and removes the file on last close.
        fd = os.open(out / ".publish", os.O_RDWR | os.O_CREAT | os.O_TEMPORARY)
    else:
        import fcntl

        fd = os.open(out, os.O_RDONLY)
    try:
        if os.name == "nt":
            msvcrt.locking(fd, msvcrt.LK_LOCK, 1)
        else:
            fcntl.flock(fd, fcntl.LOCK_EX)
        yield
    finally:
        os.close(fd)


def _node_manifest_bytes(out):
    try:
        return (out / "manifest.json").read_bytes()
    except FileNotFoundError:
        return None


def _node_file_stamp(path):
    stat = path.stat()
    return stat.st_size, stat.st_dev, stat.st_ino, stat.st_mtime_ns, stat.st_ctime_ns


def _publish_node(out, stage, pending, previous, reused):
    manifest = stage / "manifest.json"
    with _node_publish_lock(out):
        current = _node_manifest_bytes(out)
        if current != previous and current != manifest.read_bytes():
            raise FetchError(f"{out}/manifest.json changed during download; retry the fetch")
        # A partial fetch can restore the original manifest without
        # restoring every file. Rehash only cache hits that changed.
        for target, stamp, digest in reused:
            if _node_file_stamp(target) != stamp and _sha256(target) != digest:
                raise FetchError(f"{target} changed during download; retry the fetch")
        # Save the prior files before replacing any. Hard links do not
        # duplicate large streams. Fall back to copies on e.g. exFAT.
        backup = stage / ".previous"
        backup.mkdir()
        for target in pending:
            if target.exists():
                try:
                    os.link(target, backup / target.name)
                except OSError:
                    shutil.copy2(target, backup / target.name)
        replaced = []
        try:
            for target in pending:
                os.replace(stage / target.name, target)
                replaced.append(target)
            os.replace(manifest, out / "manifest.json")
        except OSError:
            for target in reversed(replaced):
                saved = backup / target.name
                if saved.exists():
                    os.replace(saved, target)
                else:
                    target.unlink()
            raise


def fetch_node(
    market: str,
    day: str,
    dest: str | os.PathLike[str],
    *,
    blocks: tuple[int, int] | None = None,
    base_url: str | os.PathLike[str] | None = None,
    timeout: float = 60,
    max_bytes: int | None = None,
) -> dict:
    """Fetch one archive of pseudonymized node data from a mirror or a
    directory: a market's blocks on one UTC day, in the layout
    ``scripts/build_dataset.py`` writes (docs/build-an-archive.md).
    hyperghost hosts no such archives (docs/dataset.md), so ``base_url`` is
    required. Returns the keyword arguments of
    :class:`hyperghost.NodeReplay`::

        paths = data.fetch_node("BTC", "2026-12-16", dest="hl-data", base_url=mirror)
        r = hyperghost.NodeReplay(**paths)   # every checkpoint checked on load

    ``blocks=(first, last)`` fetches only the checkpoint intervals that
    cover those blocks (an interval is 10,000 blocks, about 12 minutes),
    plus the checkpoints that bound them. The entire manifest layout is
    checked first. Files are returned in block order. ``base_url`` is a mirror: an
    ``https://`` URL or a local directory holding ``<market>-<day>/``
    archives as ``scripts/build_dataset.py`` writes them.

    Every file is checked against the SHA-256 and size in the archive's
    manifest (the manifest is not signed: it is as trustworthy as the mirror
    it came from); a file already in ``dest`` with the right SHA-256 is kept, so
    an interrupted fetch resumes. Files go to ``dest/<market>-<day>/``.
    Nothing is left half-written: each file is written to a temporary
    name and renamed once it checks out. Refreshes stage replacements until
    the selected files verify. A competing revision can require a retry.
    Paths refer to the current cache, so use separate destinations when
    reading different revisions concurrently.
    """
    base = base_url if base_url is not None else NODE_DATASET_URL
    if base is None:
        raise FetchError("hyperghost distributes no node dataset, so there is no default address: pass "
                         "base_url= a mirror URL or a directory of archives built with "
                         "scripts/build_dataset.py (docs/build-an-archive.md), or record your own "
                         "window (docs/record-a-node-window.md)")
    if not isinstance(market, str) or not market:
        raise ValueError(f"market must be a name such as 'BTC' or 'xyz:GOLD', not {market!r}")
    if not isinstance(day, str) or not re.fullmatch(r"\d{4}-\d{2}-\d{2}", day):
        raise ValueError(f"day must be a UTC date as 'YYYY-MM-DD', not {day!r}")
    name = f"{market.replace(':', '').lower()}-{day}"
    src = _Source(base, timeout, max_bytes)
    try:
        m = json.loads(src.read(f"{name}/manifest.json"))
    except FetchError as e:
        raise FetchError(f"no archive {name} at {src}: {e}") from e
    except ValueError as e:
        raise FetchError(f"{name}/manifest.json at {src} is not JSON ({e})") from e
    if not isinstance(m, dict):
        raise FetchError(f"{name}/manifest.json must be an object")
    if m.get("format") not in (_NODE_FORMAT, _OLD_NODE_FORMAT) or m.get("version") != 1:
        raise FetchError(f"{name}/manifest.json is format {m.get('format')!r} version {m.get('version')!r}; "
                         f"this hyperghost reads {_NODE_FORMAT!r} version 1: upgrade hyperghost")
    if type(m.get("sz_decimals")) is not int or not 0 <= m["sz_decimals"] <= 6:
        raise FetchError(f"{name}/manifest.json must give an integer sz_decimals from 0 to 6 for NodeReplay")
    if m.get("market") != market or m.get("day") != day:
        raise FetchError(f"{name}/manifest.json describes {m.get('market')!r} on {m.get('day')!r}, "
                         f"not {market!r} on {day!r}")
    files = _node_files(m, name)
    lo, hi = m["from_block"], m["to_block"]
    if blocks is not None:
        a, b = blocks
        if not (lo <= a <= b <= hi):
            raise ValueError(f"blocks={blocks!r} is outside the archive, which holds {lo}..={hi}")
        keep = [f for f in files if f["stream"] != "checkpoint" and f["from"] <= b and f["to"] >= a]
        first, last = min(f["from"] for f in keep) - 1, max(f["to"] for f in keep)
        keep += [f for f in files if f["stream"] == "checkpoint" and first <= f["height"] <= last]
        files = keep
    out = Path(dest) / name
    out.mkdir(parents=True, exist_ok=True)
    previous = _node_manifest_bytes(out)
    document = json.dumps(m, indent=1) + "\n"
    resuming = previous is None or previous == document.replace("\n", os.linesep).encode()
    pending, reused = [], []
    with tempfile.TemporaryDirectory(prefix=".download.", dir=out) as directory:
        stage = Path(directory)
        # On expansion, kit uses the diff file to discover each interval.
        # Complete its other streams and checkpoints before making it visible.
        downloads = sorted(files, key=lambda f: f["stream"] == "diffs") if previous else files
        for f in downloads:
            rel = f["path"]
            target = out / rel
            if target.exists():
                stamp = _node_file_stamp(target)
                if stamp[0] == f["bytes"] and _sha256(target) == f["sha256"]:
                    reused.append((target, stamp, f["sha256"]))
                    continue
            tmp = stage / rel
            h, n = hashlib.sha256(), 0
            with open(tmp, "wb") as fh:
                for chunk in src.chunks(f"{name}/{rel}"):
                    h.update(chunk)
                    n += len(chunk)
                    fh.write(chunk)
            if n != f["bytes"] or h.hexdigest() != f["sha256"]:
                raise FetchError(f"{name}/{rel}: got {n} bytes with SHA-256 {h.hexdigest()}, the manifest says "
                                 f"{f['bytes']} bytes with {f['sha256']}: the mirror is damaged or changed; "
                                 "try another base_url")
            # Preserve resumable downloads, without overwriting
            # another fetch's files or exposing part of a refresh.
            if resuming:
                with _node_publish_lock(out):
                    if not target.exists() and _node_manifest_bytes(out) == previous:
                        os.replace(tmp, target)
                        reused.append((target, _node_file_stamp(target), f["sha256"]))
                        continue
            pending.append(target)
        (stage / "manifest.json").write_text(document, encoding="utf-8")
        _publish_node(out, stage, pending, previous, reused)
    by = {s: [str(out / f["path"]) for f in files if f["stream"] == s] for s in _NODE_STREAMS}
    return {
        "diffs": by["diffs"],
        "fills": by["fills"],
        "statuses": by["statuses"] or None,
        "checkpoints": [str(out / f["path"]) for f in files if f["stream"] == "checkpoint"],
        "coin": market,
        "sz_decimals": m["sz_decimals"],
    }


def node_segments(paths: dict):
    """The archive :func:`fetch_node` returned, one checkpoint interval at a
    time: yields a verified :class:`hyperghost.NodeReplay` per interval, in
    order, for :func:`hyperghost.simulate_segments`, so a long archive needs
    the memory of one interval::

        paths = data.fetch_node("BTC", "2026-12-16", dest="hl-data", base_url=mirror)
        sim = hyperghost.simulate_segments(data.node_segments(paths), MyQuoter())
    """
    import hyperghost

    diffs, fills, cks = paths["diffs"], paths["fills"], paths["checkpoints"]
    statuses = paths.get("statuses")
    if not (len(diffs) == len(fills) == len(cks) - 1) or (statuses and len(statuses) != len(diffs)):
        raise ValueError("paths must hold one diffs, fills (and statuses) file per interval and one "
                         "checkpoint more, as fetch_node returns them")
    for i in range(len(diffs)):
        yield hyperghost.NodeReplay(diffs[i], fills[i], cks[i:i + 2], paths["coin"], paths["sz_decimals"],
                                   statuses=statuses[i] if statuses else None)


class _Source:
    """An https:// mirror or a local directory."""

    def __init__(self, base, timeout, max_bytes):
        self.base = os.fspath(base)
        if re.match(r"http://", self.base, re.I) and not re.match(
                r"http://(localhost|127\.0\.0\.1|\[::1\])(:\d+)?(/|$)", self.base, re.I):
            raise FetchError(f"{self.base}: use an https:// mirror; a plain http:// one can be changed in "
                             "transit, manifest and SHA-256s included (http:// is accepted only on "
                             "this machine: localhost)")
        self.url = re.match(r"https?://", self.base, re.I) is not None
        self.http = _Http(timeout, max_bytes) if self.url else None

    def __str__(self):
        return self.base

    def _where(self, rel):
        return self.base.rstrip("/") + "/" + rel if self.url else Path(self.base) / rel

    def chunks(self, rel):
        where = self._where(rel)
        if self.url:
            with self.http.open(where) as body:
                while True:
                    b = body.read()
                    if not b:
                        return
                    yield b
        try:
            fh = open(where, "rb")
        except OSError as e:
            raise FetchError(f"{where}: {e.strerror}") from e
        with fh:
            yield from iter(lambda: fh.read(_CHUNK), b"")

    def read(self, rel):
        return b"".join(self.chunks(rel))


def _check_existing(final, names, expect, writer="hyperghost.data.fetch_oxford"):
    """A set published by an earlier fetch of the same request: same schema,
    writer, window and source URLs, and files matching their SHA-256."""
    why = None
    try:
        m = json.loads((final / names["manifest"]).read_text(encoding="utf-8"))
        if type(m.get("schema")) is not int or m["schema"] != SCHEMA:
            why = f"manifest schema {m.get('schema')!r}, expected {SCHEMA}"
        elif m.get("written_by") not in (writer, writer.replace("hyperghost", "hl_replay")):  # as written up to 0.12.0
            why = f"written by {m.get('written_by')!r}"
        elif any(m.get(k) != expect[k] for k in ("coin", "date", "hour", "window_seconds")):
            why = "its manifest records another window"
        elif m.get("source", {}).get("urls") != expect["urls"]:
            why = f"fetched from {m.get('source', {}).get('urls')!r}, not from this base_url"
        # The files this request names: three of a market hour, one of
        # an hour of rejected orders.
        elif not all(_sha256(final / names[k]) == m[k]["sha256"] for k in names if k != "manifest"):
            why = "its files do not match the SHA-256 in its manifest"
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as e:
        why = f"its manifest or files cannot be read ({type(e).__name__}: {e})"
    if why:
        raise FetchError(f"{final} exists but cannot stand in for this request: {why}. Remove it and fetch "
                         "again (nothing was overwritten)")


def _set_default_modes(d):
    """Give a mkdtemp directory (0700) and its files the modes os.mkdir and
    open would have given them under the current umask."""
    mask = _current_umask(d.parent)
    for f in d.iterdir():
        os.chmod(f, 0o666 & ~mask)
    os.chmod(d, 0o777 & ~mask)


def _current_umask(parent) -> int:
    """The process umask, read without changing it (``os.umask`` would set
    it process-wide, racing other threads): from /proc on Linux, else from
    the mode ``os.mkdir`` gives a probe directory, made inside a
    private one so that no other user can swap it."""
    try:
        with open("/proc/self/status", encoding="ascii") as f:
            for line in f:
                if line.startswith("Umask:"):
                    return int(line.split()[1], 8)
    except (OSError, ValueError, IndexError):
        pass
    with tempfile.TemporaryDirectory(prefix=".umask.", dir=parent) as private:
        probe = Path(private) / "probe"
        os.mkdir(probe)
        return 0o777 & ~probe.stat().st_mode


def _parse_start(start: datetime | str) -> datetime:
    if isinstance(start, str):
        s = start.strip()
        if s.endswith(("Z", "z")):
            s = s[:-1] + "+00:00"
        try:
            start = datetime.fromisoformat(s)
        except ValueError:
            raise ValueError(f"start {start!r} is not an ISO 8601 time such as '2025-12-09T14:00Z'") from None
    elif not isinstance(start, datetime):
        raise TypeError(f"start must be a datetime or an ISO 8601 string, not {type(start).__name__}")
    if start.tzinfo is None:
        return start.replace(tzinfo=timezone.utc)
    return start.astimezone(timezone.utc)


def _validate(coin, start, minutes):
    avail = (f"the Oxford L4 dataset has {', '.join(OXFORD_COINS)} for every hour from "
             f"{OXFORD_FIRST_HOUR:%Y-%m-%dT%H:%MZ} to {OXFORD_LAST_HOUR:%Y-%m-%dT%H:%MZ} (UTC)")
    if not isinstance(coin, str) or coin.upper() not in OXFORD_COINS:
        july = (" The July 2026 dataset has it: fetch_july_2026."
                if isinstance(coin, str) and coin.upper() in JULY_2026_COINS else "")
        raise ValueError(f"no Oxford data for coin {coin!r}: {avail}.{july} Other markets need your own "
                         "node (docs/data.md)")
    coin = coin.upper()
    if isinstance(minutes, bool) or not isinstance(minutes, int) or not 1 <= minutes <= 60:
        raise ValueError(f"minutes must be an integer from 1 to 60, not {minutes!r}")
    t = _parse_start(start)
    if not OXFORD_FIRST_HOUR <= t <= OXFORD_LAST_HOUR + timedelta(minutes=59, seconds=59, microseconds=999_999):
        later = (" For July 2026 use fetch_july_2026; anything else after the priority-fee cutover "
                 f"({PRIORITY_FEES_FROM}) needs your own node (docs/data.md)." if t.year >= 2026 else "")
        raise ValueError(f"{t:%Y-%m-%dT%H:%M:%SZ} is outside the data: {avail}.{later}")
    if (t.minute, t.second, t.microsecond) != (0, 0, 0):
        raise ValueError(f"start {t:%Y-%m-%dT%H:%M:%SZ} must be the start of a UTC hour: the dataset's "
                         "book diffs carry no time, so a window starts at its hour file's start")
    bad = KNOWN_BAD_HOURS.get((t.strftime("%Y%m%d"), t.hour))
    if bad:
        raise ValueError(f"{t:%Y-%m-%dT%H:00Z} is a known-bad Oxford hour ({bad}: {_BAD_REASONS[bad]}; "
                         "docs/m9-hours.tsv); the same hour is faulty for BTC, ETH and SOL. Pick another hour")
    return coin, t, min(minutes * 60, MAX_WINDOW_SECONDS)


class _Http:
    """urllib with strict range checks; counts requests and bytes."""

    def __init__(self, timeout, max_bytes=None):
        self.timeout = timeout
        self.max_bytes = max_bytes
        self.requests = 0
        self.bytes = 0

    def open(self, url, byte_range=None):
        import urllib.error
        import urllib.request
        from http.client import HTTPException

        headers = {"User-Agent": "hyperghost-data/1"}
        if byte_range:
            headers["Range"] = f"bytes={byte_range[0]}-{byte_range[1]}"
        self.requests += 1
        try:
            resp = urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=self.timeout)
        except urllib.error.HTTPError as e:
            e.close()
            raise FetchError(f"{url}: HTTP {e.code} {e.reason}") from e
        except urllib.error.URLError as e:
            raise FetchError(f"{url}: {e.reason}") from e
        except (HTTPException, OSError) as e:
            raise FetchError(f"{url}: opening response failed ({type(e).__name__}: {e})") from e
        if byte_range:
            if resp.status != 206:
                resp.close()
                raise FetchError(f"{url}: the server ignored the Range header (HTTP {resp.status}); "
                                 "range reads are required")
            # Message.get returns only the first occurrence of a field.
            if hasattr(resp.headers, "get_all"):
                if len(resp.headers.get_all("Content-Range", [])) > 1:
                    resp.close()
                    raise FetchError(f"{url}: multiple Content-Range headers")
                lengths = resp.headers.get_all("Content-Length", [])
                if len({v.strip().lstrip("0") for v in lengths}) > 1:
                    resp.close()
                    raise FetchError(f"{url}: conflicting Content-Length headers")
            cr = resp.headers.get("Content-Range") or ""
            m = re.fullmatch(r"bytes (\d+)-(\d+)/(\d+|\*)", cr.strip(), re.ASCII | re.IGNORECASE)
            if (not m or (int(m.group(1)), int(m.group(2))) != tuple(byte_range)
                    or (m.group(3) != "*" and int(m.group(3)) <= byte_range[1])):
                resp.close()
                raise FetchError(f"{url}: asked for bytes {byte_range[0]}-{byte_range[1]}, the server "
                                 f"answered Content-Range {cr!r}")
        elif resp.status != 200:
            resp.close()
            raise FetchError(f"{url}: HTTP {resp.status}")
        size = byte_range[1] - byte_range[0] + 1 if byte_range else None
        return _Body(resp, self, url, size)

    def read_range(self, url, start, end):
        with self.open(url, (start, end)) as body:
            data = body.read_all()
        if len(data) != end - start + 1:
            raise FetchError(f"{url}: short range read at {start}: got {len(data)} of {end - start + 1} bytes")
        return data


class _Body:
    def __init__(self, resp, http, url, range_size=None):
        self.resp, self.http, self.url = resp, http, url
        n = resp.headers.get("Content-Length")
        self.expected = int(n) if n and n.strip().isdigit() else None
        if range_size is not None and n is not None and self.expected != range_size:
            resp.close()
            raise FetchError(f"{url}: Content-Length {n!r} disagrees with the {range_size}-byte range")
        self.probe_at = range_size if self.expected is None or getattr(resp, "chunked", False) else None
        self.got = 0
        from http.client import HTTPException

        self._errors = (HTTPException, OSError)

    def read(self, n=_CHUNK):
        if self.probe_at is None:
            return self._read(n)
        # A chunked or close-delimited 206 has no Content-Length to
        # enforce the range. Only probe for EOF if we need the last byte.
        left = self.probe_at - self.got
        if not left:
            return b""
        b = self._read(min(n, left))
        if self.got == self.probe_at and self._read(1):
            raise FetchError(f"{self.url}: body exceeds the {self.probe_at}-byte range")
        return b

    def _read(self, n):
        try:
            # Let a streaming reader finish its window inside the budget.
            # At the limit, one byte distinguishes EOF from an overrun.
            if self.http.max_bytes is not None:
                n = min(n, max(1, self.http.max_bytes - self.http.bytes))
            b = self.resp.read(n)
        except self._errors as e:
            raise FetchError(f"{self.url}: connection broke mid-body ({type(e).__name__}: {e})") from e
        if not b and n and self.expected is not None and self.got < self.expected:
            raise FetchError(f"{self.url}: body ended after {self.got} of {self.expected} bytes")
        self.got += len(b)
        self.http.bytes += len(b)
        if self.http.max_bytes is not None and self.http.bytes > self.http.max_bytes:
            raise FetchError(f"stopped after {self.http.bytes} bytes: more than max_bytes={self.http.max_bytes}")
        return b

    def read_all(self):
        out = bytearray()
        while True:
            b = self.read()
            if not b:
                return bytes(out)
            out += b

    def close(self):
        self.resp.close()

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()


def _tar_header(h):
    if len(h) < 512:
        raise FetchError("truncated tar header")
    # Decode just this block, including the checksum and ustar path
    # prefix. The July index reader treats ValueError as a wrong offset.
    import tarfile

    try:
        info = tarfile.TarInfo.frombuf(h, "utf-8", "surrogateescape")
    except tarfile.EOFHeaderError:
        return "", 0
    except tarfile.HeaderError as e:
        raise ValueError(f"invalid tar header: {e}") from e
    if info.size < 0:
        raise ValueError("negative tar member size")
    return info.name, info.size


def _find_tar_member(http, url, member):
    """Walk an uncompressed remote tar with 512-byte range reads."""
    off = 0
    for _ in range(_MAX_TAR_HOPS):
        name, size = _tar_header(http.read_range(url, off, off + 511))
        if not name:
            break
        if name == member:
            return off + 512, size
        off += 512 + (size + 511) // 512 * 512
    raise FetchError(f"member {member} not found in {url}")


class _Member:
    """A member's bytes read with a range request, checked for length."""

    def __init__(self, http, url, start, size):
        self.body = http.open(url, (start, start + size - 1))
        self.left = size
        self.url = url

    def read(self):
        if self.left == 0:
            return b""
        b = self.body.read(min(_CHUNK, self.left))
        if not b:
            raise FetchError(f"{self.url}: body ended {self.left} bytes short of the member")
        self.left -= len(b)
        return b

    def close(self):
        self.body.close()


class _Gz:
    """Incremental gunzip that tells a truncated member from a finished one."""

    def __init__(self, size=None, member="gzip"):
        self.remaining = size
        self.member = member
        self.d = zlib.decompressobj(16 + zlib.MAX_WBITS)

    def feed(self, b):
        # One tar entry may contain several gzip members, including a
        # boundary exactly between reads. Check the final member at EOF.
        # Zero padding after a member is not another one, as in gzip.
        if self.remaining is not None:
            self.remaining -= len(b)
        parts = []
        while b:
            if self.d.eof:
                b = b.lstrip(b"\0")
                if not b:
                    break
                self.d = zlib.decompressobj(16 + zlib.MAX_WBITS)
            parts.append(self.d.decompress(b))
            b = self.d.unused_data
        # A window may stop in this chunk, without another read at EOF.
        if self.remaining == 0:
            self.check_end(self.member)
        return b"".join(parts)

    def check_end(self, what):
        if not self.d.eof:
            raise FetchError(f"{what}: gzip member is truncated")


class _GzipOut:
    def __init__(self, path, level):
        self.fh = open(path, "wb")
        # mtime=0 and no filename make the bytes deterministic.
        try:
            self.gz = gzip.GzipFile(filename="", mode="wb", fileobj=self.fh, mtime=0, compresslevel=level)
        except BaseException:
            self.fh.close()
            raise

    def write(self, b):
        self.gz.write(b)

    def close(self):
        try:
            self.gz.close()
        finally:
            self.fh.close()


def _sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for b in iter(lambda: fh.read(1 << 20), b""):
            h.update(b)
    return h.hexdigest()


def _xz_chunks(chunks, name):
    """Yield nonempty chunks across XZ streams. Check EOF only on exhaustion."""
    import lzma

    xz = lzma.LZMADecompressor()
    padding = 0
    for chunk in chunks:
        while chunk:
            if xz.eof:
                # XZ stream padding is a multiple of four zero bytes.
                rest = chunk.lstrip(b"\0")
                padding += len(chunk) - len(rest)
                if not rest:
                    break
                if padding % 4:
                    raise FetchError(f"{name}: invalid xz padding")
                padding = 0
                chunk = rest
                xz = lzma.LZMADecompressor()
            while True:
                out = xz.decompress(chunk, max_length=_CHUNK)
                if out:
                    yield out
                if xz.eof or xz.needs_input:
                    break
                chunk = b""  # drain buffered input before the next read
            chunk = xz.unused_data
    if not xz.eof or padding % 4:
        raise FetchError(f"{name}: xz member is truncated")


class _XzTar:
    """Decompressed bytes of a streamed .tar.xz, read on demand."""

    def __init__(self, body):
        self.chunks = _xz_chunks(iter(body.read, b""), "order statuses")
        self.buf = bytearray()

    def _fill(self):
        chunk = next(self.chunks, None)
        if chunk is None:
            return False
        self.buf += chunk
        return True

    def take(self, n):
        """Up to n bytes; fewer only at the end of the stream."""
        while len(self.buf) < n and self._fill():
            pass
        out = bytes(self.buf[:n])
        del self.buf[:n]
        return out

    def skip(self, n):
        while n:
            if not self.buf and not self._fill():
                return False
            k = min(n, len(self.buf))
            del self.buf[:k]
            n -= k
        return True

    def some(self, limit):
        """At least one byte if any remain, at most limit."""
        # A short read may advance the XZ decoder without producing bytes.
        while not self.buf:
            if not self._fill():
                return b""
        out = bytes(self.buf[:limit])
        del self.buf[:limit]
        return out


def _stream_statuses(http, url, member, seconds, out_path, level):
    """Stream the coin's status archive to the hour's member and keep the window."""
    with closing(_GzipOut(out_path, level)) as out, closing(http.open(url)) as body:
        tar = _XzTar(body)
        while True:
            h = tar.take(512)
            if len(h) < 512:
                raise FetchError(f"{url}: archive ended before member {member}")
            name, size = _tar_header(h)
            if not name:
                raise FetchError(f"member {member} not found in {url}")
            if name == member:
                break
            if not tar.skip((size + 511) // 512 * 512):
                raise FetchError(f"{url}: archive ended before member {member}")
        gz = _Gz(size, member)
        remaining = size
        rec = b""
        st = {"records": 0, "opens": {}, "entered": {}, "entries": set(), "terminal": set(), "t_first": None, "cutoff": None}
        prev_ts = 0

        def write_run(start, end):
            if start == end:
                return
            if level == 0:
                # Stored DEFLATE blocks depend on the size of each write.
                for i in range(start, end, _RECORD.size):
                    out.write(rec[i:i + _RECORD.size])
            else:
                out.write(memoryview(rec)[start:end])

        while True:
            take = tar.some(min(remaining, _CHUNK))
            if not take:
                raise FetchError(f"{url}: stream ended before the window was covered")
            remaining -= len(take)
            rec += gz.feed(take)
            # Compress consecutive accepted records in one write, retaining
            # only the partial record between input chunks.
            start = 0
            end = len(rec) - len(rec) % _RECORD.size
            for i in range(0, end, _RECORD.size):
                f = _RECORD.unpack_from(rec, i)
                ts, status, sz, oid = f[0], f[3], f[6], f[7]
                if ts < prev_ts:
                    raise FetchError("order statuses are not sorted by ts; the window cut would be wrong")
                prev_ts = ts
                if st["t_first"] is None:
                    st["t_first"] = ts
                    st["cutoff"] = ts + int(seconds * 1e9)
                if ts >= st["cutoff"]:
                    write_run(start, i)
                    return st
                if status == 1:
                    st["opens"][oid] = ts
                if status not in _REJECTED:
                    st["records"] += 1
                    # What the window holds, to find where the diffs leave it.
                    if status in (1, 9):
                        # An open conditional order (isTrigger) is still off
                        # the book. Only status 9 dates its eventual new diff.
                        if status == 9 or not f[11]:
                            st["entries"].add(oid)
                            st["entered"][oid] = ts
                    elif status != 5 or sz & ((1 << 29) - 1) == 0:  # a partial fill is not the end
                        st["terminal"].add(oid)
                else:
                    write_run(start, i)
                    start = i + _RECORD.size
            write_run(start, end)
            rec = rec[end:]
            if remaining == 0:
                gz.check_end(member)
                raise FetchError(f"member {member} ended before the window was covered")


def _other_coin(line, want):
    # Only bypass JSON decoding when the coin itself has a single,
    # unescaped compact spelling. A compact time field alone proves nothing.
    return (
        want not in line
        and b'"coin":"' in line
        and b'\\' not in line
        and line.count(b'"coin"') == 1
    )


def _maker_oid(trade):
    """The resting order of a trade: `side` is the aggressor's side, and
    `side_info` lists the buyer, then the seller."""
    return trade["side_info"][1 if trade["side"] == "B" else 0]["oid"]


def _time_ns(iso):
    """Nanoseconds since the epoch of `2025-12-01T00:00:00.123456789` (UTC)."""
    whole, _, frac = iso.partition(".")
    date, clock = whole.split("T")
    y, mo, d = (int(x) for x in date.split("-"))
    h, mi, sec = (int(x) for x in clock.split(":"))
    secs = calendar.timegm((y, mo, d, h, mi, sec))
    return secs * 1_000_000_000 + int(frac.ljust(9, "0")[:9] or 0)


def _stream_trades(http, url, member, coin, cutoff, out_path, level):
    """Keep the member's coin trades before the cutoff, without trader fields.

    Trades before the window's first status are kept: an hour can open with
    a block that has a fill but no status (a TWAP slice). Also collects the
    resting oids of the coin's trades in the 30 s after the cutoff, which
    tell a fill past the window from one inside it.
    """
    start, size = _find_tar_member(http, url, member)
    with closing(_Member(http, url, start, size)) as src, closing(_GzipOut(out_path, level)) as out:
        gz = _Gz(size, member)
        buf = b""
        res = {"records": 0, "twap": 0, "fills": {}, "late": set(), "offset": start, "size": size}
        want = b'"coin":"' + coin.encode() + b'"'
        prev = 0
        while True:
            chunk = src.read()
            if not chunk:
                gz.check_end(member)
                if not buf:
                    break  # the member ended inside the window or the lookahead
                # JSON Lines permits a final record without a line terminator.
                buf += b"\n"
            else:
                buf += gz.feed(chunk)
            *lines, buf = buf.split(b"\n")
            for line in lines:
                m = _TIME.search(line) if _other_coin(line, want) else None
                # A nested timestamp may precede the actual trade time.
                if m and line.count(b'"time"') == 1:
                    t = _time_ns(m.group(1).decode())
                    if t < prev:
                        raise FetchError("trades are not sorted by time; the window cut would be wrong")
                    prev = t
                    if t >= cutoff + _LOOKAHEAD_NS:
                        return res
                    continue
                r = json.loads(line)
                t = _time_ns(r["time"])
                if t < prev:
                    raise FetchError("trades are not sorted by time; the window cut would be wrong")
                prev = t
                if t >= cutoff + _LOOKAHEAD_NS:
                    return res
                if t >= cutoff:
                    if r["coin"] == coin:
                        res["late"].add(_maker_oid(r))
                    continue
                if r["coin"] != coin:
                    continue
                kept = {k: r[k] for k in _TRADE_KEYS}
                kept["side_info"] = [{k: s[k] for k in _SIDE_INFO_KEYS} for s in r["side_info"]]
                res["twap"] += any(s["twap_id"] is not None for s in r["side_info"])
                oid = _maker_oid(r)
                res["fills"][oid] = res["fills"].get(oid, 0) + 1
                out.write(json.dumps(kept, separators=(",", ":")).encode() + b"\n")
                res["records"] += 1
        return res


def _stream_diffs(http, url, member, coin, max_open_oid, entries, terminal, fills, late, out_path, level):
    """Keep coin diffs up to the first one that happened past the window.

    Diffs carry no time and are in execution order. A `new` with no open or
    triggered status in the window, or a `remove` with no terminal status in
    it, happened past the window: the stream stops there. An `update` beyond
    the order's resting trades in the window, on an order that trades just
    past it, is taken as past the window only when nothing dated inside the
    window follows it before the stop: the cut then moves back to it.
    """
    start, size = _find_tar_member(http, url, member)
    stats = {"new": 0, "remove": 0, "update": 0, "non_monotone": 0, "last_new": 0}
    seen_new, preexisting = set(), set()

    max_new = 0

    def emit(kept, kind, oid):
        nonlocal max_new
        if kind == "new":
            # A triggered order can join last with an older oid.
            if oid <= max_new:
                stats["non_monotone"] += 1
            max_new = max(max_new, oid)
            stats["last_new"] = oid
            seen_new.add(oid)
        elif oid not in seen_new:
            preexisting.add(oid)
        stats[kind] += 1
        out.write(kept + b"\n")

    with closing(_Member(http, url, start, size)) as src, closing(_GzipOut(out_path, level)) as out:
        gz = _Gz(size, member)
        buf = b""
        want = b'"coin":"' + coin.encode() + b'"'
        updates = {}
        pending = None  # items from the first unmatched update since the last dated diff
        stop = None
        while stop is None:
            chunk = src.read()
            if not chunk:
                gz.check_end(member)
                if not buf:
                    raise FetchError(f"{url}: diff member ended before the window was covered")
                buf += b"\n"
            else:
                buf += gz.feed(chunk)
            *lines, buf = buf.split(b"\n")
            for line in lines:
                if _other_coin(line, want):
                    continue
                r = json.loads(line)
                if r["coin"] != coin:
                    continue
                d = r["raw_book_diff"]
                kind = d if isinstance(d, str) else next(iter(d))
                oid = r["oid"]
                if kind == "new" and (oid > max_open_oid or oid not in entries):
                    stop = "new"
                elif kind == "remove" and oid not in terminal:
                    stop = "remove"
                if stop:
                    break
                dated = kind != "update"
                if kind == "update":
                    updates[oid] = updates.get(oid, 0) + 1
                    dated = updates[oid] <= fills.get(oid, 0)
                    if not dated and oid in late and pending is None:
                        pending = []
                m = _USER.match(line)
                if m and next(iter(r)) == "user":
                    kept = b"{" + line[m.end():]
                else:
                    r.pop("user", None)
                    kept = json.dumps(r, separators=(",", ":")).encode()
                if dated and pending is not None:
                    for item in pending:
                        emit(*item)
                    pending = None
                if pending is not None:
                    pending.append((kept, kind, oid))
                else:
                    emit(kept, kind, oid)
        if pending is not None:
            stop = "update"
        return {
            "records": stats["new"] + stats["remove"] + stats["update"],
            "by_kind": {k: stats[k] for k in ("new", "remove", "update")},
            "non_monotone_new_oids": stats["non_monotone"],
            "oids_touched_before_new": len(preexisting),
            "last_new_oid": stats["last_new"],
            "stopped_at": stop,
            "offset": start,
            "size": size,
        }
