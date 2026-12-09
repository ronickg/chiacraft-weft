//! Features: everything generation puts into the world after the terrain
//! (`abi::comp::feature`). Each is where × how its starts spread × its shape × how it writes,
//! and one loop places them all in order, on the server and on clients alike. Ores, trees,
//! structures, villages and grass are presets of it.
//!
//! Plans read deterministic snapshots of completed earlier stages, plus their own writes,
//! so every cube and every client agrees. A start on a grid is worked out once (`DimensionDef::starts`) and
//! each cube it reaches takes its part.

use std::sync::Arc;
use weft_abi::entry_kind as ek;

use glam::{DVec3, IVec3};
use weft_abi as abi;
use weft_noise::hash;

use crate::content::{AIR, Content, DimensionDef};
use crate::template::{GROUND, Transform, Variant};
use crate::world::local_index;
use weft_abi::ModId;

/// A feature in a dimension, frozen.
#[derive(Clone)]
pub struct FeatureDef {
    pub name: String,
    /// Index in `Content::features`.
    pub id: u32,
    pub owner: ModId,
    pub impostor: bool,
    pub surface_cover: Option<(ModId, abi::Callback)>,
    /// chiacraft (finish pool S5b): whether it may write into a cube's trees
    /// (`comp::feature::TOUCHES`, `SPARES_TREES`).
    pub touches: Touches,
    pub stage: u32,
    /// From the name, so adding one moves none of the others.
    pub salt: u64,
    pub biome: Option<Box<[u64]>>,
    pub y: [i32; 2],
    pub fit: Fit,
    pub spread: Spread,
    pub shape: Shape,
    pub write: Write,
    /// How far from its start it may put blocks: sideways, up, down.
    pub reach: [i32; 3],
    pub priority: i32,
    pub separation: i32,
    /// The ways its template may be placed (`Transform::allowed`).
    pub transforms: Vec<Transform>,
    /// Palette ids, the seed picks one per start; none: the template's defaults.
    pub palettes: Vec<u32>,
    /// chiacraft: starts on a grid thinned by where they stand (`comp::feature::THIN`), before
    /// the shape is worked out; distant terrain thins its far trees alike.
    pub thin: Option<Thin>,
    /// chiacraft (terrain-wins): starts thinned by their height as well (`comp::feature::THIN_GRADE`),
    /// and by a share the mod works out (`THIN_SHARE`).
    pub grade: Option<Grade>,
    pub thin_share: Option<(ModId, abi::Callback)>,
}

/// chiacraft (finish pool S5b): what a feature says of the trees' blocks in a cube.
#[derive(Clone, Copy)]
pub enum Touches {
    /// Nothing said: it may write anywhere.
    Unknown,
    /// `spares_trees`: over the ground, only into air or a liquid.
    Never,
    /// Asked a cube at a time.
    Asked(ModId, abi::Callback),
}

impl Touches {
    /// For the log.
    pub fn said(&self) -> &'static str {
        match self {
            Touches::Unknown => "says nothing",
            Touches::Never => "says it spares trees",
            Touches::Asked(..) => "said it does not touch the cube",
        }
    }
}

/// chiacraft: where `mask` is over 0, one start in `keep` stays (0: none), in biomes with
/// component `biomes` (all when `None`).
#[derive(Clone)]
pub struct Thin {
    pub mask: crate::server::terrain::Mask,
    pub keep: u32,
    pub biomes: Option<u32>,
}

impl Thin {
    /// Whether it takes away the start at (`x`, `z`) in `biome` with random bits `random`.
    pub fn removes(&self, c: &Content, f: &weft_noise::fixed::Fields, x: i32, z: i32, biome: u32, random: u64) -> bool {
        if self
            .biomes
            .is_some_and(|b| !c.components.has(crate::components::BIOME, biome, b))
        {
            return false;
        }
        (self.keep == 0 || random % self.keep as u64 != 0) && self.mask.value(f, x * 16, z * 16) > 0
    }

    /// Whether it applies in `biome` at all.
    pub fn applies_in(&self, c: &Content, biome: u32) -> bool {
        self.biomes
            .is_none_or(|b| c.components.has(crate::components::BIOME, biome, b))
    }
}

/// chiacraft (terrain-wins): the share of starts taken away at a column is `mask` plus `per_block`
/// (Q20 share a block) times the ground's height above `from`, 0 to 1 (Q12), drawn from the start's
/// random bits (24 up, apart from `Thin`'s `keep` and the plans' picks from 40 up).
#[derive(Clone)]
pub struct Grade {
    pub mask: crate::server::terrain::Mask,
    pub per_block: i32,
    pub from: i32,
}

impl Grade {
    /// The share (Q12, 0 to 4096) taken away at (`x`, `z`) (blocks) on ground `height` high.
    pub fn share(&self, f: &weft_noise::fixed::Fields, x: i32, z: i32, height: i32) -> i32 {
        let up = (height - self.from).clamp(-32767, 32767);
        self.mask
            .value(f, x * 16, z * 16)
            .saturating_add(self.per_block.wrapping_mul(up) >> 8)
            .clamp(0, 4096)
    }
}

/// chiacraft (terrain-wins): whether a grid start at (`x`, `z`) (blocks) on ground `height` high
/// with random bits `random` is taken away by its height thinning (`Grade`) and the mod's share
/// (`THIN_SHARE`), their shares added, 0 to 1, drawn from bits 24 up.
pub fn thinned_by_share(
    grade: Option<&Grade>,
    share: Option<(ModId, abi::Callback)>,
    f: &weft_noise::fixed::Fields,
    x: i32,
    z: i32,
    height: i32,
    random: u64,
) -> bool {
    if grade.is_none() && share.is_none() {
        return false;
    }
    (((random >> 24) & 4095) as i32) < share_taken(grade, share, f, x, z, height)
}

/// chiacraft (far-tree-cover, 12-07): what a mod's thinning hook costs (riverside_trees ~15 ms a
/// site, LOD all-in): calls and their total, every 4096 calls; each call over 5 ms counted, and the
/// first 8 of those and every 64th logged with its place.
fn share_hook_timed(took: std::time::Duration, x: i32, z: i32) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static N: AtomicU64 = AtomicU64::new(0);
    static US: AtomicU64 = AtomicU64::new(0);
    static SLOW: AtomicU64 = AtomicU64::new(0);
    let us = took.as_micros() as u64;
    let total = US.fetch_add(us, Relaxed) + us;
    if us >= 5000 {
        let slow = SLOW.fetch_add(1, Relaxed) + 1;
        if slow <= 8 || slow.is_multiple_of(64) {
            log::info!("thin share hook: {:.1} ms at {x} {z} (slow call {slow})", us as f64 / 1e3);
        }
    }
    let n = N.fetch_add(1, Relaxed) + 1;
    if n.is_multiple_of(4096) {
        log::info!(
            "thin share hook: {n} calls, {:.3} ms a call, {} over 5 ms",
            total as f64 / n as f64 / 1e3,
            SLOW.load(Relaxed)
        );
    }
}

/// chiacraft (far-tree-cover, 12-06): the share (Q12, 0 to 4096) `thinned_by_share` takes away at
/// (`x`, `z`) on ground `height` high, for the far tiles' tree cover (`lod::forest::Forest::cover`).
pub fn share_taken(
    grade: Option<&Grade>,
    share: Option<(ModId, abi::Callback)>,
    f: &weft_noise::fixed::Fields,
    x: i32,
    z: i32,
    height: i32,
) -> i32 {
    let mut s = grade.map_or(0, |g| g.share(f, x, z, height));
    if let Some((owner, cb)) = share {
        let mut a = abi::ThinShareArgs { seed: f.seed, continent_scale: f.continent_scale, x, z, ground: height, share: 0 };
        let t = std::time::Instant::now();
        crate::host::invoke(owner, cb, &mut a);
        share_hook_timed(t.elapsed(), x, z);
        s = s.saturating_add(a.share);
    }
    s.clamp(0, 4096)
}

/// Where a feature on a grid may stand.
#[derive(Clone, Default)]
pub struct Fit {
    pub ground: Option<u32>,
    pub over_water: bool,
    pub over_caves: bool,
    pub max_slope: Option<i32>,
    pub buried: i32,
}

#[derive(Clone)]
pub enum Spread {
    /// Starts in every cube over its heights.
    PerCube { count: u32, curve: u32, plateau: i32 },
    /// One start per square of `spacing`.
    Grid { spacing: i32, chance: Chance },
    /// A callback on every cube (`GenArgs`).
    EveryCube(ModId, abi::Callback),
}

/// A grid start's chance: fixed, or what a biome component says.
#[derive(Clone, Copy)]
pub enum Chance {
    Fixed(f32),
    Density(Option<u32>),
}

impl Chance {
    pub(crate) fn in_biome(self, c: &Content, biome: u32) -> f32 {
        match self {
            Chance::Fixed(p) => p,
            Chance::Density(d) => d
                .and_then(|id| c.components.get::<f32>(crate::components::BIOME, biome, id))
                .unwrap_or_default(),
        }
    }
}

#[derive(Clone)]
pub enum Shape {
    Vein {
        kind: u32,
        size: u32,
        radius: f32,
        thickness: f32,
    },
    /// Cells about the start, worked out at freeze.
    Steps(Arc<[IVec3]>),
    Template(u32),
    Plan(ModId, abi::Callback),
    /// Its callback does it all (`Spread::EveryCube`).
    Cube,
}

/// How veins and steps write, and what pieces stand on.
#[derive(Clone, Default)]
pub struct Write {
    pub block: u32,
    pub replaces: Option<u32>,
    /// (matcher of what it meets, state put there instead).
    pub variants: Vec<(u32, u32)>,
    pub exposed: f32,
    /// 0 none, `GROUND` the column's own top block, else that state.
    pub foundation: u32,
    pub clear_above: bool,
}

impl Write {
    /// The state it puts where `state` was, if it replaces that.
    pub fn state_in(&self, m: &crate::refs::Matchers, state: u32) -> Option<u32> {
        self.variants
            .iter()
            .find(|v| m.has(v.0, state))
            .map(|v| v.1)
            .or_else(|| match self.replaces {
                Some(r) => m.has(r, state).then_some(self.block),
                None => Some(self.block),
            })
    }
}

impl FeatureDef {
    pub(crate) fn impostor_grid(&self) -> Option<(i32, Chance)> {
        match self.spread {
            Spread::Grid { spacing, chance } if self.impostor => Some((spacing, chance)),
            _ => None,
        }
    }

    /// How far from its start a vein may put blocks.
    pub fn vein_reach(&self) -> i32 {
        match self.shape {
            Shape::Vein { kind, size, radius, .. } => match kind {
                abi::vein_shape::SPHERE | abi::vein_shape::DISK => radius.ceil() as i32,
                abi::vein_shape::BLOB => (size as f32).cbrt().ceil() as i32 + 2,
                _ => size as i32,
            }
            .clamp(0, 16),
            _ => self.reach[0],
        }
    }

    /// How likely a start at `y` is to be kept (0..1), as its height curve says.
    fn weight(&self, y: i32) -> f64 {
        let Spread::PerCube { curve, plateau, .. } = self.spread else { return 1.0 };
        let (lo, hi) = (self.y[0] as f64, self.y[1] as f64);
        let half = (hi - lo) / 2.0;
        if half <= 0.0 || curve == abi::height_curve::UNIFORM {
            return 1.0;
        }
        let off = (y as f64 - (lo + half)).abs();
        let flat = if curve == abi::height_curve::TRAPEZOID { (plateau as f64 / 2.0).min(half) } else { 0.0 };
        if half - flat <= 0.0 { 1.0 } else { ((half - off) / (half - flat)).clamp(0.0, 1.0) }
    }

    /// Starts to try per cube so that the average kept is `count`.
    fn tries(&self) -> u32 {
        let Spread::PerCube { count, curve, plateau } = self.spread else { return 0 };
        let span = self.y[1] as f64 - self.y[0] as f64;
        let avg = match curve {
            abi::height_curve::TRIANGLE => 0.5,
            abi::height_curve::TRAPEZOID if span > 0.0 => (1.0 + (plateau as f64 / span).min(1.0)) / 2.0,
            _ => 1.0,
        };
        (count as f64 / avg).round() as u32
    }

