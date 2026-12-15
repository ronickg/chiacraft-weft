//! The world the client draws, made here rather than sent: cubes in view are generated from the
//! seed exactly as the server would, the dimension's area edits are made on them and they are
//! lit here. The server sends only what it simulates around players and what differs from
//! generation (`ToClient::Saved`, then the cubes); those replace what was generated. Runs on its
//! own thread and hands the client world finished cubes, a batch per round.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use weft_abi::entry_kind as ek;

use crossbeam_channel::{Receiver, Sender, select, unbounded};
use glam::{IVec2, IVec3};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::content::{Content, content};
use crate::server::area::{self, AreaFill};
use crate::world::light::{self, CubeMap, Lighter, SkyBelow};
use crate::world::{Cube, View};

/// chiacraft (light-load): (cube, [(cell index, light)]) the server relit (`ToClient::Blocks::light`).
pub type CellLight = Vec<(IVec3, Vec<(u16, u32)>)>;

pub enum In {
    Reset {
        dim: u32,
        seed: u64,
    },
    View {
        center: IVec3,
        radius: i32,
    },
    /// A cube the server sent: it wins over generation from now on. `edit`: sent again because
    /// it changed (shown whole with the rest of its round).
    Cube {
        pos: IVec3,
        cube: Arc<Cube>,
        edit: bool,
    },
    /// chiacraft (light-load): with the server's light of the cells it changed, when it relit them.
    Blocks(Vec<(IVec3, u32)>, Vec<(IVec3, crate::world::placement::CellLayout)>, Option<CellLight>),
    SpaceLanded(u64),
    Unload(IVec3),
    Saved(Vec<IVec3>),
    Edits {
        edits: Vec<AreaFill>,
        all: bool,
    },
    /// Every cube held within `reach` cubes of `center` lit again from nothing (`area::relight_anew`).
    Relight {
        center: IVec3,
        reach: i32,
    },
    /// What came from the server in one frame, handled in one round (one batch out).
    Many(Vec<In>),
}

/// Cubes around one that are not there and not waited for (`cube::around_mask` bits).
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Around {
    /// Never coming, or hidden: solid ground as far as its faces go.
    pub hidden: u32,
    /// Over a column whose ground came first: empty sky for now.
    pub sky: u32,
    /// The server sent it (saved, or changed): its biomes are the column's, over any this
    /// client made itself (chiacraft: an imported world's cubes, `chiacraft::mc_import`).
    pub from_server: bool,
}

pub enum Out {
    /// `around`: which cubes around it not to wait for.
    Cube {
        pos: IVec3,
        cube: Arc<Cube>,
        around: Around,
    },
    /// chiacraft (light-load): with the server's light of the cells it changed, when it relit them.
    Blocks(Vec<(IVec3, u32)>, Vec<(IVec3, crate::world::placement::CellLayout)>, Option<CellLight>),
    Unload(IVec3),
    /// chiacraft (G1): phase B's cells for a cube the client world has (`phase_b`).
    Swap(IVec3, Vec<super::phase_b::SwapCell>),
    /// The view now spans cubes `lo..=hi` up and down.
    Range {
        lo: i32,
        hi: i32,
    },
    /// chiacraft (mesh wait L2, `core:near_check`): every cube the client world should have, as
    /// this thread has it now, for the client to compare with its own (`ClientWorld::near_check`).
    /// After everything handed over before it, so the client has all of those.
    Check(Vec<(IVec3, Arc<Cube>)>),
}

/// What one round handed over: the resets it comes after, whether it has to be shown whole
/// (it carries edits: the server's cubes and blocks, area edits; loading is shown as it comes),
/// and what.
pub struct Batch {
    pub resets: u64,
    pub whole: bool,
    pub out: Vec<Out>,
    pub landings: Vec<u64>,
}

/// The client's end: send what the server says and where the player is, take finished batches.
pub struct TerrainHandle {
    pub tx: Sender<In>,
    /// Batches with the number of resets they come after.
    pub rx: Receiver<Batch>,
    /// Cubes to generate, generating or waiting for the one above: 0 when the view is complete.
    pub pending: Arc<AtomicU64>,
}

/// `gpu`: where jobs go while `gpu_on` (the GPU makes the terrain, `terrain_gpu`).
pub fn spawn(gpu: Sender<super::terrain_gpu::Job>, gpu_on: Arc<std::sync::atomic::AtomicBool>) -> TerrainHandle {
    let (tx, in_rx) = unbounded();
    let (out_tx, rx) = unbounded();
    let pending = Arc::new(AtomicU64::new(0));
    let p = pending.clone();
    std::thread::Builder::new()
        .name("terrain".into())
        .spawn(move || {
            let (gen_tx, gen_rx) = unbounded();
            let mut t = Terrain::new(p, gen_tx);
            t.gpu = Some((gpu, gpu_on));
            t.run(in_rx, gen_rx, out_tx);
        })
        .expect("terrain thread");
    TerrainHandle { tx, rx, pending }
}

/// Whether the visibility fill picks what is generated (`core:client_visibility`: 0 never, 1
/// always, 2 when the CPU makes the terrain). It saves a sixth of the cubes, but its front
/// moving out reaches cubes next to ones already meshed, which are meshed again: with the GPU
/// making terrain that costs more than it saves (view 32: 6 s instead of 4, view 64: about the
/// same), with the CPU it saves (view 64: 47 s instead of 57).
fn visibility_on(gpu: bool) -> bool {
    let c = content();
    match c
        .game
        .catalog
        .ids(ek::CONFIG)
        .get("core:client_visibility")
        .map(|&id| crate::config::get(id) as i32)
    {
        Some(0) => false,
        Some(1) => true,
        _ => !gpu,
    }
}

/// Batches the client may have waiting before no more terrain is asked for.
const BACKLOG: usize = 8;

/// What is asked first of a column seen from above: its ground and this many cubes either way
/// (trees above, the sides of what is not flat under). The rest of a column is empty sky or
/// hidden underground, more than nine cubes in ten of it at the longest view, and comes once
/// the ground of every column in view has.
const BAND: i32 = 2;

/// chiacraft (near cubes, 11-30): `core:band_margin`, `BAND` (2) unless set: 0 puts a band's top
/// at its highest ground, under trees and cliff lips, so `band_sky` guesses wrong often (a test
/// of its correction, `check_band_sky`).
fn band_margin() -> i32 {
    crate::config::by_name("core:band_margin").map_or(BAND, |id| crate::config::get(id) as i32)
}

/// Cubes queued at most for the rest of the columns while the player moves, so that the ground
/// of columns coming into view never waits long behind them.
const REST_BACKLOG: usize = 8192;

/// Columns this close (in cubes) to a player near the ground come whole at once.
const WHOLE_NEAR: i32 = 12;

/// The cube heights of column (`col` in cubes) where its ground lies, `BAND` around it.
fn band_of(def: &crate::content::DimensionDef, seed: u64, col: IVec2) -> Option<(i32, i32)> {
    def.terrain.as_ref()?;
    let (x, z) = (col.x * 16, col.y * 16);
    let (mut lo, mut hi) = (i32::MAX, def.sea_level().unwrap_or(i32::MIN));
    for (dx, dz) in [(8, 8), (0, 0), (15, 0), (0, 15), (15, 15)] {
        let h = def.column(seed, x + dx, z + dz)?.height;
        (lo, hi) = (lo.min(h), hi.max(h));
    }
    let m = band_margin();
    Some(((lo >> 4) - m, (hi >> 4) + m))
}

/// Threads for lighting what arrived: the background pool's queue is long with generation and
/// meshing while loading, and the terrain thread waits for this. Below normal priority like the
/// other bulk work: the frame's culling comes first.
/// chiacraft: how often the waiting cubes are joined at most, unless `INSERT_MANY` wait.
const INSERT_EVERY: Duration = Duration::from_millis(4);
const INSERT_MANY: usize = 1024;
/// chiacraft: fewer items than this go through the terrain light pool's steps on the terrain
/// thread itself (handing them out cost more than the work).
const POOL_MIN: usize = 512;

pub fn pool() -> &'static rayon::ThreadPool {
    static POOL: crate::Pool = crate::Pool::new();
    // chiacraft (lod-ab, 11-27): normal priority, as the terrain thread waiting on it: below normal,
    // with meshing and generation filling every core, fly_load's calls had under one of its threads
    // busy (light runs 368 ms of wall a second for 214 ms of work).
    crate::pool(&POOL, "terrain light", crate::workers(), false)
}

/// chiacraft (mesh wait L2, 12-01): `core:hand_over_lit` (off). A cube goes to the client world
/// once lit, not held until the 26 around it are here too: the client waits for its 26 to come
/// itself, so a cube no longer waits for its neighbours' neighbours (M0, m0U: 99 % of near cubes
/// waited on a neighbour lit already but held, 99 ms on average at 20x). Its light as it changes
/// goes after it, as for any cube handed over; once settled it is handed over again only if what
/// the client got differs. Off: held until its 26 are here, as upstream. Read once.
/// 2 (L2b, nc43: 1 sent each early cube again on every light change, +29 % cubes for the client at
/// 20x and the worst 5x frame 29 -> 37 ms): sent once lit and once settled, not in between; the
/// client meshes it with the light it had when lit until it settles.
fn hand_over_lit() -> u8 {
    static ON: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::by_name("core:hand_over_lit").map_or(0, |id| crate::config::get(id).clamp(0.0, 2.0) as u8))
}

/// chiacraft (generation order G1, 12-01): `core:ask_groups` (0, off). The columns of the view asked
/// in world-aligned squares of this many columns a side, each square when its first column's turn
/// comes, so the cubes around a cube are asked together, not hundreds of columns apart (G0b, g0bU:
/// at Ultra 20x the neighbour a cube waited on longest was in another column in 110k of 113k
/// cubes, asked 116 ms after it on average). The order of the squares stays the view's. Read once.
fn ask_groups() -> i32 {
    static N: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    *N.get_or_init(|| crate::config::by_name("core:ask_groups").map_or(0, |id| crate::config::get(id) as i32))
}

/// G1: `offsets` (in the view's order around `center`) put in squares of `n` columns a side,
/// world-aligned: each square at its first column's place, its columns in their own order.
fn group_columns(offsets: &mut [IVec2], center: IVec2, n: i32) {
    let mut first: FxHashMap<IVec2, usize> = FxHashMap::default();
    let key = |o: IVec2| IVec2::new((center.x + o.x).div_euclid(n), (center.y + o.y).div_euclid(n));
    for (i, &o) in offsets.iter().enumerate() {
        first.entry(key(o)).or_insert(i);
    }
    let mut ranked: Vec<(usize, usize, IVec2)> = offsets
        .iter()
        .enumerate()
        .map(|(i, &o)| (first[&key(o)], i, o))
        .collect();
    ranked.sort_unstable_by_key(|&(g, i, _)| (g, i));
    for (slot, (_, _, o)) in offsets.iter_mut().zip(ranked) {
        *slot = o;
    }
}

/// chiacraft (L2): `core:near_check`, live: set to a new number (a script after a leg), the client
/// compares every cube it has with this thread's (`Out::Check`).
fn near_check_asked() -> f64 {
    crate::config::by_name("core:near_check").map_or(0.0, crate::config::get)
}

/// chiacraft (L2): cubes handed over once lit (`hand_early`), sent again as their light changed,
/// and not sent again when settled (the client had them as they are), for the log.
pub static EARLY_SENT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static EARLY_AGAIN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static EARLY_KEPT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// chiacraft (terrain thread T1, `core:terrain_helps`): the terrain thread takes part in its own
/// calls on the light pool instead of waiting idle on them (nc36 b1U, Ultra 20x: "insert: light
/// runs" 300-470 ms of wall a second for 50-390 ms of work, 0.2-0.8 of the pool's 14 threads,
/// which the full finish, unpack and mesh pools kept off the CPU). Read once.
fn terrain_helps() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::by_name("core:terrain_helps").is_some_and(|id| crate::config::get(id) != 0.0))
}

