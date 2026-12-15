//! What distant terrain needs of the cubes that are saved: the rest generates the same again, so
//! the client's tiles take it from the terrain formula, and only columns whose saved cubes make
//! them differ from it (a town, a crater, a tower) are kept here and sent. Per saved cube, the
//! runs of each column's blocks with the block light by them; a column's ground then comes from
//! those and the formula for the cubes of it that aren't saved, and what stands above the ground
//! is sent as spans.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crossbeam_channel::Receiver;
use glam::{IVec2, IVec3};
use rustc_hash::{FxHashMap, FxHashSet};

use weft_abi::BlockModel;
use weft_abi::block_flags as bf;

use crate::content::Content;
use crate::features::Start;
use crate::generation::Snapshot;
use crate::world::Cube;
use crate::world::cube::index;

/// One block's vertical run, inclusive, and the block light by it (`abi::light` without the sky,
/// a byte a channel).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Span {
    pub bottom: i32,
    pub top: i32,
    pub block: u32,
    pub light: u32,
}

/// A column that differs from the terrain: its ground's height, top block, the one under it and
/// the light on it, and what stands above the ground. `top` `u32::MAX`: as the terrain says
/// again; 0: the terrain's ground, only spans or light of its own.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LodColumn {
    pub x: i32,
    pub z: i32,
    pub y: i32,
    pub top: u32,
    pub under: u32,
    pub light: u32,
    pub spans: Vec<Span>,
    /// Grid features edited in the saved cubes, keyed by the feature's grid origin.
    pub removed_scatter: Vec<u32>,
    /// chiacraft (far-cover, 12-04): the plant on its ground as saved (an imported world's grass or
    /// flower, `tops_of` with plants), drawn as far cover in place of the cover hooks' own:
    /// `0` unknown (the hooks say), `NO_PLANT` none.
    pub plant: u32,
    /// chiacraft (farwater-beds, 12-06): the water over its ground as saved (an imported lake's or
    /// sea's: the ground is its bed): `0` as the terrain formula says, `NO_WATER` none, else the
    /// liquid's state, its top block at `water_y`.
    pub water: u32,
    /// chiacraft (farwater-beds, 12-06): the top block of `water`, if any.
    pub water_y: i32,
}

/// `LodColumn::plant` for a column known to have no plant on its ground.
pub const NO_PLANT: u32 = u32::MAX;

/// chiacraft (farwater-beds, 12-06): `LodColumn::water` for a column known to be dry.
pub const NO_WATER: u32 = u32::MAX;

/// A column at `p` gone (`top` `u32::MAX`): drawn as the terrain says again.
fn gone_column(p: IVec2) -> LodColumn {
    // chiacraft (farwater-beds, 12-06): no water of its own.
    LodColumn {
        x: p.x,
        z: p.y,
        y: 0,
        top: u32::MAX,
        under: 0,
        light: 0,
        spans: Vec::new(),
        removed_scatter: Vec::new(),
        plant: 0,
        water: 0,
        water_y: 0,
    }
}

impl LodColumn {
    /// chiacraft (far-cover): the column's top as drawn, its highest span's or its ground's: where
    /// its plant stands (`plant`). An imported hill over the terrain formula's ground is spans
    /// over a ground cut at the formula's (hv64: its grass was lost).
    pub fn top_y(&self) -> i32 {
        // chiacraft (farwater-beds, 12-06): over a bed, the water's top shows.
        let ground = if self.has_water() { self.y.max(self.water_y) } else { self.y };
        self.spans.iter().map(|s| s.top).fold(ground, i32::max)
    }

    /// chiacraft (farwater-beds, 12-06): water of its own over its ground (its bed).
    pub fn has_water(&self) -> bool {
        self.water != 0 && self.water != NO_WATER
    }
}

/// chiacraft (far-cover): a plant as far cover takes it: cutout, not solid, not a liquid.
pub(crate) fn far_plant_block(c: &Content, s: u32) -> bool {
    c.states
        .get(s as usize)
        .is_some_and(|st| s != 0 && st.layer == weft_abi::RenderLayer::Cutout && !st.solid() && st.liquid.is_none())
}

/// The cubes beside one, -x, +x, -z, +z, as far as they are loaded: the light at its sides.
pub type Around = [Option<Arc<Cube>>; 4];

/// A saved cube's columns: the runs that make each, low to high, local to the cube (0..15).
#[derive(Clone, PartialEq, Eq)]
struct CubeTops {
    /// `at[i]..at[i + 1]` of `runs` is column `i`.
    at: Box<[u16; 257]>,
    runs: Vec<Span>,
    /// chiacraft: a bit per column whose drawn blocks aren't as generation made them (`check`).
    /// Only those are sent: a cube is saved for an animal in it or a timer too, and our
    /// decorations change the ground the formula gives (leaf litter, gravel, ponds), so its
    /// untouched columns differ from the formula without anyone having built there.
    differs: [u64; 4],
    /// `differs` is worked out for these runs (else it is the last cube's, and a check is due).
    checked: bool,
}

impl CubeTops {
    fn column(&self, i: usize) -> &[Span] {
        &self.runs[self.at[i] as usize..self.at[i + 1] as usize]
    }

    fn differs(&self, i: usize) -> bool {
        self.differs[i / 64] >> (i % 64) & 1 != 0
    }

    fn same_runs(&self, other: &CubeTops) -> bool {
        self.at == other.at && self.runs == other.runs
    }

    /// Which columns aren't as in `generated` (light aside).
    fn differs_from(&self, generated: &CubeTops) -> [u64; 4] {
        let mut m = [0u64; 4];
        for i in 0..256 {
            let (a, b) = (self.column(i), generated.column(i));
            if a.len() != b.len()
                || a.iter()
                    .zip(b)
                    .any(|(a, b)| (a.bottom, a.top, a.block) != (b.bottom, b.top, b.block))
            {
                m[i / 64] |= 1 << (i % 64);
            }
        }
        m
    }
}

/// chiacraft: the cube at `pos` as generation makes it, its runs.
fn generated_tops(c: &Content, dim: u32, seed: u64, pos: IVec3) -> CubeTops {
    tops_of(c, &super::dim::generate(c, dim, seed, pos), &[None, None, None, None], false)
}

// index-key: skip (bookkeeping: no column is made here; `build.rs` `index_hash`)
/// chiacraft: where saved cubes are generated again for `DimTops::check`: one thread at low
/// priority, so a teleport's hundreds of unloaded cubes don't hold up loading the new place on
/// `background` (the far columns can wait).
fn checking() -> &'static rayon::ThreadPool {
    static POOL: crate::Pool = crate::Pool::new();
    crate::pool(&POOL, "lod checks", 1, true)
}

/// chiacraft: a saved cube's runs checked against generation in the background (`DimTops::check`).
struct Checked {
    pos: IVec3,
    tops: Arc<CubeTops>,
    differs: [u64; 4],
}

struct Checks {
    tx: crossbeam_channel::Sender<Checked>,
    rx: Receiver<Checked>,
}

impl Default for Checks {
    fn default() -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        Checks { tx, rx }
    }
}

// index-key: end skip
/// Runs kept per column of one cube, the highest. A wall is one run; the rest is trim and a roof.
const MAX_RUNS: usize = 6;
/// Spans sent for one column, the highest of them.
const MAX_SPANS: usize = 8;
const MAGIC: &[u8] = b"LOD6";

/// A dimension's saved cubes' runs, by cube column then cube height.
type TopsMap = FxHashMap<IVec2, BTreeMap<i32, Arc<CubeTops>>>;

/// chiacraft (server-load): a dimension's runs as shared with a rebuild (`DimTops::shared_runs`).
pub struct SharedRuns(Arc<TopsMap>);
/// chiacraft (server-load): a copy of them, made without the storage lock.
pub struct RunsCopy(TopsMap);

impl SharedRuns {
    pub fn copy(&self) -> RunsCopy {
        RunsCopy((*self.0).clone())
    }
}

/// A dimension's saved cubes' runs, by cube column then cube height.
#[derive(Default)]
pub struct DimTops {
    cubes: Arc<TopsMap>,
    /// Columns that differ from the terrain, as last worked out.
    pub columns: Columns,
    /// Columns that changed since `take_changed`.
    changed: Vec<IVec2>,
    edited_scatter: FxHashMap<IVec2, Vec<u32>>,
    rebuild: Rebuild,
    /// chiacraft: the regions (`region`) whose runs changed since `write`: only their files are
    /// written again (upstream wrote every run of the dimension again, as one file).
    dirty: FxHashSet<IVec2>,
    /// chiacraft (asyncsave, 12-08, `core:flush_off_lock`): the run and index regions whose files
    /// are being written off the storage lock (`saves::flush_shared`), kept in memory till they are
    /// (`keep_near`): let go and read back meanwhile, a region would come back as its old file.
    pub(crate) writing: FxHashSet<IVec2>,
    pub(crate) index_writing: FxHashSet<IVec2>,
    checks: Checks,
    /// chiacraft: the regions whose `columns` or `edited_scatter` changed since `write_index`.
    index_dirty: FxHashSet<IVec2>,
    /// chiacraft: every region's index is written again (after a rebuild).
    index_all: bool,
    /// chiacraft: the regions with an index file on disk.
    index_files: FxHashSet<IVec2>,
    /// chiacraft (lodstale, 12-06): the regions of an index on disk that was not taken (worked out
    /// for another index version, content or runs), sent as they are to players joining while the
    /// rebuild runs (`stale_by_region`); each is swapped for its rebuilt columns as the rebuild
    /// writes it (`take_swaps`). Before, a rebuild sent no saved far columns till it was whole:
    /// 788 s of an imported world with no far trees or far land of its own (bdc_ultra, 5090).
    stale_files: FxHashSet<IVec2>,
    /// chiacraft (lodstale): the regions the rebuild wrote, each with its columns and a gone marker
    /// (`top` `u32::MAX`) for every column the old index had there and the new one hasn't; and how
    /// many came.
    swaps: Option<Receiver<(IVec2, Vec<LodColumn>)>>,
    swaps_sent: usize,
    /// chiacraft: run files that were there but could not be read whole: never written over
    /// (upstream's unreadable `lod.bin` came back empty and the next save replaced it, so a
    /// 208,000-chunk world lost all its far data without a word).
    unreadable: FxHashSet<IVec2>,
    /// chiacraft: the index came from `lod_index.bin`: the cubes saved unchecked are checked
    /// at the first `request` (as a rebuild does).
    recheck: bool,
    /// chiacraft: each region's run file on disk, its length and time as last seen or written:
    /// the index is only used with the runs it was worked out from (`runs_hash`).
    on_disk: FxHashMap<IVec2, (u64, u64)>,
    /// chiacraft: the regions whose runs are in `cubes`. Once the index is whole only those near
    /// players are (`keep_near`); the rest are read from their files when needed (`ensure`).
    /// Upstream kept every run of the dimension in memory (1.5 GB at 22,000 imported chunks).
    resident: FxHashSet<IVec2>,
    /// chiacraft (cubesave): how many times `resident` gained a region (`runs_read_plan`).
    resident_changes: u64,
    /// chiacraft: the index regions whose `columns` and `edited_scatter` are in memory: like the
    /// runs, only near players once the index is whole; read as needed before they change
    /// (`ensure_index`). A region not in `index_files` has nothing on disk to read.
    index_resident: FxHashSet<IVec2>,
    /// chiacraft: an index region could not be read this run: no `index.bin` is written again,
    /// so the next load works the index out whole.
    index_broken: bool,
    /// chiacraft: world ids to this run's (the save's id table, `set_runtime`), for regions read
    /// as they are needed.
    runtime: Arc<Vec<u32>>,
    /// chiacraft (lodstall, 12-05): this run's ids to the save's world ids as they are now
    /// (`set_world`), for a rebuild that writes the index on its own thread.
    world: Arc<FxHashMap<u32, u32>>,
    /// chiacraft: the biome in a light word (`BIOME_SHIFT`) as saved, world ids to this run's and
    /// back (`saves::BiomeIds`, `set_biomes`); both empty: as they are.
    biome_runtime: Arc<Vec<u16>>,
    biome_world: Arc<Vec<u16>>,
    /// chiacraft: regions read since the last `request`, whose unchecked cubes it checks.
    recheck_regions: Vec<IVec2>,
    /// chiacraft: `lod/` of the dimension's folder (`read`).
    lod_dir: std::path::PathBuf,
    /// chiacraft: the `runs_hash` the index on disk was written with.
    index_hash: u64,
    /// chiacraft: what the index depends on besides the runs (`index_key`).
    pub index_key: u64,
    /// chiacraft (lodjoin, 12-05): `index_key` not worked out yet: the dimension had no saved index
    /// when the world opened, so its key waits for the first index write (`key_wanted`). Worked out
    /// at the open, a generated dimension's 64 sample columns built its terrain from cold: 2 s each
    /// for dimensions 0 and 2 of the imported hv7imp, every join (lfs_b8).
    pub index_key_pending: bool,
    /// chiacraft (test only): an imported world's cubes (`saved_imported`): our scatter
    /// (impostor trees) was never put there, so its starts are not looked for.
    imported: bool,
    /// chiacraft: no whole index at load and many run regions: the rebuild reads the runs itself,
    /// a band of regions at a time (`request`), instead of `read_index` reading them all.
    stream_runs: bool,
    /// chiacraft (lodstall, 12-05): the players' places as `keep_near` last had them, for a
    /// rebuild running meanwhile: it hands over only the columns of the regions near them, the
    /// rest being in their index files (`request`).
    keep_centers: Arc<std::sync::Mutex<Vec<(IVec2, i32)>>>,
    /// chiacraft (lodstall, 12-05): index regions let go whose columns are still in `columns`, taken
    /// out a little at a time (`let_go_some`), and how far into the first one.
    letting_go: std::collections::VecDeque<IVec2>,
    letting_go_at: i32,
    /// chiacraft (lodstall): each index region's last read into memory (`load_index`), as
    /// `index_reads` counted then (`read_since`).
    index_read_at: FxHashMap<IVec2, u64>,
    index_reads: u64,
    /// chiacraft (lodstall): the run and index regions near the players being read on a thread
    /// (`keep_near`), each put in memory a few a tick as it comes (`apply_near_reads`). A region
    /// read in meanwhile by other means (`ensure`, `ensure_index`) is taken off, and what the
    /// thread read of it dropped.
    near_reads: Option<Receiver<NearRead>>,
    reading_runs: FxHashSet<IVec2>,
    reading_index: FxHashSet<IVec2>,
    near_read_from: Option<(std::time::Instant, usize, usize)>,
    /// chiacraft (lodspikes 12-08, `core:near_put_split`): an index region read near the players,
    /// put in memory a part a tick (`put_index_some`); in memory (`index_resident`) once all of it is.
    putting: Option<Putting>,
    /// chiacraft (lodspikes): since when the near reads have had more than a tick's budget puts
    /// in (`put_probe`).
    put_busy: Option<PutBusy>,
    /// chiacraft (lodspikes, `core:rebuild_handover`): the cubes saved while a rebuild ran, their
    /// far columns worked out again once the index regions around them are in memory (read near
    /// the players with them, `keep_near`), a few a tick (`refresh_later_some`).
    refresh_later: Vec<IVec3>,
}

/// chiacraft (lodspikes): the near puts saturated (`put_probe`): since, last logged, `index_reads`
/// then, ms held since.
struct PutBusy {
    since: std::time::Instant,
    logged: std::time::Instant,
    reads: u64,
    held: std::time::Duration,
}

/// chiacraft (lodspikes): an index region being put in memory, what is left of it.
struct Putting {
    r: IVec2,
    cols: PutCols,
    marks: Vec<(IVec2, Vec<u32>)>,
}

/// chiacraft (lodspikes): an index region's columns as read: a list, put in a part at a time, or
/// (`core:near_put_split`) the region's own map, made on the thread that read it and put in whole.
enum PutCols {
    List(std::vec::IntoIter<(IVec2, LodColumn)>),
    Region(FxHashMap<IVec2, LodColumn>),
}

/// chiacraft (lodspikes, 12-08): the saved far columns, a map of their own for each index region
/// (`REGION_BLOCKS` square). One map for all of them grew on the server thread as regions near
/// the players came in: hashbrown moves every column when it grows, 47, 95, 188 then 301 ms with
/// the storage lock held as the 5090's x20 leg began (tfallfade0, `near put`); a region read
/// near the players (`keep_near`) is built on the thread that read it and put in, or let go,
/// whole. Looked up by column as the one map was.
#[derive(Default, Clone)]
pub struct Columns {
    regions: FxHashMap<IVec2, FxHashMap<IVec2, LodColumn>>,
    len: usize,
}

impl Columns {
    fn region_of(p: IVec2) -> IVec2 {
        p.div_euclid(IVec2::splat(REGION_BLOCKS))
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn get(&self, p: &IVec2) -> Option<&LodColumn> {
        self.regions.get(&Self::region_of(*p))?.get(p)
    }

    pub fn contains_key(&self, p: &IVec2) -> bool {
        self.get(p).is_some()
    }

    pub fn insert(&mut self, p: IVec2, col: LodColumn) -> Option<LodColumn> {
        let old = self
            .regions
            .entry(Self::region_of(p))
            .or_default()
            .insert(p, col);
        if old.is_none() {
            self.len += 1;
        }
        old
    }

    /// `col` at `p` unless a column is there already.
    fn insert_if_absent(&mut self, p: IVec2, col: LodColumn) {
        if let std::collections::hash_map::Entry::Vacant(e) = self.regions.entry(Self::region_of(p)).or_default().entry(p) {
            e.insert(col);
            self.len += 1;
        }
    }

    pub fn remove(&mut self, p: &IVec2) -> Option<LodColumn> {
        let r = Self::region_of(*p);
        let m = self.regions.get_mut(&r)?;
        let old = m.remove(p)?;
        self.len -= 1;
        if m.is_empty() {
            self.regions.remove(&r);
        }
        Some(old)
    }

    pub fn keys(&self) -> impl Iterator<Item = &IVec2> {
        self.regions.values().flat_map(|m| m.keys())
    }

    pub fn values(&self) -> impl Iterator<Item = &LodColumn> {
        self.regions.values().flat_map(|m| m.values())
    }

    pub fn retain(&mut self, mut f: impl FnMut(&IVec2, &mut LodColumn) -> bool) {
        for m in self.regions.values_mut() {
            m.retain(|p, c| f(p, c));
        }
        self.regions.retain(|_, m| !m.is_empty());
        self.len = self.regions.values().map(|m| m.len()).sum();
    }

    /// Region `r`'s columns taken out whole (to free on another thread).
    fn take_region(&mut self, r: IVec2) -> Option<FxHashMap<IVec2, LodColumn>> {
        let m = self.regions.remove(&r)?;
        self.len -= m.len();
        Some(m)
    }

    // index-key: skip (bookkeeping: no column is made here; `build.rs` `index_hash`)
    /// chiacraft (wd1b, 12-11): every region `gone` names taken out whole, to free a piece at a time.
    fn take_regions(&mut self, gone: impl Fn(IVec2) -> bool) -> Vec<FxHashMap<IVec2, LodColumn>> {
        let rs: Vec<IVec2> = self.regions.keys().copied().filter(|&r| gone(r)).collect();
        rs.into_iter().filter_map(|r| self.take_region(r)).collect()
    }
    // index-key: end skip

    /// Region `r`'s columns as read put in whole; those in memory already (changed this run before
    /// the region was read) stay as they are.
    fn put_region(&mut self, r: IVec2, mut read: FxHashMap<IVec2, LodColumn>) {
        if let Some(now) = self.regions.remove(&r) {
            self.len -= now.len();
            read.extend(now);
        }
        if !read.is_empty() {
            self.len += read.len();
            self.regions.insert(r, read);
        }
    }
}

impl std::ops::Index<&IVec2> for Columns {
    type Output = LodColumn;

