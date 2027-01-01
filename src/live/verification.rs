//! One checkpoint at a time. The worker owns the old base and borrows a
//! frozen event prefix. The reader keeps serving its independent books,
//! appending to a new tail until the verdict arrives.
use super::{
    Arc, Book, Checkpoint, Event, Health, Instant, Live, Note, PathBuf, Receiver, Scale,
    TryRecvError,
};
use std::cell::OnceCell;

type Logs = Vec<Vec<Event>>;

enum Verdict {
    Match(Vec<Book>),
    Mismatch(String, Vec<Checkpoint>),
    ReplayError(String),
}

pub(super) struct Verification {
    height: u64,
    from: u64,
    path: PathBuf,
    // Removing this prefix invalidates the job even if a reseed puts
    // the book back at the very same height before the reply arrives.
    prefix: Option<Arc<Logs>>,
    joined: Vec<OnceCell<Vec<Event>>>,
    base_bytes: usize,
    rx: Receiver<(Verdict, u64)>,
}

impl Verification {
    pub(super) fn base_bytes(&self) -> usize {
        self.base_bytes
    }

    pub(super) fn log_bytes(&self) -> usize {
        let prefix = self.prefix.iter().flat_map(|p| p.iter());
        let joined = self.joined.iter().filter_map(OnceCell::get);
        prefix
            .chain(joined)
            .map(|v| v.capacity() * size_of::<Event>())
            .sum()
    }

    pub(super) fn invalidate_join(&mut self, k: usize) {
        self.joined[k].take();
    }

    pub(super) fn frozen(&self, k: usize) -> &[Event] {
        self.prefix.as_ref().map_or(&[], |p| p[k].as_slice())
    }

    /// The event API promises a contiguous slice. A follower at the tip
    /// only needs the tail. Materialize a join for a lagging follower
    /// only if the requested range actually crosses the split.
    pub(super) fn events<'a>(&'a self, k: usize, after: u64, tail: &'a [Event]) -> &'a [Event] {
        let Some(prefix) = &self.prefix else {
            return tail;
        };
        let old = &prefix[k];
        if tail.is_empty() {
            return old;
        }
        if old.last().is_none_or(|e| e.block <= Some(after)) {
            return tail;
        }
        self.joined[k].get_or_init(|| [old.as_slice(), tail].concat())
    }

    /// Only keep events needed after the new base or recovery boundary.
    /// When the target is at the head this moves no events.
    fn release(&mut self, through: u64, tail: &mut Logs) {
        let Some(prefix) = self.prefix.take() else {
            return;
        };
        for (old, new) in prefix.iter().zip(tail) {
            let cut = old.partition_point(|e| e.block <= Some(through));
            if cut < old.len() {
                let mut kept = Vec::with_capacity(old.len() - cut + new.len());
                kept.extend_from_slice(&old[cut..]);
                kept.append(new);
                *new = kept;
            }
        }
        self.joined.iter_mut().for_each(|cache| {
            cache.take();
        });
    }
}

fn compare(
    height: u64,
    mut books: Vec<Book>,
    log: &[Vec<Event>],
    checkpoints: Vec<Checkpoint>,
    markets: &[(String, Scale)],
) -> Verdict {
    for (k, book) in books.iter_mut().enumerate() {
        for e in log[k]
            .iter()
            .take_while(|e| e.block.is_some_and(|b| b <= height))
        {
            if let Err(err) = book.apply(e) {
                return Verdict::ReplayError(format!("re-applying to block {height}: {err}"));
            }
        }
        if let Some(diff) = book.snapshot().diff(&checkpoints[k].snapshot()) {
            let coin = &markets[k].0;
            return Verdict::Mismatch(
                format!("{coin}: book after block {height} differs from the checkpoint: {diff}"),
                checkpoints,
            );
        }
    }
    Verdict::Match(books)
}