/// chiacraft (T1): `f` over `0..n` cut in runs of `per`, on the light pool and on this thread
/// alike: each takes the next run until none is left, so this thread never waits while there is
/// work it could do. The results in the runs' order, as a parallel `collect` gives them.
fn helped<R: Send>(n: usize, per: usize, f: impl Fn(std::ops::Range<usize>) -> R + Sync) -> Vec<R> {
    use std::sync::atomic::AtomicUsize;
    let per = per.max(1);
    let runs = n.div_ceil(per);
    let next = AtomicUsize::new(0);
    let done: std::sync::Mutex<Vec<(usize, R)>> = std::sync::Mutex::new(Vec::with_capacity(runs));
    let work = || {
        let mut mine = Vec::new();
        loop {
            let k = next.fetch_add(1, Ordering::Relaxed);
            if k >= runs {
                break;
            }
            mine.push((k, f(k * per..((k + 1) * per).min(n))));
        }
        done.lock().unwrap().extend(mine);
    };
    let helpers = runs.saturating_sub(1).min(pool().current_num_threads());
    pool().in_place_scope(|s| {
        for _ in 0..helpers {
            s.spawn(|_| work());
        }
        work();
    });
    let mut done = done.into_inner().unwrap();
    done.sort_unstable_by_key(|d| d.0);
    done.into_iter().map(|d| d.1).collect()
}

/// chiacraft (T1): items per run for `helped` over `n` cheap items (a few per thread and more).
fn helped_per(n: usize) -> usize {
    n / (pool().current_num_threads() * 4).max(1)
}

/// chiacraft (terrain thread T2, `core:bands_ahead`): the next `BANDS_AHEAD` columns' ground
/// bands worked out on the light pool while the terrain thread asks for these, instead of it
/// waiting for them (nc36 b1U: "request: bands" up to 300 ms a second); and a column whose cube
/// column's heights the GPU's columns, the cache or the cube jobs' CPU-made heights already hold
/// takes them there (`band_known`). Read once.
fn bands_ahead() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::by_name("core:bands_ahead").is_some_and(|id| crate::config::get(id) != 0.0))
}

/// chiacraft (T2): bands found for columns (`band_of`'s `None` kept, as it found none).
type Bands = Vec<(IVec2, Option<(i32, i32)>)>;

/// Columns whose bands one job works out ahead (as `find_bands_inner`'s 1024, and the columns
/// beside them).
const BANDS_AHEAD: usize = 1024;

/// chiacraft (T2): `band_of` with the cube jobs' CPU-made heights in reach of `TerrainGen::column`
/// (as `warm` has them with `core:site_customs`, compared under `core:terrain_check`): a column
/// whose cube column was asked takes its mods' heights from there. The same entry point
/// (`DimensionDef::column`) as `band_of`, the same values. With `core:load_times`, where each
/// of its columns came from is counted (`cube_times::BAND_FROM`).
fn band_known(def: &crate::content::DimensionDef, seed: u64, col: IVec2) -> Option<(i32, i32)> {
    let _jobs = crate::server::terrain::JobCustoms::new(&def.custom_cache);
    if super::cube_times::on()
        && let Some(t) = &def.terrain
    {
        for (dx, dz) in [(8, 8), (0, 0), (15, 0), (0, 15), (15, 15)] {
            let from = t.column_source(seed, col.x * 16 + dx, col.y * 16 + dz);
            super::cube_times::BAND_FROM[from].fetch_add(1, Ordering::Relaxed);
        }
    }
    band_of(def, seed, col)
}

/// The terrain as the visibility fill sees it.
struct Seen<'a> {
    cubes: &'a FxHashMap<IVec3, Arc<Cube>>,
    conn: &'a mut FxHashMap<IVec3, u16>,
}

impl crate::server::visibility::Cubes for Seen<'_> {
    fn has(&self, pos: IVec3) -> bool {
        self.cubes.contains_key(&pos)
    }
    fn connectivity(&mut self, c: &Content, pos: IVec3) -> Option<u16> {
        let cube = self.cubes.get(&pos)?;
        Some(
            *self
                .conn
                .entry(pos)
                .or_insert_with(|| crate::server::dim::see_through(c, cube)),
        )
    }
}

struct Map<'a>(&'a mut FxHashMap<IVec3, Arc<Cube>>);

/// The cubes around one the server sent: its light and that of the others it sent is final, so
/// only cubes made here take part, giving and getting.
struct Sent<'a> {
    cubes: &'a mut FxHashMap<IVec3, Arc<Cube>>,
    server: &'a FxHashSet<IVec3>,
    /// Where the server has its own cube (`In::Saved`): one made here is a wrong guess there.
    saved: &'a FxHashSet<IVec3>,
    sent: IVec3,
}

impl CubeMap for Sent<'_> {
    fn cube(&self, c: IVec3) -> Option<&Cube> {
        self.cubes.get(&c).map(|a| &**a)
    }
    fn cube_mut(&mut self, c: IVec3) -> Option<&mut Cube> {
        if c != self.sent && self.server.contains(&c) {
            return None;
        }
        self.cubes.get_mut(&c).map(Arc::make_mut)
    }
    fn writable(&self, c: IVec3) -> bool {
        c == self.sent || !self.server.contains(&c)
    }
    fn gives_light(&self, c: IVec3) -> bool {
        !self.server.contains(&c) && !self.saved.contains(&c)
    }
}

/// The cubes, to read only.
struct Read<'a>(&'a FxHashMap<IVec3, Arc<Cube>>);

impl CubeMap for Read<'_> {
    fn cube(&self, c: IVec3) -> Option<&Cube> {
        self.0.get(&c).map(|a| &**a)
    }
    fn cube_mut(&mut self, _: IVec3) -> Option<&mut Cube> {
        None
    }
}

/// A run of cubes down a column being lit on a worker: its own cubes, over the ones already
/// in (read only: light toward them spreads out later, `outward`).
struct Run<'a> {
    cubes: &'a FxHashMap<IVec3, Arc<Cube>>,
    /// Its cubes by height below `top` (none where one was left out).
    own: Vec<Option<(IVec3, Cube)>>,
    top: IVec3,
}

impl Run<'_> {
    fn slot(&self, c: IVec3) -> Option<usize> {
        let i = self.top.y - c.y;
        (c.x == self.top.x && c.z == self.top.z && i >= 0 && (i as usize) < self.own.len() && self.own[i as usize].is_some())
            .then_some(i as usize)
    }
}

impl CubeMap for Run<'_> {
    fn cube(&self, c: IVec3) -> Option<&Cube> {
        match self.slot(c) {
            Some(i) => self.own[i].as_ref().map(|o| &o.1),
            None => self.cubes.get(&c).map(|a| &**a),
        }
    }
    fn cube_mut(&mut self, c: IVec3) -> Option<&mut Cube> {
        let i = self.slot(c)?;
        self.own[i].as_mut().map(|o| &mut o.1)
    }
    fn writable(&self, c: IVec3) -> bool {
        self.slot(c).is_some()
    }
}

/// Lights a run down a column (top first) against `cubes`. Each cube came lit on its own as if
/// open sky were above it (`lit`, unless an edit came since): right when the cube above lets
/// full sky through, and without its sky light when none comes through (block light does not
/// depend on it); otherwise lit again. A cube above that is not here yet gives no sky, as on the
/// server: when it comes its light flows down (`outward`, `light_sent`). Light is only ever
/// added as cubes come, so it may never start above the truth; from below it ends the same
/// whatever order the cubes came in.
fn light_run(
    c: &Content,
    def: &crate::content::DimensionDef,
    cubes: &FxHashMap<IVec3, Arc<Cube>>,
    hi: i32,
    run: Vec<(IVec3, Cube, bool)>,
) -> Vec<(IVec3, Cube)> {
    let top = run[0].0;
    let mut map = Run { cubes, own: Vec::with_capacity((top.y - run[run.len() - 1].0.y + 1) as usize), top };
    for (pos, mut cube, lit) in run {
        // Open sky only where nothing can be above: the world's top or the view's. (Weft took any
        // cube above not here yet for open sky, a column's ground being asked before what is over
        // it: a guess that lit caves and overhangs full when wrong, and added light is never
        // taken back, so it stayed or not by which cube came first.)
        let open_above = light::open_above(def, pos.y) || pos.y >= hi;
        let sky = if def.sky_light { light::sky_below(map.cube(pos + IVec3::Y), open_above) } else { SkyBelow::Full };
        let prelit = lit && sky != SkyBelow::Partial;
        if prelit && sky == SkyBelow::Dark {
            cube.mask_light(!0xFF);
        }
        // chiacraft (light-runs): which kind of cube the time goes to (`diag::LIGHT_RUN_KINDS`).
        let kind = match cube.uniform_state() {
            Some(s) if c.tight[s as usize].dark() => 2,
            Some(_)
                if cube
                    .uniform_light()
                    .is_some_and(|l| (l & 0xFF) as u8 == light::SKY_FULL) =>
            {
                0
            }
            Some(_) => 1,
            None if prelit => 3,
            None => 4,
        };
        let t = std::time::Instant::now();
        map.own.resize_with((top.y - pos.y) as usize, || None);
        map.own.push(Some((pos, cube)));
        let mut lighter = Lighter::new(&mut map, c, def.sky_light);
        if prelit {
            lighter.light_prelit(pos);
        } else {
            lighter.light_new(pos, open_above);
        }
        drop(lighter);
        crate::diag::LIGHT_RUN_N[kind].fetch_add(1, Ordering::Relaxed);
        crate::diag::LIGHT_RUN_NS[kind].fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }
    map.own.into_iter().flatten().collect()
}

impl CubeMap for Map<'_> {
    fn cube(&self, c: IVec3) -> Option<&Cube> {
        self.0.get(&c).map(|a| &**a)
    }
    fn cube_mut(&mut self, c: IVec3) -> Option<&mut Cube> {
        self.0.get_mut(&c).map(Arc::make_mut)
    }
}

/// A generated cube: the round it was asked in (`Terrain::epoch`), where, what.
/// (round, cube, what was made, chiacraft G1: phase B's cells to swap in, `phase_b`).
pub type Made = (u64, IVec3, Cube, Option<Vec<super::phase_b::SwapCell>>);

/// chiacraft (lod-ab 11-29, fast flight): the terrain thread's view (centre x, z and radius in
/// cubes, radius 0 for none), read by the GPU queue and the finishing workers to work nearest the
/// current centre first and to drop jobs for places left behind (`core:cube_queue_near`).
static CUBE_VIEW: [std::sync::atomic::AtomicI32; 3] =
    [std::sync::atomic::AtomicI32::new(0), std::sync::atomic::AtomicI32::new(0), std::sync::atomic::AtomicI32::new(0)];
/// Set in a `Made`'s round: the job was dropped, nothing made (the terrain thread may ask again).
pub const DROPPED: u64 = 1 << 63;
/// chiacraft (G1): set in a `Made`'s round: the cube placed again whole after phase B, in place of
/// the one made before (`phase_b`).
pub const REPLACE: u64 = 1 << 62;
/// Cube jobs dropped out of view: in the GPU queue, at unpacking, before finishing.
pub static CUBES_DROPPED: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

/// chiacraft (job-backpressure, 12-06, the flight measure): cube jobs in flight now (asked, not
/// back), cubes made, and cubes made for a place no longer in view when they came back (the work
/// wasted: the camera had moved past them).
pub static CUBES_IN_FLIGHT: AtomicU64 = AtomicU64::new(0);
pub static CUBES_MADE: AtomicU64 = AtomicU64::new(0);
pub static CUBES_MADE_GONE: AtomicU64 = AtomicU64::new(0);

