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
/// The snapshot cubes kept: up to 128, all dropped when full (as before), or with
/// `core:snapshot_cache` above 0 in its 16 shards (`Kept`, finish pool S1).
#[derive(Default)]
pub struct Snapshots(Mutex<FxHashMap<Key, Arc<Vec<u32>>>>, [Mutex<Kept>; 16]);

/// chiacraft (finish pool S1, 12-02): one shard of the snapshot cubes, by cube column: up to
/// `core:snapshot_cache` cubes made or asked for lately, then those before them; a full shard's
/// lately become its before, the older ones dropped. The same cubes, made again less often.
#[derive(Default)]
pub struct Kept {
    lately: FxHashMap<Key, Arc<Vec<u32>>>,
    before: FxHashMap<Key, Arc<Vec<u32>>>,
}

/// chiacraft (finish pool S2): `core:snapshot_point`, read once.
fn snapshot_point() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::by_name("core:snapshot_point").is_some_and(|id| crate::config::get(id) != 0.0))
}

/// `core:snapshot_cache`: cubes a shard keeps lately (0: the 128 shared, as before). Read once.
fn snapshot_cache() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| crate::config::by_name("core:snapshot_cache").map_or(0, |id| crate::config::get(id).max(0.0) as usize))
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
        if let Some(s) = self.read_unveined(p) {
            return s;
        }
        self.cube(cube)[local_index(p.rem_euclid(IVec3::splat(16)))]
    }
    /// chiacraft (finish pool S2, `core:snapshot_point`): the block at `p` from the terrain alone,
    /// one column and one cave sample, where the snapshot is the terrain with only the dimension's
    /// leading buried veins on it (`features::buried`) and the terrain's block there is none they
    /// replace: they never put or replace air or a liquid, and a block none of them takes stays as it
    /// is, so the snapshot's block is the terrain's. Exact by construction. `None`: the whole cube.
    /// With `core:terrain_check` on, the cube's is read too and a difference logged (the cube's kept).
    fn read_unveined(&self, p: IVec3) -> Option<u32> {
        use std::sync::atomic::Ordering::Relaxed;
        if !snapshot_point() || self.terrain_only {
            return None;
        }
        let def = self.def();
        let t = def.terrain.as_ref()?;
        if def.builtin.is_some() || def.generator.is_some() {
            return None;
        }
        let b = crate::features::buried(self.c, self.dim);
        if def
            .features
            .iter()
            .take_while(|f| f.stage < self.before)
            .count()
            > b.n
        {
            return None;
        }
        let s = t.read(self.seed, p.x, p.y, p.z);
        if b.takes.get(s as usize).copied().unwrap_or(true) {
            SNAPSHOT_CUBES[7].fetch_add(1, Relaxed);
            return None;
        }
        SNAPSHOT_CUBES[6].fetch_add(1, Relaxed);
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
    pub fn surface_block(&self, x: i32, z: i32) -> u32 {
        self.def()
            .column(self.seed, x, z)
            .filter(|c| c.height != i32::MIN)
            .map_or(0, |c| self.read(IVec3::new(x, c.height, z)))
    }
    pub(crate) fn cube(&self, pos: IVec3) -> Arc<Vec<u32>> {
        use std::sync::atomic::Ordering::Relaxed;
        let key = (self.seed, self.before, self.terrain_only, pos);
        let per = snapshot_cache();
        if per > 0 {
            return self.cube_kept(key, per);
        }
        let cache = &self.def().snapshots.0;
        // chiacraft (finish pool F0b): its reads, the time waiting for the lock, misses and making them.
        let asked = std::time::Instant::now();
        let held = cache.lock().unwrap();
        SNAPSHOT_CUBES[0].fetch_add(1, Relaxed);
        SNAPSHOT_CUBES[1].fetch_add(asked.elapsed().as_nanos() as u64, Relaxed);
        if let Some(v) = held.get(&key).cloned() {
            return v;
        }
        drop(held);
        let made = Arc::new(self.make(key));
        let mut cache = cache.lock().unwrap();
        if cache.len() >= 128 {
            SNAPSHOT_CUBES[4].fetch_add(1, Relaxed);
            cache.clear();
        }
        cache.entry(key).or_insert_with(|| made.clone()).clone()
    }
    /// `cube` with `core:snapshot_cache` above 0 (finish pool S1): in its cube column's shard, kept
    /// lately up to `per` cubes, then before them.
    fn cube_kept(&self, key: Key, per: usize) -> Arc<Vec<u32>> {
        use std::sync::atomic::Ordering::Relaxed;
        let pos = key.3;
        let shard = &self.def().snapshots.1[(pos.x.wrapping_mul(31).wrapping_add(pos.z) & 15) as usize];
        let asked = std::time::Instant::now();
        let mut held = shard.lock().unwrap();
        SNAPSHOT_CUBES[0].fetch_add(1, Relaxed);
        SNAPSHOT_CUBES[1].fetch_add(asked.elapsed().as_nanos() as u64, Relaxed);
        if let Some(v) = held.lately.get(&key) {
            return v.clone();
        }
        if let Some(v) = held.before.remove(&key) {
            held.keep(key, v.clone(), per);
            return v;
        }
        drop(held);
        let made = Arc::new(self.make(key));
        let mut held = shard.lock().unwrap();
        if let Some(v) = held.lately.get(&key) {
            return v.clone();
        }
        held.keep(key, made.clone(), per);
        made
    }
    /// Snapshot cube `key` worked out: the base, the generator and the features before its stage.
    fn make(&self, key: Key) -> Vec<u32> {
        use std::sync::atomic::Ordering::Relaxed;
        let pos = key.3;
        let making = std::time::Instant::now();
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
        SNAPSHOT_CUBES[2].fetch_add(1, Relaxed);
        SNAPSHOT_CUBES[3].fetch_add(making.elapsed().as_nanos() as u64, Relaxed);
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

impl Kept {
    fn keep(&mut self, key: Key, v: Arc<Vec<u32>>, per: usize) {
        if self.lately.len() >= per {
            SNAPSHOT_CUBES[4].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.before = std::mem::take(&mut self.lately);
        }
        self.lately.insert(key, v);
    }
}

/// chiacraft (finish pool F0b, 12-02): the snapshot cubes' cache over the run (`Snapshot::cube`): reads,
/// nanoseconds waiting for its lock, misses, nanoseconds making them (a miss's own reads of earlier
/// stages count again inside it), times it was cleared full (a shard's turn with `core:snapshot_cache`),
/// misses of a cube made before, reads answered from the terrain alone (`core:snapshot_point`) and
/// those it could not (a block the veins take).
pub static SNAPSHOT_CUBES: [std::sync::atomic::AtomicU64; 8] = [const { std::sync::atomic::AtomicU64::new(0) }; 8];

/// `SNAPSHOT_CUBES` as a log line.
pub fn snapshot_cubes_line() -> String {
    use std::sync::atomic::Ordering::Relaxed;
    let [reads, wait, misses, make, clears, again, points, taken] = SNAPSHOT_CUBES.each_ref().map(|a| a.load(Relaxed));
    format!(
        "{reads} reads, waited {:.1} s on the lock ({:.1} us a read), {misses} missed ({:.1} %), {:.1} s making them ({:.0} us each), cleared {clears} times, {again} made again; {points} points from the terrain, {taken} on a block veins take",
        wait as f64 / 1e9,
        wait as f64 / reads.max(1) as f64 / 1e3,
        misses as f64 * 100.0 / reads.max(1) as f64,
        make as f64 / 1e9,
        make as f64 / misses.max(1) as f64 / 1e3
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
