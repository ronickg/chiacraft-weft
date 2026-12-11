//! chiacraft (rf2, 12-11, `core:lod_region_pool`, off until proven): the saved far land's index
//! regions kept for reuse instead of freed. A region let go near the players (`keep_near`) gives
//! its map (emptied, its table kept) and its columns (cleared, their span lists kept) to this
//! pool; the near reader (`read_near_pooled`) fills the next region read from them in place, and
//! reads its file into kept byte buffers. So flight turns the same memory over and gives none of
//! it back to the system: RF4's 35-38 ms frames off the CPU came 0.6-1.5 s after each let-go of
//! 2-9 whole regions (100-400 MB), when the allocator handed the pages back.
//!
//! Its size comes from the near ring: index regions in memory and regions pooled together never
//! pass the most the ring has wanted this run, so the pool holds no more than the ring itself
//! needed at its peak; a region past that is freed as before (`let_go`, logged). One pool for
//! every dimension: a region map is a region map.
//!
//! `core:lod_region_pool_trim_s` (60; 0 never): a pool untouched that long gives its memory back a
//! piece at a time (a region's columns `STEP` at a time with a rest, a second between pieces), so
//! the trim can't free hundreds of MB at once either; any use of the pool stops it.
//!
//! With the key on, a line every 10 s (`load`): the process's commit, mimalloc's committed and
//! purged-in-all bytes, the ring, what is pooled and what was taken, given, freed and trimmed.

use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use glam::IVec2;
use rustc_hash::FxHashMap;

use super::lod_tops::LodColumn;

/// An index region's columns, as `Columns` keeps them.
pub(crate) type RegionMap = FxHashMap<IVec2, LodColumn>;

/// A trim frees a region's columns this many at a time ...
const STEP: usize = 16 * 1024;
/// ... with this rest between,
const PAUSE: Duration = Duration::from_millis(2);
/// and this between one piece (a map, a list of columns, a buffer) and the next.
const PIECE_PAUSE: Duration = Duration::from_secs(1);
/// How often the commit line is written.
const LINE_EVERY: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Pool {
    /// Region maps given back, empty, their tables kept.
    maps: Vec<RegionMap>,
    /// Lists of cleared columns (a region's each), their span lists kept.
    cols: Vec<Vec<LodColumn>>,
    /// Lists the reader emptied, kept to take the next region's columns.
    spare: Vec<Vec<LodColumn>>,
    /// The reader's file and unpacked buffers (`reuse::FILE`, `UNPACKED`), each kind bounded to its
    /// usual use (`reuse::Bytes`: one shrunk back when kept far over it, at most 4 kept).
    bytes: [crate::reuse::Bytes; 2],
    /// The most index regions the near ring has wanted this run, and those in memory now.
    peak_ring: usize,
    ring: usize,
    resident: usize,
    /// When the pool was last taken from or given to (a trim stops when this moves).
    used: Option<Instant>,
    trimming: bool,
    last_line: Option<Instant>,
    /// Since the last line: regions taken by the reader, given, freed past the cap, pieces trimmed.
    taken: usize,
    given: usize,
    over: usize,
    trimmed: usize,
}

impl Pool {
    /// Regions' worth held: a map, or a list of columns (full or spare), counts one.
    fn units(&self) -> usize {
        self.maps.len().max(self.cols.len() + self.spare.len())
    }

    /// What the ring leaves room for.
    fn cap(&self) -> usize {
        self.peak_ring.saturating_sub(self.resident)
    }
}

fn pool() -> MutexGuard<'static, Pool> {
    static POOL: OnceLock<Mutex<Pool>> = OnceLock::new();
    let m = POOL.get_or_init(|| Mutex::new(Pool::default()));
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// `core:lod_region_pool`, off unless set on.
pub(crate) fn on() -> bool {
    crate::config::try_by_name("core:lod_region_pool").is_some_and(|id| crate::config::get(id) != 0.0)
}

fn trim_after() -> Option<Duration> {
    let s = crate::config::try_by_name("core:lod_region_pool_trim_s").map_or(60.0, crate::config::get);
    (s > 0.0).then(|| Duration::from_secs_f64(s))
}