/// chiacraft (saved-guess, 12-07): cubes made here that the server then said it has its own of
/// (`In::Saved`), and how many of them were dropped (`core:drop_saved_guesses`).
pub static SAVED_GUESSES: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// chiacraft (cube-ground, 12-08): `core:import_guesses` (0: none). In a world whose saved cubes
/// were not made by our terrain formula (an imported one: the server sent its far grid,
/// `lod::imported`), a cube made here is a wrong guess by construction (our formula's mountain
/// where the import has a forest: the grey walls of gw1A/A2 at cold 20x, 12k-15k of them dropped
/// in 5 s); with 0 none is made and the far land stands in till the server's cube comes. Our own
/// worlds keep their guesses (right there). 1 = guesses everywhere, as before.
/// chiacraft (cube-ground, 12-08): `core:import_wait_ms` (2000; 0 = off). After a join or a change
/// of dimension the server's `LodFar` says whether the world is imported; till it comes (or this
/// long passes: a server with no storage sends none) no guesses are made, so none from our formula
/// land in an imported world before the client knows it is one.
fn import_hold(dim: u32, since: std::time::Instant) -> bool {
    if super::lod::import_known(dim) {
        return false;
    }
    let ms = crate::config::try_by_name("core:import_wait_ms").map_or(2000.0, crate::config::get);
    (since.elapsed().as_secs_f64() * 1000.0) < ms
}

/// chiacraft (import-guards, 12-09): `core:lod_saved_not_sky` (on): in an imported world a cube the
/// server has (`In::Saved`) and that is not here yet is never taken as sky over the cube under it
/// (`Terrain::around_of`); 0 = as before.
fn saved_not_sky() -> bool {
    crate::config::try_by_name("core:lod_saved_not_sky").is_none_or(|id| crate::config::get(id) != 0.0)
}

fn import_guesses(dim: u32) -> bool {
    !super::lod::imported(dim) || crate::config::try_by_name("core:import_guesses").is_some_and(|id| crate::config::get(id) != 0.0)
}

