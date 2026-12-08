//! chiacraft (near cubes, 11-30): `core:load_times`, how long a near cube takes from asked to shown,
//! stage by stage, and how busy the near cubes' pools are. Off by default; on, each stage stamps the
//! cube's position (`stamp`), the first `shown` after an ask closes its record, and every 5 s one
//! summary goes to the `load` channel: per interval p50/p95/max ms and how many, then each pool's
//! busy time against its threads × the wall time. Stamps from many threads go through one lock,
//! taken only while it is on.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use glam::{IVec2, IVec3};
use rustc_hash::FxHashMap;

/// A near cube's stages, in the order it passes them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
    /// The terrain thread asked for it (`terrain.rs` `ask_column`).
    Asked,
    /// Its column's CPU-made heights (`terrain_gpu::custom_heights`) done, its job sent to the GPU's queue.
    Custom,
    /// chiacraft (unpack order U0): taken into the GPU thread's sorted queue (`terrain_gpu` `cubes`),
    /// which happens only when one of the slot's two read-back buffers is free.
    Queued,
    /// In a batch dispatched to the GPU (`terrain_gpu` `cubes`).
    Dispatched,
    /// Its batch read back, handed to an unpacking thread.
    ReadBack,
    /// chiacraft (U0): an unpacking thread took its cube column (`terrain_gpu::unpack_column`).
    UnpackStart,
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
    /// chiacraft (mesh wait M0): meshable, all 26 around it in the client world or not waited for
    /// (`ClientWorld::set_ready`).
    Ready,
    /// A meshing task took it.
    MeshStart,
    /// Its mesh made.
    Meshed,
}

const STAGES: usize = 17;

/// The intervals logged: name, from, to.
/// chiacraft (T0): "mesh queue" split in two, "to client" (the batch's way to the client world, its
/// frame budget included) and "to mesh" (ready, waiting for a meshing task).
/// chiacraft (M0): "to mesh" split again, "to ready" (waiting for the cubes around it) and "ready to
/// mesh" (waiting for the scheduler and a meshing task).
const INTERVALS: [(&str, Stage, Stage); 20] = [
    ("custom", Stage::Asked, Stage::Custom),
    ("gpu queue", Stage::Custom, Stage::Dispatched),
    // chiacraft (U0): "gpu queue" in two: waiting for a free read-back buffer, then in the sorted queue.
    ("to gpu queue", Stage::Custom, Stage::Queued),
    ("in gpu queue", Stage::Queued, Stage::Dispatched),
    ("gpu", Stage::Dispatched, Stage::ReadBack),
    ("unpack", Stage::ReadBack, Stage::Unpacked),
    // chiacraft (U0): "unpack" in two: waiting for an unpacking thread (the batch's GPU-land keep
    // task included), then the column's copy, keep and warm.
    ("unpack queue", Stage::ReadBack, Stage::UnpackStart),
    ("unpack work", Stage::UnpackStart, Stage::Unpacked),
    ("finish queue", Stage::Unpacked, Stage::FinishStart),
    ("phase A", Stage::FinishStart, Stage::PhaseA),
    ("prelight", Stage::PhaseA, Stage::Prelit),
    ("to terrain", Stage::Prelit, Stage::Made),
    ("above+light", Stage::Made, Stage::Lit),
    ("held", Stage::Lit, Stage::Handed),
    ("mesh queue", Stage::Handed, Stage::MeshStart),
    ("to client", Stage::Handed, Stage::Taken),
    ("to mesh", Stage::Taken, Stage::MeshStart),
    ("to ready", Stage::Taken, Stage::Ready),
    ("ready to mesh", Stage::Ready, Stage::MeshStart),
    ("mesh", Stage::MeshStart, Stage::Meshed),
];

