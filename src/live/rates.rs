//! The priority rates of the blocks being read, from the `replica_cmds`
//! files the same node is writing ([`super::PriorityFeed`]).

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read as _, Seek as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use rustc_hash::FxHashMap;

use super::PriorityFeed;
use crate::priority::{AloRates, read_block};
use crate::sim::ALO_PRIORITY_WINDOW_NS;

/// How long the reader sleeps when the node wrote nothing.
const IDLE: Duration = Duration::from_millis(2);
/// How often it looks for the next file (one per 10,000 blocks).
const LOOK: Duration = Duration::from_millis(50);
/// Blocks read ahead of the book before the reader waits for it.
const AHEAD: usize = 4_096;

/// The rates of one block.
struct BlockRates {
    ts_ns: u64,
    alo: Arc<FxHashMap<u64, u64>>,
    ioc: FxHashMap<u64, u64>,
}

/// Reads the `replica_cmds` files on its own thread: the newest from its end
/// on, then every later file in turn.
pub(super) struct Rates {
    rx: Receiver<Result<BlockRates, String>>,
    /// The thread ends once this is gone.
    _alive: Arc<()>,
    wait: Duration,
    /// Rates by block, oldest first, back to one priority window before
    /// the block being applied.
    recent: VecDeque<BlockRates>,
    last: Option<u64>,
    /// The time of the block before the one being applied.
    prev: Option<u64>,
    /// The feed was not there in time for a block: don't wait again until
    /// it has caught up ([`Self::caught_up`]).
    late: bool,
    error: Option<String>,
}

impl Rates {
    pub fn open(cfg: &PriorityFeed) -> io::Result<Self> {
        let mut tail = ReplicaTail::new(&cfg.replica_cmds)?;
        let assets = cfg.assets.clone();
        let (tx, rx) = sync_channel(AHEAD);
        let alive = Arc::new(());
        let watch = Arc::downgrade(&alive);
        std::thread::Builder::new()
            .name("replica-cmds".into())
            .spawn(move || tail.run(&assets, &tx, &watch))?;
        Ok(Self {
            rx,
            _alive: alive,
            wait: cfg.wait,
            recent: VecDeque::new(),
            last: None,
            prev: None,
            late: false,
            error: None,
        })
    }

