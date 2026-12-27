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

/// Reads the newest `replica_cmds` file on its own thread, from its end on.
pub(super) struct Rates {
    rx: Receiver<Result<BlockRates, String>>,
    /// The thread ends once this is gone.
    _alive: Arc<()>,
    wait: Duration,
    /// Rates by block, oldest first, back to one priority window before
    /// the block being applied.
    recent: VecDeque<BlockRates>,
    first: Option<u64>,
    last: Option<u64>,
    /// The feed was not there in time for a block: don't wait again until
    /// it has caught up.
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
            first: None,
            last: None,
            late: false,
            error: None,
        })
    }

    fn take(&mut self, r: Result<BlockRates, String>) {
        match r {
            Ok(b) => {
                self.first.get_or_insert(b.ts_ns);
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
        if self.last >= Some(ts_ns) {
            self.late = false;
        }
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
            .is_some_and(|b| b.ts_ns + 2 * ALO_PRIORITY_WINDOW_NS < ts_ns)
        {
            self.recent.pop_front();
        }
    }

    /// Whether the block of time `ts_ns` was read.
    pub fn covers(&self, ts_ns: u64) -> bool {
        self.first.is_some_and(|f| f <= ts_ns) && self.last >= Some(ts_ns)
    }

    /// The post-only rates of the block of time `ts_ns`, by oid, or `None`
    /// if it was not read. An oid missing from them paid nothing.
    pub fn alo(&self, ts_ns: u64) -> Option<Arc<FxHashMap<u64, u64>>> {
        if !self.covers(ts_ns) {
            return None;
        }
        let mut at = self.recent.iter().filter(|b| b.ts_ns == ts_ns);
        let first = at.next().map(|b| Arc::clone(&b.alo)).unwrap_or_default();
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
        self.covers(ts_ns).then(|| {
            self.recent
                .iter()
                .filter(|b| b.ts_ns == ts_ns)
                .find_map(|b| b.alo.get(&oid).copied())
                .unwrap_or(0)
        })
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

/// The newest entry of `dir` by `key`.
fn newest<K: Ord>(dir: &Path, key: impl Fn(&str) -> Option<K>) -> io::Result<Option<PathBuf>> {
    let mut best: Option<(K, PathBuf)> = None;
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        if let Some(k) = e.file_name().to_str().and_then(&key) {
            if best.as_ref().is_none_or(|(b, _)| k > *b) {
                best = Some((k, e.path()));
            }
        }
    }
    Ok(best.map(|(_, p)| p))
}

/// The newest `<start>/<date>/<height>` file under a `replica_cmds`
/// directory. Start times and dates sort as text, heights as numbers.
fn newest_file(root: &Path) -> io::Result<Option<PathBuf>> {
    let text = |n: &str| {
        n.starts_with(|c: char| c.is_ascii_digit())
            .then(|| n.to_owned())
    };
    let Some(start) = newest(root, text)? else {
        return Ok(None);
    };
    let Some(date) = newest(&start, text)? else {
        return Ok(None);
    };
    newest(&date, |n| n.parse::<u64>().ok())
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
            let new = newest_file(&self.root).map_err(|e| format!("replica_cmds: {e}"))?;
            if let Some(p) = new.filter(|p| self.file.as_ref().is_none_or(|(q, _)| q != p)) {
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
        while let Some(i) = b.iter().position(|&c| c == b'\n') {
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
                alo: Arc::new(
                    r.orders
                        .iter()
                        .filter(|(_, o)| o.rate > 0)
                        .map(|(&o, a)| (o, a.rate))
                        .collect(),
                ),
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