/// The near ring as `keep_near` worked it out: `wanted` index regions, `resident` in memory once
/// those going are let go. Writes the line when due, and starts a trim of a pool left unused.
pub(crate) fn ring(wanted: usize, resident: usize) {
    let mut p = pool();
    // chiacraft (12-11): `keep_near` runs for every dimension; one with no players and nothing in
    // memory (the Nether, the End) left "ring 0, resident 0" on the line over the overworld's.
    if wanted > 0 || resident > 0 {
        p.ring = wanted;
        p.peak_ring = p.peak_ring.max(wanted);
        p.resident = resident;
    }
    let now = Instant::now();
    if p.last_line.is_none_or(|t| now - t >= LINE_EVERY) {
        p.last_line = Some(now);
        line(&mut p);
    }
    if !p.trimming
        && p.units() + p.bytes.iter().map(|b| b.kept().len()).sum::<usize>() > 0
        && let Some(after) = trim_after()
        && p.used.is_some_and(|t| now - t >= after)
    {
        p.trimming = true;
        let used = p.used;
        drop(p);
        let spawned = std::thread::Builder::new().name("lod pool trim".into()).spawn(move || trim(used));
        if let Err(e) = spawned {
            log::warn!("lod pool: no trim thread ({e})");
            pool().trimming = false;
        }
    }
}

fn line(p: &mut Pool) {
    let gb = |b: f64| b / (1u64 << 30) as f64;
    let (committed, purged) = crate::diag::mimalloc_stats().map_or((0.0, 0.0), |s| (s[0] as f64, s[4] as f64));
    let entry = std::mem::size_of::<(IVec2, LodColumn)>() + 1;
    let col = std::mem::size_of::<LodColumn>();
    let table_bytes: usize = p.maps.iter().map(|m| m.capacity() * entry).sum();
    let list_bytes: usize = p.cols.iter().chain(&p.spare).map(|l| l.capacity() * col).sum();
    let byte_bytes: usize = p.bytes.iter().flat_map(|k| k.kept()).map(|b| b.capacity()).sum();
    let pooled_cols: usize = p.cols.iter().map(|l| l.len()).sum();
    log::info!(
        target: "load",
        "lod pool: commit {:.2} GB (mimalloc committed {:.2} GB, purged in all {:.2} GB), ring {} regions (peak {}), resident {}, pooled {} maps / {} lists ({} cols) / {} buffers, ~{} MB without spans; last 10 s: taken {}, given {}, over cap {}, trimmed {}",
        gb(crate::diag::commit_now() as f64),
        gb(committed),
        gb(purged),
        p.ring,
        p.peak_ring,
        p.resident,
        p.maps.len(),
        p.cols.len() + p.spare.len(),
        pooled_cols,
        p.bytes.iter().map(|b| b.kept().len()).sum::<usize>(),
        (table_bytes + list_bytes + byte_bytes) >> 20,
        p.taken,
        p.given,
        p.over,
        p.trimmed,
    );
    (p.taken, p.given, p.over, p.trimmed) = (0, 0, 0, 0);
}

/// Index regions let go (`what` for the line): kept while the ring has room, emptied on a thread
/// of their own; past the room, freed as before (`let_go`).
pub(crate) fn give(what: &'static str, maps: Vec<RegionMap>) {
    let items = maps.iter().map(|m| m.len()).sum();
    // `ended`: whether this runs on a thread of its own that ends after (false on the paced thread,
    // `core:purge_paced`).
    let body = move |ended: bool| {
        let (t, before) = (Instant::now(), crate::diag::commit_now());
        let (mut kept, mut cols, mut over) = (0usize, 0usize, Vec::new());
        for mut map in maps {
            let list = {
                let mut p = pool();
                p.used = Some(Instant::now());
                if p.units() >= p.cap() && p.spare.is_empty() {
                    None
                } else {
                    Some(p.spare.pop().unwrap_or_default())
                }
            };
            let Some(mut list) = list else {
                over.push(map);
                continue;
            };
            cols += map.len();
            list.reserve(map.len());
            list.extend(map.drain().map(|(_, mut c)| {
                c.spans.clear();
                c.removed_scatter.clear();
                c
            }));
            let mut p = pool();
            p.maps.push(map);
            p.cols.push(list);
            p.given += 1;
            kept += 1;
        }
        let gb = |b: u64| b as f64 / (1u64 << 30) as f64;
        let units = {
            let mut p = pool();
            p.over += over.len();
            p.units()
        };
        log::info!(
            target: "load",
            "lod pool: {what}, {kept} regions ({cols} columns) pooled in {:.1} ms, {} past the ring's room freed; pool {units} regions, commit {:.2} -> {:.2} GB",
            t.elapsed().as_secs_f64() * 1000.0,
            over.len(),
            gb(before),
            gb(crate::diag::commit_now())
        );
        if !over.is_empty() {
            let items = over.iter().map(|m| m.len()).sum();
            super::let_go::let_go(what, items, over.into_iter().flat_map(|m| m.into_iter()));
        }
        crate::diag::note_freed("lod pool give", cols, t, ended);
    };
    let Err(body) = super::let_go::on_paced("lod pool give", items, Box::new(body)) else { return };
    let spawned = std::thread::Builder::new().name("lod pool give".into()).spawn(move || body(true));
    if let Err(e) = spawned {
        log::warn!("lod pool: {what}: no thread ({e})");
    }
}

