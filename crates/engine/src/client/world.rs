use crate::world::placement::CellLayout;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use glam::{DVec3, IVec2, IVec3};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::mesher::{self, Mesh, Neighborhood, PAD_VOLUME, pidx};
use crate::content::{AIR, content};
use crate::world::cube::{ALL_AROUND, around_mask};
use crate::world::light::CubeMap;
use crate::world::{Cube, cube_of, local_index};

pub struct MeshResult {
    pub pos: IVec3,
    pub version: u32,
    pub mesh: Mesh,
    // Empty results are common during streaming. Keep their queue entries small.
    pub(super) upload: Option<Box<MeshUpload>>,
    /// chiacraft (NU1, 12-11, `core:remesh_same`): the mesh's hash, made on the mesh worker; 0 when the
    /// key is off (`WorldRenderer::upload_cube`).
    pub hash: u64,
}

/// Prepared from the finished mesh while its records are still hot on the
/// worker. Only the frame thread resolves texture IDs and owns GPU pages.
pub(super) struct MeshUpload {
    pub textures: Vec<u32>,
    pub counts: [[u32; 6]; 4],
}

impl MeshUpload {
    pub fn prepare(mesh: &Mesh) -> Self {
        let mut textures = Vec::new();
        let mut last = u32::MAX;
        let mut remember = |word: u32| {
            let id = word & crate::gpu_layout::face::TEX_MASK;
            if id != last && !textures.contains(&id) {
                textures.push(id);
            }
            last = id;
        };
        let counts = mesh.faces.each_ref().map(|faces| {
            let mut n = [0; 6];
            for f in faces {
                remember(f[1]);
                n[mesher::DIR_RANK[crate::gpu_layout::face_dir(f)] as usize] += 1;
            }
            n
        });
        for q in mesh.quads.iter().flatten() {
            remember(q[4]);
        }
        Self { textures, counts }
    }
}

/// Streaming can evict and replace hundreds of thousands of cubes in a
/// flight. A single insert could rebuild the entire slot table inside
/// take_terrain, where the deadline is checked between updates. Limit
/// growth and tombstone cleanup to one of 32 independent tables. The
/// frame still owns every slot and whole edits stay atomic.
#[derive(Default)]
struct CubeSlots([FxHashMap<IVec3, Slot>; 32]);

impl CubeSlots {
    #[inline]
    fn shard(p: &IVec3) -> usize {
        // Mix all axes so both tall columns and horizontal planes spread
        // across the tables. Keep the low hash bits free for FxHashMap.
        let h = (p.x as u32).wrapping_mul(0x9e3779b9)
            ^ (p.y as u32).wrapping_mul(0x85ebca6b)
            ^ (p.z as u32).wrapping_mul(0xc2b2ae35);
        (h >> 27) as usize
    }

    #[inline]
    fn get(&self, p: &IVec3) -> Option<&Slot> {
        self.0[Self::shard(p)].get(p)
    }

    fn get_mut(&mut self, p: &IVec3) -> Option<&mut Slot> {
        self.0[Self::shard(p)].get_mut(p)
    }

    fn contains_key(&self, p: &IVec3) -> bool {
        self.get(p).is_some()
    }

    fn entry(&mut self, p: IVec3) -> std::collections::hash_map::Entry<'_, IVec3, Slot> {
        self.0[Self::shard(&p)].entry(p)
    }

    fn remove(&mut self, p: &IVec3) -> Option<Slot> {
        self.0[Self::shard(p)].remove(p)
    }

    fn len(&self) -> usize {
        self.0.iter().map(|part| part.len()).sum()
    }

    fn iter(&self) -> impl Iterator<Item = (&IVec3, &Slot)> {
        self.0.iter().flat_map(|part| part.iter())
    }

    fn keys(&self) -> impl Iterator<Item = &IVec3> {
        self.0.iter().flat_map(|part| part.keys())
    }

    fn values(&self) -> impl Iterator<Item = &Slot> {
        self.0.iter().flat_map(|part| part.values())
    }

    fn clear(&mut self) {
        for part in &mut self.0 {
            part.clear();
        }
    }
}

impl std::ops::Index<&IVec3> for CubeSlots {
    type Output = Slot;
    fn index(&self, p: &IVec3) -> &Slot {
        &self.0[Self::shard(p)][p]
    }
}

/// What the client keeps per cube, in one record: a lookup found it all (it was five maps, each
/// a cache miss among a million and a half cubes).
struct LitCubes<'a>(&'a mut CubeSlots);

impl CubeMap for LitCubes<'_> {
    fn cube(&self, c: IVec3) -> Option<&Cube> {
        self.0.get(&c).map(|s| &*s.cube)
    }

    fn cube_mut(&mut self, c: IVec3) -> Option<&mut Cube> {
        self.0.get_mut(&c).map(|s| Arc::make_mut(&mut s.cube))
    }
}

struct Slot {
    cube: Arc<Cube>,
    /// Of its newest mesh job (`next_version`).
    version: u32,
    /// The cubes around it that are never coming (`cube::around_mask` bits): faces toward them
    /// are meshed as solid, and it is meshed once all 26 around it are here or never coming
    /// (meshing it before its edge and corner neighbors came meshed it again for each of them).
    hidden: u32,
    /// The cubes around it that are empty sky for now (`terrain::Around::sky`).
    sky: u32,
    /// Its mesh is out of date.
    dirty: bool,
    /// A mesh of it has been drawn (or it is air): its column shows it (`column_shown`).
    shown: bool,
    /// Changes when its blocks do (not its light), from `next_rev`.
    rev: u32,
    /// Changes when anything of it does, light too, from `next_rev`.
    stamp: u32,
}

pub struct ClientWorld {
    /// chiacraft: `core:fast_leaves` as the cubes were meshed (`schedule_meshing` remeshes on a change).
    fast_leaves: bool,
    pub dim: u32,
    cubes: CubeSlots,
    /// chiacraft (light-compact): when the `light memory` line was last logged.
    light_census_at: Option<std::time::Instant>,
    exhaust: FxHashMap<IVec3, Vec<IVec3>>,
    pub time: u64,
    /// The biomes it rains in when a mod says where (`ToClient::Weather`); `None`: everywhere.
    pub rain_in: Option<Vec<u32>>,
    /// The air a mod says its biomes have (`ToClient::Air`): (biome, fog 0..1, wind m/s, snow
    /// lying 0..1, `air_flags`) sorted by biome, and where the wind blows to, degrees clockwise
    /// from north.
    pub air: (Vec<(u32, f32, f32, f32, u32)>, f32),
    /// Every biome's tint colors as a mod set them (`ToClient::Tints`), biome by biome, one per
    /// tint kind; none: the content's. `tints_changed` until the renderer took them.
    pub tints: Option<Vec<u32>>,
    pub tints_changed: bool,
    /// Ticks the dimension ran, what entity effects end by (`net::ToClient::Clock`).
    pub ticks: u64,
    /// Dirty cubes whose six neighbors are all known: meshable now. Kept up to date as cubes
    /// come and go, so a frame never walks every dirty cube (tens of thousands while loading).
    ready: FxHashSet<IVec3>,
    /// `ready` sorted farthest first around `order_center` (taken from the end), sorted again
    /// only when the player moved or `ready` grew by a quarter since: a frame no longer walks
    /// hundreds of thousands of ready cubes at a view of 64.
    order: Vec<IVec3>,
    order_center: IVec3,
    order_size: usize,
    /// chiacraft (near-order, review #3): the camera and lead points `order` was scored for.
    order_points: (glam::DVec2, glam::DVec2),
    /// chiacraft (mesh-once, 12-06): cubes already drawn marked again for a new mesh, with when they
    /// were first and last marked since their last job. The loading queue meshes them again only once
    /// no mark came for `core:remesh_settle_ms` (or after four times that), so the neighbours that
    /// keep arriving around a cube handed over early (`terrain::hand_early`) make one new mesh, not
    /// one each. Around the player and in edit batches they go at once.
    settling: FxHashMap<IVec3, (std::time::Instant, std::time::Instant)>,
    /// Those of `settling` the loading queue reached, waiting out of its order.
    held: FxHashSet<IVec3>,
    /// Those of `held` whose wait is over this frame, by score (kept to save a frame's allocation).
    held_due: Vec<(i64, IVec3)>,
    in_flight: FxHashSet<IVec3>,
    tx: Sender<MeshResult>,
    rx: Receiver<MeshResult>,
    // Keep edit and nearby jobs out of the background completion backlog.
    air_ready: Vec<(IVec3, u32)>,
    loading: (Sender<MeshResult>, Receiver<MeshResult>),
    pub removed: Vec<IVec3>,
    /// Cubes to look at again for redstone wire (`wires.rs`).
    wire_dirty: rustc_hash::FxHashSet<IVec3>,
    /// Some cube has had wire: only then its neighbors have anything to ask about.
    wire_seen: bool,
    /// What left the world this batch, to be freed off the main thread.
    unloaded: Vec<Slot>,
    next_version: u32,
    next_rev: u32,
    /// An opaque state standing in for hidden neighbors.
    filler: u32,
    columns: FxHashMap<IVec2, Column>,
    /// Columns whose blended biome colors are out of date.
    tints_dirty: FxHashSet<IVec2>,
    /// chiacraft (lod-flight, 12-07, review #10): columns new since `take_tints`, whose GPU slot still
    /// holds the tints of the column that had it before (a slot is the column modulo the window).
    tints_new: Vec<IVec2>,
    /// chiacraft (tint-stall, 12-06): the thread that blends them (`take_tints`), started at the first.
    tint_worker: Option<TintWorker>,
    /// chiacraft (tint-stall): bumped by `clear`: a blend sent before it is dropped when it comes back.
    tint_gen: u32,
    /// A moving structure's blocks: cubes that are not there are air (the server sends all of
    /// them), and the block bounds (inclusive), for collisions.
    pub bounded: bool,
    /// What moving bodies' lights give cells of the world, for working out light as the server does.
    body_glow: FxHashMap<IVec3, [u8; 3]>,
    /// Counts changes to `body_glow` (the path tracer's light table takes them, `body_glow`).
    body_glow_epoch: u64,
    /// Light that moves with entities, the client's own (`glow`).
    pub(super) glow: super::glow::Glow,
    pub bounds: Option<(IVec3, IVec3)>,
    /// Updates that came together, shown together once all their cubes are meshed: new meshes
    /// next to old ones open holes for a few frames otherwise (a crater showing the caves
    /// under it before its walls, a block at a cube's edge).
    batches: Vec<Batch>,
    /// chiacraft (NU1, 12-11): how many of the last `take_meshes`' meshes to show now came from
    /// completed batches (the rest are the cubes near the player), for `core:near_probe`.
    pub(super) took_batched: usize,
    /// The batch being collected (`begin_batch` .. `end_batch`).
    open: Option<Batch>,
    /// chiacraft (turnback-eye, 12-07): `core:pit_floor` and `core:pit_open` as read at the last
    /// `take_changed_columns` with `core:pit_once` on (None off: read per call, as before), not two
    /// config lookups by name per column.
    pit_switches: Option<(bool, bool)>,
    /// Heights the view spans (`terrain::Out::Range`), and columns whose cubes changed what
    /// is shown since `take_changed_columns`.
    range: (i32, i32),
    /// The camera's cube height: cubes above it still on their way do not hide a column's ground
    /// (`column_shown`), or rising made loaded ground flicker to distant terrain.
    eye: i32,
    changed_columns: FxHashSet<IVec2>,
    /// chiacraft (lod-flight, 12-07, `core:end_batch_budget`): a loading batch's cubes still to be
    /// made ready (with whether each is new air), taken a budget at a time (`settle`): one batch's
    /// thousands, all in its frame, made the longest cold-flight frames. In `batch_settling` while queued.
    settle: std::collections::VecDeque<IVec3>,
    batch_settling: FxHashMap<IVec3, bool>,
}

struct Batch {
    /// Cubes whose new mesh it still waits for.
    members: FxHashSet<IVec3>,
    /// While open: cubes sent again and what they were, compared at the end on every core.
    resent: Vec<(IVec3, Arc<Cube>)>,
    results: Vec<MeshResult>,
    since: Instant,
    /// Some cube it touched was there before (only loading new cubes is not held).
    update: bool,
    /// Cubes it brought that were not there before.
    fresh: Vec<IVec3>,
    /// While open: cubes touched and the ones around them to remesh (`cube::around_mask`),
    /// made into `members` at the end, on every core.
    touched: Vec<(IVec3, u32)>,
    /// Held until all of it is meshed when it changes cubes shown (`begin_batch`).
    whole: bool,
    /// chiacraft (n1-front-edge, 12-09): it waits for the first mesh of a cube not drawn yet
    /// (`core:batch_first_now`): its drawn cubes marked again don't wait out `core:remesh_settle_ms`.
    first: bool,
}

/// A batch waits no longer than this for its slowest cube.
pub(super) const HOLD_MAX: Duration = Duration::from_secs(5);

/// Ready cubes this close to the player (in cubes) are meshed first and past the limit on jobs:
/// what the player just placed or broke shows the next frame, whatever else waits.
const URGENT: i32 = 2;

fn emits_exhaust(c: &crate::content::Content, state: u32) -> bool {
    let s = c.states[state as usize].signal;
    s.kind == weft_abi::signal_kind::SINK
        && s.level != 0
        && c.block_value::<f32>(state, Some(c.game.thrust_comp))
            .is_some_and(|force| force.is_finite() && force > 0.0)
}

impl crate::physics::Blocks for ClientWorld {
    fn block(&self, p: IVec3) -> u32 {
        match self.block(p) {
            u32::MAX => AIR,
            s => s,
        }
    }
    fn bounds(&self) -> Option<(IVec3, IVec3)> {
        self.bounds
    }
    fn layout(&self, p: IVec3) -> &CellLayout {
        ClientWorld::layout(self, p)
    }
}

/// The world as physics reads it on this side: a cube not here yet counts as solid, or as air
/// for what flies.
#[derive(Clone, Copy)]
pub struct SeenCells<'a> {
    pub world: &'a ClientWorld,
    pub air_if_missing: bool,
}

impl crate::physics::Cells for SeenCells<'_> {
    fn main(&self, p: IVec3) -> Option<u32> {
        self.world
            .block_or_air(p)
            .or(self.air_if_missing.then_some(AIR))
    }
    fn layout(&self, p: IVec3) -> &CellLayout {
        self.world.layout(p)
    }
}

pub(super) struct LiquidSampler<'a> {
    pub world: &'a ClientWorld,
    pub entities: &'a FxHashMap<u64, super::ClientEntity>,
    pub tick: f64,
}

impl LiquidSampler<'_> {
    pub fn observation(&self, point: DVec3) -> Option<(u16, bool)> {
        let cells = SeenCells { world: self.world, air_if_missing: false };
        let c = content();
        let outside = crate::physics::liquid_at(c, &cells, point).map(|liquid| {
            let dry = self
                .entities
                .values()
                .any(|e| !e.dry_boxes.is_empty() && crate::physics::inside_dry_volume((e.place_at(self.tick), &e.dry_boxes), point));
            (liquid, dry)
        });
        if outside.is_some_and(|(_, dry)| !dry) {
            return outside;
        }
        self.entities
            .values()
            .find_map(|e| crate::physics::body_liquid_at(c, e.structure.as_deref()?, e.place_at(self.tick), point))
            .map(|liquid| (liquid, false))
            .or(outside)
    }

    pub fn at(&self, point: DVec3) -> Option<u16> {
        let (liquid, dry) = self.observation(point)?;
        (!dry).then_some(liquid)
    }

    pub fn at_source(&self, point: DVec3, listener: DVec3) -> Option<u16> {
        if let Some((liquid, dry)) = self.observation(point) {
            return (!dry).then_some(liquid);
        }
        let cell = point.floor();
        let state = self.world.block_or_air(cell.as_ivec3())?;
        let local = point - cell;
        if !content().states[state as usize]
            .collision
            .iter()
            .any(|bounds| (0..3).all(|axis| (f64::from(bounds[axis])..f64::from(bounds[axis + 3])).contains(&local[axis])))
        {
            return None;
        }
        // A solid emitter radiates into the medium outside its cell toward the listener.
        let dir = (listener - point).normalize_or_zero();
        let exit = (0..3)
            .filter(|&axis| dir[axis].abs() > 1e-8)
            .map(|axis| ((if dir[axis] > 0.0 { 1.0 } else { 0.0 }) - local[axis]) / dir[axis])
            .reduce(f64::min)?;
        self.at(point + dir * (exit + 0.001))
    }
}