    pub fn grid(&self) -> Option<i32> {
        match self.spread {
            Spread::Grid { spacing, .. } => Some(spacing),
            _ => None,
        }
    }
}

/// Something a start puts, in world coordinates.
pub enum Put {
    Block {
        at: IVec3,
        state: u32,
        force: bool,
    },
    /// A box of `state`, only where `only` (states, a bit each) takes what is there when set.
    Fill {
        lo: IVec3,
        hi: IVec3,
        state: u32,
        only: Option<Arc<[u64]>>,
    },
    /// Cells of a vein or steps, written as the feature writes.
    Cells(Vec<IVec3>),
    Piece(Piece),
}

/// A template placed by a start.
pub struct Piece {
    pub at: IVec3,
    pub variant: Arc<Variant>,
    pub foundation: u32,
    pub clear_above: bool,
    /// Per column of its box (x fastest): the ground's height and top block.
    pub ground: Arc<[(i32, u32)]>,
}

impl Piece {
    fn hi(&self) -> IVec3 {
        self.at + self.variant.size - IVec3::ONE
    }
    fn column(&self, x: i32, z: i32) -> (i32, u32) {
        self.ground
            .get((z * self.variant.size.x + x) as usize)
            .copied()
            .unwrap_or((i32::MIN, 0))
    }
}

/// Something else a start brings: an entity, or what a block entity holds.
#[derive(Clone)]
pub struct Extra {
    pub at: DVec3,
    /// A block entity's block: `data` goes into it, `loot` fills it.
    pub anchor: Option<IVec3>,
    pub transform: Transform,
    /// `u32::MAX`: from `data`.
    pub kind: u32,
    pub data: Option<Arc<[u8]>>,
    pub loot: Option<Arc<str>>,
}

/// What a generated cube brings beyond its blocks, for the server to put in once it joins the
/// world.
#[derive(Clone, Default)]
pub struct Generated {
    pub layouts: rustc_hash::FxHashMap<usize, crate::world::placement::CellLayout>,
    pub extras: Vec<Extra>,
    /// Starts whose cube this is: (feature, start, transform).
    pub placed: Vec<(u32, IVec3, u8)>,
}

/// One start of a feature: all it puts, the box around that, and how its template was placed.
pub struct Start {
    pub feature: usize,
    pub pos: IVec3,
    pub transform: Transform,
    pub lo: IVec3,
    pub hi: IVec3,
    pub puts: Vec<Put>,
    pub extras: Vec<Extra>,
    lod: std::sync::OnceLock<Vec<(IVec3, u32)>>,
}

impl Start {
    fn new(feature: usize, pos: IVec3, transform: Transform) -> Start {
        Start { feature, pos, transform, lo: IVec3::MAX, hi: IVec3::MIN, puts: Vec::new(), extras: Vec::new(), lod: Default::default() }
    }

    /// One of no feature, for a template placed by hand.
    pub fn loose(pos: IVec3, transform: Transform) -> Start {
        Start::new(usize::MAX, pos, transform)
    }

    fn grow(&mut self, lo: IVec3, hi: IVec3) {
        self.lo = self.lo.min(lo);
        self.hi = self.hi.max(hi);
    }

    pub fn put(&mut self, p: Put) {
        let (lo, hi) = match &p {
            Put::Block { at, .. } => (*at, *at),
            Put::Fill { lo, hi, .. } => (*lo, *hi),
            Put::Cells(v) => v
                .iter()
                .fold((IVec3::MAX, IVec3::MIN), |(a, b), p| (a.min(*p), b.max(*p))),
            Put::Piece(piece) => (piece.at, piece.hi()),
        };
        if lo.cmple(hi).all() {
            self.grow(lo, hi);
        }
        self.puts.push(p);
    }

    fn touches(&self, lo: IVec3, hi: IVec3) -> bool {
        self.lo.cmple(hi).all() && self.hi.cmpge(lo).all()
    }

    /// The above-ground part of the same shape generation writes to cubes.
    pub(crate) fn lod_blocks(&self, snapshot: crate::generation::Snapshot<'_>) -> &[(IVec3, u32)] {
        self.lod.get_or_init(|| {
            let lo = self.lo.max(IVec3::new(i32::MIN, self.pos.y, i32::MIN));
            let consult_terrain = self
                .puts
                .iter()
                .any(|p| matches!(p, Put::Cells(_) | Put::Fill { only: Some(_), .. } | Put::Block { force: false, .. }));
            let mut space = PreviewCells { lo, hi: self.hi, base: consult_terrain.then_some(snapshot), blocks: Default::default() };
            write_start(snapshot.c, snapshot.def(), snapshot.seed, self, &mut space);
            let mut blocks: Vec<_> = space
                .blocks
                .into_iter()
                .filter(|&(_, s)| s != AIR)
                .collect();
            blocks.sort_unstable_by_key(|(p, _)| (p.y, p.z, p.x));
            blocks
        })
    }
}

/// The same site offset is used when placing a feature and drawing it beyond loaded cubes.
pub(crate) fn grid_position(cell: (i32, i32), spacing: i32, room: i32, h: u64) -> (i32, i32) {
    (cell.0 * spacing + (h % room as u64) as i32, cell.1 * spacing + ((h >> 8) % room as u64) as i32)
}

pub(crate) fn grid_layout(c: &Content, f: &FeatureDef, cell: (i32, i32), spacing: i32, h: u64) -> ((i32, i32), IVec3, u64, Transform) {
    let random = hash(h, 1, 2, 3);
    let transform = f.transforms[(random >> 40) as usize % f.transforms.len()];
    let foot = match f.shape {
        Shape::Template(t) => transform.size(c.templates[t as usize].size),
        _ => IVec3::ZERO,
    };
    let room = (spacing - foot.x.max(foot.z)).max(1);
    (grid_position(cell, spacing, room, h), foot, random, transform)
}