/// The near cubes' pools whose busy time is logged.
/// chiacraft (near cubes C): "custom" is the finish pool's time on mods' heights for cube columns
/// asked (`terrain_gpu::custom_heights`), apart from its finishing.
/// chiacraft (unpack order U2): "warm" the pool working out cube columns' starts with
/// `core:unpack_warm` 2 (`terrain_gpu::warming`).
pub const POOLS: [&str; 8] = ["unpack", "finish", "light", "mesh", "mesh urgent", "phase B", "custom", "warm"];
pub const UNPACK: usize = 0;
pub const FINISH: usize = 1;
pub const LIGHT: usize = 2;
pub const MESH: usize = 3;
pub const MESH_URGENT: usize = 4;
pub const PHASE_B: usize = 5;
pub const CUSTOM: usize = 6;
pub const WARM: usize = 7;
static BUSY_NS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
/// chiacraft (near-threads, 12-06): of `BUSY_NS`, the time the pool's threads were on a core
/// (`crate::thread_cpu_ns`): the rest they waited inside their tasks (locks, another thread's work).
static BUSY_CPU_NS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
/// chiacraft (near-threads): time finish tasks waited for another thread working out a column's
/// starts (`features::column_starts`), and how many waits.
pub static STARTS_WAIT_NS: AtomicU64 = AtomicU64::new(0);
pub static STARTS_WAITS: AtomicU64 = AtomicU64::new(0);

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
/// chiacraft (U0): the batch-wide GPU-land keep task (`Terrain::keep_given` for every column of a
/// batch before any of its unpacks): batches, columns kept, time; and the GPU thread's turns at a
/// slot with no free read-back buffer (its next batch waits for the unpacks of an earlier one).
pub static UNPACK_KEEP_BATCHES: AtomicU64 = AtomicU64::new(0);
pub static UNPACK_KEEP_COLS: AtomicU64 = AtomicU64::new(0);
pub static UNPACK_KEEP_NS: AtomicU64 = AtomicU64::new(0);
pub static SLOT_TURNS: AtomicU64 = AtomicU64::new(0);
pub static SLOT_FULL: AtomicU64 = AtomicU64::new(0);
/// chiacraft (U1): the waiting queues' scores worked out again (`core:queue_rescore`): times, entries,
/// time; batches copied out at read-back (`core:readback_copy`) and that time.
pub static RESCORES: AtomicU64 = AtomicU64::new(0);
pub static RESCORED: AtomicU64 = AtomicU64::new(0);
pub static RESCORE_NS: AtomicU64 = AtomicU64::new(0);
pub static COPY_BATCHES: AtomicU64 = AtomicU64::new(0);
pub static COPY_NS: AtomicU64 = AtomicU64::new(0);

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