/// A map to fill and cleared columns to fill it from (empty when the pool has none).
pub(crate) fn take() -> (RegionMap, Vec<LodColumn>) {
    let mut p = pool();
    p.used = Some(Instant::now());
    let map = p.maps.pop().unwrap_or_default();
    let cols = p.cols.pop().unwrap_or_default();
    p.taken += 1;
    (map, cols)
}

/// The columns `take` gave that the region didn't use (or its emptied list) back.
pub(crate) fn put_back(cols: Vec<LodColumn>) {
    if cols.capacity() == 0 {
        return;
    }
    let mut p = pool();
    if cols.is_empty() {
        p.spare.push(cols);
    } else {
        p.cols.push(cols);
    }
}

/// A map the reader couldn't fill (a file cut short), its columns cleared back into the pool.
pub(crate) fn put_back_map(mut map: RegionMap, mut cols: Vec<LodColumn>) {
    cols.extend(map.drain().map(|(_, mut c)| {
        c.spans.clear();
        c.removed_scatter.clear();
        c
    }));
    pool().maps.push(map);
    put_back(cols);
}

/// A byte buffer of `kind` (`reuse::FILE`, `UNPACKED`) for the reader (empty, its room kept).
pub(crate) fn take_bytes(kind: usize) -> Vec<u8> {
    pool().bytes[kind].take()
}

/// A buffer `take_bytes` gave, back after its use (its length; bounded, `reuse::Bytes::put`).
pub(crate) fn put_bytes(kind: usize, b: Vec<u8>) {
    pool().bytes[kind].put(b);
}

/// Gives the pool's memory back a piece at a time while nothing uses it (`used` unmoved).
fn trim(used: Option<Instant>) {
    let t = Instant::now();
    let before = crate::diag::commit_now();
    let mut pieces = 0usize;
    loop {
        enum Piece {
            Map(RegionMap),
            List(Vec<LodColumn>),
            Bytes(Vec<u8>),
        }
        let piece = {
            let mut p = pool();
            if p.used != used {
                None
            } else if let Some(l) = p.cols.pop() {
                Some(Piece::List(l))
            } else if let Some(l) = p.spare.pop() {
                Some(Piece::List(l))
            } else if let Some(m) = p.maps.pop() {
                Some(Piece::Map(m))
            } else {
                let b = p.bytes[0].pop();
                b.or_else(|| p.bytes[1].pop()).map(Piece::Bytes)
            }
        };
        let Some(piece) = piece else { break };
        match piece {
            Piece::List(mut l) => {
                while !l.is_empty() {
                    let keep = l.len().saturating_sub(STEP);
                    l.truncate(keep);
                    crate::diag::collect_own_heap();
                    std::thread::sleep(PAUSE);
                }
                drop(l);
            }
            Piece::Map(m) => drop(m),
            Piece::Bytes(b) => drop(b),
        }
        crate::diag::collect_own_heap();
        pieces += 1;
        pool().trimmed += 1;
        std::thread::sleep(PIECE_PAUSE);
    }
    let gb = |b: u64| b as f64 / (1u64 << 30) as f64;
    let mut p = pool();
    p.trimming = false;
    log::info!(
        target: "load",
        "lod pool: trimmed {pieces} pieces in {:.1} s{}; commit {:.2} -> {:.2} GB",
        t.elapsed().as_secs_f64(),
        if p.used != used { " (stopped: the pool was used)" } else { "" },
        gb(before),
        gb(crate::diag::commit_now())
    );
}
