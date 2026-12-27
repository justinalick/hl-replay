//! A fake node for trying live mode without one (`hyperghost live --demo`).
//!
//! [`Demo`] plays a recorded node fixture (a flat directory of
//! `*_node_raw_book_diffs.jsonl.gz`, `*_node_fills.jsonl.gz`, optionally
//! `*_node_order_statuses.jsonl.gz`, and `*_l4_checkpoint.json*` files
//! named by height, as the bundled fixtures are) into a temporary
//! directory laid out as a node writes it
//! (`node_<stream>_by_block/hourly/<YYYYMMDD>/<H>`), block by block, at
//! the pace of the recorded block times (or `speed` times faster). Each
//! line's `local_time` is set to the moment it is written, as the node
//! sets it, so latency figures are real. The first checkpoint is there
//! from the start; each later one is dropped in once the writer has
//! written its block, as `compute-l4-snapshots` would produce it. The
//! directory is removed when the [`Demo`] is dropped.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::LiveConfig;
use crate::node;
use crate::num::Scale;
use crate::source::height_in_name;

/// Longest pause between two blocks, whatever the recording says.
const MAX_GAP: Duration = Duration::from_secs(2);

/// A fake node writing a recorded fixture; see the module docs.
pub struct Demo {
    dir: PathBuf,
    first: u64,
    last: u64,
    written: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    writer: Option<JoinHandle<io::Result<()>>>,
}

struct Stream {
    name: &'static str,
    lines: Vec<String>,
}

fn find(fixture: &Path, suffix: &str) -> io::Result<Option<PathBuf>> {
    let mut hits: Vec<PathBuf> = fs::read_dir(fixture)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().ends_with(suffix))
        })
        .collect();
    hits.sort();
    match hits.len() {
        0 | 1 => Ok(hits.pop()),
        _ => Err(io::Error::other(format!(
            "{}: more than one *{suffix}",
            fixture.display()
        ))),
    }
}

fn read_lines(p: &Path) -> io::Result<Vec<String>> {
    let mut out = Vec::new();
    for l in node::open(p).map_err(io::Error::other)?.lines() {
        let l = l?;
        if !l.trim().is_empty() {
            out.push(l);
        }
    }
    Ok(out)
}

/// `block_number` and `block_time` (ns) of a by-block line.
fn block_of(line: &str) -> io::Result<(u64, u64)> {
    #[derive(serde::Deserialize)]
    struct H<'a> {
        block_number: u64,
        #[serde(borrow)]
        block_time: &'a str,
    }
    let h: H<'_> = serde_json::from_str(line).map_err(io::Error::other)?;
    let t = node::parse_time_ns(h.block_time).map_err(io::Error::other)?;
    Ok((h.block_number, t))
}

/// Civil date (year, month, day) of a day count since 1970-01-01
/// (H. Hinnant's algorithm).
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// `t` (ns since the epoch, UTC) as the node writes `local_time`.
#[must_use]
pub fn local_time(t: u64) -> String {
    let secs = t / 1_000_000_000;
    let (y, m, d) = civil(i64::try_from(secs / 86_400).unwrap_or(0));
    let rem = secs % 86_400;
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:09}",
        rem / 3_600,
        rem / 60 % 60,
        rem % 60,
        t % 1_000_000_000
    )
}

/// The node's hourly file path parts of block time `t`: `YYYYMMDD`, hour.
fn hour_path(t: u64) -> (String, u64) {
    let secs = t / 1_000_000_000;
    let (y, m, d) = civil(i64::try_from(secs / 86_400).unwrap_or(0));
    (format!("{y:04}{m:02}{d:02}"), secs % 86_400 / 3_600)
}

fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
}

/// The line with its `local_time` set to now (added if missing).
fn restamp(line: &str) -> String {
    let now = local_time(now_ns());
    if let Some(i) = line.find("\"local_time\":\"") {
        let start = i + 14;
        if let Some(len) = line[start..].find('"') {
            return format!("{}{now}{}", &line[..start], &line[start + len..]);
        }
    }
    format!("{{\"local_time\":\"{now}\",{}", &line[1..])
}