    fn take(&mut self, r: Result<BlockRates, String>) {
        if self.error.is_some() {
            return;
        }
        match r {
            Ok(b) => {
                // Each line is decoded separately, but both queue lookups
                // and IOC ranking combine all blocks with this timestamp.
                if self.last >= Some(b.ts_ns) {
                    for old in self.recent.iter().rev().filter(|old| old.ts_ns == b.ts_ns) {
                        let conflict = b
                            .alo
                            .iter()
                            .find(|&(oid, rate)| {
                                old.ioc.contains_key(oid)
                                    || old.alo.get(oid).is_some_and(|v| v != rate)
                            })
                            .or_else(|| {
                                b.ioc.iter().find(|&(oid, rate)| {
                                    old.alo.contains_key(oid)
                                        || old.ioc.get(oid).is_some_and(|v| v != rate)
                                })
                            });
                        if let Some((&oid, _)) = conflict {
                            self.error =
                                Some(format!("conflicting live priority records for oid {oid}"));
                            self.recent.retain(|old| old.ts_ns != b.ts_ns);
                            return;
                        }
                    }
                }
                self.last = self.last.max(Some(b.ts_ns));
                self.recent.push_back(b);
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// Read what has come, forget what is a window older than `ts_ns`, and,
    /// if `needed`, wait for the block of that time.
    pub fn advance(&mut self, ts_ns: u64, needed: bool) {
        while let Ok(r) = self.rx.try_recv() {
            self.take(r);
        }
        if self.caught_up(ts_ns) {
            self.late = false;
        }
        self.prev = Some(ts_ns);
        let end = Instant::now() + self.wait;
        while needed && !self.late && self.error.is_none() && self.last < Some(ts_ns) {
            match self
                .rx
                .recv_timeout(end.saturating_duration_since(Instant::now()))
            {
                Ok(r) => self.take(r),
                Err(RecvTimeoutError::Timeout) => self.late = true,
                Err(RecvTimeoutError::Disconnected) => {
                    self.error
                        .get_or_insert_with(|| "the replica_cmds reader ended".into());
                }
            }
        }
        while self
            .recent
            .front()
            .is_some_and(|b| ts_ns.saturating_sub(b.ts_ns) > 2 * ALO_PRIORITY_WINDOW_NS)
        {
            self.recent.pop_front();
        }
    }

    /// Whether a block of time `ts_ns` is worth waiting for again after the
    /// feed was late: its newest block is no more than one wait older than
    /// the block before this one. Being ahead of the view can't be the
    /// test: a node that writes a block's `replica_cmds` line a moment after
    /// its by-block lines is never ahead, and each of its lines still comes
    /// well inside the wait.
    fn caught_up(&self, ts_ns: u64) -> bool {
        let wait = u64::try_from(self.wait.as_nanos()).unwrap_or(u64::MAX);
        self.last
            .is_some_and(|l| l.saturating_add(wait) >= self.prev.unwrap_or(ts_ns))
    }

    /// The post-only rates of the block of time `ts_ns`, by oid, or `None`
    /// if it was not read. An oid missing from them paid nothing.
    pub fn alo(&self, ts_ns: u64) -> Option<Arc<FxHashMap<u64, u64>>> {
        let mut at = self.recent.iter().filter(|b| b.ts_ns == ts_ns);
        let first = Arc::clone(&at.next()?.alo);
        // Two blocks can share a time: their orders are looked up together.
        let mut rest = at.peekable();
        if rest.peek().is_none() {
            return Some(first);
        }
        let mut all = (*first).clone();
        for b in rest {
            all.extend(b.alo.iter().map(|(&o, &r)| (o, r)));
        }
        Some(Arc::new(all))
    }

    /// What the order `oid` added at `ts_ns` paid, `None` if unknown.
    pub fn alo_rate(&self, ts_ns: u64, oid: u64) -> Option<u64> {
        // A gap between two observed blocks gives no evidence of payment.
        let mut rate = None;
        for b in self.recent.iter().filter(|b| b.ts_ns == ts_ns) {
            if let Some(&paid) = b.alo.get(&oid) {
                return Some(paid);
            }
            rate = Some(0);
        }
        rate
    }

    /// The rates the IOC orders of the block of time `ts_ns` paid.
    pub fn ioc(&self, ts_ns: u64) -> FxHashMap<u64, u64> {
        self.recent
            .iter()
            .filter(|b| b.ts_ns == ts_ns)
            .flat_map(|b| b.ioc.iter().map(|(&o, &r)| (o, r)))
            .collect()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

/// Keep only eligible directory names before sorting, and build paths
/// only for the start times and dates we actually visit.
fn directories_from(dir: &Path, from: &str) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let name = entry?.file_name();
        if let Some(key) = name.to_str().filter(|s| *s >= from).and_then(text) {
            names.push(key);
        }
    }
    names.sort_unstable();
    Ok(names)
}

/// Startup chooses the last entry with the greatest key, just as a
/// stable sort followed by pop would.
fn newest<K: Ord>(dir: &Path, key: impl Fn(&str) -> Option<K>) -> io::Result<Option<PathBuf>> {
    let mut best = None;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if let Some(k) = entry.file_name().to_str().and_then(&key) {
            if best.as_ref().is_none_or(|(previous, _)| k >= *previous) {
                best = Some((k, entry));
            }
        }
    }
    Ok(best.map(|(_, entry)| entry.path()))
}

/// Keep the first entry at the lowest eligible numeric height. Read the
/// whole directory so a later entry or a directory error is never missed.
fn first_height(dir: &Path, after: Option<u64>) -> io::Result<Option<PathBuf>> {
    let mut best = None;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let Some(h) = entry.file_name().to_str().and_then(height) else {
            continue;
        };
        if Some(h) > after && best.as_ref().is_none_or(|(previous, _)| h < *previous) {
            best = Some((h, entry));
        }
    }
    Ok(best.map(|(_, entry)| entry.path()))
}

/// The name of a start-time or date directory. Both sort as text.
fn text(name: &str) -> Option<String> {
    name.starts_with(|c: char| c.is_ascii_digit())
        .then(|| name.to_owned())
}

/// The name of a file: the height of its first block.
fn height(name: &str) -> Option<u64> {
    name.parse().ok()
}

/// The newest `<start>/<date>/<height>` file under a `replica_cmds`
/// directory. Start times and dates sort as text, heights as numbers.
fn newest_file(root: &Path) -> io::Result<Option<PathBuf>> {
    let Some(start) = newest(root, text)? else {
        return Ok(None);
    };
    let Some(date) = newest(&start, text)? else {
        return Ok(None);
    };
    newest(&date, height)
}

/// The file the node wrote after `held` under a `replica_cmds` directory:
/// the next height of its date, or else the first file of the next date or
/// start time that has one. Not the newest: a reader that was held up
/// while two files came must not pass over the first of them, whose blocks
/// would then count as read with nobody paying.
fn next_file(root: &Path, held: &Path) -> io::Result<Option<PathBuf>> {
    let name = |p: Option<&Path>| p?.file_name()?.to_str().map(str::to_owned);
    let date_dir = held.parent();
    let at = (
        name(date_dir.and_then(Path::parent)),
        name(date_dir),
        name(Some(held)).as_deref().and_then(height),
    );
    let (Some(start), Some(date), Some(at)) = at else {
        return newest_file(root);
    };
    for s in directories_from(root, &start)? {
        let dir = root.join(&s);
        let lower = if s == start { date.as_str() } else { "" };
        for d in directories_from(&dir, lower)? {
            let after = (s == start && d == date).then_some(at);
            if let Some(path) = first_height(&dir.join(d), after)? {
                return Ok(Some(path));
            }
        }
    }
    Ok(None)
}

struct ReplicaTail {
    root: PathBuf,
    file: Option<(PathBuf, File)>,
    /// A line cut off so far.
    part: Vec<u8>,
    /// The bytes up to the next line end belong to a line whose start was
    /// not read.
    skip: bool,
}

impl ReplicaTail {
    fn new(root: &Path) -> io::Result<Self> {
        let mut t = Self {
            root: root.to_owned(),
            file: None,
            part: Vec::new(),
            skip: false,
        };
        if let Some(p) = newest_file(root)? {
            let mut f = File::open(&p)?;
            // Start one byte back: if it is a line end, the next line is
            // whole.
            let len = f.metadata()?.len();
            if len > 0 {
                f.seek(io::SeekFrom::Start(len - 1))?;
                t.skip = true;
            }
            t.file = Some((p, f));
        }
        Ok(t)
    }