impl Live {
    pub(super) fn start_verification(
        &mut self,
        h: u64,
        path: PathBuf,
        checkpoints: Vec<Checkpoint>,
        notes: &mut Vec<Note>,
    ) {
        let Health::Serving { verified } = self.health else {
            return;
        };
        debug_assert!(self.verifying.is_none() && self.loading.is_none());
        debug_assert_eq!(self.base_height, Some(verified));
        let books = std::mem::take(&mut self.base);
        let base_bytes = books.iter().map(Book::heap_bytes).sum();
        let markets = self.cfg.markets.clone();
        let prefix = Arc::new(std::mem::replace(
            &mut self.log,
            vec![Vec::new(); markets.len()],
        ));
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        self.verifying = Some(Verification {
            height: h,
            from: verified,
            path,
            prefix: Some(Arc::clone(&prefix)),
            joined: (0..markets.len()).map(|_| OnceCell::new()).collect(),
            base_bytes,
            rx,
        });
        let wake = self.waker();
        let cpus = self.helper_cpus;
        let worker = std::thread::Builder::new()
            .name("checkpoint-verify".into())
            .spawn(move || {
                super::placement::keep_to(cpus);
                let started = Instant::now();
                let result = compare(h, books, &prefix, checkpoints, &markets);
                drop(prefix);
                let ns = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
                let _ = tx.send((result, ns));
                if let Some(w) = wake {
                    let _ = w.try_send(());
                }
            });
        if let Err(e) = worker {
            self.stop(format!("starting checkpoint verification: {e}"), h, notes);
            self.verifying = None;
        }
    }

    /// Keep the receiver until the old worker exits, so stops cannot
    /// create an unbounded queue of detached comparisons.
    pub(super) fn cancel_verification(&mut self, need: u64) {
        let Some(job) = self.verifying.as_mut().filter(|j| j.prefix.is_some()) else {
            return;
        };
        let through = need.max(job.from);
        job.release(through, &mut self.log);
        self.log_from = Some(through.saturating_add(1));
        if job.height >= need {
            // May still be useful as a seed. Re-read it under the normal
            // recovery checks. A stale match can never advance verified.
            self.pending.insert(job.height, job.path.clone());
        }
    }