/// A grid feature's fitted start, biome, shape seed and transform.
pub fn grid_site(
    c: &Content,
    def: &DimensionDef,
    dim: u32,
    f: &FeatureDef,
    seed: u64,
    cell: (i32, i32),
) -> Option<(IVec3, u32, u64, Transform)> {
    let Spread::Grid { spacing, chance } = f.spread else { return None };
    let h = hash(seed ^ f.salt, cell.0 as i64, 0, cell.1 as i64);
    let ((x, z), foot, random, transform) = grid_layout(c, f, cell, spacing, h);
    let mid = (x + foot.x / 2, z + foot.z / 2);
    let col = def.column(seed, mid.0, mid.1)?;
    let fit = &f.fit;
    if col.height == i32::MIN
        || (!fit.over_water && def.sea_level().is_some_and(|l| col.height < l))
        || !(f.y[0]..=f.y[1]).contains(&(col.height + 1))
        || f.biome
            .as_ref()
            .is_some_and(|b| !crate::refs::has(b, col.biome))
    {
        return None;
    }
    let chance = chance.in_biome(c, col.biome);
    if weft_noise::unit(h.rotate_left(17)) >= chance as f64 {
        return None;
    }
    // chiacraft (near cubes B): inside a counted `warm`, the site's thinning, surface and slope
    // time apart (`warm_stats::SITE_NS`).
    let counting = warm_stats::COUNTING.with(|k| k.get());
    let timed = |k: usize, t: Option<std::time::Instant>| {
        if let Some(t) = t {
            warm_stats::SITE_NS[k].fetch_add(t.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
        }
    };
    // chiacraft: thinned where it stands, as distant terrain does (`terrain_gpu::describe_lod`).
    let t = counting.then(std::time::Instant::now);
    let thinned = f
        .thin
        .as_ref()
        .is_some_and(|t| t.removes(c, &def.fields(seed), x, z, col.biome, random))
        || thinned_by_share(f.grade.as_ref(), f.thin_share, &def.fields(seed), x, z, col.height, random);
    timed(0, t);
    if thinned {
        return None;
    }
    let t = counting.then(std::time::Instant::now);
    let surface = (fit.ground.is_some() || !fit.over_caves).then(|| site_surface(c, def, dim, f, seed, mid, col.height));
    timed(1, t);
    if !site_fits(c, fit, surface) {
        return None;
    }
    let t = counting.then(std::time::Instant::now);
    let steep = fit.max_slope.is_some_and(|most| {
        let (x1, z1) = (x + (foot.x - 1).max(0), z + (foot.z - 1).max(0));
        let heights = [(x, z), (x1, z), (x, z1), (x1, z1)].map(|(x, z)| def.column(seed, x, z).map_or(col.height, |c| c.height));
        let (lo, hi) = heights
            .iter()
            .fold((col.height, col.height), |(a, b), &v| (a.min(v), b.max(v)));
        hi - lo > most
    });
    timed(2, t);
    if steep {
        return None;
    }
    Some((IVec3::new(x, col.height + 1 - fit.buried, z), col.biome, random, transform))
}

/// Whether a grid site's surface block (`surface`, asked only when `fit` needs it) lets it stand.
fn site_fits(c: &Content, fit: &Fit, surface: Option<u32>) -> bool {
    if let Some(ground) = fit.ground {
        let state = surface.unwrap_or(0);
        if state == 0 || !c.matchers.has(ground, state) {
            return false;
        }
    }
    fit.over_caves || surface != Some(0)
}

/// chiacraft (near cubes B, `core:site_surface`): grid site `f`'s surface block at `mid`, its
/// column `h` high. Weft reads it from a snapshot of the cube before the feature's stage: the
/// whole cube generated on the CPU (terrain, caves, the earlier stages' ores), a 128-cube cache
/// cleared whole when full, and its terrain the whole cube column with mods' code. Where nothing
/// before that stage can change what `site_fits` makes of it (`site_reads_terrain`), it is read
/// from the terrain alone, one column (`Terrain::site_surface`). With `core:terrain_check` on, the
/// snapshot's is read too; a different fit is logged and the snapshot's kept.
#[allow(clippy::too_many_arguments)]
fn site_surface(c: &Content, def: &DimensionDef, dim: u32, f: &FeatureDef, seed: u64, mid: (i32, i32), h: i32) -> u32 {
    let snapshot = || crate::generation::Snapshot::new(c, dim, seed, f.stage).surface_block(mid.0, mid.1);
    let fast = site_surface_on()
        .then_some(def.terrain.as_deref())
        .flatten()
        .filter(|_| site_reads_terrain(c, def, dim, f.stage, f.fit.ground));
    let Some(t) = fast else {
        if warm_stats::COUNTING.with(|k| k.get()) {
            warm_stats::SITE_FROM[2].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        return snapshot();
    };
    // As `Snapshot::read`: nothing outside the dimension's cubes.
    let cy = h.div_euclid(16);
    let (state, from) = if cy < def.min_cube_y || cy > def.max_cube_y { (0, 1) } else { t.site_surface(seed, mid.0, mid.1, h) };
    if warm_stats::COUNTING.with(|k| k.get()) {
        warm_stats::SITE_FROM[from].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    if crate::server::terrain::check_on() {
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
        static SAME: AtomicU64 = AtomicU64::new(0);
        static STATE_DIFFERS: AtomicU64 = AtomicU64::new(0);
        static DIFFER: AtomicU64 = AtomicU64::new(0);
        let old = snapshot();
        if site_fits(c, &f.fit, Some(old)) != site_fits(c, &f.fit, Some(state)) {
            let n = DIFFER.fetch_add(1, Relaxed) + 1;
            if n <= 20 || n.is_multiple_of(1000) {
                log::warn!(
                    "terrain check: site surface of {} at {} {} from the terrain {state} fits unlike the snapshot's {old} ({n} so far)",
                    f.name,
                    mid.0,
                    mid.1
                );
            }
            return old;
        }
        let d = STATE_DIFFERS.fetch_add((old != state) as u64, Relaxed) + (old != state) as u64;
        let n = SAME.fetch_add(1, Relaxed) + 1;
        if n == 1 || n.is_multiple_of(20_000) {
            log::info!(
                "terrain check: {n} site surfaces from the terrain fit as the snapshot's ({d} another block that fits alike), {} differ",
                DIFFER.load(Relaxed)
            );
        }
    }
    state
}

/// chiacraft (near cubes B): `core:site_surface`, read once.
fn site_surface_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::by_name("core:site_surface").is_none_or(|id| crate::config::get(id) != 0.0))
}

/// chiacraft (near cubes B): whether a grid site at `stage` fitting `ground` may read its surface
/// block from the terrain instead of a snapshot of the cube before `stage`. So when the snapshot is
/// the terrain (no builtin or generator) with only the dimension's leading buried features on it
/// (`buried`: ore veins per cube that never put or replace air or a liquid), and none of the
/// states they put or replace is `ground`: such a vein turns a block that is not air and not
/// `ground` into another such block, so `site_fits` says the same of either. Exact by construction;
/// worked out once per (stage, ground).
fn site_reads_terrain(c: &Content, def: &DimensionDef, dim: u32, stage: u32, ground: Option<u32>) -> bool {
    let known = def.site_terrain.get_or_init(|| {
        let b = buried(c, dim);
        let plain = def.builtin.is_none() && def.generator.is_none() && def.terrain.is_some();
        let mut out: Vec<(u32, Option<u32>, bool)> = Vec::new();
        for g in def.features.iter().filter(|g| g.grid().is_some()) {
            let key = (g.stage, g.fit.ground);
            if out.iter().any(|o| (o.0, o.1) == key) {
                continue;
            }
            let before = def
                .features
                .iter()
                .take_while(|e| e.stage < g.stage)
                .count();
            let ok = plain
                && before <= b.n
                && g.fit.ground.is_none_or(|m| {
                    !b.puts.iter().any(|&s| c.matchers.has(m, s))
                        && !b
                            .takes
                            .iter()
                            .enumerate()
                            .any(|(s, &t)| t && c.matchers.has(m, s as u32))
                });
            log::info!(target: "load", "site surface in {}: stage {} ground {:?} from the terrain: {ok}", def.name, g.stage, g.fit.ground);
            out.push((key.0, key.1, ok));
        }
        out
    });
    known
        .iter()
        .find(|o| (o.0, o.1) == (stage, ground))
        .is_some_and(|o| o.2)
}

/// Start `fi` of the dimension's features in grid cell `cell`, if it stands there: what it puts,
/// worked out once. One of a higher priority that would come within its separation keeps it
/// out.
pub fn start_at(c: &Content, def: &DimensionDef, dim: u32, seed: u64, fi: usize, cell: (i32, i32)) -> Option<Arc<Start>> {
    let cache = def.starts.get(fi)?;
    // chiacraft (near cubes, warm A): sized from `core:start_cells` on first use (the settings are
    // read after content is made).
    def.starts_sized.get_or_init(|| {
        let n = start_cells();
        for s in &def.starts {
            s.set_capacity(n);
        }
        n
    });
    let counting = warm_stats::COUNTING.with(|k| k.get());
    if counting {
        warm_stats::LOOKUPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        warm_stats::add(&warm_stats::F_LOOKUPS, fi, 1);
    }
    let made = cache.get(seed, cell.0, cell.1, || {
        let _made = counting.then(|| warm_stats::Made::new(fi, cell));
        let f = &def.features[fi];
        let t0 = counting.then(std::time::Instant::now);
        let phase = counting.then(|| warm_stats::Phase::set(warm_stats::SITE));
        let site = grid_site(c, def, dim, f, seed, cell);
        drop(phase);
        if let Some(t0) = t0 {
            warm_stats::add(&warm_stats::F_SITE_NS, fi, t0.elapsed().as_nanos() as u64);
        }
        let (pos, biome, random, t) = site?;
        let t0 = counting.then(std::time::Instant::now);
        let phase = counting.then(|| warm_stats::Phase::set(warm_stats::SHAPE));
        let start = make_start(c, def, dim, seed, fi, pos, biome, random, t);
        drop(phase);
        if let Some(t0) = t0 {
            warm_stats::add(&warm_stats::F_SHAPE_NS, fi, t0.elapsed().as_nanos() as u64);
        }
        let start = start?;
        let room = IVec3::new(f.separation, 0, f.separation);
        for (gi, g) in def.features.iter().enumerate() {
            let Some(spacing) = g
                .grid()
                .filter(|_| g.priority > f.priority && g.stage <= f.stage)
            else {
                continue;
            };
            let (lo, hi) = (start.lo - room - IVec3::splat(g.reach[0]), start.hi + room + IVec3::splat(g.reach[0]));
            for cz in lo.z.div_euclid(spacing)..=hi.z.div_euclid(spacing) {
                for cx in lo.x.div_euclid(spacing)..=hi.x.div_euclid(spacing) {
                    if start_at(c, def, dim, seed, gi, (cx, cz)).is_some_and(|o| o.touches(start.lo - room, start.hi + room)) {
                        return None;
                    }
                }
            }
        }
        if counting {
            warm_stats::add(&warm_stats::F_STOOD, fi, 1);
        }
        Some(Arc::new(start))
    });
    (*made).clone()
}

/// What feature `fi` puts from a start at `pos`.
#[allow(clippy::too_many_arguments)]
pub fn make_start(
    c: &Content,
    def: &DimensionDef,
    dim: u32,
    seed: u64,
    fi: usize,
    pos: IVec3,
    biome: u32,
    random: u64,
    t: Transform,
) -> Option<Start> {
    let f = &def.features[fi];
    let mut start = Start::new(fi, pos, t);
    match &f.shape {
        Shape::Template(id) => {
            let palette = (!f.palettes.is_empty()).then(|| f.palettes[(random >> 48) as usize % f.palettes.len()]);
            let variant = c.templates[*id as usize].variant(c, t, palette);
            let view = crate::generation::ReadCtx {
                snapshot: crate::generation::Snapshot::new(c, dim, seed, f.stage),
                local: None,
                plan: None,
                touched: std::ptr::null(),
            };
            let piece = make_piece(&view, pos, variant, f.write.foundation, f.write.clear_above);
            add_piece(&mut start, piece);
        }
        Shape::Plan(owner, cb) => {
            let mut ctx = PlanCtx { c, def, dim, seed, fi, random, start, warned: false };
            let snapshot = crate::generation::Snapshot::new(c, dim, seed, f.stage);
            let read =
                crate::generation::ReadCtx { snapshot, local: None, plan: Some(std::ptr::addr_of!(ctx.start)), touched: std::ptr::null() };
            let mut args = abi::PlanArgs {
                source: snapshot.source(&read),
                seed,
                dim,
                pos: pos.to_array().into(),
                biome,
                random,
                ctx: std::ptr::addr_of_mut!(ctx).cast(),
            };
            crate::generation::during(snapshot, || crate::host::invoke(*owner, *cb, &mut args));
            start = ctx.start;
        }
        Shape::Vein { .. } | Shape::Steps(_) => {
            let cells = vein(f, pos, random);
            start.put(Put::Cells(cells));
        }
        Shape::Cube => return None,
    }
    (!start.puts.is_empty()).then_some(start)
}

/// Adds template `variant` at `at` to `start`, with what it stands on and brings.
#[allow(clippy::too_many_arguments)]
pub fn make_piece(view: &crate::generation::ReadCtx<'_>, at: IVec3, variant: Arc<Variant>, foundation: u32, clear_above: bool) -> Piece {
    let snapshot = view.snapshot;
    let (def, seed) = (snapshot.def(), snapshot.seed);
    let size = variant.size;
    let needs_ground = foundation != 0 || clear_above || variant.cells.iter().any(|c| c.1 == GROUND);
    let ground: Arc<[(i32, u32)]> = if needs_ground {
        (0..size.z)
            .flat_map(|z| (0..size.x).map(move |x| (x, z)))
            .map(|(x, z)| {
                let (wx, wz) = (at.x + x, at.z + z);
                (def.column(seed, wx, wz).map_or(i32::MIN, |c| c.height), view.surface_block(wx, wz))
            })
            .collect()
    } else {
        Arc::from([])
    };
    Piece { at, variant, foundation, clear_above, ground }
}

pub fn add_piece(start: &mut Start, piece: Piece) {
    let (at, variant) = (piece.at, &piece.variant);
    for (p, kind, data) in &variant.entities {
        start.extras.push(Extra {
            at: at.as_dvec3() + *p,
            anchor: None,
            transform: Transform::default(),
            kind: *kind,
            data: data.clone(),
            loot: None,
        });
    }
    for (p, data) in &variant.data {
        let b = at + *p;
        start.extras.push(Extra {
            at: b.as_dvec3() + DVec3::splat(0.5),
            anchor: Some(b),
            transform: variant.transform,
            kind: u32::MAX,
            data: Some(data.clone()),
            loot: None,
        });
    }
    for (p, table) in &variant.loot {
        let b = at + *p;
        start.extras.push(Extra {
            at: b.as_dvec3() + DVec3::splat(0.5),
            anchor: Some(b),
            transform: Transform::default(),
            kind: u32::MAX,
            data: None,
            loot: Some(table.clone()),
        });
    }
    for &(p, _) in &variant.positioned {
        start.grow(at + p, at + p);
    }
    // What it stands on and what it cuts away count as its own.
    if piece.foundation != 0 || piece.clear_above {
        let (mut lo, mut hi) = (piece.at, piece.hi());
        for &(h, _) in piece.ground.iter().filter(|g| g.0 != i32::MIN) {
            lo.y = lo.y.min(h + 1);
            hi.y = hi.y.max(h);
        }
        start.grow(lo, hi);
    }
    start.put(Put::Piece(piece));
}

/// A plan working out a start (`Host::plan_op`).
pub struct PlanCtx<'a> {
    pub c: &'a Content,
    pub def: &'a DimensionDef,
    pub dim: u32,
    pub seed: u64,
    pub fi: usize,
    random: u64,
    pub start: Start,
    warned: bool,
}

impl PlanCtx<'_> {
    /// Whether the box stays within the feature's reach of the start.
    fn within(&mut self, lo: IVec3, hi: IVec3) -> bool {
        let f = &self.def.features[self.fi];
        let s = self.start.pos;
        let (rlo, rhi) = (s - IVec3::new(f.reach[0], f.reach[2], f.reach[0]), s + IVec3::new(f.reach[0], f.reach[1], f.reach[0]));
        let ok = lo.cmpge(rlo).all() && hi.cmple(rhi).all();
        if !ok && !self.warned {
            self.warned = true;
            let (name, r) = (f.name.clone(), f.reach);
            crate::host::misuse("plan", || format!("{name} put something past its reach {r:?} (left out); `.reach` says how far it goes"));
        }
        ok
    }

    /// One op of a plan; whether it went in.
    pub fn op(&mut self, op: &abi::PlanOp) -> bool {
        use abi::plan_op as k;
        let c = self.c;
        let (pos, to) = (crate::world::ivec(op.pos), crate::world::ivec(op.to));
        let name = unsafe { op.name.as_str() };
        match op.kind {
            k::PUT | k::SET => {
                if op.state as usize >= c.states.len() || !self.within(pos, pos) {
                    return false;
                }
                self.start
                    .put(Put::Block { at: pos, state: op.state, force: op.kind == k::SET });
            }
            k::FILL | k::REPLACE => {
                let (lo, hi) = (pos.min(to), pos.max(to));
                if op.state as usize >= c.states.len() || !self.within(lo, hi) {
                    return false;
                }
                let only = if op.kind == k::REPLACE {
                    match crate::refs::compile(name, c.game.catalog.ids(ek::BLOCK), &c.blocks, &c.components) {
                        Ok(m) => Some(Arc::from(m)),
                        Err(e) => {
                            crate::host::misuse("plan", || format!("replace: {e}"));
                            return false;
                        }
                    }
                } else {
                    None
                };
                self.start.put(Put::Fill { lo, hi, state: op.state, only });
            }
            k::TEMPLATE => {
                let Some(t) = c.game.catalog.find(ek::TEMPLATE, name) else {
                    crate::host::misuse("plan", || format!("no template {name}"));
                    return false;
                };
                let f = &self.def.features[self.fi];
                let extra = unsafe { op.extra.as_str() };
                let palette = if extra.is_empty() {
                    let h = hash(self.random, op.pos.x as i64, op.pos.y as i64, op.pos.z as i64);
                    (!f.palettes.is_empty()).then(|| f.palettes[(h >> 40) as usize % f.palettes.len()])
                } else {
                    match c.game.catalog.ids(ek::PALETTE).get(extra) {
                        Some(&p) => Some(p),
                        None => {
                            crate::host::misuse("plan", || format!("no palette {extra}"));
                            return false;
                        }
                    }
                };
                let variant = c.templates[t as usize].variant(c, Transform::new(op.transform), palette);
                if !self.within(pos, pos + variant.size - IVec3::ONE) {
                    return false;
                }
                let snapshot = crate::generation::Snapshot::new(c, self.dim, self.seed, f.stage);
                let view = crate::generation::ReadCtx {
                    snapshot,
                    local: None,
                    plan: Some(std::ptr::addr_of!(self.start)),
                    touched: std::ptr::null(),
                };
                let piece = make_piece(&view, pos, variant, op.state, op.flags & abi::piece_flags::CLEAR_ABOVE != 0);
                add_piece(&mut self.start, piece);
            }
            k::ENTITY => {
                let Some(kind) = c.game.catalog.find(ek::ENTITY, name) else {
                    crate::host::misuse("plan", || format!("no entity kind {name}"));
                    return false;
                };
                if !self.within(pos, pos) {
                    return false;
                }
                self.start.extras.push(Extra {
                    at: pos.as_dvec3() + DVec3::new(0.5, 0.0, 0.5),
                    anchor: None,
                    transform: Transform::default(),
                    kind,
                    data: None,
                    loot: None,
                });
            }
            k::LOOT => {
                if !self.within(pos, pos) {
                    return false;
                }
                let at = pos.as_dvec3() + DVec3::splat(0.5);
                self.start.extras.push(Extra {
                    at,
                    anchor: Some(pos),
                    transform: Transform::default(),
                    kind: u32::MAX,
                    data: None,
                    loot: Some(Arc::from(name)),
                });
            }
            _ => return false,
        }
        true
    }
}

