//! chiacraft (G1, 11-30): two-phase finishing of the cubes this client makes itself
//! (`core:finish_two_phase`, on). A cube is shown once the features that can change what is drawn
//! are placed (phase A, `dim::finish_split`). The buried-only ones (ore veins,
//! `features::buried_prefix`) come later, here: on threads of the lowest priority, so after phase
//! A's work, cubes with air in them (cave walls) first.
//!
//! What phase B changes goes into the cube as a swap of cells: only where no feature of phase A
//! read or wrote the cell, so the cube ends exactly as one phase makes it, and only where the cube
//! still holds what it held (an edit since wins). The mesh is made again only when a changed cell
//! is beside one that isn't opaque (`ClientWorld::swap`). Otherwise (phase A read a cell an ore
//! takes, or an ore lights or shades unlike what it replaces) the cube's features are placed again
//! whole, as in one phase, and the cube replaced. The block aimed at has its cube's phase B done at
//! once (`force`), before anything reads it. The server never splits: its cubes are made whole, and
//! within its reach they replace these.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use crossbeam_channel::Sender;
use glam::IVec3;
use rustc_hash::FxHashMap;

use crate::content::content;
use crate::server::area::AreaFill;
use crate::world::Cube;

/// A cell phase B changed: (index in the cube, what it was, what it is now).
pub type SwapCell = (u16, u32, u32);

/// A cube waiting for its phase B.
pub struct Job {
    pub epoch: u64,
    pub dim: u32,
    pub seed: u64,
    pub pos: IVec3,
    pub before: crate::server::dim::Unfinished,
    /// chiacraft (G2): its first features the GPU put already (`terrain_gpu::gpu_ores`).
    pub from: usize,
    pub cols: Option<Arc<[weft_abi::TerrainColumn; 256]>>,
    pub edits: Arc<Vec<AreaFill>>,
    pub done: Sender<super::terrain::Made>,
    /// It has air: an ore in it may show (a cave's wall), so it goes first.
    pub air: bool,
    /// `core:terrain_check`: the blocks phase A gave, to check the finished cube.
    pub check: Option<Box<[u32]>>,
}

/// (air, nearest the way ahead, oldest, where): the greatest is next.
type Key = (bool, Reverse<i64>, Reverse<u64>, [i32; 3]);

struct Store {
    jobs: FxHashMap<IVec3, (u64, Job)>,
    /// Entries whose job went (done by `force`, or made again) are passed over.
    heap: BinaryHeap<Key>,
}

static STORE: LazyLock<Mutex<Store>> = LazyLock::new(|| Mutex::new(Store { jobs: FxHashMap::default(), heap: BinaryHeap::new() }));
static SEQ: AtomicU64 = AtomicU64::new(0);

/// `core:finish_two_phase` (on).
pub fn on() -> bool {
    static ID: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    ID.get_or_init(|| crate::config::try_by_name("core:finish_two_phase"))
        .is_none_or(|id| crate::config::get(id) != 0.0)
}

/// Windows' lowest thread priority (Linux: nice as below normal; macOS: as `set_priority`).
const PRIORITY_LOWEST: i32 = -2;

pub const THREADS: fn() -> usize = crate::workers;

fn pool() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(THREADS())
            .thread_name(|i| format!("phase b {i}"))
            .start_handler(|_| crate::set_priority(PRIORITY_LOWEST))
            .build()
            .expect("phase b pool")
    })
}

/// Cubes waiting for their phase B.
pub fn pending() -> usize {
    STORE.lock().unwrap().jobs.len()
}

/// Queues a cube's phase B.
pub fn push(job: Job) {
    let score = super::terrain_gpu::cube_score(job.pos, super::lod::ahead::points());
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    {
        let mut s = STORE.lock().unwrap();
        s.heap
            .push((job.air, Reverse(score), Reverse(seq), job.pos.to_array()));
        s.jobs.insert(job.pos, (seq, job));
    }
    pool().spawn(|| {
        super::cube_times::busy(super::cube_times::PHASE_B, || {
            let Some(job) = take() else { return };
            // Its cube goes with the view.
            if !super::terrain::left_behind(job.pos) {
                run(job);
            }
        })
    });
}

