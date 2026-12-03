//! Deterministic generation snapshots. Reads never depend on loaded or edited world cubes.
use crate::content::{Content, DimensionDef};
use crate::features::{Cells, Start};
use crate::world::cube::VOLUME;
use crate::world::local_index;
use glam::IVec3;
use rustc_hash::FxHashMap;
use std::sync::{Arc, Mutex};
use weft_abi as abi;

thread_local! {
    static COLUMNS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static ACTIVE: std::cell::RefCell<Vec<(u32, u64, u32, bool)>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub fn during<T>(snapshot: Snapshot<'_>, run: impl FnOnce() -> T) -> T {
    struct Pop;
    impl Drop for Pop {
        fn drop(&mut self) {
            ACTIVE.with_borrow_mut(|v| {
                v.pop();
            });
        }
    }
    ACTIVE.with_borrow_mut(|v| v.push((snapshot.dim, snapshot.seed, snapshot.before, snapshot.terrain_only)));
    let _pop = Pop;
    run()
}

/// chiacraft: whether this thread is generating (inside `during`): a feature's column lookups
/// round its cube (`Terrain::column`) then fill the cube column's cache.
pub fn generating() -> bool {
    ACTIVE.with_borrow(|v| !v.is_empty())
}

pub fn during_column<T>(run: impl FnOnce() -> T) -> T {
    struct Pop;
    impl Drop for Pop {
        fn drop(&mut self) {
            COLUMNS.with(|n| n.set(n.get() - 1));
        }
    }
    COLUMNS.with(|n| n.set(n.get() + 1));
    let _pop = Pop;
    run()
}

pub fn can_read(source: &abi::GenSource) -> bool {
    if COLUMNS.with(|n| n.get() != 0) {
        return false;
    }
    ACTIVE.with_borrow(|v| {
        v.iter()
            .all(|&(dim, seed, before, terrain)| dim != source.dim || seed != source.seed || (!terrain && source.before <= before))
    })
}

pub fn validate(c: &Content, dim: u32, blocks: &mut [u32], what: &'static str) {
    let max = c.states.len() as u32;
    let top = blocks.iter().copied().max().unwrap_or(0);
    if top >= max {
        for b in blocks.iter_mut().filter(|b| **b >= max) {
            *b = 0;
        }
        crate::host::misuse(what, || format!("{} wrote state {top}, which does not exist (air instead)", c.dims[dim as usize].name));
    }
}

type Key = (u64, u32, bool, IVec3);
#[derive(Default)]
pub struct Snapshots(Mutex<FxHashMap<Key, Arc<Vec<u32>>>>);

/// chiacraft (finish pool S2): `core:snapshot_point`, read once.
fn snapshot_point() -> u8 {
    static LEVEL: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *LEVEL.get_or_init(|| crate::config::by_name("core:snapshot_point").map_or(0, |id| crate::config::get(id).clamp(0.0, 2.0) as u8))
}

/// chiacraft (finish pool S5b): `core:tree_point` (off by default), read once.
pub fn tree_point_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::by_name("core:tree_point").is_some_and(|id| crate::config::get(id) != 0.0))
}

/// chiacraft (terrain-check-ci): `core:touches_narrow`, read each time (a test may set it).
fn touches_narrow() -> bool {
    static ID: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    ID.get_or_init(|| crate::config::try_by_name("core:touches_narrow"))
        .is_some_and(|id| crate::config::get(id) != 0.0)
}

#[derive(Clone, Copy)]
pub struct Snapshot<'a> {
    pub c: &'a Content,
    pub dim: u32,
    pub seed: u64,
    pub before: u32,
    pub terrain_only: bool,
}

