//! chiacraft (near cubes, 11-30): `core:load_times`, how long a near cube takes from asked to shown,
//! stage by stage, and how busy the near cubes' pools are. Off by default; on, each stage stamps the
//! cube's position (`stamp`), the first `shown` after an ask closes its record, and every 5 s one
//! summary goes to the `load` channel: per interval p50/p95/max ms and how many, then each pool's
//! busy time against its threads × the wall time. Stamps from many threads go through one lock,
//! taken only while it is on.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use glam::IVec3;
use rustc_hash::FxHashMap;

/// A near cube's stages, in the order it passes them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
    /// The terrain thread asked for it (`terrain.rs` `ask_column`).
    Asked,
    /// Its column's CPU-made heights (`terrain_gpu::custom_heights`) done, its job sent to the GPU's queue.
    Custom,
    /// In a batch dispatched to the GPU (`terrain_gpu` `cubes`).
    Dispatched,
    /// Its batch read back, handed to an unpacking thread.
    ReadBack,
    /// Unpacked, waiting to be finished (`FINISHING`).
    Unpacked,
    /// Taken by a finishing task.
    FinishStart,
    /// The features that change what is drawn placed (two-phase finishing off: all of them).
    PhaseA,
    /// Its edits caught up and lit inside itself on the worker (`dim::prepare`), sent to the terrain thread.
    Prelit,
    /// Arrived on the terrain thread (`terrain.rs` `made`).
    Made,
    /// Lit with the cubes round it and put in (`insert_waiting`).
    Lit,
    /// Handed to the client world (`hand_over`).
    Handed,
    /// chiacraft (terrain thread T0): taken into the client world (`ClientWorld::insert`).
    Taken,
    /// A meshing task took it.
    MeshStart,
    /// Its mesh made.
    Meshed,
}

const STAGES: usize = 14;

/// The intervals logged: name, from, to.
/// chiacraft (T0): "mesh queue" split in two, "to client" (the batch's way to the client world, its
/// frame budget included) and "to mesh" (ready, waiting for a meshing task).
const INTERVALS: [(&str, Stage, Stage); 14] = [
    ("custom", Stage::Asked, Stage::Custom),
    ("gpu queue", Stage::Custom, Stage::Dispatched),
    ("gpu", Stage::Dispatched, Stage::ReadBack),
    ("unpack", Stage::ReadBack, Stage::Unpacked),
    ("finish queue", Stage::Unpacked, Stage::FinishStart),
    ("phase A", Stage::FinishStart, Stage::PhaseA),
    ("prelight", Stage::PhaseA, Stage::Prelit),
    ("to terrain", Stage::Prelit, Stage::Made),
    ("above+light", Stage::Made, Stage::Lit),
    ("held", Stage::Lit, Stage::Handed),
    ("mesh queue", Stage::Handed, Stage::MeshStart),
    ("to client", Stage::Handed, Stage::Taken),
    ("to mesh", Stage::Taken, Stage::MeshStart),
    ("mesh", Stage::MeshStart, Stage::Meshed),
];

/// The near cubes' pools whose busy time is logged.
/// chiacraft (near cubes C): "custom" is the finish pool's time on mods' heights for cube columns
/// asked (`terrain_gpu::custom_heights`), apart from its finishing.
pub const POOLS: [&str; 7] = ["unpack", "finish", "light", "mesh", "mesh urgent", "phase B", "custom"];
pub const UNPACK: usize = 0;
pub const FINISH: usize = 1;
pub const LIGHT: usize = 2;
pub const MESH: usize = 3;
pub const MESH_URGENT: usize = 4;
pub const PHASE_B: usize = 5;
pub const CUSTOM: usize = 6;
static BUSY_NS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

/// Phase B of two-phase finishing: how many were done and their time, how many were meshed again
/// (it changed a cell that can be seen) and how many had their features placed again whole.
pub static PHASE_B_DONE: AtomicU64 = AtomicU64::new(0);
pub static PHASE_B_NS: AtomicU64 = AtomicU64::new(0);
pub static PHASE_B_REMESHED: AtomicU64 = AtomicU64::new(0);
pub static PHASE_B_REPLAYED: AtomicU64 = AtomicU64::new(0);

/// chiacraft (U1): the unpacking pool's work per cube column: columns, cubes copied out, cubes
/// dropped before (left behind, `core:unpack_drop_first`), columns warmed, warms skipped (every cube
/// of the column left behind), and the copying's and warming's time.
pub static UNPACK_COLUMNS: AtomicU64 = AtomicU64::new(0);
pub static UNPACK_COPIED: AtomicU64 = AtomicU64::new(0);
pub static UNPACK_DROPPED: AtomicU64 = AtomicU64::new(0);
pub static UNPACK_WARMED: AtomicU64 = AtomicU64::new(0);
pub static UNPACK_SKIPPED: AtomicU64 = AtomicU64::new(0);
pub static UNPACK_COPY_NS: AtomicU64 = AtomicU64::new(0);
pub static UNPACK_WARM_NS: AtomicU64 = AtomicU64::new(0);