/// Biomes of a block column, taken from the first of its cubes that has them; cubes store none
/// when every biome is 0.
struct Column {
    biomes: Option<crate::world::cube::Biomes>,
    cubes: u32,
    // Exact occupancy near the first cube. A tall column can extend past this window.
    base_y: i32,
    present: u64,
    /// chiacraft (lod-redesign part G, `core:ho_column`): its cubes not drawn yet (`Slot::shown`).
    unshown: u32,
}

impl Column {
    fn bit(&self, y: i32) -> u64 {
        1u64.checked_shl(y.wrapping_sub(self.base_y) as u32).unwrap_or(0)
    }
}

/// Biome colors are averaged over (2 BLEND + 1)^2 blocks.
const BLEND: i32 = 4;
/// About 9 us each, blended on every core; while loading, columns get redone as neighbors
/// arrive.
const TINTS_PER_FRAME: usize = 256;
/// Fewer than twice this many items, the frame thread does a parallel step itself: each item
/// costs about a microsecond, while handing them to the pool means waiting for a worker to wake
/// and get a core (milliseconds on a busy Mac). `start_jobs` runs three times a frame, mostly
/// with a handful of cubes.
const PAR_MIN: usize = 128;
pub(super) const LOAD_SLICE: usize = 4 * PAR_MIN;

/// chiacraft (tint-stall, 12-06): a column to blend: its place, the generation it was sent in, its
/// biomes and its 8 neighbours' (row by row, it in the middle), and the biomes' tints (None: the
/// content's).
type TintJob = (IVec2, u32, TintAround, Option<Arc<Vec<u32>>>);

/// chiacraft (tint-stall): a column and its neighbours row by row (it in the middle): None where a
/// column isn't loaded (its edge is repeated there), else its biomes (None: all biome 0).
type TintAround = [Option<Option<crate::world::cube::Biomes>>; 9];

/// chiacraft (tint-stall, 12-06): blends columns' biome colors on a thread of its own. They were
/// blended with `into_par_iter` from the frame thread, which then waited for the shared pool: while
/// meshing kept every worker busy, 28-59 ms on the Mac when sprinting across cube borders at Ultra.
struct TintWorker {
    // One snapshot per column. Dirty while pending means its inputs changed
    // again, so the completed snapshot must never reach the renderer.
    pending: FxHashSet<IVec2>,
    tx: Sender<TintJob>,
    rx: Receiver<(IVec2, u32, Box<ColumnTints>)>,
    /// Sent and not yet taken back.
    out: usize,
}