    pub(super) fn finish_verification(&mut self, notes: &mut Vec<Note>) {
        let Some(mut job) = self.verifying.take() else {
            return;
        };
        let result = match job.rx.try_recv() {
            Err(TryRecvError::Empty) => {
                self.verifying = Some(job);
                return;
            }
            Err(TryRecvError::Disconnected) => {
                Verdict::ReplayError("checkpoint verification worker stopped".into())
            }
            Ok((result, ns)) => {
                self.stats.verification_hist.add(ns);
                result
            }
        };
        if job.prefix.is_none() {
            return;
        }
        let h = job.height;
        job.release(h, &mut self.log);
        self.log_from = Some(h + 1);
        if self.health != (Health::Serving { verified: job.from })
            || self.base_height != Some(job.from)
        {
            self.stop("checkpoint verification lost its base".into(), h, notes);
            return;
        }
        match result {
            Verdict::Match(books) => {
                self.base = books;
                self.base_height = Some(h);
                self.health = Health::Serving { verified: h };
                self.snapshot_fails = 0;
                notes.push(Note::Verified { height: h });
                self.prune_own_snapshots(h);
            }
            Verdict::Mismatch(reason, checkpoints) => {
                self.counts.mismatches += 1;
                self.stop(reason, h, notes);
                self.seed(h, &checkpoints, notes);
            }
            Verdict::ReplayError(reason) => self.stop(reason, h, notes),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::LiveConfig;
    use crate::node::CheckpointOrder;
    use crate::{Class, EventKind, Px, Side, Sz};
    use std::time::Duration;

    fn event(h: u64) -> Event {
        Event {
            ts_ns: h,
            block: Some(h),
            seq: h,
            oid: h,
            side: Side::Bid,
            px: Px(400_000),
            kind: EventKind::Add {
                sz: Sz(100),
                insert_before: None,
            },
            class: Class::Maker,
        }
    }

    fn checkpoint(height: u64) -> Checkpoint {
        Checkpoint {
            height,
            bids: (11..=height)
                .map(|oid| CheckpointOrder {
                    oid,
                    side: Side::Bid,
                    px: Px(400_000),
                    sz: Sz(100),
                    tif: None,
                    ts_ms: None,
                })
                .collect(),
            asks: vec![],
        }
    }

    fn append(live: &mut Live, h: u64) {
        let e = event(h);
        live.head = Some(h);
        live.books[0].apply(&e).unwrap();
        if let Some(job) = &mut live.verifying {
            job.invalidate_join(0);
        }
        live.log[0].push(e);
    }

    fn setup() -> (tempfile::TempDir, Live) {
        let dir = tempfile::tempdir().unwrap();
        for name in ["raw_book_diffs", "fills"] {
            std::fs::create_dir_all(dir.path().join(format!("node_{name}_by_block/hourly")))
                .unwrap();
        }
        let mut cfg = LiveConfig::new(
            dir.path(),
            dir.path().join("ck"),
            &[("SOL", Scale::perp(2))],
        );
        cfg.watch = false;
        let mut live = Live::open(cfg).unwrap();
        live.head = Some(10);
        live.seed(10, &[checkpoint(10)], &mut vec![]);
        append(&mut live, 11);
        append(&mut live, 12);
        live.start_verification(11, "11.json".into(), vec![checkpoint(11)], &mut vec![]);
        (dir, live)
    }

    fn finish(live: &mut Live) -> Vec<Note> {
        let mut notes = vec![];
        let start = Instant::now();
        while live.verifying.is_some() {
            assert!(start.elapsed() < Duration::from_secs(10));
            live.finish_verification(&mut notes);
            std::thread::yield_now();
        }
        notes
    }

    #[test]
    fn a_failed_seed_keeps_later_recoverable_checkpoints() {
        let (_dir, mut live) = setup();
        finish(&mut live);
        live.stop("waiting".into(), 11, &mut vec![]);
        append(&mut live, 13);
        append(&mut live, 14);
        // The checkpoint incorrectly includes the add from 12. Replaying
        // that block fails, but a seed at 12 can still replay 13 and 14.
        let mut wrong = checkpoint(12);
        wrong.height = 11;
        let mut notes = vec![];
        live.seed(11, &[wrong], &mut notes);
        assert!(live.book("SOL").is_none());
        assert!(matches!(live.health(), Health::Resyncing { need: 12, .. }));
        let (tx, rx) = std::sync::mpsc::channel();
        live.loading = Some(rx);
        tx.send((12, "12.json".into(), None, Ok(vec![checkpoint(12)])))
            .unwrap();
        live.receive_checkpoint(&mut notes);
        assert_eq!(live.health(), &Health::Serving { verified: 12 });
        assert_eq!(
            live.book("SOL").unwrap().snapshot(),
            checkpoint(14).snapshot()
        );
    }

    #[test]
    fn delayed_seed_cannot_skip_an_evicted_block() {
        check_delayed_seed(15);
    }

    #[test]
    fn delayed_seed_cannot_exceed_the_verification_budget() {
        check_delayed_seed(14);
    }

    fn check_delayed_seed(head: u64) {
        let (_dir, mut live) = setup();
        finish(&mut live);
        live.stop("waiting".into(), 11, &mut vec![]);
        live.cfg.max_unverified = 2;
        let (tx, rx) = std::sync::mpsc::channel();
        live.loading = Some(rx);
        // At dispatch the checkpoint at 11 was only one block behind.
        for h in 13..=head {
            live.head = Some(h);
            live.log[0].push(event(h));
            live.trim_waiting_log(h);
        }
        // At 14 the budget is exceeded. At 15 block 12 is gone too.
        tx.send((11, "11.json".into(), None, Ok(vec![checkpoint(11)])))
            .unwrap();
        let mut notes = vec![];
        live.receive_checkpoint(&mut notes);
        assert!(live.book("SOL").is_none(), "head {head}: {notes:?}");
        assert_eq!(notes, [] as [Note; 0]);
        let current = head - 2;
        let (tx, rx) = std::sync::mpsc::channel();
        live.loading = Some(rx);
        tx.send((
            current,
            "current.json".into(),
            None,
            Ok(vec![checkpoint(current)]),
        ))
        .unwrap();
        live.receive_checkpoint(&mut notes);
        assert_eq!(live.blocks_since_verified(), Some(2));
        assert_eq!(
            live.book("SOL").unwrap().snapshot(),
            checkpoint(head).snapshot()
        );
    }

    #[test]
    fn waiting_log_batches_eviction_but_reseeds_at_the_exact_boundary() {
        let (_dir, mut live) = setup();
        finish(&mut live);
        live.stop("waiting".into(), 11, &mut vec![]);
        live.cfg.max_unverified = 63;
        live.pending.insert(11, "11.json".into());
        live.pending.insert(12, "12.json".into());
        for h in 13..=76 {
            live.log[0].push(event(h));
            live.trim_waiting_log(h);
        }
        assert_eq!(live.log_from, Some(13));
        assert!(!live.pending.contains_key(&11));
        assert!(live.pending.contains_key(&12));
        assert_eq!(live.log[0][0], event(12));
        assert!(live.events_after("SOL", 11).is_none());
        for h in 77..=79 {
            live.log[0].push(event(h));
            live.trim_waiting_log(h);
        }
        // Three expired events were compacted together. One is still buffered.
        assert_eq!(live.log[0][0], event(15));
        assert_eq!(live.log_from, Some(16));
        live.head = Some(79);
        live.seed(15, &[checkpoint(15)], &mut vec![]);
        assert_eq!(
            live.book("SOL").unwrap().snapshot(),
            checkpoint(79).snapshot()
        );
        assert_eq!(
            live.events_after("SOL", 0).unwrap().1,
            (16..=79).map(event).collect::<Vec<_>>()
        );
    }

    fn tick(live: &mut Live, block: u64, time: &str) {
        let record = format!(
            r#"{{"block_number":{block},"block_time":"1970-01-01T00:00:{time}","events":[]}}"#
        );
        let got = || super::super::Got {
            block,
            line: record.as_bytes().to_vec(),
            written_ns: 0,
            fresh: false,
        };
        live.block(&[got(), got()], &mut vec![]);
    }

    fn paying_arrival(live: &mut Live) -> super::super::VirtualState {
        // 40,000 rate units buy 180 ms: one block on a 100 ms cadence.
        let id = live
            .place_order_paying(
                "SOL",
                Side::Bid,
                Px(400_000),
                Sz(100),
                crate::sim::Tif::Ioc,
                4,
                40_000,
            )
            .unwrap();
        live.virtual_order(id).unwrap().state.clone()
    }

    #[test]
    fn paid_ioc_cadence_does_not_span_a_writer_gap() {
        let (_dir, mut live) = setup();
        finish(&mut live);
        tick(&mut live, 13, "01.000");
        tick(&mut live, 14, "01.100");
        live.troubles(
            vec![super::super::Trouble::Gap { from: 15, to: 23 }],
            &mut vec![],
        );
        tick(&mut live, 24, "02.100");
        live.seed(24, &[checkpoint(24)], &mut vec![]);
        tick(&mut live, 25, "02.200");
        assert_eq!(
            paying_arrival(&mut live),
            super::super::VirtualState::Pending { at: 28 }
        );
    }

    #[test]
    fn epoch_zero_counts_as_a_decoded_ioc_cadence_sample() {
        let (_dir, mut live) = setup();
        finish(&mut live);
        tick(&mut live, 13, "00.000");
        tick(&mut live, 14, "00.100");
        assert_eq!(
            paying_arrival(&mut live),
            super::super::VirtualState::Pending { at: 17 }
        );
    }

    #[test]
    fn a_valid_epoch_timestamp_cannot_bypass_the_live_clock() {
        let (_dir, mut live) = setup();
        finish(&mut live);
        let mut notes = vec![];
        for (block, second) in [(13, 1), (14, 0)] {
            let record = format!(
                r#"{{"block_number":{block},"block_time":"1970-01-01T00:00:0{second}","events":[]}}"#
            );
            let got = || super::super::Got {
                block,
                line: record.as_bytes().to_vec(),
                written_ns: 0,
                fresh: false,
            };
            live.block(&[got(), got()], &mut notes);
            assert_eq!(live.head(), Some((block, 1_000_000_000)));
            assert_eq!(live.book("SOL").is_some(), block == 13);
        }
        assert!(matches!(live.health(), Health::Resyncing { need: 14, .. }));
    }

    #[test]
    fn split_follower_preserves_boundaries_without_materializing() {
        let (_dir, mut live) = setup();
        append(&mut live, 13);
        for after in 9..=14 {
            let (from, parts) = live.event_segments_after("SOL", after).unwrap();
            assert_eq!(from, 11);
            let actual: Vec<_> = parts.into_iter().flatten().copied().collect();
            let expected: Vec<_> = (11..=13).filter(|&h| h > after).map(event).collect();
            assert_eq!(actual, expected);
            assert!(live.verifying.as_ref().unwrap().joined[0].get().is_none());
        }
        finish(&mut live);
        assert_eq!(
            live.event_segments_after("SOL", 11).unwrap().1[1],
            [event(12), event(13)]
        );
    }

    #[test]
    fn delayed_match_retains_later_events_and_the_followers_contiguous_slice() {
        let (_dir, mut live) = setup();
        assert_eq!(live.health(), &Health::Serving { verified: 10 });
        assert_eq!(
            live.events_after("SOL", 10).unwrap().1,
            [event(11), event(12)]
        );
        append(&mut live, 13);
        assert_eq!(live.events_after("SOL", 12).unwrap().1, [event(13)]);
        assert!(live.verifying.as_ref().unwrap().joined[0].get().is_none());
        assert_eq!(
            live.events_after("SOL", 11).unwrap().1,
            [event(12), event(13)]
        );
        append(&mut live, 14);
        assert_eq!(
            live.events_after("SOL", 11).unwrap().1,
            [event(12), event(13), event(14)]
        );
        assert!(matches!(
            finish(&mut live).as_slice(),
            [Note::Verified { height: 11 }]
        ));
        assert_eq!(live.stats().verification_hist.count(), 1);
        assert_eq!(live.base[0].snapshot(), checkpoint(11).snapshot());
        assert_eq!(
            live.book("SOL").unwrap().snapshot(),
            checkpoint(14).snapshot()
        );
        let (from, tail) = live.events_after("SOL", 10).unwrap();
        assert_eq!(from, 12);
        assert_eq!(tail, [event(12), event(13), event(14)]);
        live.start_verification(14, "14.json".into(), vec![checkpoint(14)], &mut vec![]);
        assert!(matches!(
            finish(&mut live).as_slice(),
            [Note::Verified { height: 14 }]
        ));
    }

    #[test]
    fn stop_and_reseed_invalidate_a_late_result_even_at_the_same_base() {
        let (_dir, mut live) = setup();
        live.stop("stream fault".into(), 10, &mut vec![]);
        assert!(live.events_after("SOL", 10).is_none());
        live.try_checkpoint(&mut vec![]);
        assert!(live.loading.is_none());
        live.seed(10, &[checkpoint(10)], &mut vec![]);
        assert_eq!(finish(&mut live), [] as [Note; 0]);
        assert_eq!(live.health(), &Health::Serving { verified: 10 });
        assert_eq!(
            live.book("SOL").unwrap().snapshot(),
            checkpoint(12).snapshot()
        );
        assert_eq!(
            live.events_after("SOL", 10).unwrap().1,
            [event(11), event(12)]
        );
    }

    #[test]
    fn a_fill_read_error_cannot_erase_a_conflicting_diff() {
        use std::io::{Cursor, Error};

        let (_dir, mut live) = setup();
        finish(&mut live);
        let record = r#"{"block_number":13,"block_time":"1970-01-01T00:00:01","events":[]}"#;
        let conflict = record.replace("00:00:01", "00:00:02");
        live.tails[0].src = Some(Box::new(Cursor::new(format!("{record}\n{conflict}\n"))));
        // Diffs have advanced past the conflicting copy before the other
        // tail reports an error. Only the first copy remains buffered.
        live.tails[1].archive_error = Some(Error::other("damaged fills hour"));
        assert!(live.poll().is_err());
        live.tails[1].src = Some(Box::new(Cursor::new(format!("{record}\n"))));
        let progress = live.poll().unwrap();
        assert!(live.book("SOL").is_none());
        assert!(matches!(live.health(), Health::Resyncing { need: 13, .. }));
        assert!(
            progress
                .notes
                .iter()
                .any(|n| matches!(n, Note::Stopped { reason } if reason.contains("written twice")))
        );
    }

    #[test]
    fn lost_worker_fails_closed_and_never_announces_a_match() {
        let (_dir, mut live) = setup();
        let (tx, rx) = std::sync::mpsc::channel();
        live.verifying.as_mut().unwrap().rx = rx;
        // A delayed worker cannot block an idle poll or advance the base.
        assert_eq!(live.poll().unwrap().blocks, 0);
        assert_eq!(live.health(), &Health::Serving { verified: 10 });
        drop(tx);
        assert!(matches!(
            finish(&mut live).as_slice(),
            [Note::Stopped { .. }]
        ));
        assert!(live.book("SOL").is_none());
        assert!(matches!(live.health(), Health::Resyncing { need: 11, .. }));
    }
}