    fn index(&self, p: &IVec2) -> &LodColumn {
        self.get(p).expect("a column in memory")
    }
}

// index-key: skip (bookkeeping: no column is made here; `build.rs` `index_hash`)
/// chiacraft (lodstall): a region `keep_near`'s thread read: its runs or its index.
enum NearRead {
    Runs(IVec2, Result<Vec<(IVec2, i32, CubeTops)>, String>),
    Index(IVec2, Option<IndexPart>),
    /// chiacraft (lodspikes, `core:near_put_split`): an index region's columns as its own map.
    IndexMap(IVec2, Option<(FxHashMap<IVec2, LodColumn>, Marks)>),
}

#[derive(Default)]
enum Rebuild {
    #[default]
    Ready,
    Deferred,
    Running {
        done: Receiver<Rebuilt>,
        /// Cubes saved since the worker took its snapshot.
        saved: FxHashSet<IVec3>,
        _keep_running: Arc<()>,
        _counted: RebuildCounted,
    },
}

/// chiacraft (index-wait, 12-09): saved LOD rebuilds running now, in any dimension: one counted
/// while a `Rebuild::Running` lives (finished, or the world closed). Scripts wait on it
/// (`until lod_index_built`, through `client_flags::LOD_INDEX_BUILT`): under load PKc2's rebuild
/// ran 475 s and ended 20 s before the 20x leg its fixed 500 s wait was meant to clear.
static REBUILDS_RUNNING: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// chiacraft (index-wait): how many saved LOD rebuilds are running now.
pub(crate) fn rebuilds_running() -> u32 {
    REBUILDS_RUNNING.load(std::sync::atomic::Ordering::Relaxed)
}

struct RebuildCounted;

impl RebuildCounted {
    fn new() -> Self {
        REBUILDS_RUNNING.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self
    }
}

impl Drop for RebuildCounted {
    fn drop(&mut self) {
        REBUILDS_RUNNING.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

struct Rebuilt {
    columns: Columns,
    edited_scatter: FxHashMap<IVec2, Vec<u32>>,
    /// chiacraft (lodstall, 12-05): the index the rebuild wrote on its own thread, if it did.
    index: Option<IndexWritten>,
    /// chiacraft (lodstale): every region it wrote went out as a swap (`DimTops::swaps`): the
    /// players have the rebuilt columns already, so no whole list is sent again.
    swapped: bool,
    /// chiacraft (lodspikes, `core:rebuild_handover`): the regions with columns or marks, worked
    /// out on the rebuild's thread (none: on the server thread, as before).
    resident: Option<FxHashSet<IVec2>>,
}

// index-key: end skip
/// Solid and opaque, or a liquid: the ground from afar. A window or a stair is not.
pub fn shows(c: &Content, s: u32) -> bool {
    let Some(st) = c.states.get(s as usize) else { return false };
    s != 0 && (st.liquid.is_some() || (st.solid() && st.flags & bf::OPAQUE != 0))
}

/// Solid-volume geometry that distant terrain can represent as a column.
fn drawn(c: &Content, s: u32) -> bool {
    let Some(st) = c.states.get(s as usize) else { return false };
    st.liquid.is_some()
        || (s != 0
            && st.flags & bf::REPLACEABLE == 0
            && st.model == BlockModel::Boxes
            && st.boxes.iter().any(|b| (0..3).all(|i| b.max[i] > b.min[i])))
}

// index-key: skip (bookkeeping: no column is made here; `build.rs` `index_hash`)
/// chiacraft (lodspikes 12-08): `core:near_put_split`, on unless set off: an index region read
/// near the players is built as its own map (`Columns`) on the thread that read it and put in
/// whole, and let go whole (`keep_near`); off, its columns go in a part a tick, as one by one.
fn near_put_split() -> bool {
    crate::config::try_by_name("core:near_put_split").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (lodspikes 12-08): `core:rebuild_handover`, on unless set off: a finished rebuild is
/// put in without the server thread walking its columns or freeing the old ones (`finish_rebuild`).
fn rebuild_handover() -> bool {
    crate::config::try_by_name("core:rebuild_handover").is_none_or(|id| crate::config::get(id) != 0.0)
}

// index-key: end skip
/// chiacraft (index-keep, 12-09): `core:lod_index_key_rules`, on unless set off.
fn index_key_rules() -> bool {
    crate::config::try_by_name("core:lod_index_key_rules").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (lod-leaves): `core:lod_import_ground`, on unless set off.
fn import_ground() -> bool {
    crate::config::try_by_name("core:lod_import_ground").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (lod-leaves): a tree's trunk, not the ground under it: tagged `logs`, or named as
/// Minecraft's trunks are (the `mc` test package's `mc:oak_log` has no tag).
pub(crate) fn trunk(c: &Content, s: u32) -> bool {
    let tagged = c
        .components
        .id("logs")
        .is_some_and(|tag| c.components.has(crate::components::BLOCK, s, tag));
    let name = c.block_of(s).name.as_str();
    tagged
        || ["_log", "_wood", "_stem", "_hyphae"]
            .iter()
            .any(|end| name.ends_with(end))
}

/// chiacraft (far-float, 12-09): `core:lod_import_float`, on unless set off.
fn import_float() -> bool {
    crate::config::try_by_name("core:lod_import_float").is_none_or(|id| crate::config::get(id) != 0.0) && ho_look()
}

/// chiacraft (lod-redesign): the natural-ground rules' version, in the saved LOD index key: 2 (12-10) land from the
/// foot up, natural caps on trunks float, spans fit by closing gaps; 3 (hox, 12-10) land from the foot up taken out; 4 thin natural stacks float over `NATURAL_GAP`; 5 that gap 8, never a liquid's stack; 6 (12-10, N1b) a thin terracotta stack over a build floats; 7 (12-10, N1b) in
/// place of 6 and of 5's terracotta caps: only soil or rock makes a stack land, terracotta alone floats as a build (`core:far_cap_float`).
const NATURAL_GROUND_RULES: u32 = 7;

/// chiacraft (lod-redesign, 12-09, PIL): `core:lod_natural_ground`, on unless set off, and only with
/// `import_float`: a stack with natural ground in it stands on that ground's top (`float_ground`).
fn natural_ground() -> bool {
    import_float() && crate::config::try_by_name("core:lod_natural_ground").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (lod-redesign, 12-09): `core:ho_look`, the handover redesign's part L master switch: 0
/// turns off every "far faces lit like cubes" fix at once (`core:lod_import_float`, `core:far_span_ao`,
/// `core:lod_canopy_level`, far-glass-cut) without touching their own keys, for the "L off" test arm.
pub(crate) fn ho_look() -> bool {
    crate::config::try_by_name("core:ho_look").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (far-float, 12-09): the most blocks a stack over air can be thick and still be taken
/// for something standing on the ground (a flower head, a cap, a lantern, a roof) rather than the
/// ground itself. A cave's roof is thicker, so the land over a cave stays the ground.
const FLOAT_MAX: i32 = 8;

/// chiacraft (lod-redesign, hox 12-10): the gap under a thin all-natural stack from which it floats
/// (`float_ground` with `split`); a smaller gap is an overhang. 8: the garden's caps float 13-25 over the grass, and a
/// 4-block crust over a buried room with a 6-block gap stays the ground.
const NATURAL_GAP: i32 = 8;

/// chiacraft (far-float, 12-09): natural ground (soil, sand, rock, ore, ice, a liquid): a stack
/// with any of it is real land, never a floating thing, however thin the air under it (ffl's log:
/// 1954 of the first 2000 columns the rule moved were grass, dirt, stone and sand over shallow
/// caves and overhangs). Tagged `plant_soil`, `sand` or `stone_ore_replaceables`, or named as
/// Minecraft's are (the `mc` test package's blocks have no tags).
fn natural(c: &Content, s: u32) -> bool {
    if c.states
        .get(s as usize)
        .is_some_and(|st| st.liquid.is_some())
    {
        return true;
    }
    let tagged = ["plant_soil", "sand", "stone_ore_replaceables"]
        .iter()
        .any(|t| {
            c.components
                .id(t)
                .is_some_and(|tag| c.components.has(crate::components::BLOCK, s, tag))
        });
    let name = c.block_of(s).name.as_str();
    let path = name.rsplit(':').next().unwrap_or(name);
    tagged
        || NATURAL.contains(&path)
        || ["_ore", "terracotta", "sandstone"]
            .iter()
            .any(|end| path.ends_with(end))
}

/// chiacraft (lod-redesign, 12-10, N1b): natural only by its name's ending (terracotta, sandstone, an
/// ore): the colours a build is made of too, not soil or rock (`float_ground`'s cap rule).
fn named_natural(c: &Content, s: u32) -> bool {
    if c.states
        .get(s as usize)
        .is_some_and(|st| st.liquid.is_some())
    {
        return false;
    }
    let tagged = ["plant_soil", "sand", "stone_ore_replaceables"]
        .iter()
        .any(|t| {
            c.components
                .id(t)
                .is_some_and(|tag| c.components.has(crate::components::BLOCK, s, tag))
        });
    let name = c.block_of(s).name.as_str();
    let path = name.rsplit(':').next().unwrap_or(name);
    !tagged
        && !NATURAL.contains(&path)
        && ["_ore", "terracotta", "sandstone"]
            .iter()
            .any(|end| path.ends_with(end))
}

/// chiacraft (lod-redesign, 12-10, N1b): `core:far_cap_float`, on unless set off, with `natural_ground`:
/// terracotta (or sandstone, an ore) alone doesn't make a stack land; only soil or rock does (`float_ground`).
fn cap_float() -> bool {
    natural_ground() && crate::config::try_by_name("core:far_cap_float").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (lod-redesign, 12-10, the rose's span budget): `core:far_max_spans`, the spans a stored column keeps
/// (16 by default since 12-10, from 8 as `MAX_SPANS` up to 32). The cathedral's rose crosses more than 8 touching
/// runs a column, and `fit_spans` joined its panes and tracery into one bar of one colour. In the far index's key.
pub(crate) fn max_spans() -> usize {
    crate::config::try_by_name("core:far_max_spans").map_or(2 * MAX_SPANS, |id| (crate::config::get(id) as usize).clamp(MAX_SPANS, 32))
}

/// chiacraft (lod-redesign, 12-10): `core:far_max_runs`, the runs a cube column keeps, the highest (6, as
/// `MAX_RUNS`, up to 32), so a busy cube's lower runs (a window's panes under its tracery) reach the column.
/// The runs are written with the world's cubes (the run region files), so a change acts on cubes saved or
/// imported after it, and it must match how the world's cubes were written: `known` reads a cube column
/// holding exactly this many runs as cut. In the far index's key.
fn max_runs() -> usize {
    crate::config::try_by_name("core:far_max_runs").map_or(MAX_RUNS, |id| (crate::config::get(id) as usize).clamp(MAX_RUNS, 32))
}

/// chiacraft (lod-redesign, 12-10): `core:far_span_join_same`, `fit_spans` joins neighbours of one block
/// first (smallest gap), and a run of another block only when none are left (0: smallest gap, as before).
fn span_join_same() -> bool {
    crate::config::try_by_name("core:far_span_join_same").is_some_and(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (far-float): Minecraft's natural ground blocks by name (`natural`).
const NATURAL: &[&str] = &[
    "stone",
    "dirt",
    "grass",
    "grass_block",
    "coarse_dirt",
    "podzol",
    "mycelium",
    "rooted_dirt",
    "mud",
    "clay",
    "sand",
    "red_sand",
    "gravel",
    "granite",
    "andesite",
    "diorite",
    "deepslate",
    "tuff",
    "calcite",
    "dripstone_block",
    "moss_block",
    "snow_block",
    "ice",
    "packed_ice",
    "blue_ice",
    "netherrack",
    "basalt",
    "blackstone",
    "end_stone",
    "soul_sand",
    "soul_soil",
    "bedrock",
    "magma_block",
];

/// chiacraft (lod-leaves): an imported column's own ground (column `i` of `list`'s cubes): the top
/// of its highest run that shows from afar and isn't a trunk; none if no saved cube has one.
/// chiacraft (far-float, 12-09, `core:lod_import_float`): unless that run's stack (the ground runs
/// right under it) is at most `FLOAT_MAX` thick, stands over air, a trunk or something that doesn't
/// show, and has ground runs lower down: then it floats, and the ground is looked for under it.
/// It stays a span over the ground (`column_states` keeps what stands above the ground), with
/// its own bottom face. d1c2 (12-09): the garden's giant flower heads and mushroom caps stood in
/// the far tile as solid columns to the ground, the walls in their colours.
fn imported_ground(c: &Content, list: &BTreeMap<i32, Arc<CubeTops>>, i: usize, at: IVec2, formula: i32) -> Option<i32> {
    let ground: Vec<(i32, i32, bool)> = list
        .iter()
        .rev()
        .flat_map(|(&cy, tops)| {
            tops.column(i)
                .iter()
                .rev()
                .filter(|r| shows(c, r.block) && !trunk(c, r.block))
                .map(move |r| (cy * 16 + r.bottom, cy * 16 + r.top, natural(c, r.block)))
        })
        .collect();
    if !import_float() {
        return ground.first().map(|r| r.1);
    }
    // Whether the saved cubes say what is at `y`: its cube saved, and `y` not under the lowest run
    // of a column that kept only its highest `MAX_RUNS`.
    let runs_kept = max_runs();
    let known = |y: i32| {
        let cy = y.div_euclid(16);
        list.get(&cy).is_some_and(|tops| {
            let col = tops.column(i);
            col.len() < runs_kept || col.first().is_some_and(|r| y - cy * 16 >= r.bottom)
        })
    };
    // chiacraft (lod-redesign, 12-10): whether `y` is in a trunk's run (a stem the ground list leaves out).
    let trunk_at = |y: i32| {
        let cy = y.div_euclid(16);
        list.get(&cy).is_some_and(|tops| {
            let at = y - cy * 16;
            tops.column(i)
                .iter()
                .any(|r| r.bottom <= at && at <= r.top && trunk(c, r.block))
        })
    };
    // chiacraft (lod-redesign, hox 12-10): whether a liquid's run meets `lo..=hi` (a lake over a cave never floats).
    let liquid_in = |lo: i32, hi: i32| {
        list.iter().any(|(&cy, tops)| {
            tops.column(i).iter().any(|r| {
                cy * 16 + r.bottom <= hi
                    && cy * 16 + r.top >= lo
                    && c.states
                        .get(r.block as usize)
                        .is_some_and(|st| st.liquid.is_some())
            })
        })
    };
    // chiacraft (lod-redesign, 12-10, `core:far_cap_float`): whether the run at `y` is natural by its name alone.
    let named_at = |y: i32| {
        cap_float() && {
            let cy = y.div_euclid(16);
            list.get(&cy).is_some_and(|tops| {
                let at = y - cy * 16;
                tops.column(i)
                    .iter()
                    .any(|r| r.bottom <= at && at <= r.top && shows(c, r.block) && named_natural(c, r.block))
            })
        }
    };
    let y = float_ground(&ground, known, trunk_at, liquid_in, named_at, natural_ground());
    // chiacraft (lod-redesign, 12-10, probe): every column near `core:lod_float_probe_*`, whatever the rule did:
    // all its saved runs (shown, trunk, natural) and the ground chosen, to say which path drew the garden's pillars.
    if float_probe(at, true) {
        let runs: Vec<String> = list
            .iter()
            .rev()
            .flat_map(|(&cy, tops)| {
                tops.column(i)
                    .iter()
                    .rev()
                    .map(move |r| (cy * 16 + r.bottom, cy * 16 + r.top, r.block))
            })
            .map(|(b, t, block)| {
                let flags = format!(
                    "{}{}{}",
                    if shows(c, block) { "" } else { " hidden" },
                    if trunk(c, block) { " trunk" } else { "" },
                    if natural(c, block) { " natural" } else { "" }
                );
                format!("{b}-{t} {}{flags}", c.block_of(block).name)
            })
            .collect();
        log::info!(
            "far probe ground {} {}: {:?} (first run top {:?}, formula {formula}, split {}), runs [{}]",
            at.x,
            at.y,
            y,
            ground.first().map(|r| r.1),
            natural_ground(),
            runs.join(", ")
        );
    }
    // chiacraft (far-float): the first `FLOAT_LOG` columns it moves logged, with what floats, so a
    // run says where the rule acted (a garden's flowers, or a natural overhang it must leave be).
    if let (Some(&(_, old, _)), Some(new)) = (ground.first(), y)
        && new != old
        && new < formula
        && FLOATS_LOGGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < FLOAT_LOG
        && float_log_area(at)
    {
        let what: Vec<String> = list
            .iter()
            .rev()
            .flat_map(|(&cy, tops)| {
                tops.column(i)
                    .iter()
                    .rev()
                    .map(move |r| (cy * 16 + r.bottom, cy * 16 + r.top, r.block))
            })
            .filter(|&(b, _, _)| b > new)
            .map(|(b, t, block)| format!("{b}-{t} {}", c.block_of(block).name))
            .collect();
        log::info!("far float: column {} {}: ground {old} -> {new} (formula {formula}), over it {}", at.x, at.y, what.join(", "));
    }
    y
}

/// chiacraft (lod-redesign, 12-10, `core:lod_natural_ground`): an imported column over `MAX_SPANS` spans (sorted by
/// bottom) keeps its shape: the two neighbours with the smallest gap between them become one, the taller one's
/// block, until it fits. Dropping the lowest left a busy build floating, and reaching the lowest kept span down
/// to where they began filled the cathedral portal's arch to the floor (HCCac f120-140): a wall's pieces touch
/// and join first, an opening stays.
fn fit_spans(spans: &mut Vec<Span>) {
    fit_spans_to(spans, max_spans(), span_join_same());
}

/// `fit_spans` with its budget and rule given (the tests' own).
fn fit_spans_to(spans: &mut Vec<Span>, max: usize, same_first: bool) {
    while spans.len() > max {
        let gap = |i: usize| spans[i + 1].bottom - spans[i].top;
        let same = same_first
            .then(|| {
                (0..spans.len() - 1)
                    .filter(|&i| spans[i].block == spans[i + 1].block)
                    .min_by_key(|&i| gap(i))
            })
            .flatten();
        let at = same.unwrap_or_else(|| (0..spans.len() - 1).min_by_key(|&i| gap(i)).unwrap_or(0));
        let (a, b) = (spans[at], spans[at + 1]);
        let tall = |s: &Span| s.top - s.bottom;
        spans[at] = Span {
            bottom: a.bottom.min(b.bottom),
            top: a.top.max(b.top),
            block: if tall(&b) > tall(&a) { b.block } else { a.block },
            light: brighter(a.light, b.light),
        };
        spans.remove(at + 1);
    }
}

/// chiacraft (far-float): how many moved columns `imported_ground` logs a run.
/// lod-redesign (12-10): 20000, at most `FLOAT_LOG_AREA` in each 256-block square (`float_log_area`): 2000 were all
/// used up around the spawn in 11 s, and the garden and the cathedral never showed.
const FLOAT_LOG: u32 = 20000;
const FLOAT_LOG_AREA: u32 = 24;

/// chiacraft (lod-redesign, 12-10; same keys as far-float's probe): whether `at` is within `core:lod_float_probe_r`
/// blocks of `core:lod_float_probe_x`, `_z` (r 0: off), while the run has room: 20000 lines of each kind (`ground`:
/// `imported_ground`'s choice; else the column as stored).
fn float_probe(at: IVec2, ground: bool) -> bool {
    static PROBED: [std::sync::atomic::AtomicU32; 2] = [std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0)];
    probe_near(at, 0.0) && PROBED[ground as usize].fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 40000
}

/// chiacraft (lod-redesign, 12-10): whether `at` is within `margin` blocks past either probe disc
/// (`core:lod_float_probe_x/_z/_r`, and the second, `_x2/_z2/_r2`; a radius of 0 is off).
pub(crate) fn probe_near(at: IVec2, margin: f64) -> bool {
    let key = |n: &str| crate::config::try_by_name(n).map_or(0.0, crate::config::get);
    [
        ("core:lod_float_probe_x", "core:lod_float_probe_z", "core:lod_float_probe_r"),
        ("core:lod_float_probe_x2", "core:lod_float_probe_z2", "core:lod_float_probe_r2"),
    ]
    .iter()
    .any(|(x, z, r)| {
        let r = key(r);
        let (dx, dz) = (f64::from(at.x) - key(x), f64::from(at.y) - key(z));
        r > 0.0 && dx * dx + dz * dz <= (r + margin) * (r + margin)
    })
}

/// chiacraft (lod-redesign, 12-10): whether a moved column at `at` is still under its square's `FLOAT_LOG_AREA`.
fn float_log_area(at: IVec2) -> bool {
    static AREAS: std::sync::Mutex<Option<rustc_hash::FxHashMap<(i32, i32), u32>>> = std::sync::Mutex::new(None);
    let mut areas = AREAS.lock().unwrap_or_else(|e| e.into_inner());
    let n = areas
        .get_or_insert_with(Default::default)
        .entry((at.x >> 8, at.y >> 8))
        .or_insert(0);
    *n += 1;
    *n <= FLOAT_LOG_AREA
}
static FLOATS_LOGGED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// chiacraft (far-float): `imported_ground`'s choice over `ground` (the column's ground runs,
/// highest first, as world heights `(bottom, top, natural)`); `known(y)`: whether what is at `y`
/// is saved (where it isn't, a stack is taken as standing on something). A stack with a natural
/// run is the ground; with `split` (`core:lod_natural_ground`) only up to its highest natural run's top,
/// what is built or grown on that standing on it as spans.
///
/// chiacraft (lod-redesign, 12-09, PIL): a giant flower's head on a stem that isn't a trunk, standing
/// on the grass, was one stack with land in it, so the whole of it was the ground: the far tile drew
/// it as ground of the head's colour from its top down to its neighbours', a pillar a block wide under
/// every column of the head (the garden at 20x, where the handover ring shows far tiles at 87 b; L0,
/// without the float rule, had them under every head). By what the blocks are (natural or not), not
/// by naming heads, caps, lanterns or stems: a house on the ground becomes spans on it too, which it is.
/// With `split` too, a stack with no natural run in it floats over known air however thick (a steep
/// cap's rim, one run of cap 9+ blocks tall, stood as a red wall to the ground; a cave's roof is
/// natural, so it stays), and over what isn't known (a busy cube kept only its highest `MAX_RUNS`
/// runs: hanging blossom and lantern strings) while it is thin, as before over known air.
fn float_ground(
    ground: &[(i32, i32, bool)],
    known: impl Fn(i32) -> bool,
    trunk_at: impl Fn(i32) -> bool,
    liquid_in: impl Fn(i32, i32) -> bool,
    named_at: impl Fn(i32) -> bool,
    split: bool,
) -> Option<i32> {
    let mut k = 0;
    while k < ground.len() {
        let top = ground[k].1;
        let mut bottom = ground[k].0;
        let mut land = ground[k].2;
        let mut j = k + 1;
        while j < ground.len() && ground[j].1 + 1 == bottom {
            bottom = ground[j].0;
            land |= ground[j].2;
            j += 1;
        }
        let thin = top - bottom < FLOAT_MAX;
        if split {
            let lower = j < ground.len();
            // lod-redesign (12-10, N1b, `core:far_cap_float`): soil or rock (`natural` but not by its name alone:
            // `named_at`, terracotta, sandstone, an ore) is what makes a stack land. Terracotta on its own over air is
            // a cap or a build in the land's colours, and floats as any build does; touching soil or rock (a badlands
            // slope) it is land as before. With the key off `named_at` is never true: as before.
            let soil = |r: usize| ground[r].2 && !named_at(ground[r].1);
            let soil_land = (k..j).any(soil);
            // No soil or rock in it: floats over known air or while thin.
            if !soil_land && lower && (thin || known(bottom - 1)) {
                k = j;
                continue;
            }
            // All soil or rock and thin (lod-redesign, hox 12-10): with the soil runs just under it less than
            // `NATURAL_GAP` apart taken with it while it stays thin, it floats over a trunk or over `NATURAL_GAP` known
            // blocks or more. Over a smaller gap it is an overhang and stays (ffl's grass on dirt over 2 blocks), and so
            // does a crust over a buried room.
            if soil_land && (k..j).all(soil) && thin && !liquid_in(bottom, top) {
                let (mut c, mut cb) = (j, bottom);
                while c < ground.len() && soil(c) && cb - 1 - ground[c].1 < NATURAL_GAP && top - ground[c].0 < FLOAT_MAX {
                    cb = ground[c].0;
                    c += 1;
                }
                if c < ground.len() && known(cb - 1) && (trunk_at(cb - 1) || cb - 1 - ground[c].1 >= NATURAL_GAP) {
                    k = c;
                    continue;
                }
            }
            // A stack whose top isn't natural stands on its highest natural run (a head on a stem on the grass).
            // lod-redesign (hox, 12-10): not "land from the foot up": 18% of the garden's columns are natural ground
            // over a buried build (stone and tuff 82-102 over concrete 63-81), and their ground fell to 62.
            if land && !ground[k].2 {
                return ground[k..j].iter().find(|r| r.2).map(|r| r.1).or(Some(top));
            }
            return Some(top);
        }
        let floats = !land && j < ground.len() && thin && known(bottom - 1);
        if !floats {
            return Some(top);
        }
        k = j;
    }
    None
}

pub(crate) fn impostor_block(c: &Content, s: u32) -> bool {
    drawn(c, s) && c.states[s as usize].liquid.is_none() && c.states[s as usize].sides == 0
}

/// Each channel the brighter of the two.
/// chiacraft (lod-ab, lu29): a column's biome rides in the top byte of its runs' and ground's
/// light (block light fills the low three): biome + 1, 0 for none saved or one past 254. Distant
/// tiles tint by it instead of the formula's biome, which an imported world's land doesn't follow
/// (its far jungle leaves came out the formula's savanna brown, read as bare trunks).
pub const BIOME_SHIFT: u32 = 24;

/// The biome a column's light carries (`BIOME_SHIFT`), if any.
pub fn light_biome(light: u32) -> Option<u16> {
    (light >> BIOME_SHIFT).checked_sub(1).map(|b| b as u16)
}

/// `light` with its biome (`BIOME_SHIFT`) through `table` (saved world ids and this run's, either
/// way): none where the table has no such biome or one past 254. An empty table: as it is.
fn map_light_biome(light: u32, table: &[u16]) -> u32 {
    let (Some(b), false) = (light_biome(light), table.is_empty()) else { return light };
    let rest = light & ((1 << BIOME_SHIFT) - 1);
    match table.get(b as usize) {
        Some(&n) if n < 255 => rest | (n as u32 + 1) << BIOME_SHIFT,
        _ => rest,
    }
}

pub(crate) fn brighter(a: u32, b: u32) -> u32 {
    (0..24)
        .step_by(8)
        .fold(0, |l, s| l | ((a >> s) & 0xFF).max((b >> s) & 0xFF) << s)
}

/// The block light by the run from `lo` to `hi` of column (`x`, `z`): of its cells and the ones
/// beside them, in the cubes around too.
fn light_by(cube: &Cube, around: &Around, x: usize, z: usize, lo: usize, hi: usize) -> u32 {
    let at = |x: i32, y: usize, z: i32| {
        let (cube, x, z) = match (x, z) {
            (-1, _) => (around[0].as_deref(), 15, z),
            (16, _) => (around[1].as_deref(), 0, z),
            (_, -1) => (around[2].as_deref(), x, 15),
            (_, 16) => (around[3].as_deref(), x, 0),
            _ => (Some(cube), x, z),
        };
        cube.map_or(0, |c| c.light(index(x as usize, y, z as usize)) >> 8)
    };
    let mut l = 0;
    for y in lo.saturating_sub(1)..=(hi + 1).min(15) {
        for (dx, dz) in [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)] {
            l = brighter(l, at(x as i32 + dx, y, z as i32 + dz));
        }
    }
    l
}

/// `plants` (chiacraft, far-cover: an imported world's cubes): a plant standing on a drawn block
/// is kept too, as a one-block run of a block that isn't drawn (`far_plant_block`), which the
/// column takes as its `plant` and draws nothing of (`column_states`).
/// chiacraft (batch-unpack): an imported cube's runs, worked out on the import's thread
/// (`DimTops::saved_imported_tops` keeps them).
pub struct ImportedTops(CubeTops);

/// chiacraft (batch-unpack): an imported cube's runs (`ImportedTops`): none is as our generation
/// makes it, so all differ and are checked.
pub fn imported_tops(c: &Content, cube: &Cube) -> ImportedTops {
    let mut tops = tops_of(c, cube, &[None, None, None, None], true);
    (tops.differs, tops.checked) = ([u64::MAX; 4], true);
    ImportedTops(tops)
}

/// chiacraft (cubesave, 12-08): a saved cube's runs worked out without the storage lock
/// (`save_tops`), put in with `DimTops::saved_tops`.
pub struct SaveTops(CubeTops);

/// chiacraft (cubesave): a saved cube's runs (`DimTops::saved`'s), without the lock.
pub fn save_tops(c: &Content, cube: &Cube, around: &Around) -> SaveTops {
    SaveTops(tops_of(c, cube, around, false))
}

/// chiacraft (cubesave): a run region to read without the storage lock (`DimTops::runs_read_plan`).
pub struct RunsRead {
    r: IVec2,
    lod: std::path::PathBuf,
    table: Arc<Vec<u32>>,
    biomes: Arc<Vec<u16>>,
    seen: u64,
}

impl RunsRead {
    pub fn read(&self) -> RunsDone {
        let table = &self.table;
        let id = |w: u32| if table.is_empty() { w } else { table.get(w as usize).copied().unwrap_or(0) };
        RunsDone(read_runs_file(&self.lod, self.r, &id, &self.biomes))
    }
}

/// chiacraft (cubesave): a run region as `RunsRead::read` read it.
pub struct RunsDone(Result<Vec<(IVec2, i32, CubeTops)>, String>);

fn tops_of(c: &Content, cube: &Cube, around: &Around, plants: bool) -> CubeTops {
    let keep = max_runs();
    let mut at = Box::new([0u16; 257]);
    let mut runs = Vec::new();
    for z in 0..16 {
        for x in 0..16 {
            at[z * 16 + x] = runs.len() as u16;
            let biome = cube
                .biomes
                .as_ref()
                .map(|b| b[z * 16 + x] as u32)
                .filter(|&b| b < 255)
                .map_or(0, |b| (b + 1) << BIOME_SHIFT);
            let mut column: Vec<Span> = Vec::new();
            let mut y = 0;
            while y < 16 {
                let s = cube.get(index(x, y, z));
                if !drawn(c, s) {
                    if plants && y >= 1 && far_plant_block(c, s) && drawn(c, cube.get(index(x, y - 1, z))) {
                        column.push(Span { bottom: y as i32, top: y as i32, block: s, light: biome });
                    }
                    y += 1;
                    continue;
                }
                let lo = y;
                while y < 16 && cube.get(index(x, y, z)) == s {
                    y += 1;
                }
                column.push(Span {
                    bottom: lo as i32,
                    top: y as i32 - 1,
                    block: s,
                    light: light_by(cube, around, x, z, lo, y - 1) | biome,
                });
            }
            runs.extend_from_slice(&column[column.len().saturating_sub(keep)..]);
        }
    }
    at[256] = runs.len() as u16;
    CubeTops { at, runs, differs: [0; 4], checked: false }
}

impl DimTops {
    /// chiacraft (server-load, 12-07): the runs when a rebuild's snapshot shares them, so the next
    /// change would copy them all (`Arc::make_mut`): on an imported world a cube save held the
    /// storage lock 6-10 s for that copy. The caller copies them without the lock (`unshare`).
    pub fn shared_runs(&self) -> Option<SharedRuns> {
        (Arc::strong_count(&self.cubes) > 1).then(|| SharedRuns(self.cubes.clone()))
    }

    /// chiacraft (server-load): `copy` of `held` (`shared_runs`) in place of the shared runs, if
    /// nothing changed them since (a change while shared makes new ones). Whether it was put.
    pub fn unshare(&mut self, held: SharedRuns, copy: RunsCopy) -> bool {
        if !Arc::ptr_eq(&self.cubes, &held.0) {
            return false;
        }
        drop(held);
        self.cubes = Arc::new(copy.0);
        true
    }

    /// A cube was saved as `cube`. Its columns are sent once `check` has found which of them
    /// aren't as generated (`finish_checks`).
    pub fn saved(&mut self, c: &Content, dim: u32, seed: u64, pos: IVec3, cube: &Cube, around: &Around) {
        self.saved_tops(dim, seed, pos, save_tops(c, cube, around));
    }

    /// chiacraft (cubesave, 12-08): `saved` with the cube's runs worked out already
    /// (`save_tops`, without the storage lock).
    pub fn saved_tops(&mut self, dim: u32, seed: u64, pos: IVec3, tops: SaveTops) {
        let mut tops = tops.0;
        let col = IVec2::new(pos.x, pos.z);
        let old = self.cubes.get(&col).and_then(|list| list.get(&pos.y));
        if old.is_some_and(|t| t.same_runs(&tops)) {
            return;
        }
        // Until the check says otherwise, the columns that differed before.
        tops.differs = old.map_or([0; 4], |t| t.differs);
        let tops = Arc::new(tops);
        Arc::make_mut(&mut self.cubes)
            .entry(col)
            .or_default()
            .insert(pos.y, tops.clone());
        self.dirty.insert(region(col));
        self.resident_insert(region(col));
        self.check(dim, seed, pos, tops);
    }

    /// chiacraft (test only): a cube of an imported world (`chiacraft::mc_import`), every column
    /// differing from our generation, unchecked; light from the cubes beside it left out.
    pub fn saved_imported(&mut self, c: &Content, pos: IVec3, cube: &Cube) {
        self.saved_imported_tops(pos, imported_tops(c, cube));
    }

    /// chiacraft (batch-unpack): `saved_imported` with its runs worked out already
    /// (`imported_tops`, without the storage lock).
    pub fn saved_imported_tops(&mut self, pos: IVec3, tops: ImportedTops) {
        let tops = tops.0;
        let col = IVec2::new(pos.x, pos.z);
        Arc::make_mut(&mut self.cubes)
            .entry(col)
            .or_default()
            .insert(pos.y, Arc::new(tops));
        self.dirty.insert(region(col));
        self.resident_insert(region(col));
        self.imported = true;
        // Worked out whole at the first request (`request`), from all of them.
        self.rebuild = Rebuild::Deferred;
    }

    /// chiacraft (memory-cuts): an imported region (`region`, the Minecraft region file's 32 × 32
    /// chunks) whose cubes are all in: its runs written now and let go. Held till the end, every
    /// imported column's runs (`cubes`, about 68 KB a chunk) made up some 14 GB of a 208,000-chunk
    /// import's 44 GB peak. The rebuild then reads them back a band at a time (`stream_runs`).
    pub fn finish_imported_region(&mut self, dir: &Path, r: IVec2, world_id: &mut impl FnMut(u32) -> u32) {
        if !self.dirty.remove(&r) {
            return;
        }
        let lod = dir.join("lod");
        let _ = std::fs::create_dir_all(&lod);
        if self.imported {
            let _ = std::fs::write(lod.join("imported"), b"");
        }
        self.write_batch(&lod, &[r], world_id);
        // Not written (an error): kept, and tried again at the end.
        if self.dirty.contains(&r) {
            return;
        }
        let cubes = Arc::make_mut(&mut self.cubes);
        for k in 0..REGION * REGION {
            cubes.remove(&(r * REGION + IVec2::new(k % REGION, k / REGION)));
        }
        self.resident.remove(&r);
        self.stream_runs = true;
    }

    /// chiacraft: generates the cube at `pos` again in the background, to find which columns of
    /// `tops` aren't as generated.
    fn check(&self, dim: u32, seed: u64, pos: IVec3, tops: Arc<CubeTops>) {
        let tx = self.checks.tx.clone();
        let scope = super::Scope::current().unwrap_or_else(super::Scope::now);
        checking().spawn(move || {
            scope.with(|| {
                let differs = tops.differs_from(&generated_tops(scope.content, dim, seed, pos));
                let _ = tx.send(Checked { pos, tops, differs });
            })
        });
    }

    /// chiacraft: takes in the finished checks and works out their cubes' columns again where
    /// any differ.
    pub fn finish_checks(&mut self, c: &Content, dim: u32, seed: u64) {
        let mut done = Vec::new();
        for Checked { pos, tops, differs } in self.checks.rx.try_iter() {
            let col = IVec2::new(pos.x, pos.z);
            // Saved again since: that save's own check follows.
            if !self
                .cubes
                .get(&col)
                .and_then(|list| list.get(&pos.y))
                .is_some_and(|now| Arc::ptr_eq(now, &tops))
            {
                continue;
            }
            let before = tops.differs;
            let mut now = (*tops).clone();
            (now.differs, now.checked) = (differs, true);
            let cubes = Arc::make_mut(&mut self.cubes);
            let list = cubes.get_mut(&col).expect("checked above");
            list.insert(pos.y, Arc::new(now));
            self.dirty.insert(region(col));
            // An untouched cube under no touched column changes nothing sent.
            if before != [0; 4] || list.values().any(|t| t.differs != [0; 4]) {
                done.push(pos);
            }
        }
        if done.is_empty() {
            return;
        }
        match &mut self.rebuild {
            Rebuild::Deferred => {}
            Rebuild::Running { saved, .. } => saved.extend(done),
            Rebuild::Ready => self.refresh_saved(c, dim, seed, done),
        }
    }

    /// chiacraft (lodspikes, `core:rebuild_handover`): the index regions `refresh_later` needs
    /// (those around each cube's column), read near the players with theirs (`keep_near`).
    fn refresh_regions(&self) -> impl Iterator<Item = IVec2> + '_ {
        self.refresh_later.iter().flat_map(|p| {
            let r = region(IVec2::new(p.x, p.z));
            (-1..=1).flat_map(move |z| (-1..=1).map(move |x| r + IVec2::new(x, z)))
        })
    }

    /// chiacraft (lodspikes): refreshes the cubes of `refresh_later` whose index regions are all in
    /// memory (or have no file), one at a time till 4 ms of the tick are used (8 a tick took 31-93
    /// ms, ls2); the others wait for theirs.
    pub fn refresh_later_some(&mut self, c: &Content, dim: u32, seed: u64) {
        if self.refresh_later.is_empty() || !matches!(self.rebuild, Rebuild::Ready) {
            return;
        }
        let ready = |t: &Self, p: &IVec3| {
            let r = region(IVec2::new(p.x, p.z));
            (-1..=1).all(|z| {
                (-1..=1).all(|x| {
                    let q = r + IVec2::new(x, z);
                    t.index_resident.contains(&q) || !t.index_files.contains(&q)
                })
            })
        };
        let t = std::time::Instant::now();
        let (mut n, mut i) = (0, 0);
        while i < self.refresh_later.len() && t.elapsed() < std::time::Duration::from_millis(4) {
            if ready(self, &self.refresh_later[i]) {
                let p = self.refresh_later.swap_remove(i);
                self.refresh_saved(c, dim, seed, [p]);
                n += 1;
            } else {
                i += 1;
            }
        }
        if n > 0 {
            log::debug!(
                target: "load",
                "saved LOD: {n} cubes saved during the rebuild refreshed in {:.1} ms, {} left",
                t.elapsed().as_secs_f64() * 1000.0,
                self.refresh_later.len()
            );
        }
    }

    fn refresh_saved(&mut self, c: &Content, dim: u32, seed: u64, positions: impl IntoIterator<Item = IVec3>) {
        let snap = Snapshot::new(c, dim, seed, u32::MAX);
        let mut refresh = FxHashSet::default();
        let mut checked = FxHashSet::default();
        for pos in positions {
            let col = IVec2::new(pos.x, pos.z);
            refresh.insert(col);
            let imported = self.imported;
            for start in Self::scatter(snap, col).filter(|_| !imported) {
                if (start.lo.y.div_euclid(16)..=start.hi.y.div_euclid(16)).contains(&pos.y) && checked.insert((start.feature, start.pos)) {
                    self.update_scatter(snap, &start, &mut refresh);
                }
            }
        }
        for col in refresh {
            self.refresh(c, dim, seed, col);
        }
    }

    /// Build saved terrain only when someone enters this dimension.
    pub fn request(&mut self, c: &'static Content, dim: u32, seed: u64) -> bool {
        static PROBE: std::sync::Once = std::sync::Once::new();
        PROBE.call_once(|| scatter_probe(c, dim, seed));
        if std::mem::take(&mut self.recheck) {
            self.recheck_regions.clear();
            for (col, list) in self.cubes.iter() {
                for (&y, tops) in list.iter().filter(|(_, t)| !t.checked) {
                    self.check(dim, seed, IVec3::new(col.x, y, col.y), tops.clone());
                }
            }
        }
        // chiacraft: regions read since (`ensure`, `keep_near`).
        for r in std::mem::take(&mut self.recheck_regions) {
            for i in 0..REGION * REGION {
                let col = r * REGION + IVec2::new(i % REGION, i / REGION);
                let Some(list) = self.cubes.get(&col) else { continue };
                for (&y, tops) in list.iter().filter(|(_, t)| !t.checked) {
                    self.check(dim, seed, IVec3::new(col.x, y, col.y), tops.clone());
                }
            }
        }
        match self.rebuild {
            Rebuild::Ready => return true,
            Rebuild::Running { .. } => return false,
            Rebuild::Deferred => {}
        }
        let (done_tx, done) = crossbeam_channel::bounded(1);
        let keep_running = Arc::new(());
        let alive = Arc::downgrade(&keep_running);
        let mut snapshot = DimTops { cubes: self.cubes.clone(), imported: self.imported, ..DimTops::default() };
        let stream = std::mem::take(&mut self.stream_runs);
        // chiacraft (lodstall): for the index the rebuild writes itself.
        let (world, biome_world, lod_dir, mut old_files) =
            (self.world.clone(), self.biome_world.clone(), self.lod_dir.clone(), self.index_files.clone());
        // chiacraft (lodstale): an old index's files are written over region by region; those it
        // has and the new one hasn't are removed (`write_index_regions`' emptied).
        old_files.extend(self.stale_files.iter().copied());
        let stale = self.stale_files.clone();
        let swap_tx = (!stale.is_empty()).then(|| {
            let (tx, rx) = crossbeam_channel::unbounded();
            self.swaps = Some(rx);
            self.swaps_sent = 0;
            tx
        });
        let (old_table, old_biomes) = (self.runtime.clone(), self.biome_runtime.clone());
        let centers = self.keep_centers.clone();
        if stream {
            snapshot.on_disk = self.on_disk.clone();
            snapshot.lod_dir = self.lod_dir.clone();
            snapshot.runtime = self.runtime.clone();
            snapshot.biome_runtime = self.biome_runtime.clone();
            snapshot.unreadable = self.unreadable.clone();
            snapshot.resident = self.resident.clone();
        }
        // chiacraft: cubes saved while their check ran (the game closed) are checked again; till
        // then they count as they did before. (Streamed runs are checked when read near players.)
        for (col, list) in self.cubes.iter() {
            for (&y, tops) in list.iter().filter(|(_, t)| !t.checked) {
                self.check(dim, seed, IVec3::new(col.x, y, col.y), tops.clone());
            }
        }
        crate::background().spawn(move || {
            let snap = Snapshot::new(c, dim, seed, u32::MAX);
            // chiacraft (lod-ab, 11-29): the regions in bands, a row of regions each, low z first;
            // with every run in memory already, one band of all. A streamed band's runs are read
            // as it comes and let go once no band left needs them: scatter starts reach at most a
            // region (their columns are worked out after the next row's starts are marked), and an
            // imported world has none, so only its own row is in memory.
            let mut all: FxHashSet<IVec2> = snapshot.cubes.keys().map(|&c| region(c)).collect();
            all.extend(snapshot.on_disk.keys().copied());
            let bands: Vec<Vec<IVec2>> = if stream {
                let mut rows: BTreeMap<i32, Vec<IVec2>> = BTreeMap::new();
                for r in all {
                    rows.entry(r.y).or_default().push(r);
                }
                rows.into_values().collect()
            } else {
                vec![all.into_iter().collect()]
            };
            let table = snapshot.runtime.clone();
            let runtime_id = move |w: u32| if table.is_empty() { w } else { table.get(w as usize).copied().unwrap_or(0) };
            let cols_of = |t: &DimTops, band: &[IVec2]| -> Vec<IVec2> {
                let mut out = Vec::new();
                for &r in band {
                    for i in 0..REGION * REGION {
                        let col = r * REGION + IVec2::new(i % REGION, i / REGION);
                        if t.cubes.contains_key(&col) {
                            out.push(col);
                        }
                    }
                }
                out
            };
            let mut refresh = FxHashSet::default();
            let mut checked = FxHashSet::default();
            // chiacraft: each column's scatter starts and then its columns worked out on every core
            // (one thread took over 25 minutes for an imported world's 208,000 chunks), stored in
            // order after; the same index.
            use rayon::prelude::*;
            // Its own few threads: on rayon's shared pool the rebuild queued ahead of the jobs that
            // load the world, which then never came in (vdours6: 'loaded' timed out).
            static POOL: crate::Pool = crate::Pool::new();
            let pool = crate::pool(&POOL, "lod rebuild", (crate::workers() / 2).max(1), true);
            pool.install(|| {
            let t0 = std::time::Instant::now();
            // chiacraft (batch-unpack, 12-06): what the process holds as the rebuild starts, so
            // its own peak can be told from what came before it.
            let gb = |b: u64| b as f64 / (1u64 << 30) as f64;
            log::info!(
                "saved LOD rebuild: starts with {:.2} GB in memory, {:.2} GB committed (commit peak so far {:.2} GB)",
                gb(crate::diag::memory()), gb(crate::diag::commit_now()), gb(crate::diag::commit_peak())
            );
            let (mut t_starts, mut t_scatter) = (std::time::Duration::ZERO, std::time::Duration::ZERO);
            let (mut n_cols, mut n_starts, mut most) = (0usize, 0usize, 0usize);
            // Scatter starts of a band's columns found and checked, their columns marked to work out.
            let mut scatter = |snapshot: &mut DimTops, band: &[IVec2], refresh: &mut FxHashSet<IVec2>| -> bool {
                let t = std::time::Instant::now();
                let cols = cols_of(snapshot, band);
                let starts: Vec<Vec<Arc<Start>>> = cols
                    .par_iter()
                    .map(|&col| if alive.strong_count() == 0 || snapshot.imported { Vec::new() } else { Self::scatter(snap, col).collect() })
                    .collect();
                if alive.strong_count() == 0 {
                    return false;
                }
                t_starts += t.elapsed();
                let t = std::time::Instant::now();
                let unique: Vec<Arc<Start>> = starts
                    .into_iter()
                    .flatten()
                    .filter(|start| checked.insert((start.feature, start.pos)))
                    .collect();
                let edited: Vec<bool> = unique
                    .par_iter()
                    .map(|start| alive.strong_count() != 0 && snapshot.scatter_edited(snap, start))
                    .collect();
                if alive.strong_count() == 0 {
                    return false;
                }
                for (start, edited) in unique.iter().zip(edited) {
                    snapshot.mark_scatter(snap, start, edited, refresh);
                }
                n_starts += unique.len();
                t_scatter += t.elapsed();
                true
            };
            // chiacraft (lodstall, 12-05): an imported world's index written a band at a time, its
            // columns let go once written (but those near the players): held whole till the end,
            // an import's 92 million columns (about 10 GB) paged the laptop's 16 GB, and the server
            // stalled for up to 50 s around the handover (lfs_a). An import has no scatter, so a
            // band's columns are final once it is worked out.
            let index_ok = !world.is_empty() && !lod_dir.as_os_str().is_empty();
            let by_band = index_ok && stream && snapshot.imported;
            let id = |s: u32| world.get(&s).copied();
            let of = |p: &IVec2| p.div_euclid(IVec2::splat(REGION_BLOCKS));
            // chiacraft (lodstale): the columns the old index has in the regions about to be written
            // that `wanted` names, read before their files are written over.
            let old_of = |wanted: &(dyn Fn(&IVec2) -> bool + Sync)| -> FxHashMap<IVec2, Vec<IVec2>> {
                if swap_tx.is_none() {
                    return FxHashMap::default();
                }
                let list: Vec<IVec2> = stale.iter().filter(|r| wanted(r)).copied().collect();
                list.par_iter()
                    .filter_map(|&r| {
                        let (cols, _) = read_index_file(&lod_dir, r, &old_table, &old_biomes)?;
                        Some((r, cols.into_iter().map(|(p, _)| p).collect()))
                    })
                    .collect()
            };
            // chiacraft (lodstale): each region written (or emptied, or left to the server) sent as
            // a swap: its columns now, and gone markers for the old index's columns it lost.
            let send_swaps = |w: &IndexWritten, columns: &Columns, keys: &[IVec2], mut old: FxHashMap<IVec2, Vec<IVec2>>| {
                let Some(tx) = &swap_tx else { return };
                let regions: FxHashSet<IVec2> = w.regions.iter().chain(&w.emptied).chain(&w.skipped).copied().collect();
                let mut by: FxHashMap<IVec2, Vec<LodColumn>> = FxHashMap::default();
                for p in keys {
                    let r = of(p);
                    if regions.contains(&r) {
                        by.entry(r).or_default().push(columns[p].clone());
                    }
                }
                for r in regions {
                    let mut cols = by.remove(&r).unwrap_or_default();
                    if let Some(before) = old.remove(&r) {
                        let now: FxHashSet<IVec2> = cols.iter().map(|c| IVec2::new(c.x, c.z)).collect();
                        cols.extend(before.into_iter().filter(|p| !now.contains(p)).map(gone_column));
                    }
                    if !cols.is_empty() && tx.send((r, cols)).is_err() {
                        return;
                    }
                }
            };
            let mut early = IndexWritten::default();
            let mut written: FxHashSet<IVec2> = FxHashSet::default();
            let mut index_time = std::time::Duration::ZERO;
            if index_ok {
                let _ = std::fs::create_dir_all(&lod_dir);
                // Gone while the regions are written: a save cut short leaves no index, not a wrong one.
                let _ = std::fs::remove_file(lod_dir.join("index.bin"));
            }
            for i in 0..bands.len() {
                if stream {
                    let (lo, hi) = if snapshot.imported { (i, i) } else { (i.saturating_sub(1), (i + 2).min(bands.len() - 1)) };
                    let wanted: FxHashSet<IVec2> = bands[lo..=hi].iter().flatten().copied().collect();
                    let going: Vec<IVec2> = snapshot.resident.iter().filter(|r| !wanted.contains(r)).copied().collect();
                    if !going.is_empty() {
                        let cubes = Arc::make_mut(&mut snapshot.cubes);
                        for r in &going {
                            for k in 0..REGION * REGION {
                                cubes.remove(&(*r * REGION + IVec2::new(k % REGION, k / REGION)));
                            }
                            snapshot.resident.remove(r);
                        }
                    }
                    let want: Vec<IVec2> = wanted.into_iter().collect();
                    snapshot.load(&want, &runtime_id);
                    snapshot.recheck_regions.clear();
                    most = most.max(snapshot.cubes.values().map(|l| l.len()).sum());
                }
                if i == 0 && !scatter(&mut snapshot, &bands[0], &mut refresh) {
                    return;
                }
                if i + 1 < bands.len() && !scatter(&mut snapshot, &bands[i + 1], &mut refresh) {
                    return;
                }
                let band: FxHashSet<IVec2> = bands[i].iter().copied().collect();
                let own = cols_of(&snapshot, &bands[i]);
                n_cols += own.len();
                refresh.extend(own);
                let mut order: Vec<IVec2> = refresh.iter().filter(|&&c| band.contains(&region(c))).copied().collect();
                refresh.retain(|c| !band.contains(&region(*c)));
                order.sort_unstable_by_key(|p| (p.x, p.y));
                // chiacraft (lod-ab, 11-29): worked out and applied a part at a time. Collected whole
                // first, every chunk column's states stood beside the columns they made: the 411,610-chunk
                // import (g3f) held 72 GB mid-rebuild. Applied in the same order, so the same result.
                for part in order.chunks(REBUILD_PART) {
                    let states: Vec<_> = part
                        .par_iter()
                        .map(|&col| if alive.strong_count() == 0 { Vec::new() } else { snapshot.column_states(c, dim, seed, col) })
                        .collect();
                    if alive.strong_count() == 0 {
                        return;
                    }
                    for s in states {
                        snapshot.apply(s);
                    }
                    // The rebuild hands over its columns whole (`finish_rebuild` writes every region
                    // and sends every column): what changed is not kept, one entry a column.
                    snapshot.changed.clear();
                    snapshot.index_dirty.clear();
                }
                if by_band && alive.strong_count() > 0 {
                    let t = std::time::Instant::now();
                    let cols: Vec<IVec2> = snapshot.columns.keys().filter(|p| band.contains(&of(p))).copied().collect();
                    let old = old_of(&|r| band.contains(r));
                    let keys = if swap_tx.is_some() { cols.clone() } else { Vec::new() };
                    let w = write_index_regions(&lod_dir, cols, &snapshot.columns, &snapshot.edited_scatter, &old_files, &biome_world, &|r| band.contains(r), &id);
                    // Skipped and failed regions go with the rest at the end.
                    let sent = IndexWritten { regions: w.regions.clone(), emptied: w.emptied.clone(), ..IndexWritten::default() };
                    send_swaps(&sent, &snapshot.columns, &keys, old);
                    let near = near_regions(&centers.lock().map(|c| c.clone()).unwrap_or_default());
                    let gone: FxHashSet<IVec2> = w.regions.iter().filter(|r| !near.contains(r)).copied().collect();
                    snapshot.columns.retain(|p, _| !gone.contains(&of(p)));
                    snapshot.edited_scatter.retain(|p, _| !gone.contains(&of(p)));
                    // Skipped and failed regions are tried again with the rest at the end.
                    written.extend(w.regions.iter().copied());
                    early.regions.extend(w.regions);
                    early.emptied.extend(w.emptied);
                    early.columns += w.columns;
                    index_time += t.elapsed();
                }
            }
            // Columns marked outside every band (a start's blocks past the saved regions).
            let mut order: Vec<IVec2> = refresh.into_iter().collect();
            if order.iter().any(|c| written.contains(&region(*c))) {
                log::error!("saved LOD rebuild: columns left to work out in a region already written; its index file is out of date till the region changes");
            }
            order.sort_unstable_by_key(|p| (p.x, p.y));
            for part in order.chunks(REBUILD_PART) {
                let states: Vec<_> = part.par_iter().map(|&col| snapshot.column_states(c, dim, seed, col)).collect();
                for s in states {
                    snapshot.apply(s);
                }
                snapshot.changed.clear();
                snapshot.index_dirty.clear();
            }
            log::info!(
                "saved LOD rebuild: {} chunk columns in {} bands (at most {} cubes in memory), {} scatter starts; starts {:.1} s, scatter {:.1} s, all {:.1} s on {} threads; process memory peak {:.2} GB, commit peak {:.2} GB",
                n_cols, bands.len(), most, n_starts, t_starts.as_secs_f32(), t_scatter.as_secs_f32(), t0.elapsed().as_secs_f32(), rayon::current_num_threads(),
                crate::diag::memory_peak() as f64 / (1u64 << 30) as f64,
                gb(crate::diag::commit_peak())
            );
            // chiacraft (lodstall, 12-05): the whole index written here, on the rebuild's own
            // threads. Written by the server thread at its next save, it held the server 180 s on
            // the laptop (lfi_c3: no chat, no /tp, no saves) for an import's 92 million columns.
            let index = (index_ok && alive.strong_count() > 0).then(|| {
                let t = std::time::Instant::now();
                let cols: Vec<IVec2> = snapshot.columns.keys().filter(|p| !written.contains(&of(p))).copied().collect();
                let old = old_of(&|r| !written.contains(r));
                let keys = if swap_tx.is_some() { cols.clone() } else { Vec::new() };
                let mut w = write_index_regions(&lod_dir, cols, &snapshot.columns, &snapshot.edited_scatter, &old_files, &biome_world, &|r| !written.contains(r), &id);
                send_swaps(&w, &snapshot.columns, &keys, old);
                w.regions.append(&mut early.regions);
                w.emptied.append(&mut early.emptied);
                w.columns += early.columns;
                // chiacraft (lodstall): only the regions near the players go to the server (and
                // those it has to write itself); it reads the others from their files as needed.
                // The rest are let go here, on the rebuild's thread.
                if w.failed == 0 {
                    let mut keep = near_regions(&centers.lock().map(|c| c.clone()).unwrap_or_default());
                    keep.extend(w.skipped.iter().copied());
                    // index-key: skip (bookkeeping: no column is made here; `build.rs` `index_hash`)
                    // chiacraft (wd1b, 12-11, `core:purge_paced`): the columns let go here are freed a
                    // region at a time with a purge every ~32 MB, on this thread, before `done` is
                    // sent: WD1a's rebuild end dropped 1.4 GB at once and it went back to Windows in
                    // one pass 1.1 s later (a 59.9 ms frame). Off: the retain below frees them at once.
                    if super::let_go::purge_paced() {
                        let gone = snapshot.columns.take_regions(|r| !keep.contains(&r));
                        super::let_go::free_here("the rebuild's columns not kept", gone);
                    }
                    // index-key: end skip
                    snapshot.columns.retain(|p, _| keep.contains(&of(p)));
                    snapshot.edited_scatter.retain(|p, _| keep.contains(&of(p)));
                }
                log::info!(
                    "saved LOD index written by the rebuild: {} regions ({} columns{}), {} left to the server (ids not in the save yet), {} failed, in {:.2} s; {} columns kept for the server",
                    w.regions.len(),
                    w.columns,
                    if by_band { ", a band at a time" } else { "" },
                    w.skipped.len(),
                    w.failed,
                    (index_time + t.elapsed()).as_secs_f32(),
                    snapshot.columns.len()
                );
                w
            });
            let swapped = swap_tx.is_some() && index.as_ref().is_some_and(|w| w.failed == 0);
            drop(swap_tx);
            // chiacraft (lodspikes): the regions in memory worked out here, not on the server thread.
            let resident = rebuild_handover().then(|| {
                let of = |p: &IVec2| p.div_euclid(IVec2::splat(REGION_BLOCKS));
                snapshot.columns.keys().map(of).chain(snapshot.edited_scatter.keys().map(of)).collect()
            });
            let _ = done_tx.send(Rebuilt { columns: snapshot.columns, edited_scatter: snapshot.edited_scatter, index, swapped, resident });
            });
        });
        self.rebuild = Rebuild::Running { done, saved: FxHashSet::default(), _keep_running: keep_running, _counted: RebuildCounted::new() };
        false
    }

    /// Publish the rebuilt index and bring it up to date with saves made during the rebuild.
    pub fn finish_rebuild(&mut self, c: &Content, dim: u32, seed: u64) -> bool {
        let Rebuild::Running { done, saved, .. } = &mut self.rebuild else { return false };
        let Ok(mut snapshot) = done.try_recv() else { return false };
        let saved = std::mem::take(saved);
        let t0 = std::time::Instant::now();
        self.rebuild = Rebuild::Ready;
        let old_columns = std::mem::replace(&mut self.columns, std::mem::take(&mut snapshot.columns));
        let old_marks = std::mem::replace(&mut self.edited_scatter, std::mem::take(&mut snapshot.edited_scatter));
        // chiacraft (lodspikes, `core:rebuild_handover`): what was there freed on a thread of its own.
        if rebuild_handover() {
            // chiacraft (rf2): timed, and paced with `core:lod_let_go_paced` (`let_go`).
            let items = old_columns.len + old_marks.len();
            let cols = old_columns.regions.into_values().flat_map(|m| m.into_iter().map(drop));
            super::let_go::let_go("the index before the rebuild", items, cols.chain(old_marks.into_iter().map(drop)));
        } else {
            drop((old_columns, old_marks));
        }
        let t_swap = t0.elapsed();
        let resident = snapshot.resident.take();
        // chiacraft (lodstall): what the rebuild's thread wrote is on disk; the server writes
        // only the regions it left (and those saves change since) and the manifest.
        match snapshot.index {
            Some(w) if w.failed == 0 => {
                self.index_all = false;
                for r in &w.emptied {
                    self.index_files.remove(r);
                }
                self.index_files.extend(w.regions.iter().copied());
                // Nothing to write else: the manifest is still written (`index_hash` is not this one).
                self.index_hash = 0;
                // Only the regions near the players came (and those left to write): the others
                // are read from their files as needed.
                let of = |p: &IVec2| p.div_euclid(IVec2::splat(REGION_BLOCKS));
                self.index_resident = match resident {
                    Some(mut set) => {
                        set.extend(w.skipped.iter().copied());
                        set
                    }
                    None => self
                        .columns
                        .keys()
                        .map(of)
                        .chain(self.edited_scatter.keys().map(of))
                        .chain(w.skipped.iter().copied())
                        .collect(),
                };
                self.index_dirty.extend(w.skipped);
            }
            _ => {
                self.index_all = true;
                // Worked out whole: every region's index is in memory, none to read.
                let of = |p: &IVec2| p.div_euclid(IVec2::splat(REGION_BLOCKS));
                self.index_resident = match resident {
                    Some(mut set) => {
                        set.extend(self.index_files.iter().copied());
                        set
                    }
                    None => self
                        .columns
                        .keys()
                        .map(of)
                        .chain(self.edited_scatter.keys().map(of))
                        .chain(self.index_files.iter().copied())
                        .collect(),
                };
            }
        }
        let t_resident = t0.elapsed();
        let n_saved = saved.len();
        // chiacraft (lodspikes): each refreshed column read the index regions around it from
        // their files on the server thread (50 cubes: 356 ms, ls1); later, once they are read in.
        if rebuild_handover() {
            self.refresh_later.extend(saved);
        } else {
            self.refresh_saved(c, dim, seed, saved);
        }
        self.stale_files.clear();
        log::info!(
            "rebuilt saved LOD put in: {:.1} ms on the server thread (maps swapped {:.1}, regions in memory {:.1}, {n_saved} cubes saved meanwhile refreshed {:.1}, {} left for later)",
            t0.elapsed().as_secs_f64() * 1000.0,
            t_swap.as_secs_f64() * 1000.0,
            (t_resident - t_swap).as_secs_f64() * 1000.0,
            (t0.elapsed() - t_resident).as_secs_f64() * 1000.0,
            self.refresh_later.len()
        );
        if snapshot.swapped {
            // chiacraft (lodstale): the players have every rebuilt region (the swaps, taken after
            // this); what saves changed meanwhile goes out as changes.
            log::info!("rebuilt saved LOD for dimension {dim}: {} columns; the regions went out as they were written", self.columns.len());
            return false;
        }
        self.changed.clear();
        log::info!("rebuilt saved LOD for dimension {dim}: {} columns", self.columns.len());
        true
    }

    /// chiacraft (lodstale): the regions the rebuild wrote since the last call, each its columns
    /// and gone markers (`swaps`), to send as later parts of the whole list the players have
    /// (`ToClient::LodColumns` `part`): each region swapped in place, nothing cleared first. A
    /// player joining after is sent them from their files (`stale_by_region`).
    pub fn take_swaps(&mut self) -> Vec<(IVec2, Vec<LodColumn>)> {
        let Some(rx) = &self.swaps else { return Vec::new() };
        let mut out = Vec::new();
        loop {
            match rx.try_recv() {
                Ok(s) => out.push(s),
                Err(crossbeam_channel::TryRecvError::Empty) => break,
                Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    log::info!(
                        "saved LOD rebuild: {} regions swapped in for the old index's as they were written",
                        self.swaps_sent + out.len()
                    );
                    self.swaps = None;
                    break;
                }
            }
        }
        self.swaps_sent += out.len();
        if !matches!(self.rebuild, Rebuild::Ready) {
            for (r, cols) in &out {
                if cols.iter().any(|c| c.top != u32::MAX) {
                    self.stale_files.insert(*r);
                } else {
                    self.stale_files.remove(r);
                }
            }
        }
        out
    }

    /// chiacraft (lodstale): while a rebuild runs, the old index's regions (and those the rebuild
    /// wrote since) from their files, nearest `near` (a chunk column) first, as `columns_by_region`
    /// sends a whole index's. A region that can't be read is left out: the rebuild sends it.
    pub fn stale_by_region(&self, near: IVec2) -> Vec<Vec<LodColumn>> {
        if self.stale_files.is_empty() || matches!(self.rebuild, Rebuild::Ready) {
            return Vec::new();
        }
        let t0 = std::time::Instant::now();
        let list: Vec<IVec2> = self.stale_files.iter().copied().collect();
        let mut read: Vec<(IVec2, Vec<LodColumn>)> = Vec::new();
        let mut failed = 0;
        for (r, part) in self.read_index_regions(&list) {
            match part {
                Some((cols, _)) => read.push((r, cols.into_iter().map(|(_, c)| c).collect())),
                None => failed += 1,
            }
        }
        let at = region(near);
        read.sort_unstable_by_key(|(r, _)| ((*r - at).length_squared(), r.x, r.y));
        log::info!(
            "saved LOD index being rebuilt: {} regions ({} columns) sent as they are on disk, {failed} unreadable, in {:.2} s",
            read.len(),
            read.iter().map(|(_, c)| c.len()).sum::<usize>(),
            t0.elapsed().as_secs_f32()
        );
        read.into_iter().map(|(_, cols)| cols).collect()
    }

    fn scatter(snap: Snapshot<'_>, col: IVec2) -> impl Iterator<Item = Arc<Start>> {
        let def = snap.def();
        let starts = if def.features.iter().any(|f| f.impostor_grid().is_some()) {
            crate::features::column_starts(snap.c, def, snap.dim, snap.seed, col.x, col.y)
        } else {
            Arc::default()
        };
        (0..starts.len()).filter_map(move |i| {
            let start = &starts[i];
            def.features[start.feature]
                .impostor_grid()
                .map(|_| start.clone())
        })
    }

    fn saved_runs(&self, p: IVec3) -> Option<&[Span]> {
        Some(
            self.cubes
                .get(&IVec2::new(p.x.div_euclid(16), p.z.div_euclid(16)))?
                .get(&p.y.div_euclid(16))?
                .column(((p.z & 15) * 16 + (p.x & 15)) as usize),
        )
    }

    fn update_scatter(&mut self, snap: Snapshot<'_>, start: &Start, refresh: &mut FxHashSet<IVec2>) {
        let edited = self.scatter_edited(snap, start);
        self.mark_scatter(snap, start, edited, refresh);
    }

    /// chiacraft: whether saved cubes changed what `start` puts (read only, so a rebuild asks it
    /// on every core).
    fn scatter_edited(&self, snap: Snapshot<'_>, start: &Start) -> bool {
        let f = &snap.def().features[start.feature];
        let preview = Snapshot { before: f.stage, ..snap };
        start.lod_blocks(preview).iter().any(|&(p, state)| {
            let Some(runs) = self.saved_runs(p) else { return false };
            let y = p.y.rem_euclid(16);
            if runs.len() == max_runs() && y < runs[0].bottom {
                return false;
            }
            impostor_block(snap.c, state)
                && !runs
                    .iter()
                    .any(|span| span.bottom <= y && y <= span.top && span.block == state)
                && snap.read(p) == state
        })
    }

    /// chiacraft: `update_scatter`'s marks for `start` once `edited` is known.
    fn mark_scatter(&mut self, snap: Snapshot<'_>, start: &Start, edited: bool, refresh: &mut FxHashSet<IVec2>) {
        let f = &snap.def().features[start.feature];
        let preview = Snapshot { before: f.stage, ..snap };
        let origin = IVec2::new(start.pos.x, start.pos.z);
        self.ensure_index(origin.div_euclid(IVec2::splat(REGION_BLOCKS)));
        let was_edited = self
            .edited_scatter
            .get(&origin)
            .is_some_and(|marks| marks.contains(&f.id));
        if edited == was_edited {
            return;
        }
        self.index_dirty
            .insert(origin.div_euclid(IVec2::splat(REGION_BLOCKS)));
        if edited {
            let marks = self.edited_scatter.entry(origin).or_default();
            marks.push(f.id);
            marks.sort_unstable();
        } else if let Some(marks) = self.edited_scatter.get_mut(&origin) {
            marks.retain(|&id| id != f.id);
            if marks.is_empty() {
                self.edited_scatter.remove(&origin);
            }
        }
        refresh.insert(origin.div_euclid(IVec2::splat(16)));
        for &(p, state) in start.lod_blocks(preview) {
            if drawn(snap.c, state) {
                refresh.insert(IVec2::new(p.x.div_euclid(16), p.z.div_euclid(16)));
            }
        }
    }

    /// Works out the 256 columns of cube column `col` again.
    fn refresh(&mut self, c: &Content, dim: u32, seed: u64, col: IVec2) {
        // chiacraft: the scatter marks it reads, of starts in the regions around it too.
        let r = region(col);
        for z in -1..=1 {
            for x in -1..=1 {
                self.ensure_index(r + IVec2::new(x, z));
            }
        }
        let now = self.column_states(c, dim, seed, col);
        self.apply(now);
    }

    /// chiacraft: stores what `column_states` worked out, noting the columns that changed.
    fn apply(&mut self, states: Vec<(IVec2, Option<LodColumn>)>) {
        for (p, now) in states {
            self.ensure_index(p.div_euclid(IVec2::splat(REGION_BLOCKS)));
            match now {
                Some(now) if self.columns.get(&p) != Some(&now) => {
                    self.columns.insert(p, now);
                    self.changed.push(p);
                    self.index_dirty
                        .insert(p.div_euclid(IVec2::splat(REGION_BLOCKS)));
                }
                Some(_) => {}
                None => {
                    if self.columns.remove(&p).is_some() {
                        self.changed.push(p);
                        self.index_dirty
                            .insert(p.div_euclid(IVec2::splat(REGION_BLOCKS)));
                    }
                }
            }
        }
    }

    /// chiacraft: `refresh`'s work for chunk column `col` without storing it (each of its columns
    /// as it is now, `None` for the terrain's own), so a rebuild can do it on every core.
    fn column_states(&self, c: &Content, dim: u32, seed: u64, col: IVec2) -> Vec<(IVec2, Option<LodColumn>)> {
        let mut out = Vec::new();
        let def = &c.dims[dim as usize];
        let empty = BTreeMap::new();
        let list = self.cubes.get(&col).unwrap_or(&empty);
        let sea = def.sea_level();
        let snap = Snapshot::new(c, dim, seed, u32::MAX);
        let mut natural: [_; 256] = std::array::from_fn(|_| Vec::new());
        let mut remaining: [_; 256] = std::array::from_fn(|_| Vec::new());
        for start in Self::scatter(snap, col).filter(|_| !self.imported) {
            let f = &def.features[start.feature];
            let origin = IVec2::new(start.pos.x, start.pos.z);
            let edited = self
                .edited_scatter
                .get(&origin)
                .is_some_and(|ids| ids.contains(&f.id));
            let blocks = start.lod_blocks(Snapshot { before: f.stage, ..snap });
            if !blocks.iter().any(|&(_, state)| impostor_block(c, state)) {
                continue;
            }
            for &(p, state) in blocks {
                if IVec2::new(p.x.div_euclid(16), p.z.div_euclid(16)) != col
                    || !drawn(c, state)
                    || c.states[state as usize].liquid.is_some()
                {
                    continue;
                }
                let index = ((p.z & 15) * 16 + (p.x & 15)) as usize;
                if !edited {
                    natural[index].push((p.y, state));
                } else if !list.contains_key(&p.y.div_euclid(16)) && snap.read(p) == state {
                    remaining[index].push(Span { bottom: p.y, top: p.y, block: state, light: 0 });
                }
            }
        }
        for blocks in &mut natural {
            blocks.sort_unstable();
        }
        for i in 0..256 {
            let (x, z) = (col.x * 16 + (i % 16) as i32, col.y * 16 + (i / 16) as i32);
            let p = IVec2::new(x, z);
            // chiacraft: a column no saved cube changed from how it was generated is the terrain's.
            if !list.values().any(|t| t.differs(i)) && remaining[i].is_empty() && !self.edited_scatter.contains_key(&p) {
                out.push((p, None));
                continue;
            }
            let Some(t) = def.column(seed, x, z) else { continue };
            // As distant terrain shows it untouched: the ground, or the sea over it.
            let (mut fy, mut ftop) = match sea {
                Some(s) if t.height < s => (s, u32::MAX),
                _ => (t.height, def.surface_block(seed, x, z)),
            };
            let mut ground = t.height.div_euclid(16);
            // chiacraft (lod-leaves, `core:lod_import_ground`): an imported world's land isn't our
            // formula's. Where the formula's ground stands over the import's own (its highest block
            // that shows from afar and isn't a trunk), everything under it was cut: a coast lower
            // than our land lost its crowns (leaves don't show) and stood its trunks as pillars of
            // ground (lc10, 12-03). There the column stands on its own ground, what is on it spans.
            // Elsewhere nothing changes (a castle's roof never becomes its ground).
            if self.imported
                && import_ground()
                && let Some(y) = imported_ground(c, list, i, p, fy)
                && y < fy
            {
                // `ftop` 0: never the formula's own ground, so the column is always kept.
                (fy, ftop, ground) = (y, 0, y.div_euclid(16));
            }
            let lowest = list.keys().next().copied().unwrap_or(ground);
            let highest = list
                .keys()
                .next_back()
                .copied()
                .unwrap_or(ground)
                .max(ground);
            // What rises above the ground, from the ground up; the rest stays the ground.
            let mut spans: Vec<Span> = Vec::new();
            // chiacraft (far-cover): the saved plants (`tops_of` with plants), by height.
            let mut plants: Vec<(i32, u32)> = Vec::new();
            for (&cy, tops) in list.range(lowest..=highest) {
                for r in tops.column(i) {
                    if !drawn(c, r.block) {
                        plants.push((cy * 16 + r.bottom, r.block));
                        continue;
                    }
                    let top = cy * 16 + r.top;
                    let mut bottom = (cy * 16 + r.bottom).max(fy + 1);
                    let mut push = |bottom, top| {
                        if bottom > top {
                            return;
                        }
                        match spans.last_mut() {
                            Some(prev) if prev.top + 1 == bottom && prev.block == r.block => {
                                (prev.top, prev.light) = (top, brighter(prev.light, r.light));
                            }
                            _ => spans.push(Span { bottom, top, ..*r }),
                        }
                    };
                    for &(y, block) in &natural[i] {
                        if block == r.block && y >= bottom && y <= top {
                            push(bottom, y - 1);
                            bottom = y + 1;
                        }
                    }
                    push(bottom, top);
                }
            }
            if !remaining[i].is_empty() {
                spans.extend(remaining[i].iter().copied().filter(|span| span.bottom > fy));
                spans.sort_unstable_by_key(|span| (span.bottom, span.block));
                spans.dedup();
                spans.dedup_by(|next, prev| {
                    if next.bottom == prev.top + 1 && next.block == prev.block {
                        prev.top = next.top;
                        prev.light = brighter(prev.light, next.light);
                        true
                    } else {
                        false
                    }
                });
            }
            if self.imported && natural_ground() {
                fit_spans(&mut spans);
            } else {
                let dropped = spans.len().saturating_sub(max_spans());
                spans.drain(..dropped);
            }
            // The ground under them: from the highest saved cube down, what shows in it; where
            // one isn't saved above the terrain's ground, air; at or under it, the terrain.
            let limit = fy;
            let mut here = None;
            // chiacraft (farwater-beds, 12-06): where `here` was found (cube, run), for the bed walk.
            let mut at = None;
            for cy in (lowest.min(ground) - 1..=highest).rev() {
                match list.get(&cy) {
                    Some(tops) => {
                        let runs = tops.column(i);
                        let found = (0..runs.len())
                            .rev()
                            .find(|&k| shows(c, runs[k].block) && cy * 16 + runs[k].bottom <= limit);
                        if let Some(k) = found {
                            let r = runs[k];
                            let y = (cy * 16 + r.top).min(limit);
                            let below = k
                                .checked_sub(1)
                                .map(|b| runs[b])
                                .filter(|b| b.top + 1 == r.bottom);
                            let under = if y > cy * 16 + r.bottom { r.block } else { below.map_or(r.block, |b| b.block) };
                            here = Some((y, r.block, under, r.light));
                            at = Some((cy, k));
                            break;
                        }
                    }
                    None if cy == ground => break,
                    None if cy < ground => {
                        let stone = def.terrain.as_ref().map_or(0, |t| t.stone);
                        here = Some((cy * 16 + 15, stone, stone, 0));
                        break;
                    }
                    None => {}
                }
            }
            // chiacraft (farwater-beds, 12-06): an imported lake or sea is saved over its bed, not as
            // ground at the water's top (far land drew it as opaque water ground): under liquid,
            // walk down past the water (and plants in it) to the first run that shows; the column
            // keeps the surface's light (its sky light and biome).
            let (mut water, mut water_y) = (0, 0);
            if self.imported && here.is_some() {
                water = NO_WATER;
            }
            if self.imported
                && let (Some((wy, ws, _, wl)), Some((cy0, k0))) = (here, at)
                && c.states[ws as usize].liquid.is_some()
            {
                let stone = def.terrain.as_ref().map_or(0, |t| t.stone);
                let (mut cy, mut from) = (cy0, Some(k0));
                let bed = loop {
                    let Some(tops) = list.get(&cy) else { break (cy * 16 + 15, stone, stone) };
                    let runs = tops.column(i);
                    let k = from.take().unwrap_or(runs.len());
                    let found = (0..k)
                        .rev()
                        .find(|&b| shows(c, runs[b].block) && c.states[runs[b].block as usize].liquid.is_none());
                    if let Some(b) = found {
                        let r = runs[b];
                        let below = b
                            .checked_sub(1)
                            .map(|j| runs[j])
                            .filter(|j| j.top + 1 == r.bottom);
                        let under = if r.top > r.bottom { r.block } else { below.map_or(r.block, |j| j.block) };
                        break (cy * 16 + r.top, r.block, under);
                    }
                    cy -= 1;
                };
                (water, water_y) = (ws, wy);
                here = Some((bed.0, bed.1, bed.2, wl));
            }
            let wet = water != 0 && water != NO_WATER;
            let terrain = |&(y, top, _, _): &(i32, u32, u32, u32)| {
                y == fy && (top == ftop || ftop == u32::MAX && c.states[top as usize].liquid.is_some())
            };
            let light = here.map_or(0, |h| h.3);
            // The biome stays with the ground's light only: spans are lit by their low three bytes.
            for span in &mut spans {
                span.light &= (1 << BIOME_SHIFT) - 1;
            }
            let removed_scatter = self.edited_scatter.get(&p).cloned().unwrap_or_default();
            // An imported column's plant is known, none included; elsewhere the hooks say. It stands
            // on the column's top as drawn (`LodColumn::top_y`): the ground is cut at the terrain
            // formula's and an imported hill over it is spans (hv64).
            let ground_y = here.map_or(fy, |h| h.0);
            let top_y = spans.iter().map(|s| s.top).fold(ground_y, i32::max);
            let plant = match plants.iter().find(|&&(y, _)| y == top_y + 1) {
                // chiacraft (farwater-beds, 12-06): under water, no plant on the bed.
                _ if wet => NO_PLANT,
                Some(&(_, s)) => s,
                None if self.imported => NO_PLANT,
                None => 0,
            };
            // chiacraft (farwater-beds, 12-06): a column with water of its own never reads as the formula's.
            let now = match here.filter(|h| !terrain(h) || wet) {
                Some((y, top, under, light)) => {
                    Some(LodColumn { x, z, y, top, under, light, spans, removed_scatter, plant, water, water_y })
                }
                None if !spans.is_empty() || light != 0 || !removed_scatter.is_empty() || plant != 0 => {
                    // chiacraft (farwater-beds, 12-06): no ground found: its water is not known.
                    Some(LodColumn { x, z, y: fy, top: 0, under: 0, light, spans, removed_scatter, plant, water: 0, water_y: 0 })
                }
                None => None,
            };
            // chiacraft (lod-redesign, 12-10): the probe's columns (`float_probe`) as stored: ground and spans.
            if self.imported && float_probe(p, false) {
                let spans: Vec<String> = now
                    .iter()
                    .flat_map(|n| &n.spans)
                    .map(|s| format!("{}-{} {}", s.bottom, s.top, c.block_of(s.block).name))
                    .collect();
                log::info!(
                    "far probe column {} {}: stored {}, spans [{}]",
                    p.x,
                    p.y,
                    now.as_ref()
                        .map_or("none (terrain)".to_string(), |n| format!("ground {} top {}", n.y, c.block_of(n.top).name)),
                    spans.join(", ")
                );
            }
            out.push((p, now));
        }
        out
    }

    /// Columns changed since the last call, as they are now (`top` `u32::MAX` for gone).
    pub fn take_changed(&mut self) -> Vec<LodColumn> {
        let mut ps = std::mem::take(&mut self.changed);
        ps.sort_unstable_by_key(|p| (p.x, p.y));
        ps.dedup();
        ps.into_iter()
            .map(|p| {
                self.columns
                    .get(&p)
                    .cloned()
                    .unwrap_or_else(|| gone_column(p))
            })
            .collect()
    }

    /// chiacraft: written by world ids under `dir/lod`, one lz4-packed file per region
    /// (`region`, 32 × 32 chunk columns), and only the regions whose runs changed. Upstream
    /// packed every run of the dimension into one `lod.bin` and wrote all of it at each save:
    /// 3 s a save at 22,000 imported chunks (1.5 GB unpacked); and past 4 GB unpacked (about
    /// 60,000 chunks) the u32 size in front of it wrapped, so the next load lost every run
    /// without a word (lod-ab 11-27: a 208,000-chunk world came back with none).
    pub fn write(&mut self, dir: &Path, world_id: &mut impl FnMut(u32) -> u32) {
        let dirty = self.runs_to_write(dir);
        let lod = dir.join("lod");
        // chiacraft (lod-ab, 11-28): a few regions at a time, each batch built, compressed and
        // written before the next is built. All of them at once held every region's uncompressed
        // body together: the whole-world import (498 Minecraft regions, g3full) ran out of memory.
        for batch in dirty.chunks(WRITE_BATCH) {
            self.write_batch(&lod, batch, world_id);
        }
    }

    /// chiacraft (asyncsave, 12-08): `write`'s checks: the changed run regions that may be written,
    /// taken out of `dirty` (a region not written goes back in: `run_written`).
    pub(crate) fn runs_to_write(&mut self, dir: &Path) -> Vec<IVec2> {
        if self.dirty.is_empty() {
            return Vec::new();
        }
        let mut dirty = std::mem::take(&mut self.dirty);
        let lod = dir.join("lod");
        let _ = std::fs::create_dir_all(&lod);
        let kept: Vec<IVec2> = dirty
            .iter()
            .filter(|r| self.unreadable.contains(r))
            .copied()
            .collect();
        for r in kept {
            dirty.remove(&r);
            log::error!(
                "saved LOD: not writing {}: it could not be read at load, so it is kept as it is (this run's changes there are not saved)",
                lod.join(format!("r.{}.{}.bin", r.x, r.y)).display()
            );
        }
        // A region on disk but not read would be written with only this run's cubes: never.
        let unread: Vec<IVec2> = dirty
            .iter()
            .filter(|r| self.on_disk.contains_key(r) && !self.resident.contains(r))
            .copied()
            .collect();
        for r in unread {
            dirty.remove(&r);
            log::error!("saved LOD: not writing region {r}: changed before its file was read; its file is kept as it is");
        }
        // chiacraft (test only): an imported world stays one on the next load (`imported`).
        if self.imported {
            let _ = std::fs::write(lod.join("imported"), b"");
        }
        dirty.into_iter().collect()
    }

    fn write_batch(&mut self, lod: &Path, dirty: &[IVec2], world_id: &mut impl FnMut(u32) -> u32) {
        use rayon::prelude::*;
        let bodies: Vec<(IVec2, Vec<u8>)> = dirty
            .iter()
            .map(|&r| (r, self.run_body(r, world_id)))
            .collect();
        let written: Vec<(IVec2, RunWrote)> = bodies
            .into_par_iter()
            .map(|(r, b)| (r, write_run_file(lod, r, b)))
            .collect();
        for (r, w) in written {
            self.run_written(r, w);
        }
    }

    /// chiacraft (asyncsave): run region `r`'s file as written, before it is packed.
    pub(crate) fn run_body(&self, r: IVec2, world_id: &mut impl FnMut(u32) -> u32) -> Vec<u8> {
        let mut b = run_body_start();
        self.run_body_cols(r, 0..REGION * REGION, &mut b, world_id);
        b
    }

    /// chiacraft (asyncsave, `core:flush_off_lock`): chunk columns `cols` (of `REGION * REGION`, row
    /// by row) of run region `r`'s body, appended to `b` (begun with `run_body_start`): one storage
    /// lock hold's part. The columns in turn make the same bytes as `run_body`.
    pub(crate) fn run_body_cols(&self, r: IVec2, cols: std::ops::Range<i32>, b: &mut Vec<u8>, world_id: &mut impl FnMut(u32) -> u32) {
        {
            for i in cols.start..cols.end.min(REGION * REGION) {
                let col = r * REGION + IVec2::new(i % REGION, i / REGION);
                let Some(list) = self.cubes.get(&col) else { continue };
                for (y, tops) in list {
                    for v in [col.x, *y, col.y] {
                        b.extend_from_slice(&v.to_le_bytes());
                    }
                    b.push(tops.checked as u8);
                    for m in tops.differs {
                        b.extend_from_slice(&m.to_le_bytes());
                    }
                    for i in 0..256 {
                        let rs = tops.column(i);
                        b.push(rs.len() as u8);
                        for r in rs {
                            b.extend_from_slice(&[r.bottom as u8, r.top as u8]);
                            b.extend_from_slice(&world_id(r.block).to_le_bytes());
                            b.extend_from_slice(&map_light_biome(r.light, &self.biome_world).to_le_bytes());
                        }
                    }
                }
            }
        }
    }

    /// chiacraft (asyncsave): what writing run region `r` came to (`write_run_file`).
    pub(crate) fn run_written(&mut self, r: IVec2, w: RunWrote) {
        self.writing.remove(&r);
        match w {
            Ok(Some(m)) => {
                self.on_disk.insert(r, m);
            }
            Ok(None) => {
                self.on_disk.remove(&r);
            }
            // Tried again at the next save.
            Err(()) => {
                self.dirty.insert(r);
            }
        }
    }

    /// chiacraft: which run regions the dimension has on disk (`lod/r.<x>.<z>.bin`); none is
    /// read yet. With a whole index (`read_index`) they are read as needed near players
    /// (`ensure`, `keep_near`); without one, all of them, to work it out.
    pub fn read(dir: &Path) -> DimTops {
        let lod = dir.join("lod");
        let on_disk: FxHashMap<IVec2, (u64, u64)> = region_files(&lod, "r")
            .into_iter()
            .filter_map(|(r, path)| Some((r, file_meta(&path)?)))
            .collect();
        let rebuild = if on_disk.is_empty() { Rebuild::Ready } else { Rebuild::Deferred };
        let imported = lod.join("imported").exists();
        DimTops { rebuild, on_disk, imported, lod_dir: lod, ..DimTops::default() }
    }

    /// chiacraft: reads the run files of `regions` not in memory yet, every region on its own
    /// core; the cubes read go in `cubes`. A file that cannot be read whole is said so and kept
    /// as it is (`unreadable`). The number of cubes read.
    fn load(&mut self, regions: &[IVec2], runtime_id: &(impl Fn(u32) -> u32 + Sync)) -> usize {
        use rayon::prelude::*;
        let todo: Vec<IVec2> = regions
            .iter()
            .filter(|r| self.on_disk.contains_key(r) && !self.resident.contains(r) && !self.unreadable.contains(r))
            .copied()
            .collect();
        if todo.is_empty() {
            return 0;
        }
        let (lod, biomes) = (&self.lod_dir, &self.biome_runtime[..]);
        type Part = (IVec2, Result<Vec<(IVec2, i32, CubeTops)>, String>);
        let parts: Vec<Part> = todo
            .par_iter()
            .map(|&r| (r, read_runs_file(lod, r, runtime_id, biomes)))
            .collect();
        parts
            .into_iter()
            .map(|(r, read)| self.put_runs(r, read))
            .sum()
    }

    /// chiacraft: run region `r` as read (`read_runs_file`) into `cubes`; the cubes put.
    fn put_runs(&mut self, r: IVec2, read: Result<Vec<(IVec2, i32, CubeTops)>, String>) -> usize {
        // Read now: whatever a thread is still reading of it is out of date when it comes.
        self.reading_runs.remove(&r);
        let list = match read {
            Ok(list) => list,
            Err(why) => {
                log::error!(
                    "saved LOD: {} could not be read ({why}); its far terrain is left out this run and the file is kept as it is",
                    self.lod_dir
                        .join(format!("r.{}.{}.bin", r.x, r.y))
                        .display()
                );
                self.unreadable.insert(r);
                return 0;
            }
        };
        let n = list.len();
        if list.iter().any(|(_, _, t)| !t.checked) {
            self.recheck_regions.push(r);
        }
        let cubes = Arc::make_mut(&mut self.cubes);
        for (col, y, tops) in list {
            // A cube saved this run before its region was read stays as saved.
            cubes
                .entry(col)
                .or_default()
                .entry(y)
                .or_insert_with(|| Arc::new(tops));
        }
        self.resident_insert(r);
        n
    }

    // index-key: skip (bookkeeping: no column is made here; `build.rs` `index_hash`)
    /// chiacraft (cubesave): `resident` gains `r`, counted when it is new (`resident_changes`).
    fn resident_insert(&mut self, r: IVec2) {
        if self.resident.insert(r) {
            self.resident_changes += 1;
        }
    }

    // index-key: end skip
    /// chiacraft (cubesave, 12-08): what reading the run region of chunk column `col` before a
    /// save takes (`ensure`), done without the storage lock; none when it is in memory or has no
    /// file. Put in with `put_runs_read`.
    pub fn runs_read_plan(&self, col: IVec2) -> Option<RunsRead> {
        let r = region(col);
        (!self.resident.contains(&r) && self.on_disk.contains_key(&r) && !self.unreadable.contains(&r)).then(|| RunsRead {
            r,
            lod: self.lod_dir.clone(),
            table: self.runtime.clone(),
            biomes: self.biome_runtime.clone(),
            seen: self.resident_changes,
        })
    }

    /// chiacraft (cubesave): a run region read without the lock (`RunsRead::read`) put in, as
    /// `ensure` would have; false when regions came in meanwhile (its file may have been written
    /// since), so it is read again.
    pub fn put_runs_read(&mut self, plan: RunsRead, read: RunsDone) -> bool {
        if self.resident.contains(&plan.r) {
            return true;
        }
        if self.resident_changes != plan.seen {
            return false;
        }
        self.put_runs(plan.r, read.0);
        true
    }

    /// chiacraft: reads the run region of chunk column `col` if it is on disk and not read yet:
    /// before a cube there is saved, so a region is never written with only part of it.
    pub fn ensure(&mut self, col: IVec2, runtime_id: &(impl Fn(u32) -> u32 + Sync)) {
        let r = region(col);
        if !self.resident.contains(&r) && self.on_disk.contains_key(&r) {
            let t0 = std::time::Instant::now();
            let n = self.load(&[r], runtime_id);
            log::debug!("saved LOD: region {r} read for a save: {n} cubes in {:.3} s", t0.elapsed().as_secs_f32());
        }
    }

    // index-key: skip (bookkeeping: no column is made here; `build.rs` `index_hash`)
    /// chiacraft (lodstall, 12-05): takes the columns of the regions let go (`letting_go`) out of
    /// `columns` for up to `budget`, and frees them on a thread of their own.
    fn let_go_some(&mut self, budget: std::time::Duration) {
        if self.letting_go.is_empty() {
            return;
        }
        let t = std::time::Instant::now();
        let mut out: Vec<LodColumn> = Vec::new();
        let n = REGION_BLOCKS * REGION_BLOCKS;
        'regions: while let Some(&r) = self.letting_go.front() {
            let origin = r * REGION_BLOCKS;
            while self.letting_go_at < n {
                let end = (self.letting_go_at + 4096).min(n);
                for i in self.letting_go_at..end {
                    if let Some(col) = self
                        .columns
                        .remove(&(origin + IVec2::new(i % REGION_BLOCKS, i / REGION_BLOCKS)))
                    {
                        out.push(col);
                    }
                }
                self.letting_go_at = end;
                if t.elapsed() >= budget {
                    break 'regions;
                }
            }
            self.letting_go.pop_front();
            self.letting_go_at = 0;
        }
        if !out.is_empty() {
            super::let_go::let_go("index columns let go a few a tick", out.len(), out.into_iter());
        }
    }

    /// chiacraft (lodstall): region `r` is wanted again: what is left of it in `columns` stays.
    fn stop_letting_go(&mut self, r: IVec2) {
        if let Some(i) = self.letting_go.iter().position(|&x| x == r) {
            self.letting_go.remove(i);
            if i == 0 {
                self.letting_go_at = 0;
            }
        }
    }

    /// chiacraft: keeps the run regions within `radius` chunks (plus a region) of each of
    /// `centers` (chunk columns) in memory and lets the others go, once the index is whole:
    /// saves, checks and scatter are near players, and a far tile needs only the index. A
    /// region with changes not written yet, or cubes still unchecked, stays.
    pub fn keep_near(&mut self, centers: &[(IVec2, i32)], runtime_id: &(impl Fn(u32) -> u32 + Sync)) {
        if let Ok(mut c) = self.keep_centers.lock() {
            *c = centers.to_vec();
        }
        if !matches!(self.rebuild, Rebuild::Ready) {
            return;
        }
        let t0 = std::time::Instant::now();
        let mut wanted = near_regions(centers);
        let ring_only = wanted.len();
        // chiacraft (lodspikes): and those the cubes saved during a rebuild wait for.
        let later: Vec<IVec2> = self.refresh_regions().collect();
        wanted.extend(later);
        // chiacraft (lodstall, 12-05): the regions to read are read on a thread and put in a few a
        // tick (`apply_near_reads`). Read here, 7 regions for a /tp held the server 0.9-5.1 s on
        // the laptop (lfs_a3).
        let (read, read_cols) = (0, 0);
        let _ = runtime_id;
        // chiacraft (rf2, `core:lod_region_pool`): the index regions read into pooled maps.
        if super::lod_pool::on() && near_put_split() {
            self.read_near_pooled(&wanted);
        } else {
            self.read_near(&wanted);
        }
        // chiacraft (lodspikes 12-08): each part timed for the log line (0.07-0.32 s on the x20 leg).
        let t_read = t0.elapsed();
        let mut t_marks = std::time::Duration::ZERO;
        // The index the same way, once it is all on disk (not after a rebuild till written).
        let index_going: Vec<IVec2> = if self.index_all {
            Vec::new()
        } else {
            self.index_resident
                .iter()
                .filter(|r| !wanted.contains(r) && !self.index_dirty.contains(r) && !self.index_writing.contains(r))
                .copied()
                .collect()
        };
        // chiacraft (rf2, 12-11, pool loop probe): with the pool on, the regions let go and why they
        // were wanted (the post-flight loop: 8-12 regions in and out per 10 s standing).
        if super::lod_pool::on() && !index_going.is_empty() {
            log::info!(
                target: "load",
                "lod pool regions: going {:?}; wanted {} ({} by the players, {} for {} cubes saved during a rebuild), resident {}, reading {}",
                index_going,
                wanted.len(),
                ring_only,
                wanted.len().saturating_sub(ring_only),
                self.refresh_later.len(),
                self.index_resident.len(),
                self.reading_index.len()
            );
        }
        // chiacraft (rf2, `core:lod_region_pool`): the ring's size, what stays in memory, the line.
        if super::lod_pool::on() {
            super::lod_pool::ring(wanted.len(), self.index_resident.len().saturating_sub(index_going.len()));
        }
        if !index_going.is_empty() {
            let going: FxHashSet<IVec2> = index_going.iter().copied().collect();
            let of = |p: &IVec2| p.div_euclid(IVec2::splat(REGION_BLOCKS));
            // chiacraft (lodstall, 12-05): most of it going (the first time after a rebuild), the
            // columns that stay are moved to a new map and the old one dropped on its own thread:
            // the map's retain over an import's 92 million columns held the server 6.6 s on the
            // 5090 (lss_ls), freeing each column's spans.
            if near_put_split() {
                // chiacraft (lodspikes): each region's own map taken out whole (`Columns`), all
                // freed on a thread of their own.
                let out: Vec<FxHashMap<IVec2, LodColumn>> = index_going
                    .iter()
                    .filter_map(|&r| self.columns.take_region(r))
                    .collect();
                for r in &index_going {
                    self.stop_letting_go(*r);
                }
                if !out.is_empty() && super::lod_pool::on() {
                    // chiacraft (rf2, `core:lod_region_pool`): kept for the next regions read.
                    super::lod_pool::give("index regions away from the players", out);
                } else if !out.is_empty() {
                    // chiacraft (rf2): timed, and paced with `core:lod_let_go_paced` (`let_go`).
                    let items = out.iter().map(|m| m.len()).sum();
                    super::let_go::let_go("index regions away from the players", items, out.into_iter().flat_map(|m| m.into_iter()));
                }
            } else if going.len() * 2 > self.index_resident.len() {
                let mut old = std::mem::take(&mut self.columns);
                let staying: Vec<IVec2> = self
                    .index_resident
                    .iter()
                    .filter(|r| !going.contains(r))
                    .copied()
                    .collect();
                for r in staying {
                    let origin = r * REGION_BLOCKS;
                    for i in 0..REGION_BLOCKS * REGION_BLOCKS {
                        let p = origin + IVec2::new(i % REGION_BLOCKS, i / REGION_BLOCKS);
                        if let Some(col) = old.remove(&p) {
                            self.columns.insert(p, col);
                        }
                    }
                }
                let items = old.len;
                super::let_go::let_go("the index map but its staying regions", items, old.regions.into_values().flat_map(|m| m.into_iter()));
            } else {
                // The few going taken out by key, a little each tick (`let_go_some`), and freed on
                // their own thread: a retain over the 4 million columns of 16 regions held the
                // server 5.1 s on the laptop (lfs_b5: a 1.2 s /tp), and taking 7 regions' 1.8 million
                // out at once 8.7 s while the rebuild's memory paged (lfs_a7: a 2.5 s /tp).
                for r in &index_going {
                    if !self.letting_go.contains(r) {
                        self.letting_go.push_back(*r);
                    }
                }
                self.let_go_some(std::time::Duration::from_millis(2));
            }
            let tm = std::time::Instant::now();
            self.edited_scatter.retain(|p, _| !going.contains(&of(p)));
            t_marks = tm.elapsed();
            for r in &index_going {
                self.index_resident.remove(r);
            }
        }
        let t_index = t0.elapsed();
        let going: Vec<IVec2> = self
            .resident
            .iter()
            .filter(|r| !wanted.contains(r) && !self.dirty.contains(r) && !self.writing.contains(r) && !self.recheck_regions.contains(r))
            .filter(|&&r| {
                (0..REGION * REGION).all(|i| {
                    self.cubes
                        .get(&(r * REGION + IVec2::new(i % REGION, i / REGION)))
                        .is_none_or(|list| list.values().all(|t| t.checked))
                })
            })
            .copied()
            .collect();
        if going.is_empty() && read == 0 && read_cols == 0 && index_going.is_empty() {
            return;
        }
        let t_check = t0.elapsed();
        let shared = Arc::strong_count(&self.cubes) > 1;
        let cubes = Arc::make_mut(&mut self.cubes);
        let t_unshare = t0.elapsed();
        // chiacraft (lodspikes, `core:near_put_split`): what is let go freed on a thread of its own
        // (freeing 4 regions' cubes took the tick up to 102 ms on the x20 leg, ls1).
        let mut freed = Vec::new();
        for r in &going {
            for i in 0..REGION * REGION {
                if let Some(list) = cubes.remove(&(*r * REGION + IVec2::new(i % REGION, i / REGION))) {
                    freed.push(list);
                }
            }
            self.resident.remove(r);
        }
        if !freed.is_empty() && near_put_split() {
            // chiacraft (rf2): timed, and paced with `core:lod_let_go_paced` (`let_go`).
            super::let_go::let_go("run regions away from the players", freed.len(), freed.into_iter());
        } else {
            drop(freed);
        }
        let n: usize = self.cubes.values().map(|l| l.len()).sum();
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
        log::debug!(
            target: "load",
            "saved LOD in memory, parts (ms): reads started {:.1}, index let go {:.1} (marks {:.1}), runs checked {:.1}, runs unshared {:.1} (shared {shared}), runs let go {:.1}",
            ms(t_read),
            ms(t_index - t_read),
            ms(t_marks),
            ms(t_check - t_index),
            ms(t_unshare - t_check),
            ms(t0.elapsed() - t_unshare)
        );
        log::info!(
            "saved LOD in memory: runs {} of {} regions ({} cubes; {} read, {} let go), index {} of {} regions ({} columns; {} read, {} let go) in {:.2} s",
            self.resident.len(),
            self.on_disk.len(),
            n,
            read,
            going.len(),
            self.index_resident.len(),
            self.index_files.len(),
            self.columns.len(),
            read_cols,
            index_going.len(),
            t0.elapsed().as_secs_f32()
        );
    }

    // index-key: end skip
    /// chiacraft (lodstall): starts reading the run and index regions of `wanted` not in memory
    /// on a thread (`near_reads`), unless one still reads; regions with no index file are in
    /// memory at once (nothing to read).
    fn read_near(&mut self, wanted: &FxHashSet<IVec2>) {
        let none: Vec<IVec2> = wanted
            .iter()
            .filter(|r| !self.index_resident.contains(r) && !self.index_files.contains(r))
            .copied()
            .collect();
        self.index_resident.extend(none);
        if self.near_reads.is_some() {
            return;
        }
        let runs: Vec<IVec2> = wanted
            .iter()
            .filter(|r| self.on_disk.contains_key(r) && !self.resident.contains(r) && !self.unreadable.contains(r))
            .copied()
            .collect();
        let index: Vec<IVec2> = wanted
            .iter()
            .filter(|r| self.index_files.contains(r) && !self.index_resident.contains(r))
            .copied()
            .collect();
        if runs.is_empty() && index.is_empty() {
            return;
        }
        let (tx, rx) = crossbeam_channel::unbounded();
        let (dir, table, biomes) = (self.lod_dir.clone(), self.runtime.clone(), self.biome_runtime.clone());
        let split = near_put_split();
        self.reading_runs = runs.iter().copied().collect();
        self.reading_index = index.iter().copied().collect();
        self.near_read_from = Some((std::time::Instant::now(), runs.len(), index.len()));
        let spawned = std::thread::Builder::new()
            .name("lod near read".into())
            .spawn(move || {
                let id = |w: u32| if table.is_empty() { w } else { table.get(w as usize).copied().unwrap_or(0) };
                for r in runs {
                    if tx
                        .send(NearRead::Runs(r, read_runs_file(&dir, r, &id, &biomes)))
                        .is_err()
                    {
                        return;
                    }
                }
                for r in index {
                    let part = read_index_file(&dir, r, &table, &biomes);
                    let read = if split {
                        NearRead::IndexMap(r, part.map(|(cols, marks)| (cols.into_iter().collect(), marks)))
                    } else {
                        NearRead::Index(r, part)
                    };
                    if tx.send(read).is_err() {
                        return;
                    }
                }
            });
        match spawned {
            Ok(_) => self.near_reads = Some(rx),
            Err(e) => {
                log::error!("saved LOD: no thread to read the regions near the players ({e})");
                self.reading_runs.clear();
                self.reading_index.clear();
            }
        }
    }

    // index-key: skip (bookkeeping: no column is made here; `build.rs` `index_hash`)
    /// chiacraft (rf2, 12-11, `core:lod_region_pool`): `read_near` with the index regions read
    /// into maps and columns kept from those let go (`lod_pool`) and their files into kept
    /// buffers, so a read frees nothing: no list of 262,144 columns dropped after it was made a
    /// map, no file buffers. The columns are the same (`parse_index_pooled`).
    fn read_near_pooled(&mut self, wanted: &FxHashSet<IVec2>) {
        let none: Vec<IVec2> = wanted
            .iter()
            .filter(|r| !self.index_resident.contains(r) && !self.index_files.contains(r))
            .copied()
            .collect();
        self.index_resident.extend(none);
        if self.near_reads.is_some() {
            return;
        }
        let runs: Vec<IVec2> = wanted
            .iter()
            .filter(|r| self.on_disk.contains_key(r) && !self.resident.contains(r) && !self.unreadable.contains(r))
            .copied()
            .collect();
        let index: Vec<IVec2> = wanted
            .iter()
            .filter(|r| self.index_files.contains(r) && !self.index_resident.contains(r))
            .copied()
            .collect();
        if runs.is_empty() && index.is_empty() {
            return;
        }
        // chiacraft (rf2, 12-11, pool loop probe): the regions read into pooled maps.
        if !index.is_empty() {
            log::info!(target: "load", "lod pool regions: reading {:?} ({} run regions too)", index, runs.len());
        }
        let (tx, rx) = crossbeam_channel::unbounded();
        let (dir, table, biomes) = (self.lod_dir.clone(), self.runtime.clone(), self.biome_runtime.clone());
        self.reading_runs = runs.iter().copied().collect();
        self.reading_index = index.iter().copied().collect();
        self.near_read_from = Some((std::time::Instant::now(), runs.len(), index.len()));
        let spawned = std::thread::Builder::new()
            .name("lod near read".into())
            .spawn(move || {
                let id = |w: u32| if table.is_empty() { w } else { table.get(w as usize).copied().unwrap_or(0) };
                for r in runs {
                    if tx
                        .send(NearRead::Runs(r, read_runs_file(&dir, r, &id, &biomes)))
                        .is_err()
                    {
                        return;
                    }
                }
                for r in index {
                    if tx.send(NearRead::IndexMap(r, read_index_pooled(&dir, r, &table, &biomes))).is_err() {
                        return;
                    }
                }
            });
        match spawned {
            Ok(_) => self.near_reads = Some(rx),
            Err(e) => {
                log::error!("saved LOD: no thread to read the regions near the players ({e})");
                self.reading_runs.clear();
                self.reading_index.clear();
            }
        }
    }

    /// chiacraft (lodstall): what `read_near`'s thread read, put in memory for up to `budget`
    /// (a region at least), each as `load` and `load_index` would have. A region read in by
    /// other means since is left as it is.
    pub fn apply_near_reads(&mut self, budget: std::time::Duration) {
        let t = std::time::Instant::now();
        let left = self.near_reads_some(budget);
        self.put_probe(t.elapsed(), left);
    }

    /// chiacraft (lodspikes): while the near reads have more waiting than a tick's budget puts in
    /// for over a second, once a second at debug (`load`): how long, the index regions put in
    /// since, the ms held, what waits; and a last line when they have caught up.
    fn put_probe(&mut self, took: std::time::Duration, left: bool) {
        let now = std::time::Instant::now();
        let waiting = self.near_reads.as_ref().map_or(0, |rx| rx.len()) + usize::from(self.putting.is_some());
        if left {
            let reads = self.index_reads;
            let b = self
                .put_busy
                .get_or_insert(PutBusy { since: now, logged: now, reads, held: std::time::Duration::ZERO });
            b.held += took;
            if now - b.since >= std::time::Duration::from_secs(1) && now - b.logged >= std::time::Duration::from_secs(1) {
                b.logged = now;
                log::debug!(
                    target: "load",
                    "near put saturated for {:.1} s: {} index regions put, {:.0} ms held, {waiting} regions waiting",
                    (now - b.since).as_secs_f64(),
                    self.index_reads - b.reads,
                    b.held.as_secs_f64() * 1000.0
                );
            }
        } else if let Some(b) = self.put_busy.take()
            && now - b.since >= std::time::Duration::from_secs(1)
        {
            log::debug!(
                target: "load",
                "near put caught up after {:.1} s saturated: {} index regions put, {:.0} ms held",
                (now - b.since).as_secs_f64(),
                self.index_reads - b.reads,
                (b.held + took).as_secs_f64() * 1000.0
            );
        }
    }

    // index-key: end skip
    /// `apply_near_reads`' work; true when the budget ran out with more waiting.
    fn near_reads_some(&mut self, budget: std::time::Duration) -> bool {
        self.let_go_some(budget / 2);
        let t = std::time::Instant::now();
        // chiacraft (lodspikes, `core:near_put_split`): a region part put in goes on first; the
        // reads wait (`near_reads` kept) till it is all in. Put in whole, one 262,144-column index
        // region a tick held the server 185-527 ms on the 5090's x20 leg (as1B, as2B).
        if let Some(mut p) = self.putting.take()
            && !self.put_index_some(&mut p, Some(t + budget))
        {
            self.putting = Some(p);
            return true;
        }
        let Some(rx) = self.near_reads.take() else { return false };
        let mut gone = false;
        let mut out_of_time = false;
        loop {
            match rx.try_recv() {
                Ok(NearRead::Runs(r, read)) => {
                    if self.reading_runs.contains(&r) {
                        self.put_runs(r, read);
                    }
                }
                Ok(NearRead::Index(r, part)) => {
                    if self.reading_index.remove(&r) && !self.index_resident.contains(&r) {
                        if !near_put_split() {
                            self.put_index(r, part);
                        } else if let Some(mut p) = self.put_index_start(r, part.map(|(c, m)| (PutCols::List(c.into_iter()), m)))
                            && !self.put_index_some(&mut p, Some(t + budget))
                        {
                            self.putting = Some(p);
                            self.near_reads = Some(rx);
                            return true;
                        }
                    }
                }
                Ok(NearRead::IndexMap(r, part)) => {
                    if self.reading_index.remove(&r)
                        && !self.index_resident.contains(&r)
                        && let Some(mut p) = self.put_index_start(r, part.map(|(c, m)| (PutCols::Region(c), m)))
                    {
                        self.put_index_some(&mut p, None);
                    }
                }
                Err(crossbeam_channel::TryRecvError::Empty) => break,
                Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    gone = true;
                    break;
                }
            }
            if t.elapsed() >= budget {
                out_of_time = true;
                break;
            }
        }
        let left = out_of_time && !rx.is_empty();
        if gone {
            self.reading_runs.clear();
            self.reading_index.clear();
            if let Some((from, runs, index)) = self.near_read_from.take() {
                log::info!(
                    "saved LOD near the players read: {runs} run and {index} index regions in {:.2} s, off the server thread",
                    from.elapsed().as_secs_f32()
                );
            }
        } else {
            self.near_reads = Some(rx);
        }
        left
    }

    /// chiacraft: the save's id table, world ids to this run's (`runtime`).
    pub fn set_runtime(&mut self, table: Arc<Vec<u32>>) {
        self.runtime = table;
    }

    /// chiacraft (lodstall, 12-05): the save's id table, this run's ids to world ids (`world`).
    pub fn set_world(&mut self, table: Arc<FxHashMap<u32, u32>>) {
        self.world = table;
    }

    /// chiacraft: the save's biome table (`saves::BiomeIds`): world ids to this run's, and back.
    pub fn set_biomes(&mut self, runtime: Arc<Vec<u16>>, world: Arc<Vec<u16>>) {
        (self.biome_runtime, self.biome_world) = (runtime, world);
    }

    /// chiacraft: reads the index files of `regions` (`i.<x>.<z>.bin`), every one on its own
    /// core, without keeping them: their columns and marks.
    fn read_index_regions(&self, regions: &[IVec2]) -> Vec<(IVec2, Option<IndexPart>)> {
        use rayon::prelude::*;
        regions
            .par_iter()
            .map(|&reg| (reg, read_index_file(&self.lod_dir, reg, &self.runtime, &self.biome_runtime)))
            .collect()
    }

    /// chiacraft (lodstall, 12-05): the columns of index regions `regions` read from their files on
    /// a thread of their own, one region after another in that order, a few ahead of what was
    /// taken (none for a region that can't be read). It stops when the receiver goes.
    pub fn index_reader(&self, regions: Vec<IVec2>) -> Receiver<(IVec2, Option<Vec<LodColumn>>)> {
        let (tx, rx) = crossbeam_channel::bounded(4);
        let (dir, table, biomes) = (self.lod_dir.clone(), self.runtime.clone(), self.biome_runtime.clone());
        let _ = std::thread::Builder::new()
            .name("lod index read".into())
            .spawn(move || {
                for r in regions {
                    let cols = read_index_file(&dir, r, &table, &biomes).map(|(cols, _)| cols.into_iter().map(|(_, c)| c).collect());
                    if tx.send((r, cols)).is_err() {
                        return;
                    }
                }
            });
        rx
    }

    // index-key: skip (bookkeeping: no column is made here; `build.rs` `index_hash`)
    /// chiacraft (lodstall): index region `r` is on disk and not in memory.
    pub fn on_file_only(&self, r: IVec2) -> bool {
        !self.index_resident.contains(&r) && self.index_files.contains(&r)
    }

    /// chiacraft (lodstall): how many index regions were read into memory so far.
    pub fn index_reads(&self) -> u64 {
        self.index_reads
    }

    /// chiacraft (lodstall): index region `r` was read into memory after `index_reads` was `n`
    /// (so it may have changed and been written since).
    pub fn read_since(&self, r: IVec2, n: u64) -> bool {
        self.index_read_at.get(&r).is_some_and(|&k| k > n)
    }

    // index-key: end skip
    /// chiacraft: reads the index regions of `regions` on disk and not in memory yet into
    /// `columns` and `edited_scatter`. One that cannot be read is said so and the index is
    /// worked out whole at the next load (`index.bin` removed). The columns read.
    fn load_index(&mut self, regions: &[IVec2]) -> usize {
        let todo: Vec<IVec2> = regions
            .iter()
            .filter(|r| !self.index_resident.contains(r))
            .copied()
            .collect();
        let on_disk: Vec<IVec2> = todo
            .iter()
            .filter(|r| self.index_files.contains(r))
            .copied()
            .collect();
        self.index_resident.extend(todo);
        let mut n = 0;
        for (r, part) in self.read_index_regions(&on_disk) {
            n += self.put_index(r, part);
        }
        n
    }

    /// chiacraft: index region `r` as read (`read_index_file`) into `columns` and
    /// `edited_scatter`; the columns put. One that couldn't be read is said so and the index is
    /// worked out whole at the next load (`index.bin` removed).
    fn put_index(&mut self, r: IVec2, part: Option<IndexPart>) -> usize {
        let Some((cols, marks)) = part else {
            self.put_index_start(r, None);
            return 0;
        };
        let n = cols.len();
        if let Some(mut p) = self.put_index_start(r, Some((PutCols::List(cols.into_iter()), marks))) {
            self.put_index_some(&mut p, None);
        }
        n
    }

    /// chiacraft (lodspikes): `put_index`'s start; None if the region could not be read (it is in
    /// memory then, with nothing, and the index is worked out again at the next load).
    fn put_index_start(&mut self, r: IVec2, part: Option<(PutCols, Marks)>) -> Option<Putting> {
        // Read now: whatever a thread is still reading of it is out of date when it comes.
        self.reading_index.remove(&r);
        self.stop_letting_go(r);
        let Some((cols, marks)) = part else {
            self.index_resident.insert(r);
            self.index_reads += 1;
            self.index_read_at.insert(r, self.index_reads);
            log::error!(
                "saved LOD index region {r} in {} could not be read; the index is worked out again at the next load",
                self.lod_dir.display()
            );
            let _ = std::fs::remove_file(self.lod_dir.join("index.bin"));
            self.index_broken = true;
            return None;
        };
        Some(Putting { r, cols, marks })
    }

    /// chiacraft (lodspikes, `core:near_put_split`): puts what is left of `p` in memory till
    /// `until` (all of it with none), 4096 columns between looks at the clock; true once all of it
    /// is in, and the region with it (`index_resident`). Till then the region is not in memory:
    /// its far columns are read from its file, and it is neither let go nor written.
    fn put_index_some(&mut self, p: &mut Putting, until: Option<std::time::Instant>) -> bool {
        match &mut p.cols {
            // A column changed this run before its region was read stays as it is now.
            PutCols::Region(cols) => self.columns.put_region(p.r, std::mem::take(cols)),
            PutCols::List(cols) => loop {
                for (q, col) in cols.by_ref().take(4096) {
                    self.columns.insert_if_absent(q, col);
                }
                if cols.len() == 0 {
                    break;
                }
                if until.is_some_and(|u| std::time::Instant::now() >= u) {
                    return false;
                }
            },
        }
        for (q, m) in std::mem::take(&mut p.marks) {
            self.edited_scatter.entry(q).or_insert(m);
        }
        self.index_resident.insert(p.r);
        self.index_reads += 1;
        self.index_read_at.insert(p.r, self.index_reads);
        true
    }

    /// chiacraft: the index region `r` in memory, before any of its columns or marks change:
    /// what is written for it is then all of it.
    fn ensure_index(&mut self, r: IVec2) {
        if !self.index_resident.contains(&r) {
            self.load_index(&[r]);
        }
    }

    /// chiacraft (lodstall, 12-05): the index regions with columns, nearest `near` (a block
    /// column) first: the regions whose index is in memory (`apply` reads a region's in before
    /// its columns change, so every column in memory is in one), not every column's (92 million
    /// keys on an import); with none, by the columns.
    pub fn regions_near(&self, near: IVec2) -> Vec<IVec2> {
        let regions: FxHashSet<IVec2> = if !self.index_resident.is_empty() || !self.index_files.is_empty() {
            self.index_resident
                .iter()
                .chain(&self.index_files)
                .copied()
                .collect()
        } else {
            self.columns
                .keys()
                .map(|p| p.div_euclid(IVec2::splat(REGION_BLOCKS)))
                .collect()
        };
        let at = near.div_euclid(IVec2::splat(REGION_BLOCKS));
        let mut regions: Vec<IVec2> = regions.into_iter().collect();
        regions.sort_unstable_by_key(|r| ((*r - at).length_squared(), r.x, r.y));
        regions
    }

    /// chiacraft (lodstall): region `r`'s columns in memory, block by block of the client's
    /// store (`lod_store::block_of`), rows inside each.
    /// chiacraft (join-speed, 12-03): every column in memory, one region at a time, nearest
    /// `near` (a block column) first, each region's block by block, sent without copying
    /// the whole list at once. Sent in the map's own order, every part of a whole list touched
    /// nearly every block of the client's store, which rebuilt them all again for each part: a
    /// fresh import's 92 million columns stalled the client for minutes and wrote 30 GB of swap
    /// (lc11g0).
    pub fn region_part(&self, r: IVec2) -> Vec<LodColumn> {
        // Let go since (`keep_near`, while a whole list was still on its way): read from its file.
        if !self.index_resident.contains(&r) && self.index_files.contains(&r) {
            return match self.read_index_regions(&[r]).pop() {
                Some((_, Some((cols, _)))) => cols.into_iter().map(|(_, c)| c).collect(),
                _ => {
                    log::error!("saved LOD index region {r} in {} could not be read; its far columns are not sent", self.lod_dir.display());
                    Vec::new()
                }
            };
        }
        let origin = r * REGION_BLOCKS;
        let side = super::lod_store::BLOCK_SIDE;
        let mut part = Vec::new();
        for bz in (0..REGION_BLOCKS).step_by(side as usize) {
            for bx in (0..REGION_BLOCKS).step_by(side as usize) {
                for z in bz..bz + side {
                    for x in bx..bx + side {
                        if let Some(col) = self.columns.get(&(origin + IVec2::new(x, z))) {
                            part.push(col.clone());
                        }
                    }
                }
            }
        }
        part
    }

    /// chiacraft: the saved far columns for a player joining near chunk column `near`, by index
    /// region nearest first: those in memory as they are, the others read from their files and
    /// not kept. Upstream sent every column of the dimension from memory in one message.
    pub fn columns_by_region(&self, near: IVec2) -> Vec<Vec<LodColumn>> {
        let mut by: FxHashMap<IVec2, Vec<LodColumn>> = FxHashMap::default();
        for col in self.columns.values() {
            let r = IVec2::new(col.x, col.z).div_euclid(IVec2::splat(REGION_BLOCKS));
            if self.index_resident.contains(&r) {
                by.entry(r).or_default().push(col.clone());
            }
        }
        let away: Vec<IVec2> = self
            .index_files
            .iter()
            .filter(|r| !self.index_resident.contains(r))
            .copied()
            .collect();
        for (r, part) in self.read_index_regions(&away) {
            match part {
                Some((cols, _)) => {
                    by.insert(r, cols.into_iter().map(|(_, c)| c).collect());
                }
                None => {
                    log::error!("saved LOD index region {r} in {} could not be read; its far columns are not sent", self.lod_dir.display())
                }
            }
        }
        let at = region(near);
        let mut list: Vec<(IVec2, Vec<LodColumn>)> = by.into_iter().collect();
        list.sort_unstable_by_key(|(r, _)| ((*r - at).length_squared(), r.x, r.y));
        list.into_iter().map(|(_, cols)| cols).collect()
    }

    /// chiacraft: what the runs on disk are: every region file's length and time together.
    fn runs_hash(&self) -> u64 {
        use std::hash::Hasher;
        let mut list: Vec<_> = self
            .on_disk
            .iter()
            .map(|(r, (len, time))| (r.x, r.y, *len, *time))
            .collect();
        list.sort_unstable();
        let mut h = rustc_hash::FxHasher::default();
        for (x, z, len, time) in list {
            h.write_i32(x);
            h.write_i32(z);
            h.write_u64(len);
            h.write_u64(time);
        }
        h.finish()
    }

    /// chiacraft: saves `columns` and `edited_scatter` beside the runs, so the next load takes
    /// them as they are instead of working them out again from every saved cube (minutes at
    /// 208,000 chunks). Like the runs, one file per region (`i.<x>.<z>.bin`), only those that
    /// changed; and `index.bin`, naming them with the runs and content they were worked out
    /// from, written last. Written when whole (not while a rebuild runs); by world ids.
    /// chiacraft (lodjoin): whether the next `write_index` needs `index_key` worked out first.
    pub fn key_wanted(&self) -> bool {
        self.index_key_pending && matches!(self.rebuild, Rebuild::Ready)
    }

    // index-key: skip (save scheduling only, no change to the columns or their key)
    /// A dimension opened without an index can stay that way until its first write.
    /// Match index_begin's no-work case, including changes to the runs alone. Only
    /// check pending keys so a normal save doesn't hash the region list twice.
    pub(crate) fn idle_pending_index(&self) -> bool {
        self.key_wanted() && !self.index_all && self.index_dirty.is_empty() && self.index_hash == self.runs_hash()
    }
    // index-key: end skip

    pub fn write_index(&mut self, dir: &Path, world_id: &mut impl FnMut(u32) -> u32) {
        if let Some(plan) = self.index_begin(dir) {
            self.index_write_at_once(dir, plan, world_id);
        }
    }

    /// chiacraft (asyncsave): `write_index` after `index_begin`: every region of `plan` built and
    /// written here (on every core), and the manifest.
    pub(crate) fn index_write_at_once(&mut self, dir: &Path, mut plan: IndexPlan, world_id: &mut impl FnMut(u32) -> u32) {
        let all = plan.all;
        let dirty = std::mem::take(&mut plan.dirty);
        let lod = dir.join("lod");
        // chiacraft (importwait, 12-03): only `u32::MAX` (gone) is a marker; runtime 0 (air) is
        // translated like any block. World id 0 is whatever was saved first, in an import a solid
        // block (lod_hv7imp: `mc:bedrock`): kept as 0 it read back as air, and the far land of a
        // reused index drew as flat slabs (hv22) where a rebuild drew it right.
        let mut id = |s: u32| if s == u32::MAX { s } else { world_id(s) };
        // chiacraft (lod-ab, 11-29): a few regions at a time (`WRITE_BATCH`), each region's body
        // built, written and dropped before the next few. Upstream built every region's body before
        // writing any: after a rebuild (`all`) that is the whole world's columns twice over (the
        // 411,610-chunk import, g3f). The columns' keys sorted by region once (8 bytes a column),
        // so each batch finds its own; the files are byte for byte the same.
        // chiacraft (indexkeep, 12-06): a whole write goes over the regions held in memory only. It
        // went over every region on disk, and a region on disk but not in memory has no columns
        // here, so it read as emptied and its file was removed (fb1: 38 of 47 far regions).
        let resident = &self.index_resident;
        let wanted = |r: &IVec2| (all && resident.contains(r)) || dirty.contains(r);
        // chiacraft (lodstall, 12-05): the world ids first (`world_id` adds those the save has
        // not), then the regions on every core (`write_index_regions`).
        // Not whole: the changed regions' columns looked up, not every column's key read (an
        // import's 92 million at each save).
        let cols: Vec<IVec2> = if all { self.columns.keys().copied().collect() } else { self.region_columns(dirty.iter().copied()) };
        let ids = self.column_ids(&cols, &mut id);
        // chiacraft (indexkeep, 12-06): test only, off unless `WEFT_TEST_INDEX_FAIL=1`: the first
        // server write with columns leaves one state's id out (as fb1's missing water id did), so
        // its regions are not written and the retry and the files kept can be shown in a run.
        let poison = if !cols.is_empty() && test_index_fail_once() { cols.first().map(|p| self.columns[p].top) } else { None };
        if let Some(s) = poison {
            log::warn!("saved LOD index: WEFT_TEST_INDEX_FAIL: state {s}'s id left out of this write");
        }
        let lookup = |s: u32| if Some(s) == poison { None } else { ids.get(&s).copied() };
        let w =
            write_index_regions(&lod, cols, &self.columns, &self.edited_scatter, &self.index_files, &self.biome_world, &wanted, &lookup);
        self.index_apply(&mut plan, w);
        self.index_end(dir, plan);
    }

    /// chiacraft (asyncsave): the keys in `columns` of index regions `regions`.
    fn region_columns(&self, regions: impl Iterator<Item = IVec2>) -> Vec<IVec2> {
        let mut out = Vec::new();
        for r in regions {
            let origin = r * REGION_BLOCKS;
            for i in 0..REGION_BLOCKS * REGION_BLOCKS {
                let p = origin + IVec2::new(i % REGION_BLOCKS, i / REGION_BLOCKS);
                if self.columns.contains_key(&p) {
                    out.push(p);
                }
            }
        }
        out
    }

    /// chiacraft (asyncsave): the world ids of every state columns `cols` name.
    fn column_ids(&self, cols: &[IVec2], id: &mut impl FnMut(u32) -> u32) -> FxHashMap<u32, u32> {
        let mut ids: FxHashMap<u32, u32> = FxHashMap::default();
        let mut add = |s: u32| {
            ids.entry(s).or_insert_with(|| id(s));
        };
        for col in cols.iter().map(|p| &self.columns[p]) {
            add(col.top);
            add(col.under);
            for sp in &col.spans {
                add(sp.block);
            }
            if col.plant != 0 && col.plant != NO_PLANT {
                add(col.plant);
            }
            // chiacraft (farwater-beds, 12-06): the water's id too. Left out, every region with a lake
            // was skipped, the next write was a whole one (`index_all`), and that removed every
            // region file not held in memory (fb1: 38 of 47).
            if col.has_water() {
                add(col.water);
            }
        }
        ids
    }

    /// chiacraft (asyncsave, 12-08): `write_index`'s start: whether to write, the index manifest
    /// removed (a save cut short leaves no index, not a wrong one), and the regions to write
    /// (`IndexPlan`). None: nothing to write.
    pub(crate) fn index_begin(&mut self, dir: &Path) -> Option<IndexPlan> {
        if !matches!(self.rebuild, Rebuild::Ready) {
            return None;
        }
        // Also when only the runs were written again (a cube saved, its check still to come):
        // the index names the runs it goes with.
        let hash = self.runs_hash();
        if !self.index_all && self.index_dirty.is_empty() && self.index_hash == hash {
            return None;
        }
        let t0 = std::time::Instant::now();
        let lod = dir.join("lod");
        let _ = std::fs::create_dir_all(&lod);
        // Gone while the regions are written: a save cut short leaves no index, not a wrong one.
        let _ = std::fs::remove_file(lod.join("index.bin"));
        // A whole write goes by every key in `columns`: none of a region let go may be among them.
        if self.index_all {
            self.let_go_some(std::time::Duration::MAX);
        }
        let all = std::mem::take(&mut self.index_all);
        let mut dirty = std::mem::take(&mut self.index_dirty);
        // A region on disk not read would be written with only what changed: never.
        dirty.retain(|r| {
            let ok = all || self.index_resident.contains(r) || !self.index_files.contains(r);
            if !ok {
                log::error!("saved LOD index: index region {r} changed before it was read; not written");
            }
            ok
        });
        Some(IndexPlan { t0, all, dirty, regions: 0, columns: 0, failed: 0, retry: Vec::new() })
    }

    /// chiacraft (asyncsave): what `write_index_regions` did, put in.
    fn index_apply(&mut self, plan: &mut IndexPlan, w: IndexWritten) {
        for r in &w.emptied {
            self.index_files.remove(r);
        }
        plan.failed += w.failed + w.skipped.len();
        // chiacraft (indexkeep, 12-06): what was not written is tried again, by itself.
        plan.retry
            .extend(w.skipped.iter().chain(&w.failed_at).copied());
        plan.regions += w.regions.len();
        plan.columns += w.columns;
        self.index_files.extend(w.regions.iter().copied());
    }

    /// chiacraft (asyncsave, 12-08, `core:flush_off_lock`): rows `rows` (of `REGION_BLOCKS`) of
    /// index region `r`'s columns, appended to `b`: one storage lock hold's part; the number of
    /// columns. A column changed between parts marks the region again, so the next save writes it
    /// whole again (`index_dirty`).
    pub(crate) fn index_rows(&self, r: IVec2, rows: std::ops::Range<i32>, b: &mut Vec<u8>, world_id: &mut impl FnMut(u32) -> u32) -> u64 {
        let id = std::cell::RefCell::new(world_id);
        let id = |s: u32| -> Result<u32, u32> { Ok(if s == u32::MAX { s } else { (id.borrow_mut())(s) }) };
        let origin = r * REGION_BLOCKS;
        let mut n = 0;
        for i in rows.start * REGION_BLOCKS..rows.end.min(REGION_BLOCKS) * REGION_BLOCKS {
            let p = origin + IVec2::new(i % REGION_BLOCKS, i / REGION_BLOCKS);
            if let Some(col) = self.columns.get(&p) {
                // Never Err: every state has a world id here.
                if index_col_bytes(col, b, &id, &self.biome_world).is_ok() {
                    n += 1;
                }
            }
        }
        n
    }

    /// chiacraft (asyncsave, `core:flush_off_lock`): index region `r`'s file once its columns are
    /// built (`index_rows`, `n` of them in `cols`), with its scatter marks, before it is packed
    /// (`write_index_file` writes it off the storage lock, `index_region_written` puts in what
    /// that came to). None: the region holds nothing now, and its file is removed.
    pub(crate) fn index_region_finish(
        &mut self,
        dir: &Path,
        plan: &mut IndexPlan,
        r: IVec2,
        cols: &[u8],
        n: u64,
    ) -> Option<(PathBuf, Vec<u8>)> {
        let of = |p: IVec2| p.div_euclid(IVec2::splat(REGION_BLOCKS));
        let (mut m, mut k) = (Vec::new(), 0u64);
        for (p, list) in self.edited_scatter.iter().filter(|(p, _)| of(**p) == r) {
            k += 1;
            for v in [p.x as u32, p.y as u32] {
                m.extend_from_slice(&v.to_le_bytes());
            }
            m.push(list.len() as u8);
            for &f in list {
                m.extend_from_slice(&f.to_le_bytes());
            }
        }
        let path = dir.join("lod").join(format!("i.{}.{}.bin", r.x, r.y));
        if n == 0 && k == 0 {
            if self.index_files.remove(&r) {
                let _ = std::fs::remove_file(&path);
            }
            self.index_writing.remove(&r);
            return None;
        }
        plan.columns += n;
        Some((path, index_file_body(cols, n, &m, k)))
    }

    /// chiacraft (asyncsave): what writing index region `r` came to (`write_index_file`).
    pub(crate) fn index_region_written(&mut self, plan: &mut IndexPlan, r: IVec2, ok: bool) {
        self.index_writing.remove(&r);
        if ok {
            self.index_files.insert(r);
            plan.regions += 1;
        } else {
            plan.failed += 1;
            plan.retry.push(r);
        }
    }

    /// chiacraft (asyncsave): `write_index`'s end: the manifest, once every region is written.
    pub(crate) fn index_end(&mut self, dir: &Path, plan: IndexPlan) {
        let IndexPlan { t0, regions, columns: columns_written, failed, retry, .. } = plan;
        if self.index_broken {
            log::error!(
                "saved LOD index: a region could not be read this run, so no index.bin is written; the next load works it out again"
            );
            return;
        }
        if failed > 0 {
            // No manifest: the next load works the index out again. chiacraft (indexkeep, 12-06):
            // this run writes again only the regions not written (`index_all` here made the next
            // write a whole one, which removed every region file not in memory).
            log::error!(
                "saved LOD index: {failed} regions not written ({:?}); no index.bin till they are, tried again at the next save",
                retry
            );
            self.index_dirty.extend(retry);
            return;
        }
        // The runs as on disk now (written before the index): the next load checks them.
        let hash = self.runs_hash();
        let manifest = dir.join("lod").join("index.bin");
        let mut m = INDEX_MAGIC.to_vec();
        for v in [self.index_key, hash, self.index_files.len() as u64] {
            m.extend_from_slice(&v.to_le_bytes());
        }
        for r in &self.index_files {
            m.extend_from_slice(&r.x.to_le_bytes());
            m.extend_from_slice(&r.y.to_le_bytes());
        }
        if let Err(e) = std::fs::write(&manifest, m) {
            log::error!("saving {}: {e}", manifest.display());
            self.index_all = true;
            return;
        }
        self.index_hash = hash;
        log::info!(
            "saved LOD index written: {} of {} regions ({} of {} columns) in {:.2} s",
            regions,
            self.index_files.len(),
            columns_written,
            self.columns.len(),
            t0.elapsed().as_secs_f32()
        );
    }

    /// chiacraft: takes the saved index (`write_index`) when it was worked out from these runs
    /// with this content and seed; else the first `request` rebuilds it as before.
    pub fn read_index(&mut self, dir: &Path, runtime_id: &(impl Fn(u32) -> u32 + Sync)) {
        if !matches!(self.rebuild, Rebuild::Deferred) || self.try_index(dir) {
            return;
        }
        // chiacraft (lod-ab, 11-29): many regions are left on disk; the rebuild reads them a band at
        // a time and lets each go (`request`). Read whole, the 411,610-chunk import held its 9.9
        // million cubes (about 55 GB) through the rebuild (g3g: 79.5 GB at its peak).
        if self.on_disk.len() > READ_WHOLE_REGIONS {
            self.stream_runs = true;
            log::info!("saved LOD runs: {} regions, read a band at a time by the rebuild", self.on_disk.len());
            return;
        }
        // No whole index: every run region is read, and the first `request` works it out.
        let t0 = std::time::Instant::now();
        let all: Vec<IVec2> = self.on_disk.keys().copied().collect();
        let n = self.load(&all, runtime_id);
        // The rebuild checks the unchecked cubes itself.
        self.recheck_regions.clear();
        log::info!("saved LOD runs read: {} cubes from {} regions in {:.2} s", n, self.resident.len(), t0.elapsed().as_secs_f32());
    }

    /// chiacraft: `read_index`'s index, if whole and worked out from these runs.
    fn try_index(&mut self, dir: &Path) -> bool {
        let t0 = std::time::Instant::now();
        let lod = dir.join("lod");
        let Ok(m) = std::fs::read(lod.join("index.bin")) else { return false };
        let Some(mut r) = m.strip_prefix(INDEX_MAGIC) else { return false };
        let (Some(key), Some(hash), Some(n)) = (take_u64(&mut r), take_u64(&mut r), take_u64(&mut r)) else { return false };
        let mut regions = Vec::with_capacity(n.min(1 << 20) as usize);
        for _ in 0..n {
            let (Some(x), Some(z)) = (take_u32(&mut r), take_u32(&mut r)) else { return false };
            regions.push(IVec2::new(x as i32, z as i32));
        }
        if key != self.index_key || hash != self.runs_hash() {
            log::info!(
                "saved LOD index not used: worked out for {}; its {} regions are sent as they are while the rebuild runs",
                if key != self.index_key { "another index version, content or seed" } else { "other saved runs" },
                regions.len()
            );
            // chiacraft (lodstale): a region file of another layout fails to read (`INDEX_MAGIC`)
            // and is left out.
            self.stale_files = regions.into_iter().collect();
            return false;
        }
        (self.rebuild, self.recheck, self.index_hash) = (Rebuild::Ready, true, hash);
        self.index_files = regions.into_iter().collect();
        log::info!(
            "saved LOD index found: {} regions, read near players as needed ({:.2} s)",
            self.index_files.len(),
            t0.elapsed().as_secs_f32()
        );
        true
    }
}

/// chiacraft (indexkeep, 12-06): true once a run, the first time it is asked, when the environment
/// sets `WEFT_TEST_INDEX_FAIL=1` (test runs only: a failed index write on purpose).
fn test_index_fail_once() -> bool {
    static FIRED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    std::env::var("WEFT_TEST_INDEX_FAIL").is_ok_and(|v| v == "1") && !FIRED.swap(true, std::sync::atomic::Ordering::Relaxed)
}

/// The index files' layout (manifest and regions). chiacraft (lodstale): raise it with any change
/// to their layout: an old index's regions are sent while a rebuild runs, and a region of another
/// layout must fail to read, not read as other columns.
// chiacraft (farwater-beds, 12-06): LIX4, a column's `water` and `water_y`.
const INDEX_MAGIC: &[u8] = b"LIX4";

/// chiacraft (lodstall, 12-05): what `write_index_regions` did.
#[derive(Default)]
struct IndexWritten {
    /// Regions whose files were written.
    regions: Vec<IVec2>,
    /// Regions that hold nothing now: their files were removed.
    emptied: Vec<IVec2>,
    /// Regions not written: a state in them has no world id in the table given.
    skipped: Vec<IVec2>,
    failed: usize,
    /// chiacraft (indexkeep, 12-06): the regions whose files could not be written (`failed` of them).
    failed_at: Vec<IVec2>,
    columns: u64,
}

/// chiacraft (lodstall, 12-05): the index files (`i.<x>.<z>.bin`, in `lod`) of the regions
/// `wanted` names, from `columns` (`cols` the keys of theirs) and `edited_scatter`; the files of `index_files` regions that hold
/// nothing now are removed. `id` gives a state's world id; a region with a state it has none for
/// is not written (`skipped`). A few regions at a time (`WRITE_BATCH`), each region's body built
/// and written on its own core; the bytes as `write_index` wrote them, one region after another on
/// the server thread (180 s for an import's 92 million columns on the laptop, lfi_c3).
#[allow(clippy::too_many_arguments)]
fn write_index_regions(
    lod: &Path,
    mut cols: Vec<IVec2>,
    columns: &Columns,
    edited_scatter: &FxHashMap<IVec2, Vec<u32>>,
    index_files: &FxHashSet<IVec2>,
    biome_world: &[u16],
    wanted: &(dyn Fn(&IVec2) -> bool + Sync),
    id: &(dyn Fn(u32) -> Option<u32> + Sync),
) -> IndexWritten {
    use rayon::prelude::*;
    let of = |p: IVec2| p.div_euclid(IVec2::splat(REGION_BLOCKS));
    let id = |s: u32| if s == u32::MAX { Some(s) } else { id(s) };
    // The columns' keys (those `wanted` asks for, `cols`) sorted by region once (8 bytes a
    // column), so each batch finds its own.
    cols.par_sort_unstable_by_key(|&p| {
        let r = of(p);
        (r.x, r.y)
    });
    let mut marks: Vec<IVec2> = edited_scatter
        .keys()
        .copied()
        .filter(|&p| wanted(&of(p)))
        .collect();
    marks.sort_unstable_by_key(|&p| {
        let r = of(p);
        (r.x, r.y)
    });
    // Each region with something to write, and where its columns and marks start.
    let mut regions: Vec<IVec2> = cols.iter().chain(&marks).map(|&p| of(p)).collect();
    regions.sort_unstable_by_key(|r| (r.x, r.y));
    regions.dedup();
    let span = |list: &[IVec2], r: IVec2| {
        let lo = list.partition_point(|&p| {
            let q = of(p);
            (q.x, q.y) < (r.x, r.y)
        });
        let hi = list.partition_point(|&p| {
            let q = of(p);
            (q.x, q.y) <= (r.x, r.y)
        });
        lo..hi
    };
    // Regions written that now hold nothing: their files go.
    let has: FxHashSet<IVec2> = regions.iter().copied().collect();
    let emptied: Vec<IVec2> = index_files
        .iter()
        .filter(|r| wanted(r) && !has.contains(r))
        .copied()
        .collect();
    for r in &emptied {
        let _ = std::fs::remove_file(lod.join(format!("i.{}.{}.bin", r.x, r.y)));
    }
    // chiacraft (indexkeep, 12-06): a region not written says which state had no world id.
    let id = |s: u32| -> Result<u32, u32> { id(s).ok_or(s) };
    let body = |r: IVec2| -> Result<IndexBody, u32> {
        let (mut b, mut n) = (Vec::new(), 0u64);
        for p in &cols[span(&cols, r)] {
            n += 1;
            index_col_bytes(&columns[p], &mut b, &id, biome_world)?;
        }
        let (mut m, mut k) = (Vec::new(), 0u64);
        for p in &marks[span(&marks, r)] {
            let list = &edited_scatter[p];
            k += 1;
            for v in [p.x as u32, p.y as u32] {
                m.extend_from_slice(&v.to_le_bytes());
            }
            m.push(list.len() as u8);
            for &f in list {
                m.extend_from_slice(&f.to_le_bytes());
            }
        }
        Ok((r, b, n, m, k))
    };
    let mut out = IndexWritten { emptied, ..Default::default() };
    for batch in regions.chunks(WRITE_BATCH) {
        let bodies: Vec<(IVec2, Result<IndexBody, u32>)> = batch.par_iter().map(|&r| (r, body(r))).collect();
        for (r, b) in &bodies {
            if let Err(state) = b {
                log::error!("saved LOD index: region {r} not written: block state {state} has no world id in the table given");
            }
        }
        let written: Vec<(IVec2, bool)> = bodies
            .into_par_iter()
            .filter_map(|(r, b)| b.ok().map(|b| (r, b)))
            .map(|(r, (_, cols, n_cols, marks, n_marks))| {
                let b = index_file_body(&cols, n_cols, &marks, n_marks);
                (r, !write_index_file(&lod.join(format!("i.{}.{}.bin", r.x, r.y)), &b))
            })
            .collect();
        for &r in batch {
            match written.iter().find(|w| w.0 == r) {
                Some((_, true)) => {
                    out.failed += 1;
                    out.failed_at.push(r);
                }
                Some((_, false)) => out.regions.push(r),
                None => out.skipped.push(r),
            }
        }
        out.columns += batch
            .iter()
            .filter(|r| out.regions.contains(r))
            .map(|&r| span(&cols, r).len() as u64)
            .sum::<u64>();
    }
    out
}

/// chiacraft (asyncsave, 12-08): one column of an index region's file (the layout `read_index`
/// reads, `INDEX_MAGIC`), appended to `b`; Err names a state `id` has no world id for.
fn index_col_bytes(col: &LodColumn, b: &mut Vec<u8>, id: &impl Fn(u32) -> Result<u32, u32>, biome_world: &[u16]) -> Result<(), u32> {
    for v in [col.x as u32, col.z as u32, col.y as u32, id(col.top)?, id(col.under)?, map_light_biome(col.light, biome_world)] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.push(col.spans.len() as u8);
    for sp in &col.spans {
        for v in [sp.bottom as u32, sp.top as u32, id(sp.block)?, map_light_biome(sp.light, biome_world)] {
            b.extend_from_slice(&v.to_le_bytes());
        }
    }
    b.push(col.removed_scatter.len() as u8);
    for &f in &col.removed_scatter {
        b.extend_from_slice(&f.to_le_bytes());
    }
    let plant = match col.plant {
        0 | NO_PLANT => col.plant,
        s => id(s)?,
    };
    b.extend_from_slice(&plant.to_le_bytes());
    // chiacraft (farwater-beds, 12-06): the column's own water (`LodColumn::water`) and its top.
    let water = match col.water {
        0 | NO_WATER => col.water,
        s => id(s)?,
    };
    b.extend_from_slice(&water.to_le_bytes());
    b.extend_from_slice(&(col.water_y as u32).to_le_bytes());
    Ok(())
}

/// chiacraft (asyncsave): an index region's whole file, unpacked: header, columns, marks.
fn index_file_body(cols: &[u8], n_cols: u64, marks: &[u8], n_marks: u64) -> Vec<u8> {
    let mut b = Vec::with_capacity(INDEX_MAGIC.len() + 16 + cols.len() + marks.len());
    b.extend_from_slice(INDEX_MAGIC);
    b.extend_from_slice(&n_cols.to_le_bytes());
    b.extend_from_slice(&n_marks.to_le_bytes());
    b.extend_from_slice(cols);
    b.extend_from_slice(marks);
    b
}

/// chiacraft: chunk columns across a region of saved runs and index (`DimTops::write`), and
/// blocks across it.
pub(crate) const REGION: i32 = 32;
pub(crate) const REGION_BLOCKS: i32 = REGION * 16;
/// chiacraft (asyncsave, 12-08, `core:flush_off_lock`): how long one storage lock hold of
/// `saves::flush_shared` builds a region: a run region a chunk column at a time, an index region a
/// row of 512 block columns at a time, at least one each hold. Built whole, an index region held
/// the lock 120-255 ms on the 5090 (as1B); 4 rows of a run region a hold, 137 ms while a rebuild
/// ran (ls3) and 244-510 ms on a loaded slot (ls2).
pub(crate) const HOLD_BUDGET: std::time::Duration = std::time::Duration::from_millis(4);

/// chiacraft (asyncsave): a run region's body before its columns (`DimTops::run_body_cols`).
pub(crate) fn run_body_start() -> Vec<u8> {
    MAGIC.to_vec()
}

/// chiacraft (asyncsave): per run region: its file's length and time as written, none if removed,
/// Err if it failed.
pub(crate) type RunWrote = Result<Option<(u64, u64)>, ()>;

/// chiacraft (asyncsave, 12-08): packs and writes run region `r`'s body (`DimTops::run_body`); no
/// storage needed, so `saves::flush_shared` does it off the storage lock.
pub(crate) fn write_run_file(lod: &Path, r: IVec2, b: Vec<u8>) -> RunWrote {
    let path = lod.join(format!("r.{}.{}.bin", r.x, r.y));
    if b.len() == MAGIC.len() {
        let _ = std::fs::remove_file(&path);
        return Ok(None);
    }
    // The size goes in front as a u32 (upstream's whole-dimension file wrapped it).
    if b.len() > u32::MAX as usize {
        log::error!("saving {}: {} bytes, more than a region file holds; not written", path.display(), b.len());
        return Ok(file_meta(&path));
    }
    let packed = lz4_flex::compress_prepend_size(&b);
    match std::fs::write(&path, packed) {
        Ok(()) => Ok(file_meta(&path)),
        Err(e) => {
            log::error!("saving {}: {e}", path.display());
            Err(())
        }
    }
}

/// chiacraft (asyncsave): packs and writes an index region's body; true if written.
/// chiacraft (lodstale): written beside and renamed over, so a join reading the old index's file
/// while the rebuild writes it (`stale_by_region`) reads one whole.
pub(crate) fn write_index_file(path: &Path, b: &[u8]) -> bool {
    let tmp = path.with_extension("bin.tmp");
    std::fs::write(&tmp, lz4_flex::compress_prepend_size(b))
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| log::error!("saving {}: {e}", path.display()))
        .is_ok()
}

/// chiacraft (asyncsave, 12-08): an index write in parts (`DimTops::index_begin`, `index_region_body`,
/// `index_region_written`, `index_end`), so its files are written off the storage lock.
pub(crate) struct IndexPlan {
    t0: std::time::Instant,
    /// Every region in memory written (after a rebuild): done in one go, as before (`write_index`).
    pub(crate) all: bool,
    /// The regions to write.
    pub(crate) dirty: FxHashSet<IVec2>,
    regions: usize,
    columns: u64,
    failed: usize,
    retry: Vec<IVec2>,
}

/// Run regions built and written together (`DimTops::write`): about the threads' worth.
const WRITE_BATCH: usize = 8;
/// One index region's file before it is packed (`write_index`): the region, its columns' bytes
/// and count, its scatter marks' bytes and count.
type IndexBody = (IVec2, Vec<u8>, u64, Vec<u8>, u64);
/// chiacraft (lod-ab, 11-29): chunk columns a rebuild works out before applying them
/// (`request`): a few hundred MB of states at most, not the whole world's.
const REBUILD_PART: usize = 4096;
/// chiacraft: up to this many run regions (each 32 by 32 chunk columns) a rebuild reads them all
/// first, as before; more, a band at a time (`stream_runs`).
const READ_WHOLE_REGIONS: usize = 16;

/// chiacraft: the region of chunk column `col`.
fn region(col: IVec2) -> IVec2 {
    col.div_euclid(IVec2::splat(REGION))
}

/// chiacraft: the regions `DimTops::keep_near` keeps for players at chunk columns `centers`
/// (with their view radius): those within it, and a region more around.
fn near_regions(centers: &[(IVec2, i32)]) -> FxHashSet<IVec2> {
    let mut wanted = FxHashSet::default();
    for &(c, radius) in centers {
        let (lo, hi) = (region(c - IVec2::splat(radius)) - IVec2::ONE, region(c + IVec2::splat(radius)) + IVec2::ONE);
        for z in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                wanted.insert(IVec2::new(x, z));
            }
        }
    }
    wanted
}

/// chiacraft: one run region's file (`r.<x>.<z>.bin` in `lod`), its ids made this run's with
/// `runtime_id`; why not, if it can't be read whole.
fn read_runs_file(lod: &Path, r: IVec2, runtime_id: &impl Fn(u32) -> u32, biomes: &[u16]) -> Result<Vec<(IVec2, i32, CubeTops)>, String> {
    // index-key: skip (bookkeeping: no column is made here; `build.rs` `index_hash`)
    if crate::reuse::on() {
        return read_runs_reuse(lod, r, runtime_id, biomes);
    }
    // index-key: end skip
    let path = lod.join(format!("r.{}.{}.bin", r.x, r.y));
    std::fs::read(&path)
        .map_err(|e| e.to_string())
        .and_then(|raw| lz4_flex::decompress_size_prepended(&raw).map_err(|e| format!("unpacking: {e}")))
        .and_then(|b| {
            let body = b.strip_prefix(MAGIC).ok_or("another layout")?;
            parse_runs(body, runtime_id, biomes).ok_or_else(|| "cut short".to_string())
        })
}

/// chiacraft: one index region's file (`i.<x>.<z>.bin` in `dir`), its ids made this run's with
/// `table` (world ids to this run's) and its biomes with `biomes`; none if it can't be read whole.
fn read_index_file(dir: &Path, reg: IVec2, table: &[u32], biomes: &[u16]) -> Option<IndexPart> {
    let id = |s: u32| if s == u32::MAX { s } else { table.get(s as usize).copied().unwrap_or(0) };
    let raw = std::fs::read(dir.join(format!("i.{}.{}.bin", reg.x, reg.y))).ok()?;
    let b = lz4_flex::decompress_size_prepended(&raw).ok()?;
    parse_index(b.strip_prefix(INDEX_MAGIC)?, &id, biomes)
}

/// chiacraft: the region files `<kind>.<x>.<z>.bin` in `dir`.
fn region_files(dir: &Path, kind: &str) -> Vec<(IVec2, std::path::PathBuf)> {
    let Ok(list) = std::fs::read_dir(dir) else { return Vec::new() };
    list.flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let rest = name
                .strip_prefix(kind)?
                .strip_prefix('.')?
                .strip_suffix(".bin")?;
            let (x, z) = rest.split_once('.')?;
            Some((IVec2::new(x.parse().ok()?, z.parse().ok()?), e.path()))
        })
        .collect()
}

fn take_u64(r: &mut &[u8]) -> Option<u64> {
    let (v, rest) = r.split_first_chunk::<8>()?;
    *r = rest;
    Some(u64::from_le_bytes(*v))
}

fn take_u32(r: &mut &[u8]) -> Option<u32> {
    let (v, rest) = r.split_first_chunk::<4>()?;
    *r = rest;
    Some(u32::from_le_bytes(*v))
}

fn take_u8(r: &mut &[u8]) -> Option<u8> {
    let (v, rest) = r.split_first()?;
    *r = rest;
    Some(*v)
}

/// One index region's columns and scatter marks.
type IndexPart = (Vec<(IVec2, LodColumn)>, Marks);
/// An index region's marks as read (`edited_scatter`'s).
type Marks = Vec<(IVec2, Vec<u32>)>;

/// One index region file (after `INDEX_MAGIC`); none if it is cut short or runs long.
fn parse_index(mut r: &[u8], id: &impl Fn(u32) -> u32, biomes: &[u16]) -> Option<IndexPart> {
    let (n_cols, n_marks) = (take_u64(&mut r)?, take_u64(&mut r)?);
    let mut columns = Vec::with_capacity(n_cols.min(1 << 20) as usize);
    for _ in 0..n_cols {
        let (x, z, y) = (take_u32(&mut r)? as i32, take_u32(&mut r)? as i32, take_u32(&mut r)? as i32);
        let (top, under, light) = (id(take_u32(&mut r)?), id(take_u32(&mut r)?), map_light_biome(take_u32(&mut r)?, biomes));
        let mut spans = Vec::new();
        for _ in 0..take_u8(&mut r)? {
            let (bottom, top) = (take_u32(&mut r)? as i32, take_u32(&mut r)? as i32);
            spans.push(Span { bottom, top, block: id(take_u32(&mut r)?), light: map_light_biome(take_u32(&mut r)?, biomes) });
        }
        let mut removed_scatter = Vec::new();
        for _ in 0..take_u8(&mut r)? {
            removed_scatter.push(take_u32(&mut r)?);
        }
        let plant = match take_u32(&mut r)? {
            p @ (0 | NO_PLANT) => p,
            s => id(s),
        };
        // chiacraft (farwater-beds, 12-06): the column's own water and its top.
        let water = match take_u32(&mut r)? {
            w @ (0 | NO_WATER) => w,
            s => id(s),
        };
        let water_y = take_u32(&mut r)? as i32;
        columns.push((IVec2::new(x, z), LodColumn { x, z, y, top, under, light, spans, removed_scatter, plant, water, water_y }));
    }
    let mut marks = Vec::with_capacity(n_marks.min(1 << 20) as usize);
    for _ in 0..n_marks {
        let p = IVec2::new(take_u32(&mut r)? as i32, take_u32(&mut r)? as i32);
        let mut ids = Vec::new();
        for _ in 0..take_u8(&mut r)? {
            ids.push(take_u32(&mut r)?);
        }
        marks.push((p, ids));
    }
    r.is_empty().then_some((columns, marks))
}

/// The cubes of one run file (after `MAGIC`); none if it is cut short anywhere (upstream kept
/// the cubes before the cut and dropped the rest without a word).
fn parse_runs(mut r: &[u8], runtime_id: &impl Fn(u32) -> u32, biomes: &[u16]) -> Option<Vec<(IVec2, i32, CubeTops)>> {
    let mut out = Vec::new();
    while !r.is_empty() {
        let (x, y, z) = (take_u32(&mut r)?, take_u32(&mut r)?, take_u32(&mut r)?);
        let checked = take_u8(&mut r)?;
        let mut differs = [0u64; 4];
        for m in &mut differs {
            *m = take_u64(&mut r)?;
        }
        let mut at = Box::new([0u16; 257]);
        let mut runs = Vec::new();
        for i in 0..256 {
            at[i] = runs.len() as u16;
            for _ in 0..take_u8(&mut r)? {
                let (lo, hi, block, light) = (take_u8(&mut r)?, take_u8(&mut r)?, take_u32(&mut r)?, take_u32(&mut r)?);
                runs.push(Span { bottom: lo as i32, top: hi as i32, block: runtime_id(block), light: map_light_biome(light, biomes) });
            }
        }
        at[256] = runs.len() as u16;
        out.push((IVec2::new(x as i32, z as i32), y as i32, CubeTops { at, runs, differs, checked: checked != 0 }));
    }
    Some(out)
}

// index-key: skip (bookkeeping: no column is made here; `build.rs` `index_hash`)
/// chiacraft (rf2, 12-11, `core:alloc_reuse`): `read_runs_file` with the file and its unpacked
/// bytes in kept buffers (`reuse::take_bytes`, bounded), not two new ones freed after each region
/// (RF8: 12 and 70 MB frees a run region read). The same cubes, the same errors.
fn read_runs_reuse(lod: &Path, r: IVec2, runtime_id: &impl Fn(u32) -> u32, biomes: &[u16]) -> Result<Vec<(IVec2, i32, CubeTops)>, String> {
    use std::io::Read;
    use crate::reuse::{FILE, UNPACKED};
    let (mut raw, mut b) = (crate::reuse::take_bytes(FILE), crate::reuse::take_bytes(UNPACKED));
    let out = (|| {
        std::fs::File::open(lod.join(format!("r.{}.{}.bin", r.x, r.y)))
            .and_then(|mut f| f.read_to_end(&mut raw))
            .map_err(|e| e.to_string())?;
        let (size, rest) = lz4_flex::block::uncompressed_size(&raw).map_err(|e| format!("unpacking: {e}"))?;
        b.resize(size, 0);
        let n = lz4_flex::block::decompress_into(rest, &mut b).map_err(|e| format!("unpacking: {e}"))?;
        if n != size {
            return Err(format!("unpacking: {n} bytes of {size}"));
        }
        let body = b.strip_prefix(MAGIC).ok_or("another layout")?;
        parse_runs(body, runtime_id, biomes).ok_or_else(|| "cut short".to_string())
    })();
    crate::reuse::put_bytes(FILE, raw);
    crate::reuse::put_bytes(UNPACKED, b);
    out
}

/// chiacraft (rf2, 12-11, `core:lod_region_pool`): `read_index_file` into kept buffers and a kept
/// map (`lod_pool`), the columns filled in place (`parse_index_pooled`); none as there.
fn read_index_pooled(dir: &Path, reg: IVec2, table: &[u32], biomes: &[u16]) -> Option<(FxHashMap<IVec2, LodColumn>, Marks)> {
    use std::io::Read;
    let id = |s: u32| if s == u32::MAX { s } else { table.get(s as usize).copied().unwrap_or(0) };
    use crate::reuse::{FILE, UNPACKED};
    let (mut raw, mut b) = (super::lod_pool::take_bytes(FILE), super::lod_pool::take_bytes(UNPACKED));
    let unpacked = (|| {
        std::fs::File::open(dir.join(format!("i.{}.{}.bin", reg.x, reg.y)))
            .ok()?
            .read_to_end(&mut raw)
            .ok()?;
        let (size, rest) = lz4_flex::block::uncompressed_size(&raw).ok()?;
        b.resize(size, 0);
        let n = lz4_flex::block::decompress_into(rest, &mut b).ok()?;
        b.truncate(n);
        Some(())
    })();
    let out = unpacked.and_then(|()| parse_index_pooled(b.strip_prefix(INDEX_MAGIC)?, &id, biomes));
    super::lod_pool::put_bytes(FILE, raw);
    super::lod_pool::put_bytes(UNPACKED, b);
    out
}

/// chiacraft (rf2, `core:lod_region_pool`): `parse_index` into a map and columns taken from the
/// pool: each column's fields set and its span lists refilled in place. It must read exactly what
/// `parse_index` reads (the test `pooled_parse_reads_as_parse_index` holds them together; this
/// block is outside the index key, so a change to the layout goes into both).
fn parse_index_pooled(mut r: &[u8], id: &impl Fn(u32) -> u32, biomes: &[u16]) -> Option<(FxHashMap<IVec2, LodColumn>, Marks)> {
    let (mut map, mut cols) = super::lod_pool::take();
    let read = (|| {
        let (n_cols, n_marks) = (take_u64(&mut r)?, take_u64(&mut r)?);
        map.reserve((n_cols.min(1 << 20) as usize).saturating_sub(map.capacity()));
        for _ in 0..n_cols {
            let mut c = cols.pop().unwrap_or_else(|| LodColumn {
                x: 0,
                z: 0,
                y: 0,
                top: 0,
                under: 0,
                light: 0,
                spans: Vec::new(),
                removed_scatter: Vec::new(),
                plant: 0,
                water: 0,
                water_y: 0,
            });
            (c.x, c.z, c.y) = (take_u32(&mut r)? as i32, take_u32(&mut r)? as i32, take_u32(&mut r)? as i32);
            (c.top, c.under, c.light) = (id(take_u32(&mut r)?), id(take_u32(&mut r)?), map_light_biome(take_u32(&mut r)?, biomes));
            c.spans.clear();
            for _ in 0..take_u8(&mut r)? {
                let (bottom, top) = (take_u32(&mut r)? as i32, take_u32(&mut r)? as i32);
                c.spans.push(Span { bottom, top, block: id(take_u32(&mut r)?), light: map_light_biome(take_u32(&mut r)?, biomes) });
            }
            c.removed_scatter.clear();
            for _ in 0..take_u8(&mut r)? {
                c.removed_scatter.push(take_u32(&mut r)?);
            }
            c.plant = match take_u32(&mut r)? {
                p @ (0 | NO_PLANT) => p,
                s => id(s),
            };
            c.water = match take_u32(&mut r)? {
                w @ (0 | NO_WATER) => w,
                s => id(s),
            };
            c.water_y = take_u32(&mut r)? as i32;
            if let Some(mut old) = map.insert(IVec2::new(c.x, c.z), c) {
                // A column twice in a file: the last stands, as `collect` into a map keeps it.
                old.spans.clear();
                old.removed_scatter.clear();
                cols.push(old);
            }
        }
        let mut marks = Vec::with_capacity(n_marks.min(1 << 20) as usize);
        for _ in 0..n_marks {
            let p = IVec2::new(take_u32(&mut r)? as i32, take_u32(&mut r)? as i32);
            let mut ids = Vec::new();
            for _ in 0..take_u8(&mut r)? {
                ids.push(take_u32(&mut r)?);
            }
            marks.push((p, ids));
        }
        r.is_empty().then_some(marks)
    })();
    match read {
        Some(marks) => {
            super::lod_pool::put_back(cols);
            Some((map, marks))
        }
        None => {
            super::lod_pool::put_back_map(map, cols);
            None
        }
    }
}

/// chiacraft (measuring only): WEFT_LOD_SCATTER_PROBE=<n> times the scatter walk over n×n chunk
/// columns round 0,0 once, in the background: each start found and its blocks made, as a
/// rebuild does for every saved chunk column, so what a world with that many saved columns pays.
fn scatter_probe(c: &'static Content, dim: u32, seed: u64) {
    let Some(n) = std::env::var("WEFT_LOD_SCATTER_PROBE")
        .ok()
        .and_then(|v| v.parse::<i32>().ok())
    else {
        return;
    };
    crate::background().spawn(move || {
        use rayon::prelude::*;
        static POOL: crate::Pool = crate::Pool::new();
        let pool = crate::pool(&POOL, "lod probe", (crate::workers() / 2).max(1), true);
        pool.install(|| {
            let snap = Snapshot::new(c, dim, seed, u32::MAX);
            let t = std::time::Instant::now();
            let area: Vec<IVec2> = (0..n * n)
                .map(|i| IVec2::new(i % n - n / 2, i / n - n / 2))
                .collect();
            // A start line and every tenth, so a walk too long for the run still gives its rate
            // (lu14b, 11-27: 600 s passed with no line).
            log::info!("scatter probe: {} chunk columns on {} threads", area.len(), rayon::current_num_threads());
            let walked = std::sync::atomic::AtomicUsize::new(0);
            let tenth = (area.len() / 10).max(1);
            let found: Vec<Vec<Arc<Start>>> = area
                .par_iter()
                .map(|&col| {
                    let list = DimTops::scatter(snap, col).collect();
                    let k = walked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                    if k.is_multiple_of(tenth) {
                        log::info!("scatter probe: {k} of {} chunk columns walked in {:.1} s", area.len(), t.elapsed().as_secs_f32());
                    }
                    list
                })
                .collect();
            let t_found = t.elapsed();
            let mut seen = FxHashSet::default();
            let unique: Vec<Arc<Start>> = found
                .into_iter()
                .flatten()
                .filter(|s| seen.insert((s.feature, s.pos)))
                .collect();
            let blocks: usize = unique
                .par_iter()
                .map(|start| {
                    let f = &snap.def().features[start.feature];
                    start.lod_blocks(Snapshot { before: f.stage, ..snap }).len()
                })
                .sum();
            log::info!(
                "scatter probe: {} chunk columns, {} starts ({} blocks): starts {:.1} s, blocks {:.1} s on {} threads",
                area.len(),
                unique.len(),
                blocks,
                t_found.as_secs_f32(),
                (t.elapsed() - t_found).as_secs_f32(),
                rayon::current_num_threads()
            );
        });
    });
}

// index-key: end skip
/// chiacraft: a file's length and modified time (nanoseconds), what `runs_hash` goes by.
fn file_meta(path: &Path) -> Option<(u64, u64)> {
    let m = std::fs::metadata(path).ok()?;
    let time = m
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos() as u64;
    Some((m.len(), time))
}

/// chiacraft: the saved index's layout and the rules it is worked out by (which scatter counts,
/// how a column is made): raise it when either changes, and every world's index is worked out
/// once again. A game update that changes neither keeps it (Manager, 11-27: keyed by the build,
/// each update would have paid a big world's whole rebuild).
// 2: world id 0 is translated like any block (it read back as air: hv22's slab world).
// 3 (chiacraft, far-cover 12-04): a column's `plant`.
// 4 (chiacraft, farwater-beds 12-06): an imported column's water over its bed.
const INDEX_VERSION: u32 = 4;

/// chiacraft: what a saved index (`DimTops::write_index`) was worked out from besides the
/// runs: its version, the seed, the dimension, and the mods, blocks and features (their ids
/// are in it).
pub fn index_key(c: &Content, dim: u32, seed: u64) -> u64 {
    use std::hash::{Hash, Hasher};
    // chiacraft (lodstall, 12-05): each part hashed on its own and logged, so a key that differs
    // run to run says which part did (lfs_b6, lfs_b7: the same exe and save rebuilt an index).
    let part = |f: &mut dyn FnMut(&mut rustc_hash::FxHasher)| {
        let mut h = rustc_hash::FxHasher::default();
        f(&mut h);
        h.finish()
    };
    let base = part(&mut |h| (INDEX_VERSION, seed, dim).hash(h));
    // chiacraft (lod-index-key, 12-03): everything else a column is worked out by, so no change
    // slips past a hand-raised version (fb2: lod_hv7imp's index from before
    // `core:lod_import_ground` was reused, its trunks still ground pillars). The source that works
    // columns out (`WEFT_LOD_INDEX`, hashed at build time), the settings it reads, and the
    // terrain's formula at sample columns: a column is kept only where the saved cubes differ from
    // the formula's, and an imported one stands on the lower of the two grounds.
    // chiacraft (index-keep, 12-09, `core:lod_index_key_rules`): the source without its marked
    // bookkeeping blocks (`build.rs`), so an update that edits only those keeps the index: PK2 and
    // FLf each rebuilt 327094 columns for 475-514 s under load, as a player's first flight after
    // such an update would. 0: the whole file, as before.
    let source_code = if index_key_rules() { env!("WEFT_LOD_INDEX_RULES") } else { env!("WEFT_LOD_INDEX") };
    let source = part(&mut |h| {
        (
            source_code,
            import_ground(),
            import_float(),
            natural_ground(),
            NATURAL_GROUND_RULES,
            cap_float(),
            max_spans(),
            max_runs(),
            span_join_same(),
        )
            .hash(h)
    });
    // chiacraft (lodjoin, 12-05): the 64 samples side by side. One by one they took 2.5 s of the
    // join on the laptop (lj_a: about 40 ms a column, far out and past the caches); hashed in
    // order, so the key is the same.
    let samples: Vec<(i32, u32, u32)> = c.dims.get(dim as usize).map_or(Vec::new(), |def| {
        use rayon::prelude::*;
        (0..64i32)
            .into_par_iter()
            .map(|k| {
                // Spread over the near world and far out, on no grid of the formula's.
                let (x, z) = ((k * 7919 % 4093 - 2046) * (1 + k % 5 * 13), (k * 6271 % 4091 - 2045) * (1 + k % 7 * 11));
                // chiacraft (lodstall, 12-05): from the formula past the caches, which differed run
                // to run (`Terrain::formula_column`).
                match &def.terrain {
                    Some(t) => {
                        let (c, top) = t.formula_column(seed, x, z);
                        (c.height, c.biome, top)
                    }
                    None => {
                        let t = def.column(seed, x, z).unwrap_or_default();
                        (t.height, t.biome, def.surface_block(seed, x, z))
                    }
                }
            })
            .collect()
    });
    let first = &samples[..samples.len().min(4)];
    let terrain = part(&mut |h| {
        for v in &samples {
            v.hash(h);
        }
    });
    let mods = part(&mut |h| {
        for m in &c.mods {
            (&m.id, &m.version, &m.package).hash(h);
        }
    });
    let blocks = part(&mut |h| {
        for b in &c.blocks {
            (&b.name, b.states.to_string()).hash(h);
        }
    });
    let features = part(&mut |h| {
        for f in c
            .dims
            .get(dim as usize)
            .map_or(&[][..], |d| &d.features[..])
        {
            (&f.name, f.id).hash(h);
        }
    });
    log::info!(
        "saved LOD index key of dimension {dim}: base {base:016x}, source {source:016x} (import ground {}, float {}, natural ground {}, code {source_code}), terrain {terrain:016x} (first {first:?}), mods {mods:016x} ({:?}), blocks {blocks:016x} ({}), features {features:016x}",
        import_ground(),
        import_float(),
        natural_ground(),
        c.mods
            .iter()
            .map(|m| (&m.id, &m.version, &m.package))
            .collect::<Vec<_>>(),
        c.blocks.len()
    );
    part(&mut |h| (base, source, terrain, mods, blocks, features).hash(h))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// rf2 (12-11, `core:lod_region_pool`): the pooled reader reads a region's file as
    /// `parse_index` does, into fresh columns and into columns kept from a region before.
    #[test]
    fn pooled_parse_reads_as_parse_index() {
        let col = |x: i32, z: i32, n: usize| LodColumn {
            x,
            z,
            y: 60 + x,
            top: 3,
            under: 2,
            light: 15,
            spans: (0..n).map(|i| Span { bottom: 70 + i as i32 * 3, top: 71 + i as i32 * 3, block: 4, light: 7 }).collect(),
            removed_scatter: if n % 2 == 0 { vec![9, 10] } else { Vec::new() },
            plant: if x % 2 == 0 { NO_PLANT } else { 5 },
            water: if z % 3 == 0 { NO_WATER } else { 0 },
            water_y: 61,
        };
        let id = |s: u32| -> Result<u32, u32> { Ok(s) };
        let body = |cols: &[LodColumn]| {
            let mut b = Vec::new();
            for c in cols {
                index_col_bytes(c, &mut b, &id, &[]).unwrap();
            }
            let mut marks = Vec::new();
            marks.extend_from_slice(&1u32.to_le_bytes());
            marks.extend_from_slice(&2u32.to_le_bytes());
            marks.push(1);
            marks.extend_from_slice(&8u32.to_le_bytes());
            index_file_body(&b, cols.len() as u64, &marks, 1)
        };
        let same = |b: &[u8]| {
            let r = b.strip_prefix(INDEX_MAGIC).unwrap();
            let (list, marks) = parse_index(r, &|s| s, &[]).unwrap();
            let (map, pooled_marks) = parse_index_pooled(r, &|s| s, &[]).unwrap();
            let want: FxHashMap<IVec2, LodColumn> = list.into_iter().collect();
            assert_eq!(map, want);
            assert_eq!(pooled_marks, marks);
            map
        };
        let first: Vec<LodColumn> = (0..40).map(|i| col(i % 8, i / 8, (i % 5) as usize)).collect();
        let map = same(&body(&first));
        // Its columns kept (cleared) as a let-go gives them, then another region read into them.
        crate::server::lod_pool::put_back_map(map, Vec::new());
        let second: Vec<LodColumn> = (0..50).map(|i| col(100 + i % 10, i / 10, (4 - i % 5) as usize)).collect();
        same(&body(&second));
        // Cut short: none, as `parse_index` says.
        let b = body(&first);
        assert!(parse_index_pooled(&b[INDEX_MAGIC.len()..b.len() - 3], &|s| s, &[]).is_none());
    }

    /// far-float (12-09): a thin stack over air with ground lower down isn't the ground; a thick
    /// one (land over a cave), one with natural ground in it (an overhang), one on unsaved blocks,
    /// or the lowest stack is.
    /// lod-redesign (12-10): too many spans merge where the gaps are smallest; the portal's opening stays.
    #[test]
    fn too_many_spans_close_the_smallest_gaps() {
        let s = |bottom, top, block| Span { bottom, top, block, light: 0 };
        // A wall of touching pieces 70-79, the portal's opening 80-89, an arch 90-91 and more on it.
        let mut spans: Vec<Span> = (70..80).map(|y| s(y, y, y as u32 % 2 + 1)).collect();
        spans.extend([s(90, 90, 3), s(91, 91, 4), s(95, 96, 5)]);
        // The old budget of 8 (the default is 16 since 12-10, and these 13 spans fit it).
        fit_spans_to(&mut spans, MAX_SPANS, false);
        assert_eq!(spans.len(), MAX_SPANS);
        assert!(
            spans
                .windows(2)
                .any(|w| w[0].top == 79 && w[1].bottom == 90),
            "the opening 80-89 stays"
        );
        assert_eq!(spans[0].bottom, 70);
    }

    /// lod-redesign (12-10, the rose): with a bigger budget a window's panes keep their own spans, and
    /// joining one block's neighbours first keeps a run of another block apart.
    #[test]
    fn span_budget_and_same_block_first() {
        let s = |bottom, top, block| Span { bottom, top, block, light: 0 };
        // A window 152-167: panes of four colours between stone tracery, on a wall.
        let window: Vec<Span> = (152..168)
            .map(|y| s(y, y, [1, 9, 2, 9, 3, 9, 4, 9][(y - 152) as usize % 8]))
            .collect();
        let mut spans = window.clone();
        fit_spans_to(&mut spans, 16, false);
        assert_eq!(spans.len(), 16, "16 runs fit a budget of 16 untouched");
        let mut spans = window.clone();
        spans.extend([s(170, 171, 9), s(175, 175, 9), s(180, 180, 9)]);
        fit_spans_to(&mut spans, 16, true);
        assert_eq!(spans.len(), 16);
        assert!(
            spans[..16]
                .iter()
                .filter(|sp| sp.bottom >= 152 && sp.top <= 167)
                .count()
                >= 13,
            "the panes stay apart"
        );
        let mut spans = window;
        fit_spans_to(&mut spans, 8, false);
        assert_eq!(spans.len(), 8);
    }

    #[test]
    fn a_floating_stack_is_not_the_ground() {
        let all = |_: i32| true;
        // A flower head (two runs, 3 blocks) over air, the grass at 70.
        assert_eq!(
            float_ground(&[(80, 81, false), (79, 79, false), (68, 70, true)], all, |_| false, |_, _| false, |_| false, false),
            Some(70)
        );
        // A cap on a stem (the stem a trunk, not in `ground`): the cap floats.
        assert_eq!(float_ground(&[(75, 76, false), (60, 70, true)], all, |_| false, |_, _| false, |_| false, false), Some(70));
        // Two floating stacks over the ground.
        assert_eq!(
            float_ground(&[(90, 90, false), (80, 82, false), (60, 70, true)], all, |_| false, |_, _| false, |_| false, false),
            Some(70)
        );
        // Land over a cave, thicker than FLOAT_MAX: the ground.
        assert_eq!(float_ground(&[(60, 70, true), (40, 50, true)], all, |_| false, |_, _| false, |_| false, false), Some(70));
        // ffl (12-09): an overhang, grass on 3 dirt over a 2-block gap: natural, so the ground.
        assert_eq!(
            float_ground(&[(80, 80, true), (77, 79, true), (60, 74, true)], all, |_| false, |_, _| false, |_| false, false),
            Some(80)
        );
        // A thin built roof on a natural ledge is one stack with land in it: the ground.
        assert_eq!(
            float_ground(&[(82, 82, false), (80, 81, true), (60, 70, true)], all, |_| false, |_, _| false, |_| false, false),
            Some(82)
        );
        // Under the stack isn't saved: taken as standing on it.
        assert_eq!(float_ground(&[(80, 81, false), (68, 70, true)], |y| y != 79, |_| false, |_, _| false, |_| false, false), Some(81));
        // Nothing lower: the stack is the ground.
        assert_eq!(float_ground(&[(80, 81, false)], all, |_| false, |_, _| false, |_| false, false), Some(81));
        assert_eq!(float_ground(&[], all, |_| false, |_, _| false, |_| false, false), None);
        // lod-redesign (12-09, PIL), `split`: a head on a stem that isn't a trunk, on the grass at 70:
        // the grass is the ground, head and stem stand on it.
        assert_eq!(
            float_ground(&[(84, 86, false), (71, 83, false), (60, 70, true)], all, |_| false, |_, _| false, |_| false, true),
            Some(70)
        );
        // The roof on the ledge: the ledge is the ground, the roof on it.
        assert_eq!(
            float_ground(&[(82, 82, false), (80, 81, true), (60, 70, true)], all, |_| false, |_, _| false, |_| false, true),
            Some(81)
        );
        // Natural on top stays as it was; a floating head still floats.
        assert_eq!(
            float_ground(&[(80, 80, true), (77, 79, true), (60, 74, true)], all, |_| false, |_, _| false, |_| false, true),
            Some(80)
        );
        assert_eq!(
            float_ground(&[(80, 81, false), (79, 79, false), (68, 70, true)], all, |_| false, |_, _| false, |_| false, true),
            Some(70)
        );
        // No natural anywhere: as before.
        assert_eq!(float_ground(&[(80, 81, false)], all, |_| false, |_, _| false, |_| false, true), Some(81));
        // A steep cap's rim, 12 blocks of cap over air, the grass at 70: floats with `split` only.
        assert_eq!(float_ground(&[(71, 82, false), (60, 70, true)], all, |_| false, |_, _| false, |_| false, false), Some(82));
        assert_eq!(float_ground(&[(72, 83, false), (60, 70, true)], all, |_| false, |_, _| false, |_| false, true), Some(70));
        // Blossom over a cut-off cube (not known under it): thin floats with `split`, thick stays.
        assert_eq!(float_ground(&[(80, 81, false), (68, 70, true)], |y| y != 79, |_| false, |_, _| false, |_| false, true), Some(70));
        assert_eq!(float_ground(&[(70, 81, false), (50, 60, true)], |y| y != 69, |_| false, |_, _| false, |_| false, true), Some(81));
        // lod-redesign (hox, 12-10), `split`: natural ground over a buried build is the ground at its top.
        assert_eq!(
            float_ground(&[(82, 102, true), (63, 81, false), (40, 62, true)], all, |_| false, |_, _| false, |_| false, true),
            Some(102)
        );
        // A natural cap on a trunk floats while thin; the same over a small gap is an overhang and stays.
        assert_eq!(float_ground(&[(75, 76, true), (60, 70, true)], all, |y| y == 74, |_, _| false, |_| false, true), Some(70));
        assert_eq!(float_ground(&[(75, 76, true), (60, 70, true)], all, |_| false, |_, _| false, |_| false, true), Some(76));
        // lod-redesign (12-10, N1b): a terracotta cap 7 over a mushroom block on a concrete tower floats; the tower's
        // stone top is the ground. Soil over the same build (a buried room) stays.
        let tower = [(134, 134, true), (126, 126, false), (98, 98, false), (72, 97, true), (65, 71, true)];
        assert_eq!(float_ground(&tower, all, |_| false, |_, _| false, |y| y == 134, true), Some(97));
        assert_eq!(float_ground(&tower, all, |_| false, |_, _| false, |_| false, true), Some(134));
        // The garden's striped cap (12-10, N1b: HK1c kept it): 11 blocks of terracotta with a notch, on a stem (a
        // trunk, out of the list) ringed with terracotta, over the grass at 107. All of it floats.
        let cap = [(131, 134, true), (124, 129, true), (118, 119, true), (100, 107, true)];
        assert_eq!(float_ground(&cap, all, |_| false, |_, _| false, |y| y >= 118, true), Some(107));
        // A badlands slope: terracotta on the stone is land, its top the ground.
        assert_eq!(float_ground(&[(90, 99, true), (60, 89, true)], all, |_| false, |_, _| false, |y| y >= 90, true), Some(99));
        // Soil over a build (a buried room's crust over 6 blocks of air) stays.
        assert_eq!(
            float_ground(&[(98, 101, true), (80, 91, false), (60, 79, true)], all, |_| false, |_, _| false, |_| false, true),
            Some(101)
        );
        // hox (12-10): terracotta caps (natural by name) high over the grass float; split ones go together.
        assert_eq!(
            float_ground(
                &[(124, 125, true), (120, 123, true), (119, 119, true), (105, 105, true), (60, 104, true)],
                all,
                |_| false,
                |_, _| false,
                |_| false,
                true
            ),
            Some(105)
        );
        assert_eq!(
            float_ground(&[(92, 93, true), (90, 90, true), (72, 74, true)], all, |_| false, |_, _| false, |_| false, true),
            Some(74)
        );
        // A lake over a cave never floats; a thin crust 6 over a buried room stays.
        assert_eq!(
            float_ground(&[(57, 62, true), (44, 47, true)], all, |_| false, |lo, hi| lo <= 62 && hi >= 62, |_| false, true),
            Some(62)
        );
        assert_eq!(
            float_ground(&[(102, 105, true), (63, 95, false), (40, 62, true)], all, |_| false, |_, _| false, |_| false, true),
            Some(105)
        );
        // Not split: as before, natural is the ground.
        assert_eq!(float_ground(&[(124, 125, true), (105, 105, true)], all, |_| false, |_, _| false, |_| false, false), Some(125));
    }

    /// The biome in a saved light word goes through the save's biome table both ways (lod-ab,
    /// 11-28: a world's saved oceans read as mangrove swamp once biomes were added before them).
    #[test]
    fn saved_biomes_go_by_the_table() {
        let light = |b: u32| 0x00_12_34_56 | (b + 1) << BIOME_SHIFT;
        // World ids 0, 1, 2 are this run's 0, 5, (gone); and back.
        let runtime = [0u16, 5, crate::saves::NO_BIOME];
        assert_eq!(map_light_biome(light(1), &runtime), light(5));
        assert_eq!(map_light_biome(light(2), &runtime), 0x00_12_34_56);
        assert_eq!(map_light_biome(light(9), &runtime), 0x00_12_34_56);
        let world = [0u16, 0, 0, 0, 0, 1];
        assert_eq!(map_light_biome(map_light_biome(light(1), &runtime), &world), light(1));
        // No biome stays none; an empty table leaves it as it is.
        assert_eq!(map_light_biome(0x00_12_34_56, &runtime), 0x00_12_34_56);
        assert_eq!(map_light_biome(light(7), &[]), light(7));
    }

    /// A cube whose first column holds one run of block `block`.
    fn cube(block: u32) -> Arc<CubeTops> {
        let mut at = Box::new([1u16; 257]);
        at[0] = 0;
        Arc::new(CubeTops { at, runs: vec![Span { bottom: 0, top: 15, block, light: 0 }], differs: [0; 4], checked: true })
    }

    fn put(t: &mut DimTops, col: IVec2, y: i32, block: u32) {
        Arc::make_mut(&mut t.cubes)
            .entry(col)
            .or_default()
            .insert(y, cube(block));
        t.dirty.insert(region(col));
        t.resident.insert(region(col));
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("weft-lod-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn runs_round_trip_one_file_per_region() {
        let dir = temp("regions");
        let mut t = DimTops::default();
        put(&mut t, IVec2::new(0, 0), 3, 7);
        put(&mut t, IVec2::new(40, -1), -2, 9);
        t.write(&dir, &mut |s| s);
        assert!(dir.join("lod/r.0.0.bin").is_file());
        assert!(dir.join("lod/r.1.-1.bin").is_file());
        let mut back = DimTops::read(&dir);
        assert!(back.cubes.is_empty(), "nothing read before it is needed");
        back.read_index(&dir, &|s| s);
        assert!(back.unreadable.is_empty());
        assert_eq!(back.cubes[&IVec2::new(0, 0)][&3].column(0)[0].block, 7);
        assert_eq!(back.cubes[&IVec2::new(40, -1)][&-2].column(0)[0].block, 9);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A region file that cannot be read is said so and never written over (upstream's came
    /// back empty and the next save replaced it).
    #[test]
    fn unreadable_region_survives_the_next_save() {
        let dir = temp("corrupt");
        let mut t = DimTops::default();
        put(&mut t, IVec2::new(0, 0), 3, 7);
        put(&mut t, IVec2::new(40, 0), 1, 9);
        t.write(&dir, &mut |s| s);
        let bad = dir.join("lod/r.0.0.bin");
        let good = std::fs::read(&bad).unwrap();
        // Cut short: the size in front still says the whole.
        let cut = good[..good.len() / 2].to_vec();
        std::fs::write(&bad, &cut).unwrap();
        let mut back = DimTops::read(&dir);
        back.read_index(&dir, &|s| s);
        assert!(back.unreadable.contains(&IVec2::new(0, 0)));
        assert!(!back.cubes.contains_key(&IVec2::new(0, 0)));
        assert_eq!(back.cubes[&IVec2::new(40, 0)][&1].column(0)[0].block, 9);
        // A cube saved there this run: the file stays as it was.
        put(&mut back, IVec2::new(1, 1), 0, 11);
        put(&mut back, IVec2::new(41, 0), 0, 12);
        back.write(&dir, &mut |s| s);
        assert_eq!(std::fs::read(&bad).unwrap(), cut);
        // The readable region was written with its new cube.
        let mut again = DimTops::read(&dir);
        again.read_index(&dir, &|s| s);
        assert!(again.cubes.contains_key(&IVec2::new(41, 0)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Many run regions and no index: none read at load; the rebuild reads them a band at a time.
    #[test]
    fn many_regions_left_for_the_rebuild() {
        let dir = temp("stream");
        let mut t = DimTops::default();
        for i in 0..=READ_WHOLE_REGIONS as i32 {
            put(&mut t, IVec2::new(i * REGION, 0), 0, 7);
        }
        t.write(&dir, &mut |s| s);
        let mut back = DimTops::read(&dir);
        back.read_index(&dir, &|s| s);
        assert!(back.stream_runs);
        assert!(back.cubes.is_empty() && back.resident.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn column(x: i32, z: i32, top: u32) -> LodColumn {
        LodColumn { x, z, y: 70, top, under: top, light: 0, spans: Vec::new(), removed_scatter: Vec::new(), plant: 0, water: 0, water_y: 0 }
    }

    /// A whole index is found at load without reading its regions; they are read near players
    /// and for a join, nearest first, and let go when far.
    #[test]
    fn index_regions_read_as_needed() {
        let dir = temp("index");
        let mut t = DimTops::default();
        put(&mut t, IVec2::new(0, 0), 3, 7);
        put(&mut t, IVec2::new(70, 0), 1, 9);
        for c in [column(5, 5, 7), column(1130, 4, 9)] {
            t.columns.insert(IVec2::new(c.x, c.z), c);
        }
        t.index_all = true;
        t.write(&dir, &mut |s| s);
        t.write_index(&dir, &mut |s| s);
        assert!(dir.join("lod/index.bin").is_file());
        assert!(dir.join("lod/i.0.0.bin").is_file() && dir.join("lod/i.2.0.bin").is_file());

        let mut back = DimTops::read(&dir);
        back.set_runtime(Arc::new((0..16).collect()));
        back.read_index(&dir, &|s| s);
        assert!(matches!(back.rebuild, Rebuild::Ready));
        assert!(back.columns.is_empty() && back.cubes.is_empty(), "nothing read before it is needed");
        // A join far east: its region first, every column sent.
        let sent = back.columns_by_region(IVec2::new(70, 0));
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0][0].x, 1130);
        assert!(back.columns.is_empty(), "a join's columns are not kept");
        // A player at 0,0: its regions read, the far one not.
        back.keep_near(&[(IVec2::ZERO, 4)], &|s| s);
        assert!(back.columns.contains_key(&IVec2::new(5, 5)));
        assert!(!back.columns.contains_key(&IVec2::new(1130, 4)));
        assert!(back.cubes.contains_key(&IVec2::ZERO) && !back.cubes.contains_key(&IVec2::new(70, 0)));
        // Moved east: the first let go, the far one read.
        back.keep_near(&[(IVec2::new(70, 0), 4)], &|s| s);
        assert!(!back.columns.contains_key(&IVec2::new(5, 5)));
        assert!(back.columns.contains_key(&IVec2::new(1130, 4)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// chiacraft (lodstale): an index worked out for another version is not taken, but its
    /// regions are sent as they are till the rebuild is done, and a swap of a region's columns
    /// marks the ones it lost as gone.
    #[test]
    fn old_index_sent_while_rebuilt() {
        let dir = temp("stale");
        let mut t = DimTops::default();
        put(&mut t, IVec2::new(0, 0), 3, 7);
        put(&mut t, IVec2::new(70, 0), 1, 9);
        for c in [column(5, 5, 7), column(1130, 4, 9)] {
            t.columns.insert(IVec2::new(c.x, c.z), c);
        }
        t.index_all = true;
        t.write(&dir, &mut |s| s);
        t.write_index(&dir, &mut |s| s);

        let mut back = DimTops::read(&dir);
        back.index_key = 1;
        back.set_runtime(Arc::new((0..16).collect()));
        back.read_index(&dir, &|s| s);
        assert!(matches!(back.rebuild, Rebuild::Deferred), "another version: rebuilt");
        assert_eq!(back.stale_files.len(), 2);
        let sent = back.stale_by_region(IVec2::new(70, 0));
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0][0].x, 1130, "nearest first");
        // The rebuild's swap of region 0,0 lost its column: sent as gone, the region no longer sent.
        let (tx, rx) = crossbeam_channel::unbounded();
        back.swaps = Some(rx);
        tx.send((IVec2::ZERO, vec![gone_column(IVec2::new(5, 5))]))
            .unwrap();
        drop(tx);
        let swaps = back.take_swaps();
        assert_eq!(swaps.len(), 1);
        assert_eq!(swaps[0].1[0].top, u32::MAX);
        assert!(!back.stale_files.contains(&IVec2::ZERO) && back.swaps.is_none());
        // Written beside and renamed: no file left over.
        assert!(
            std::fs::read_dir(dir.join("lod"))
                .unwrap()
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().ends_with(".tmp"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