/// The cells of one vein or steps from `start`, decided by `h` alone, so every cube it reaches
/// agrees.
fn vein(f: &FeatureDef, start: IVec3, h: u64) -> Vec<IVec3> {
    use abi::vein_shape as v;
    let ball = |c: IVec3, r: f32, out: &mut Vec<IVec3>| {
        let n = r.ceil() as i32;
        for z in -n..=n {
            for y in -n..=n {
                for x in -n..=n {
                    if ((x * x + y * y + z * z) as f32) <= r * r {
                        out.push(c + IVec3::new(x, y, z));
                    }
                }
            }
        }
    };
    let mut out = Vec::new();
    match &f.shape {
        Shape::Steps(cells) => out.extend(cells.iter().map(|d| start + *d)),
        &Shape::Vein { kind: v::SPHERE, radius, .. } => ball(start, radius, &mut out),
        &Shape::Vein { kind: v::DISK, radius, thickness, .. } => {
            let t = thickness.max(1.0) as i32;
            let n = radius.ceil() as i32;
            for z in -n..=n {
                for x in -n..=n {
                    if ((x * x + z * z) as f32) <= radius * radius {
                        for y in 0..t {
                            out.push(start + IVec3::new(x, y - t / 2, z));
                        }
                    }
                }
            }
        }
        &Shape::Vein { kind: v::BLOB, size, .. } => {
            // Small balls along a short random line, about `size` blocks in all.
            let r = (size as f32 * 3.0 / (4.0 * std::f32::consts::PI))
                .cbrt()
                .max(0.8);
            let dir = IVec3::new((h >> 20) as i32 % 3 - 1, (h >> 24) as i32 % 3 - 1, (h >> 28) as i32 % 3 - 1);
            ball(start, r * 0.8, &mut out);
            ball(start + dir, r * 0.8, &mut out);
            out.sort_unstable_by_key(|p| (p.x, p.y, p.z));
            out.dedup();
        }
        &Shape::Vein { size, .. } => {
            let mut p = start;
            for k in 0..size {
                let hk = hash(h, k as i64, 0, 0);
                p += IVec3::new((hk % 3) as i32 - 1, ((hk >> 2) % 3) as i32 - 1, ((hk >> 4) % 3) as i32 - 1);
                out.push(p);
            }
        }
        _ => {}
    }
    let reach = f.vein_reach();
    out.retain(|p| (*p - start).abs().max_element() <= reach);
    out
}

/// The cells of a shape (`abi::ShapeStep`s) about its start, for `Shape::Steps`.
pub fn steps_cells(shape: &crate::shape::Shape) -> Vec<IVec3> {
    let (lo, hi) = shape.bounds();
    let (lo, hi) = (lo.floor().as_ivec3(), hi.ceil().as_ivec3());
    let mut out = Vec::new();
    for z in lo.z..=hi.z {
        for y in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                let d = IVec3::new(x, y, z);
                if shape.contains(d.as_dvec3() + DVec3::splat(0.5)) {
                    out.push(d);
                }
            }
        }
    }
    out
}

fn grid_starts(c: &Content, def: &DimensionDef, dim: u32, seed: u64, fi: usize, x: i32, z: i32) -> Vec<Arc<Start>> {
    let f = &def.features[fi];
    let Some(spacing) = f.grid() else { return Vec::new() };
    let (lo, hi) = (IVec3::new(x * 16, i32::MIN, z * 16), IVec3::new(x * 16 + 15, i32::MAX, z * 16 + 15));
    let mut out = Vec::new();
    let r = f.reach[0];
    for cz in (lo.z - r).div_euclid(spacing)..=(hi.z + r).div_euclid(spacing) {
        for cx in (lo.x - r).div_euclid(spacing)..=(hi.x + r).div_euclid(spacing) {
            if let Some(s) = start_at(c, def, dim, seed, fi, (cx, cz)).filter(|s| s.touches(lo, hi)) {
                out.push(s);
            }
        }
    }
    out
}

/// Every start on a grid whose box reaches into cube column (`x`, `z`), in feature order: the
/// same for every cube of the column, so worked out once for it.
pub(crate) fn column_starts(c: &Content, def: &DimensionDef, dim: u32, seed: u64, x: i32, z: i32) -> Arc<Vec<Arc<Start>>> {
    // chiacraft (near-threads, `core:load_times`): time spent waiting while another thread works
    // them out (the cell was busy as asked and this thread did not run the closure).
    let probe = crate::client::cube_times::on() && def.sites.busy(seed, x, z);
    let (t, mut ran) = (std::time::Instant::now(), false);
    let r = def.sites.get(seed, x, z, || {
        ran = true;
        if warm_stats::COUNTING.with(|k| k.get()) {
            warm_stats::COLUMNS_WORKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let mut out = Vec::new();
            for fi in 0..def.features.len() {
                let t = std::time::Instant::now();
                out.extend(grid_starts(c, def, dim, seed, fi, x, z));
                warm_stats::add(&warm_stats::F_COLUMN_NS, fi, t.elapsed().as_nanos() as u64);
            }
            return out;
        }
        (0..def.features.len())
            .flat_map(|fi| grid_starts(c, def, dim, seed, fi, x, z))
            .collect()
    });
    if probe && !ran {
        use std::sync::atomic::Ordering::Relaxed;
        crate::client::cube_times::STARTS_WAIT_NS.fetch_add(t.elapsed().as_nanos() as u64, Relaxed);
        crate::client::cube_times::STARTS_WAITS.fetch_add(1, Relaxed);
    }
    r
}

/// chiacraft (load-priority, 12-06): another worker is working out the starts of cube column
/// (`x`, `z`) right now, so a cube of it started now would wait for them (`column_starts`).
pub fn starts_busy(c: &Content, dim: u32, seed: u64, x: i32, z: i32) -> bool {
    c.dims
        .get(dim as usize)
        .is_some_and(|def| def.sites.busy(seed, x, z))
}

/// chiacraft (near-threads, 12-06): cube column (`x`, `z`)'s starts are made already: a cube of
/// it finishes without working them out or waiting for them (no grid features: never).
pub fn starts_ready(c: &Content, dim: u32, seed: u64, x: i32, z: i32) -> bool {
    c.dims
        .get(dim as usize)
        .is_some_and(|def| def.sites.peek(seed, x, z).is_some())
}

/// `core:load_skip_busy`, on unless set off (chiacraft, load-priority 12-06): a worker passes over
/// a queued cube (the server's generation queue, the client's finish queue) whose column's starts
/// another worker is working out (Mesh upload cb0a, 5090 20x: finish tasks on a core only 21-34% of their wall time, about half of grid-start time spent
/// waiting on a column's `OnceLock`).
pub fn skip_busy() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::try_by_name("core:load_skip_busy").is_none_or(|id| crate::config::get(id) != 0.0))
}

/// How many of the best queued cubes a worker looks through for one whose column is free.
pub const SKIP_LOOK: usize = 16;

/// Works out the starts of cube column (`x`, `z`) ahead of its cubes: they all need them, and the
/// ones finished meanwhile waited for whichever was working them out. chiacraft (U1): with `count`,
/// the grid cells it looks up and works out are counted (`warm_stats`).
pub fn warm(c: &Content, dim: u32, seed: u64, x: i32, z: i32, count: bool) {
    let def = &c.dims[dim as usize];
    if def.features.iter().any(|f| f.grid().is_some()) {
        if count {
            warm_stats::DIM.store(dim, std::sync::atomic::Ordering::Relaxed);
            warm_stats::COUNTING.with(|k| k.set(true));
            warm_stats::AT.with(|k| k.set((x, z)));
            if def.sites.peek(seed, x, z).is_some() {
                warm_stats::COLUMNS_KNOWN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
        let _customs = site_customs().then(|| crate::server::terrain::JobCustoms::new(&def.custom_cache));
        if warm_single_columns() {
            crate::server::terrain::warm_single(|| column_starts(c, def, dim, seed, x, z));
        } else {
            column_starts(c, def, dim, seed, x, z);
        }
        if count {
            warm_stats::COUNTING.with(|k| k.set(false));
        }
    }
}

/// chiacraft (near cubes, warm A): `core:start_cells`, the grid cells each grid feature's starts
/// cache holds (Weft: 4096, which a view of 32 (some 42k tree cells, 116k stand cells) turned over
/// several times a second: 65-76% of the cells worked out in a 20x flight were worked out again). Kept
/// at 4096 by default: U2 (nc27) showed the repeats were cheap cells, warm barely faster.
fn start_cells() -> usize {
    crate::content::try_content()
        .and_then(|_| crate::config::by_name("core:start_cells"))
        .map_or(START_CELLS, |id| crate::config::get(id) as usize)
        .clamp(1024, 1 << 22)
}
const START_CELLS: usize = 4096;

/// chiacraft (unpack order U3): `core:warm_single_columns`, read once.
fn warm_single_columns() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::by_name("core:warm_single_columns").is_some_and(|id| crate::config::get(id) != 0.0))
}

/// chiacraft (near cubes X4): `core:site_customs`, read once.
fn site_customs() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::by_name("core:site_customs").is_none_or(|id| crate::config::get(id) != 0.0))
}