/// `core:drop_saved_guesses` (on; off keeps a wrong guess drawn till the server's cube comes).
fn drop_saved_guesses() -> bool {
    crate::config::try_by_name("core:drop_saved_guesses").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (saved-guess near, 12-07): `core:saved_keep_near`, columns (square) around the view's centre
/// where a wrong guess is kept: the far land is masked out there, so a drop showed nothing.
fn saved_keep_near() -> i32 {
    crate::config::try_by_name("core:saved_keep_near").map_or(3, |id| crate::config::get(id).max(0.0) as i32)
}

/// Counts `wrong` guesses (`SAVED_GUESSES`) and logs the totals at most every 5 s while they grow.
fn note_saved_guesses(wrong: u64, dropped: u64) {
    if wrong == 0 {
        return;
    }
    SAVED_GUESSES[0].fetch_add(wrong, Ordering::Relaxed);
    SAVED_GUESSES[1].fetch_add(dropped, Ordering::Relaxed);
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if last.is_none_or(|t| t.elapsed() >= Duration::from_secs(5)) {
        *last = Some(std::time::Instant::now());
        log::info!(
            target: "load",
            "saved guesses: {} cubes made here where the server has its own, {} dropped for the far land till it comes",
            SAVED_GUESSES[0].load(Ordering::Relaxed),
            SAVED_GUESSES[1].load(Ordering::Relaxed)
        );
    }
}

/// chiacraft (import-guards, `core:test_cube_send_stall`): saved cubes kept back since the last line.
static TEST_STALLED: AtomicU64 = AtomicU64::new(0);

/// chiacraft (import-guards, 12-09): server cubes of an imported world with something in them
/// that the server never said were saved (`In::Saved`): its formula's, beside or inside the
/// import. Logged at most each second while they come, with the box they came in.
fn note_unsaved_cube(pos: IVec3) {
    static SEEN: std::sync::Mutex<Option<(std::time::Instant, u64, IVec3, IVec3)>> = std::sync::Mutex::new(None);
    let mut g = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let (since, n, lo, hi) = g.get_or_insert((std::time::Instant::now(), 0, pos, pos));
    *n += 1;
    *lo = lo.min(pos);
    *hi = hi.max(pos);
    if since.elapsed() >= Duration::from_secs(1) {
        log::info!(
            target: "load",
            "import probe (client): {n} server cubes with blocks the server never said were saved, in {:.1} s, cubes {lo} to {hi}",
            since.elapsed().as_secs_f64()
        );
        *g = None;
    }
}

/// `core:cube_queue_near` (on; off is upstream's FIFO with no dropping).
/// chiacraft (lod-ab N2): how often `release_held` looks.
const RELEASE_EVERY: std::time::Duration = std::time::Duration::from_millis(50);

/// chiacraft (lod-ab N2, 11-29): cubes handed over early by `release_held`, for the log.
pub static CUBES_RELEASED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `core:cube_hold_ms`: how long a made cube waits for a neighbour still to come before it is
/// handed over without it (0: until it comes, upstream).
fn cube_hold() -> std::time::Duration {
    crate::config::by_name("core:cube_hold_ms")
        .map_or(std::time::Duration::from_millis(250), |id| std::time::Duration::from_millis(crate::config::get(id).max(0.0) as u64))
}

/// chiacraft (near cubes, 11-30): `core:band_sky` (on). A column's ground band comes before the
/// cubes over it (`request`), so its top cube was lit with nothing above and no sky light: the
/// whole band drew dark (navy under the pack past its shadow reach) until the rest of the column
/// came. On, a run reaching the band's top in a column not asked whole yet is lit as under open
/// sky, as `readiness_by` already takes what is above the band for sky. Off: dark until the cube
/// above comes (the 11-29 behaviour).
fn band_sky() -> bool {
    crate::config::by_name("core:band_sky").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (near cubes, 11-30): whether nothing but air lies in a cube's top layer. A band top
/// with water (or anything) up to its top goes on above it: a lake deeper than the band's margin,
/// its floor the band. `band_sky` lit such a floor as under open sky, and with the water cubes over
/// it still to come the lit floor showed through as bright green tiles (nc13: Ultra 20x, the lake at
/// 8.5 s); dark, as without `band_sky`, it looked like deep water. Not guessed there.
fn top_layer_air(cube: &Cube) -> bool {
    use crate::world::cube::{SIZE, index};
    match cube.uniform_state() {
        Some(s) => s == crate::content::AIR,
        None => (0..SIZE).all(|z| (0..SIZE).all(|x| cube.get(index(x, SIZE - 1, z)) == crate::content::AIR)),
    }
}

/// Band tops lit as under open sky (`band_sky`), and those whose cube above then came and did
/// not let full sky through (the guess wrong: lit brighter than true), for the log.
pub static BAND_SKY_GUESSED: AtomicU64 = AtomicU64::new(0);
pub static BAND_SKY_WRONG: AtomicU64 = AtomicU64::new(0);

pub fn cube_queue_near() -> bool {
    crate::config::by_name("core:cube_queue_near").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// The view's centre column and radius now (radius 0: none).
pub fn cube_view() -> (IVec2, i32) {
    let v = &CUBE_VIEW;
    (IVec2::new(v[0].load(Ordering::Relaxed), v[1].load(Ordering::Relaxed)), v[2].load(Ordering::Relaxed))
}

/// Whether a job at `pos` is for a column more than two cubes past the view now (as `set_view`
/// unloads them).
pub fn left_behind(pos: IVec3) -> bool {
    let (center, radius) = cube_view();
    radius > 0 && (IVec2::new(pos.x, pos.z) - center).length_squared() > (radius + 2) * (radius + 2)
}

pub(super) fn drop_counts() -> [u64; 4] {
    let [queued, unpacked, finishing] = CUBES_DROPPED.each_ref().map(|n| n.load(Ordering::Relaxed));
    [queued, unpacked, finishing, CUBES_RELEASED.load(Ordering::Relaxed)]
}

/// Tells the terrain thread a job was dropped (`stage`: 0 queue, 1 unpacking, 2 finishing).
pub fn drop_job(done: &Sender<Made>, epoch: u64, pos: IVec3, stage: usize) {
    CUBES_DROPPED[stage].fetch_add(1, Ordering::Relaxed);
    let _ = done.send((epoch | DROPPED, pos, Cube::uniform(0, 0), None));
}

struct Terrain {
    dim: u32,
    seed: u64,
    /// Bumped on every reset: cubes asked for before it are dropped when they come.
    epoch: u64,
    active: bool,
    cubes: FxHashMap<IVec3, Arc<Cube>>,
    /// Sent by the server: never replaced by generation.
    server: FxHashSet<IVec3>,
    /// The server says they differ from generation and will send them: not generated.
    saved: FxHashSet<IVec3>,
    edits: Arc<Vec<AreaFill>>,
    view: View,
    /// Lowest and highest cube loaded (`lo..=hi`), for the current view.
    lo: i32,
    hi: i32,
    /// Columns by distance from the center, and how far the scan for missing cubes got.
    offsets: Vec<IVec2>,
    cursor: usize,
    /// Columns with every cube loaded, asked for or saved, for the current `lo..=hi`.
    done: FxHashSet<IVec2>,
    /// Where the ground of columns lies (`band_of`), and the columns whose ground was asked for.
    bands: FxHashMap<IVec2, (i32, i32)>,
    ground_done: FxHashSet<IVec2>,
    /// How far the scan for the rest of the columns got, after `cursor` for their ground.
    rest_cursor: usize,
    /// When the view last moved.
    moved: std::time::Instant,
    generating: FxHashSet<IVec3>,
    /// Generated, waiting for the cube above (sky light comes from it); whether its light from
    /// the worker still holds (an edit that came meanwhile changed its blocks).
    waiting: FxHashMap<IVec3, (Cube, bool)>,
    gen_tx: Sender<Made>,
    out: Vec<Out>,
    landings: Vec<u64>,
    pending: Arc<AtomicU64>,
    gpu: Option<(Sender<super::terrain_gpu::Job>, Arc<std::sync::atomic::AtomicBool>)>,
    /// The features of this dimension whose heights the CPU gives the GPU (chiacraft, mods'
    /// own features); `None`: the GPU cannot make its terrain.
    gpu_custom: Option<Arc<Vec<usize>>>,
    /// chiacraft (gpu-land): the landform made on the GPU (`terrain_gpu::describe_with`), whose
    /// tables each cube column's jobs carry.
    gpu_land: Option<usize>,
    /// chiacraft (compiled-terrain, 12-06): `terrain_gpu::land_ready` when `gpu_custom` and
    /// `gpu_land` were described; they are described again once it changes (a cold start's GPU
    /// terrain, deferred while its pipelines compile, turns its landform on later: jobs described
    /// without it gave the shader the wrong layout, about a quarter of the cubes differing).
    gpu_land_ready: bool,
    vis: crate::server::visibility::Visibility,
    /// Which faces of each cube see each other, for `vis`; cubes changed since go into
    /// `edited`, and the fill looks at them again.
    conn: FxHashMap<IVec3, u16>,
    edited: Vec<IVec3>,
    /// Cubes not handed to the client world yet (waiting for their neighbors, or just put
    /// in); the others in `cubes` it has. Kept this way round: it is the small set.
    held: FxHashSet<IVec3>,
    /// chiacraft (lod-ab N2, 11-29): since when each held cube has waited (seen by `release_held`),
    /// and when that last looked.
    held_since: FxHashMap<IVec3, std::time::Instant>,
    released_at: std::time::Instant,
    /// chiacraft (mesh wait L2, `core:hand_over_lit`): held cubes the client world has already, as
    /// handed over once lit (`hand_early`): the copy it got (its address) and what it was told
    /// not to wait for. Held still, so all that settles a held cube settles these; handed over
    /// for good, they are not sent again unless that changed.
    early: FxHashMap<IVec3, (usize, Around)>,
    /// chiacraft (L2): the last `core:near_check` seen; a new one sends `Out::Check`.
    near_check: f64,
    /// chiacraft (near cubes): band tops lit as under open sky (`band_sky`) whose cube above has
    /// not come yet; checked when it does (`check_band_sky`).
    guessed: FxHashSet<IVec3>,
    /// What the fill wants, farthest first, and when it was gathered.
    wanted: Vec<IVec3>,
    wanted_at: Option<std::time::Instant>,
    /// `visibility_on()` for this round.
    vis_on: bool,
    /// chiacraft (import-edge-guess, 12-10): with `core:import_guesses` 0 in an imported world, the
    /// saved index regions outside which columns are still made here (`lod::import_edge_regions`).
    guess_outside: Option<Arc<FxHashSet<IVec2>>>,
    /// The GPU made the last cubes asked for.
    gpu_on: bool,
    /// What goes out this round carries edits (`Batch::whole`).
    whole: bool,
    /// chiacraft (lod-ab): when the waiting cubes were last joined (`insert_waiting`).
    inserted_at: std::time::Instant,
    /// chiacraft (cube-ground, 12-08): when this terrain was made (a reset): `core:import_wait_ms`.
    reset_at: std::time::Instant,
    /// chiacraft (cube-ground, 12-08): the end of `core:import_wait_ms`'s hold was logged.
    hold_logged: bool,
    /// chiacraft (near cubes, `core:load_times`): when the cube queue's line was last logged.
    queue_logged: std::time::Instant,
    /// chiacraft (T2, `core:bands_ahead`): the bands being worked out ahead, the columns they are
    /// for, and from which `offsets` index the next job starts.
    bands_job: Option<Receiver<Bands>>,
    bands_flight: FxHashSet<IVec2>,
    bands_from: usize,
    /// chiacraft (import-guards, `core:test_cube_send_stall`, test only): saved cubes kept back
    /// till their time.
    test_stalled: Vec<(std::time::Instant, IVec3, Arc<Cube>)>,
    test_releasing: bool,
}

impl Terrain {
    fn new(pending: Arc<AtomicU64>, gen_tx: Sender<Made>) -> Terrain {
        Terrain {
            dim: 0,
            seed: 0,
            epoch: 0,
            active: false,
            cubes: FxHashMap::default(),
            server: FxHashSet::default(),
            saved: FxHashSet::default(),
            edits: Arc::new(Vec::new()),
            view: View::default(),
            lo: 0,
            hi: -1,
            offsets: Vec::new(),
            cursor: 0,
            done: FxHashSet::default(),
            bands: FxHashMap::default(),
            ground_done: FxHashSet::default(),
            rest_cursor: 0,
            moved: std::time::Instant::now(),
            generating: FxHashSet::default(),
            waiting: FxHashMap::default(),
            gen_tx,
            out: Vec::new(),
            landings: Vec::new(),
            pending,
            gpu: None,
            gpu_custom: None,
            gpu_land: None,
            gpu_land_ready: false,
            vis: crate::server::visibility::Visibility::new(),
            conn: FxHashMap::default(),
            edited: Vec::new(),
            held: FxHashSet::default(),
            held_since: FxHashMap::default(),
            released_at: std::time::Instant::now(),
            early: FxHashMap::default(),
            near_check: 0.0,
            guessed: FxHashSet::default(),
            wanted: Vec::new(),
            wanted_at: None,
            vis_on: false,
            guess_outside: None,
            gpu_on: false,
            whole: false,
            inserted_at: std::time::Instant::now(),
            reset_at: std::time::Instant::now(),
            hold_logged: false,
            queue_logged: std::time::Instant::now(),
            bands_job: None,
            bands_flight: FxHashSet::default(),
            bands_from: 0,
            test_stalled: Vec::new(),
            test_releasing: false,
        }
    }

    fn run(&mut self, in_rx: Receiver<In>, gen_rx: Receiver<Made>, out_tx: Sender<Batch>) {
        loop {
            select! {
                recv(in_rx) -> m => match m {
                    Ok(m) => self.handle(m),
                    Err(_) => return,
                },
                recv(gen_rx) -> m => {
                    if let Ok(m) = m {
                        self.made(m);
                    }
                }
                default(Duration::from_millis(5)) => {}
            }
            let busy = std::time::Instant::now();
            let mut t = busy;
            self.vis_on = visibility_on(self.gpu_on);
            // Everything waiting, in one round.
            while let Ok(m) = in_rx.try_recv() {
                self.handle(m);
            }
            crate::diag::terrain_part(0, &mut t);
            while let Ok(m) = gen_rx.try_recv() {
                self.made(m);
            }
            crate::diag::terrain_part(1, &mut t);
            // chiacraft (lod-ab, 11-27): joined every `INSERT_EVERY` or once `INSERT_MANY` wait, not
            // each round: at ~490 rounds a second fly_load's batches were 3 runs, 70 cubes, and the
            // light pool spent two-thirds of its wall time handing them out (under one thread busy).
            if self.inserted_at.elapsed() >= INSERT_EVERY || self.waiting.len() >= INSERT_MANY {
                self.inserted_at = std::time::Instant::now();
                self.insert_waiting();
            }
            if self.released_at.elapsed() >= RELEASE_EVERY {
                self.released_at = std::time::Instant::now();
                self.release_held();
                self.test_stall_release();
                let asked = near_check_asked();
                if asked != self.near_check {
                    self.near_check = asked;
                    if asked != 0.0 {
                        self.send_check();
                    }
                }
            }
            // The client takes a few milliseconds of batches a frame: while it is behind, asking
            // for more would only queue them up (and edits behind them).
            if out_tx.len() < BACKLOG {
                self.request();
            }
            // chiacraft (near cubes, `core:load_times`): every quarter second, the nearest column in view
            // whose ground is not shown yet (the flight legs read it in flight and after a stop).
            if super::cube_times::on() && self.queue_logged.elapsed() >= Duration::from_millis(250) {
                self.queue_logged = std::time::Instant::now();
                let n = self.nearest_missing();
                log::info!(
                    target: "load",
                    "cube queue: {} asked, {} waiting, nearest column not shown {} b",
                    self.generating.len(),
                    self.waiting.len(),
                    if n < 0 { "-".to_string() } else { n.to_string() }
                );
            }
            let mut t2 = std::time::Instant::now();
            if !(self.out.is_empty() && self.landings.is_empty())
                && out_tx
                    .send(Batch {
                        resets: self.epoch,
                        whole: std::mem::take(&mut self.whole),
                        out: std::mem::take(&mut self.out),
                        landings: std::mem::take(&mut self.landings),
                    })
                    .is_err()
            {
                return;
            }
            crate::diag::terrain_part(9, &mut t2);
            crate::diag::TERRAIN_BUSY_NS.add(busy.elapsed().as_nanos() as u64);
            // chiacraft (cube-ground, 12-08): with `core:import_guesses` 0 in an imported world
            // nothing is scanned (request() stops), so nothing counts as left: scripts' `loaded`.
            let scanning = (import_guesses(self.dim) || self.guess_outside.is_some())
                && if self.vis_on { !self.wanted.is_empty() } else { self.rest_cursor < self.offsets.len() };
            let left = self.generating.len() + self.waiting.len() + scanning as usize;
            self.pending.store(left as u64, Ordering::Relaxed);
            CUBES_IN_FLIGHT.store(self.generating.len() as u64, Ordering::Relaxed);
        }
    }

    /// chiacraft (import-guards, 12-09), `core:test_cube_send_stall` (test only, 0 = off): in an
    /// imported world, every other saved cube from the server (by position) waits that many
    /// seconds here, so a column's cubes arrive part by part, the way M1c's stalled far reads
    /// sent them. True when kept back.
    fn test_stall_hold(&mut self, pos: IVec3, cube: &Arc<Cube>) -> bool {
        let secs = crate::config::try_by_name("core:test_cube_send_stall").map_or(0.0, crate::config::get);
        if secs <= 0.0 || !super::lod::imported(self.dim) || !self.saved.contains(&pos) {
            return false;
        }
        if self.test_releasing || (pos.x ^ pos.y ^ pos.z) & 1 == 0 {
            return false;
        }
        let due = std::time::Instant::now() + Duration::from_secs_f64(secs);
        self.test_stalled.push((due, pos, cube.clone()));
        TEST_STALLED.fetch_add(1, Ordering::Relaxed);
        true
    }

    fn test_stall_release(&mut self) {
        if self.test_stalled.is_empty() {
            return;
        }
        let now = std::time::Instant::now();
        let (due, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.test_stalled)
            .into_iter()
            .partition(|(t, _, _)| *t <= now);
        self.test_stalled = kept;
        self.test_releasing = true;
        for (_, pos, cube) in due {
            self.handle(In::Cube { pos, cube, edit: false });
        }
        self.test_releasing = false;
        static LOGGED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
        let mut l = LOGGED.lock().unwrap_or_else(|e| e.into_inner());
        if l.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
            *l = Some(now);
            log::info!(
                target: "load",
                "test cube send stall: {} saved cubes kept back since last line, {} waiting",
                TEST_STALLED.swap(0, Ordering::Relaxed),
                self.test_stalled.len()
            );
        }
    }

    fn handle(&mut self, m: In) {
        let c = content();
        match m {
            In::Many(list) => {
                for m in list {
                    self.handle(m);
                }
            }
            In::Reset { dim, seed } => {
                // The client world was cleared with it.
                let gpu = self.gpu.take();
                *self = Terrain {
                    epoch: self.epoch + 1,
                    offsets: std::mem::take(&mut self.offsets),
                    gpu,
                    gpu_on: self.gpu_on,
                    ..Terrain::new(self.pending.clone(), self.gen_tx.clone())
                };
                (self.dim, self.seed, self.active) = (dim, seed, true);
                self.describe_gpu();
                self.view.radius = 0;
            }
            In::View { center, radius } => self.set_view(center, radius),
            In::Cube { pos, cube, edit } => {
                if !edit && self.test_stall_hold(pos, &cube) {
                    return;
                }
                // chiacraft (import-guards, 12-09): in an imported world, a server cube with
                // something in it that the server never said was saved: made from a formula there.
                // (NU1: a cube sent again whole for a load's light, `edit` false, is not a first arrival.)
                if !edit
                    && !self.cubes.contains_key(&pos)
                    && !self.saved.contains(&pos)
                    && super::lod::imported(self.dim)
                    && cube.uniform_state() != Some(crate::content::AIR)
                {
                    note_unsaved_cube(pos);
                }
                self.whole |= edit;
                self.server.insert(pos);
                self.waiting.remove(&pos);
                // chiacraft (G1): the server's is whole; its phase B is not needed.
                super::phase_b::forget(pos);
                if self.cubes.insert(pos, cube).is_some() {
                    self.conn.remove(&pos);
                    self.edited.push(pos);
                } else {
                    self.held.insert(pos);
                }
                let relit = self.check_band_sky(pos);
                // Its light is the server's; light from cubes made here joins it.
                let mut changed = self.light_sent(pos);
                changed.extend(relit);
                self.arrived(pos);
                self.emit_all(changed);
            }
            In::Blocks(changes, extras, light) => {
                self.whole = true;
                for &(p, s) in &changes {
                    let cp = crate::world::cube_of(p);
                    if let Some(cube) = self.cubes.get_mut(&cp) {
                        Arc::make_mut(cube).set(crate::world::local_index(p), s);
                        if self.conn.remove(&cp).is_some() {
                            self.edited.push(cp);
                        }
                    }
                }
                for (p, parts) in &extras {
                    if let Some(cube) = self.cubes.get_mut(&crate::world::cube_of(*p)) {
                        Arc::make_mut(cube).set_layout(crate::world::local_index(*p), parts.clone());
                    }
                }
                // chiacraft (light-load): the server's light of the cells it changed, here too, so
                // light joined from this copy later is the server's.
                for (cp, cells) in light.iter().flatten() {
                    if let Some(cube) = self.cubes.get_mut(cp) {
                        let cube = Arc::make_mut(cube);
                        for &(i, l) in cells {
                            cube.set_light(i as usize, l);
                        }
                    }
                }
                self.out.push(Out::Blocks(changes, extras, light));
            }
            In::Unload(pos) => {
                self.server.remove(&pos);
            }
            In::SpaceLanded(frame) => self.landings.push(frame),
            In::Saved(list) => {
                let drop = drop_saved_guesses();
                // The LOD selector may leave the inner half of the view to
                // cubes alone. A saved notice is not the replacement cube.
                // Retain native guesses across that disc (plus the straddling
                // column) until In::Cube replaces them. Imported guesses can
                // disagree with the entire landscape, so keep their own limit.
                let mut keep = saved_keep_near();
                if self.view.radius > 0 && !super::lod::imported(self.dim) {
                    keep = keep.max(self.view.radius / 2 + 1);
                }
                let centre = IVec2::new(self.view.center.x, self.view.center.z);
                let mut wrong = 0;
                let mut dropped = Vec::new();
                for p in list {
                    self.saved.insert(p);
                    // chiacraft (saved-guess, 12-07): a cube made here before the server said it
                    // has its own there is a wrong guess (an imported world's: our terrain
                    // formula's mountain where Minecraft's lake is), and it stayed drawn till the
                    // server's came, which at 20x it often never did before the camera got there
                    // (`server::load::send_far`'s 256 a tick against ~800 a row of view). It goes
                    // now; the far land stands in for it till the server's cube comes.
                    if self.server.contains(&p) || !self.cubes.contains_key(&p) {
                        continue;
                    }
                    wrong += 1;
                    // Near the player the far land is left out (the cubes' mask), so the guess
                    // stays: a wrong cube a moment is better than a hole until the server's comes.
                    let near = (IVec2::new(p.x, p.z) - centre).abs().max_element() <= keep;
                    if drop && !near {
                        self.cubes.remove(&p);
                        self.conn.remove(&p);
                        self.held_since.remove(&p);
                        let early = self.early.remove(&p).is_some();
                        if !self.held.remove(&p) || early {
                            self.out.push(Out::Unload(p));
                        }
                        dropped.push(IVec2::new(p.x, p.z));
                    }
                }
                note_saved_guesses(wrong, dropped.len() as u64);
                if !dropped.is_empty() {
                    // Capped: with the far land off nothing takes them.
                    let mut q = super::lod::DROPPED_GUESSES.lock().unwrap();
                    if q.len() < 1 << 16 {
                        q.extend(dropped);
                    }
                }
            }
            In::Edits { edits, all } => {
                self.whole |= !all;
                if all {
                    self.edits = Arc::new(edits);
                    return;
                }
                let mut dirty = FxHashSet::default();
                for fill in &edits {
                    area::fill_cubes(c, self.dim, fill, &mut self.cubes, &mut dirty);
                }
                Arc::make_mut(&mut self.edits).extend(edits);
                for &p in &dirty {
                    if self.conn.remove(&p).is_some() {
                        self.edited.push(p);
                    }
                }
                self.emit_all(dirty);
            }
            In::Relight { center, reach } => {
                let start = std::time::Instant::now();
                let set: Vec<IVec3> = self
                    .cubes
                    .keys()
                    .filter(|p| (**p - center).abs().max_element() <= reach)
                    .copied()
                    .collect();
                let mut dirty = FxHashSet::default();
                area::relight_anew(c, self.dim, &mut self.cubes, &mut dirty, &set);
                log::info!("relit {} cubes ({} changed) in {:.0} ms", set.len(), dirty.len(), start.elapsed().as_secs_f64() * 1000.0);
                self.emit_all(dirty);
            }
        }
    }

    /// chiacraft (near cubes): the nearest column in view (blocks from the view's centre) whose ground
    /// cubes are not all handed to the client world, or -1.
    fn nearest_missing(&self) -> i64 {
        if !self.active || self.view.radius == 0 {
            return -1;
        }
        let center = IVec2::new(self.view.center.x, self.view.center.z);
        let mut best = i32::MAX;
        for o in &self.offsets {
            let d = o.length_squared();
            if d >= best {
                continue;
            }
            let col = center + *o;
            let shown = self.bands.get(&col).is_some_and(|&(lo, hi)| {
                ((lo + BAND).max(self.lo)..=(hi - BAND).min(self.hi)).all(|y| {
                    let p = IVec3::new(col.x, y, col.y);
                    self.cubes.contains_key(&p) && (!self.held.contains(&p) || self.early.contains_key(&p))
                })
            });
            if !shown {
                best = d;
            }
        }
        if best == i32::MAX { -1 } else { ((best as f64).sqrt() * 16.0) as i64 }
    }

    fn in_view(&self, p: IVec3) -> bool {
        self.view.column(p) && p.y >= self.lo && p.y <= self.hi
    }

    fn set_view(&mut self, center: IVec3, radius: i32) {
        if !self.active || (center == self.view.center && radius == self.view.radius) {
            return;
        }
        let c = content();
        let def = &c.dims[self.dim as usize];
        if radius != self.view.radius || self.offsets.is_empty() {
            self.offsets = (-radius..=radius)
                .flat_map(|z| (-radius..=radius).map(move |x| IVec2::new(x, z)))
                .filter(|o| o.length_squared() <= radius * radius)
                .collect();
            self.offsets.sort_by_key(|o| o.length_squared());
        }
        // chiacraft (lod-ab 11-29, N1): moving, columns nearest the stretch to where the camera will
        // be first (`lod::ahead`); standing, the nearest, as upstream.
        if cube_queue_near() {
            let (a, b) = super::lod::ahead::points();
            if a.distance(b) > 8.0 {
                let c = glam::DVec2::new(center.x as f64 * 16.0 + 8.0, center.z as f64 * 16.0 + 8.0);
                let (a, b) = (a - c, b - c);
                self.offsets.sort_by_cached_key(|o| {
                    let p = glam::DVec2::new(o.x as f64 * 16.0, o.y as f64 * 16.0);
                    super::lod::ahead::to_stretch(p, (a, b)) as i64
                });
            } else if self
                .offsets
                .windows(2)
                .any(|w| w[0].length_squared() > w[1].length_squared())
            {
                self.offsets.sort_by_key(|o| o.length_squared());
            }
        }
        // chiacraft (G1): columns asked in groups (`ask_groups`).
        let groups = ask_groups();
        if groups > 1 {
            group_columns(&mut self.offsets, IVec2::new(center.x, center.z), groups);
        }
        let air = (1..=View::air_probe(radius))
            .take_while(|&d| {
                self.cubes
                    .get(&(center - IVec3::Y * d))
                    .is_some_and(|c| c.uniform_state() == Some(crate::content::AIR))
            })
            .count() as i32;
        let view = View::around(center, radius, air);
        let (lo, hi) = view.loaded_y(def);
        let range_moved = (lo, hi) != (self.lo, self.hi) || radius != self.view.radius;
        if (lo, hi) != (self.lo, self.hi) {
            self.done.clear();
            self.ground_done.clear();
            self.out.push(Out::Range { lo, hi });
        }
        let was = self.view.grown(2);
        (self.view, self.lo, self.hi) = (view, lo, hi);
        self.cursor = 0;
        self.rest_cursor = 0;
        self.bands_from = 0;
        self.moved = std::time::Instant::now();
        // What left the view goes (a cube more around it, against flicker at the edge). A step
        // sideways only loses columns on the side left behind: a look at the columns that were
        // kept, not at every cube, which is more than a million at the longest view.
        let keep = view.grown(2);
        let gone: Vec<IVec3> = if range_moved {
            self.cubes
                .keys()
                .copied()
                .filter(|&p| !keep.column(p) || p.y < lo - 2 || p.y > hi + 2)
                .collect()
        } else {
            let r = was.radius;
            let cubes = &self.cubes;
            (-r..=r)
                .flat_map(|z| (-r..=r).map(move |x| IVec3::new(was.center.x + x, 0, was.center.z + z)))
                .filter(|&c| was.column(c) && !keep.column(c))
                .flat_map(|c| (lo - 2..=hi + 2).map(move |y| IVec3::new(c.x, y, c.z)))
                .filter(|p| cubes.contains_key(p))
                .collect()
        };
        for p in gone {
            self.cubes.remove(&p);
            self.server.remove(&p);
            self.conn.remove(&p);
            // chiacraft (L2): a held cube handed over once lit is in the client world.
            let early = self.early.remove(&p).is_some();
            if !self.held.remove(&p) || early {
                self.out.push(Out::Unload(p));
            }
        }
        self.saved.retain(|&p| keep.column(p));
        let cubes = &self.cubes;
        self.guessed.retain(|p| cubes.contains_key(p));
        for (v, x) in CUBE_VIEW.iter().zip([center.x, center.z, radius]) {
            v.store(x, Ordering::Relaxed);
        }
        let near = |col: &IVec2| (*col - IVec2::new(center.x, center.z)).length_squared() <= radius * radius;
        self.done.retain(near);
        self.ground_done.retain(near);
        self.bands.retain(|col, _| near(col));
        // What a held cube waited for can only have left the view at the edge of it.
        let inner = (radius - 2).max(0).pow(2);
        let edge: Vec<IVec3> = self
            .held
            .iter()
            .copied()
            .filter(|&p| range_moved || (p - center).with_y(0).length_squared() >= inner)
            .collect();
        for p in edge {
            self.emit(p);
        }
    }

    /// Asks for the nearest missing cubes, each column from the top down: what the visibility
    /// fill reached (`core:client_visibility`), or every cube in view.
    fn request(&mut self) {
        if !self.active || self.view.radius == 0 {
            return;
        }
        // chiacraft (cube-ground, 12-08, `core:import_guesses`): in an imported world nothing is
        // made here: the server's cubes only, the far land standing in till they come.
        if import_hold(self.dim, self.reset_at) {
            return;
        }
        if !self.hold_logged {
            self.hold_logged = true;
            log::info!(
                target: "load",
                "import wait: dimension {} after {} ms: told {}, imported {}; cubes asked before it {}",
                self.dim,
                self.reset_at.elapsed().as_millis(),
                super::lod::import_known(self.dim),
                super::lod::imported(self.dim),
                self.generating.len() + self.waiting.len()
            );
        }
        // chiacraft (import-edge-guess, 12-10, `core:import_edge_guess`): without guesses, still
        // the columns past the import's edge (outside every saved index region listed).
        self.guess_outside = None;
        if !import_guesses(self.dim) {
            match super::lod::import_edge_regions(self.dim) {
                Some(regions) => self.guess_outside = Some(regions),
                None => return,
            }
        }
        // The GPU answers a few frames later whatever the count: it needs far more asked at once
        // to stay busy than the workers do.
        let gpu = self.gpu_custom.is_some()
            && self
                .gpu
                .as_ref()
                .is_some_and(|g| g.1.load(Ordering::Relaxed));
        self.gpu_on = gpu;
        let budget = if gpu { 65536 } else { crate::client_terrain().current_num_threads() * 64 };
        if self.vis_on {
            self.request_visible(budget);
            return;
        }
        // The ground of every column first, nearest first; whole columns near a player down there.
        let center = IVec2::new(self.view.center.x, self.view.center.z);
        while self.generating.len() + self.waiting.len() < budget && self.cursor < self.offsets.len() {
            let col = center + self.offsets[self.cursor];
            if self.done.contains(&col) || self.ground_done.contains(&col) {
                self.cursor += 1;
                continue;
            }
            self.find_bands(center);
            let band = self.bands.get(&col).copied();
            let (lo, hi) = band.unwrap_or((self.lo, self.hi));
            let close = (col - center).length_squared() <= WHOLE_NEAR * WHOLE_NEAR && self.view.center.y <= hi + 1;
            let whole = band.is_none() || close;
            let (lo, hi) = if whole { (self.lo, self.hi) } else { (lo.max(self.lo), hi.min(self.hi)) };
            if !self.ask_down(col, lo, hi, budget) {
                return;
            }
            if whole {
                self.done.insert(col);
            } else {
                self.ground_done.insert(col);
            }
            self.cursor += 1;
        }
        // Then the rest, as long as that keeps nothing waiting.
        let limit = if self.moved.elapsed() < Duration::from_secs(1) { REST_BACKLOG } else { budget };
        while self.cursor >= self.offsets.len() && self.rest_cursor < self.offsets.len() {
            if self.generating.len() + self.waiting.len() >= limit {
                return;
            }
            let col = center + self.offsets[self.rest_cursor];
            if !self.done.contains(&col) {
                if !self.ask_down(col, self.lo, self.hi, limit) {
                    return;
                }
                self.done.insert(col);
            }
            self.rest_cursor += 1;
        }
    }

    /// Works out where the ground lies for the next columns to ask for, on every core, and for
    /// the columns beside them: a cube looks at those to see what it need not wait for, and
    /// nothing would make it look again if it found out too late.
    fn find_bands(&mut self, center: IVec2) {
        let mut t = std::time::Instant::now();
        self.find_bands_inner(center);
        crate::diag::terrain_part(5, &mut t);
    }

    fn find_bands_inner(&mut self, center: IVec2) {
        use rayon::prelude::*;
        if bands_ahead() {
            self.find_bands_ahead(center);
            return;
        }
        if self
            .bands
            .contains_key(&(center + self.offsets[self.cursor]))
        {
            return;
        }
        let c: &'static Content = content();
        let (def, seed) = (&c.dims[self.dim as usize], self.seed);
        let radius = self.view.radius;
        let mut next: FxHashSet<IVec2> = FxHashSet::default();
        for o in self.offsets[self.cursor..].iter().take(1024) {
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let col = center + *o + IVec2::new(dx, dz);
                    if (col - center).length_squared() <= radius * radius && !self.bands.contains_key(&col) {
                        next.insert(col);
                    }
                }
            }
        }
        let next: Vec<IVec2> = next.into_iter().collect();
        let found: Vec<(IVec2, Option<(i32, i32)>)> = pool().install(|| {
            next.par_iter()
                .map(|&col| (col, band_of(def, seed, col)))
                .collect()
        });
        self.bands
            .extend(found.into_iter().filter_map(|(col, b)| b.map(|b| (col, b))));
    }

    /// chiacraft (T2, `core:bands_ahead`): `find_bands_inner` without waiting on the pool. The
    /// bands of the next `BANDS_AHEAD` columns (and those beside them) are worked out on the pool
    /// once the scan is halfway through the ones before; the column at the scan takes its band
    /// from there, waits only if its own job is still on the way, and is worked out here (with
    /// those beside it) only if no job had it. The same `band_of` values, at most one job ahead
    /// of the old window.
    fn find_bands_ahead(&mut self, center: IVec2) {
        let c: &'static Content = content();
        let (def, seed) = (&c.dims[self.dim as usize], self.seed);
        self.take_bands(false);
        let col = center + self.offsets[self.cursor];
        if !self.bands.contains_key(&col) && self.bands_flight.contains(&col) {
            let t = std::time::Instant::now();
            self.take_bands(true);
            super::cube_times::BANDS_WAITED.fetch_add(1, Ordering::Relaxed);
            super::cube_times::BANDS_WAIT_NS.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
        }
        if !self.bands.contains_key(&col) {
            let cols = self.band_cols(center, self.cursor, 1);
            super::cube_times::BANDS_HERE.fetch_add(cols.len() as u64, Ordering::Relaxed);
            let found: Vec<(IVec2, Option<(i32, i32)>)> = cols
                .into_iter()
                .map(|col| (col, band_known(def, seed, col)))
                .collect();
            self.add_bands(found);
        }
        self.bands_from = self.bands_from.max(self.cursor);
        if self.bands_job.is_none() && self.bands_from < self.offsets.len() && self.bands_from <= self.cursor + BANDS_AHEAD / 2 {
            let cols = self.band_cols(center, self.bands_from, BANDS_AHEAD);
            self.bands_from += BANDS_AHEAD;
            if cols.is_empty() {
                return;
            }
            super::cube_times::BANDS_AHEAD_N.fetch_add(cols.len() as u64, Ordering::Relaxed);
            self.bands_flight.extend(cols.iter().copied());
            let (tx, rx) = crossbeam_channel::bounded(1);
            self.bands_job = Some(rx);
            pool().spawn(move || {
                use rayon::prelude::*;
                let found: Vec<(IVec2, Option<(i32, i32)>)> = cols
                    .par_iter()
                    .map(|&col| (col, crate::diag::pool_work(4, || band_known(def, seed, col))))
                    .collect();
                let _ = tx.send(found);
            });
        }
    }

    /// chiacraft (T2): the columns of `offsets[from..]` (the first `count`) and those beside them,
    /// in view, without a band and not on the way.
    fn band_cols(&self, center: IVec2, from: usize, count: usize) -> Vec<IVec2> {
        let radius = self.view.radius;
        let mut next: FxHashSet<IVec2> = FxHashSet::default();
        for o in self.offsets[from.min(self.offsets.len())..]
            .iter()
            .take(count)
        {
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let col = center + *o + IVec2::new(dx, dz);
                    if (col - center).length_squared() <= radius * radius
                        && !self.bands.contains_key(&col)
                        && !self.bands_flight.contains(&col)
                    {
                        next.insert(col);
                    }
                }
            }
        }
        next.into_iter().collect()
    }

    /// chiacraft (T2): the bands worked out ahead, if they came (`wait`: once they come).
    fn take_bands(&mut self, wait: bool) {
        let Some(rx) = &self.bands_job else { return };
        let found = if wait {
            rx.recv().ok()
        } else {
            match rx.try_recv() {
                Ok(found) => Some(found),
                Err(crossbeam_channel::TryRecvError::Empty) => return,
                Err(crossbeam_channel::TryRecvError::Disconnected) => None,
            }
        };
        self.bands_job = None;
        self.bands_flight.clear();
        if let Some(found) = found {
            self.add_bands(found);
        }
    }

    /// chiacraft (T2): bands found, kept for the columns in view now (the view may have moved
    /// while they were worked out).
    fn add_bands(&mut self, found: Bands) {
        let (center, radius) = (IVec2::new(self.view.center.x, self.view.center.z), self.view.radius);
        self.bands.extend(
            found
                .into_iter()
                .filter(|(col, _)| (*col - center).length_squared() <= radius * radius)
                .filter_map(|(col, b)| b.map(|b| (col, b))),
        );
    }

    /// Asks for the missing cubes of a column between two heights, from the top down, up to a
    /// total of `limit` being made. Returns whether it got to the bottom.
    fn ask_down(&mut self, col: IVec2, lo: i32, hi: i32, limit: usize) -> bool {
        if !self.may_guess(col) {
            return true;
        }
        let mut complete = true;
        let mut list = Vec::new();
        for y in (lo..=hi).rev() {
            let pos = IVec3::new(col.x, y, col.y);
            if !self.missing(pos) {
                continue;
            }
            if self.generating.len() + self.waiting.len() + list.len() >= limit {
                complete = false;
                break;
            }
            list.push(pos);
        }
        self.ask_column(list);
        complete
    }

    /// Neither here, nor coming from the server or the workers.
    fn missing(&self, pos: IVec3) -> bool {
        !(self.cubes.contains_key(&pos) || self.saved.contains(&pos) || self.generating.contains(&pos) || self.waiting.contains_key(&pos))
    }

    /// The visibility fill (`server::visibility`, the one the server used) goes on from what
    /// arrived; the cubes it reached and the ones above them (sky light comes from above) are
    /// asked for, nearest columns first.
    fn request_visible(&mut self, budget: usize) {
        let c = content();
        let (view, hi) = (self.view, self.hi);
        let (center, r) = (view.center, view.radius);
        let def = &c.dims[self.dim as usize];
        let in_view = |p: IVec3| view.contains_in(def, p);
        let edited = std::mem::take(&mut self.edited);
        let mut t = std::time::Instant::now();
        let mut seen = Seen { cubes: &self.cubes, conn: &mut self.conn };
        let (arrived, left) = self
            .vis
            .update(&mut seen, c, view, &in_view, crate::server::NEAR, &edited);
        crate::diag::terrain_part(6, &mut t);
        let stale = self
            .wanted_at
            .is_none_or(|t| t.elapsed() > Duration::from_millis(20));
        if (!arrived.is_empty() || !left.is_empty() || self.wanted.is_empty() || !edited.is_empty()) && stale {
            self.wanted_at = Some(std::time::Instant::now());
            let mut list: Vec<IVec3> = self
                .vis
                .waiting
                .keys()
                .copied()
                .filter(|&p| in_view(p))
                .collect();
            // Above the view the columns go up to open sky.
            for o in &self.offsets {
                for y in center.y + r + 1..=hi {
                    list.push(IVec3::new(center.x + o.x, y, center.z + o.y));
                }
            }
            let mut have: FxHashSet<IVec3> = list.iter().copied().collect();
            let mut above = Vec::new();
            for &p in &list {
                let mut q = p + IVec3::Y;
                while q.y <= hi && !self.cubes.contains_key(&q) && have.insert(q) {
                    above.push(q);
                    q += IVec3::Y;
                }
            }
            list.extend(above);
            list.retain(|&p| self.missing(p));
            list.sort_unstable_by_key(|&p| std::cmp::Reverse(view.order(p)));
            self.wanted = list;
        }
        crate::diag::terrain_part(7, &mut t);
        while self.generating.len() + self.waiting.len() < budget {
            let Some(pos) = self.wanted.pop() else { break };
            if self.missing(pos) && self.may_guess(IVec2::new(pos.x, pos.z)) {
                self.ask_column(vec![pos]);
            }
        }
        crate::diag::terrain_part(8, &mut t);
    }

    /// chiacraft (compiled-terrain, 12-06): `gpu_custom` and `gpu_land` for this dimension, as the
    /// GPU terrain describes it now (`terrain_gpu::land_ready`).
    fn describe_gpu(&mut self) {
        self.gpu_land_ready = super::terrain_gpu::land_ready();
        let described = super::terrain_gpu::describe_with(content(), self.dim, self.seed, super::terrain_gpu::gpu_land_on());
        self.gpu_land = described.as_ref().and_then(|d| d.2);
        self.gpu_custom = described.map(|(_, custom, _)| Arc::new(custom));
    }

    /// chiacraft (import-edge-guess): whether cube column `col` may be made here (`guess_outside`).
    fn may_guess(&self, col: IVec2) -> bool {
        self.guess_outside
            .as_ref()
            .is_none_or(|r| super::lod::outside_import(r, col))
    }

    /// Has the cubes `list` of one cube column made: on the GPU when it can, else on a worker.
    fn ask_column(&mut self, list: Vec<IVec3>) {
        // chiacraft (compiled-terrain, 12-06): described again once the GPU landform came on.
        if self.gpu_land_ready != super::terrain_gpu::land_ready() {
            self.describe_gpu();
        }
        let c = content();
        let (tx, epoch, dim, seed, edits) = (self.gen_tx.clone(), self.epoch, self.dim, self.seed, self.edits.clone());
        let def = &c.dims[dim as usize];
        let gpu = self
            .gpu
            .as_ref()
            .filter(|g| g.1.load(Ordering::Relaxed))
            .map(|g| g.0.clone());
        let (on_gpu, on_cpu): (Vec<IVec3>, Vec<IVec3>) = list
            .into_iter()
            .partition(|p| gpu.is_some() && self.gpu_custom.is_some() && p.y >= def.min_cube_y && p.y <= def.max_cube_y);
        self.generating.extend(on_gpu.iter().chain(&on_cpu));
        super::cube_times::stamp_all(on_gpu.iter().chain(&on_cpu).copied(), super::cube_times::Stage::Asked);
        if let (Some(gpu), Some(custom), Some(&first)) = (gpu, self.gpu_custom.clone(), on_gpu.first()) {
            let (tx, edits) = (tx.clone(), edits.clone());
            let land = self.gpu_land;
            let send = move |heights: Arc<Vec<i32>>| {
                // chiacraft (gpu-land): the GPU landform's tables for this cube column.
                let land =
                    land.map_or_else(|| Arc::new(Vec::new()), |fi| super::terrain_gpu::land_tables(c, dim, seed, first.x, first.z, fi));
                super::cube_times::stamp_all(on_gpu.iter().copied(), super::cube_times::Stage::Custom);
                for pos in on_gpu {
                    let _ = gpu.send(super::terrain_gpu::Job {
                        ticket: None,
                        epoch,
                        dim,
                        seed,
                        pos,
                        custom: heights.clone(),
                        land: land.clone(),
                        edits: edits.clone(),
                        done: tx.clone(),
                    });
                }
            };
            if custom.is_empty() && land.is_none() {
                send(Arc::new(Vec::new()));
            } else {
                // Mods' features run their code: on a worker, not here. chiacraft (near cubes C):
                // counted apart from finishing (`cube_times::CUSTOM`); with `core:custom_first`, run
                // before any cube waiting to be finished (`terrain_gpu::spawn_custom`).
                super::terrain_gpu::spawn_custom(
                    first.x,
                    first.z,
                    Box::new(move || {
                        super::cube_times::busy(super::cube_times::CUSTOM, || {
                            send(if custom.is_empty() {
                                Arc::new(Vec::new())
                            } else {
                                super::terrain_gpu::custom_heights(c, dim, seed, first.x, first.z, &custom)
                            })
                        })
                    }),
                );
            }
        }
        for pos in on_cpu {
            let (tx, edits) = (tx.clone(), edits.clone());
            crate::client_terrain().spawn(move || {
                super::cube_times::busy(super::cube_times::FINISH, || {
                    let mut cube = crate::server::dim::generate(c, dim, seed, pos);
                    super::cube_times::stamp(pos, super::cube_times::Stage::PhaseA);
                    crate::server::dim::prepare(c, dim, &edits, pos, &mut cube);
                    super::cube_times::stamp(pos, super::cube_times::Stage::Prelit);
                    let _ = tx.send((epoch, pos, cube, None));
                })
            });
        }
    }

    fn made(&mut self, (epoch, pos, mut cube, swap): Made) {
        // chiacraft (lod-ab 11-29): dropped on the way (`drop_job`): asked again if still wanted.
        if epoch & DROPPED != 0 {
            if epoch & !DROPPED == self.epoch && self.generating.remove(&pos) {
                let col = IVec2::new(pos.x, pos.z);
                if self.done.remove(&col) | self.ground_done.remove(&col) {
                    (self.cursor, self.rest_cursor) = (0, 0);
                }
            }
            return;
        }
        // chiacraft (G1): a cube's phase B, after the cube itself came.
        if swap.is_some() || epoch & REPLACE != 0 {
            if epoch & !REPLACE == self.epoch && !self.server.contains(&pos) && !self.saved.contains(&pos) && self.in_view(pos) {
                self.phase_b(pos, cube, swap);
            }
            return;
        }
        if epoch != self.epoch || !self.generating.remove(&pos) {
            return;
        }
        CUBES_MADE.fetch_add(1, Ordering::Relaxed);
        if self.server.contains(&pos) || self.saved.contains(&pos) || !self.in_view(pos) {
            if !self.in_view(pos) {
                CUBES_MADE_GONE.fetch_add(1, Ordering::Relaxed);
            }
            return;
        }
        super::cube_times::stamp(pos, super::cube_times::Stage::Made);
        // Edits that came while it was being made.
        let lit = !area::catch_up(&self.edits, pos, &mut cube);
        self.waiting.insert(pos, (cube, lit));
    }

    /// chiacraft (G1): phase B of a cube made here. Its cells go in where it still holds what it held,
    /// to the client world too once it has the cube; a cube placed again whole goes in as if just
    /// made, lit again with the cubes round it and handed over anew.
    fn phase_b(&mut self, pos: IVec3, mut cube: Cube, swap: Option<Vec<super::phase_b::SwapCell>>) {
        match swap {
            Some(cells) => {
                if let Some((w, _)) = self.waiting.get_mut(&pos) {
                    for &(i, was, now) in &cells {
                        if w.get(i as usize) == was {
                            w.set(i as usize, now);
                        }
                    }
                } else if let Some(arc) = self.cubes.get_mut(&pos) {
                    let held = Arc::make_mut(arc);
                    let cells: Vec<_> = cells
                        .into_iter()
                        .filter(|&(i, was, _)| held.get(i as usize) == was)
                        .collect();
                    for &(i, _, now) in &cells {
                        held.set(i as usize, now);
                    }
                    if !cells.is_empty() && !self.held.contains(&pos) {
                        self.out.push(Out::Swap(pos, cells));
                    } else if !cells.is_empty()
                        && let Some(&(_, around)) = self.early.get(&pos)
                    {
                        // chiacraft (L2): handed over once lit: sent again whole, not as cells, so
                        // the client shares this copy again and a change to it shows (`hand_early`).
                        self.hand_early(pos, around);
                    }
                }
            }
            None => {
                let lit = !area::catch_up(&self.edits, pos, &mut cube);
                if self.waiting.contains_key(&pos) || self.cubes.remove(&pos).is_some() {
                    self.held.remove(&pos);
                    self.held_since.remove(&pos);
                    // chiacraft (L2): the client keeps the copy it has until this one is handed over.
                    self.early.remove(&pos);
                    self.waiting.insert(pos, (cube, lit));
                }
            }
        }
    }

    /// Inserts generated cubes whose cube above is there (or never coming). Each run down a
    /// column is lit on a worker, top down, against what is already here: light from the cubes
    /// around comes in, its own spreads inside. Then, here, what it gives the cubes around
    /// (the ones put in alongside included) spreads out to them.
    fn insert_waiting(&mut self) {
        let tops: Vec<IVec3> = self
            .waiting
            .keys()
            .copied()
            .filter(|&p| {
                let above = p + IVec3::Y;
                !self.waiting.contains_key(&above) && !self.generating.contains(&above)
            })
            .collect();
        let band_sky = band_sky();
        let mut runs = Vec::new();
        for top in tops {
            let mut run = Vec::new();
            let mut p = top;
            while let Some((cube, lit)) = self.waiting.remove(&p) {
                if !self.server.contains(&p) && !self.saved.contains(&p) && self.in_view(p) {
                    run.push((p, cube, lit));
                }
                p -= IVec3::Y;
            }
            if run.is_empty() {
                continue;
            }
            // Open sky from here up (`light_run`): the view's top, or with `band_sky` the ground
            // band's top while the column is not asked whole (what is above it comes later).
            let top = run[0].0;
            let col = IVec2::new(top.x, top.z);
            let mut hi = self.hi;
            if band_sky
                && !self.done.contains(&col)
                && let Some(&(_, band_hi)) = self.bands.get(&col)
                && (top.y < band_hi || top_layer_air(&run[0].1))
            {
                hi = hi.min(band_hi);
            }
            if top.y >= hi && top.y < self.hi && !self.cubes.contains_key(&(top + IVec3::Y)) {
                self.guessed.insert(top);
                BAND_SKY_GUESSED.fetch_add(1, Ordering::Relaxed);
            }
            runs.push((run, hi));
        }
        if runs.is_empty() {
            return;
        }
        use rayon::prelude::*;
        let c: &'static Content = content();
        let def = &c.dims[self.dim as usize];
        let cubes = &self.cubes;
        let mut t = std::time::Instant::now();
        let n = runs.len();
        let lit: Vec<Vec<(IVec3, Cube)>> = if terrain_helps() {
            // chiacraft (T1): this thread lights runs too; each run is lit against the same map
            // and the results are joined in the runs' order, as before.
            let runs: Vec<std::sync::Mutex<Option<_>>> = runs
                .into_iter()
                .map(|r| std::sync::Mutex::new(Some(r)))
                .collect();
            helped(n, 1, |k| {
                let (run, hi) = runs[k.start].lock().unwrap().take().unwrap();
                crate::diag::pool_work(0, || light_run(c, def, cubes, hi, run))
            })
        } else {
            pool().install(|| {
                runs.into_par_iter()
                    .map(|(run, hi)| crate::diag::pool_work(0, || light_run(c, def, cubes, hi, run)))
                    .collect()
            })
        };
        crate::diag::pool_call(0, n, t);
        crate::diag::terrain_part(2, &mut t);
        let mut new = Vec::new();
        let mut relit = FxHashSet::default();
        for (p, cube) in lit.into_iter().flatten() {
            self.cubes.insert(p, Arc::new(cube));
            self.held.insert(p);
            relit.extend(self.check_band_sky(p));
            new.push(p);
        }
        super::cube_times::stamp_all(new.iter().copied(), super::cube_times::Stage::Lit);
        crate::diag::terrain_part(2, &mut t);
        let read = Read(&self.cubes);
        let seeds: Vec<(IVec3, u8, u8)> = if new.len() < POOL_MIN {
            let mut out = Vec::new();
            for &p in &new {
                crate::diag::pool_work(1, || crate::world::light::outward(&read, c, def.sky_light, p, &mut out));
            }
            out
        } else if terrain_helps() {
            helped(new.len(), helped_per(new.len()), |k| {
                let mut out = Vec::new();
                for &p in &new[k] {
                    crate::diag::pool_work(1, || crate::world::light::outward(&read, c, def.sky_light, p, &mut out));
                }
                out
            })
            .concat()
        } else {
            pool().install(|| {
                new.par_iter()
                    .fold(Vec::new, |mut out, &p| {
                        crate::diag::pool_work(1, || crate::world::light::outward(&read, c, def.sky_light, p, &mut out));
                        out
                    })
                    .flatten()
                    .collect()
            })
        };
        crate::diag::pool_call(1, new.len(), t);
        crate::diag::terrain_part(10, &mut t);
        let mut map = Map(&mut self.cubes);
        let mut lighter = Lighter::new(&mut map, c, def.sky_light);
        for ch in 0..4u8 {
            lighter.spread(ch as usize, seeds.iter().filter(|s| s.1 == ch).map(|s| (s.0, s.2)));
        }
        let changed = lighter.finish().0;
        crate::diag::terrain_part(3, &mut t);
        crate::diag::TERRAIN_JOINED.add(new.len() as u64);
        // What may go now: these, held ones around them, and handed over ones whose light
        // changed. Looking at the 26 around each is done on every core.
        let this = &*self;
        let near = |p: IVec3| {
            crate::diag::pool_work(2, || {
                (0..27)
                    .filter(|&i| i != 13)
                    .map(move |i| p + crate::world::cube::around(i))
                    .filter(|n| this.held.contains(n))
                    .collect::<Vec<_>>()
            })
        };
        let around: Vec<IVec3> = if new.len() < POOL_MIN {
            new.iter().flat_map(|&p| near(p)).collect()
        } else if terrain_helps() {
            helped(new.len(), helped_per(new.len()), |k| new[k].iter().flat_map(|&p| near(p)).collect::<Vec<_>>()).concat()
        } else {
            pool().install(|| new.par_iter().flat_map_iter(|&p| near(p)).collect())
        };
        crate::diag::pool_call(2, new.len(), t);
        crate::diag::terrain_part(11, &mut t);
        let mut look: FxHashSet<IVec3> = new
            .into_iter()
            .chain(around)
            .chain(changed)
            .chain(relit)
            .collect();
        look.retain(|p| self.cubes.contains_key(p));
        crate::diag::terrain_part(12, &mut t);
        let this = &*self;
        let ready_at = |p: IVec3| crate::diag::pool_work(3, || (p, this.around_of(p, false)));
        let ready: Vec<(IVec3, (Around, bool))> = if look.len() < POOL_MIN {
            look.iter().map(|&p| ready_at(p)).collect()
        } else if terrain_helps() {
            // The set's own order, as `par_iter` gives it (`helped` keeps it).
            let look: Vec<IVec3> = look.iter().copied().collect();
            helped(look.len(), helped_per(look.len()), |k| look[k].iter().map(|&p| ready_at(p)).collect::<Vec<_>>()).concat()
        } else {
            pool().install(|| look.par_iter().map(|&p| ready_at(p)).collect())
        };
        crate::diag::pool_call(3, look.len(), t);
        crate::diag::terrain_part(4, &mut t);
        for (p, r) in ready {
            self.place(p, r);
        }
        crate::diag::terrain_part(13, &mut t);
    }

    /// chiacraft (near cubes): a cube just put in over a band top lit as under open sky
    /// (`band_sky`): the guess was right if it lets full sky through. If not (an overhang, a
    /// canopy, a cliff's lip over the band), the sky that came in at the top is taken back and lit
    /// again from what is there (`Lighter::sky_above_came`); the cubes whose light changed, to be
    /// sent again (meshed again on the client).
    fn check_band_sky(&mut self, pos: IVec3) -> FxHashSet<IVec3> {
        let below = pos - IVec3::Y;
        if self.guessed.is_empty() || !self.guessed.remove(&below) {
            return FxHashSet::default();
        }
        if light::sky_below(self.cubes.get(&pos).map(|c| &**c), false) == SkyBelow::Full || !self.cubes.contains_key(&below) {
            return FxHashSet::default();
        }
        let n = BAND_SKY_WRONG.fetch_add(1, Ordering::Relaxed) + 1;
        if n <= 20 || n.is_multiple_of(100) {
            log::info!(
                "band sky guessed wrong under {pos} ({n} of {} guessed so far): lit again",
                BAND_SKY_GUESSED.load(Ordering::Relaxed)
            );
        }
        let c: &Content = content();
        let mut map = Map(&mut self.cubes);
        let mut lighter = Lighter::new(&mut map, c, c.dims[self.dim as usize].sky_light);
        lighter.sky_above_came(below);
        lighter.finish().0
    }

    /// Joins the light of a cube the server sent (complete already) with its neighbors; the
    /// other cubes whose light changed.
    fn light_sent(&mut self, pos: IVec3) -> FxHashSet<IVec3> {
        let c: &Content = content();
        let mut map = Sent { cubes: &mut self.cubes, server: &self.server, saved: &self.saved, sent: pos };
        let mut lighter = Lighter::new(&mut map, c, c.dims[self.dim as usize].sky_light);
        lighter.light_prelit(pos);
        let mut changed = lighter.finish().0;
        changed.remove(&pos);
        changed
    }

    fn emit_all(&mut self, set: FxHashSet<IVec3>) {
        for p in set {
            self.emit(p);
        }
    }

    /// Hands a cube to the client world once the 26 around it are here (or never coming): its
    /// light still changes with each of them that comes, and the client meshes it once. The
    /// ones never coming go with it.
    fn emit(&mut self, pos: IVec3) {
        if !self.cubes.contains_key(&pos) {
            return;
        }
        let r = self.around_of(pos, false);
        self.place(pos, r);
    }

    /// A cube looked at: handed over if it waits for nothing (`around_of`), else held, and with
    /// `core:hand_over_lit` handed over as it is all the same (`hand_early`).
    fn place(&mut self, pos: IVec3, (around, waits): (Around, bool)) {
        if !waits {
            self.hand_over(pos, around);
            return;
        }
        self.held.insert(pos);
        if hand_over_lit() != 0 {
            self.hand_early(pos, around);
        }
    }

    /// The cubes around `pos` not to wait for, or `None` while it waits (`around_of`); `early`, a
    /// cube in view still to come is taken as sky for now (`release_held`).
    fn readiness_by(&self, pos: IVec3, early: bool) -> Option<Around> {
        let (around, waits) = self.around_of(pos, early);
        (!waits).then_some(around)
    }

    /// The cubes around `pos` not to wait for, and whether it waits: one in view is still to come
    /// and it was not handed over yet (`early`: none waited for, taken as sky). Those it waits for
    /// are in neither mask: the client waits for them to come.
    fn around_of(&self, pos: IVec3, early: bool) -> (Around, bool) {
        let def = &content().dims[self.dim as usize];
        let mut around = Around::default();
        let mut waits = false;
        // chiacraft (import-guards, 12-09, `core:lod_saved_not_sky`): in an imported world a cube the
        // server said it has (`In::Saved`) is coming, never sky for now: taken as sky, the cube under
        // it was drawn and its column counted as ground (`world::shows_ground` forgives a gap under
        // sky), so the far land there was cut away and its underground stone showed (tfallM1c's grey
        // patches and posts on the shore while far send stalled). Now the cube waits for it, and the
        // far tile stands in till the column's surface is here.
        let coming_guard = saved_not_sky() && super::lod::imported(self.dim);
        for i in 0..27u32 {
            let n = pos + crate::world::cube::around(i as i32);
            if i == 13 || n.y < def.min_cube_y || n.y > def.max_cube_y || self.cubes.contains_key(&n) {
                continue;
            }
            let coming = coming_guard && self.saved.contains(&n);
            // Outside the ground of a column not asked for whole yet: above it is sky for now,
            // and under it nothing to see.
            let col = IVec2::new(n.x, n.z);
            if let Some(&(lo, hi)) = self.bands.get(&col).filter(|_| !self.done.contains(&col)) {
                if n.y > hi && !coming {
                    around.sky |= 1 << i;
                    continue;
                }
                if n.y < lo {
                    around.hidden |= 1 << i;
                    continue;
                }
            }
            if self.in_view(n) && (!self.vis_on || self.vis.seen.contains(&n)) {
                if early && !coming {
                    around.sky |= 1 << i;
                } else if early {
                    // Coming: in neither mask, so the client waits for it (`neighbors_known`).
                } else if self.held.contains(&pos) {
                    waits = true;
                }
            } else {
                around.hidden |= 1 << i;
            }
        }
        (around, waits)
    }

    fn hand_over(&mut self, pos: IVec3, mut around: Around) {
        self.held.remove(&pos);
        around.from_server = self.server.contains(&pos);
        // chiacraft (L2): handed over once lit, and the client has it as it is now.
        if let Some(sent) = self.early.remove(&pos) {
            if sent == (Arc::as_ptr(&self.cubes[&pos]) as usize, around) {
                EARLY_KEPT.fetch_add(1, Ordering::Relaxed);
                return;
            }
        } else {
            super::cube_times::stamp(pos, super::cube_times::Stage::Handed);
        }
        self.out
            .push(Out::Cube { pos, cube: self.cubes[&pos].clone(), around });
    }

    /// chiacraft (mesh wait L2): a held cube to the client world as it is, `around` telling it not
    /// to wait for what will not come; those still to come it waits for itself. Again only when
    /// its copy here changed (light that came, phase B cells) or `around` did.
    fn hand_early(&mut self, pos: IVec3, mut around: Around) {
        around.from_server = self.server.contains(&pos);
        let now = (Arc::as_ptr(&self.cubes[&pos]) as usize, around);
        // L2b: sent once; what the client has stays recorded, so settling sends it again.
        if hand_over_lit() == 2 && self.early.contains_key(&pos) {
            return;
        }
        match self.early.insert(pos, now) {
            Some(sent) if sent == now => return,
            Some(_) => EARLY_AGAIN.fetch_add(1, Ordering::Relaxed),
            None => {
                super::cube_times::stamp(pos, super::cube_times::Stage::Handed);
                EARLY_SENT.fetch_add(1, Ordering::Relaxed)
            }
        };
        self.out
            .push(Out::Cube { pos, cube: self.cubes[&pos].clone(), around });
    }

    /// chiacraft (L2, `core:near_check`): every cube the client world should have, as here.
    fn send_check(&mut self) {
        let early = &self.early;
        let held = &self.held;
        let all: Vec<(IVec3, Arc<Cube>)> = self
            .cubes
            .iter()
            .filter(|(p, _)| !held.contains(*p) || early.contains_key(*p))
            .map(|(p, c)| (*p, c.clone()))
            .collect();
        log::info!(
            target: "load",
            "near check {}: {} cubes here for the client ({} held, {} of them handed over once lit)",
            self.near_check,
            all.len(),
            held.len(),
            early.len()
        );
        self.out.push(Out::Check(all));
    }

    /// chiacraft (lod-ab N2, 11-29): hands over cubes held longer than `core:cube_hold_ms` for a
    /// neighbour still to come, that neighbour taken as sky: its faces toward it drawn for now, and
    /// when it comes the client meshes both again (`ClientWorld::insert` touches all around) and a
    /// light it changes sends the cube again (`insert_waiting`). Held to the end, cubes behind one
    /// slow neighbour (another job's queue, a column asked late) stood missing for seconds after a
    /// fast flight. Off (0): held until every neighbour is here, as upstream.
    fn release_held(&mut self) {
        let hold = cube_hold();
        if hold.is_zero() {
            self.held_since.clear();
            return;
        }
        let now = std::time::Instant::now();
        let held = &self.held;
        self.held_since.retain(|p, _| held.contains(p));
        let mut due = Vec::new();
        for &p in &self.held {
            let since = *self.held_since.entry(p).or_insert(now);
            if now - since >= hold && self.cubes.contains_key(&p) {
                due.push(p);
            }
        }
        for p in due {
            if let Some(around) = self.readiness_by(p, true) {
                self.held_since.remove(&p);
                CUBES_RELEASED.fetch_add(1, Ordering::Relaxed);
                self.hand_over(p, around);
            }
        }
    }

    /// A cube just put in: handed over if it can be, and so are held ones around it that
    /// waited only for it.
    fn arrived(&mut self, pos: IVec3) {
        self.emit(pos);
        for i in 0..27 {
            let n = pos + crate::world::cube::around(i);
            if i != 13 && self.held.contains(&n) {
                self.emit(n);
            }
        }
    }
}

#[cfg(test)]
mod saved_guess_tests {
    use super::*;

    /// chiacraft (saved-guess, 12-07): a cube made here goes when the server says it has its own
    /// there; one the server sent stays.
    #[test]
    fn a_saved_notice_drops_the_guess_not_the_servers() {
        let (tx, _rx) = unbounded();
        let mut t = Terrain::new(Arc::new(AtomicU64::new(0)), tx);
        let (guess, theirs) = (IVec3::new(3, 4, 5), IVec3::new(3, 5, 5));
        t.cubes.insert(guess, Arc::new(Cube::uniform(1, 0)));
        t.cubes.insert(theirs, Arc::new(Cube::uniform(1, 0)));
        t.server.insert(theirs);
        t.handle(In::Saved(vec![guess, theirs]));
        assert!(!t.cubes.contains_key(&guess) && t.saved.contains(&guess));
        assert!(t.cubes.contains_key(&theirs));
        assert!(
            t.out
                .iter()
                .any(|o| matches!(o, Out::Unload(p) if *p == guess))
        );
        assert!(
            !t.out
                .iter()
                .any(|o| matches!(o, Out::Unload(p) if *p == theirs))
        );
    }
}