impl<'a> Snapshot<'a> {
    pub fn new(c: &'a Content, dim: u32, seed: u64, before: u32) -> Self {
        Self { c, dim, seed, before, terrain_only: false }
    }
    pub fn def(&self) -> &'a DimensionDef {
        &self.c.dims[self.dim as usize]
    }
    pub fn source(&self, ctx: *const ReadCtx<'_>) -> abi::GenSource {
        abi::GenSource { dim: self.dim, seed: self.seed, before: self.before, ctx: ctx.cast() }
    }
    pub fn read(&self, p: IVec3) -> u32 {
        let def = self.def();
        let cube = p.div_euclid(IVec3::splat(16));
        if cube.y < def.min_cube_y || cube.y > def.max_cube_y {
            return 0;
        }
        if def.builtin.is_none() && (self.terrain_only || def.generator.is_none()) && !def.features.iter().any(|f| f.stage < self.before) {
            return def
                .terrain
                .as_ref()
                .map_or(0, |t| t.read(self.seed, p.x, p.y, p.z));
        }
        // chiacraft (finish pool S2): a cube already kept is cheaper than the terrain's point. S3
        // (level 2): the point first, before the cache: with points the cubes they stand for are
        // hardly ever kept (nc68: 194 hits in 3.9M reads), so looking first cost a lock a read.
        match snapshot_point() {
            0 => {}
            1 => {
                if let Some(v) = self.cached((self.seed, self.before, self.terrain_only, cube)) {
                    return v[local_index(p.rem_euclid(IVec3::splat(16)))];
                }
                if let Some(s) = self.read_unveined(p, false) {
                    return s;
                }
            }
            _ => {
                if let Some(s) = self.read_unveined(p, true) {
                    return s;
                }
            }
        }
        self.cube(cube)[local_index(p.rem_euclid(IVec3::splat(16)))]
    }
    /// chiacraft (finish pool S2, `core:snapshot_point`): the block at `p` from the terrain alone,
    /// one column and one cave sample, where the snapshot is the terrain with only the dimension's
    /// leading buried veins on it (`features::buried`) and the terrain's block there is none they
    /// replace: they never put or replace air or a liquid, and a block none of them takes stays as it
    /// is, so the snapshot's block is the terrain's. S3 (`starts`, level 2): where only grid features come between
    /// those veins and the snapshot's stage, their starts whose box holds `p` (from every grid cell
    /// within the feature's reach, whichever column it is in) are then written onto that one block in the dimension's order, as `place_range` writes them onto the
    /// cube; one putting a placement part there falls back. Exact by construction. `None`: the
    /// whole cube. With `core:terrain_check` on, the cube's is read too and a difference logged (the
    /// cube's kept).
    fn read_unveined(&self, p: IVec3, starts: bool) -> Option<u32> {
        use std::sync::atomic::Ordering::Relaxed;
        if self.terrain_only {
            return None;
        }
        let def = self.def();
        let t = def.terrain.as_ref()?;
        if def.builtin.is_some() || def.generator.is_some() {
            return None;
        }
        let b = crate::features::buried(self.c, self.dim);
        let n = def
            .features
            .iter()
            .take_while(|f| f.stage < self.before)
            .count();
        if n > b.n
            && (!starts
                || def.features[b.n..n]
                    .iter()
                    .any(|f| !matches!(f.spread, crate::features::Spread::Grid { .. })))
        {
            return None;
        }
        let asked = std::time::Instant::now();
        let mut s = t.read_point(self.seed, p.x, p.y, p.z);
        if b.takes.get(s as usize).copied().unwrap_or(true) {
            SNAPSHOT_CUBES[7].fetch_add(1, Relaxed);
            SNAPSHOT_CUBES[8].fetch_add(asked.elapsed().as_nanos() as u64, Relaxed);
            return None;
        }
        if n > b.n {
            // As `grid_starts` for the cube's column, narrowed to `p`: a start whose box holds `p`
            // began within its feature's reach of it, in whichever column. The same order, and
            // `write_start` skips a start whose box misses `p`. Only features before this stage, so
            // working a start out never asks for one being worked out.
            let mut point = ExactPoint { pos: p, state: s, part: false };
            for fi in b.n..n {
                let f = &def.features[fi];
                let Some(spacing) = f.grid() else { continue };
                let r = f.reach[0];
                for cz in (p.z - r).div_euclid(spacing)..=(p.z + r).div_euclid(spacing) {
                    for cx in (p.x - r).div_euclid(spacing)..=(p.x + r).div_euclid(spacing) {
                        if let Some(start) = crate::features::start_at(self.c, def, self.dim, self.seed, fi, (cx, cz)) {
                            crate::features::write_start(self.c, def, self.seed, &start, &mut point);
                        }
                    }
                }
            }
            if point.part {
                SNAPSHOT_CUBES[10].fetch_add(1, Relaxed);
                SNAPSHOT_CUBES[8].fetch_add(asked.elapsed().as_nanos() as u64, Relaxed);
                return None;
            }
            SNAPSHOT_CUBES[9].fetch_add(1, Relaxed);
            // How many a start changed: the exactness run's proof it read forests.
            if point.state != s {
                SNAPSHOT_CUBES[11].fetch_add(1, Relaxed);
            }
            s = point.state;
        }
        SNAPSHOT_CUBES[8].fetch_add(asked.elapsed().as_nanos() as u64, Relaxed);
        SNAPSHOT_CUBES[6].fetch_add(1, Relaxed);
        SNAPSHOT_STAGES[stage_bucket(self.before)][5].fetch_add(1, Relaxed);
        if crate::server::terrain::check_on() {
            static DIFFER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let old = self.cube(p.div_euclid(IVec3::splat(16)))[local_index(p.rem_euclid(IVec3::splat(16)))];
            if old != s {
                let n = DIFFER.fetch_add(1, Relaxed) + 1;
                if n <= 20 || n.is_multiple_of(1000) {
                    log::warn!(
                        "terrain check: snapshot point {p} of {} before stage {}: the terrain's {s}, the cube's {old} ({n} so far)",
                        def.name,
                        self.before
                    );
                }
                return Some(old);
            }
        }
        Some(s)
    }
    /// chiacraft (finish pool S5b, `core:tree_point`): whether no feature after the trees
    /// (`stage::DECORATION` and later) may write into `cube`, each asked by what it said
    /// (`features::Touches`): then a block of this snapshot of every feature is the one before
    /// decoration (`tree_point`). One saying nothing touches every cube. Counted (`TREE_POINTS`).
    pub(crate) fn spares_trees(&self, cube: IVec3) -> bool {
        use crate::features::Touches;
        use std::sync::atomic::Ordering::Relaxed;
        let asked = std::time::Instant::now();
        let def = self.def();
        let mut columns: Option<Option<Arc<[abi::TerrainColumn; 256]>>> = None;
        let mut by = None;
        for (fi, f) in def
            .features
            .iter()
            .enumerate()
            .skip_while(|(_, f)| f.stage < abi::stage::DECORATION)
        {
            let touches = match f.touches {
                Touches::Never => false,
                Touches::Unknown => {
                    TREE_POINTS[2].fetch_add(1, Relaxed);
                    true
                }
                Touches::Asked(owner, cb) => {
                    let cols = columns.get_or_insert_with(|| match &def.terrain {
                        Some(t) => Some(Arc::new(t.columns(self.seed, cube.x, cube.z).cols)),
                        None => def.columns(self.seed, cube.x, cube.z),
                    });
                    let o = cube * 16;
                    let mut args = abi::TouchesArgs {
                        seed: self.seed,
                        dim: self.dim,
                        origin: o.to_array().into(),
                        columns: cols.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
                        touches: 1,
                    };
                    crate::host::invoke(owner, cb, &mut args);
                    // `core:touches_narrow`: a too-narrow answer on purpose, for the check's own test.
                    let touches = args.touches != 0 && !touches_narrow();
                    if touches {
                        TREE_POINTS[3].fetch_add(1, Relaxed);
                    }
                    touches
                }
            };
            if touches {
                by = Some(fi);
                break;
            }
        }
        TREE_POINTS[0].fetch_add(1, Relaxed);
        TREE_POINTS[8].fetch_add(asked.elapsed().as_nanos() as u64, Relaxed);
        match by {
            None => {
                TREE_POINTS[1].fetch_add(1, Relaxed);
                true
            }
            Some(fi) => {
                *TOUCHED_BY
                    .lock()
                    .unwrap()
                    .entry((self.dim, fi))
                    .or_default() += 1;
                false
            }
        }
    }
    /// chiacraft (finish pool S5b): the block at `p` of this snapshot of every feature (`before`
    /// past the last stage), in a cube no later feature touches but those that spare trees
    /// (`spares_trees`): the one before decoration, read as a point (S3, `read_unveined`: the
    /// terrain, the buried veins, the grid starts within reach), where it stands over its column's
    /// ground and is neither air nor a liquid, which such a feature never writes into there.
    /// `None`: the whole cube. With `core:terrain_check` on, the cube of
    /// every feature is read too, and a difference logged with the feature that wrote the block
    /// (a `touches` too narrow, or one that should not say `spares_trees`).
    pub(crate) fn tree_point(&self, p: IVec3) -> Option<u32> {
        use std::sync::atomic::Ordering::Relaxed;
        let asked = std::time::Instant::now();
        TREE_POINTS[4].fetch_add(1, Relaxed);
        let over = self
            .def()
            .column(self.seed, p.x, p.z)
            .is_some_and(|c| p.y > c.height);
        let point = over
            .then(|| Snapshot { before: abi::stage::DECORATION, ..*self }.read_unveined(p, true))
            .flatten()
            .filter(|&s| {
                s != crate::content::AIR
                    && self
                        .c
                        .states
                        .get(s as usize)
                        .is_some_and(|i| i.liquid.is_none())
            });
        let Some(s) = point else {
            TREE_POINTS[6].fetch_add(1, Relaxed);
            return None;
        };
        TREE_POINTS[5].fetch_add(1, Relaxed);
        TREE_POINTS[7].fetch_add(asked.elapsed().as_nanos() as u64, Relaxed);
        if crate::server::terrain::check_on() {
            TREE_POINTS_CHECKED.fetch_add(1, Relaxed);
            let cube = p.div_euclid(IVec3::splat(16));
            let old = self.cube(cube)[local_index(p.rem_euclid(IVec3::splat(16)))];
            if old != s {
                let n = TREE_POINTS[9].fetch_add(1, Relaxed) + 1;
                if n <= 50 || n.is_multiple_of(1000) {
                    log::warn!(
                        "terrain check: tree point {p} of {}: before decoration {s}, the cube's {old}, written by {} ({n} so far)",
                        self.def().name,
                        self.writer(p)
                    );
                }
                return Some(old);
            }
        }
        Some(s)
    }
    /// chiacraft (finish pool S5b, for `tree_point`'s check): which feature after the trees changed
    /// the block at `p`: the cube made before decoration, then each later feature placed alone.
    fn writer(&self, p: IVec3) -> String {
        let def = self.def();
        let cube = p.div_euclid(IVec3::splat(16));
        let i = local_index(p.rem_euclid(IVec3::splat(16)));
        let mut b = base(self.c, self.dim, self.seed, cube);
        run_generator(self.c, self.dim, self.seed, cube, &mut b.blocks, &mut b.biomes, b.columns.as_deref());
        let columns = b.columns.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
        crate::features::place_before(self.c, self.dim, self.seed, cube, &mut b.blocks, &mut b.biomes, columns, abi::stage::DECORATION);
        let n = def
            .features
            .iter()
            .take_while(|f| f.stage < abi::stage::DECORATION)
            .count();
        for fi in n..def.features.len() {
            let was = b.blocks[i];
            crate::features::place_range(
                self.c,
                self.dim,
                self.seed,
                cube,
                &mut b.blocks,
                &mut b.biomes,
                columns,
                u32::MAX,
                fi..fi + 1,
                None,
            );
            if b.blocks[i] != was {
                let f = &def.features[fi];
                return format!("{} ({}; {was} -> {})", f.name, f.touches.said(), b.blocks[i]);
            }
        }
        "no later feature (the point read differs)".to_string()
    }
    pub fn surface_block(&self, x: i32, z: i32) -> u32 {
        self.def()
            .column(self.seed, x, z)
            .filter(|c| c.height != i32::MIN)
            .map_or(0, |c| self.read(IVec3::new(x, c.height, z)))
    }
    pub(crate) fn cube(&self, pos: IVec3) -> Arc<Vec<u32>> {
        self.cube_made(pos).0
    }
    /// `cube`, and whether it was made for this read (not kept).
    pub(crate) fn cube_made(&self, pos: IVec3) -> (Arc<Vec<u32>>, bool) {
        use std::sync::atomic::Ordering::Relaxed;
        let key = (self.seed, self.before, self.terrain_only, pos);
        if let Some(v) = self.cached(key) {
            return (v, false);
        }
        let made = Arc::new(self.make(key));
        let mut cache = self.def().snapshots.0.lock().unwrap();
        if cache.len() >= 128 {
            SNAPSHOT_CUBES[4].fetch_add(1, Relaxed);
            cache.clear();
        }
        (cache.entry(key).or_insert_with(|| made.clone()).clone(), true)
    }
    /// Snapshot cube `key` if it is kept. chiacraft (finish pool F0b): counts its reads, the time
    /// waiting for the lock, its hits and their time, by the stage it is before (`stage_bucket`).
    fn cached(&self, key: Key) -> Option<Arc<Vec<u32>>> {
        use std::sync::atomic::Ordering::Relaxed;
        let asked = std::time::Instant::now();
        let held = self.def().snapshots.0.lock().unwrap();
        SNAPSHOT_CUBES[0].fetch_add(1, Relaxed);
        SNAPSHOT_CUBES[1].fetch_add(asked.elapsed().as_nanos() as u64, Relaxed);
        let v = held.get(&key).cloned();
        drop(held);
        let b = &SNAPSHOT_STAGES[stage_bucket(key.1)];
        b[0].fetch_add(1, Relaxed);
        if v.is_some() {
            b[1].fetch_add(1, Relaxed);
            b[2].fetch_add(asked.elapsed().as_nanos() as u64, Relaxed);
        }
        v
    }
    /// Snapshot cube `key` worked out: the base, the generator and the features before its stage.
    fn make(&self, key: Key) -> Vec<u32> {
        use std::sync::atomic::Ordering::Relaxed;
        let pos = key.3;
        let making = std::time::Instant::now();
        let outer = MAKING_INNER.replace(0);
        // Compute outside the lock: earlier phases can be queried recursively.
        let mut base = base(self.c, self.dim, self.seed, pos);
        if !self.terrain_only {
            run_generator(self.c, self.dim, self.seed, pos, &mut base.blocks, &mut base.biomes, base.columns.as_deref());
            validate(self.c, self.dim, &mut base.blocks, "generator");
            let columns = base
                .columns
                .as_ref()
                .map_or(std::ptr::null(), |v| v.as_ptr());
            crate::features::place_before(self.c, self.dim, self.seed, pos, &mut base.blocks, &mut base.biomes, columns, self.before);
            validate(self.c, self.dim, &mut base.blocks, "feature");
        }
        let took = making.elapsed().as_nanos() as u64;
        SNAPSHOT_CUBES[2].fetch_add(1, Relaxed);
        SNAPSHOT_CUBES[3].fetch_add(took, Relaxed);
        // Its own time, without the snapshot cubes it made inside (an earlier stage's).
        let b = &SNAPSHOT_STAGES[stage_bucket(key.1)];
        b[3].fetch_add(1, Relaxed);
        b[4].fetch_add(took.saturating_sub(MAKING_INNER.get()), Relaxed);
        MAKING_INNER.set(outer + took);
        // chiacraft (finish pool F0b): misses of a cube made before in the run, what a bigger
        // cache could save at best (keys kept up to 4M, then forgotten).
        static MADE: std::sync::LazyLock<Mutex<rustc_hash::FxHashSet<Key>>> = std::sync::LazyLock::new(Default::default);
        let mut made = MADE.lock().unwrap();
        if made.len() >= 4 << 20 {
            made.clear();
        }
        if !made.insert(key) {
            SNAPSHOT_CUBES[5].fetch_add(1, Relaxed);
        }
        base.blocks
    }
}