/// chiacraft (near cubes U1, `core:load_times`): what `warm` costs, by grid cell. A start is
/// cached per grid cell and feature (`DimensionDef::starts`, 4096 cells each), so a cell shared
/// by neighbouring columns is worked out once unless it was dropped from the cache since.
pub mod warm_stats {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};
    thread_local! {
        /// Inside a counted `warm` on this thread.
        pub static COUNTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// The cells being worked out on this thread, innermost last: the time of the cells
        /// worked out inside each (a start's room check), to give each its own time.
        static NESTED: std::cell::RefCell<Vec<u64>> = const { std::cell::RefCell::new(Vec::new()) };
        /// chiacraft (unpack order U2): the cube column a counted `warm` works out on this thread,
        /// and what it is doing: a grid site (`SITE`), a start's shape (`SHAPE`) or else (`OTHER`).
        pub static AT: std::cell::Cell<(i32, i32)> = const { std::cell::Cell::new((0, 0)) };
        static PHASE: std::cell::Cell<usize> = const { std::cell::Cell::new(OTHER) };
    }
    pub const SITE: usize = 0;
    pub const SHAPE: usize = 1;
    pub const OTHER: usize = 2;
    /// chiacraft (U2): what a counted `warm` is doing on this thread until dropped (then what it
    /// was doing before).
    pub struct Phase(usize);
    impl Phase {
        pub fn set(p: usize) -> Phase {
            Phase(PHASE.with(|k| k.replace(p)))
        }
    }
    impl Drop for Phase {
        fn drop(&mut self) {
            PHASE.with(|k| k.set(self.0));
        }
    }
    /// chiacraft (U2): terrain columns a counted `warm` worked out on the CPU (`COLUMN_FROM[2]`),
    /// by what asked (site, shape, else) with their time, by how far from the warmed cube column
    /// (in it, the ring of cube columns round it, further), and how many were worked out before
    /// (since counting began); and the ones `core:column_memo` gave instead.
    pub static WORKED_BY: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    pub static WORKED_BY_NS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    pub static WORKED_RING: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    pub static WORKED_AGAIN: AtomicU64 = AtomicU64::new(0);
    pub static MEMO_HITS: AtomicU64 = AtomicU64::new(0);
    static EVER_COLUMNS: Mutex<Option<rustc_hash::FxHashSet<(i32, i32)>>> = Mutex::new(None);
    /// Column (`x`, `z`) worked out on the CPU in a counted `warm`, taking `ns`.
    pub fn worked(x: i32, z: i32, ns: u64) {
        let p = PHASE.with(|k| k.get());
        WORKED_BY[p].fetch_add(1, Ordering::Relaxed);
        WORKED_BY_NS[p].fetch_add(ns, Ordering::Relaxed);
        let (ax, az) = AT.with(|k| k.get());
        let ring = ((x >> 4) - ax).abs().max(((z >> 4) - az).abs()).min(2) as usize;
        WORKED_RING[ring].fetch_add(1, Ordering::Relaxed);
        let again = !EVER_COLUMNS
            .lock()
            .unwrap()
            .get_or_insert_with(Default::default)
            .insert((x, z));
        if again {
            WORKED_AGAIN.fetch_add(1, Ordering::Relaxed);
        }
    }
    /// chiacraft (near cubes, 12-01, debug): the same by feature (index in the dimension's
    /// features, the last dimension warmed: `DIM`), for the `warm by feature` log line. Features
    /// past `MAX` are not counted.
    pub const MAX: usize = 128;
    pub static DIM: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    /// Columns whose starts a counted `warm` worked out (not known yet).
    pub static COLUMNS_WORKED: AtomicU64 = AtomicU64::new(0);
    /// Per feature: cells looked up, worked out the first time, again, standing (a start there).
    pub static F_LOOKUPS: [AtomicU64; MAX] = [const { AtomicU64::new(0) }; MAX];
    pub static F_FIRST: [AtomicU64; MAX] = [const { AtomicU64::new(0) }; MAX];
    pub static F_AGAIN: [AtomicU64; MAX] = [const { AtomicU64::new(0) }; MAX];
    pub static F_STOOD: [AtomicU64; MAX] = [const { AtomicU64::new(0) }; MAX];
    /// Per feature: time in its `grid_starts` for the columns worked out (with the other
    /// features' cells its room checks work out), its cells' own time (without those), and of
    /// that the site (`grid_site`: the terrain column sampled at the cell) and the shape
    /// (`make_start`); the rest of its own time is the room check's looking.
    pub static F_COLUMN_NS: [AtomicU64; MAX] = [const { AtomicU64::new(0) }; MAX];
    pub static F_SELF_NS: [AtomicU64; MAX] = [const { AtomicU64::new(0) }; MAX];
    pub static F_SITE_NS: [AtomicU64; MAX] = [const { AtomicU64::new(0) }; MAX];
    pub static F_SHAPE_NS: [AtomicU64; MAX] = [const { AtomicU64::new(0) }; MAX];

    /// Terrain columns asked in a counted `warm` (`server::terrain::Terrain::column`): from the
    /// GPU's (`given`), from the cache, worked out here (with mods' code), worked out with the
    /// cube jobs' CPU-made heights (X4); and the time working them out.
    pub static COLUMN_FROM: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    pub static COLUMN_NS: AtomicU64 = AtomicU64::new(0);
    /// The time working them out with the cube jobs' CPU-made heights (X4).
    pub static COLUMN_JOBS_NS: AtomicU64 = AtomicU64::new(0);
    /// Whole cube columns worked out (`Terrain::columns`, `surface_block` reads them) with the cube
    /// jobs' CPU-made heights (X4), and in a counted `warm` with mods' code.
    pub static JOB_CUBE_COLUMNS: AtomicU64 = AtomicU64::new(0);
    pub static MOD_CUBE_COLUMNS: AtomicU64 = AtomicU64::new(0);
    /// chiacraft (near cubes B): grid sites' time thinning, reading their surface block and
    /// checking their slope (`grid_site`), and where the surface blocks came from: the terrain with
    /// the rule from the cache, the terrain with the rule from the field values, a snapshot cube.
    pub static SITE_NS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    pub static SITE_FROM: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    /// Of that, the CPU-made terrain features' heights (mods' code: still the CPU's for a column
    /// the GPU works out, `custom_heights`).
    pub static COLUMN_CUSTOM_NS: AtomicU64 = AtomicU64::new(0);
    pub fn column_from(k: usize, t: Option<std::time::Instant>) {
        COLUMN_FROM[k].fetch_add(1, Ordering::Relaxed);
        if let Some(t) = t {
            let ns = if k == 3 { &COLUMN_JOBS_NS } else { &COLUMN_NS };
            ns.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
        }
    }

    pub fn add(a: &[AtomicU64; MAX], fi: usize, v: u64) {
        if let Some(a) = a.get(fi) {
            a.fetch_add(v, Ordering::Relaxed);
        }
    }
    /// Columns asked whose starts were already worked out (a second warm of a column).
    pub static COLUMNS_KNOWN: AtomicU64 = AtomicU64::new(0);
    /// Grid cells looked up (`start_at`), worked out, worked out again (made before, dropped from
    /// the cache since), and the time working them out (outermost only: a start's room check
    /// works out other cells inside it).
    pub static LOOKUPS: AtomicU64 = AtomicU64::new(0);
    pub static MADE: AtomicU64 = AtomicU64::new(0);
    pub static REMADE: AtomicU64 = AtomicU64::new(0);
    pub static MADE_NS: AtomicU64 = AtomicU64::new(0);
    /// Every cell worked out while counting, to tell a repeat.
    static EVER: Mutex<Option<rustc_hash::FxHashSet<(usize, i32, i32)>>> = Mutex::new(None);

    /// One cell being worked out: counted on creation, its time added when dropped (its own to
    /// its feature, all of it to the cell it was worked out inside, or to `MADE_NS` outermost).
    pub struct Made(usize, std::time::Instant);
    impl Made {
        pub fn new(fi: usize, cell: (i32, i32)) -> Made {
            MADE.fetch_add(1, Ordering::Relaxed);
            let mut ever = EVER.lock().unwrap();
            let again = !ever
                .get_or_insert_with(Default::default)
                .insert((fi, cell.0, cell.1));
            drop(ever);
            if again {
                REMADE.fetch_add(1, Ordering::Relaxed);
                add(&F_AGAIN, fi, 1);
            } else {
                add(&F_FIRST, fi, 1);
            }
            NESTED.with(|n| n.borrow_mut().push(0));
            Made(fi, std::time::Instant::now())
        }
    }
    impl Drop for Made {
        fn drop(&mut self) {
            let ns = self.1.elapsed().as_nanos() as u64;
            NESTED.with(|n| {
                let mut n = n.borrow_mut();
                let inner = n.pop().unwrap_or(0);
                add(&F_SELF_NS, self.0, ns.saturating_sub(inner));
                match n.last_mut() {
                    Some(outer) => *outer += ns,
                    None => {
                        MADE_NS.fetch_add(ns, Ordering::Relaxed);
                    }
                }
            });
        }
    }

    /// chiacraft (12-01, debug): the `warm by feature` line since the last, the features taking
    /// most of the column time first (at most `top`), and the counts taken back to 0.
    pub fn by_feature(c: &crate::content::Content, top: usize) -> Option<String> {
        let take = |a: &[AtomicU64; MAX], i: usize| a[i].swap(0, Ordering::Relaxed);
        let cols = COLUMNS_WORKED.swap(0, Ordering::Relaxed);
        let def = c.dims.get(DIM.load(Ordering::Relaxed) as usize)?;
        let mut rows: Vec<(u64, String)> = Vec::new();
        let (mut all_col, mut all_self, mut all_site, mut all_shape) = (0u64, 0u64, 0u64, 0u64);
        for (fi, f) in def.features.iter().enumerate().take(MAX) {
            let (look, first, again, stood) = (take(&F_LOOKUPS, fi), take(&F_FIRST, fi), take(&F_AGAIN, fi), take(&F_STOOD, fi));
            let (col, own, site, shape) = (take(&F_COLUMN_NS, fi), take(&F_SELF_NS, fi), take(&F_SITE_NS, fi), take(&F_SHAPE_NS, fi));
            (all_col, all_self, all_site, all_shape) = (all_col + col, all_self + own, all_site + site, all_shape + shape);
            if look + first + again + col + own == 0 {
                continue;
            }
            rows.push((
                col.max(own),
                format!(
                    "{} {:.0} us/col, own {:.0} ms (site {:.0}, shape {:.0}), cells {look} looked up {first} first {again} again {stood} stood",
                    f.name,
                    col as f64 / cols.max(1) as f64 / 1000.0,
                    own as f64 / 1e6,
                    site as f64 / 1e6,
                    shape as f64 / 1e6
                ),
            ));
        }
        if cols == 0 && rows.is_empty() {
            return None;
        }
        rows.sort_by_key(|r| std::cmp::Reverse(r.0));
        let n = rows.len();
        let from = COLUMN_FROM.each_ref().map(|a| a.swap(0, Ordering::Relaxed));
        let made_ns = COLUMN_NS.swap(0, Ordering::Relaxed);
        let custom_ns = COLUMN_CUSTOM_NS.swap(0, Ordering::Relaxed);
        let jobs_ns = COLUMN_JOBS_NS.swap(0, Ordering::Relaxed);
        let (job_cubes, mod_cubes) = (JOB_CUBE_COLUMNS.swap(0, Ordering::Relaxed), MOD_CUBE_COLUMNS.swap(0, Ordering::Relaxed));
        let site_ns = SITE_NS.each_ref().map(|a| a.swap(0, Ordering::Relaxed));
        let site_from = SITE_FROM.each_ref().map(|a| a.swap(0, Ordering::Relaxed));
        let by = WORKED_BY.each_ref().map(|a| a.swap(0, Ordering::Relaxed));
        let by_ns = WORKED_BY_NS
            .each_ref()
            .map(|a| a.swap(0, Ordering::Relaxed) as f64 / 1e6);
        let ring = WORKED_RING.each_ref().map(|a| a.swap(0, Ordering::Relaxed));
        let (again, memo) = (WORKED_AGAIN.swap(0, Ordering::Relaxed), MEMO_HITS.swap(0, Ordering::Relaxed));
        let worked = format!(
            "; worked out for sites {} ({:.0} ms), shapes {} ({:.0} ms), else {} ({:.0} ms); in the cube column {}, the ring round it {}, further {}; {again} worked out before; {memo} from the memo",
            by[0], by_ns[0], by[1], by_ns[1], by[2], by_ns[2], ring[0], ring[1], ring[2]
        );
        Some(
            format!(
                "warm by feature: {cols} columns worked out, {:.0} us a column, own {:.0} ms (site {:.0}, shape {:.0}); terrain columns asked {} from the GPU's, {} cached, {} worked out ({:.0} ms, {:.0} us each, {:.0} ms of it CPU-made features), {} with the jobs' CPU-made heights ({:.0} ms, {:.0} us each); whole cube columns {} with the jobs' heights, {} with mods' code; starts kept {} cells (at most {} a feature); sites thinning {:.0} ms, surface {:.0} ms ({} from the terrain, rule cached, {} rule from fields, {} from snapshot cubes), slope {:.0} ms; {}{}",
                all_col as f64 / cols.max(1) as f64 / 1000.0,
                all_self as f64 / 1e6,
                all_site as f64 / 1e6,
                all_shape as f64 / 1e6,
                from[0],
                from[1],
                from[2],
                made_ns as f64 / 1e6,
                made_ns as f64 / from[2].max(1) as f64 / 1000.0,
                custom_ns as f64 / 1e6,
                from[3],
                jobs_ns as f64 / 1e6,
                jobs_ns as f64 / from[3].max(1) as f64 / 1000.0,
                job_cubes,
                mod_cubes,
                def.starts.iter().map(|s| s.len()).sum::<usize>(),
                def.starts_sized.get().copied().unwrap_or(0),
                site_ns[0] as f64 / 1e6,
                site_ns[1] as f64 / 1e6,
                site_from[0],
                site_from[1],
                site_from[2],
                site_ns[2] as f64 / 1e6,
                rows.into_iter()
                    .take(top)
                    .map(|r| r.1)
                    .collect::<Vec<_>>()
                    .join("; "),
                if n > top { format!("; {} more", n - top) } else { String::new() }
            ) + &worked,
        )
    }
    /// Forgets the cells seen (when the counting stops).
    pub fn reset() {
        *EVER.lock().unwrap() = None;
        *EVER_COLUMNS.lock().unwrap() = None;
    }
}

