//! chiacraft (rf2, 12-11, `core:alloc_reuse`, off until proven): buffers that were made and freed
//! again on every frame or job kept for the next one. RF8's churn probe saw ~7 GB/s freed during
//! 20x flight, mostly on worker threads in pieces of 4 MB and more, and RF7 showed the stalls after
//! a let-go are mimalloc handing freed pages back: memory not freed is never handed back.
//!
//! Every kept buffer is bounded (`Bound`): it follows a running average of what its uses needed,
//! and one left far over that (a 70 MB region read among 12 MB ones) is shrunk back after the
//! use, so reuse never holds an outlier for the rest of the run.
//!
//! The sites: the near reader's run-region file buffers (`lod_tops` `read_runs_reuse`), the
//! horizon cull's scratch (`horizon::hidden`), a distant tile's land tables
//! (`terrain_gpu::tile_land_tables`).

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// A buffer kept past this is bounded; smaller ones are left as they are.
const SMALL: usize = 1 << 20;
/// Kept past this many times its usual use, it is shrunk ...
const OVER: f64 = 3.0;
/// ... to this many times it.
const ROOM: f64 = 1.5;

/// `core:alloc_reuse`, read live.
pub fn on() -> bool {
    static ID: AtomicU32 = AtomicU32::new(u32::MAX - 1);
    let mut id = ID.load(Relaxed);
    if id == u32::MAX - 1 {
        id = crate::config::try_by_name("core:alloc_reuse").unwrap_or(u32::MAX);
        ID.store(id, Relaxed);
    }
    id != u32::MAX && crate::config::get(id) != 0.0
}

/// A kept buffer's usual use: a running average (1/16 a use) of the items its uses needed.
#[derive(Default, Clone, Copy)]
pub struct Bound {
    avg: f64,
}

impl Bound {
    /// After a use needing `used` items: `buf` shrunk back when it is kept far over its usual use.
    pub fn settle<T>(&mut self, buf: &mut Vec<T>, used: usize) {
        let used = used as f64;
        self.avg = if self.avg == 0.0 { used } else { self.avg + (used - self.avg) / 16.0 };
        let size = std::mem::size_of::<T>().max(1);
        if buf.capacity() * size > SMALL && buf.capacity() as f64 > self.avg * OVER {
            buf.clear();
            buf.shrink_to((self.avg * ROOM) as usize);
            SHRUNK.fetch_add(1, Relaxed);
        }
    }
}

/// How many kept buffers were shrunk back, for the churn probe's line.
static SHRUNK: AtomicU32 = AtomicU32::new(0);

/// Kept buffers shrunk back since the last call.
pub fn take_shrunk() -> u32 {
    SHRUNK.swap(0, Relaxed)
}

/// Byte buffers of one kind (a file as read, or unpacked: their sizes differ several-fold, so
/// each kind has its own usual use), shared by the threads that read files.
#[derive(Default)]
pub struct Bytes {
    kept: Vec<Vec<u8>>,
    bound: Bound,
}

/// A file's bytes as read (`take_bytes`).
pub const FILE: usize = 0;
/// A file's bytes unpacked.
pub const UNPACKED: usize = 1;

/// At most this many byte buffers of a kind kept.
pub const BYTES_KEPT: usize = 4;

impl Bytes {
    /// An empty buffer, its room kept from an earlier use when there is one.
    pub fn take(&mut self) -> Vec<u8> {
        let mut b = self.kept.pop().unwrap_or_default();
        b.clear();
        b
    }

    /// A buffer `take` gave, back after its use (its length): shrunk back when kept far over the
    /// kind's usual use; past `BYTES_KEPT` kept, freed.
    pub fn put(&mut self, mut b: Vec<u8>) {
        let used = b.len();
        self.bound.settle(&mut b, used);
        if b.capacity() > 0 && self.kept.len() < BYTES_KEPT {
            self.kept.push(b);
        }
    }

    pub fn kept(&self) -> &[Vec<u8>] {
        &self.kept
    }

    pub fn pop(&mut self) -> Option<Vec<u8>> {
        self.kept.pop()
    }
}

fn bytes() -> MutexGuard<'static, [Bytes; 2]> {
    static B: OnceLock<Mutex<[Bytes; 2]>> = OnceLock::new();
    B.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// An empty byte buffer of `kind` (`FILE`, `UNPACKED`), its room kept from an earlier use.
pub fn take_bytes(kind: usize) -> Vec<u8> {
    bytes()[kind].take()
}

/// A buffer `take_bytes` gave, back after its use (its length; bounded).
pub fn put_bytes(kind: usize, b: Vec<u8>) {
    bytes()[kind].put(b);
}

thread_local! {
    static SCRATCH_I32: std::cell::RefCell<(Vec<i32>, Bound)> = const { std::cell::RefCell::new((Vec::new(), Bound { avg: 0.0 })) };
}

/// `f` with this thread's kept `i32` buffer (empty), which returns the room its use needed (it
/// may hold less after); the buffer bounded to that after.
pub fn with_i32(f: impl FnOnce(&mut Vec<i32>) -> usize) {
    SCRATCH_I32.with(|s| {
        let Ok(mut s) = s.try_borrow_mut() else {
            f(&mut Vec::new());
            return;
        };
        let (buf, bound) = &mut *s;
        buf.clear();
        let used = f(buf).max(buf.len());
        bound.settle(buf, used);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A steady use keeps its room; an outlier far over it is shrunk back after its use.
    #[test]
    fn bound_keeps_usual_and_drops_outlier() {
        let mut b = Bound::default();
        let mut buf: Vec<u8> = Vec::new();
        for _ in 0..32 {
            buf.clear();
            buf.resize(12 << 20, 0);
            b.settle(&mut buf, 12 << 20);
            assert!(buf.capacity() >= 12 << 20);
        }
        buf.clear();
        buf.resize(70 << 20, 0);
        b.settle(&mut buf, 70 << 20);
        assert!(buf.capacity() < 40 << 20, "kept {} bytes", buf.capacity());
        // Small buffers are left as they are.
        let mut small: Vec<u8> = vec![0; 4096];
        let mut s = Bound::default();
        s.settle(&mut small, 10);
        assert_eq!(small.capacity(), 4096);
    }
}