/// chiacraft (mesh wait M0): of the cubes that became meshable later than they came, the cube
/// around each that came last, and how long after it the waiting one had come it was still being
/// made (not lit on the terrain thread yet), held there (lit, waiting for its own neighbours: the
/// second ring) and on its way to the client (µs, summed); how many waited mostly on each; how many
/// waited on none (their last one came first), and how many could not be told (no record).
pub static READY_WAITED: AtomicU64 = AtomicU64::new(0);
pub static READY_GEN_US: AtomicU64 = AtomicU64::new(0);
pub static READY_HELD_US: AtomicU64 = AtomicU64::new(0);
pub static READY_CLIENT_US: AtomicU64 = AtomicU64::new(0);
pub static READY_MOSTLY_GEN: AtomicU64 = AtomicU64::new(0);
pub static READY_MOSTLY_HELD: AtomicU64 = AtomicU64::new(0);
pub static READY_NONE: AtomicU64 = AtomicU64::new(0);
pub static READY_UNKNOWN: AtomicU64 = AtomicU64::new(0);
/// chiacraft (generation order G0): of the cubes whose last neighbour was lit only after they were
/// taken (`READY_GEN_US`), how far apart they were asked for and made: the neighbour asked after
/// it (ms, never below 0), its asked-to-lit and the cube's own, of those the custom stage (asked
/// to custom), and whether being asked later or being made slower was the larger part.
pub static ORDER_N: AtomicU64 = AtomicU64::new(0);
pub static ORDER_ASKED_US: AtomicU64 = AtomicU64::new(0);
pub static ORDER_ASKED_BEFORE: AtomicU64 = AtomicU64::new(0);
pub static ORDER_N_MAKE_US: AtomicU64 = AtomicU64::new(0);
pub static ORDER_P_MAKE_US: AtomicU64 = AtomicU64::new(0);
pub static ORDER_N_CUSTOM_US: AtomicU64 = AtomicU64::new(0);
pub static ORDER_P_CUSTOM_US: AtomicU64 = AtomicU64::new(0);
pub static ORDER_MOSTLY_ASKED: AtomicU64 = AtomicU64::new(0);
pub static ORDER_MOSTLY_SLOWER: AtomicU64 = AtomicU64::new(0);
/// chiacraft (G0b): of the cubes whose last neighbour was mostly asked later, where: the cube within
/// a cube of the view's edge (its neighbour may have come into view only then), the neighbour in
/// another column, in the same column (above or below), and the ms it was asked later for each.
pub static ORDER_EDGE: AtomicU64 = AtomicU64::new(0);
pub static ORDER_EDGE_US: AtomicU64 = AtomicU64::new(0);
pub static ORDER_OTHER_COL: AtomicU64 = AtomicU64::new(0);
pub static ORDER_OTHER_COL_US: AtomicU64 = AtomicU64::new(0);
pub static ORDER_SAME_COL: AtomicU64 = AtomicU64::new(0);
pub static ORDER_SAME_COL_US: AtomicU64 = AtomicU64::new(0);
/// chiacraft (M0): the meshing order sorted again (`ClientWorld::schedule_meshing`): times, the
/// ready cubes sorted (summed), and the time.
pub static SORTS: AtomicU64 = AtomicU64::new(0);
pub static SORT_READY: AtomicU64 = AtomicU64::new(0);
pub static SORT_NS: AtomicU64 = AtomicU64::new(0);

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
    /// chiacraft (G0b, Manager 12-01): per distance from the camera's column when shown (`band`):
    /// asked to shown, taken to ready (waiting on the cubes around), lit to handed over (held), µs.
    bands: [[Vec<u32>; 3]; 3],
    /// chiacraft (near stages, Manager 12-01): per band when shown, every interval (`INTERVALS`), µs;
    /// the band each cube was in when asked for (`band_asked`), and per band when shown, how many
    /// were asked in each band (asked while far and come near, or asked when near already).
    band_stages: Vec<Vec<Vec<u32>>>,
    asked_in: FxHashMap<IVec3, u8>,
    band_asked: [[u64; 3]; 3],
}

/// chiacraft (G0b): the distance band of `pos` from the camera's column, horizontally: within
/// 128 blocks (0), 128-256 (1), beyond (2). Past 256 the far tiles cover a late cube; what shows
/// as pop-in is nearer.
fn band(pos: IVec3) -> usize {
    let (center, radius) = super::terrain::cube_view();
    if radius == 0 {
        return 2;
    }
    let d = (IVec2::new(pos.x, pos.z) - center).as_vec2().length() * 16.0;
    if d < 128.0 {
        0
    } else if d < 256.0 {
        1
    } else {
        2
    }
}

/// chiacraft (G0b): per distance band, cubes whose last neighbour still being made was mostly
/// asked later, or mostly made slower.
pub static BAND_ASKED_LATER: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
pub static BAND_SLOWER: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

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

/// chiacraft (L2): `stamp`, kept if stamped already (a cube sent again waited no longer).
pub fn stamp_first(pos: IVec3, stage: Stage) {
    if !on() {
        return;
    }
    with(|s| {
        let now = us(s);
        if let Some(t) = s.cubes.get_mut(&pos)
            && t[stage as usize] == 0
        {
            t[stage as usize] = now;
        }
    });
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
                s.asked_in.insert(p, band(p) as u8);
            }
            if let Some(t) = s.cubes.get_mut(&p) {
                t[stage as usize] = now;
            }
        }
    });
}