    /// Read until the view is gone or the files can't be read.
    fn run(
        &mut self,
        assets: &[u32],
        tx: &SyncSender<Result<BlockRates, String>>,
        view: &Weak<()>,
    ) {
        let mut buf = vec![0; 1 << 20];
        let mut looked = Instant::now();
        while view.strong_count() > 0 {
            match self.step(&mut buf, &mut looked, assets, tx) {
                Ok(true) => {}
                Ok(false) => return,
                Err(e) => {
                    let _ = tx.send(Err(e));
                    return;
                }
            }
        }
    }

    /// One read. `Ok(false)` when the receiver is gone.
    fn step(
        &mut self,
        buf: &mut [u8],
        looked: &mut Instant,
        assets: &[u32],
        tx: &SyncSender<Result<BlockRates, String>>,
    ) -> Result<bool, String> {
        let n = match &mut self.file {
            Some((p, f)) => f
                .read(buf)
                .map_err(|e| format!("replica_cmds: {}: {e}", p.display()))?,
            None => 0,
        };
        if n > 0 {
            return self.lines(&buf[..n], assets, tx);
        }
        if looked.elapsed() >= LOOK {
            *looked = Instant::now();
            let new = match &self.file {
                Some((held, _)) => next_file(&self.root, held),
                None => newest_file(&self.root),
            }
            .map_err(|e| format!("replica_cmds: {e}"))?;
            if let Some(p) = new {
                // The last lines may have come between the read and the
                // look: read the old file to its end first.
                if let Some((_, f)) = &mut self.file {
                    let n = f.read(buf).map_err(|e| format!("replica_cmds: {e}"))?;
                    if n > 0 {
                        return self.lines(&buf[..n], assets, tx);
                    }
                }
                let f =
                    File::open(&p).map_err(|e| format!("replica_cmds: {}: {e}", p.display()))?;
                self.file = Some((p, f));
                self.part.clear();
                self.skip = false;
                return Ok(true);
            }
        }
        std::thread::sleep(IDLE);
        Ok(true)
    }