fn append(path: &Path, text: &str) -> io::Result<()> {
    if let Some(d) = path.parent() {
        fs::create_dir_all(d)?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(text.as_bytes())
}

fn load_streams(fixture: &Path) -> io::Result<Vec<Stream>> {
    let need = |s: &str| {
        find(fixture, s)?.ok_or_else(|| {
            io::Error::other(format!("{}: no *{s} (a node fixture)", fixture.display()))
        })
    };
    let mut streams = vec![
        Stream {
            name: "raw_book_diffs",
            lines: read_lines(&need("_node_raw_book_diffs.jsonl.gz")?)?,
        },
        Stream {
            name: "fills",
            lines: read_lines(&need("_node_fills.jsonl.gz")?)?,
        },
    ];
    if let Some(p) = find(fixture, "_node_order_statuses.jsonl.gz")? {
        streams.push(Stream {
            name: "order_statuses",
            lines: read_lines(&p)?,
        });
    }
    Ok(streams)
}

/// The fixture's checkpoint files by height, lowest first.
fn checkpoint_files(fixture: &Path) -> io::Result<Vec<(u64, PathBuf)>> {
    let mut cks: Vec<(u64, PathBuf)> = fs::read_dir(fixture)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.to_string_lossy().contains("_l4_checkpoint.json"))
        .filter_map(|p| Some((height_in_name(&p)?, p)))
        .collect();
    cks.sort();
    Ok(cks)
}

impl Demo {
    /// Start writing `fixture` into a new temporary directory, at the
    /// recorded pace times `speed` (1 = real time). The first block is
    /// written before this returns.
    ///
    /// # Errors
    ///
    /// When the fixture lacks diffs, fills or a checkpoint, its streams
    /// do not line up block for block, or a file cannot be read or
    /// written.
    pub fn start(fixture: &Path, speed: f64) -> io::Result<Self> {
        let streams = load_streams(fixture)?;
        let n = streams[0].lines.len();
        if n == 0 || streams.iter().any(|s| s.lines.len() != n) {
            return Err(io::Error::other(
                "the fixture's streams do not have one line per block each",
            ));
        }
        let blocks: Vec<(u64, u64)> = streams[0]
            .lines
            .iter()
            .map(|l| block_of(l))
            .collect::<io::Result<_>>()?;
        let (first, last) = (blocks[0].0, blocks[n - 1].0);
        if blocks.windows(2).any(|w| w[1].0 != w[0].0 + 1) {
            return Err(io::Error::other("the fixture skips blocks"));
        }
        let times: Vec<u64> = blocks.iter().map(|b| b.1).collect();
        let mut cks = checkpoint_files(fixture)?;
        let Some(seed_at) = cks.iter().position(|(h, _)| *h + 1 == first) else {
            return Err(io::Error::other(format!(
                "{}: no checkpoint at block {} (the block before the first)",
                fixture.display(),
                first - 1
            )));
        };
        let dir = std::env::temp_dir().join(format!(
            "hyperghost-demo-{}-{}",
            std::process::id(),
            now_ns()
        ));
        let ckdir = dir.join("checkpoints");
        fs::create_dir_all(&ckdir)?;
        let copy_ck = move |p: &Path| -> io::Result<()> {
            let name = p.file_name().unwrap_or_default();
            // Write under another name, then rename: a reader never sees
            // half a checkpoint.
            let tmp = ckdir.join(".partial");
            fs::copy(p, &tmp)?;
            fs::rename(&tmp, ckdir.join(name))
        };
        copy_ck(&cks[seed_at].1)?;
        let later: Vec<(u64, PathBuf)> = cks.split_off(seed_at + 1);
        let root = dir.clone();
        let write = move |i: usize| -> io::Result<()> {
            let (date, hour) = hour_path(blocks[i].1);
            for s in &streams {
                let p = root.join(format!("node_{}_by_block/hourly/{date}/{hour}", s.name));
                append(&p, &format!("{}\n", restamp(&s.lines[i])))?;
            }
            Ok(())
        };
        write(0)?;
        let written = Arc::new(AtomicU64::new(first));
        let stop = Arc::new(AtomicBool::new(false));
        let speed = if speed.is_finite() && speed > 0.0 {
            speed
        } else {
            1.0
        };
        let writer = {
            let (written, stop) = (Arc::clone(&written), Arc::clone(&stop));
            std::thread::spawn(move || -> io::Result<()> {
                let mut later = later.into_iter().peekable();
                let mut due = Instant::now();
                for i in 1..n {
                    let gap = Duration::from_nanos(times[i].saturating_sub(times[i - 1]))
                        .min(MAX_GAP)
                        .div_f64(speed);
                    due += gap;
                    std::thread::sleep(due.saturating_duration_since(Instant::now()));
                    if stop.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    write(i)?;
                    let b = first + i as u64;
                    written.store(b, Ordering::Release);
                    while let Some((_, p)) = later.next_if(|(h, _)| *h <= b) {
                        copy_ck(&p)?;
                    }
                }
                Ok(())
            })
        };
        Ok(Self {
            dir,
            first,
            last,
            written,
            stop,
            writer: Some(writer),
        })
    }