/// chiacraft (M0): `pos` is meshable now (stamped `Ready`); `around`, the cubes round it it waited
/// for. The one of them taken last tells what `pos` waited on (`READY_*`).
pub fn ready(pos: IVec3, around: &[IVec3]) {
    if !on() {
        return;
    }
    with(|s| {
        let now = us(s);
        let me = {
            let Some(t) = s.cubes.get_mut(&pos) else { return };
            t[Stage::Ready as usize] = now;
            *t
        };
        let taken = me[Stage::Taken as usize];
        if taken == 0 {
            return;
        }
        let (mut last, mut unknown) = (None::<[u32; STAGES]>, false);
        let mut last_at = pos;
        for n in around {
            match s.cubes.get(n) {
                Some(r) if r[Stage::Taken as usize] != 0 => {
                    if last.is_none_or(|l| r[Stage::Taken as usize] > l[Stage::Taken as usize]) {
                        last = Some(*r);
                        last_at = *n;
                    }
                }
                // Shown already (its record closed): it came before.
                None => {}
                Some(_) => unknown = true,
            }
        }
        let Some(n) = last.filter(|n| n[Stage::Taken as usize] > taken) else {
            if unknown {
                READY_UNKNOWN.fetch_add(1, Ordering::Relaxed);
            } else {
                READY_NONE.fetch_add(1, Ordering::Relaxed);
            }
            return;
        };
        let (lit, handed, n_taken) = (n[Stage::Lit as usize], n[Stage::Handed as usize], n[Stage::Taken as usize]);
        if lit == 0 || handed < lit || n_taken < handed {
            READY_UNKNOWN.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let made = lit.saturating_sub(taken) as u64;
        let held = handed.saturating_sub(lit.max(taken)) as u64;
        let client = n_taken.saturating_sub(handed.max(taken)) as u64;
        READY_WAITED.fetch_add(1, Ordering::Relaxed);
        READY_GEN_US.fetch_add(made, Ordering::Relaxed);
        READY_HELD_US.fetch_add(held, Ordering::Relaxed);
        READY_CLIENT_US.fetch_add(client, Ordering::Relaxed);
        if made > held {
            READY_MOSTLY_GEN.fetch_add(1, Ordering::Relaxed);
        } else {
            READY_MOSTLY_HELD.fetch_add(1, Ordering::Relaxed);
        }
        // G0: a neighbour still being made: asked for later, or made slower?
        let (n_asked, p_asked) = (n[Stage::Asked as usize], me[Stage::Asked as usize]);
        if made > 0 && n_asked != 0 && p_asked != 0 && me[Stage::Lit as usize] >= p_asked {
            let later = n_asked.saturating_sub(p_asked) as u64;
            let (n_make, p_make) = ((lit - n_asked) as u64, (me[Stage::Lit as usize] - p_asked) as u64);
            let custom = |r: &[u32; STAGES], a: u32| r[Stage::Custom as usize].saturating_sub(a) as u64;
            ORDER_N.fetch_add(1, Ordering::Relaxed);
            ORDER_ASKED_US.fetch_add(later, Ordering::Relaxed);
            if n_asked < p_asked {
                ORDER_ASKED_BEFORE.fetch_add(1, Ordering::Relaxed);
            }
            ORDER_N_MAKE_US.fetch_add(n_make, Ordering::Relaxed);
            ORDER_P_MAKE_US.fetch_add(p_make, Ordering::Relaxed);
            ORDER_N_CUSTOM_US.fetch_add(custom(&n, n_asked), Ordering::Relaxed);
            ORDER_P_CUSTOM_US.fetch_add(custom(&me, p_asked), Ordering::Relaxed);
            if later > n_make.saturating_sub(p_make) {
                ORDER_MOSTLY_ASKED.fetch_add(1, Ordering::Relaxed);
                BAND_ASKED_LATER[band(pos)].fetch_add(1, Ordering::Relaxed);
                // G0b: where the neighbour asked later was.
                let (center, radius) = super::terrain::cube_view();
                let d = (IVec2::new(pos.x, pos.z) - center).as_vec2().length();
                let (n_, us_) = if radius > 0 && d >= radius as f32 - 1.0 {
                    (&ORDER_EDGE, &ORDER_EDGE_US)
                } else if last_at.x != pos.x || last_at.z != pos.z {
                    (&ORDER_OTHER_COL, &ORDER_OTHER_COL_US)
                } else {
                    (&ORDER_SAME_COL, &ORDER_SAME_COL_US)
                };
                n_.fetch_add(1, Ordering::Relaxed);
                us_.fetch_add(later, Ordering::Relaxed);
            } else {
                ORDER_MOSTLY_SLOWER.fetch_add(1, Ordering::Relaxed);
                BAND_SLOWER[band(pos)].fetch_add(1, Ordering::Relaxed);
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
        // G0b: by distance.
        let here = band(pos);
        for (k, &(_, a, z)) in INTERVALS.iter().enumerate() {
            let (a, z) = (t[a as usize], t[z as usize]);
            if a != 0 && z >= a {
                s.band_stages[here][k].push(z - a);
            }
        }
        if let Some(was) = s.asked_in.remove(&pos) {
            s.band_asked[here][was as usize] += 1;
        }
        let b = &mut s.bands[here];
        if asked != 0 {
            b[0].push(now - asked);
        }
        for (k, (from, to)) in [(Stage::Taken, Stage::Ready), (Stage::Lit, Stage::Handed)]
            .into_iter()
            .enumerate()
        {
            let (a, z) = (t[from as usize], t[to as usize]);
            if a != 0 && z >= a {
                b[k + 1].push(z - a);
            }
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
    let (t, cpu) = (Instant::now(), crate::thread_cpu_ns());
    let r = f();
    BUSY_NS[i].fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
    BUSY_CPU_NS[i].fetch_add(crate::thread_cpu_ns().saturating_sub(cpu), Ordering::Relaxed);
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
        WARM => super::terrain_gpu::warm_threads(),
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
        .get_or_init(|| crate::config::try_by_name("core:load_times"))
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
            bands: Default::default(),
            band_stages: vec![vec![Vec::new(); INTERVALS.len()]; 3],
            asked_in: FxHashMap::default(),
            band_asked: [[0; 3]; 3],
        });
        for b in BUSY_NS.iter().chain(&BUSY_CPU_NS) {
            b.store(0, Ordering::Relaxed);
        }
        STARTS_WAIT_NS.store(0, Ordering::Relaxed);
        weft_noise::cache::WAIT_NS.store(0, Ordering::Relaxed);
        weft_noise::cache::WAITS.store(0, Ordering::Relaxed);
        STARTS_WAITS.store(0, Ordering::Relaxed);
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
            let cpu = BUSY_CPU_NS[i].swap(0, Ordering::Relaxed) as f64;
            // chiacraft (near-threads): and how much of that its threads were on a core.
            let on_core = if ns > 0.0 { format!(" (on a core {:.0}%)", cpu / ns * 100.0) } else { String::new() };
            format!("{name} {:.0}% of {}{on_core}", ns / 1e9 / secs / threads(i) as f64 * 100.0, threads(i))
        })
        .collect();
    let (sw, swn) = (STARTS_WAIT_NS.swap(0, Ordering::Relaxed), STARTS_WAITS.swap(0, Ordering::Relaxed));
    let pools = {
        let mut pools = pools;
        pools.push(format!("column starts waited on {swn} times, {:.0} ms", sw as f64 / 1e6));
        // chiacraft (near-threads): every column or grid-cell cache (heights, biomes, starts).
        let (cw, cwn) = (weft_noise::cache::WAIT_NS.swap(0, Ordering::Relaxed), weft_noise::cache::WAITS.swap(0, Ordering::Relaxed));
        pools.push(format!("column caches waited on {cwn} times, {:.0} ms", cw as f64 / 1e6));
        pools
    };
    let (b, b_ns, remeshed, replayed) = (
        PHASE_B_DONE.swap(0, Ordering::Relaxed),
        PHASE_B_NS.swap(0, Ordering::Relaxed),
        PHASE_B_REMESHED.swap(0, Ordering::Relaxed),
        PHASE_B_REPLAYED.swap(0, Ordering::Relaxed),
    );
    // Records of cubes dropped on the way never close: gone after a minute.
    let old = us(s).saturating_sub(60_000_000);
    s.cubes.retain(|_, t| t[Stage::Asked as usize] >= old);
    let cubes = &s.cubes;
    s.asked_in.retain(|p, _| cubes.contains_key(p));
    s.shown_at.retain(|_, t| *t >= old);
    let open = s.cubes.len();
    let by_band: Vec<String> = ["<128", "128-256", "256+"]
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let b = &mut s.bands[i];
            let mut q = [String::new(), String::new(), String::new()];
            for (k, v) in b.iter_mut().enumerate() {
                v.sort_unstable();
                q[k] = format!("{:.1}/{:.1}", pct(v, 0.5), pct(v, 0.95));
            }
            let n = b[0].len();
            for v in b.iter_mut() {
                v.clear();
            }
            format!(
                "{name} total {} n{n}, to ready {}, held {}, still being made mostly asked later {} made slower {}",
                q[0],
                q[1],
                q[2],
                BAND_ASKED_LATER[i].swap(0, Ordering::Relaxed),
                BAND_SLOWER[i].swap(0, Ordering::Relaxed)
            )
        })
        .collect();
    let by_band = format!("; by distance (blocks, ms p50/p95): {}", by_band.join("; "));
    // Near stages: each band's stages, and where its cubes were when asked for.
    let near: Vec<String> = ["<128", "128-256", "256+"]
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let asked = std::mem::take(&mut s.band_asked[i]);
            let stages: Vec<String> = INTERVALS
                .iter()
                .zip(s.band_stages[i].iter_mut())
                .filter(|(_, v)| !v.is_empty())
                .map(|(iv, v)| {
                    v.sort_unstable();
                    let q = format!("{} {:.1}/{:.1}", iv.0, pct(v, 0.5), pct(v, 0.95));
                    v.clear();
                    q
                })
                .collect();
            format!("{name} asked when <128 {}, 128-256 {}, 256+ {}: {}", asked[0], asked[1], asked[2], stages.join(", "))
        })
        .collect();
    let by_band = format!("{by_band}; stages by distance: {}", near.join(" | "));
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
    let (keep_b, keep_c, keep_ns, turns, full) =
        (take(&UNPACK_KEEP_BATCHES), take(&UNPACK_KEEP_COLS), take(&UNPACK_KEEP_NS), take(&SLOT_TURNS), take(&SLOT_FULL));
    let (rs, rs_n, rs_ns, cp_b, cp_ns) = (take(&RESCORES), take(&RESCORED), take(&RESCORE_NS), take(&COPY_BATCHES), take(&COPY_NS));
    let unpack = if cols > 0 {
        format!(
            "; unpack {cols} columns: {copied} cubes copied ({:.0} us a column), {dropped} dropped first; {warmed} warmed ({:.0} us each, {known} already known), {skipped} skipped; warm cells {lookups} looked up, {made} worked out ({remade} again), {:.0} ms of it working out; batch keep {keep_b} batches, {keep_c} columns, {:.0} ms ({:.1} ms a batch); GPU slot turns {turns}, {full} with no free read-back; queues scored again {rs} times ({rs_n} entries, {:.1} ms); {cp_b} batches copied out ({:.1} ms)",
            copy_ns as f64 / cols as f64 / 1000.0,
            warm_ns as f64 / warmed.max(1) as f64 / 1000.0,
            made_ns as f64 / 1e6,
            keep_ns as f64 / 1e6,
            keep_ns as f64 / 1e6 / keep_b.max(1) as f64,
            rs_ns as f64 / 1e6,
            cp_ns as f64 / 1e6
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
    let (rw, rg, rh, rc) = (take(&READY_WAITED), take(&READY_GEN_US), take(&READY_HELD_US), take(&READY_CLIENT_US));
    let (rmg, rmh, rn, ru) = (take(&READY_MOSTLY_GEN), take(&READY_MOSTLY_HELD), take(&READY_NONE), take(&READY_UNKNOWN));
    let (so, sr, sns) = (take(&SORTS), take(&SORT_READY), take(&SORT_NS));
    use super::terrain::{EARLY_AGAIN, EARLY_KEPT, EARLY_SENT};
    let (es, ea, ek) = (take(&EARLY_SENT), take(&EARLY_AGAIN), take(&EARLY_KEPT));
    let early = if es + ea + ek > 0 {
        format!("; handed over once lit {es}, sent again as their light changed {ea}, not sent again when settled {ek}")
    } else {
        String::new()
    };
    let on = [
        &ORDER_N,
        &ORDER_ASKED_US,
        &ORDER_ASKED_BEFORE,
        &ORDER_N_MAKE_US,
        &ORDER_P_MAKE_US,
        &ORDER_N_CUSTOM_US,
        &ORDER_P_CUSTOM_US,
        &ORDER_MOSTLY_ASKED,
        &ORDER_MOSTLY_SLOWER,
        &ORDER_EDGE,
        &ORDER_EDGE_US,
        &ORDER_OTHER_COL,
        &ORDER_OTHER_COL_US,
        &ORDER_SAME_COL,
        &ORDER_SAME_COL_US,
    ]
    .map(take);
    let order = if on[0] > 0 {
        let per = |us: u64| us as f64 / 1000.0 / on[0] as f64;
        format!(
            "; still being made: {} cubes, their last neighbour asked {:.1} ms after them ({} asked before them), made in {:.1} ms (custom {:.1}) against their own {:.1} ms (custom {:.1}); {} mostly asked later, {} mostly made slower; asked later: at the view's edge {} ({:.1} ms), in another column {} ({:.1} ms), in the same column {} ({:.1} ms)",
            on[0],
            per(on[1]),
            on[2],
            per(on[3]),
            per(on[5]),
            per(on[4]),
            per(on[6]),
            on[7],
            on[8],
            on[9],
            on[10] as f64 / 1000.0 / on[9].max(1) as f64,
            on[11],
            on[12] as f64 / 1000.0 / on[11].max(1) as f64,
            on[13],
            on[14] as f64 / 1000.0 / on[13].max(1) as f64
        )
    } else {
        String::new()
    };
    let wait = if rw + rn + ru + so > 0 {
        let per = |us: u64| us as f64 / 1000.0 / rw.max(1) as f64;
        format!(
            "; to ready: {rw} waited on a cube around them, after them its last one still being made {:.1} ms, held for its own {:.1} ms, on its way {:.1} ms on average ({rmg} mostly made, {rmh} mostly held), {rn} waited on none, {ru} not told; mesh order sorted {:.1} times a second ({:.0} ready on average, {:.1} ms a second)",
            per(rg),
            per(rh),
            per(rc),
            so as f64 / secs,
            sr as f64 / so.max(1) as f64,
            sns as f64 / 1e6 / secs
        )
    } else {
        String::new()
    };
    log::info!(
        target: "load",
        "load times per {secs:.1} s (ms p50/p95/max): {}; {open} open; pools busy: {}{phase_b}{unpack}{client}{bands}{wait}{order}{early}{by_band}",
        if parts.is_empty() { "none shown".to_string() } else { parts.join(", ") },
        pools.join(", ")
    );
    // chiacraft (12-01, debug): where `warm`'s time goes, by feature, over the same 5 s.
    if let Some(line) = ws::by_feature(crate::content::content(), 12) {
        log::info!(target: "load", "{line}");
    }
}
