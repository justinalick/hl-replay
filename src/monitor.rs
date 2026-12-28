//! Health check and Prometheus metrics for a running [`Live`] view
//! (`hyperghost live --metrics`, `hyperghost serve --metrics`).
//!
//! [`Monitor`] answers `GET /healthz` and `GET /metrics` over plain HTTP
//! from its own thread, so it still answers when the read loop hangs, and
//! says so. The loop hands it the current state with [`Monitor::update`]
//! after each [`Live::poll`].
//!
//! `/healthz` is 200 only when the books are served, the loop is running,
//! and the newest block's own time is less than
//! [`MonitorConfig::max_age`] ago. That last test covers a node that
//! stopped, a node that fell behind the chain, and a reader still catching
//! up: a book can be exact and still too old to act on.

use std::fmt::Write as _;
use std::io::{self, Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::live::{Health, Histogram, Live};

/// Where to listen and what counts as healthy.
#[derive(Clone, Debug)]
pub struct MonitorConfig {
    /// Address to listen on, such as `127.0.0.1:9184`.
    pub listen: String,
    /// Unhealthy when the newest block's time is further back than this.
    /// A node runs behind the chain, so this includes the node's own lag.
    pub max_age: Duration,
    /// Unhealthy when the read loop has not called [`Monitor::update`] for
    /// this long.
    pub max_silence: Duration,
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:9184".into(),
            max_age: Duration::from_secs(120),
            max_silence: Duration::from_secs(30),
        }
    }
}

/// What the loop last handed over.
struct State {
    updated: Instant,
    rendered: Option<Instant>,
    /// Why no book is served, or `None` when it is.
    stopped: Option<String>,
    head_ts: Option<u64>,
    text: String,
}

/// The endpoint. See the module docs.
pub struct Monitor {
    state: Arc<Mutex<State>>,
    addr: SocketAddr,
}

/// How often the metrics text is rebuilt.
const RENDER_EVERY: Duration = Duration::from_millis(250);
/// Time one request may take, and the longest request head read.
const REQUEST_TIME: Duration = Duration::from_secs(2);
const REQUEST_BYTES: usize = 8 << 10;

impl Monitor {
    /// Listen on [`MonitorConfig::listen`] and answer from a new thread,
    /// which runs until the process ends.
    ///
    /// # Errors
    ///
    /// When the address cannot be bound.
    pub fn bind(cfg: MonitorConfig) -> io::Result<Self> {
        let listener = TcpListener::bind(&cfg.listen)?;
        let addr = listener.local_addr()?;
        let state = Arc::new(Mutex::new(State {
            updated: Instant::now(),
            rendered: None,
            stopped: Some("starting".into()),
            head_ts: None,
            text: String::new(),
        }));
        let shared = Arc::clone(&state);
        std::thread::Builder::new()
            .name("monitor".into())
            .spawn(move || {
                for s in listener.incoming() {
                    match s {
                        // One at a time: a request is bounded in time and size.
                        Ok(s) => drop(answer(s, &shared, &cfg)),
                        // Out of file descriptors, say: don't spin on it.
                        Err(_) => std::thread::sleep(Duration::from_millis(100)),
                    }
                }
            })?;
        Ok(Self { state, addr })
    }

    /// The address listened on (useful with port 0).
    #[must_use]
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Hand over the state of `live`, and metrics of the caller's own in
    /// `extra` (Prometheus text, whole lines). Cheap to call after every
    /// poll: the text is rebuilt at most four times a second.
    pub fn update(&self, live: &Live, extra: impl FnOnce(&mut String)) {
        let now = Instant::now();
        let stopped = match live.health() {
            Health::Serving { .. } => None,
            Health::Resyncing { reason, .. } => Some(reason),
        };
        let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        s.updated = now;
        s.head_ts = live.head().map(|h| h.1);
        if s.stopped.as_ref() != stopped {
            s.stopped = stopped.cloned();
        }
        if s.rendered
            .is_some_and(|t| now.duration_since(t) < RENDER_EVERY)
        {
            return;
        }
        s.rendered = Some(now);
        s.text.clear();
        render(live, &mut s.text);
        extra(&mut s.text);
    }
}

fn seconds(ns: u64) -> f64 {
    Duration::from_nanos(ns).as_secs_f64()
}

/// Seconds from time `ts_ns` (since 1970) to now, 0 if it is ahead.
fn age(ts_ns: u64) -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .saturating_sub(Duration::from_nanos(ts_ns))
}

/// One metric with its `# HELP` and `# TYPE` lines. `labels` is empty or
/// `{name="value"}`.
pub(crate) fn metric(
    out: &mut String,
    name: &str,
    kind: &str,
    help: &str,
    values: impl IntoIterator<Item = (String, f64)>,
) {
    let _ = writeln!(out, "# HELP {name} {help}\n# TYPE {name} {kind}");
    for (labels, v) in values {
        let _ = writeln!(out, "{name}{labels} {v}");
    }
}