/// chiacraft (terrain thread T0): the client's taking of terrain batches (`take_terrain`): its time,
/// cubes put in, batches cut at the frame's budget, and frames it ended with batches still waiting.
pub static TAKE_NS: AtomicU64 = AtomicU64::new(0);
pub static TAKE_CUBES: AtomicU64 = AtomicU64::new(0);
pub static TAKE_CUT: AtomicU64 = AtomicU64::new(0);
pub static TAKE_LEFT: AtomicU64 = AtomicU64::new(0);
pub static TAKE_FRAMES: AtomicU64 = AtomicU64::new(0);

/// chiacraft (terrain thread T2, `core:bands_ahead`): bands worked out ahead on the pool, worked
/// out on the terrain thread, the times it waited for a job and how long; and where the columns
/// bands read came from (`TerrainGen::column_source`: the GPU's, the cache, worked out with mods'
/// code, the cube jobs' CPU-made heights).
pub static BANDS_AHEAD_N: AtomicU64 = AtomicU64::new(0);
pub static BANDS_HERE: AtomicU64 = AtomicU64::new(0);
pub static BANDS_WAITED: AtomicU64 = AtomicU64::new(0);
pub static BANDS_WAIT_NS: AtomicU64 = AtomicU64::new(0);
pub static BAND_FROM: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// chiacraft (`core:bands_from_tiles`): bands taken from a distant tile's heights, by its level;
/// columns no kept tile covered; and with `core:terrain_check`, tile bands holding band_of's,
/// their extra height (cubes, summed), and those that would have been narrower.
pub static TILE_BAND_LEVEL: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
pub static TILE_BAND_MISS: AtomicU64 = AtomicU64::new(0);
pub static TILE_BAND_INSIDE: AtomicU64 = AtomicU64::new(0);
pub static TILE_BAND_WIDER: AtomicU64 = AtomicU64::new(0);
pub static TILE_BAND_OUTSIDE: AtomicU64 = AtomicU64::new(0);

static ON: AtomicBool = AtomicBool::new(false);

