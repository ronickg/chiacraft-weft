//! chiacraft (joinwelcome, 12-05): who holds the world's storage lock and for how long, and how
//! long the cube loads wait for it (`load` channel, debug). On the 5090's imported world a join
//! waited 6.2 s for its welcome: the spawn's cubes spent 0.44 s each in `storage` (the lock and
//! the read) against 1.7 ms on the laptop.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use parking_lot::{Mutex, MutexGuard};

/// The places that take the lock, for the totals.
#[derive(Clone, Copy)]
pub(crate) enum Site {
    CubeLoad,
    CubeUnknown,
    SavedIn,
    FarLoad,
    CubeSave,
    LodTick,
    Join,
    WorldSave,
    RegionOpen,
    /// chiacraft (headers-async): a region header read off the lock, put in (`load::read_header_later`).
    HeaderRead,
    /// chiacraft (lodspikes 12-08): the far regions read near the players, put in (`Server::apply_lod_reads`).
    NearPut,
}

const SITES: [&str; 11] = [
    "cube load",
    "cube unknown",
    "saved_in",
    "far send load",
    "cube save",
    "lod tick",
    "join",
    "world save",
    "region open",
    "header read",
    "near put",
];
const N: usize = SITES.len();

static WAIT_NS: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
static HOLD_NS: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
static MAX_HOLD_NS: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
static COUNT: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];

/// The lock, timed: the wait now, the hold when dropped.
pub(crate) struct Timed<'a, T> {
    guard: MutexGuard<'a, T>,
    site: Site,
    since: Instant,
}

impl<T> std::ops::Deref for Timed<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.guard
    }
}

impl<T> std::ops::DerefMut for Timed<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.guard
    }
}

impl<T> Drop for Timed<'_, T> {
    fn drop(&mut self) {
        held(self.site, self.since);
    }
}

fn held(site: Site, since: Instant) {
    let ns = since.elapsed().as_nanos() as u64;
    HOLD_NS[site as usize].fetch_add(ns, Ordering::Relaxed);
    MAX_HOLD_NS[site as usize].fetch_max(ns, Ordering::Relaxed);
}

pub(crate) fn lock<T>(m: &Mutex<T>, site: Site) -> Timed<'_, T> {
    let t = Instant::now();
    let guard = m.lock();
    WAIT_NS[site as usize].fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
    COUNT[site as usize].fetch_add(1, Ordering::Relaxed);
    Timed { guard, site, since: Instant::now() }
}

pub(crate) fn try_lock<T>(m: &Mutex<T>, site: Site) -> Option<Timed<'_, T>> {
    let guard = m.try_lock()?;
    COUNT[site as usize].fetch_add(1, Ordering::Relaxed);
    Some(Timed { guard, site, since: Instant::now() })
}

/// One line: each place's total wait and hold so far, its longest hold and how many times.
pub(crate) fn report() -> Option<String> {
    let parts: Vec<String> = (0..N)
        .filter(|&i| COUNT[i].load(Ordering::Relaxed) > 0)
        .map(|i| {
            let ms = |a: &AtomicU64| a.load(Ordering::Relaxed) as f64 / 1e6;
            format!(
                "{} {:.0}/{:.0} (max {:.1}) n{}",
                SITES[i],
                ms(&WAIT_NS[i]),
                ms(&HOLD_NS[i]),
                ms(&MAX_HOLD_NS[i]),
                COUNT[i].load(Ordering::Relaxed)
            )
        })
        .collect();
    (!parts.is_empty()).then(|| format!("storage lock so far (ms waited/held): {}", parts.join(", ")))
}
