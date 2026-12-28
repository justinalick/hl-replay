//! Paired transport benchmark on identical SOL blocks. See docs/native-feed.md.
#[cfg(unix)]
fn main() {
    bench::run();
}
#[cfg(not(unix))]
fn main() {
    eprintln!("requires Unix sockets");
}

#[cfg(unix)]
mod bench {
    use hyperghost::{
        Scale,
        live::{Live, LiveConfig},
        native::{Frame, Publisher, Reader},
        node::open,
    };
    use std::{
        fs, io,
        net::{TcpListener, TcpStream},
        os::unix::net::UnixStream,
        path::Path,
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };
    use tungstenite::{Message, WebSocket, protocol::Role};

    fn fixture(root: &Path) -> Vec<Frame> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/node");
        let ck = root.join("checkpoints");
        fs::create_dir(&ck).unwrap();
        let file = "sol_1260150000_l4_checkpoint.json.gz";
        fs::copy(dir.join(file), ck.join(file)).unwrap();
        for kind in ["raw_book_diffs", "fills"] {
            let d = root.join(format!("node_{kind}_by_block/hourly/20260206"));
            fs::create_dir_all(&d).unwrap();
            let mut input =
                open(dir.join(format!("sol_1260150001_1260160000_node_{kind}.jsonl.gz"))).unwrap();
            io::copy(&mut input, &mut fs::File::create(d.join("16")).unwrap()).unwrap();
        }
        let mut live = Live::open(LiveConfig::new(root, &ck, &[("SOL", Scale::perp(2))])).unwrap();
        let mut frames = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(60);
        while frames.len() < 10000 {
            assert!(Instant::now() < deadline, "stuck at {}", frames.len());
            if let (_, Some(b)) = live.poll_block().unwrap() {
                let mut frame = Frame::default();
                frame.capture(&b, 1).unwrap();
                assert_eq!(frame.height, 1_260_150_001 + frames.len() as u64);
                frames.push(frame);
            }
        }
        frames
    }

    fn ticks() -> Option<u64> {
        let s = fs::read_to_string("/proc/self/stat").ok()?;
        let mut fields = s.rsplit_once(") ")?.1.split_whitespace().skip(11);
        Some(fields.next()?.parse::<u64>().ok()? + fields.next()?.parse::<u64>().ok()?)
    }

    fn report(name: &str, mut times: Vec<u128>, bytes: usize, cpu: Option<u64>) {
        times.sort_unstable();
        let p = |q| times[(times.len() * q - 1usize) / 1000usize];
        println!(
            "{name} n={} ns p50={} p99={} p99.9={} bytes/block={} CPU ticks={cpu:?}",
            times.len(),
            p(500usize),
            p(990),
            p(999),
            bytes / times.len()
        );
    }

    // Timestamp the last successful read without changing the production codec.
    thread_local! {
        static LAST_READ: std::cell::Cell<Option<Instant>> = const {std::cell::Cell::new(None)};
    }
    struct TimedInput<R>(R);
    impl<R: io::Read> io::Read for TimedInput<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = io::Read::read(&mut self.0, buf)?;
            LAST_READ.set(Some(Instant::now()));
            Ok(n)
        }
    }

    #[derive(Clone, Copy)]
    struct Timing {
        start: Instant,
        sent: Instant,
        received: Instant,
        decoded: Instant,
        height: u64,
    }
    impl Timing {
        fn elapsed(self) -> u128 {
            self.decoded.duration_since(self.start).as_nanos()
        }
    }

    #[cfg(target_os = "linux")]
    fn placement() -> Option<(usize, usize)> {
        let pair = std::env::var("HG_BENCH_CPUS").ok()?;
        let (a, b) = pair.split_once(',').expect("HG_BENCH_CPUS=writer,reader");
        Some((a.parse().unwrap(), b.parse().unwrap()))
    }

    fn measure(
        name: &str,
        frames: &[Frame],
        mut publish: impl FnMut(&Frame) -> usize,
        mut receive: impl FnMut(&Frame) -> (Instant, Instant) + Send,
    ) {
        let serial = std::env::args().nth(1).as_deref() == Some("--serial");
        let gap =
            Duration::from_micros(std::env::var("HG_GAP_US").map_or(0, |s| s.parse().unwrap()));
        let mut samples = Vec::with_capacity(frames.len());
        let mut bytes = 0;
        let start = ticks();
        let mut record = |f: &Frame, read: &mut dyn FnMut(&Frame) -> (Instant, Instant)| {
            if !gap.is_zero() {
                thread::sleep(gap);
            }
            let start = Instant::now();
            bytes += publish(f);
            let sent = Instant::now();
            let (received, decoded) = read(f);
            samples.push(Timing {
                start,
                sent,
                received,
                decoded,
                height: f.height,
            });
        };
        if serial {
            // Same sockets and payload, no reader wakeup or acknowledgement.
            for f in frames {
                record(f, &mut receive);
            }
        } else {
            thread::scope(|scope| {
                let (tx, rx) = mpsc::sync_channel(1);
                let (ready, started) = mpsc::sync_channel(0);
                scope.spawn(move || {
                    #[cfg(target_os = "linux")]
                    if let Some((_, cpu)) = placement() {
                        hyperghost::native::linux::pin_current_thread(cpu).unwrap();
                    }
                    ready.send(()).unwrap();
                    for f in frames {
                        tx.send(receive(f)).unwrap();
                    }
                });
                started.recv().unwrap();
                #[cfg(target_os = "linux")]
                let previous = placement().map(|(cpu, _)| {
                    let mask = rustix::thread::sched_getaffinity(None).unwrap();
                    hyperghost::native::linux::pin_current_thread(cpu).unwrap();
                    mask
                });
                for f in frames {
                    record(f, &mut |_| rx.recv_timeout(Duration::from_secs(5)).unwrap());
                }
                #[cfg(target_os = "linux")]
                if let Some(mask) = previous {
                    rustix::thread::sched_setaffinity(None, &mask).unwrap();
                }
            });
        }
        let cpu = ticks().zip(start).map(|(a, b)| a - b);
        samples.sort_unstable_by_key(|t| t.elapsed());
        report(
            name,
            samples.iter().map(|t| t.elapsed()).collect(),
            bytes,
            cpu,
        );
        // Intervals can overlap across threads. Only attribute time to the
        // gap after send when the receive timestamp is strictly later.
        for t in samples.iter().rev().take(10) {
            println!(
                "tail {name} height={} total={} send={} post_send={} decode={}",
                t.height,
                t.elapsed(),
                t.sent.duration_since(t.start).as_nanos(),
                t.received.saturating_duration_since(t.sent).as_nanos(),
                t.decoded.duration_since(t.received).as_nanos()
            );
        }
    }

    fn ws(frames: &[Frame]) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        server.set_nodelay(true).unwrap();
        let mut tx = WebSocket::from_raw_socket(server, Role::Server, None);
        let mut rx = WebSocket::from_raw_socket(client, Role::Client, None);
        measure(
            "WS-JSON",
            frames,
            |f| {
                let text = serde_json::to_string(f).unwrap();
                let size = text.len();
                tx.send(Message::text(text)).unwrap();
                size
            },
            |f| {
                let msg = rx.read().unwrap();
                let received = Instant::now();
                let got: Frame = serde_json::from_str(msg.to_text().unwrap()).unwrap();
                let done = Instant::now();
                assert_eq!(&got, f);
                (received, done)
            },
        );
    }

    fn connect(tx: &mut Publisher) -> Reader<UnixStream> {
        let (server, client) = UnixStream::pair().unwrap();
        tx.attach(server).unwrap();
        Reader::new(client)
    }
    fn delivery<R: io::Read + Send>(
        name: &str,
        frames: &[Frame],
        tx: &mut Publisher,
        mut rx: Reader<R>,
    ) {
        measure(
            name,
            frames,
            |f| {
                tx.service(Some(f)).unwrap();
                56 + f.coin.len() + (f.bids.len() + f.asks.len()) * 20 + 25 * f.fills.len()
            },
            |f| {
                let got = rx.read().unwrap();
                let done = Instant::now();
                assert_eq!(got, f);
                (LAST_READ.get().unwrap(), done)
            },
        );
    }

    fn native(frames: &[Frame]) {
        let mut tx = Publisher::new(1, 1 << 20);
        let (server, socket) = UnixStream::pair().unwrap();
        tx.attach(server).unwrap();
        delivery("UDS-HGB1", frames, &mut tx, Reader::new(TimedInput(socket)));
        let mut recovery = Vec::new();
        for f in &frames[..1000] {
            tx.reset();
            let start = Instant::now();
            let mut fresh = connect(&mut tx);
            tx.service(Some(f)).unwrap();
            let got = fresh.read().unwrap();
            recovery.push(start.elapsed().as_nanos());
            assert_eq!(got, f);
        }
        report("reconnect", recovery, 0, None);
    }

    #[cfg(target_os = "linux")]
    fn inline(frames: &[Frame]) {
        let previous = placement().map(|(cpu, _)| {
            let mask = rustix::thread::sched_getaffinity(None).unwrap();
            hyperghost::native::linux::pin_current_thread(cpu).unwrap();
            mask
        });
        let mut reader = hyperghost::native::InlineReader::default();
        let mut times = Vec::with_capacity(frames.len());
        let mut packet = Vec::new();
        let mut bytes = 0;
        let gap =
            Duration::from_micros(std::env::var("HG_GAP_US").map_or(0, |s| s.parse().unwrap()));
        let start = ticks();
        for frame in frames {
            if !gap.is_zero() {
                thread::sleep(gap);
            }
            let now = Instant::now();
            frame.encode(&mut packet).unwrap();
            let got = reader.read(std::hint::black_box(&packet)).unwrap();
            times.push(now.elapsed().as_nanos());
            assert_eq!(got, frame);
            bytes += packet.len();
        }
        let cpu = ticks().zip(start).map(|(a, b)| a - b);
        if let Some(mask) = previous {
            rustix::thread::sched_setaffinity(None, &mask).unwrap();
        }
        println!("inline max_ns={}", times.iter().max().unwrap());
        report("inline-HGB1", times, bytes, cpu);
    }

    #[cfg(target_os = "linux")]
    fn handoff(frames: &[Frame]) {
        use hyperghost::native::linux::BurstInput;
        let modes = [
            ("exact", None),
            ("buffered", Some(0)),
            ("spin10", Some(10)),
            ("spin50", Some(50)),
        ];
        // Rotate the first mode to spread changes in host load across variants.
        for round in 0..modes.len() {
            if round % 2 == 0 {
                inline(frames);
            }
            for i in 0..modes.len() {
                let (name, us) = modes[(round + i) % modes.len()];
                let (server, socket) = UnixStream::pair().unwrap();
                let mut tx = Publisher::new(1, 1 << 20);
                tx.attach(server).unwrap();
                if let Some(us) = us {
                    let input = BurstInput::new(socket, Duration::from_micros(us)).unwrap();
                    delivery(name, frames, &mut tx, Reader::buffered(TimedInput(input)));
                } else {
                    delivery(name, frames, &mut tx, Reader::new(TimedInput(socket)));
                }
            }
            if round % 2 == 1 {
                inline(frames);
            }
        }
    }

    // Hold the consumer for 1,024 blocks, then read everything available
    // after each new block. Never give the producer an idle flush.
    fn burst(frames: &[Frame]) {
        use std::io::Read;
        let mut publisher = Publisher::new(1, 1 << 20);
        let (writer, mut reader) = UnixStream::pair().unwrap();
        reader.set_nonblocking(true).unwrap();
        publisher.attach(writer).unwrap();
        let mut expected = Vec::new();
        let mut actual = Vec::new();
        let mut encoded = Vec::new();
        let mut chunk = [0; 8192];
        let mut backlog = 0;
        for (i, frame) in frames.iter().enumerate() {
            frame.encode(&mut encoded).unwrap();
            expected.extend_from_slice(&encoded);
            publisher.service(Some(frame)).unwrap();
            if i < 1023 {
                continue;
            }
            loop {
                match reader.read(&mut chunk) {
                    Ok(0) => panic!("publisher disconnected during burst"),
                    Ok(n) => actual.extend_from_slice(&chunk[..n]),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => panic!("{e}"),
                }
            }
            if i == 1023 {
                backlog = expected.len() - actual.len();
            }
            if actual.len() == expected.len() {
                assert!(actual == expected, "corruption on catch-up");
                println!(
                    "burst: {backlog} pending bytes drained in {} additional blocks",
                    i - 1023
                );
                return;
            }
        }
        panic!("consumer never caught up");
    }

    pub fn run() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let frames = fixture(root);
        let mut buf = vec![];
        if std::env::args().nth(1).as_deref() == Some("--stream") {
            use std::io::Write;
            let mut out = io::stdout().lock();
            for frame in &frames {
                frame.encode(&mut buf).unwrap();
                out.write_all(&buf).unwrap();
            }
            return;
        }
        #[cfg(target_os = "linux")]
        if std::env::args().nth(1).as_deref() == Some("--handoff") {
            handoff(&frames);
            return;
        }
        burst(&frames);
        let mut dst = vec![0; 1 << 20];
        let mut copy = vec![];
        for f in &frames {
            f.encode(&mut buf).unwrap();
            let start = Instant::now();
            dst[..buf.len()].copy_from_slice(&buf);
            std::hint::black_box(&dst);
            copy.push(start.elapsed().as_nanos());
        }
        report("copy", copy, 0, None);
        println!(
            "{} executions",
            frames.iter().map(|f| f.fills.len()).sum::<usize>()
        );
        for i in 0..4 {
            if i % 2 == 0 {
                ws(&frames);
                native(&frames);
            } else {
                native(&frames);
                ws(&frames);
            }
        }
    }
}