/// chiacraft (finish pool F0b, 12-02): the snapshot cubes' cache over the run (`Snapshot::cube`): reads,
/// nanoseconds waiting for its lock, misses, nanoseconds making them (a miss's own reads of earlier
/// stages count again inside it), times it was cleared full,
/// misses of a cube made before, reads answered from the terrain alone (`core:snapshot_point`) and
/// those it could not (a block the veins take), nanoseconds reading those points.
pub static SNAPSHOT_CUBES: [std::sync::atomic::AtomicU64; 12] = [const { std::sync::atomic::AtomicU64::new(0) }; 12];

/// chiacraft (finish pool S3): one block of a snapshot with grid starts written onto it
/// (`Snapshot::read_unveined`). A placement part there (a block of several residents, which a cube
/// keeps in its layouts) is noted instead, and the whole cube read.
struct ExactPoint {
    pos: IVec3,
    state: u32,
    part: bool,
}
impl Cells for ExactPoint {
    fn bounds(&self) -> (IVec3, IVec3) {
        (self.pos, self.pos)
    }
    fn get(&self, p: IVec3) -> Option<u32> {
        (p == self.pos).then_some(self.state)
    }
    fn set(&mut self, p: IVec3, state: u32) {
        if p == self.pos {
            self.state = state;
        }
    }
    fn add_part(&mut self, p: IVec3, _part: crate::world::placement::Part) {
        if p == self.pos {
            self.part = true;
        }
    }
}