fn take() -> Option<Job> {
    let mut s = STORE.lock().unwrap();
    while let Some((_, _, Reverse(seq), p)) = s.heap.pop() {
        let p = IVec3::from_array(p);
        if s.jobs.get(&p).is_some_and(|(q, _)| *q == seq) {
            return s.jobs.remove(&p).map(|(_, j)| j);
        }
    }
    None
}

/// Does the phase B of the cube at `pos` now, if it waits for one: the cells it swapped in, for the
/// caller to put into its world at once (they also go the usual way, through the terrain thread).
pub fn force(pos: IVec3) -> Option<Vec<SwapCell>> {
    let job = STORE.lock().unwrap().jobs.remove(&pos)?.1;
    run(job)
}

/// Drops the phase B waiting for the cube at `pos`: the server sent its own.
pub fn forget(pos: IVec3) {
    STORE.lock().unwrap().jobs.remove(&pos);
}

/// A cube's phase B: its swap, or the cube placed again whole, sent to the terrain thread. The
/// cells swapped, if it was a swap.
fn run(job: Job) -> Option<Vec<SwapCell>> {
    let t = std::time::Instant::now();
    let c = content();
    let n = crate::features::buried_prefix(c, job.dim);
    let mut blocks: Vec<u32> = job.before.blocks.iter().map(|&b| b as u32).collect();
    let mut biomes = job.before.biomes;
    crate::features::place_range(
        c,
        job.dim,
        job.seed,
        job.pos,
        &mut blocks,
        &mut biomes,
        std::ptr::null(),
        u32::MAX,
        job.from.min(n)..n,
        None,
    );
    crate::generation::validate(c, job.dim, &mut blocks, "feature");
    let mut cells = Vec::new();
    let mut whole = false;
    for (i, (&was, &now)) in job.before.blocks.iter().zip(&blocks).enumerate() {
        let was = was as u32;
        if was == now {
            continue;
        }
        let (a, b) = (&c.states[was as usize], &c.states[now as usize]);
        if job.before.touched[i / 64] >> (i % 64) & 1 != 0 || a.light != b.light || a.absorb != b.absorb || a.opacity != b.opacity {
            whole = true;
            break;
        }
        cells.push((i as u16, was, now));
    }
    let out = if whole {
        super::cube_times::PHASE_B_REPLAYED.fetch_add(1, Ordering::Relaxed);
        let blocks: Vec<u32> = job.before.blocks.iter().map(|&b| b as u32).collect();
        // Its generator ran before phase A: these are its blocks after it.
        let (mut cube, _) =
            crate::server::dim::finish_split(c, job.dim, job.seed, job.pos, blocks, job.before.biomes, job.cols.clone(), true, 0, 0);
        if job.check.is_some() {
            check(&job, |i| cube.get(i));
        }
        crate::server::dim::prepare(c, job.dim, &job.edits, job.pos, &mut cube);
        let _ = job
            .done
            .send((job.epoch | super::terrain::REPLACE, job.pos, cube, None));
        None
    } else {
        if let Some(a) = &job.check {
            let mut fin = a.to_vec();
            for &(i, _, now) in &cells {
                fin[i as usize] = now;
            }
            check(&job, |i| fin[i]);
        }
        if !cells.is_empty() {
            let _ = job
                .done
                .send((job.epoch, job.pos, Cube::uniform(0, 0), Some(cells.clone())));
        }
        Some(cells)
    };
    super::cube_times::phase_b(job.pos, t.elapsed());
    out
}

/// `core:terrain_check` after phase B: the finished cube against the one made in one phase.
fn check(job: &Job, fin: impl Fn(usize) -> u32) {
    let want = crate::server::dim::generate(content(), job.dim, job.seed, job.pos);
    if let Some(i) = (0..4096).find(|&i| fin(i) != want.get(i))
        && super::terrain_gpu::GPU_MISMATCHES.fetch_add(1, Ordering::Relaxed) < 8
    {
        log::warn!("terrain after phase B differs at cube {} block {i}: {} instead of {}", job.pos, fin(i), want.get(i));
    }
}
