//! chiacraft (import-guards, 12-09): in an imported world, the cubes a load found nothing for and
//! what was made of them, and which of those made from our terrain formula reached a client.
//! tfallL0's shore posts (our badlands spires on the import's flat shore for ~0.3 s) came after
//! the import hold had ended; this says per second, with the regions, whether the server made
//! formula cubes inside the import, why, and whether it sent them (`load::load_checked`).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use glam::IVec3;
use rustc_hash::FxHashMap;

/// What a load that found nothing made, in an imported dimension.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Made {
    /// The region has no file: past the import (beside, above or below it); the formula.
    NoFile = 0,
    /// The region has a file, the cube is not in its header and no cube of its column is saved:
    /// a chunk past the import's edge inside an edge region; the formula.
    Edge = 1,
    /// Not in the header in an imported chunk's column: the formula (`core:import_air` off).
    ColumnFormula = 2,
    /// Not in the header in an imported chunk's column: air (`core:import_air`).
    ColumnAir = 3,
    /// Saved but not read, then read on a retry (`core:import_load_retry`).
    Retried = 4,
    /// Saved, not read even on the retries: air (`core:import_air`).
    UnreadableAir = 5,
    /// Saved, not read: the formula (both guards off).
    UnreadableFormula = 6,
}

const KINDS: usize = 7;
const NAMES: [&str; KINDS] =
    ["no file", "edge", "column formula", "column air", "unreadable retried", "unreadable air", "unreadable formula"];

impl Made {
    /// Made from the terrain formula.
    fn formula(self) -> bool {
        matches!(self, Made::NoFile | Made::Edge | Made::ColumnFormula | Made::UnreadableFormula)
    }
}

#[derive(Default)]
struct Probe {
    made: [u64; KINDS],
    sent: [u64; KINDS],
    /// (kind, dim, region of `saves::REGION` cubes): cubes made, and of the formula's, sent.
    regions: FxHashMap<(usize, u32, IVec3), (u64, u64)>,
    /// Formula cubes made in an imported dimension and not sent yet, by kind.
    pending: FxHashMap<(u32, IVec3), usize>,
}

static PROBE: Mutex<Option<Probe>> = Mutex::new(None);
/// Whether `pending` may hold anything: `sent` returns at once while not.
static ANY: AtomicBool = AtomicBool::new(false);
/// Formula cubes waiting to be seen sent, at most; past it the oldest guess is dropped whole.
const PENDING_CAP: usize = 1 << 20;

/// Cube `pos` of imported dimension `dim` was made as `made`.
pub fn note(dim: u32, pos: IVec3, made: Made) {
    let k = made as usize;
    let mut g = PROBE.lock().unwrap_or_else(|e| e.into_inner());
    let p = g.get_or_insert_with(Probe::default);
    p.made[k] += 1;
    p.regions
        .entry((k, dim, crate::saves::region_at(pos)))
        .or_default()
        .0 += 1;
    if made.formula() {
        if p.pending.len() >= PENDING_CAP {
            p.pending.clear();
        }
        p.pending.insert((dim, pos), k);
        ANY.store(true, Ordering::Relaxed);
    }
}

/// Cube `pos` of dimension `dim` was sent to a client (`sync::Player::send_terrain_cube`).
pub fn sent(dim: u32, pos: IVec3) {
    if !ANY.load(Ordering::Relaxed) {
        return;
    }
    let mut g = PROBE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(p) = g.as_mut() else { return };
    if let Some(k) = p.pending.remove(&(dim, pos)) {
        p.sent[k] += 1;
        p.regions
            .entry((k, dim, crate::saves::region_at(pos)))
            .or_default()
            .1 += 1;
    }
}

/// The last second's counts, logged when there are any (`load::report_load`).
pub fn report() {
    let mut g = PROBE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(p) = g.as_mut() else { return };
    if p.made.iter().all(|&n| n == 0) && p.sent.iter().all(|&n| n == 0) {
        return;
    }
    let counts: Vec<String> = (0..KINDS)
        .filter(|&k| p.made[k] > 0 || p.sent[k] > 0)
        .map(|k| format!("{} {} (sent {})", NAMES[k], p.made[k], p.sent[k]))
        .collect();
    // Regions whose formula cubes were sent first, then the most made.
    let mut regions: Vec<_> = p.regions.drain().collect();
    regions.sort_unstable_by_key(|&(_, (made, sent))| std::cmp::Reverse((sent, made)));
    let top: Vec<String> = regions
        .iter()
        .take(8)
        .map(|&((k, dim, r), (made, sent))| format!("{} d{dim} r({},{},{}) {made}/{sent}", NAMES[k], r.x, r.y, r.z))
        .collect();
    log::info!(
        target: "load",
        "import probe: last second, cubes a load found nothing for: {}; regions (kind, made/sent): {}; {} formula cubes not sent yet",
        counts.join(", "),
        top.join(", "),
        p.pending.len()
    );
    p.made = [0; KINDS];
    p.sent = [0; KINDS];
}