/// Where a start's blocks go: a cube being generated, or the world itself.
pub trait Cells {
    /// The box it takes blocks in.
    fn bounds(&self) -> (IVec3, IVec3);
    /// What is at `p`, `None` past the bounds.
    fn get(&self, p: IVec3) -> Option<u32>;
    fn set(&mut self, p: IVec3, state: u32);
    fn add_part(&mut self, p: IVec3, part: crate::world::placement::Part);
    /// Whether `p` is air, `None` past the bounds. chiacraft (G1): apart from `get`, which counts as
    /// reading the block (`CubeGen::touched`); buried-only features never make or take air.
    fn is_air(&self, p: IVec3) -> Option<bool> {
        self.get(p).map(|s| s == AIR)
    }
    /// Whether `p` is within the bounds (chiacraft, G1: no read of the block).
    fn inside(&self, p: IVec3) -> bool {
        self.get(p).is_some()
    }
}

struct PreviewCells<'a> {
    lo: IVec3,
    hi: IVec3,
    base: Option<crate::generation::Snapshot<'a>>,
    blocks: rustc_hash::FxHashMap<IVec3, u32>,
}

impl Cells for PreviewCells<'_> {
    fn bounds(&self) -> (IVec3, IVec3) {
        (self.lo, self.hi)
    }

    fn get(&self, p: IVec3) -> Option<u32> {
        (p.cmpge(self.lo).all() && p.cmple(self.hi).all()).then(|| {
            self.blocks
                .get(&p)
                .copied()
                .unwrap_or_else(|| self.base.map_or(AIR, |base| base.read(p)))
        })
    }

    fn set(&mut self, p: IVec3, state: u32) {
        self.blocks.insert(p, state);
    }

    fn add_part(&mut self, p: IVec3, part: crate::world::placement::Part) {
        let (cell, part) = part.owner(p);
        if self.get(cell).is_some() {
            // The impostor samples one material per voxel.
            if part.offset == IVec3::ZERO {
                self.set(cell, part.state);
            } else {
                self.blocks.entry(cell).or_insert(part.state);
            }
        }
    }
}

/// Writes what `start` puts into `to`, as far as its bounds go.
pub fn write_start(c: &Content, def: &DimensionDef, seed: u64, start: &Start, to: &mut impl Cells) {
    let (clo, chi) = to.bounds();
    if !start.touches(clo, chi) {
        return;
    }
    for put in &start.puts {
        match put {
            Put::Block { at, state, force } => {
                if if *force { to.inside(*at) } else { to.is_air(*at) == Some(true) } {
                    to.set(*at, *state);
                }
            }
            Put::Fill { lo, hi, state, only } => {
                let (lo, hi) = (lo.max(clo), hi.min(chi));
                for y in lo.y..=hi.y {
                    for z in lo.z..=hi.z {
                        for x in lo.x..=hi.x {
                            let p = IVec3::new(x, y, z);
                            if to
                                .get(p)
                                .is_some_and(|s| only.as_ref().is_none_or(|m| crate::refs::has(m, s)))
                            {
                                to.set(p, *state);
                            }
                        }
                    }
                }
            }
            Put::Cells(cells) => {
                let Some(f) = def.features.get(start.feature) else { continue };
                let h = hash(seed ^ f.salt, start.pos.x as i64, start.pos.y as i64, start.pos.z as i64);
                for &p in cells {
                    write_cell(c, f, to, p, h);
                }
            }
            Put::Piece(piece) => write_piece(piece, to),
        }
    }
}

/// Writes a vein's or steps' cell as feature `f` writes.
fn write_cell(c: &Content, f: &FeatureDef, to: &mut impl Cells, p: IVec3, h: u64) {
    let Some(here) = to.get(p) else { return };
    // Vanilla's ores in caves: some of what would touch air is left out.
    let bare = f.write.exposed > 0.0
        && crate::world::DIRS
            .iter()
            .any(|d| to.is_air(p + *d) == Some(true))
        && weft_noise::unit(hash(h, p.x as i64, p.y as i64, p.z as i64)) < f.write.exposed as f64;
    if !bare && let Some(s) = f.write.state_in(&c.matchers, here) {
        to.set(p, s);
    }
}

fn write_piece(piece: &Piece, to: &mut impl Cells) {
    let v = &piece.variant;
    let (lo, hi) = to.bounds();
    for &(p, state) in &v.cells {
        let at = piece.at + p;
        if !to.inside(at) {
            continue;
        }
        let state = match (state, piece.column(p.x, p.z).1) {
            (GROUND, 0) if v.ground == 0 => continue,
            (GROUND, 0) => v.ground,
            (GROUND, top) => top,
            (s, _) => s,
        };
        to.set(at, state);
    }
    for &(p, part) in &v.positioned {
        to.add_part(piece.at + p, part);
    }
    let inside = |x: i32, z: i32| x >= lo.x && x <= hi.x && z >= lo.z && z <= hi.z;
    if piece.foundation != 0 {
        for &(x, z) in &v.bottom {
            let (h, top) = piece.column(x, z);
            let (wx, wz) = (piece.at.x + x, piece.at.z + z);
            if h == i32::MIN || !inside(wx, wz) {
                continue;
            }
            let state = match piece.foundation {
                GROUND if top == 0 => v.ground,
                GROUND => top,
                s => s,
            };
            if state == 0 {
                continue;
            }
            for y in (h + 1).max(lo.y)..piece.at.y.min(hi.y + 1) {
                to.set(IVec3::new(wx, y, wz), state);
            }
        }
    }
    if piece.clear_above {
        let top = piece.hi().y + 1;
        for z in 0..v.size.z {
            for x in 0..v.size.x {
                let (h, _) = piece.column(x, z);
                let (wx, wz) = (piece.at.x + x, piece.at.z + z);
                if !inside(wx, wz) {
                    continue;
                }
                for y in top.max(lo.y)..=h.min(hi.y) {
                    to.set(IVec3::new(wx, y, wz), AIR);
                }
            }
        }
    }
}

/// A cube being generated: its blocks and what it brings beyond them.
pub struct CubeGen<'a> {
    pub c: &'a Content,
    pub def: &'a DimensionDef,
    pub seed: u64,
    pub pos: IVec3,
    pub blocks: &'a mut [u32],
    pub generated: Generated,
    /// States in the cube, once a per-cube feature asked.
    present: Option<Vec<u32>>,
    pub changed: bool,
    /// chiacraft (G1, two-phase finishing): when kept, a bit per cell the features read (`get`) or
    /// wrote; phase B's ores swap in later only where none did.
    touched: Option<[std::cell::Cell<u64>; 64]>,
    /// States counted as present (`place_range`'s `track`).
    assumed: &'a [u32],
}

impl Cells for CubeGen<'_> {
    fn bounds(&self) -> (IVec3, IVec3) {
        (self.origin(), self.origin() + IVec3::splat(15))
    }
    fn get(&self, p: IVec3) -> Option<u32> {
        self.local(p).map(|i| {
            self.touch(i);
            self.blocks[i]
        })
    }
    fn is_air(&self, p: IVec3) -> Option<bool> {
        self.local(p).map(|i| self.blocks[i] == AIR)
    }
    fn inside(&self, p: IVec3) -> bool {
        self.local(p).is_some()
    }
    fn set(&mut self, p: IVec3, state: u32) {
        let Some(i) = self.local(p) else { return };
        self.touch(i);
        self.generated.layouts.remove(&i);
        if self.blocks[i] != state {
            self.blocks[i] = state;
            self.changed = true;
            if let Some(p) = &mut self.present
                && !p.contains(&state)
            {
                p.push(state);
            }
        }
    }
    fn add_part(&mut self, p: IVec3, part: crate::world::placement::Part) {
        let Some(i) = self.local(p) else { return };
        self.touch(i);
        let layout = self.generated.layouts.entry(i).or_default();
        let mut parts: Vec<_> = layout.residents(self.blocks[i]).collect();
        if !parts.contains(&part) {
            parts.push(part);
        }
        self.blocks[i] = layout.set_residents(&parts);
        self.changed = true;
    }
}