fn one(v: f64) -> [(String, f64); 1] {
    [(String::new(), v)]
}

#[allow(clippy::cast_precision_loss)] // counts shown as Prometheus floats
fn histogram(out: &mut String, name: &str, help: &str, h: &Histogram) {
    let _ = writeln!(out, "# HELP {name} {help}\n# TYPE {name} histogram");
    for (le, n) in h.cumulative() {
        let _ = match le {
            Some(ns) => writeln!(out, "{name}_bucket{{le=\"{}\"}} {n}", seconds(ns)),
            None => writeln!(out, "{name}_bucket{{le=\"+Inf\"}} {n}"),
        };
    }
    let _ = writeln!(
        out,
        "{name}_sum {}\n{name}_count {}",
        seconds(h.sum_ns()),
        h.count()
    );
}

/// Resident memory from `/proc/self/status` (Linux only).
fn resident_bytes() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let kb = s.lines().find_map(|l| l.strip_prefix("VmRSS:"))?;
    kb.trim()
        .strip_suffix("kB")?
        .trim()
        .parse::<u64>()
        .ok()
        .map(|k| k * 1024)
}

#[allow(clippy::cast_precision_loss, clippy::too_many_lines)] // one entry per metric
fn render(live: &Live, out: &mut String) {
    let mut gauge = |name: &str, help: &str, v: f64| metric(out, name, "gauge", help, one(v));
    gauge(
        "hyperghost_serving",
        "1 while verified books are served, 0 while waiting for a checkpoint.",
        f64::from(u8::from(matches!(live.health(), Health::Serving { .. }))),
    );
    if let Some((head, ts)) = live.head() {
        gauge("hyperghost_head_block", "Newest block read.", head as f64);
        gauge(
            "hyperghost_head_block_time_seconds",
            "Block time of the newest block, Unix seconds. time() minus this is how old the books are.",
            seconds(ts),
        );
    }
    if let Health::Serving { verified } = live.health() {
        gauge(
            "hyperghost_verified_block",
            "Block of the last checkpoint the books matched.",
            *verified as f64,
        );
    }
    if let Some(n) = live.blocks_since_verified() {
        gauge(
            "hyperghost_blocks_since_verified",
            "Blocks applied since then, checked by the book's own rules only.",
            n as f64,
        );
    }
    if let Some(d) = live.since_last_block() {
        gauge(
            "hyperghost_since_last_block_seconds",
            "Time since a block was last read.",
            d.as_secs_f64(),
        );
    }
    if let Some(b) = resident_bytes() {
        gauge(
            "process_resident_memory_bytes",
            "Resident memory size in bytes.",
            b as f64,
        );
    }
    let stats = live.stats();
    let c = live.counts();
    let mut counter = |name: &str, help: &str, v: u64| {
        metric(out, name, "counter", help, one(v as f64));
    };
    counter("hyperghost_blocks_total", "Blocks read.", stats.blocks);
    counter(
        "hyperghost_events_total",
        "Book events decoded.",
        stats.events,
    );
    counter(
        "hyperghost_seeds_total",
        "Times the books were seeded from a checkpoint.",
        c.seeded,
    );
    counter(
        "hyperghost_checkpoints_matched_total",
        "Checkpoints the books matched, queue order included.",
        c.verified,
    );
    counter(
        "hyperghost_checkpoint_mismatches_total",
        "Checkpoints the books differed from.",
        c.mismatches,
    );
    counter(
        "hyperghost_stops_total",
        "Times serving stopped (gap, conflict, book error, mismatch, no checkpoint).",
        c.stopped,
    );
    counter(
        "hyperghost_stalls_total",
        "Times the node wrote nothing new to a stream for the stall time.",
        c.stalls,
    );
    counter(
        "hyperghost_bad_checkpoints_total",
        "Checkpoint files that could not be used and info-server requests that failed.",
        c.bad_checkpoints,
    );
    let by_stream = |f: fn(&crate::live::StreamCounts) -> u64| {
        live.stream_counts()
            .map(move |(s, n)| (format!("{{stream=\"{s}\"}}"), f(&n) as f64))
            .collect::<Vec<_>>()
    };
    metric(
        out,
        "hyperghost_stream_blocks_total",
        "counter",
        "Distinct blocks read from each node stream.",
        by_stream(|n| n.received),
    );
    metric(
        out,
        "hyperghost_stream_missing_blocks_total",
        "counter",
        "Blocks each node stream skipped.",
        by_stream(|n| n.missing),
    );
    metric(
        out,
        "hyperghost_stream_repeated_blocks_total",
        "counter",
        "Blocks each node stream wrote again.",
        by_stream(|n| n.duplicates),
    );
    metric(
        out,
        "hyperghost_read_ahead_bytes",
        "gauge",
        "Lines read from a stream and waiting for another.",
        live.read_ahead()
            .map(|(s, b)| (format!("{{stream=\"{s}\"}}"), b as f64)),
    );
    metric(
        out,
        "hyperghost_memory_bytes",
        "gauge",
        "Memory reserved, by what it holds. process_resident_memory_bytes minus these is code, a snapshot being read, and what the allocator keeps.",
        live.memory()
            .map(|(part, b)| (format!("{{part=\"{part}\"}}"), b as f64)),
    );
    histogram(
        out,
        "hyperghost_checkpoint_verification_seconds",
        "Worker time replaying and comparing one checkpoint across all markets.",
        &stats.verification_hist,
    );
    histogram(
        out,
        "hyperghost_write_to_book_seconds",
        "From the node writing a block to the books holding it, blocks read at the tip.",
        &stats.latency_hist,
    );
    histogram(
        out,
        "hyperghost_apply_seconds",
        "Decoding and applying one block.",
        &stats.cost_hist,
    );
    for (name, help, h) in [
        (
            "poll",
            "Entire poll and poll_block calls, including idle calls and errors.",
            &stats.poll_hist,
        ),
        (
            "delivery",
            "Entire poll_block calls returning a frame, including catch-up.",
            &stats.delivery_hist,
        ),
        (
            "write_to_delivery",
            "Last node write to a fresh frame at the Rust delivery boundary.",
            &stats.write_to_delivery_hist,
        ),
    ] {
        histogram(out, &format!("hyperghost_{name}_seconds"), help, h);
        if let Some(max) = h.max_ns() {
            metric(
                out,
                &format!("hyperghost_{name}_max_seconds"),
                "gauge",
                &format!("Maximum since open. {help}"),
                one(seconds(max)),
            );
        }
    }
    metric(
        out,
        "hyperghost_build_info",
        "gauge",
        "The running version.",
        [(
            format!("{{version=\"{}\"}}", env!("CARGO_PKG_VERSION")),
            1.0,
        )],
    );
}

