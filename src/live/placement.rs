//! Where a session's helper threads may run.
//!
//! A new thread inherits its creator's CPUs. `serve --native-cpus` opens
//! the session inside `native::linux::with_background_cpus`, so with the
//! publisher's and the reader's CPUs excluded, then pins itself to the
//! publisher's. A helper started after that (reading a checkpoint,
//! comparing the book with one, asking the info server) would inherit that
//! one CPU and take its time from the publisher. So a session opened there
//! remembers the background CPUs, and each later helper moves to them
//! before it does any work.
//!
//! Only Linux with the `server` feature has that function. Elsewhere, and
//! for a session opened outside it, helpers run where their creator may.

#[cfg(all(feature = "server", target_os = "linux"))]
mod imp {
    use rustix::thread::{CpuSet, sched_setaffinity};

    #[derive(Clone, Copy)]
    pub struct Cpus(Option<CpuSet>);

    /// The CPUs asked of the session being opened, if any.
    pub fn asked() -> Cpus {
        Cpus(crate::native::linux::background())
    }

    /// Move the calling thread to `cpus`. On failure it stays where its
    /// creator may run.
    pub fn keep_to(cpus: Cpus) {
        if let Some(mask) = cpus.0 {
            let _ = sched_setaffinity(None, &mask);
        }
    }
}

#[cfg(not(all(feature = "server", target_os = "linux")))]
mod imp {
    #[derive(Clone, Copy)]
    pub struct Cpus;

    pub fn asked() -> Cpus {
        Cpus
    }

    pub fn keep_to(_: Cpus) {}
}

pub(super) use imp::{Cpus, asked, keep_to};
