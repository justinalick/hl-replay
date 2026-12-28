//! Optional Linux scheduling controls for dedicated feed consumers.

use rustix::net::{RecvFlags, recv};
use rustix::thread::{CpuSet, sched_getaffinity, sched_setaffinity};
use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

/// Restrict the calling thread to one of its currently permitted CPUs.
/// Call inside a dedicated thread after spawning any sibling workers.
/// This does not reserve the CPU or change scheduling priority.
///
/// # Errors
/// Returns an error for an unavailable CPU or a failed affinity operation.
pub fn pin_current_thread(cpu: usize) -> io::Result<()> {
    if cpu >= CpuSet::MAX_CPU || !sched_getaffinity(None)?.is_set(cpu) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "CPU outside allowed affinity mask",
        ));
    }
    let mut mask = CpuSet::new();
    mask.set(cpu);
    sched_setaffinity(None, &mask)?;
    Ok(())
}

/// Poll a blocking Unix socket briefly before sleeping. Use with
/// [`super::Reader::buffered`]. The budget applies per buffer refill.
/// Per-call nonblocking receives leave other handles and socket timeouts intact.
pub struct BurstInput {
    socket: UnixStream,
    budget: Duration,
}

impl BurstInput {
    /// A zero budget disables polling. Keep the socket in blocking mode.
    /// The read timeout applies to the blocking fallback after polling.
    ///
    /// # Errors
    /// Rejects budgets above one millisecond to bound idle CPU consumption.
    pub fn new(socket: UnixStream, budget: Duration) -> io::Result<Self> {
        if budget > Duration::from_millis(1) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "poll budget exceeds 1 ms",
            ));
        }
        Ok(Self { socket, budget })
    }
}

impl Read for BurstInput {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.budget.is_zero() && !buf.is_empty() {
            let start = Instant::now();
            loop {
                match recv(&self.socket, &mut *buf, RecvFlags::DONTWAIT) {
                    Ok((n, _)) => return Ok(n),
                    Err(rustix::io::Errno::AGAIN | rustix::io::Errno::INTR) => (),
                    Err(e) => return Err(e.into()),
                }
                if start.elapsed() >= self.budget {
                    break;
                }
                std::hint::spin_loop();
            }
        }
        self.socket.read(buf)
    }
}

/// Start auxiliary workers outside the writer and reader CPUs. Linux threads
/// inherit their creator's affinity mask. The caller regains its original
/// mask before returning, including on initialization failure.
///
/// # Errors
/// Rejects overlapping or unavailable CPUs, an empty background set, and
/// affinity failures. The closure is only called after successful placement.
pub fn with_background_cpus<T>(
    writer: usize,
    reader: usize,
    init: impl FnOnce() -> T,
) -> io::Result<T> {
    struct Restore(Option<CpuSet>);
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some(mask) = self.0 {
                let _ = sched_setaffinity(None, &mask);
            }
        }
    }
    let original = sched_getaffinity(None)?;
    if writer == reader
        || [writer, reader]
            .iter()
            .any(|&cpu| cpu >= CpuSet::MAX_CPU || !original.is_set(cpu))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "writer and reader need distinct CPUs inside the affinity mask",
        ));
    }
    let mut background = original;
    background.unset(writer);
    background.unset(reader);
    if background.count() == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "at least one additional CPU required for background workers",
        ));
    }

    sched_setaffinity(None, &background)?;
    let mut restore = Restore(Some(original));
    let value = init();
    sched_setaffinity(None, &original)?;
    restore.0 = None;
    Ok(value)
}