/// `Ok` when healthy, else why not.
fn healthy(s: &State, cfg: &MonitorConfig) -> Result<String, String> {
    let silent = s.updated.elapsed();
    if silent > cfg.max_silence {
        return Err(format!(
            "the read loop has not run for {:.0} s",
            silent.as_secs_f64()
        ));
    }
    if let Some(why) = &s.stopped {
        return Err(format!("not serving: {why}"));
    }
    let old = s.head_ts.map_or(Duration::MAX, age);
    if old > cfg.max_age {
        return Err(format!(
            "the newest block is {:.0} s old, more than {:.0} s",
            old.as_secs_f64(),
            cfg.max_age.as_secs_f64()
        ));
    }
    Ok(format!(
        "serving, newest block {:.1} s old",
        old.as_secs_f64()
    ))
}

fn answer(mut s: TcpStream, state: &Mutex<State>, cfg: &MonitorConfig) -> io::Result<()> {
    let until = Instant::now() + REQUEST_TIME;
    s.set_write_timeout(Some(REQUEST_TIME))?;
    let mut req = Vec::new();
    let mut buf = [0u8; 1024];
    while !req.windows(4).any(|w| w == b"\r\n\r\n") {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || req.len() > REQUEST_BYTES {
            return Ok(());
        }
        s.set_read_timeout(Some(left))?;
        let n = s.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        req.extend_from_slice(&buf[..n]);
    }
    let line = String::from_utf8_lossy(&req);
    let mut words = line.split_whitespace();
    let (method, path) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let path = path.split('?').next().unwrap_or("");
    let (code, body) = {
        let st = state.lock().unwrap_or_else(PoisonError::into_inner);
        match (method, path) {
            ("GET", "/healthz") => match healthy(&st, cfg) {
                Ok(m) => ("200 OK", m + "\n"),
                Err(m) => ("503 Service Unavailable", m + "\n"),
            },
            ("GET", "/metrics") => {
                let mut t = st.text.clone();
                metric(
                    &mut t,
                    "hyperghost_healthy",
                    "gauge",
                    "1 when /healthz answers 200.",
                    one(f64::from(u8::from(healthy(&st, cfg).is_ok()))),
                );
                ("200 OK", t)
            }
            ("GET", _) => ("404 Not Found", "try /healthz or /metrics\n".to_owned()),
            _ => ("405 Method Not Allowed", "GET only\n".to_owned()),
        }
    };
    write!(
        s,
        "HTTP/1.1 {code}\r\nContent-Type: text/plain; version=0.0.4; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}