    fn lines(
        &mut self,
        mut b: &[u8],
        assets: &[u32],
        tx: &SyncSender<Result<BlockRates, String>>,
    ) -> Result<bool, String> {
        while let Some(i) = memchr::memchr(b'\n', b) {
            self.part.extend_from_slice(&b[..i]);
            b = &b[i + 1..];
            let line = std::mem::take(&mut self.part);
            if std::mem::take(&mut self.skip) || line.is_empty() {
                continue;
            }
            let mut r = AloRates::default();
            std::str::from_utf8(&line)
                .map_err(|e| e.to_string())
                .and_then(|l| read_block(l, assets, &mut r))
                .map_err(|e| {
                    format!(
                        "replica_cmds: {e} (the node must run with --replica-cmds-style \
                         actions-and-responses)"
                    )
                })?;
            let rates = BlockRates {
                ts_ns: r.last_ts_ns.unwrap_or(0),
                alo: Arc::new(r.orders.iter().map(|(&o, a)| (o, a.rate)).collect()),
                ioc: r.ioc,
            };
            if tx.send(Ok(rates)).is_err() {
                return Ok(false);
            }
        }
        self.part.extend_from_slice(b);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Block time between two blocks: 80 ms.
    const STEP: u64 = 80_000_000;

    fn rates(wait: Duration) -> (SyncSender<Result<BlockRates, String>>, Rates) {
        let (tx, rx) = sync_channel(AHEAD);
        let rates = Rates {
            rx,
            _alive: Arc::new(()),
            wait,
            recent: VecDeque::new(),
            last: None,
            prev: None,
            late: false,
            error: None,
        };
        (tx, rates)
    }

    fn block(ts_ns: u64) -> BlockRates {
        BlockRates {
            ts_ns,
            alo: Arc::default(),
            ioc: FxHashMap::default(),
        }
    }

    #[test]
    fn recent_priority_rates_survive_the_last_clock_tick() {
        let (tx, mut r) = rates(Duration::ZERO);
        let edge = u64::MAX - 2 * ALO_PRIORITY_WINDOW_NS;
        for ts in [edge - 1, edge, edge + 1, u64::MAX] {
            tx.send(Ok(block(ts))).unwrap();
        }
        r.advance(u64::MAX, false);
        assert!(r.alo(edge - 1).is_none());
        let (tx, mut latest) = rates(Duration::ZERO);
        tx.send(Ok(block(u64::MAX))).unwrap();
        latest.advance(u64::MAX - 1, false);
        assert!(latest.alo(u64::MAX).is_some());
        for ts in [edge, edge + 1, u64::MAX] {
            assert!(r.alo(ts).is_some());
        }
    }

    #[test]
    fn conflicting_live_rates_cannot_reprice_one_oid_at_the_same_time() {
        for (first_ioc, second_ioc) in [(false, false), (true, true), (true, false), (false, true)]
        {
            let (tx, mut r) = rates(Duration::ZERO);
            let send = |ioc, rate| {
                let mut b = block(STEP);
                if ioc {
                    b.ioc.insert(7, rate);
                } else {
                    Arc::make_mut(&mut b.alo).insert(7, rate);
                }
                tx.send(Ok(b)).unwrap();
            };
            send(first_ioc, 10);
            send(first_ioc, 10);
            r.advance(STEP, true);
            assert!(r.error().is_none());
            send(second_ioc, 5000);
            r.advance(STEP, true);
            assert!(r.error().is_some_and(|e| e.contains("oid 7")));
            assert!(r.alo(STEP).is_none());
            assert_eq!(r.alo_rate(STEP, 7), None);
            assert!(r.ioc(STEP).is_empty());
        }
    }

    #[test]
    fn distinct_live_orders_can_share_a_timestamp() {
        let (tx, mut r) = rates(Duration::ZERO);
        for oid in [7, 9] {
            let mut b = block(STEP);
            Arc::make_mut(&mut b.alo).insert(oid, 10);
            tx.send(Ok(b)).unwrap();
        }
        r.advance(STEP, true);
        assert_eq!(r.alo(STEP).unwrap().len(), 2);
        assert!(r.error().is_none());
    }

    #[test]
    fn skipped_replica_blocks_do_not_count_as_unpaid() {
        let (tx, mut r) = rates(Duration::ZERO);
        tx.send(Ok(block(STEP))).unwrap();
        tx.send(Ok(block(3 * STEP))).unwrap();
        r.advance(2 * STEP, true);
        assert!(r.alo(2 * STEP).is_none());
        assert_eq!(r.alo_rate(2 * STEP, 7), None);
        assert_eq!(r.alo_rate(STEP, 7), Some(0));
        let mut late = block(2 * STEP);
        Arc::make_mut(&mut late.alo).insert(7, 42);
        tx.send(Ok(late)).unwrap();
        r.advance(3 * STEP, true);
        assert_eq!(r.alo(2 * STEP).unwrap()[&7], 42);
        assert_eq!(r.alo_rate(2 * STEP, 7), Some(42));
    }

    /// A node may write a block's `replica_cmds` line a moment after its
    /// by-block lines, so the feed is never ahead of the view. After one
    /// block whose line came too late, such a feed is waited for again.
    #[test]
    fn a_feed_that_trails_the_blocks_is_waited_for_again_after_a_late_block() {
        // A wait shorter than a block: only the block before counts.
        let (tx, mut r) = rates(Duration::from_millis(20));
        tx.send(Ok(block(STEP))).unwrap();
        r.advance(STEP, true);
        assert!(r.alo(STEP).is_some() && !r.late);
        // The line of block 2 does not come within the wait.
        r.advance(2 * STEP, true);
        assert!(r.late && r.alo(2 * STEP).is_none());
        // It comes after that. Block 3 is applied before its own line is
        // there, as every block is with this node.
        tx.send(Ok(block(2 * STEP))).unwrap();
        r.advance(3 * STEP, false);
        assert!(
            !r.late,
            "the feed has the block before this one, as it did before the late block"
        );
    }

    /// A feed that is further behind than the wait is not waited for:
    /// every block would wait in vain and the view would fall behind.
    #[test]
    fn a_feed_far_behind_is_not_waited_for() {
        let (_tx, mut r) = rates(Duration::from_millis(200));
        (r.last, r.prev) = (Some(STEP), Some(5 * STEP));
        assert!(!r.caught_up(6 * STEP));
        // Within one wait of the block before: 160 ms behind it.
        r.last = Some(3 * STEP);
        assert!(r.caught_up(6 * STEP));
        // Nothing read yet.
        r.last = None;
        assert!(!r.caught_up(6 * STEP));
    }

    fn line(second: u32) -> String {
        format!(
            "{{\"abci_block\":{{\"time\":\"2026-12-16T19:00:{second:02}\",\
             \"signed_action_bundles\":[]}},\"resps\":{{\"Full\":[]}}}}\n"
        )
    }

    /// Read until `n` blocks came, and give the second of each block time.
    fn read(
        tail: &mut ReplicaTail,
        tx: &SyncSender<Result<BlockRates, String>>,
        rx: &Receiver<Result<BlockRates, String>>,
        n: usize,
    ) -> Vec<u64> {
        let mut buf = vec![0; 1 << 16];
        let mut looked = Instant::now();
        let mut seconds = Vec::new();
        let until = Instant::now() + Duration::from_secs(20);
        while seconds.len() < n && Instant::now() < until {
            assert_eq!(tail.step(&mut buf, &mut looked, &[5], tx), Ok(true));
            while let Ok(b) = rx.try_recv() {
                seconds.push(b.unwrap().ts_ns / 1_000_000_000 % 60);
            }
        }
        seconds
    }

    #[test]
    fn successors_follow_numeric_heights_and_reset_at_each_boundary() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for day in ["1/01", "2/02", "2/03", "2/04", "3/01", "4/00"] {
            std::fs::create_dir_all(root.join(day)).unwrap();
        }
        for name in [
            "1/01/999",
            "2/02/100",
            "2/02/10",
            "2/02/9",
            "2/02/8",
            "2/02/11.tmp",
            "2/02/18446744073709551616",
            "2/03/partial",
            "2/04/0",
            "3/01/2",
            "4/00/10",
            "4/00/9",
        ] {
            std::fs::write(root.join(name), []).unwrap();
        }
        assert_eq!(newest_file(root).unwrap(), Some(root.join("4/00/10")));
        let mut held = root.join("2/02/9");
        // Retention may remove the open file while the tail still holds its path.
        std::fs::remove_file(&held).unwrap();
        for successor in [
            "2/02/10", "2/02/100", "2/04/0", "3/01/2", "4/00/9", "4/00/10",
        ] {
            let expected = root.join(successor);
            assert_eq!(next_file(root, &held).unwrap().as_ref(), Some(&expected));
            held = expected;
        }
        assert_eq!(next_file(root, &held).unwrap(), None);
        assert_eq!(next_file(root, &root.join("bad")).unwrap(), Some(held));
    }