/// chiacraft (finish pool F0b): per stage a snapshot is before (`stage_bucket`: 0 to 13 that stage, 14 a
/// later one, 15 all of them, `u32::MAX`, the far tiles' and placing's), its reads, hits, the hits'
/// nanoseconds, misses made, their own nanoseconds (without what they made inside), and reads answered
/// by a point instead (`core:snapshot_point`).
pub static SNAPSHOT_STAGES: [[std::sync::atomic::AtomicU64; 6]; 16] = [const { [const { std::sync::atomic::AtomicU64::new(0) }; 6] }; 16];

thread_local! {
    /// The nanoseconds snapshot cubes made inside the one being made on this thread took.
    static MAKING_INNER: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn stage_bucket(before: u32) -> usize {
    match before {
        u32::MAX => 15,
        b if b < 14 => b as usize,
        _ => 14,
    }
}

/// `SNAPSHOT_STAGES` as a log line: the stages with any reads.
pub fn snapshot_stages_line() -> String {
    use std::sync::atomic::Ordering::Relaxed;
    (0..16)
        .filter_map(|i| {
            let [reads, hits, hit_ns, made, own_ns, points] = SNAPSHOT_STAGES[i].each_ref().map(|a| a.load(Relaxed));
            let name = match i {
                15 => "all".to_string(),
                14 => "later".to_string(),
                i => i.to_string(),
            };
            (reads + points > 0).then(|| {
                format!(
                    "before {name}: {points} points, {reads} reads, {hits} hits ({:.2} us each), {made} made, {:.1} s of their own ({:.0} us each)",
                    hit_ns as f64 / hits.max(1) as f64 / 1e3,
                    own_ns as f64 / 1e9,
                    own_ns as f64 / made.max(1) as f64 / 1e3
                )
            })
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// chiacraft (finish pool S5b, `core:tree_point`): cubes asked whether a later feature touches
/// them, spared, touched by a feature saying nothing, touched by one asked; tree blocks read as a
/// point, answered, fallen back to the cube; nanoseconds of the points, of the asking; differences
/// found by `core:terrain_check`.
pub static TREE_POINTS: [std::sync::atomic::AtomicU64; 10] = [const { std::sync::atomic::AtomicU64::new(0) }; 10];
/// The first feature touching each cube asked (dimension, feature index), for the log.
static TOUCHED_BY: std::sync::LazyLock<Mutex<FxHashMap<(u32, usize), u64>>> = std::sync::LazyLock::new(Default::default);

/// `TREE_POINTS` as a log line.
pub fn tree_points_line(c: &Content) -> String {
    use std::sync::atomic::Ordering::Relaxed;
    let d = TREE_POINTS.each_ref().map(|a| a.load(Relaxed));
    let mut by: Vec<_> = TOUCHED_BY
        .lock()
        .unwrap()
        .iter()
        .map(|(&k, &n)| (n, k))
        .collect();
    by.sort_unstable_by(|a, b| b.cmp(a));
    let top: Vec<String> = by
        .iter()
        .take(8)
        .map(|&(n, (dim, fi))| {
            format!(
                "{} {n}",
                c.dims
                    .get(dim as usize)
                    .and_then(|d| d.features.get(fi))
                    .map_or("?", |f| f.name.as_str())
            )
        })
        .collect();
    format!(
        "cubes asked {} ({:.1} us each): {} spared, {} touched by a feature saying nothing, {} by one asked (first: {}); tree blocks {}: {} read as a point ({:.1} us each), {} from the cube; {} differed (check)",
        d[0],
        d[8] as f64 / d[0].max(1) as f64 / 1e3,
        d[1],
        d[2],
        d[3],
        if top.is_empty() { "none".to_string() } else { top.join(", ") },
        d[4],
        d[5],
        d[7] as f64 / d[5].max(1) as f64 / 1e3,
        d[6],
        d[9]
    )
}

/// chiacraft (terrain-check-ci): tree blocks read as a point so far, and of them those
/// `core:terrain_check` found differing from the cube (`ClientState::tree_points`).
pub fn tree_points_read() -> (u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    (TREE_POINTS[5].load(Relaxed), TREE_POINTS[9].load(Relaxed))
}

/// chiacraft (terrain-check-ci): tree blocks read as a point while `core:terrain_check` was on,
/// each compared with the cube (a test turns the check on for a while: `tree_points_exit_report`).
static TREE_POINTS_CHECKED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// chiacraft (terrain-check-ci): at exit, if `core:terrain_check` compared any distant tree block
/// read as a point with the cube in this run, how many differed: for a mod's author, whose
/// feature's `touches` answers no where it writes (the "terrain check: tree point" lines name
/// it), without reading the whole log.
pub fn tree_points_exit_report() {
    use std::sync::atomic::Ordering::Relaxed;
    let checked = TREE_POINTS_CHECKED.load(Relaxed);
    if checked == 0 {
        return;
    }
    let differed = TREE_POINTS[9].load(Relaxed);
    if differed > 0 {
        log::warn!(
            "terrain check: {differed} of {checked} distant tree blocks read as a point differed from the cube: a feature after the trees writes where its touches() answers no, or says spares_trees wrongly (the \"terrain check: tree point\" lines name it)"
        );
    } else {
        log::info!("terrain check: {checked} distant tree blocks read as a point, none differed from the cube");
    }
}

/// chiacraft (finish pool D0, counters only): the one-block far tiles' snapshot cubes of every
/// feature (`client::lod::detail::Detail`): asked for trees (`structures`) and plants (`plant`),
/// how many of each were made for it and their nanoseconds; then of the cubes made, how many the
/// server later finished (`server::dim::finish_split`), and after how long, by bucket (under 1 s,
/// 1-5, 5-15, 15-60, over 60 s).
pub static DETAIL_CUBES: [std::sync::atomic::AtomicU64; 13] = [const { std::sync::atomic::AtomicU64::new(0) }; 13];
static DETAIL_MADE: std::sync::LazyLock<Mutex<FxHashMap<(u32, IVec3), std::time::Instant>>> =
    std::sync::LazyLock::new(|| Mutex::new(FxHashMap::default()));

/// A far tile asked for snapshot cube `pos` of dimension `dim` (`plant`: for its plants, else its
/// trees); `made`: made for it, in `ns`.
pub fn detail_cube(dim: u32, pos: IVec3, plant: bool, made: bool, ns: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    let k = if plant { 3 } else { 0 };
    DETAIL_CUBES[k].fetch_add(1, Relaxed);
    if made {
        DETAIL_CUBES[k + 1].fetch_add(1, Relaxed);
        DETAIL_CUBES[k + 2].fetch_add(ns, Relaxed);
        DETAIL_MADE
            .lock()
            .unwrap()
            .entry((dim, pos))
            .or_insert_with(std::time::Instant::now);
    }
}

/// The server finished cube `pos` of dimension `dim`: counted if a far tile made it first.
pub fn detail_finished(dim: u32, pos: IVec3) {
    use std::sync::atomic::Ordering::Relaxed;
    let Some(at) = DETAIL_MADE.lock().unwrap().remove(&(dim, pos)) else { return };
    let ms = at.elapsed().as_millis() as u64;
    DETAIL_CUBES[6].fetch_add(1, Relaxed);
    DETAIL_CUBES[7].fetch_add(ms, Relaxed);
    let bucket = match ms {
        0..1000 => 8,
        1000..5000 => 9,
        5000..15000 => 10,
        15000..60000 => 11,
        _ => 12,
    };
    DETAIL_CUBES[bucket].fetch_add(1, Relaxed);
}

/// `DETAIL_CUBES` as a log line.
pub fn detail_cubes_line() -> String {
    use std::sync::atomic::Ordering::Relaxed;
    let d = DETAIL_CUBES.each_ref().map(|a| a.load(Relaxed));
    let waiting = DETAIL_MADE.lock().unwrap().len();
    format!(
        "trees asked {} made {} ({:.1} s, {:.0} us each); plants asked {} made {} ({:.1} s, {:.0} us each); the server finished {} of them later ({:.1} s after on average; under 1 s {}, 1-5 s {}, 5-15 s {}, 15-60 s {}, over 60 s {}), {waiting} not (yet)",
        d[0],
        d[1],
        d[2] as f64 / 1e9,
        d[2] as f64 / d[1].max(1) as f64 / 1e3,
        d[3],
        d[4],
        d[5] as f64 / 1e9,
        d[5] as f64 / d[4].max(1) as f64 / 1e3,
        d[6],
        d[7] as f64 / d[6].max(1) as f64 / 1e3,
        d[8],
        d[9],
        d[10],
        d[11],
        d[12]
    )
}

/// `SNAPSHOT_CUBES` as a log line.
pub fn snapshot_cubes_line() -> String {
    use std::sync::atomic::Ordering::Relaxed;
    let [reads, wait, misses, make, clears, again, points, taken, point_ns, started, parts, changed] =
        SNAPSHOT_CUBES.each_ref().map(|a| a.load(Relaxed));
    format!(
        "{reads} reads, waited {:.1} s on the lock ({:.1} us a read), {misses} missed ({:.1} %), {:.1} s making them ({:.0} us each), cleared {clears} times, {again} made again; {points} points from the terrain ({:.1} us each), {taken} on a block veins take, {started} with grid starts written ({changed} changed by one), {parts} on a placement part",
        wait as f64 / 1e9,
        wait as f64 / reads.max(1) as f64 / 1e3,
        misses as f64 * 100.0 / reads.max(1) as f64,
        make as f64 / 1e9,
        make as f64 / misses.max(1) as f64 / 1e3,
        point_ns as f64 / (points + taken + parts).max(1) as f64 / 1e3
    )
}

pub struct Base {
    pub blocks: Vec<u32>,
    pub biomes: [u16; 256],
    pub columns: Option<Arc<[abi::TerrainColumn; 256]>>,
}

pub fn base(c: &Content, dim: u32, seed: u64, pos: IVec3) -> Base {
    let def = &c.dims[dim as usize];
    let mut out = Base { blocks: vec![0; VOLUME], biomes: [0; 256], columns: None };
    if pos.y < def.min_cube_y || pos.y > def.max_cube_y {
        return out;
    }
    if let Some(f) = def.builtin {
        f(c, pos, &mut out.blocks);
    } else if let Some(t) = &def.terrain {
        out.columns = Some(Arc::new(
            t.generate(seed, pos.to_array(), &mut out.blocks, &mut out.biomes)
                .cols,
        ));
    } else {
        out.columns = def.columns(seed, pos.x, pos.z);
    }
    out
}

pub fn run_generator(
    c: &Content,
    dim: u32,
    seed: u64,
    pos: IVec3,
    blocks: &mut [u32],
    biomes: &mut [u16; 256],
    columns: Option<&[abi::TerrainColumn; 256]>,
) {
    let def = &c.dims[dim as usize];
    if def.builtin.is_some() {
        return;
    }
    if let Some((owner, cb)) = def.generator {
        let mut snapshot = Snapshot::new(c, dim, seed, 0);
        snapshot.terrain_only = true;
        let ctx = ReadCtx { snapshot, local: Some((pos, blocks.as_ptr())), plan: None, touched: std::ptr::null() };
        let mut args = abi::GenArgs {
            source: snapshot.source(&ctx),
            written: std::ptr::null_mut(),
            biomes_written: std::ptr::null_mut(),
            seed,
            dim,
            cube: pos.to_array().into(),
            blocks: blocks.as_mut_ptr(),
            biomes: biomes.as_mut_ptr(),
            columns: columns.map_or(std::ptr::null(), |v| v.as_ptr()),
        };
        during(snapshot, || crate::host::invoke(owner, cb, &mut args));
    }
}

/// Borrowed only while the engine invokes a callback. Raw pointers reflect its latest writes.
pub struct ReadCtx<'a> {
    pub snapshot: Snapshot<'a>,
    pub local: Option<(IVec3, *const u32)>,
    pub plan: Option<*const Start>,
    /// chiacraft (G1, two-phase finishing): when not null, a bit per cell of the `local` cube
    /// (`local_index`, 64 words) set for every cell of it read.
    pub touched: *const std::cell::Cell<u64>,
}
impl ReadCtx<'_> {
    pub fn surface_block(&self, x: i32, z: i32) -> u32 {
        self.snapshot
            .def()
            .column(self.snapshot.seed, x, z)
            .filter(|c| c.height != i32::MIN)
            .map_or(0, |c| self.read(IVec3::new(x, c.height, z)))
    }
    pub fn read(&self, p: IVec3) -> u32 {
        let cube_y = p.y.div_euclid(16);
        let def = self.snapshot.def();
        if cube_y < def.min_cube_y || cube_y > def.max_cube_y {
            return 0;
        }
        if let Some((cube, blocks)) = self.local {
            let local = p - cube * 16;
            if local.cmpge(IVec3::ZERO).all() && local.cmplt(IVec3::splat(16)).all() {
                let i = local_index(local);
                if !self.touched.is_null() {
                    let w = unsafe { &*self.touched.add(i / 64) };
                    w.set(w.get() | 1 << (i % 64));
                }
                return unsafe { *blocks.add(i) };
            }
        }
        let mut point = Point { pos: p, state: self.snapshot.read(p) };
        if let Some(plan) = self.plan {
            crate::features::write_start(self.snapshot.c, self.snapshot.def(), self.snapshot.seed, unsafe { &*plan }, &mut point);
        }
        point.state
    }
}
struct Point {
    pos: IVec3,
    state: u32,
}
impl Cells for Point {
    fn bounds(&self) -> (IVec3, IVec3) {
        (self.pos, self.pos)
    }
    fn get(&self, p: IVec3) -> Option<u32> {
        (p == self.pos).then_some(self.state)
    }
    fn add_part(&mut self, p: IVec3, part: crate::world::placement::Part) {
        if self.state == crate::content::AIR {
            self.set(p, part.state);
        }
    }
    fn set(&mut self, p: IVec3, state: u32) {
        if p == self.pos {
            self.state = state;
        }
    }
}