impl TintWorker {
    fn start() -> Option<TintWorker> {
        let (tx, jobs) = unbounded::<TintJob>();
        let (done, rx) = unbounded();
        std::thread::Builder::new()
            .name("tints".into())
            .spawn(move || {
                for (col, generation, around, tints) in jobs {
                    let t = blend_tints(&around, tints.as_deref().map(|t| t.as_slice()));
                    if done.send((col, generation, t)).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| log::error!("tints thread: {e}; blending on the frame thread"))
            .ok()?;
        Some(TintWorker { tx, rx, out: 0, pending: FxHashSet::default() })
    }
}

/// chiacraft (tint-stall, 12-06): `core:tint_thread` (on): blends on the tints thread; off, on the shared
/// pool with the frame thread waiting, as before (to compare).
/// chiacraft (lod-flight, 12-07, review #10): `core:tints_cleared` (on): a new column's tint slot is
/// zeroed until its blend comes, and blends go out nearest first (`take_tints`).
fn tints_cleared() -> bool {
    crate::config::by_name("core:tints_cleared").is_none_or(|id| crate::config::get(id) != 0.0)
}

fn tint_thread() -> bool {
    crate::config::by_name("core:tint_thread").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// Most blends sent to the tints thread and not yet taken back (about 9 us each).
const TINTS_OUT: usize = 2048;

/// Grass, foliage and water colors of one block column, 0xFFRRGGBB.
/// Blended colors of a column: per block (z, x), one per tint kind.
pub type ColumnTints = [u32];

pub(super) enum TintUpdate {
    Clear(Vec<IVec2>),
    Blend(IVec2, Box<ColumnTints>),
}

impl ClientWorld {
    /// chiacraft (light-compact): every 10 s, how the loaded cubes hold their light and what it
    /// takes (`cube::LightCensus`), against what 32 bits a block took.
    pub fn log_light_census(&mut self) {
        if self
            .light_census_at
            .is_some_and(|t| t.elapsed().as_secs() < 10)
        {
            return;
        }
        self.light_census_at = Some(std::time::Instant::now());
        // Counting every loaded cube and unique biome array can take a
        // frame at Ultra distances. Keep the constant-time mesh counters
        // available independently of the opt-in memory census.
        if crate::log::on(crate::log::Channel::Light, log::Level::Debug) {
            self.report_light_memory();
        }
        use std::sync::atomic::Ordering::Relaxed;
        let marks: Vec<String> = (0..10)
            .filter(|&k| MARKS[k].load(Relaxed) > 0)
            .map(|k| format!("{} {}", BUMP_CAUSES[k], MARKS[k].load(Relaxed)))
            .collect();
        log::info!(
            "mesh marks since the start: {}; resent with only light changed {} cubes, asking {} marks; meshes back: {} stale, {} first, {} again ({} cubes now); jobs near {} ({} drawn), edit batches {} ({}), queue {} ({}), settled quiet {}, capped {}; uploads hashed {}, the same as drawn {}, skipped {}",
            marks.join(", "),
            LIGHT_ONLY[0].load(Relaxed),
            LIGHT_ONLY[1].load(Relaxed),
            MESHES[0].load(Relaxed),
            MESHES[1].load(Relaxed),
            MESHES[2].load(Relaxed),
            self.cubes.len(),
            JOBS[0].load(Relaxed),
            JOBS[3].load(Relaxed),
            JOBS[1].load(Relaxed),
            JOBS[4].load(Relaxed),
            JOBS[2].load(Relaxed),
            JOBS[5].load(Relaxed),
            JOBS[6].load(Relaxed),
            JOBS[7].load(Relaxed),
            SAME[0].load(Relaxed),
            SAME[1].load(Relaxed),
            SAME[2].load(Relaxed),
        );
    }

    fn report_light_memory(&self) {
        let mut c = crate::world::cube::LightCensus::default();
        for slot in self.cubes.values() {
            c.add(&slot.cube);
        }
        // The columns' biomes (tints, rain) count too: before biome-share each was its own copy.
        for b in self.columns.values().filter_map(|col| col.biomes.as_ref()) {
            c.biome_cubes += 1;
            c.biome_arrays.insert(std::sync::Arc::as_ptr(b) as usize);
        }
        let mib = |b: usize| b as f64 / (1024.0 * 1024.0);
        log::debug!(target: "light",
            "light memory: {} cubes (uniform {}, sky {}, nibbles {}, full {}), light {:.1} MiB (32-bit words: {:.1} MiB); biomes {:.2} MiB in {} arrays (a copy each: {:.2} MiB)",
            self.cubes.len(),
            c.forms[0],
            c.forms[1],
            c.forms[2],
            c.forms[3],
            mib(c.bytes),
            mib(c.wide_bytes()),
            mib(c.biome_arrays.len() * 512),
            c.biome_arrays.len(),
            mib(c.biome_cubes as usize * 512),
        );
    }

    pub fn new(dim: u32) -> Self {
        let (tx, rx) = unbounded();
        ClientWorld {
            dim,
            cubes: CubeSlots::default(),
            light_census_at: None,
            exhaust: FxHashMap::default(),
            time: 0,
            rain_in: None,
            air: (Vec::new(), 0.0),
            tints: None,
            // A new world (another dimension) starts from the content's colors.
            tints_changed: true,
            ticks: 0,
            ready: FxHashSet::default(),
            order: Vec::new(),
            order_center: IVec3::ZERO,
            order_size: 0,
            order_points: Default::default(),
            settling: FxHashMap::default(),
            held: FxHashSet::default(),
            held_due: Vec::new(),
            in_flight: FxHashSet::default(),
            tx,
            rx,
            air_ready: Vec::new(),
            loading: unbounded(),
            removed: Vec::new(),
            unloaded: Vec::new(),
            next_version: 0,
            next_rev: 0,
            wire_dirty: Default::default(),
            wire_seen: false,
            filler: content()
                .states
                .iter()
                .position(|s| s.flags & weft_abi::block_flags::OPAQUE != 0)
                .unwrap_or(0) as u32,
            columns: FxHashMap::default(),
            tints_dirty: FxHashSet::default(),
            tints_new: Vec::new(),
            tint_worker: None,
            tint_gen: 0,
            bounded: false,
            body_glow: FxHashMap::default(),
            body_glow_epoch: 0,
            glow: Default::default(),
            bounds: None,
            batches: Vec::new(),
            took_batched: 0,
            open: None,
            pit_switches: None,
            range: (0, -1),
            eye: 0,
            changed_columns: FxHashSet::default(),
            settle: Default::default(),
            batch_settling: FxHashMap::default(),
            fast_leaves: crate::app::api::fast_leaves(),
        }
    }

    /// A moving structure's blocks (in its own coordinates).
    pub fn structure(dim: u32) -> Self {
        ClientWorld { bounded: true, ..ClientWorld::new(dim) }
    }

    pub(super) fn apply_update(&mut self, update: super::terrain::Out) {
        use super::terrain::Out;
        match update {
            Out::Cube { pos, cube, around } => self.insert(pos, cube, around),
            Out::Blocks(changes, extras, light) => {
                // chiacraft (light-load): with the server's light, nothing is relit here.
                let relight = light.is_none();
                let t = std::time::Instant::now();
                let n = changes.len();
                let cells: usize = light.iter().flatten().map(|(_, l)| l.len()).sum();
                for (pos, state) in changes {
                    self.set_block_lit(pos, state, relight);
                }
                for (pos, parts) in extras {
                    self.set_layout_lit(pos, parts, relight);
                }
                for (cp, cells) in light.into_iter().flatten() {
                    self.take_light(cp, &cells);
                }
                log::debug!(
                    target: "light",
                    "client took {n} block changes ({}): {} us",
                    if relight { "relit here".to_string() } else { format!("server light, {cells} cells") },
                    t.elapsed().as_micros()
                );
            }
            Out::Unload(pos) => self.remove(pos),
            Out::Swap(pos, cells) => self.swap(pos, &cells),
            Out::Range { lo, hi } => self.set_range(lo, hi),
            Out::Check(all) => self.near_check(&all),
        }
        if self.bounded {
            self.scan_bounds();
        }
    }

    pub(super) fn scan_bounds(&mut self) {
        self.bounds = crate::world::block_bounds(self.cubes.iter().map(|(p, s)| (p, &*s.cube)));
    }

    /// Heights the view spans now.
    pub fn set_range(&mut self, lo: i32, hi: i32) {
        if (lo, hi) != self.range {
            self.range = (lo, hi);
            self.changed_columns.extend(self.columns.keys().copied());
        }
    }

    pub fn set_eye(&mut self, y: i32) {
        if y == self.eye {
            return;
        }
        // chiacraft (lod-flight, 12-07, review #7): `shows_ground` reads the eye only for a cube missing or
        // drawn-not air (forgiven above the eye), so only a column with such a cube between the old and
        // the new eye can change its answer. Every column (5k at view 32, 13k at 64, each with its
        // `column_shown` twice and a `cube_shown` a layer in `update_mask`) was a hitch of several ms at
        // each 16 blocks of height. A jump of more than a few cubes (a teleport) still marks them all.
        let (a, b) = ((self.eye.min(y) + 1).max(self.range.0), self.eye.max(y).min(self.range.1));
        self.eye = y;
        if !eye_marks_few() || b - a > 4 {
            self.changed_columns.extend(self.columns.keys().copied());
            return;
        }
        let cubes = &self.cubes;
        self.changed_columns.extend(
            self.columns
                .keys()
                .filter(|col| {
                    (a..=b).any(|y| {
                        cubes
                            .get(&IVec3::new(col.x, y, col.y))
                            .is_none_or(|s| !s.shown)
                    })
                })
                .copied(),
        );
    }

    /// A mesh of `pos` was drawn.
    pub fn mark_shown(&mut self, pos: IVec3) {
        if let Some(s) = self.cubes.get_mut(&pos).filter(|s| !s.shown) {
            s.shown = true;
            super::cube_times::shown(pos);
            if let Some(c) = self.columns.get_mut(&IVec2::new(pos.x, pos.z)) {
                c.unshown = c.unshown.saturating_sub(1);
            }
            self.changed_columns.insert(IVec2::new(pos.x, pos.z));
        }
    }

    /// Whether column `col` shows its ground: from the top of the view down, every cube is here
    /// and drawn, down to the first that is not air (distant terrain stands in until then).
    /// Above the camera a cube not here yet is taken for air: those are the new top of the view
    /// while rising, nearly always sky. Nothing but air all the way down means the same, unless
    /// the land lies under what the view reaches, seen from high up: that is left to distant terrain.
    /// `through`: translucent blocks counted as air (upstream Weft's).
    pub fn column_shown(&self, col: IVec2, seed: u64, through: bool) -> bool {
        let lo = self.range.0;
        let c = crate::content::content();
        let def = &c.dims[self.dim as usize];
        let land_below = || {
            through
                || def
                    .column(seed, col.x * 16 + 8, col.y * 16 + 8)
                    .is_some_and(|c| c.height >> 4 < lo)
        };
        let see = |p: u32| p == AIR || through && c.states[p as usize].layer == weft_abi::RenderLayer::Translucent;
        let clear = |s: &Slot| match s.cube.uniform_state() {
            Some(state) => see(state),
            None => through && s.cube.palette().iter().all(|&p| see(p)),
        };
        // chiacraft (pit, 12-01): a cube that is ground but also holds water (a lake's surface cube
        // with some floor or plants in it) only shows the ground where it has some: through its
        // water the cube under it shows, and must be drawn too (`shows_ground`'s `wet`).
        let floor = through && self.pit_switches.map_or_else(pit_floor, |p| p.0);
        let wet = |s: &Slot| floor && s.cube.uniform_state().is_none() && s.cube.palette().iter().any(|&p| p != AIR && see(p));
        // chiacraft (lod-ab, 12-02): a ground cube with air in it (a tree's crown, a bank's top) is
        // seen through too: the cube under it must be here and drawn (`shows_ground`'s `open`).
        let gap = through && self.pit_switches.map_or_else(pit_open, |p| p.1);
        let open = |s: &Slot| gap && s.cube.uniform_state().is_none() && s.cube.palette().contains(&AIR);
        shows_ground(self.range, self.eye, land_below, |y| {
            self.cubes.get(&IVec3::new(col.x, y, col.y)).map(|s| Seen {
                shown: s.shown,
                air: clear(s),
                sky: s.sky & ABOVE != 0,
                wet: wet(s),
                open: open(s),
            })
        })
    }

    /// chiacraft (near cubes, 11-30, debug): `core:pit_log` on. For a column whose far tile was
    /// just cut (`lod::update_mask`), its cubes from the top of the view down to the first drawn
    /// ground, when one under the camera is missing or not drawn yet (a gap `column_shown` forgave,
    /// or one of the per-height bits over it): each `y:` `-` missing, else `S` drawn / `s` not, then
    /// `a` air / `w` with liquid / `g` other, `^` sky over it (`Around::sky` above), `h` hidden above.
    pub fn pit_report(&self, col: IVec2) -> Option<String> {
        let (lo, hi) = self.range;
        let states = &content().states;
        let mut out = String::new();
        let mut odd = false;
        for y in (lo..=hi).rev() {
            let Some(s) = self.cubes.get(&IVec3::new(col.x, y, col.y)) else {
                odd |= y <= self.eye;
                out.push_str(&format!(" {y}:-"));
                continue;
            };
            let liquid = s
                .cube
                .palette()
                .iter()
                .any(|&p| states.get(p as usize).is_some_and(|d| d.liquid.is_some()));
            let air = s.cube.uniform_state() == Some(AIR);
            odd |= y <= self.eye && !s.shown;
            out.push_str(&format!(
                " {y}:{}{}{}{}",
                if s.shown { 'S' } else { 's' },
                if air {
                    'a'
                } else if liquid {
                    'w'
                } else {
                    'g'
                },
                if s.sky & ABOVE != 0 { "^" } else { "" },
                if s.hidden & ABOVE != 0 { "h" } else { "" },
            ));
            if s.shown && !air && !liquid {
                break;
            }
        }
        odd.then(|| format!("eye {}:{out}", self.eye))
    }

    /// chiacraft (lod-ab, 12-01, `core:pit_log`): per column within `r` of `center`'s, its top drawn
    /// cube open to the sky (the first not all air from the eye down), whether it holds liquid, and
    /// how many cubes under it, down to the first drawn one with neither air nor liquid, are not in
    /// the map at all (a gap the far tile's cut doesn't see, which the old audit skipped). Since 12-02
    /// any top, not only one whose cube above is missing: a lake's surface has stored air over it.
    pub fn exposed_tops(&self, center: IVec3, r: i32) -> Vec<(IVec3, bool, u32)> {
        let (lo, hi) = self.range;
        let states = &content().states;
        let liquid = |s: &Slot| {
            s.cube
                .palette()
                .iter()
                .any(|&p| states.get(p as usize).is_some_and(|d| d.liquid.is_some()))
        };
        let mut out = Vec::new();
        for z in -r..=r {
            for x in -r..=r {
                let (cx, cz) = (center.x + x, center.z + z);
                for y in (lo..=hi.min(self.eye)).rev() {
                    let Some(s) = self.cubes.get(&IVec3::new(cx, y, cz)) else { continue };
                    if s.cube.uniform_state() == Some(AIR) {
                        continue;
                    }
                    if s.shown {
                        let mut absent = 0;
                        for y2 in (lo..y).rev() {
                            match self.cubes.get(&IVec3::new(cx, y2, cz)) {
                                None => absent += 1,
                                Some(t) if t.shown && t.cube.uniform_state() != Some(AIR) && !liquid(t) => break,
                                _ => {}
                            }
                        }
                        out.push((IVec3::new(cx, y, cz), liquid(s), absent));
                    }
                    break;
                }
            }
        }
        out
    }

    /// `core:pit_log`.
    pub fn pit_log() -> bool {
        crate::config::try_by_name("core:pit_log").is_some_and(|id| crate::config::get(id) != 0.0)
    }

    /// chiacraft (coarsepatch, 12-06): `core:hole_log` on.
    pub fn hole_log() -> bool {
        crate::config::try_by_name("core:hole_log").is_some_and(|id| crate::config::get(id) != 0.0)
    }

    /// chiacraft (coarsepatch, 12-06, `core:hole_log`): column `col` from the top of the view down to
    /// its first drawn ground, each cube `y:` `-` missing, else `S` drawn / `s` not, `d` dirty, `r`
    /// ready to mesh, `f` meshing, `b` meshed and held in a batch, `q` queued to be made ready, `a`
    /// air (a cube meshed and waiting for an upload's budget still shows no letter), then `wN@x,y,z` when it waits on N cubes around it that
    /// are neither here nor never coming (the first of them named).
    pub fn hole_report(&self, col: IVec2) -> String {
        let (lo, hi) = self.range;
        let def = &content().dims[self.dim as usize];
        let mut out = String::new();
        for y in (lo..=hi).rev() {
            let p = IVec3::new(col.x, y, col.y);
            let Some(s) = self.cubes.get(&p) else {
                out.push_str(&format!(" {y}:-"));
                continue;
            };
            let air = s.cube.uniform_state() == Some(AIR);
            let skip = s.hidden | s.sky;
            let waits: Vec<IVec3> = (0..27)
                .filter(|&i| i != 13 && skip & (1 << i) == 0)
                .map(|i| p + crate::world::cube::around(i))
                .filter(|n| n.y >= def.min_cube_y && n.y <= def.max_cube_y && !self.cubes.contains_key(n))
                .collect();
            // chiacraft (n1-front-edge, 12-09): `b`, meshed and held in a batch till the rest of it is;
            // `q`, still to be made ready (`settle`). Without them such a cube read as nothing pending.
            let batched = self
                .batches
                .iter()
                .any(|b| b.results.iter().any(|r| r.pos == p));
            out.push_str(&format!(
                " {y}:{}{}{}{}{}{}{}",
                if s.shown { 'S' } else { 's' },
                if s.dirty { "d" } else { "" },
                if self.ready.contains(&p) { "r" } else { "" },
                if self.in_flight.contains(&p) { "f" } else { "" },
                if batched { "b" } else { "" },
                if self.batch_settling.contains_key(&p) { "q" } else { "" },
                if air { "a" } else { "" },
            ));
            if let Some(n) = waits.first() {
                out.push_str(&format!("w{}@{},{},{}", waits.len(), n.x, n.y, n.z));
            }
            if s.shown && !air {
                break;
            }
        }
        format!("eye {}:{out}", self.eye)
    }

    pub(super) fn lod_range(&self) -> (i32, i32) {
        self.range
    }

    /// Columns whose `column_shown` may have changed since the last call.
    pub fn take_changed_columns(&mut self) -> Vec<IVec2> {
        self.pit_switches = pit_once().then(|| (pit_floor(), pit_open()));
        self.changed_columns.drain().collect()
    }

    pub fn len(&self) -> usize {
        self.cubes.len()
    }

    /// Whether rain, when it rains, falls in the column at `p`: in its biome, if a mod says where.
    pub fn rains_at(&self, p: IVec3) -> bool {
        let Some(only) = &self.rain_in else { return true };
        let biome = self
            .cube(p >> 4i32)
            .map_or(0, |c| c.biome((p.x & 15) as usize, (p.z & 15) as usize));
        only.contains(&(biome as u32))
    }

    /// What a mod says the air in the biome at `p` is (`ToClient::Air`): fog 0..1, wind m/s, snow
    /// lying 0..1 and `air_flags`; clear, still and bare if it says nothing.
    pub fn air_at(&self, p: IVec3) -> (f32, f32, f32, u32) {
        let biome = self
            .cube(p >> 4i32)
            .map_or(0, |c| c.biome((p.x & 15) as usize, (p.z & 15) as usize)) as u32;
        self.air
            .0
            .binary_search_by_key(&biome, |a| a.0)
            .map_or((0.0, 0.0, 0.0, 0), |i| {
                let a = self.air.0[i];
                (a.1, a.2, a.3, a.4)
            })
    }

    pub fn cube(&self, p: IVec3) -> Option<&Arc<Cube>> {
        self.cubes.get(&p).map(|s| &s.cube)
    }

    /// The biome of the column a block is in, if its cube is here.
    pub fn biome_at(&self, p: IVec3) -> Option<u16> {
        self.cube(p >> 4i32)
            .map(|cube| cube.biome((p.x & 15) as usize, (p.z & 15) as usize))
    }

    /// With a number that changes whenever its blocks do (`Slot::rev`).
    /// Changes whenever any cube comes, goes or changes (light too): nothing to look at again
    /// while it stays the same.
    pub fn revision(&self) -> u32 {
        self.next_rev
    }

    pub fn cube_rev(&self, p: IVec3) -> Option<(&Arc<Cube>, u32)> {
        self.cubes.get(&p).map(|s| (&s.cube, s.rev))
    }

    /// With a number that changes whenever anything of it does (`Slot::stamp`).
    pub fn cube_stamped(&self, p: IVec3) -> Option<(&Arc<Cube>, u32)> {
        self.cubes.get(&p).map(|s| (&s.cube, s.stamp))
    }

    /// Whether cube `p` is here and has been drawn.
    pub fn cube_shown(&self, p: IVec3) -> bool {
        self.cubes.get(&p).is_some_and(|s| s.shown)
    }

    /// chiacraft (lod-handover mask, 12-07): whether cube `p` is here, then whether it has been
    /// drawn and whether it is all air, in one lookup (`Lod::update_mask`'s per-cube loop).
    pub fn cube_shown_air(&self, p: IVec3) -> Option<(bool, bool)> {
        self.cubes
            .get(&p)
            .map(|s| (s.shown, s.cube.uniform_state() == Some(crate::content::AIR)))
    }

    /// chiacraft (lod-handover mask): how many cubes of column `col` are here.
    pub fn column_cubes(&self, col: IVec2) -> u32 {
        self.columns.get(&col).map_or(0, |c| c.cubes)
    }

    /// chiacraft (lod-redesign part G, `core:ho_column`): how many of column `col`'s cubes here have
    /// not been drawn yet.
    pub fn column_unshown(&self, col: IVec2) -> u32 {
        self.columns.get(&col).map_or(0, |c| c.unshown)
    }

    /// Whether every cube around `p` is present or never coming.
    fn neighbors_known(&self, p: IVec3) -> bool {
        if self.bounded {
            return true;
        }
        let def = &content().dims[self.dim as usize];
        // Not waited for: what the terrain thread says is not coming, or is sky for now.
        let hidden = self.cubes.get(&p).map_or(0, |s| s.hidden | s.sky);
        // around() numbers the three layers nine bits apart. Check a vertical triple
        // with one column lookup. Missing columns, hidden neighbours and dimension
        // boundaries still follow the same rules as the per-cube lookup.
        let mut required = ALL_AROUND & !(hidden | (1 << 13));
        for layer in 0..3 {
            let y = p.y + (layer - 1);
            if y < def.min_cube_y || y > def.max_cube_y {
                required &= !(0x1ff << (layer * 9));
            }
        }
        for i in 0..9 {
            let bits = (required >> i) & (1 | (1 << 9) | (1 << 18));
            if bits == 0 {
                continue;
            }
            let n = p + crate::world::cube::around(i);
            let Some(col) = self.columns.get(&IVec2::new(n.x, n.z)) else { return false };
            let first = n.y.wrapping_sub(col.base_y) as u32;
            if first <= 61 {
                let need = (bits | bits >> 8 | bits >> 16) & 7;
                if (col.present >> first) & u64::from(need) != u64::from(need) {
                    return false;
                }
            } else {
                // Outside the window never wrap a height onto an unrelated cube.
                for dy in 0..3 {
                    if bits & (1 << (dy * 9)) != 0 && !self.cubes.contains_key(&(n + IVec3::Y * dy)) {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// Updates whether `p` is meshable now.
    fn refresh(&mut self, p: IVec3) {
        let known = self.cubes.get(&p).is_some_and(|s| s.dirty) && self.neighbors_known(p);
        self.set_ready(p, known);
    }

    /// `p` is dirty and all around it is known (`ready`), or not.
    fn set_ready(&mut self, p: IVec3, ready: bool) {
        if ready {
            // Air cubes never produce faces themselves (neighbors draw the faces facing them):
            // done right away, without a job (most of a tall view is sky).
            if let Some(s) = self
                .cubes
                .get_mut(&p)
                .filter(|s| s.cube.uniform_state() == Some(AIR))
            {
                s.dirty = false;
                let version = s.version;
                self.ready.remove(&p);
                self.air_ready.push((p, version));
                return;
            }
            // chiacraft (mesh wait M0, `core:load_times`): what it waited on, once it is meshable.
            if super::cube_times::on() && !self.ready.contains(&p) {
                let skip = self.cubes.get(&p).map_or(0, |s| s.hidden | s.sky);
                let around: Vec<IVec3> = (0..27)
                    .filter(|&i| i != 13 && skip & (1 << i) == 0)
                    .map(|i| p + crate::world::cube::around(i))
                    .collect();
                super::cube_times::ready(p, &around);
            }
            self.ready.insert(p);
        } else {
            self.ready.remove(&p);
        }
    }

    pub fn clear(&mut self) {
        self.removed.extend(self.cubes.keys().copied());
        self.cubes.clear();
        self.settling.clear();
        self.held.clear();
        self.exhaust.clear();
        self.ready.clear();
        self.changed_columns.clear();
        self.columns.clear();
        self.tints_dirty.clear();
        self.tints_new.clear();
        self.tint_gen = self.tint_gen.wrapping_add(1);
        if let Some(worker) = &mut self.tint_worker {
            worker.pending.clear();
        }
        self.batches.clear();
        self.settle.clear();
        self.batch_settling.clear();
        self.body_glow.clear();
        self.body_glow_epoch += 1;
        self.glow = Default::default();
    }

    /// Starts collecting what arrives into one batch; `whole`: shown once all of it is meshed
    /// (edits), else as it comes (loading, light reaching cubes shown already).
    pub fn begin_batch(&mut self, whole: bool) {
        self.open = Some(Batch {
            members: FxHashSet::default(),
            resent: Vec::new(),
            results: Vec::new(),
            since: Instant::now(),
            update: false,
            fresh: Vec::new(),
            touched: Vec::new(),
            whole,
            first: false,
        });
    }

    /// Ends the open batch. `carry`: a loading batch's cubes go to `settle` instead of all now
    /// (`core:end_batch_budget`; the caller passes it only for batches nothing waits on).
    pub fn end_batch(&mut self, carry: bool) {
        // Freed on a worker: a step of the view unloads thousands, a good part of a frame's time.
        if !self.unloaded.is_empty() {
            let unloaded = std::mem::take(&mut self.unloaded);
            crate::background().spawn(move || drop(unloaded));
        }
        let Some(mut b) = self.open.take() else { return };
        let p = crate::diag::part("end batch: members");
        // A resend remeshes only what reads a changed block: light resends after an edit
        // reach far more cubes than the edit does.
        let resent = std::mem::take(&mut b.resent);
        let cubes = &self.cubes;
        // A small batch can fan out to 27 neighbours per cube. Keep all
        // stages local for these streaming batches, including sorting and
        // tagging, so they cannot queue behind background world generation.
        let carry = carry && !(b.update && b.whole);
        let local = carry && resent.len() + b.touched.len() + b.fresh.len() <= 2 * LOAD_SLICE;
        let changed = |(p, old): &(IVec3, Arc<Cube>)| {
            let now = &cubes.get(p)?.cube;
            now.changed_around(old)
                .inspect(|&m| note_light_only(now, old, m))
                .map(|m| (*p, m))
        };
        if local || resent.len() < 2 * PAR_MIN {
            b.touched.extend(resent.iter().filter_map(changed));
        } else {
            b.touched.par_extend(resent.par_iter().with_min_len(PAR_MIN).filter_map(changed));
        }
        let touched = std::mem::take(&mut b.touched);
        let mut fresh = std::mem::take(&mut b.fresh);
        let compact = local.then(|| compact_neighbors(&touched)).flatten();
        let tagged: Vec<_> = if let Some(members) = compact {
            // Visit each affected coordinate once, in the same x/y/z order as
            // the sorted fallback. Merge the fresh list as we go.
            fresh.sort_unstable_by_key(|p| p.to_array());
            let mut fresh = fresh.into_iter().peekable();
            members.into_iter().filter_map(|p| {
                let slot = cubes.get(&p)?;
                while fresh.peek().is_some_and(|f| f.to_array() < p.to_array()) {
                    fresh.next();
                }
                Some((p, fresh.peek() == Some(&p) && slot.cube.uniform_state() == Some(AIR)))
            }).collect()
        } else {
            let mut members: Vec<IVec3> = if local || touched.len() < 2 * PAR_MIN {
                touched.into_iter().flat_map(|(p, mask)| around(p, mask)).filter(|p| cubes.contains_key(p)).collect()
            } else {
                touched.into_par_iter().with_min_len(PAR_MIN).flat_map_iter(|(p, mask)| around(p, mask))
                    .filter(|p| cubes.contains_key(p)).collect()
            };
            if local {
                members.sort_unstable_by_key(|p| p.to_array());
                fresh.sort_unstable_by_key(|p| p.to_array());
            } else {
                members.par_sort_unstable_by_key(|p| p.to_array());
                fresh.par_sort_unstable_by_key(|p| p.to_array());
            }
            members.dedup();
            let tag = |p: IVec3| {
                let new_air = cubes[&p].cube.uniform_state() == Some(AIR)
                    && fresh.binary_search_by_key(&p.to_array(), |f| f.to_array()).is_ok();
                (p, new_air)
            };
            if local || members.len() < 2 * PAR_MIN {
                members.into_iter().map(tag).collect()
            } else {
                members.into_par_iter().with_min_len(PAR_MIN).map(tag).collect()
            }
        };
        drop(p);
        if carry {
            for (p, new_air) in tagged {
                // A second update can replace fresh air with a solid cube
                // before the queue drains. Never skip that cube's mesh.
                if let Some(air) = self.batch_settling.get_mut(&p) {
                    *air &= new_air;
                } else {
                    self.batch_settling.insert(p, new_air);
                    self.settle.push_back(p);
                }
            }
            return;
        }
        let _p = crate::diag::part("end batch: ready");
        // Each looks at the 26 around it: on every core, a batch while loading has thousands.
        let todo = self.knowns(tagged);
        for (p, known) in todo {
            self.batch_settling.remove(&p);
            let Some(known) = known else {
                self.mark_shown(p);
                continue;
            };
            cause(4, || self.bump(p));
            self.set_ready(p, known);
            if b.update && b.whole {
                b.members.insert(p);
                b.first |= !self.cubes[&p].shown;
            }
        }
        if b.update && b.whole && !b.members.is_empty() {
            self.batches.push(b);
        }
    }

    /// Whether the 26 around each are known, on every core; `None` for new air.
    fn knowns(&self, tagged: Vec<(IVec3, bool)>) -> Vec<(IVec3, Option<bool>)> {
        let known = |(p, new_air): (IVec3, bool)| (p, (!new_air).then(|| self.neighbors_known(p)));
        if tagged.len() < 2 * PAR_MIN {
            tagged.into_iter().map(known).collect()
        } else {
            tagged.into_par_iter().with_min_len(PAR_MIN).map(known).collect()
        }
    }

    pub fn has_pending_batch(&self) -> bool {
        !self.settle.is_empty()
    }

    /// Make queued cubes ready for up to `budget`, returning whether the queue drained.
    pub fn settle(&mut self, budget: Duration) -> bool {
        self.settle_budgeted(Instant::now(), budget, &mut Default::default());
        !self.has_pending_batch()
    }

    /// Drain FIFO work against the same deadline as incoming terrain. This path never
    /// changes cube residency, so a readiness check may be applied immediately.
    pub(super) fn settle_budgeted(
        &mut self,
        frame_start: Instant,
        budget: Duration,
        stats: &mut super::streaming::SettleStats,
    ) {
        let start = Instant::now();
        let mut now = start;
        while now - frame_start < budget && !self.settle.is_empty() {
            let before = now;
            for _ in 0..32 {
                let Some(p) = self.settle.pop_front() else { break };
                // Removal and immediate edits can leave cancelled positions in the queue.
                let Some(air) = self.batch_settling.remove(&p) else { continue };
                stats.cubes += 1;
                if air {
                    self.mark_shown(p);
                } else {
                    let known = self.neighbors_known(p);
                    cause(4, || self.bump(p));
                    self.set_ready(p, known);
                }
            }
            now = Instant::now();
            stats.longest = stats.longest.max(now - before);
        }
        stats.elapsed += now - start;
        stats.pending = self.batch_settling.len();
    }

    /// Versions come from one counter so a mesh job of a removed cube can never match a new cube
    /// at the same position (dimension change).
    /// Marks it dirty, for a job of a new version.
    fn bump(&mut self, pos: IVec3) {
        if let Some(s) = self.cubes.get_mut(&pos) {
            let k = BUMP_CAUSE.with(|c| c.get());
            MARKS[k].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            BUMPS.with(|b| {
                let mut b = b.borrow_mut();
                b.0[k] += 1;
                b.1[k] = Some(pos);
            });
            self.next_version += 1;
            (s.version, s.dirty) = (self.next_version, true);
            if s.shown {
                let now = std::time::Instant::now();
                self.settling
                    .entry(pos)
                    .and_modify(|t| t.1 = now)
                    .or_insert((now, now));
            }
        }
    }

    /// Remeshes the cubes of `mask` around `pos` (`cube::around_mask`); in a batch once at its
    /// end (a crater's cubes touch each neighbor up to 27 times).
    fn touch(&mut self, pos: IVec3, mask: u32) {
        if let Some(b) = &mut self.open {
            b.touched.push((pos, mask));
            return;
        }
        for n in around(pos, mask) {
            if self.cubes.contains_key(&n) {
                self.bump(n);
                self.refresh(n);
            }
        }
    }

    /// `around`: the cubes around it not to wait for.
    pub fn insert(&mut self, pos: IVec3, cube: Arc<Cube>, around: super::terrain::Around) {
        // chiacraft (L2): the first time it came; sent again (its light) it waited no longer.
        super::cube_times::stamp_first(pos, super::cube_times::Stage::Taken);
        self.glow.changed(pos);
        self.index_exhaust(pos, &cube);
        let wired = self.has_wire(&cube);
        self.wire_seen |= wired;
        if wired || self.wire_around(pos) {
            self.wire_dirty.insert(pos);
        }
        let (hidden, sky) = (around.hidden, around.sky);
        let col = IVec2::new(pos.x, pos.z);
        let mut fresh = false;
        let column = self.columns.entry(col).or_insert_with(|| {
            fresh = true;
            Column { biomes: None, cubes: 0, unshown: 0, base_y: pos.y.saturating_sub(32), present: 0 }
        });
        if fresh && tints_cleared() {
            self.tints_new.push(col);
        }
        // A server cube supersedes a client guess. Outside an import's vertical range even
        // server cubes use generated biomes. Allow those as a fallback only, so flying up
        // and back down cannot recolour a whole column as its sky cubes arrive.
        let authoritative = around.from_server
            && (crate::chiacraft::mc_import::in_import_height(pos.y) || !super::lod::imported(self.dim));
        if fresh || (cube.biomes.is_some() && (column.biomes.is_none() || authoritative && column.biomes != cube.biomes)) {
            column.biomes = cube.biomes.clone();
            for dz in -1..=1 {
                for dx in -1..=1 {
                    self.tints_dirty.insert(col + IVec2::new(dx, dz));
                }
            }
        }
        match self.cubes.entry(pos) {
            std::collections::hash_map::Entry::Vacant(e) => {
                self.next_rev += 1;
                e.insert(Slot { cube, version: 0, hidden, sky, dirty: false, shown: false, rev: self.next_rev, stamp: self.next_rev });
                self.changed_columns.insert(col);
                if let Some(b) = &mut self.open {
                    b.fresh.push(pos);
                }
                let c = self.columns.get_mut(&col).unwrap();
                c.present |= c.bit(pos.y);
                c.cubes += 1;
                c.unshown += 1;
                cause(1, || self.touch(pos, ALL_AROUND));
            }
            std::collections::hash_map::Entry::Occupied(mut e) => {
                let s = e.get_mut();
                let fresh_hidden = std::mem::replace(&mut s.hidden, hidden) != hidden;
                let fresh_hidden = (std::mem::replace(&mut s.sky, sky) != sky) | fresh_hidden;
                let old = std::mem::replace(&mut s.cube, cube);
                self.next_rev += 1;
                s.stamp = self.next_rev;
                if !s.cube.same_blocks(&old) {
                    s.rev = self.next_rev;
                }
                if fresh_hidden {
                    cause(2, || self.touch(pos, ALL_AROUND));
                } else if let Some(b) = &mut self.open {
                    b.update = true;
                    b.resent.push((pos, old));
                } else if let Some(mask) = self.cubes[&pos].cube.changed_around(&old) {
                    note_light_only(&self.cubes[&pos].cube, &old, mask);
                    cause(3, || self.touch(pos, mask));
                }
            }
        }
    }

    fn has_wire(&self, cube: &Cube) -> bool {
        crate::wire::has_wire(crate::content::content(), cube)
    }

    fn index_exhaust(&mut self, cube_pos: IVec3, cube: &Cube) {
        let c = content();
        if !cube.palette().iter().any(|&state| emits_exhaust(c, state)) {
            self.exhaust.remove(&cube_pos);
            return;
        }
        let cells = self.exhaust.entry(cube_pos).or_default();
        cells.clear();
        for i in 0..crate::world::cube::VOLUME {
            if emits_exhaust(c, cube.get(i)) {
                let p = crate::world::cube::offset(i);
                cells.push((cube_pos << 4) + p);
            }
        }
    }

    pub(super) fn exhausts(&self, eye: glam::DVec3, range: f64) -> impl Iterator<Item = (IVec3, crate::content::Signal)> + '_ {
        let c = content();
        self.exhaust
            .iter()
            .filter(move |(at, _)| {
                let min = (**at << 4i32).as_dvec3();
                let nearest = eye.clamp(min, min + glam::DVec3::splat(16.0));
                eye.distance_squared(nearest) < range * range
            })
            .flat_map(|(_, cells)| cells)
            .map(|&p| (p, c.states[self.block(p) as usize].signal))
    }

    /// Whether this cube or one next to it has wire. Most worlds have none, and asking for all the
    /// neighbors of each cube coming and going was a tenth of a frame while flying.
    fn wire_around(&self, pos: IVec3) -> bool {
        if !self.wire_seen {
            return false;
        }
        std::iter::once(IVec3::ZERO)
            .chain(crate::world::DIRS)
            .any(|d| {
                self.cubes
                    .get(&(pos + d))
                    .is_some_and(|s| self.has_wire(&s.cube))
            })
    }

    pub fn remove(&mut self, pos: IVec3) {
        self.batch_settling.remove(&pos);
        self.exhaust.remove(&pos);
        if self.wire_around(pos) {
            self.wire_dirty.insert(pos);
        }
        self.settling.remove(&pos);
        self.held.remove(&pos);
        if let Some(slot) = self.cubes.remove(&pos) {
            self.next_rev += 1;
            let was_shown = slot.shown;
            self.unloaded.push(slot);
            let col = IVec2::new(pos.x, pos.z);
            if let Some(c) = self.columns.get_mut(&col) {
                c.present &= !c.bit(pos.y);
                c.cubes -= 1;
                c.unshown = c.unshown.saturating_sub(u32::from(!was_shown));
                if c.cubes == 0 {
                    self.columns.remove(&col);
                    // Unloading changes the blend at adjacent edges as well.
                    for z in -1..=1 {
                        for x in -1..=1 {
                            self.tints_dirty.insert(col + IVec2::new(x, z));
                        }
                    }
                }
            }
            self.ready.remove(&pos);
            self.removed.push(pos);
            self.changed_columns.insert(col);
            for n in around(pos, ALL_AROUND) {
                if n != pos && self.ready.contains(&n) {
                    self.refresh(n);
                }
            }
        }
    }

    pub fn has_wire_dirty(&self) -> bool {
        !self.wire_dirty.is_empty()
    }

    pub fn take_wire_dirty(&mut self) -> Vec<IVec3> {
        self.wire_dirty.drain().collect()
    }

    pub fn set_block(&mut self, p: IVec3, state: u32) {
        self.set_block_lit(p, state, true);
    }

    /// chiacraft (light-load): `relight` false when the server sends the light it made.
    fn set_block_lit(&mut self, p: IVec3, state: u32, relight: bool) {
        let cp = cube_of(p);
        self.glow.changed(cp);
        let Some(slot) = self.cubes.get_mut(&cp) else { return };
        // The shape of wire near it may depend on it, if it is more than a gate going on or off.
        let c = crate::content::content();
        let previous = slot.cube.get(local_index(p));
        let (old, new) = (&c.states[previous as usize], &c.states[state as usize]);
        match (emits_exhaust(c, previous), emits_exhaust(c, state)) {
            (false, true) => self.exhaust.entry(cp).or_default().push(p),
            (true, false) => {
                if let std::collections::hash_map::Entry::Occupied(mut entry) = self.exhaust.entry(cp) {
                    entry.get_mut().retain(|&cell| cell != p);
                    if entry.get().is_empty() {
                        entry.remove();
                    }
                }
            }
            _ => {}
        }
        let wire = weft_abi::signal_kind::WIRE;
        self.wire_seen |= new.signal.kind == wire;
        if !crate::wire::same_shape(old, new) && (old.signal.kind == wire || new.signal.kind == wire || self.wire_around(cp)) {
            self.wire_dirty.insert(cp);
        }
        let Some(slot) = self.cubes.get_mut(&cp) else { return };
        let was = Arc::make_mut(&mut slot.cube).set(local_index(p), state);
        self.next_rev += 1;
        (slot.rev, slot.stamp) = (self.next_rev, self.next_rev);
        if let Some(b) = &mut self.open {
            b.update = true;
        }
        let l = p & 15;
        cause(5, || self.touch(cp, around_mask(l.x, l.y, l.z)));
        if relight {
            self.relight_at(p, Some(was));
        }
    }

    /// chiacraft (light-load): the server's light of cells of cube `cp` (`ToClient::Blocks::light`);
    /// the cubes those cells border are drawn again, not all 27.
    fn take_light(&mut self, cp: IVec3, cells: &[(u16, u32)]) {
        let Some(slot) = self.cubes.get_mut(&cp) else { return };
        let mut mask = 0;
        let cube = Arc::make_mut(&mut slot.cube);
        for &(i, l) in cells {
            if cube.light(i as usize) != l {
                cube.set_light(i as usize, l);
                let o = crate::world::cube::offset(i as usize);
                mask |= around_mask(o.x, o.y, o.z);
            }
        }
        if mask == 0 {
            return;
        }
        self.next_rev += 1;
        (slot.rev, slot.stamp) = (self.next_rev, self.next_rev);
        if let Some(b) = &mut self.open {
            b.update = true;
        }
        cause(7, || self.touch(cp, mask));
    }

    /// chiacraft (G1): phase B's cells for the cube at `pos` (`phase_b`), where it still holds what it
    /// held. The light is the same (`phase_b` sends anything else whole). Meshed again only when a
    /// changed cell or one of the 26 round it isn't opaque, or is in a cube not here (a face toward
    /// it may be drawn for now): an ore inside the rock changes nothing seen.
    pub fn swap(&mut self, pos: IVec3, cells: &[super::phase_b::SwapCell]) {
        let c = content();
        let Some(slot) = self.cubes.get_mut(&pos) else { return };
        let mut set = Vec::new();
        for &(i, was, now) in cells {
            if slot.cube.get(i as usize) == was {
                set.push((i, was, now));
            }
        }
        if set.is_empty() {
            return;
        }
        let cube = Arc::make_mut(&mut slot.cube);
        for &(i, _, now) in &set {
            cube.set(i as usize, now);
        }
        let opaque = |s: u32| s != u32::MAX && c.tight[s as usize].flags & weft_abi::block_flags::OPAQUE != 0;
        // A neighbor not here yet draws this cube again when it comes (`insert` touches all round
        // it), with the swap in: it needs no mesh now.
        let hides = |s: u32| s == u32::MAX || opaque(s);
        let shows: Vec<IVec3> = set
            .iter()
            .map(|&(i, ..)| pos * 16 + crate::world::cube::offset(i as usize))
            .zip(&set)
            .filter(|&(p, &(_, was, now))| {
                !opaque(was)
                    || !opaque(now)
                    || (0..27)
                        .filter(|&k| k != 13)
                        .any(|k| !hides(self.block(p + crate::world::cube::around(k))))
            })
            .map(|(p, _)| p)
            .collect();
        if shows.is_empty() {
            return;
        }
        super::cube_times::PHASE_B_REMESHED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.next_rev += 1;
        if let Some(slot) = self.cubes.get_mut(&pos) {
            (slot.rev, slot.stamp) = (self.next_rev, self.next_rev);
        }
        if let Some(b) = &mut self.open {
            b.update = true;
        }
        for p in shows {
            let l = p & 15;
            cause(6, || self.touch(pos, around_mask(l.x, l.y, l.z)));
        }
    }

    /// Cubes whose light the client changed, to draw again.
    pub(super) fn relit(&mut self, changed: Vec<IVec3>) {
        for n in changed {
            self.next_rev += 1;
            if let Some(slot) = self.cubes.get_mut(&n) {
                (slot.rev, slot.stamp) = (self.next_rev, self.next_rev);
            }
            cause(7, || self.touch(n, ALL_AROUND));
        }
    }

    /// What else is in the cell at `p`.
    pub fn extras(&self, p: IVec3) -> &[u32] {
        &self.layout(p).extras
    }

    pub fn layout(&self, p: IVec3) -> &CellLayout {
        self.cubes
            .get(&cube_of(p))
            .map_or(&crate::world::placement::EMPTY_LAYOUT, |slot| slot.cube.layout(local_index(p)))
    }

    /// What else is in the cell at `p` is now `extras`.
    pub fn set_layout(&mut self, p: IVec3, layout: CellLayout) {
        self.set_layout_lit(p, layout, true);
    }

    fn set_layout_lit(&mut self, p: IVec3, layout: CellLayout, relight_ok: bool) {
        let cp = cube_of(p);
        self.glow.changed(cp);
        let Some(slot) = self.cubes.get_mut(&cp) else { return };
        if slot.cube.layout(local_index(p)) == &layout {
            return;
        }
        let c = content();
        let i = local_index(p);
        let relight = !slot
            .cube
            .light_material(c, i)
            .same_light(&layout.light(c, slot.cube.get(i)));
        let wire = |s: u32| c.states[s as usize].signal.kind == weft_abi::signal_kind::WIRE;
        let main = slot.cube.get(local_index(p));
        let wires = slot
            .cube
            .layout(local_index(p))
            .residents(main)
            .chain(layout.residents(main))
            .any(|v| wire(v.state));
        self.wire_seen |= wires;
        if self.wire_seen {
            self.wire_dirty.insert(cp);
        }
        Arc::make_mut(&mut slot.cube).set_layout(local_index(p), layout);
        self.next_rev += 1;
        (slot.rev, slot.stamp) = (self.next_rev, self.next_rev);
        let l = p & 15;
        cause(8, || self.touch(cp, around_mask(l.x, l.y, l.z)));
        if relight && relight_ok {
            self.relight_at(p, None);
        }
    }

    fn relight_at(&mut self, pos: IVec3, old: Option<u32>) {
        use crate::world::light::{self, Sky};
        let c = content();
        let sky = Sky::local(self.bounded, c.dims[self.dim as usize].sky_light);
        let changed = light::relight(&mut LitCubes(&mut self.cubes), c, sky, &self.body_glow, pos, old);
        self.relit(changed);
    }

    /// One block of the cell at `p` becomes another state, as the server does it (`Dim::replace_part`):
    /// what the client shows of breaking it, not waiting to hear.
    pub fn replace_part(&mut self, p: IVec3, old: u32, new: u32) {
        let c = content();
        let is_liquid = |s: u32| c.states[s as usize].liquid.is_some();
        let was = self.block(p);
        let Some((main, extras)) = crate::world::cube::cell_after(was, self.extras(p), old, new, is_liquid) else { return };
        if main != was {
            self.set_block(p, main);
        }
        self.set_layout(p, CellLayout { extras, ..CellLayout::EMPTY });
    }

    /// Remeshes every cube, e.g. after textures were reloaded.
    pub fn remesh_all(&mut self) {
        let all: Vec<IVec3> = self.cubes.keys().copied().collect();
        for p in all {
            cause(9, || self.touch(p, 1 << 13));
        }
    }

    /// Every biome's tint colors from now on (`tints`, empty or of the wrong length: the
    /// content's); every column is blended again.
    pub fn set_tints(&mut self, tints: Vec<u32>) {
        let c = content();
        let ok = !c.biomes.is_empty() && tints.len() == c.biomes.len() * c.tint_kinds.len();
        let tints = ok.then_some(tints);
        if tints != self.tints {
            self.tints = tints;
            self.tints_changed = true;
            self.retint_all();
        }
    }

    /// Every biome's tint colors, biome by biome: the mod's or the content's.
    pub fn biome_tints(&self) -> Vec<u32> {
        let c = content();
        match &self.tints {
            Some(t) => t.clone(),
            None if c.biomes.is_empty() => c.tint_kinds.iter().map(|k| k.1).collect(),
            None => c
                .biomes
                .iter()
                .flat_map(|b| b.tints.iter().copied())
                .collect(),
        }
    }

    /// Biome `biome`'s color of tint kind `kind` now: the mod's (`set_tints`) or the content's.
    pub fn biome_tint(&self, biome: u32, kind: u32) -> Option<u32> {
        let c = content();
        let kinds = c.tint_kinds.len();
        match &self.tints {
            Some(t) => t.get(biome as usize * kinds + kind as usize).copied(),
            None => c
                .biomes
                .get(biome as usize)
                .and_then(|b| b.tints.get(kind as usize))
                .copied(),
        }
    }

    pub fn retint_all(&mut self) {
        self.tints_dirty.extend(self.columns.keys().copied());
    }

    /// Recomputes the blended colors of columns whose biomes or neighbors changed. Only columns
    /// at most `reach` from `center` are done: the GPU keeps a window of 2 reach + 1 columns, and
    /// cubes of an area the player just left would overwrite the ones around them.
    pub(super) fn take_tints(
        &mut self,
        center: IVec2,
        reach: i32,
        paced: bool,
        stats: &mut super::streaming::Uploads,
        mut upload: impl FnMut(TintUpdate, &mut super::streaming::Uploads),
    ) {
        let start = Instant::now();
        let budget = Duration::from_secs_f64(super::streaming::setting("core:stream_tint_ms", 0.5) / 1000.0);
        let cap = super::streaming::setting("core:stream_tint_kib", 256.0) as usize * 1024;
        // A resident edit may write both water and previous vegetation.
        let max_write = (256 * content().tint_kinds.len() + 259 + 514 + 1) * 4;
        let mut write = |update, stats: &mut super::streaming::Uploads| {
            let t0 = Instant::now();
            upload(update, stats);
            stats.write_ns += t0.elapsed().as_nanos();
        };
        if !tint_thread() {
            // As before: the frame thread blends on the shared pool and waits for it.
            if let Some(w) = self.tint_worker.take() {
                self.tints_dirty.extend(
                    (w.out > 0)
                        .then(|| self.columns.keys().copied())
                        .into_iter()
                        .flatten(),
                );
            }
        } else if self.tint_worker.is_none() {
            self.tint_worker = TintWorker::start();
        }
        let in_reach = |c: IVec2| (c - center).abs().max_element() <= reach;
        // chiacraft (lod-flight, 12-07, review #10): a new column's slot zeroed first, so its blocks take
        // their biome's own color (`tint_color`'s table) until the blend comes, not the colors of a column
        // from the far side of the view that had the slot (a color pop at the cube front, and after a
        // teleport). Blends that come this frame are uploaded after it.
        if !self.tints_new.is_empty() {
            let mut clear = Vec::new();
            self.tints_new.retain(|&c| {
                if !self.columns.contains_key(&c) {
                    return false;
                }
                if !in_reach(c) {
                    return true;
                }
                clear.push(c);
                false
            });
            if !clear.is_empty() {
                write(TintUpdate::Clear(clear), stats);
            }
        }
        // chiacraft (tint-stall, 12-06): what the tints thread blended since. One that left the
        // window meanwhile would land on another column's slot: it is blended again when back.
        if let Some(w) = &mut self.tint_worker {
            // Leave excess results in the bounded-by-outstanding channel.
            // Permit one result even after a large set of mandatory clears.
            let mut drained = 0;
            while !paced || drained == 0 || (start.elapsed() < budget && stats.bytes + max_write <= cap) {
                let Ok((col, generation, t)) = w.rx.try_recv() else { break };
                drained += 1;
                w.out -= 1;
                if generation != self.tint_gen {
                    stats.stale += 1;
                    continue;
                }
                w.pending.remove(&col);
                if !self.columns.contains_key(&col) || self.tints_dirty.contains(&col) {
                    stats.stale += 1;
                } else if in_reach(col) {
                    write(TintUpdate::Blend(col, t), stats);
                } else {
                    self.tints_dirty.insert(col);
                }
            }
        }
        let room = match &self.tint_worker {
            // Bound the worker lead as well as the drain, so old snapshots
            // cannot fill dozens of frames ahead of new near columns.
            Some(w) if paced => TINTS_OUT.min(3 * (cap / max_write).max(1)).saturating_sub(w.out),
            Some(w) => TINTS_OUT.saturating_sub(w.out),
            None if paced => TINTS_PER_FRAME.min((cap.saturating_sub(stats.bytes) / max_write).max(1)),
            None => TINTS_PER_FRAME,
        };
        let worker = &self.tint_worker;
        let columns = &self.columns;
        self.tints_dirty.retain(|c| columns.contains_key(c));
        let mut cols: Vec<IVec2> = self
            .tints_dirty
            .iter()
            .copied()
            .filter(|&c| in_reach(c) && worker.as_ref().is_none_or(|w| !w.pending.contains(&c)))
            .collect();
        // chiacraft (lod-flight, 12-07, review #10): nearest the player first (they were sent in hash order).
        if cols.len() > room && tints_cleared() {
            let d = |c: &IVec2| (*c - center).abs().max_element();
            cols.select_nth_unstable_by_key(room, d);
        }
        cols.truncate(room);
        for c in &cols {
            self.tints_dirty.remove(c);
        }
        if cols.is_empty() {
            stats.pending = worker.as_ref().map_or(0, |w| w.out);
            return;
        }
        let tints = self.tints.as_ref().map(|t| Arc::new(t.clone()));
        let generation = self.tint_gen;
        let job = |c: IVec2| -> TintJob {
            let around = std::array::from_fn(|i| {
                columns
                    .get(&(c + IVec2::new(i as i32 % 3 - 1, i as i32 / 3 - 1)))
                    .map(|col| col.biomes.clone())
            });
            (c, generation, around, tints.clone())
        };
        match &mut self.tint_worker {
            Some(w) => {
                for c in cols {
                    if w.tx.send(job(c)).is_ok() {
                        w.pending.insert(c);
                        w.out += 1;
                    } else {
                        self.tints_dirty.insert(c);
                    }
                }
                stats.pending = w.out;
            }
            None => {
                let jobs: Vec<TintJob> = cols.into_iter().map(job).collect();
                let done: Vec<_> = jobs.into_par_iter()
                    .map(|(c, _, around, t)| (c, blend_tints(&around, t.as_deref().map(|t| t.as_slice()))))
                    .collect();
                for (c, t) in done {
                    write(TintUpdate::Blend(c, t), stats);
                }
            }
        }
    }

    /// `u32::MAX` when not loaded.
    pub fn block(&self, p: IVec3) -> u32 {
        self.cubes
            .get(&cube_of(p))
            .map_or(u32::MAX, |s| s.cube.get(local_index(p)))
    }

    /// The block, `None` while its cube has not arrived; outside the dimension's height there are
    /// no cubes, only air.
    pub fn seen(&self, p: IVec3) -> u32 {
        let main = self.block(p);
        if main == AIR { self.layout(p).covers.first().map_or(AIR, |v| v.state) } else { main }
    }

    pub fn block_or_air(&self, p: IVec3) -> Option<u32> {
        let s = self.block(p);
        if s != u32::MAX {
            return Some(s);
        }
        let def = &crate::content::content().dims[self.dim as usize];
        let y = p.y >> 4;
        (y < def.min_cube_y || y > def.max_cube_y).then_some(crate::content::AIR)
    }

    pub fn light(&self, p: IVec3) -> u32 {
        self.light_loaded(p).unwrap_or(15)
    }

    /// `light` for what asks whether there is anything there at all.
    pub fn light_loaded(&self, p: IVec3) -> Option<u32> {
        self.cubes
            .get(&cube_of(p))
            .map(|s| s.cube.light(local_index(p)))
    }

    /// The cells moving bodies light and a count of their changes.
    pub fn body_glow(&self) -> (&FxHashMap<IVec3, [u8; 3]>, u64) {
        (&self.body_glow, self.body_glow_epoch)
    }

    pub fn body_glow_changed(&mut self, cells: Vec<(IVec3, [u8; 3])>) {
        self.body_glow_epoch += 1;
        for (p, v) in cells {
            if v == [0; 3] {
                self.body_glow.remove(&p);
            } else {
                self.body_glow.insert(p, v);
            }
        }
    }

    /// Starts meshing jobs for dirty cubes nearest to `center` first.
    pub fn schedule_meshing(&mut self, center: IVec3, max_in_flight: usize) {
        // chiacraft: fast leaves switched (`core:fast_leaves`, base's Phone preset): every cube
        // meshed again, its leaves in their new layer.
        let fast = crate::app::api::fast_leaves();
        if self.fast_leaves != fast {
            self.fast_leaves = fast;
            self.remesh_all();
        }
        if self.ready.is_empty() {
            return;
        }
        let mut start = Vec::new();
        for dz in -URGENT..=URGENT {
            for dy in -URGENT..=URGENT {
                for dx in -URGENT..=URGENT {
                    let p = center + IVec3::new(dx, dy, dz);
                    if self.ready.contains(&p) && !self.in_flight.contains(&p) {
                        start.push(p);
                    }
                }
            }
        }
        count_jobs(&self.cubes, &start, 0);
        self.start_jobs(start, true);
        // Then updates of what is on screen, oldest first: a batch held for a cube at the back
        // of a long queue would hold everything it came with.
        let mut take = max_in_flight.saturating_sub(self.in_flight.len());
        let mut start = FxHashSet::default();
        // chiacraft (mesh-once): a drawn cube marked again away from the player waits out the
        // window here too (the server's resends come as edits, and meshing them at once undid it).
        let (settle, now) = (remesh_settle(), Instant::now());
        let settling = &self.settling;
        let waits = |p: &IVec3| {
            !settle.is_zero()
                && (*p - center).abs().max_element() > URGENT
                && settling
                    .get(p)
                    .is_some_and(|&(first, last)| now - last < settle && now - first < settle * 4)
        };
        // chiacraft (n1-front-edge, 12-09, `core:batch_first_now`): not in a batch holding a cube's first
        // mesh. A round with a server block change and a cube sent again is held whole, and it carries
        // the cubes ahead of a flight too; its new cubes' finished meshes waited there for neighbours
        // marked again to settle (up to 4 x 200 ms), and the far tile stood in for those columns
        // (tfallFF f84-112: 4 columns 110 b ahead drawn by the far tile, 161 cubes held in batches).
        let first_now = batch_first_now();
        'batches: for b in &self.batches {
            let hurry = first_now && b.first;
            for p in &b.members {
                if take == 0 {
                    break 'batches;
                }
                if self.ready.contains(p) && !self.in_flight.contains(p) && (hurry || !waits(p)) && start.insert(*p) {
                    take -= 1;
                }
            }
        }
        let start: Vec<IVec3> = start.into_iter().collect();
        count_jobs(&self.cubes, &start, 1);
        self.start_jobs(start, true);
        if self.in_flight.len() >= max_in_flight {
            return;
        }
        // chiacraft (near-order, LOD code review #3, `core:mesh_lead_order`): near cubes meshed by
        // the same one score as the finish queue (distance to the stretch from the camera to the
        // lead point, `terrain_gpu::cube_score`) plus their height off the camera's, so at speed
        // the cubes ahead go before the ones beside and behind. Sorted again also when the lead
        // point moved a cube. Off: plain distance from the player, as before.
        let lead = mesh_lead_order() && !self.bounded;
        let points = if lead { super::lod::ahead::points() } else { Default::default() };
        let moved = (center - self.order_center).abs().max_element() > 1 || (lead && self.order_points.1.distance(points.1) > 16.0);
        if moved || self.order.is_empty() || self.ready.len() > self.order_size + self.order_size / 4 + 64 {
            // chiacraft (M0, `core:load_times`): how often the order is sorted again, over how many.
            let _sorting = super::cube_times::on().then(|| SortTimer(std::time::Instant::now(), self.ready.len()));
            self.order.clear();
            // chiacraft (mesh-once): not what waits in `held`.
            let held = &self.held;
            self.order
                .extend(self.ready.iter().filter(|p| !held.contains(p)).copied());
            // This sort gates frame submission. The global pool can be busy
            // generating terrain, especially just after a fast turn. Compute
            // each lead score once and keep the ordering on this thread.
            let _sort = crate::diag::part("schedule meshing: order");
            if lead {
                self.order.sort_by_cached_key(|p| {
                    std::cmp::Reverse(super::terrain_gpu::cube_score(*p, points) + 16 * (p.y - center.y).abs() as i64)
                });
            } else {
                self.order
                    .sort_unstable_by_key(|p| std::cmp::Reverse((*p - center).length_squared()));
            }
            (self.order_center, self.order_size, self.order_points) = (center, self.ready.len(), points);
        }
        let mut take = max_in_flight - self.in_flight.len();
        let mut start = Vec::with_capacity(take.min(self.ready.len()));
        let settle = remesh_settle();
        let now = std::time::Instant::now();
        // Drawn cubes marked again wait in `held`, apart from the order: kept in it they never let
        // it run empty, so new cubes ready to mesh waited for the next sort (c22: near cubes'
        // ready-to-mesh p50 18 -> 60 ms). One goes once no mark came for `settle`, or at 4x that,
        // ahead of the order as it did there: given only the room first meshes leave, they all
        // waited for the cap while neighbours still came, and the join meshed as much as at 0
        // (c24).
        if !settle.is_zero() && !self.held.is_empty() && take > 0 {
            // Those whose wait is over go nearest the stretch from the camera to the lead point
            // first (the finish queue's score; manager 12-07): a cap of `take` reached in the
            // set's own order let the cubes ahead wait for the next frame.
            let points = super::lod::ahead::points();
            let (ready, in_flight, settling) = (&self.ready, &self.in_flight, &self.settling);
            let mut due = std::mem::take(&mut self.held_due);
            due.clear();
            self.held.retain(|&pos| {
                let live = ready.contains(&pos) && !in_flight.contains(&pos);
                let Some(&(first, last)) = settling.get(&pos).filter(|_| live) else { return false };
                if now - last >= settle || now - first >= settle * 4 {
                    due.push((super::terrain_gpu::cube_score(pos, points), pos));
                }
                true
            });
            if due.len() > take {
                due.select_nth_unstable_by_key(take, |d| d.0);
                due.truncate(take);
            }
            due.sort_unstable_by_key(|d| d.0);
            for &(_, pos) in &due {
                let &(_, last) = &self.settling[&pos];
                let quiet = now - last >= settle;
                JOBS[6 + usize::from(!quiet)].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.held.remove(&pos);
                start.push(pos);
                take -= 1;
            }
            self.held_due = due;
        }
        while take > 0 {
            let Some(pos) = self.order.pop() else { break };
            if self.ready.contains(&pos) && !self.in_flight.contains(&pos) {
                if !settle.is_zero() && self.settling.contains_key(&pos) {
                    self.held.insert(pos);
                    continue;
                }
                start.push(pos);
                take -= 1;
            }
        }
        count_jobs(&self.cubes, &start, 2);
        self.start_jobs(start, false);
    }

    /// `urgent`: around the player or edits, meshed apart from the loading queue (thousands long).
    fn start_jobs(&mut self, start: Vec<IVec3>, urgent: bool) {
        if start.is_empty() {
            return;
        }
        // chiacraft (remesh probe, 12-10): each job by first mesh or again, and where it lies.
        let probe_points = super::lod::ahead::points();
        for pos in &start {
            let again = self.cubes.get(pos).is_some_and(|s| s.shown);
            mesh_probe::started(again, mesh_probe::zone(*pos, probe_points));
        }
        for pos in &start {
            self.settling.remove(pos);
            self.held.remove(pos);
            if let Some(s) = self.cubes.get_mut(pos) {
                s.dirty = false;
            }
            self.ready.remove(pos);
            self.in_flight.insert(*pos);
        }
        // A synchronous join on the shared generation pool can stall an
        // entire flight frame. Gather ordinary streaming batches locally.
        // Retain parallel gathering for large initial loads at rest.
        let gather_timer = crate::diag::part("schedule meshing: neighbors");
        let (cubes, glow) = (&self.cubes, &self.glow);
        let gather = |&pos: &IVec3| {
            let around = std::array::from_fn(|i| {
                cubes
                    .get(&(pos + crate::world::cube::around(i as i32)))
                    .map(|s| s.cube.clone())
            });
            let s = &cubes[&pos];
            MeshInput {
                pos,
                around,
                version: s.version,
                hidden: s.hidden,
                glow: glow_around(glow, pos),
                again: s.shown,
            }
        };
        let jobs: Vec<MeshInput> = if start.len() < 8 * PAR_MIN || super::lod::ahead::speed() > 20.0 {
            start.iter().map(gather).collect()
        } else {
            start.par_iter().with_min_len(PAR_MIN).map(gather).collect()
        };
        drop(gather_timer);
        // Structures (`bounded`) are meshed around their own origin: their own order, as before.
        let lead = mesh_lead_order() && !self.bounded;
        let points = if lead && !urgent { super::lod::ahead::points() } else { Default::default() };
        let _dispatch = crate::diag::part("schedule meshing: dispatch");
        let pool = if urgent { crate::meshing_urgent() } else { crate::meshing() };
        let context = MeshContext {
            tx: if urgent { self.tx.clone() } else { self.loading.0.clone() },
            filler: self.filler,
            ctm: super::ctm::current(),
            busy: if urgent { super::cube_times::MESH_URGENT } else { super::cube_times::MESH },
        };
        if urgent || !lead {
            // Preserve the separate edit pool. Split the work there, outside
            // the render thread, without joining the pool from this frame.
            pool.spawn_fifo(move || jobs.into_par_iter().for_each(|job| context.run(job)));
            return;
        }

        // Publish once per batch. The frame never takes the priority heap
        // lock, even when workers are rescoring a long queue after a turn.
        let count = jobs.len();
        let first = MESH_SEQ.fetch_add(count as u64, std::sync::atomic::Ordering::Relaxed);
        MESH_INBOX.0.send(MeshBatch { jobs, context: Arc::new(context), points, first }).expect("static mesh inbox");
        // Each batch contributes exactly count pops. They are interchangeable:
        // a worker already running can pick a newer, closer cube immediately.
        pool.spawn_fifo(move || {
            (0..count).into_par_iter().with_min_len(4).for_each(|_| {
                let job = next_mesh();
                job.context.run(*job.input);
            });
        });
    }

    /// Finished meshes that are still current, those of a batch once it is complete: the ones
    /// to show now (batches of edits, cubes near `center`), and the rest.
    pub fn take_meshes(&mut self, center: IVec3) -> (Vec<MeshResult>, Vec<MeshResult>) {
        self.take_meshes_paced(center, false)
    }

    pub(super) fn waiting_meshes(&self) -> usize {
        self.loading.1.len()
    }

    pub(super) fn take_meshes_paced(&mut self, center: IVec3, paced: bool) -> (Vec<MeshResult>, Vec<MeshResult>) {
        let mut now = Vec::new();
        let mut near = Vec::new();
        let mut later = Vec::with_capacity(self.waiting_meshes().min(512));
        let began = Instant::now();
        let mut received = 0;
        // Empty cubes have no job. An older job for the same position
        // can still be in flight when the synchronous result arrives.
        let air = self.air_ready.drain(..).map(|(pos, version)| {
            (false, MeshResult { pos, version, mesh: Mesh::default(), upload: None, hash: 0 })
        });
        let urgent = self.rx.try_iter().map(|r| (true, r));
        let loading = &self.loading.1;
        let bulk = std::iter::from_fn(|| {
            // Deferred results retain their batch membership and in-flight slot.
            if paced && received > 0 && received % 32 == 0
                && (received >= 512 || began.elapsed() >= Duration::from_micros(350))
            {
                return None;
            }
            let r = loading.try_recv().ok()?;
            received += 1;
            Some((true, r))
        });
        for (worker, r) in air.chain(urgent).chain(bulk) {
            if worker {
                self.in_flight.remove(&r.pos);
            }
            let k = match self.cubes.get(&r.pos) {
                Some(s) if s.version == r.version => 1 + s.shown as usize,
                _ => 0,
            };
            MESHES[k].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if k == 0 {
                continue;
            }
            // Into the oldest batch waiting for it; the others stop waiting for it too.
            let mut into = None;
            for (i, b) in self.batches.iter_mut().enumerate() {
                if b.members.remove(&r.pos) && into.is_none() {
                    into = Some(i);
                }
            }
            match into {
                Some(i) => self.batches[i].results.push(r),
                None if (r.pos - center).abs().max_element() <= URGENT => near.push(r),
                None => later.push(r),
            }
        }
        // Complete once nothing it waits for can still come now (a cube waiting for a neighbor
        // that has not arrived is not waited for).
        let (ready, in_flight, cubes) = (&self.ready, &self.in_flight, &self.cubes);
        self.batches.retain_mut(|b| {
            b.members
                .retain(|p| ready.contains(p) || in_flight.contains(p));
            if !b.members.is_empty() && b.since.elapsed() < HOLD_MAX {
                return true;
            }
            now.extend(
                b.results
                    .drain(..)
                    .filter(|r| cubes.get(&r.pos).map(|s| s.version) == Some(r.version)),
            );
            false
        });
        self.took_batched = now.len();
        if now.is_empty() {
            return (near, later);
        }
        now.extend(near);
        (now, later)
    }

    /// Whether a finished mesh is still the newest for its cube.
    pub fn current(&self, r: &MeshResult) -> bool {
        self.cubes
            .get(&r.pos)
            .is_some_and(|s| s.version == r.version)
    }

    pub(super) fn mesh_pending(&self, pos: IVec3) -> bool {
        self.cubes.get(&pos).is_some_and(|slot| slot.dirty)
            || self.in_flight.contains(&pos)
            || self.batches.iter().any(|batch| {
                batch
                    .results
                    .iter()
                    .any(|mesh| mesh.pos == pos && self.current(mesh))
            })
    }

    /// Jobs running plus dirty cubes that could be meshed now (edge cubes wait for neighbors
    /// that may never come and are not counted).
    pub fn pending_meshes(&self) -> usize {
        self.ready.len() + self.in_flight.len()
    }

    /// chiacraft (ci-snow-load): `pending_meshes` of cubes not drawn yet (`Slot::shown`): what a
    /// world's first load waits on (`Running::load_state`). A cube already drawn and meshed again
    /// (snow building up near the player, a block placed) still shows its last mesh.
    pub fn first_meshes_pending(&self) -> usize {
        first_meshes(self.ready.iter().chain(self.in_flight.iter()).copied(), |p| self.shown(p))
    }

    /// chiacraft (v64-speed): `first_meshes_pending() > 0`, stopping at the first.
    pub fn any_first_meshes_pending(&self) -> bool {
        self.ready
            .iter()
            .chain(self.in_flight.iter())
            .any(|&p| !self.shown(p))
    }

    /// Whether a mesh of the cube at `p` has been drawn (or it is air).
    pub fn shown(&self, p: IVec3) -> bool {
        self.cubes.get(&p).is_some_and(|s| s.shown)
    }

    /// chiacraft (lodall, 12-07, `lod ahead` line): the near cubes' queues here: arrived and not
    /// settled yet, waiting to mesh, held to settle, meshing, meshed and held in a batch.
    pub fn near_queues(&self) -> [usize; 5] {
        let batched = self.batches.iter().map(|b| b.members.len()).sum();
        [self.settle.len(), self.ready.len(), self.held.len(), self.in_flight.len(), batched]
    }

    /// chiacraft (remesh probe, 12-10): first meshes not started yet ahead of the flight (in `ready`,
    /// not drawn): how many within 128 and within the ring, and the nearest; for `mesh_probe::line`.
    pub fn first_waiting_ahead(&self, ring: f64) -> (usize, usize, f64) {
        let pts = super::lod::ahead::points();
        let (mut near, mut in_ring, mut nearest) = (0, 0, f64::MAX);
        for p in &self.ready {
            if self.cubes.get(p).is_some_and(|s| s.shown) || mesh_probe::zone(*p, pts) == 3 {
                continue;
            }
            let c = glam::DVec2::new(p.x as f64 * 16.0 + 8.0, p.z as f64 * 16.0 + 8.0);
            let d = c.distance(pts.0);
            if d <= ring {
                in_ring += 1;
                near += usize::from(d <= 128.0);
                nearest = nearest.min(d);
            }
        }
        (near, in_ring, nearest)
    }

    /// chiacraft: `pending_meshes` in its parts (cubes waiting to mesh, meshing), with up to
    /// three of the waiting ones, for the slow-load log (`Running::log_slow_load`).
    pub fn mesh_backlog(&self) -> (usize, usize, Vec<IVec3>) {
        (self.ready.len(), self.in_flight.len(), self.ready.iter().take(3).copied().collect())
    }
}

/// How many of the cubes meshing or waiting to (`pending`, each once) were never drawn.
fn first_meshes(pending: impl Iterator<Item = IVec3>, shown: impl Fn(IVec3) -> bool) -> usize {
    let mut seen = FxHashSet::default();
    pending.filter(|&p| seen.insert(p) && !shown(p)).count()
}

/// chiacraft (ci-load): why cubes were marked for a new mesh, counted per cause on the thread that
/// owns the world, for the slow-load log (`Running::log_slow_load`): CI's testkit waited on
/// `world loaded` while the same few cubes near the player meshed again and again (12-01).
/// The last three are what the server sent (`note_received`), not marks.
pub const BUMP_CAUSES: [&str; 13] = [
    "other",
    "new cube",
    "resent hidden/sky",
    "resent blocks",
    "batch",
    "set_block",
    "swap",
    "relit",
    "layout",
    "remesh_all",
    "server sent a cube",
    "server sent a block",
    "server unloaded a cube",
];

/// chiacraft (n1-front-edge, 12-09): `core:batch_first_now` (on; 0 = as before), read once.
fn batch_first_now() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::try_by_name("core:batch_first_now").is_none_or(|id| crate::config::get(id) != 0.0))
}

/// chiacraft (mesh-once, 12-06): `core:remesh_settle_ms` (`ClientWorld::settling`; 0: at once, as before).
fn remesh_settle() -> std::time::Duration {
    let ms = crate::config::try_by_name("core:remesh_settle_ms").map_or(200.0, crate::config::get);
    std::time::Duration::from_secs_f64(ms.max(0.0) / 1000.0)
}

/// chiacraft (light-apart, measure): cube marks per cause since the start, never cleared, and in
/// `LIGHT_ONLY` cubes sent again with only their light changed and the marks they asked for (an
/// upper bound in a batch, where marks are merged), for the `mesh marks` line.
pub static MARKS: [std::sync::atomic::AtomicU64; 13] = [const { std::sync::atomic::AtomicU64::new(0) }; 13];
/// Meshes that came back: stale (the cube changed since), taken for a cube not drawn yet, taken
/// for one already drawn (meshed again).
pub static MESHES: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];
/// Mesh jobs started by path (near the player, an edit batch, the loading queue) and of those, for cubes
/// already drawn; the loading queue's, by why a settling cube went (quiet, the 4x cap).
pub static JOBS: [std::sync::atomic::AtomicU64; 8] = [const { std::sync::atomic::AtomicU64::new(0) }; 8];
fn count_jobs(cubes: &CubeSlots, start: &[IVec3], path: usize) {
    use std::sync::atomic::Ordering::Relaxed;
    JOBS[path].fetch_add(start.len() as u64, Relaxed);
    let shown = start
        .iter()
        .filter(|p| cubes.get(p).is_some_and(|s| s.shown))
        .count();
    JOBS[3 + path].fetch_add(shown as u64, Relaxed);
}
/// chiacraft (NU1, 12-11): `core:remesh_same`, read live: 1 hashes each finished mesh on its worker and
/// counts uploads of a cube whose new mesh is the one drawn already (`SAME`); 2 also skips them (the
/// GPU holds those very faces, quads, lights and bounds). 0, off: no hash.
pub(super) fn remesh_same() -> u32 {
    crate::config::try_by_name("core:remesh_same").map_or(0, |id| crate::config::get(id) as u32)
}

/// A finished mesh's hash over all it uploads, never 0 (0: none made).
fn mesh_hash(m: &Mesh) -> u64 {
    use std::hash::Hasher;
    let mut h = rustc_hash::FxHasher::default();
    for v in &m.faces {
        h.write_usize(v.len());
        h.write(bytemuck::cast_slice(v));
    }
    for v in &m.quads {
        h.write_usize(v.len());
        h.write(bytemuck::cast_slice(v));
    }
    h.write_usize(m.lights.len());
    h.write(bytemuck::cast_slice(&m.lights));
    for b in &m.bounds {
        h.write(bytemuck::cast_slice(b));
    }
    h.finish().max(1)
}

/// `core:remesh_same`'s counts since the start: cube uploads with a hash, of those the same as the
/// mesh drawn, and of those skipped (`mesh marks` line).
pub static SAME: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];
pub static LIGHT_ONLY: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

fn note_light_only(now: &Cube, old: &Cube, mask: u32) {
    if now.same_blocks(old) {
        use std::sync::atomic::Ordering::Relaxed;
        LIGHT_ONLY[0].fetch_add(1, Relaxed);
        LIGHT_ONLY[1].fetch_add(mask.count_ones() as u64, Relaxed);
    }
}

thread_local! {
    static BUMP_CAUSE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static BUMPS: std::cell::RefCell<([u64; 13], [Option<IVec3>; 13])> = const { std::cell::RefCell::new(([0; 13], [None; 13])) };
}

/// Runs `f` with its cube marks counted as `cause` (an index into `BUMP_CAUSES`).
fn cause<R>(cause: usize, f: impl FnOnce() -> R) -> R {
    let was = BUMP_CAUSE.with(|c| c.replace(cause));
    let r = f();
    BUMP_CAUSE.with(|c| c.set(was));
    r
}

/// Counts something the server sent (`k`: 10 a cube, 11 a block, 12 an unload) at `pos`.
pub fn note_received(k: usize, pos: IVec3) {
    BUMPS.with(|b| {
        let mut b = b.borrow_mut();
        b.0[k] += 1;
        b.1[k] = Some(pos);
    });
}

/// The cube marks by cause since the last call, with the last cube of each, then cleared.
pub fn take_bumps() -> ([u64; 13], [Option<IVec3>; 13]) {
    BUMPS.with(|b| std::mem::take(&mut *b.borrow_mut()))
}

/// Streaming a slab of cubes touches up to 27 overlapping neighbours each.
/// A view of 32 plus its border can span more than 64 cubes on any axis.
/// Use one 128-bit z row per (x, y), bounded to 256 KiB even across a
/// teleport. Small, scattered and partial updates use the general path.
fn compact_neighbors(touched: &[(IVec3, u32)]) -> Option<Vec<IVec3>> {
    if touched.len() < 32 {
        return None;
    }
    let (mut lo, mut hi) = (touched[0].0, touched[0].0);
    for &(p, mask) in touched {
        if mask != ALL_AROUND {
            return None;
        }
        lo = lo.min(p);
        hi = hi.max(p);
    }
    // Include the one-cube border on both sides. Check bounds before
    // subtraction so a wide batch can't overflow a signed coordinate.
    if lo.min_element() == i32::MIN || hi.max_element() == i32::MAX
        || hi.x.abs_diff(lo.x) > 125 || hi.y.abs_diff(lo.y) > 125 || hi.z.abs_diff(lo.z) > 125
    {
        return None;
    }
    let height = (hi.y - lo.y + 3) as usize;
    let mut rows = vec![0u128; (hi.x - lo.x + 3) as usize * height];
    for &(p, _) in touched {
        let d = p - lo;
        let mask = 7u128 << d.z;
        let base = d.x as usize * height + d.y as usize;
        for x in 0..3 {
            let at = base + x * height;
            rows[at] |= mask;
            rows[at + 1] |= mask;
            rows[at + 2] |= mask;
        }
    }
    let origin = lo - IVec3::ONE;
    let mut members = Vec::with_capacity(rows.iter().map(|row| row.count_ones() as usize).sum());
    for (i, mut row) in rows.into_iter().enumerate() {
        while row != 0 {
            members.push(origin + IVec3::new((i / height) as i32, (i % height) as i32, row.trailing_zeros() as i32));
            row &= row - 1;
        }
    }
    Some(members)
}

/// The cubes of `mask` around `pos` (`cube::around_mask`), loaded or not.
fn around(pos: IVec3, mask: u32) -> impl Iterator<Item = IVec3> {
    (0..27)
        .filter(move |i| mask & (1 << i) != 0)
        .map(move |i| pos + crate::world::cube::around(i))
}

/// The entities' light (`glow`) in a cube and the blocks around it, by padded index.
fn glow_around(glow: &super::glow::Glow, pos: IVec3) -> Vec<(usize, [u8; 3])> {
    if !(0..27).any(|i| glow.cubes.contains(&(pos + crate::world::cube::around(i)))) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for y in -1..17 {
        for z in -1..17 {
            for x in -1..17 {
                if let Some(l) = glow.cells.get(&(pos * 16 + IVec3::new(x, y, z))) {
                    out.push((pidx(x, y, z), *l));
                }
            }
        }
    }
    out
}

/// What meshing reads around a cube: its blocks and the border's, their light with the
/// entities' (`glow`) taken where it is brighter.
fn neighborhood(around: &[Option<Arc<Cube>>; 27], hidden: u32, filler: u32, pos: IVec3, glow: &[(usize, [u8; 3])]) -> Neighborhood {
    let mut states = Box::new([AIR; PAD_VOLUME]);
    let mut light = Box::new([15u32; PAD_VOLUME]);
    let mut biomes = [0u16; 256];
    let center = around[13].as_ref().unwrap();
    for z in 0..16 {
        for x in 0..16 {
            biomes[z * 16 + x] = center.biome(x, z);
        }
    }
    let mut extras: FxHashMap<usize, CellLayout> = center
        .layouts()
        .map(|(i, parts)| {
            let at = crate::world::cube::offset(i);
            (pidx(at.x, at.y, at.z), parts.clone())
        })
        .collect();
    // The center cube, decoded once and copied by row.
    let mut own = [0u32; crate::world::cube::VOLUME];
    center.decode(&mut own);
    for y in 0..16 {
        for z in 0..16 {
            let (src, dst) = (crate::world::cube::index(0, y, z), pidx(0, y as i32, z as i32));
            states[dst..dst + 16].copy_from_slice(&own[src..src + 16]);
            center.light_row(src, &mut light[dst..dst + 16]);
        }
    }
    // Walk the border in 26 slabs. Full x rows can read light in bulk.
    // For the sides and corners a single direct cell read is cheaper.
    let span = |c| match c {
        0 => -1..0,
        1 => 0..16,
        _ => 16..17,
    };
    for (k, neighbor) in around.iter().enumerate() {
        if k == 13 {
            continue;
        }
        let (cx, cy, cz) = (k % 3, k / 9, k / 3 % 3);
        let xs = span(cx);
        let Some(cube) = neighbor else {
            // Only a missing face can be marked permanently hidden.
            if hidden & (1 << k) != 0 && matches!(k, 4 | 10 | 12 | 14 | 16 | 22) {
                for y in span(cy) {
                    for z in span(cz) {
                        for x in xs.clone() {
                            let dst = pidx(x, y, z);
                            states[dst] = filler;
                            light[dst] = mesher::ABSENT;
                        }
                    }
                }
            }
            continue;
        };
        let uniform = cube.uniform_state();
        for y in span(cy) {
            for z in span(cz) {
                let dst = pidx(xs.start, y, z);
                let src = crate::world::cube::index((xs.start & 15) as usize, (y & 15) as usize, (z & 15) as usize);
                if cx != 1 {
                    states[dst] = cube.get(src);
                    light[dst] = cube.light(src);
                } else {
                    let row = &mut states[dst..dst + 16];
                    if let Some(state) = uniform {
                        row.fill(state);
                    } else {
                        for (i, state) in row.iter_mut().enumerate() {
                            *state = cube.get(src + i);
                        }
                    }
                    cube.light_row(src, &mut light[dst..dst + 16]);
                }
            }
        }
        if cube.layouts().next().is_some() {
            for y in span(cy) {
                for z in span(cz) {
                    for x in xs.clone() {
                        let i = crate::world::cube::index((x & 15) as usize, (y & 15) as usize, (z & 15) as usize);
                        let layout = cube.layout(i);
                        if layout != &crate::world::placement::EMPTY_LAYOUT {
                            extras.insert(pidx(x, y, z), layout.clone());
                        }
                    }
                }
            }
        }
    }
    for &(i, g) in glow {
        if light[i] != mesher::ABSENT {
            light[i] = super::glow::with_glow(light[i], g);
        }
    }
    Neighborhood { states, extras, light, biomes, origin: (pos * 16).to_array() }
}

/// A cube's bit for the cube above it, in `cube::around_mask` order.
const ABOVE: u32 = 1 << 22;

/// `column_shown` over a column's cubes by height: (drawn, all air, nothing but sky above it for
/// now), `None` when not here. Cubes missing under the camera may still hold ground, unless the
/// next one down says they are the sky over a column whose ground came first.
/// What `shows_ground` needs of one cube of a column.
#[derive(Clone, Copy)]
struct Seen {
    /// Here and drawn.
    shown: bool,
    /// Nothing in it hides what is under it.
    air: bool,
    /// What is missing over it is sky.
    sky: bool,
    /// Ground, but with water (or other see-through blocks) beside it: what is under it shows too.
    wet: bool,
    /// Ground, but with air in it: the cube under it shows through it, so it must be here and drawn.
    open: bool,
}

/// chiacraft (turnback-eye, lod code review 12-07 #7, the part lod-flight's `core:eye_marks_few` leaves):
/// `core:pit_once` (on): `pit_switches`.
fn pit_once() -> bool {
    crate::config::try_by_name("core:pit_once").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (lod-ab, 12-02): `core:pit_open` (off by default until the rectangle is gone: x37b, on cut
/// the sky through lakes ~20% but left the rectangles). Off, a ground cube with air in it (treetops, the
/// top of a bank) ended the scan, so the far tile was cut while the cubes under it were not here:
/// sky-blue rectangles in lakes near the camera at 20x, walls of far ground round them (x36 pass
/// colour; the audit: a shown top with ~20 cubes absent under it, 3 cubes from the camera).
fn pit_open() -> bool {
    crate::config::try_by_name("core:pit_open").is_some_and(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (lod-flight, 12-07, review #7): `core:eye_marks_few` (on): a change of the eye's cube marks
/// only the columns whose `column_shown` it can change (`ClientWorld::set_eye`); off, every column.
fn eye_marks_few() -> bool {
    crate::config::try_by_name("core:eye_marks_few").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (pit, 12-01): `core:pit_floor` (on). Off, the scan stopped at a lake's surface cube as
/// soon as it held any floor or plant, so the far tile was cut while the floor under its water was
/// not drawn yet: sky-blue pits in lakes near the camera at 20x (nc21 pit_log: water cube drawn,
/// cube under it not, 101 columns at 7-8.6 s; dev too).
fn pit_floor() -> bool {
    crate::config::try_by_name("core:pit_floor").is_none_or(|id| crate::config::get(id) != 0.0)
}

fn shows_ground(range: (i32, i32), eye: i32, land_below: impl FnOnce() -> bool, cube: impl Fn(i32) -> Option<Seen>) -> bool {
    let mut forgave = false;
    let shown = shows_ground_scan(range, eye, land_below, cube, &mut forgave);
    if shown && forgave {
        SKY_FORGIVEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    shown
}

/// chiacraft (import-guards, 12-09, probe): columns found shown (`shows_ground`) over a cube missing
/// under the camera that the cube below said was sky: the handover's columns whose surface cube may
/// not be drawn. Taken and logged each second by the mask (`lod::update_mask`).
pub static SKY_FORGIVEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// `shows_ground`'s scan; `forgave`: a gap was let go because the cube under it had sky over it.
fn shows_ground_scan(
    range: (i32, i32),
    eye: i32,
    land_below: impl FnOnce() -> bool,
    cube: impl Fn(i32) -> Option<Seen>,
    forgave: &mut bool,
) -> bool {
    let (lo, hi) = range;
    let mut gap = false;
    // A wet ground cube was met: the cubes under it are needed drawn, down to one that is dry
    // ground (or the bottom of the view).
    let mut wet = false;
    // An open ground cube was met: the next one down must be here and drawn (once: under that, a
    // ground cube ends the scan as before).
    let (mut open, mut opened) = (false, false);
    for y in (lo..=hi).rev() {
        let seen = cube(y);
        if open {
            match seen {
                Some(Seen { shown: true, air, .. }) => {
                    open = false;
                    if !air {
                        return !gap;
                    }
                }
                _ => return false,
            }
        }
        match seen {
            Some(Seen { shown: true, air, sky, wet: w, open: o }) => {
                *forgave |= gap && sky;
                gap &= !sky;
                if !air && !w {
                    if o && !opened {
                        (open, opened) = (true, true);
                        continue;
                    }
                    return !gap;
                }
                wet |= !air && w;
            }
            None if y > eye && !wet => {}
            None if !wet => gap = true,
            Some(Seen { shown: false, air: true, .. }) if y > eye && !wet => {}
            _ => return false,
        }
    }
    if wet || open {
        return hi >= lo && !gap;
    }
    hi >= lo && !gap && !land_below()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(shown: bool, air: bool, sky: bool) -> Seen {
        Seen { shown, air, sky, wet: false, open: false }
    }

    /// A lake's surface cube holds some floor: the cube under its water shows too, so the column is
    /// shown only once that one is drawn (the far tile stays until then: no sky pit).
    #[test]
    fn wet_ground_needs_the_cube_under_it() {
        // The camera's own cube (4) here and drawn, air: missing, it is a gap and nothing shows
        // (ci-rest2-1202: the test left it out and failed once it ran, behind "content not frozen").
        let wet = Seen { shown: true, air: false, sky: false, wet: true, open: false };
        let cube = |y: i32| match y {
            4 => Some(seen(true, true, false)),
            3 => Some(wet),
            2 => Some(seen(false, false, false)),
            _ => None,
        };
        assert!(!shows_ground((0, 4), 4, || true, cube), "the floor under the water not drawn");
        let cube = |y: i32| match y {
            4 => Some(seen(true, true, false)),
            3 => Some(wet),
            2 => Some(seen(true, false, false)),
            _ => None,
        };
        assert!(shows_ground((0, 4), 4, || true, cube), "the floor under the water drawn");
        let cube = |y: i32| match y {
            4 => Some(seen(true, true, false)),
            3 => Some(wet),
            _ => None,
        };
        assert!(!shows_ground((0, 4), 4, || true, cube), "nothing under the water yet");
        let cube = |y: i32| match y {
            4 => Some(seen(true, true, false)),
            3 => Some(wet),
            0..=2 => Some(seen(true, true, false)),
            _ => None,
        };
        assert!(shows_ground((0, 4), 4, || true, cube), "water down to the bottom of the view, all drawn");
    }

    /// A ground cube with air in it (a treetop) shows the cube under it: the column is shown only
    /// once that one is here and drawn (the far tile stays until then: no sky hole under the crown).
    #[test]
    fn open_ground_needs_the_cube_under_it() {
        let open = Seen { shown: true, air: false, sky: true, wet: false, open: true };
        let cube = |y: i32| match y {
            3 => Some(open),
            _ => None,
        };
        assert!(!shows_ground((0, 4), 4, || false, cube), "nothing under the crown yet");
        let cube = |y: i32| match y {
            3 => Some(open),
            2 => Some(seen(false, false, false)),
            _ => None,
        };
        assert!(!shows_ground((0, 4), 4, || false, cube), "the cube under it not drawn");
        let cube = |y: i32| match y {
            3 => Some(open),
            2 => Some(seen(true, false, false)),
            _ => None,
        };
        assert!(shows_ground((0, 4), 4, || false, cube), "the ground under it drawn");
        let cube = |y: i32| match y {
            3 => Some(open),
            2 => Some(Seen { open: true, ..seen(true, false, false) }),
            _ => None,
        };
        assert!(shows_ground((0, 4), 4, || false, cube), "one cube under it is enough");
    }

    /// Rising, the view's new top cubes arrive after the ground is drawn: those above the camera
    /// do not hand the column back to distant terrain, a gap below it does.
    #[test]
    fn column_shown_while_rising() {
        // Ground at 0, air at 1, the rest not here yet.
        let cube = |y: i32| match y {
            0 => Some(seen(true, false, false)),
            1 => Some(seen(true, true, false)),
            _ => None,
        };
        assert!(shows_ground((0, 4), 1, || false, cube), "missing cubes above the camera");
        assert!(!shows_ground((0, 4), 4, || false, cube), "missing cubes below the camera");
        // The ground came first: what is missing over it is sky.
        let cube = |y: i32| match y {
            0 => Some(seen(true, false, false)),
            1 => Some(seen(true, true, true)),
            _ => None,
        };
        assert!(shows_ground((0, 4), 4, || false, cube), "only sky missing below the camera");
    }

    /// High up, all the air the view reaches isn't what the column looks like: the land is below.
    #[test]
    fn column_of_air_over_land_is_not_shown() {
        let air = |_: i32| Some(seen(true, true, true));
        assert!(!shows_ground((60, 70), 65, || true, air), "land under what the view reaches");
        assert!(shows_ground((60, 70), 65, || false, air), "dug out, or nothing there");
    }

    /// A world's first load waits on the cubes never drawn, not on drawn ones meshed again: on
    /// CI snow building up beside the player kept a few drawn cubes meshing for minutes and every
    /// later test timed out on `world loaded` (12-01).
    #[test]
    fn first_load_waits_only_on_cubes_never_drawn() {
        let drawn = [IVec3::new(11, 4, -10), IVec3::new(11, 5, -12)];
        let shown = |p: IVec3| drawn.contains(&p);
        // Snow on drawn cubes: meshing, but the load is done.
        assert_eq!(first_meshes(drawn.iter().copied(), shown), 0);
        // A cube still to draw counts once, waiting and meshing alike.
        let new = IVec3::new(0, 3, 0);
        assert_eq!(first_meshes([drawn[0], new, new].into_iter(), shown), 1);
    }

    #[test]
    fn neighborhood_border_layouts_and_hidden_faces() {
        let mut around: [Option<Arc<Cube>>; 27] = Default::default();
        around[13] = Some(Arc::new(Cube::uniform(2, 15)));
        let mut corner = Cube::uniform(5, 7);
        let mut layout = CellLayout::EMPTY;
        layout.extras.push(3);
        corner.set_layout(crate::world::cube::index(15, 15, 15), layout.clone());
        around[0] = Some(Arc::new(corner));
        around[14] = Some(Arc::new(Cube::uniform(6, 11)));
        let face = pidx(2, -1, 7);
        let glow = [12, 7, 9];
        let lit = pidx(16, 3, 4);
        let n = neighborhood(&around, u32::MAX, 9, IVec3::ZERO, &[(face, glow), (lit, glow)]);
        assert_eq!((n.states[face], n.light[face]), (9, mesher::ABSENT));
        assert_eq!((n.states[lit], n.light[lit]), (6, super::super::glow::with_glow(11, glow)));
        assert_eq!(n.states[pidx(-1, -1, 5)], AIR);
        assert_eq!(n.extras.len(), 1);
        assert!(n.extras.get(&pidx(-1, -1, -1)) == Some(&layout));
    }

    /// The whole-cube copy gives what reading every block does.
    #[test]
    fn neighborhood_matches_blocks() {
        let mut rng = 1u64;
        let mut next = move || {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (rng >> 33) as u32
        };
        let mut around: [Option<Arc<Cube>>; 27] = Default::default();
        for (i, slot) in around.iter_mut().enumerate() {
            if i % 5 == 2 && i != 13 {
                continue;
            }
            let states: Box<[u32; 4096]> = Box::new(std::array::from_fn(|_| next() % 7));
            let mut cube = Cube::from_states(&states);
            if i % 2 == 0 {
                for k in 0..4096 {
                    cube.set_light(k, next());
                }
            } else {
                cube.fill_light(next());
            }
            *slot = Some(Arc::new(cube));
        }
        let hidden = 1 << 4 | 1 << 22;
        let n = neighborhood(&around, hidden, 9, IVec3::ZERO, &[]);
        for y in -1..17i32 {
            for z in -1..17i32 {
                for x in -1..17i32 {
                    let c = |v: i32| {
                        if v < 0 {
                            0
                        } else if v > 15 {
                            2
                        } else {
                            1
                        }
                    };
                    let k = (c(y) * 9 + c(z) * 3 + c(x)) as usize;
                    let (s, l) = match &around[k] {
                        Some(cube) => {
                            let i = crate::world::cube::index((x & 15) as usize, (y & 15) as usize, (z & 15) as usize);
                            (cube.get(i), cube.light(i))
                        }
                        None if [c(x), c(y), c(z)].iter().filter(|&&v| v != 1).count() == 1 && hidden & (1 << k) != 0 => {
                            (9, crate::client::mesher::ABSENT)
                        }
                        None => (AIR, 15),
                    };
                    assert_eq!((n.states[pidx(x, y, z)], n.light[pidx(x, y, z)]), (s, l), "at {x} {y} {z}");
                }
            }
        }
    }
}

/// chiacraft (mesh wait M0): counts a sort of the meshing order and its time when dropped.
struct SortTimer(std::time::Instant, usize);

impl Drop for SortTimer {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering::Relaxed;
        super::cube_times::SORTS.fetch_add(1, Relaxed);
        super::cube_times::SORT_READY.fetch_add(self.1 as u64, Relaxed);
        super::cube_times::SORT_NS.fetch_add(self.0.elapsed().as_nanos() as u64, Relaxed);
    }
}

impl ClientWorld {
    /// chiacraft (mesh wait L2, `core:near_check`): every cube the terrain thread says this world
    /// should have (`terrain::Out::Check`), compared with what it has: the same blocks and light,
    /// and its mesh up to date. Logged, for a script after each leg (`core:hand_over_lit` must
    /// leave the same world as without it).
    fn near_check(&self, all: &[(IVec3, Arc<Cube>)]) {
        let same = |a: &Cube, b: &Cube| -> (bool, bool) {
            if a.changed_around(b).is_none() {
                return (true, true);
            }
            let blocks = a.same_blocks(b) || (0..crate::world::cube::VOLUME).all(|i| a.get(i) == b.get(i));
            let light = (0..crate::world::cube::VOLUME).all(|i| a.light(i) == b.light(i));
            (blocks, light)
        };
        let (mut equal, mut blocks, mut light, mut missing, mut stale) = (0u64, 0u64, 0u64, 0u64, 0u64);
        let mut listed = FxHashSet::default();
        let mut shown = Vec::new();
        for (p, theirs) in all {
            listed.insert(*p);
            let Some(slot) = self.cubes.get(p) else {
                missing += 1;
                continue;
            };
            let (b, l) = if Arc::ptr_eq(&slot.cube, theirs) { (true, true) } else { same(&slot.cube, theirs) };
            match (b, l) {
                (true, true) => equal += 1,
                (false, _) => blocks += 1,
                (true, false) => light += 1,
            }
            if !(b && l) && shown.len() < 5 {
                shown.push(format!("{p}{}", if b { " light" } else { " blocks" }));
            }
            if slot.dirty {
                stale += 1;
            }
        }
        let extra = self.cubes.keys().filter(|p| !listed.contains(*p)).count();
        let dirty = self.cubes.values().filter(|s| s.dirty).count();
        log::info!(
            target: "load",
            "near check: {} cubes the terrain thread has for the client: {equal} the same here, {blocks} other blocks, {light} other light, {missing} not here{}; {extra} here it does not have; meshes out of date {stale} of them ({dirty} in all, {} ready to mesh, {} meshing)",
            all.len(),
            if shown.is_empty() { String::new() } else { format!(" ({})", shown.join(", ")) },
            self.ready.len(),
            self.in_flight.len()
        );
    }
}

/// The blended biome colors of a column (`around[4]`) from its biomes and its neighbours' (row by row,
/// missing ones repeat its edge), with `tints` per biome (None: the content's).
fn blend_tints(around: &TintAround, tints: Option<&[u32]>) -> Box<ColumnTints> {
    const W: usize = 16 + 2 * BLEND as usize;
    const SPAN: usize = 2 * BLEND as usize + 1;
    let c = content();
    let k = c.tint_kinds.len();
    let defaults: Vec<u32> = c.tint_kinds.iter().map(|t| t.1).collect();
    let get = |c: &Option<crate::world::cube::Biomes>, x: i32, z: i32| c.as_ref().map_or(0, |b| b[(z * 16 + x) as usize]);
    let none = None;
    let own = around[4].as_ref().unwrap_or(&none);
    // Blocks of missing neighbor columns repeat this column's edge.
    let biome_at = |x: i32, z: i32| -> u16 {
        match &around[((z.div_euclid(16) + 1) * 3 + x.div_euclid(16) + 1) as usize] {
            Some(other) => get(other, x.rem_euclid(16), z.rem_euclid(16)),
            None => get(own, x.clamp(0, 15), z.clamp(0, 15)),
        }
    };
    // Per block, tint and channel, summed along x then along z.
    let mut rows = vec![[0u32; 3]; W * 16 * k];
    let mut line = vec![[0u32; 3]; W * k];
    for gz in 0..W {
        for gx in 0..W {
            let id = biome_at(gx as i32 - BLEND, gz as i32 - BLEND) as usize;
            let id = if id < c.biomes.len() { id } else { 0 };
            let tints = match tints {
                Some(t) => &t[id * k..(id + 1) * k],
                None => c.biomes.get(id).map_or(&defaults[..], |b| &b.tints[..]),
            };
            for (t, rgb) in tints.iter().enumerate() {
                line[gx * k + t] = [rgb >> 16 & 255, rgb >> 8 & 255, rgb & 255];
            }
        }
        for x in 0..16 {
            let out = &mut rows[(gz * 16 + x) * k..][..k];
            for v in line[x * k..(x + SPAN) * k].chunks_exact(k) {
                for (o, v) in out.iter_mut().zip(v) {
                    for ch in 0..3 {
                        o[ch] += v[ch];
                    }
                }
            }
        }
    }
    let n = (SPAN * SPAN) as u32;
    let mut out = vec![0u32; 256 * k].into_boxed_slice();
    for z in 0..16 {
        for x in 0..16 {
            for t in 0..k {
                let mut sum = [0u32; 3];
                for gz in z..z + SPAN {
                    let v = rows[(gz * 16 + x) * k + t];
                    for ch in 0..3 {
                        sum[ch] += v[ch];
                    }
                }
                let [r, g, b] = sum.map(|s| (s + n / 2) / n);
                out[(z * 16 + x) * k + t] = 0xFF00_0000 | r << 16 | g << 8 | b;
            }
        }
    }
    out
}

/// chiacraft (remesh probe, 12-10, log only): near mesh jobs counted per second by first mesh or
/// again (a cube already drawn) and where they lie: within 32 blocks of the camera, ahead of the
/// flight (within 60 degrees of camera -> lead point), beside, behind; and their worker time. Printed
/// by `lod ahead`'s caller as `near mesh:` with `--log load=debug`.
pub(super) mod mesh_probe {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    pub const ZONES: [&str; 4] = ["near32", "ahead", "side", "behind"];
    static STARTED: [[AtomicU64; 4]; 2] = [const { [const { AtomicU64::new(0) }; 4] }; 2];
    static DONE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    static NS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

    pub fn zone(p: glam::IVec3, (cam, lead): (glam::DVec2, glam::DVec2)) -> usize {
        let to = glam::DVec2::new(p.x as f64 * 16.0 + 8.0, p.z as f64 * 16.0 + 8.0) - cam;
        if to.length() < 32.0 {
            return 0;
        }
        let Some(dir) = (lead - cam).try_normalize() else { return 1 };
        let c = to.normalize().dot(dir);
        if c >= 0.5 {
            1
        } else if c >= -0.5 {
            2
        } else {
            3
        }
    }
    pub fn started(again: bool, zone: usize) {
        STARTED[usize::from(again)][zone].fetch_add(1, Relaxed);
    }
    /// Counts one job's worker time when dropped (at the end of the job).
    pub struct Timed(pub std::time::Instant, pub bool);
    impl Drop for Timed {
        fn drop(&mut self) {
            DONE[usize::from(self.1)].fetch_add(1, Relaxed);
            NS[usize::from(self.1)].fetch_add(self.0.elapsed().as_nanos() as u64, Relaxed);
        }
    }
    /// The counts since the last call, as one line's text.
    pub fn line() -> String {
        let take = |a: &AtomicU64| a.swap(0, Relaxed);
        let mut out = String::new();
        for (i, name) in ["first", "again"].iter().enumerate() {
            let z: Vec<String> = (0..4)
                .map(|k| format!("{} {}", ZONES[k], take(&STARTED[i][k])))
                .collect();
            let (n, ns) = (take(&DONE[i]), take(&NS[i]));
            out += &format!("{name} started [{}], {n} done at {:.0} us each; ", z.join(" "), ns as f64 / n.max(1) as f64 / 1000.0);
        }
        match super::MESH_QUEUE.try_lock() {
            Ok(heap) => out + &format!("mesh heap {}, incoming batches {}", heap.len(), super::MESH_INBOX.1.len()),
            Err(_) => out + "mesh heap busy",
        }
    }
}

// Snapshot everything tied to this cube and version before handing it off.
struct MeshInput {
    pos: IVec3,
    around: [Option<Arc<Cube>>; 27],
    version: u32,
    hidden: u32,
    glow: Vec<(usize, [u8; 3])>,
    again: bool,
}

struct MeshContext {
    tx: Sender<MeshResult>,
    filler: u32,
    ctm: Arc<super::ctm::Ctm>,
    busy: usize,
}

impl MeshContext {
    fn run(&self, input: MeshInput) {
        let MeshInput { pos, around, version, hidden, glow, again } = input;
        let _timed = mesh_probe::Timed(std::time::Instant::now(), again);
        super::cube_times::busy(self.busy, || {
            super::cube_times::stamp(pos, super::cube_times::Stage::MeshStart);
            let t = std::time::Instant::now();
            // Faces belong to the blocks they are on: air has none, whatever is around it.
            let empty = around[13]
                .as_ref()
                .is_some_and(|c| c.uniform_state() == Some(crate::content::AIR));
            let mesh = if empty {
                mesher::Mesh::default()
            } else {
                mesher::build(content(), &neighborhood(&around, hidden, self.filler, pos, &glow), &self.ctm)
            };
            let upload = (!mesh.is_empty()).then(|| Box::new(MeshUpload::prepare(&mesh)));
            crate::diag::MESHED.add(1);
            crate::diag::MESH_NS.add(t.elapsed().as_nanos() as u64);
            super::cube_times::stamp(pos, super::cube_times::Stage::Meshed);
            let hash = if remesh_same() > 0 { mesh_hash(&mesh) } else { 0 };
            let _ = self.tx.send(MeshResult { pos, version, mesh, upload, hash });
        })
    }
}

struct MeshBatch {
    jobs: Vec<MeshInput>,
    context: Arc<MeshContext>,
    points: super::terrain_gpu::Stretch,
    first: u64,
}

static MESH_INBOX: std::sync::LazyLock<(Sender<MeshBatch>, Receiver<MeshBatch>)> = std::sync::LazyLock::new(unbounded);

/// Lowest distance first, oldest submission on ties. Keep the 27 neighbour
/// references out of the heap's swaps and share one context across the batch.
struct MeshQueued {
    score: i64,
    seq: u64,
    input: Box<MeshInput>,
    context: Arc<MeshContext>,
}

fn next_mesh() -> MeshQueued {
    let mut heap = MESH_QUEUE.lock().unwrap();
    for MeshBatch { jobs, context, points, first } in MESH_INBOX.1.try_iter() {
        heap.extend(jobs.into_iter().enumerate().map(|(i, input)| MeshQueued {
            score: super::terrain_gpu::cube_score(input.pos, points),
            seq: first + i as u64,
            input: Box::new(input),
            context: context.clone(),
        }));
    }
    super::terrain_gpu::rescore(&mut heap, &MESH_SCORED, |m| m.input.pos, |m| &mut m.score);
    heap.pop().expect("a mesh is published before each pop")
}

impl PartialEq for MeshQueued {
    fn eq(&self, o: &Self) -> bool {
        (self.score, self.seq) == (o.score, o.seq)
    }
}
impl Eq for MeshQueued {}
impl PartialOrd for MeshQueued {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for MeshQueued {
    // A max-heap: the lowest score, then the lowest number, is the greatest.
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        (o.score, o.seq).cmp(&(self.score, self.seq))
    }
}

static MESH_QUEUE: std::sync::Mutex<std::collections::BinaryHeap<MeshQueued>> = std::sync::Mutex::new(std::collections::BinaryHeap::new());
static MESH_SCORED: std::sync::Mutex<Option<super::terrain_gpu::Stretch>> = std::sync::Mutex::new(None);
static MESH_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// chiacraft (lod-redesign part G, 12-09): `core:ho_column`, read live: a column's first meshes are
/// uploaded together, once every cube of it here has one (`Running::column_uploads`).
pub(super) fn ho_column() -> bool {
    crate::config::try_by_name("core:ho_column").is_some_and(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (near-order, review #3): `core:mesh_lead_order`, on unless set off, read once.
pub(super) fn mesh_lead_order() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::by_name("core:mesh_lead_order").is_none_or(|id| crate::config::get(id) != 0.0))
}
