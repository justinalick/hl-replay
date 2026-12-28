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

    fn measure(
        name: &str,
        frames: &[Frame],
        mut send: impl FnMut(&Frame) -> usize,
        mut receive: impl FnMut(&Frame) -> Instant + Send,
    ) {
        thread::scope(|scope| {
            let (tx, rx) = mpsc::sync_channel(1);
            scope.spawn(move || {
                for f in frames {
                    tx.send(receive(f)).unwrap();
                }
            });
            let mut times = Vec::with_capacity(frames.len());
            let mut bytes = 0;
            let start = ticks();
            for f in frames {
                let now = Instant::now();
                bytes += send(f);
                let done = rx.recv_timeout(Duration::from_secs(5)).unwrap();
                times.push(done.duration_since(now).as_nanos());
            }
            report(name, times, bytes, ticks().zip(start).map(|(a, b)| a - b));
        });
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
                let got: Frame = serde_json::from_str(msg.to_text().unwrap()).unwrap();
                let done = Instant::now();
                assert_eq!(&got, f);
                done
            },
        );
    }

    fn connect(tx: &mut Publisher) -> Reader<UnixStream> {
        let (server, client) = UnixStream::pair().unwrap();
        tx.attach(server).unwrap();
        Reader::new(client)
    }
    fn native(frames: &[Frame]) {
        let mut tx = Publisher::new(1, 1 << 20);
        let mut rx = connect(&mut tx);
        tx.service(None).unwrap();
        measure(
            "UDS-HGB1",
            frames,
            |f| {
                tx.service(Some(f)).unwrap();
                56 + f.coin.len() + (f.bids.len() + f.asks.len()) * 20 + 25 * f.fills.len()
            },
            |f| {
                let got = rx.read().unwrap();
                let done = Instant::now();
                assert_eq!(got, f);
                done
            },
        );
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