    #[test]
    fn height_selection_does_not_depend_on_creation_order() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for h in (0..257).map(|i| (i * 103) % 257) {
            std::fs::write(dir.join(h.to_string()), []).unwrap();
        }
        for h in 0..256 {
            assert_eq!(
                first_height(dir, Some(h)).unwrap(),
                Some(dir.join((h + 1).to_string()))
            );
        }
        assert_eq!(first_height(dir, Some(u64::MAX)).unwrap(), None);
    }

    /// The reader was held up at the end of a file while the node finished
    /// it and wrote two more. It reads all three in turn. Going straight to
    /// the newest would leave the middle file unread.
    #[test]
    fn a_file_that_is_no_longer_the_newest_is_still_read() {
        let root =
            std::env::temp_dir().join(format!("hyperghost-rates-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let day = root.join("2026-12-12T08-03-58Z/20261216");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(day.join("1260150000"), line(1)).unwrap();
        let mut tail = ReplicaTail::new(&root).unwrap();
        let (tx, rx) = sync_channel(AHEAD);

        std::fs::write(day.join("1260150000"), line(1) + &line(2)).unwrap();
        std::fs::write(day.join("1260160000"), line(3)).unwrap();
        std::fs::write(day.join("1260170000"), line(4)).unwrap();
        assert_eq!(read(&mut tail, &tx, &rx, 3), [2, 3, 4]);

        // The next day's first file, and one after the node started again,
        // follow: a lower height in a later directory is still later.
        let next_day = root.join("2026-12-12T08-03-58Z/20261217");
        let restarted = root.join("2026-12-17T01-00-00Z/20261217");
        std::fs::create_dir_all(&next_day).unwrap();
        std::fs::create_dir_all(&restarted).unwrap();
        std::fs::write(restarted.join("1260190000"), line(6)).unwrap();
        std::fs::write(next_day.join("1260180000"), line(5)).unwrap();
        assert_eq!(read(&mut tail, &tx, &rx, 2), [5, 6]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