    /// The node data directory being written (give it to [`LiveConfig`]).
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.dir
    }

    /// The checkpoint directory.
    #[must_use]
    pub fn checkpoints(&self) -> PathBuf {
        self.dir.join("checkpoints")
    }

    /// Live settings for this demo and `markets`.
    #[must_use]
    pub fn config(&self, markets: &[(&str, Scale)]) -> LiveConfig {
        LiveConfig::new(self.root(), self.checkpoints(), markets)
    }

    /// First and last block of the recording.
    #[must_use]
    pub fn blocks(&self) -> (u64, u64) {
        (self.first, self.last)
    }

    /// Last block written so far.
    #[must_use]
    pub fn written(&self) -> u64 {
        self.written.load(Ordering::Acquire)
    }

    /// True once every block is written, or the writer failed or stopped.
    #[must_use]
    pub fn finished(&self) -> bool {
        self.writer.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Stop writing and wait for the writer; its error, if it failed.
    ///
    /// # Errors
    ///
    /// What the writer failed on.
    pub fn stop(&mut self) -> io::Result<()> {
        self.stop.store(true, Ordering::Release);
        match self.writer.take().map(JoinHandle::join) {
            Some(Ok(r)) => r,
            Some(Err(_)) => Err(io::Error::other("the demo writer panicked")),
            None => Ok(()),
        }
    }
}

impl Drop for Demo {
    fn drop(&mut self) {
        let _ = self.stop();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_time_is_the_node_format() {
        assert_eq!(local_time(0), "1970-01-01T00:00:00.000000000");
        // 2026-12-16T19:16:30.966113088, a block time in the SOL fixture.
        let t = node::parse_time_ns("2026-12-16T19:16:30.966113088").unwrap();
        assert_eq!(local_time(t), "2026-12-16T19:16:30.966113088");
        assert_eq!(hour_path(t), ("20261216".to_owned(), 19));
        let t = node::parse_time_ns("2024-02-29T23:59:59.000000001").unwrap();
        assert_eq!(local_time(t), "2024-02-29T23:59:59.000000001");
    }

    #[test]
    fn restamp_replaces_or_adds_local_time() {
        let a = restamp(r#"{"local_time":"2026-12-16T19:16:31.215075875","block_number":1}"#);
        assert!(a.starts_with(r#"{"local_time":""#) && a.ends_with(r#"","block_number":1}"#));
        assert!(!a.contains("2026-12-16T19:16:31.215075875"));
        let b = restamp(r#"{"block_number":1}"#);
        assert!(b.starts_with(r#"{"local_time":""#) && b.ends_with(r#"","block_number":1}"#));
    }
}