impl<'a> CubeGen<'a> {
    pub fn new(c: &'a Content, def: &'a DimensionDef, seed: u64, pos: IVec3, blocks: &'a mut [u32]) -> CubeGen<'a> {
        CubeGen { c, def, seed, pos, blocks, generated: Generated::default(), present: None, changed: false, touched: None, assumed: &[] }
    }

    fn touch(&self, i: usize) {
        if let Some(t) = &self.touched {
            let w = &t[i / 64];
            w.set(w.get() | 1 << (i % 64));
        }
    }

    fn origin(&self) -> IVec3 {
        self.pos * 16
    }

    fn local(&self, p: IVec3) -> Option<usize> {
        let l = p - self.origin();
        (l.cmpge(IVec3::ZERO).all() && l.cmplt(IVec3::splat(16)).all()).then(|| local_index(l))
    }

    /// Writes what `start` puts into this cube, keeping what it brings that is here.
    fn write_start(&mut self, start: &Start) {
        let (c, def, seed) = (self.c, self.def, self.seed);
        write_start(c, def, seed, start, self);
        for e in &start.extras {
            if self.local(e.at.floor().as_ivec3()).is_some() {
                self.generated.extras.push(e.clone());
            }
        }
        let f = &def.features[start.feature];
        if self.local(start.pos).is_some() && f.grid().is_some() {
            self.generated
                .placed
                .push((f.id, start.pos, start.transform.0));
        }
    }

    /// The veins (and other per-cube starts) of feature `fi` that reach into this cube, from it and
    /// the cubes around within their reach.
    fn per_cube(&mut self, dim: u32, fi: usize, biomes: &[u16; 256]) {
        let f = &self.def.features[fi];
        let o = self.origin();
        let reach = match f.shape {
            Shape::Vein { .. } | Shape::Steps(_) => f.vein_reach(),
            _ => f.reach[0].max(f.reach[1]).max(f.reach[2]),
        };
        if o.y > f.y[1].saturating_add(reach) || o.y + 15 < f.y[0].saturating_sub(reach) {
            return;
        }
        // A vein has nothing to do where it could replace none of the states here (air and water,
        // the most of what is generated), and a look costs far less than its veins.
        if matches!(f.shape, Shape::Vein { .. } | Shape::Steps(_)) {
            let blocks = &*self.blocks;
            let assumed = self.assumed;
            let present = self.present.get_or_insert_with(|| {
                let mut v = assumed.to_vec();
                v.push(blocks[0]);
                let mut last = blocks[0];
                for &b in blocks.iter() {
                    if b != last {
                        last = b;
                        if !v.contains(&b) {
                            v.push(b);
                        }
                    }
                }
                v
            });
            if !present
                .iter()
                .any(|&s| f.write.state_in(&self.c.matchers, s).is_some())
            {
                return;
            }
        }
        let n = (reach + 15).div_euclid(16).max(1);
        let pos = self.pos;
        for nz in pos.z - n..=pos.z + n {
            for ny in pos.y - n..=pos.y + n {
                for nx in pos.x - n..=pos.x + n {
                    for v in 0..f.tries() {
                        let h = hash(self.seed ^ f.salt, nx as i64, ny as i64 * 31 + v as i64, nz as i64);
                        let start =
                            IVec3::new(nx * 16 + (h % 16) as i32, ny * 16 + ((h >> 4) % 16) as i32, nz * 16 + ((h >> 8) % 16) as i32);
                        // Starts farther away than they reach never get here.
                        let far = (o - start).max(start - o - IVec3::splat(15)).max_element();
                        if start.y > f.y[1] || start.y < f.y[0] || far > reach {
                            continue;
                        }
                        if weft_noise::unit(hash(h, 7, 7, 7)) >= f.weight(start.y) {
                            continue;
                        }
                        // A vein's cells in this cube, before its biome: a start in a column
                        // round the cube asks the terrain for its biome, and most of the starts
                        // round a cube put nothing in it (chiacraft, lod-ab 11-27: a biome's ores
                        // took 150 s of 640 on workers loading a view). Cells past the cube
                        // `write_cell` left alone anyway.
                        let cells = matches!(f.shape, Shape::Vein { .. } | Shape::Steps(_)).then(|| {
                            let mut cells = vein(f, start, h);
                            cells.retain(|&p| {
                                let l = p - o;
                                l.cmpge(IVec3::ZERO).all() && l.cmplt(IVec3::splat(16)).all()
                            });
                            cells
                        });
                        if cells.as_ref().is_some_and(|c| c.is_empty()) {
                            continue;
                        }
                        if let Some(b) = &f.biome {
                            let l = start - o;
                            let here = l.x >= 0 && l.x < 16 && l.z >= 0 && l.z < 16;
                            let biome = if here {
                                biomes[(l.z * 16 + l.x) as usize] as u32
                            } else {
                                self.def
                                    .column(self.seed, start.x, start.z)
                                    .map_or(0, |c| c.biome)
                            };
                            if !crate::refs::has(b, biome) {
                                continue;
                            }
                        }
                        match f.shape {
                            Shape::Vein { .. } | Shape::Steps(_) => {
                                let c = self.c;
                                for p in cells.unwrap_or_default() {
                                    write_cell(c, f, self, p, h);
                                }
                            }
                            _ => {
                                let t = f.transforms[(h >> 40) as usize % f.transforms.len()];
                                if let Some(s) = make_start(self.c, self.def, dim, self.seed, fi, start, 0, hash(h, 1, 2, 3), t) {
                                    self.write_start(&s);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Places every feature of the dimension into a cube the terrain and generator filled, in order.
pub fn place(
    c: &Content,
    dim: u32,
    seed: u64,
    pos: IVec3,
    blocks: &mut [u32],
    biomes: &mut [u16; 256],
    columns: *const abi::TerrainColumn,
) -> (bool, Generated) {
    place_before(c, dim, seed, pos, blocks, biomes, columns, u32::MAX)
}

#[allow(clippy::too_many_arguments)]
pub fn place_before(
    c: &Content,
    dim: u32,
    seed: u64,
    pos: IVec3,
    blocks: &mut [u32],
    biomes: &mut [u16; 256],
    columns: *const abi::TerrainColumn,
    before: u32,
) -> (bool, Generated) {
    place_range(c, dim, seed, pos, blocks, biomes, columns, before, 0..usize::MAX, None)
}

/// A bit per cell of a cube (`local_index`).
pub type CellBits = [u64; 64];

/// chiacraft (G1, two-phase finishing): `place_before` over the features `range` only (indices in
/// the dimension's order). With `track`, the cells they read or wrote are set in its bits, and its
/// states count as in the cube already (what phase B may put: a later vein that could take one
/// runs as it would with them there).
#[allow(clippy::too_many_arguments)]
pub fn place_range(
    c: &Content,
    dim: u32,
    seed: u64,
    pos: IVec3,
    blocks: &mut [u32],
    biomes: &mut [u16; 256],
    columns: *const abi::TerrainColumn,
    before: u32,
    range: std::ops::Range<usize>,
    track: Option<(&mut CellBits, &[u32])>,
) -> (bool, Generated) {
    let def = &c.dims[dim as usize];
    let mut g = CubeGen::new(c, def, seed, pos, blocks);
    let (touched, assumed) = match track {
        Some((bits, states)) => (Some(bits), states),
        None => (None, &[][..]),
    };
    if touched.is_some() {
        g.touched = Some(std::array::from_fn(|_| std::cell::Cell::new(0)));
    }
    g.assumed = assumed;
    let mut t = std::time::Instant::now();
    let starts =
        (before == u32::MAX && def.features.iter().any(|f| f.grid().is_some())).then(|| column_starts(c, def, dim, seed, pos.x, pos.z));
    feature_time(dim, FEATURE_SLOTS - 1, &mut t);
    let mut phase = None;
    let mut input = Vec::new();
    // chiacraft (finish pool F4): with `core:decoration_fast`, one buffer for every cube-wide
    // feature of the cube instead of a copy of its own each.
    let fast = decoration_fast();
    let mut scratch = Vec::new();
    let mut input_biomes = *biomes;
    for (fi, f) in def
        .features
        .iter()
        .enumerate()
        .take_while(|(_, f)| f.stage < before)
        .skip(range.start)
        .take(range.end.saturating_sub(range.start))
    {
        if phase != Some(f.stage) {
            phase = Some(f.stage);
            if def
                .features
                .iter()
                .any(|g| g.stage == f.stage && matches!(g.spread, Spread::EveryCube(..)))
            {
                input = g.blocks.to_vec();
                input_biomes = *biomes;
            }
        }
        // chiacraft (finish pool F0): whether a cube-wide feature wrote anything, and its own call.
        let (mut wrote, mut own_ns) = (false, 0u64);
        match &f.spread {
            Spread::PerCube { .. } => g.per_cube(dim, fi, biomes),
            Spread::Grid { .. } => {
                let local;
                let sites = match &starts {
                    Some(v) => &**v,
                    None => {
                        local = grid_starts(c, def, dim, seed, fi, pos.x, pos.z);
                        &local
                    }
                };
                for s in sites.iter().filter(|s| s.feature == fi) {
                    g.write_start(s);
                }
            }
            Spread::EveryCube(owner, cb) => {
                let mut owned;
                let blocks = if fast {
                    scratch.clear();
                    scratch.extend_from_slice(&input);
                    &mut scratch
                } else {
                    owned = input.clone();
                    &mut owned
                };
                let mut next_biomes = input_biomes;
                let mut written = [0u64; 64];
                let mut biomes_written = [0u64; 4];
                let snapshot = crate::generation::Snapshot::new(c, dim, seed, f.stage);
                // chiacraft (G1): with tracking on, the callback's reads of this cube are tracked
                // (`ReadCtx::touched`) and so are the cells it writes, below.
                let touched = g.touched.as_ref().map_or(std::ptr::null(), |t| t.as_ptr());
                let read = crate::generation::ReadCtx { snapshot, local: Some((pos, blocks.as_ptr())), plan: None, touched };
                let mut args = abi::GenArgs {
                    source: snapshot.source(&read),
                    written: written.as_mut_ptr(),
                    biomes_written: biomes_written.as_mut_ptr(),
                    seed,
                    cube: pos.to_array().into(),
                    blocks: blocks.as_mut_ptr(),
                    biomes: next_biomes.as_mut_ptr(),
                    dim,
                    columns,
                };
                let called = std::time::Instant::now();
                crate::generation::during(snapshot, || crate::host::invoke(*owner, *cb, &mut args));
                own_ns = called.elapsed().as_nanos() as u64;
                if fast {
                    // The same cells as below, 64 at a time: a run neither written nor changed
                    // (most of a cube, for most features) is passed over with one compare.
                    debug_assert_eq!(input.len(), 64 * written.len());
                    for (k, (old, new)) in input
                        .as_chunks::<64>()
                        .0
                        .iter()
                        .zip(blocks.as_chunks::<64>().0)
                        .enumerate()
                    {
                        if written[k] == 0 && old == new {
                            continue;
                        }
                        for j in 0..64 {
                            if old[j] != new[j] || written[k] & (1 << j) != 0 {
                                g.blocks[k * 64 + j] = new[j];
                                g.touch(k * 64 + j);
                                wrote = true;
                            }
                        }
                    }
                } else {
                    for (i, (&old, &new)) in input.iter().zip(blocks.iter()).enumerate() {
                        if old != new || written[i / 64] & (1 << (i % 64)) != 0 {
                            g.blocks[i] = new;
                            g.touch(i);
                            wrote = true;
                        }
                    }
                }
                for (i, (&old, &new)) in input_biomes.iter().zip(&next_biomes).enumerate() {
                    if old != new || biomes_written[i / 64] & (1 << (i % 64)) != 0 {
                        biomes[i] = new;
                    }
                }
                g.changed = true;
                g.present = None;
            }
        }
        feature_calls(dim, fi, t.elapsed().as_nanos() as u64, wrote, own_ns);
        feature_time(dim, fi, &mut t);
    }
    if let (Some(out), Some(t)) = (touched, &g.touched) {
        for (o, w) in out.iter_mut().zip(t) {
            *o = w.get();
        }
    }
    (g.changed, g.generated)
}

/// chiacraft (G1, two-phase finishing): a dimension's leading buried-only features (`buried`).
#[derive(Default)]
pub struct Buried {
    /// How many: 0 none.
    pub n: usize,
    /// The states they may put (what phase B may add: `place_range`'s assumed states).
    pub puts: Vec<u32>,
    /// By state: whether one of them may replace it. A cube with none of these is the same after
    /// them, so it is finished in one phase.
    pub takes: Vec<bool>,
}

/// chiacraft (G1, two-phase finishing): how many of dimension `dim`'s first features only ever
/// touch buried cells, so a cube may be shown before them and get them later (phase B): ore veins
/// placed per cube whose blocks and what they replace are never air or a liquid. A later feature
/// that runs a mod's code over the whole cube (`Spread::EveryCube`) is tracked like the rest: the
/// cells of the cube its callback reads (`ReadCtx::touched`) or writes. 0: none.
pub fn buried_prefix(c: &Content, dim: u32) -> usize {
    buried(c, dim).n
}

/// `buried_prefix` with what those features put and replace, worked out once per dimension.
pub fn buried(c: &Content, dim: u32) -> &Buried {
    let def = &c.dims[dim as usize];
    def.buried.get_or_init(|| {
        let open = |s: u32| s == AIR || c.states.get(s as usize).is_some_and(|i| i.liquid.is_some());
        let opens: Vec<u32> = (0..c.states.len() as u32).filter(|&s| open(s)).collect();
        let takes_open = |m: u32| opens.iter().any(|&s| c.matchers.has(m, s));
        let buried = |f: &FeatureDef| {
            matches!(f.spread, Spread::PerCube { .. })
                && matches!(f.shape, Shape::Vein { .. })
                && f.write.replaces.is_some_and(|r| !takes_open(r))
                && !open(f.write.block)
                && f.write
                    .variants
                    .iter()
                    .all(|&(m, s)| !takes_open(m) && !open(s))
        };
        let n = def.features.iter().take_while(|f| buried(f)).count();
        let firsts = &def.features[..n];
        let mut puts: Vec<u32> = firsts
            .iter()
            .flat_map(|f| std::iter::once(f.write.block).chain(f.write.variants.iter().map(|v| v.1)))
            .collect();
        puts.sort_unstable();
        puts.dedup();
        let takes: Vec<bool> = (0..c.states.len() as u32)
            .map(|s| {
                firsts
                    .iter()
                    .any(|f| f.write.state_in(&c.matchers, s).is_some())
            })
            .collect();
        log::info!(
            target: "load",
            "two-phase finishing in {}: {n} buried features of {} put in later, {} states they replace",
            def.name,
            def.features.len(),
            takes.iter().filter(|&&t| t).count()
        );
        Buried { n, puts, takes }
    })
}

/// chiacraft (G2, GPU ores): how many of dimension `dim`'s first features the GPU puts into the
/// cubes it makes (`terrain.wgsl` `ores`), right after their blocks: buried ore veins
/// (`buried_prefix`) placed per cube as random walks, in every biome, with one block and no
/// variants, none taking a block one before it puts, at most `GPU_ORES_MAX`, in a dimension with
/// no generator of a mod's (it runs between the blocks and the features). The CPU goes on from the
/// next one. Placing one again changes nothing (its cells are
/// its block already, or another's that it does not take, or left out by the same hash), so a cube
/// placed whole on the CPU comes out the same.
pub fn gpu_ores(c: &Content, dim: u32) -> usize {
    static N: std::sync::OnceLock<Vec<usize>> = std::sync::OnceLock::new();
    N.get_or_init(|| {
        (0..c.dims.len() as u32)
            .map(|d| {
                let def = &c.dims[d as usize];
                if def.generator.is_some() || def.builtin.is_some() {
                    return 0;
                }
                // The GPU marks every one's cells against the blocks as generated and a cell takes
                // the first one's block: exact while none takes a block one before it puts.
                let mut puts: Vec<u32> = Vec::new();
                let n = def.features[..buried_prefix(c, d)]
                    .iter()
                    .take(GPU_ORES_MAX)
                    .take_while(|f| {
                        let ok = f.biome.is_none()
                            && f.write.variants.is_empty()
                            && matches!(f.spread, Spread::PerCube { .. })
                            && matches!(f.shape, Shape::Vein { kind: abi::vein_shape::WALK, .. })
                            && ore_weights(f).is_some()
                            && puts
                                .iter()
                                .all(|&s| f.write.state_in(&c.matchers, s).is_none());
                        puts.push(f.write.block);
                        ok
                    })
                    .count();
                if n > 0 {
                    log::info!(
                        target: "load",
                        "GPU ores in {}: {}",
                        def.name,
                        def.features[..n]
                            .iter()
                            .map(|f| f.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                }
                n
            })
            .collect()
    })
    .get(dim as usize)
    .copied()
    .unwrap_or(0)
}

/// At most this many ores on the GPU (`terrain.wgsl` `ore_marks`, a bit per cell each).
const GPU_ORES_MAX: usize = 8;

/// The least integer over `w` * 2^53: `weft_noise::unit(h) < w` exactly when `h >> 11` is under it.
fn unit_threshold(w: f64) -> u64 {
    (w.clamp(0.0, 1.0) * (1u64 << 53) as f64).ceil() as u64
}

/// A GPU ore's keep thresholds by start height (`weight`), from its lowest start y up: `Some(None)`
/// when every start is kept, `None` when its heights span too many to list.
fn ore_weights(f: &FeatureDef) -> Option<Option<Vec<u64>>> {
    if f.y[0] > f.y[1] {
        return Some(None);
    }
    let Spread::PerCube { curve, .. } = f.spread else { return None };
    let half = (f.y[1] as f64 - f.y[0] as f64) / 2.0;
    if half <= 0.0 || curve == abi::height_curve::UNIFORM {
        return Some(None);
    }
    if f.y[1] as i64 - f.y[0] as i64 > 4096 {
        return None;
    }
    Some(Some(
        (f.y[0]..=f.y[1])
            .map(|y| unit_threshold(f.weight(y)))
            .collect(),
    ))
}

/// The description words of dimension `dim`'s GPU ores (`gpu_ores`) for world `seed`: their
/// records (`words::ORE`), then the bits of what each replaces and its keep thresholds. `at` is
/// where the first record goes in the description.
pub fn gpu_ore_words(c: &Content, dim: u32, seed: u64, at: usize) -> Vec<i32> {
    use crate::gpu_layout::terrain::words;
    let def = &c.dims[dim as usize];
    let n = gpu_ores(c, dim);
    let rw = words::ORE as usize;
    let mut w = vec![0i32; n * rw];
    let split = |v: u64| [v as u32 as i32, (v >> 32) as u32 as i32];
    for (i, f) in def.features[..n].iter().enumerate() {
        let Shape::Vein { size, .. } = f.shape else { unreachable!() };
        let reach = f.vein_reach();
        let takes = at + w.len();
        let states = c.states.len();
        let mut bits = vec![0u32; states.div_ceil(32)];
        for s in 0..states as u32 {
            if f.write.state_in(&c.matchers, s).is_some() {
                bits[s as usize / 32] |= 1 << (s % 32);
            }
        }
        w.extend(bits.iter().map(|&b| b as i32));
        let weights = match ore_weights(f).flatten() {
            Some(t) => {
                let o = (at + w.len()) as i32;
                w.extend(t.iter().flat_map(|&v| split(v)));
                o
            }
            None => -1,
        };
        let seed = split(seed ^ f.salt);
        let exposed = split(if f.write.exposed > 0.0 { unit_threshold(f.write.exposed as f64) } else { 0 });
        let record = [
            f.tries() as i32,
            f.y[0],
            f.y[1],
            f.y[0].saturating_sub(reach),
            f.y[1].saturating_add(reach),
            reach,
            size as i32,
            seed[0],
            seed[1],
            exposed[0],
            exposed[1],
            f.write.block as i32,
            takes as i32,
            weights,
        ];
        w[i * rw..(i + 1) * rw].copy_from_slice(&record);
    }
    w
}

/// Generation time by feature, in ns summed over the workers, per dimension (the first four):
/// the last slot is working out a column's grid starts (`column_starts`). lod-ab's profile, on
/// the `load` channel.
pub const FEATURE_SLOTS: usize = 256;
pub static FEATURE_NS: [[std::sync::atomic::AtomicU64; FEATURE_SLOTS]; 4] =
    [const { [const { std::sync::atomic::AtomicU64::new(0) }; FEATURE_SLOTS] }; 4];

fn feature_time(dim: u32, fi: usize, t: &mut std::time::Instant) {
    let now = std::time::Instant::now();
    if let Some(slots) = FEATURE_NS.get(dim as usize) {
        slots[fi.min(FEATURE_SLOTS - 1)].fetch_add((now - *t).as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
    }
    *t = now;
}

/// chiacraft (finish pool F4, 12-02): `core:decoration_fast` (off as before), read once.
fn decoration_fast() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::try_by_name("core:decoration_fast").is_some_and(|id| crate::config::get(id) != 0.0))
}

/// chiacraft (finish pool F0, 12-02): per dimension and feature, its calls; of a cube-wide feature
/// (decorations), the calls that wrote a block, their time, and the time in its own code (the rest
/// is the engine's copy and compare round it). Read by `feature_calls_line`, on the `load` channel.
static FEATURE_CALLS: [[[std::sync::atomic::AtomicU64; 4]; FEATURE_SLOTS]; 4] =
    [const { [const { [const { std::sync::atomic::AtomicU64::new(0) }; 4] }; FEATURE_SLOTS] }; 4];

fn feature_calls(dim: u32, fi: usize, ns: u64, wrote: bool, own_ns: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    let Some(slots) = FEATURE_CALLS.get(dim as usize) else { return };
    let s = &slots[fi.min(FEATURE_SLOTS - 1)];
    s[0].fetch_add(1, Relaxed);
    if wrote {
        s[1].fetch_add(1, Relaxed);
        s[2].fetch_add(ns, Relaxed);
    }
    s[3].fetch_add(own_ns, Relaxed);
}

/// The calls of dimension `dim`'s `n` costliest features so far (`FEATURE_CALLS`): for each, its
/// calls, those that wrote a block, the microseconds of a call and of a writing call, and the
/// share of its time in its own code.
pub fn feature_calls_line(c: &Content, dim: u32, n: usize) -> String {
    use std::sync::atomic::Ordering::Relaxed;
    let (Some(slots), Some(times)) = (FEATURE_CALLS.get(dim as usize), FEATURE_NS.get(dim as usize)) else { return String::new() };
    let names = &c.dims[dim as usize].features;
    let mut v: Vec<(usize, u64)> = (0..FEATURE_SLOTS - 1)
        .map(|i| (i, times[i].load(Relaxed)))
        .filter(|&(i, ns)| ns > 0 && slots[i][0].load(Relaxed) > 0)
        .collect();
    v.sort_by_key(|a| std::cmp::Reverse(a.1));
    v.truncate(n);
    v.iter()
        .map(|&(i, ns)| {
            let s = &slots[i];
            let (calls, wrote, wrote_ns, own) = (s[0].load(Relaxed), s[1].load(Relaxed), s[2].load(Relaxed), s[3].load(Relaxed));
            let name = names
                .get(i)
                .map_or_else(|| format!("#{i}"), |f| f.name.clone());
            format!(
                "{name} {calls} calls {:.1} us, {wrote} wrote {:.1} us, own code {:.0} %",
                ns as f64 / calls as f64 / 1e3,
                wrote_ns as f64 / wrote.max(1) as f64 / 1e3,
                own as f64 * 100.0 / ns as f64
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// The costliest features of dimension `dim` so far: (name, seconds summed over the workers).
pub fn feature_costs(c: &Content, dim: u32, n: usize) -> Vec<(String, f64)> {
    let Some(slots) = FEATURE_NS.get(dim as usize) else { return Vec::new() };
    let names = &c.dims[dim as usize].features;
    let mut v: Vec<(String, f64)> = slots
        .iter()
        .enumerate()
        .map(|(i, ns)| {
            let name = if i == FEATURE_SLOTS - 1 {
                "(grid starts)".to_string()
            } else {
                names
                    .get(i)
                    .map_or_else(|| format!("#{i}"), |f| f.name.clone())
            };
            (name, ns.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e9)
        })
        .filter(|(_, s)| *s > 0.0)
        .collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1));
    v.truncate(n);
    v
}

/// Whether a feature on a grid stands within its reach of column (`x`, `z`): spawn search keeps
/// players out of trees.
pub fn stands_near(c: &Content, def: &DimensionDef, dim: u32, seed: u64, x: i32, z: i32) -> bool {
    def.features.iter().any(|f| {
        let Some(spacing) = f.grid() else { return false };
        let r = f.reach[0].max(1);
        let cells = |v: i32| (v - r).div_euclid(spacing)..=(v + r).div_euclid(spacing);
        cells(z).any(|cz| {
            cells(x).any(|cx| grid_site(c, def, dim, f, seed, (cx, cz)).is_some_and(|(p, ..)| (p.x - x).abs() <= r && (p.z - z).abs() <= r))
        })
    })
}

/// The nearest start of feature `name` within `radius` of `pos`, generated yet or not.
pub fn nearest(c: &Content, dim: u32, seed: u64, name: &str, pos: IVec3, radius: i32) -> Option<IVec3> {
    let def = &c.dims[dim as usize];
    let fi = def.features.iter().position(|f| f.name == name)?;
    let spacing = def.features[fi].grid()?;
    let cells = |v: i32| (v - radius).div_euclid(spacing)..=(v + radius).div_euclid(spacing);
    let mut best: Option<IVec3> = None;
    for cz in cells(pos.z) {
        for cx in cells(pos.x) {
            if let Some(s) = start_at(c, def, dim, seed, fi, (cx, cz)) {
                let d = |p: IVec3| (p - pos).with_y(0).as_vec3().length();
                if d(s.pos) <= radius as f32 && best.is_none_or(|b| d(s.pos) < d(b)) {
                    best = Some(s.pos);
                }
            }
        }
    }
    best
}

/// Sample the shape a distant grid feature places relative to its start.
pub(crate) fn sample(
    snapshot: crate::generation::Snapshot<'_>,
    fi: usize,
    pos: IVec3,
    biome: u32,
    random: u64,
    transform: Transform,
) -> Vec<(IVec3, u32)> {
    let Some(s) = make_start(snapshot.c, snapshot.def(), snapshot.dim, snapshot.seed, fi, pos, biome, random, transform) else {
        return Vec::new();
    };
    s.lod_blocks(snapshot)
        .iter()
        .map(|&(at, state)| (at - pos, state))
        .collect()
}

#[cfg(test)]
mod gpu_ore_tests {
    /// chiacraft (G2): the GPU's integer test for `weft_noise::unit(h) < w` agrees with the f64 one.
    #[test]
    fn unit_threshold_is_exact() {
        let mut r = weft_noise::Rng(7);
        for w in [0.0, 1e-9, 0.25, 0.5, 1.0 / 3.0, 0.999_999, 1.0] {
            let t = super::unit_threshold(w);
            for _ in 0..10_000 {
                let h = r.next();
                assert_eq!(weft_noise::unit(h) < w, (h >> 11) < t, "w {w} h {h:#x}");
            }
            // At the edge itself.
            for q in [t.saturating_sub(1), t] {
                let h = q << 11;
                assert_eq!(weft_noise::unit(h) < w, (h >> 11) < t, "w {w} edge {q}");
            }
        }
    }
}