struct State {
    start: Instant,
    cubes: FxHashMap<IVec3, [u32; STAGES]>,
    /// Per interval, then the total and the time from meshed to shown, in µs, since the last summary.
    times: Vec<Vec<u32>>,
    last: Instant,
    /// How long phase B came after the cube was shown, µs.
    b_lag: Vec<u32>,
    /// When cubes were shown (µs), for `b_lag`; gone after a minute.
    shown_at: FxHashMap<IVec3, u32>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Whether stamps are taken (`core:load_times`), as of the last `tick`.
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

fn with(f: impl FnOnce(&mut State)) {
    if let Some(s) = STATE.lock().unwrap().as_mut() {
        f(s)
    }
}

/// µs since it was turned on, never 0 (0: not stamped).
fn us(s: &State) -> u32 {
    (s.start.elapsed().as_micros() as u64).min(u32::MAX as u64 - 1) as u32 + 1
}

/// `pos` passed `stage` now (the last time counts, so a cube meshed again keeps its latest).
pub fn stamp(pos: IVec3, stage: Stage) {
    stamp_all([pos], stage)
}

/// `stamp` for many.
pub fn stamp_all(pos: impl IntoIterator<Item = IVec3>, stage: Stage) {
    if !on() {
        return;
    }
    with(|s| {
        let now = us(s);
        for p in pos {
            if stage == Stage::Asked {
                s.cubes.insert(p, [0; STAGES]);
            }
            if let Some(t) = s.cubes.get_mut(&p) {
                t[stage as usize] = now;
            }
        }
    });
}

/// `pos`'s mesh was uploaded and is drawn: its record closes.
pub fn shown(pos: IVec3) {
    if !on() {
        return;
    }
    with(|s| {
        let now = us(s);
        s.shown_at.insert(pos, now);
        let Some(t) = s.cubes.remove(&pos) else { return };
        for (k, &(_, a, b)) in INTERVALS.iter().enumerate() {
            let (a, b) = (t[a as usize], t[b as usize]);
            if a != 0 && b >= a {
                s.times[k].push(b - a);
            }
        }
        let asked = t[Stage::Asked as usize];
        if asked != 0 {
            s.times[INTERVALS.len()].push(now - asked);
        }
        let meshed = t[Stage::Meshed as usize];
        if meshed != 0 && now >= meshed {
            s.times[INTERVALS.len() + 1].push(now - meshed);
        }
    });
}

/// The phase B of the cube at `pos` done in `took` (its time after the cube was shown is kept).
pub fn phase_b(pos: IVec3, took: Duration) {
    if !on() {
        return;
    }
    PHASE_B_DONE.fetch_add(1, Ordering::Relaxed);
    PHASE_B_NS.fetch_add(took.as_nanos() as u64, Ordering::Relaxed);
    with(|s| {
        let now = us(s);
        if let Some(at) = s.shown_at.get(&pos)
            && now >= *at
        {
            s.b_lag.push(now - at);
        }
    });
}

/// Runs `f` as work of pool `i`, adding its time to the pool's busy time (only while on).
pub fn busy<R>(i: usize, f: impl FnOnce() -> R) -> R {
    if !on() {
        return f();
    }
    let t = Instant::now();
    let r = f();
    BUSY_NS[i].fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
    r
}

/// Adds `ns` of work to pool `i`'s busy time (only while on).
pub fn busy_add(i: usize, ns: u64) {
    if on() {
        BUSY_NS[i].fetch_add(ns, Ordering::Relaxed);
    }
}

fn threads(i: usize) -> usize {
    match i {
        UNPACK => super::terrain_gpu::unpack_threads(),
        FINISH | CUSTOM => crate::client_terrain().current_num_threads(),
        PHASE_B => (super::phase_b::THREADS)(),
        LIGHT => super::terrain::pool().current_num_threads(),
        MESH => crate::meshing().current_num_threads(),
        _ => crate::meshing_urgent().current_num_threads(),
    }
}

/// The `p` quantile of sorted `v`, in ms.
fn pct(v: &[u32], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v[((v.len() - 1) as f64 * p).round() as usize] as f64 / 1000.0
}

/// Called once a frame: follows the setting, and every 5 s logs the summary.
pub fn tick() {
    static ID: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    let want = ID
        .get_or_init(|| crate::config::by_name("core:load_times"))
        .is_some_and(|id| crate::config::get(id) != 0.0);
    let mut g = STATE.lock().unwrap();
    if want != g.is_some() {
        *g = want.then(|| State {
            start: Instant::now(),
            cubes: FxHashMap::default(),
            times: vec![Vec::new(); INTERVALS.len() + 2],
            last: Instant::now(),
            b_lag: Vec::new(),
            shown_at: FxHashMap::default(),
        });
        for b in &BUSY_NS {
            b.store(0, Ordering::Relaxed);
        }
        if !want {
            crate::features::warm_stats::reset();
        }
        ON.store(want, Ordering::Relaxed);
    }
    let Some(s) = g.as_mut() else { return };
    let wall = s.last.elapsed();
    if wall < Duration::from_secs(5) {
        return;
    }
    s.last = Instant::now();
    let mut parts = Vec::new();
    let names = INTERVALS
        .iter()
        .map(|i| i.0)
        .chain(["meshed>shown", "total"]);
    let order = (0..INTERVALS.len()).chain([INTERVALS.len() + 1, INTERVALS.len()]);
    for (name, k) in names.zip(order) {
        let v = &mut s.times[k];
        if v.is_empty() {
            continue;
        }
        v.sort_unstable();
        parts.push(format!("{name} {:.1}/{:.1}/{:.1} n{}", pct(v, 0.5), pct(v, 0.95), pct(v, 1.0), v.len()));
        v.clear();
    }
    let secs = wall.as_secs_f64();
    let pools: Vec<String> = POOLS
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let ns = BUSY_NS[i].swap(0, Ordering::Relaxed) as f64;
            format!("{name} {:.0}% of {}", ns / 1e9 / secs / threads(i) as f64 * 100.0, threads(i))
        })
        .collect();
    let (b, b_ns, remeshed, replayed) = (
        PHASE_B_DONE.swap(0, Ordering::Relaxed),
        PHASE_B_NS.swap(0, Ordering::Relaxed),
        PHASE_B_REMESHED.swap(0, Ordering::Relaxed),
        PHASE_B_REPLAYED.swap(0, Ordering::Relaxed),
    );
    // Records of cubes dropped on the way never close: gone after a minute.
    let old = us(s).saturating_sub(60_000_000);
    s.cubes.retain(|_, t| t[Stage::Asked as usize] >= old);
    s.shown_at.retain(|_, t| *t >= old);
    let open = s.cubes.len();
    let mut lag = std::mem::take(&mut s.b_lag);
    lag.sort_unstable();
    let waiting = super::phase_b::pending();
    let phase_b = if b > 0 || waiting > 0 {
        format!(
            "; phase B {b} ({:.0} us each), {waiting} waiting, {remeshed} meshed again, {replayed} placed again whole, after shown {:.1}/{:.1}/{:.1} ms",
            b_ns as f64 / b.max(1) as f64 / 1000.0,
            pct(&lag, 0.5),
            pct(&lag, 0.95),
            pct(&lag, 1.0)
        )
    } else {
        String::new()
    };
    drop(g);
    let take = |a: &AtomicU64| a.swap(0, Ordering::Relaxed);
    let (cols, copied, dropped, warmed, skipped, copy_ns, warm_ns) = (
        take(&UNPACK_COLUMNS),
        take(&UNPACK_COPIED),
        take(&UNPACK_DROPPED),
        take(&UNPACK_WARMED),
        take(&UNPACK_SKIPPED),
        take(&UNPACK_COPY_NS),
        take(&UNPACK_WARM_NS),
    );
    use crate::features::warm_stats as ws;
    let (known, lookups, made, remade, made_ns) =
        (take(&ws::COLUMNS_KNOWN), take(&ws::LOOKUPS), take(&ws::MADE), take(&ws::REMADE), take(&ws::MADE_NS));
    let unpack = if cols > 0 {
        format!(
            "; unpack {cols} columns: {copied} cubes copied ({:.0} us a column), {dropped} dropped first; {warmed} warmed ({:.0} us each, {known} already known), {skipped} skipped; warm cells {lookups} looked up, {made} worked out ({remade} again), {:.0} ms of it working out",
            copy_ns as f64 / cols as f64 / 1000.0,
            warm_ns as f64 / warmed.max(1) as f64 / 1000.0,
            made_ns as f64 / 1e6
        )
    } else {
        String::new()
    };
    let (tk_ns, tk_cubes, tk_cut, tk_left, tk_frames) =
        (take(&TAKE_NS), take(&TAKE_CUBES), take(&TAKE_CUT), take(&TAKE_LEFT), take(&TAKE_FRAMES));
    let client = format!(
        "; client took {tk_cubes} cubes in {:.0} ms a second ({:.2} ms a frame over {tk_frames} frames), {tk_cut} batches cut at the budget, {tk_left} frames ended with batches waiting",
        tk_ns as f64 / 1e6 / secs,
        tk_ns as f64 / 1e6 / tk_frames.max(1) as f64
    );
    let (b_ahead, b_here, b_waited, b_wait_ns) = (take(&BANDS_AHEAD_N), take(&BANDS_HERE), take(&BANDS_WAITED), take(&BANDS_WAIT_NS));
    let from: Vec<u64> = BAND_FROM.iter().map(take).collect();
    let bands = if b_ahead + b_here > 0 || from.iter().any(|&n| n > 0) {
        format!(
            "; bands {b_ahead} ahead, {b_here} on the terrain thread, waited {b_waited} times ({:.1} ms); band columns from the GPU's {}, the cache {}, the jobs' heights {}, mods' code {}",
            b_wait_ns as f64 / 1e6,
            from[0],
            from[1],
            from[3],
            from[2]
        )
    } else {
        String::new()
    };
    let levels: Vec<u64> = TILE_BAND_LEVEL.iter().map(take).collect();
    let (t_miss, t_in, t_wider, t_out) = (take(&TILE_BAND_MISS), take(&TILE_BAND_INSIDE), take(&TILE_BAND_WIDER), take(&TILE_BAND_OUTSIDE));
    let t_all: u64 = levels.iter().sum();
    let tiles = if t_all + t_miss > 0 {
        let check = if t_in + t_out > 0 {
            format!(
                "; checked: band_of inside {t_in} ({:.2} cubes wider a column, {t_wider} cubes in all), outside {t_out}",
                t_wider as f64 / t_in.max(1) as f64
            )
        } else {
            String::new()
        };
        format!(
            "; bands from tiles {t_all} (levels 0-4: {}), no tile {t_miss}{check}",
            levels
                .iter()
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join("/")
        )
    } else {
        String::new()
    };
    log::info!(
        target: "load",
        "load times per {secs:.1} s (ms p50/p95/max): {}; {open} open; pools busy: {}{phase_b}{unpack}{client}{bands}{tiles}",
        if parts.is_empty() { "none shown".to_string() } else { parts.join(", ") },
        pools.join(", ")
    );
    // chiacraft (12-01, debug): where `warm`'s time goes, by feature, over the same 5 s.
    if let Some(line) = ws::by_feature(crate::content::content(), 12) {
        log::info!(target: "load", "{line}");
    }
}
