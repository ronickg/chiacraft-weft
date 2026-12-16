//! Terrain made on the GPU (`shaders/terrain.wgsl`, its layout in `gpu_layout::terrain`): the dimension's terrain description and a
//! batch of cube positions go up, blocks, biomes and columns come back a couple of frames later,
//! and the rest of generation (the dimension's generator, trees, ores, structures, light) is
//! finished on the CPU workers. Integer math only on both sides, so a cube is the same bits
//! whoever made it (`core:terrain_check` compares every one).

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use weft_abi::entry_kind as entries;

use crossbeam_channel::{Receiver, Sender};
use glam::IVec3;
use weft_abi::{TerrainColumn, expr as ek};
use weft_noise::fixed::seed32;
use weft_render::{Backend, BufferId, Cmd, CommandList, ComputeDesc, PipelineId, usage};

use crate::content::{Content, content};
use crate::server::area::{self, AreaFill};
use crate::server::terrain::Expr;
use crate::world::Cube;

use crate::gpu_layout::terrain::{self as layout, binding, d, words};

const OUT_WORDS: usize = words::OUT as usize;
/// chiacraft: a cube column's columns, made once per batch for all its cubes (`terrain.wgsl` `columns`).
const COLUMN_WORDS: usize = words::COLUMN as usize;
/// chiacraft: per CPU-made feature and cube, its heights at the 256 columns and 25 corners.
const CUSTOM_WORDS: usize = words::CUSTOM as usize;
/// Cubes per frame at most.
const BATCH: usize = 4096;
/// Distant terrain tiles per frame at most (`lod`).
const LOD_BATCH: usize = 64;
/// chiacraft (gpu-land tiles): the same with base's land made on the GPU: each sample runs the
/// whole landform there, so fewer a frame keep the frame's GPU time down.
const LOD_LAND_BATCH: usize = 4;

pub static GPU_CUBES: AtomicU64 = AtomicU64::new(0);
pub static GPU_MISMATCHES: AtomicU64 = AtomicU64::new(0);
/// chiacraft (compiled-terrain, 12-06): jobs asked with another description's layout, made on the CPU.
pub static STALE_JOBS: AtomicU64 = AtomicU64::new(0);

/// A cube for the GPU, with the heights of the features made on the CPU (mods' code runs here).
// tile-key: skip (cube requests)
pub struct Job {
    pub(super) ticket: Option<super::streaming::Ticket>,
    pub epoch: u64,
    pub dim: u32,
    pub seed: u64,
    pub pos: IVec3,
    pub custom: Arc<Vec<i32>>,
    /// chiacraft (gpu-land): the tables the GPU landform reads for its cube column
    /// (`GpuLand::tables`); empty when there is none.
    pub land: Arc<Vec<i32>>,
    pub edits: Arc<Vec<AreaFill>>,
    pub done: Sender<super::terrain::Made>,
}
// tile-key: end skip

/// What `terrain.wgsl` reads for dimension `dim`, and the indices of the features made on the
/// CPU (chiacraft, `Feature::custom`: mods' code; their heights go up with each job); `None` when
/// the GPU cannot make it.
pub fn describe(c: &Content, dim: u32, seed: u64) -> Option<(Vec<i32>, Vec<usize>)> {
    describe_with(c, dim, seed, false).map(|(w, custom, _)| (w, custom))
}

/// chiacraft (gpu-land tiles): `describe` for distant tiles: with `core:gpu_land_tiles`, the GPU
/// landform made on the GPU from each sample's tables in lod tiles; its CPU-made heights stay
/// among the custom ones, for far tiles (made from them, `land_mode` 0: gl8, far tiles' samples
/// 32+ blocks apart each took a table of its own, their custom stage 122/697 -> 595/3646 ms) and
/// for `core:terrain_check` to compare (`tile_custom` leaves them 0 in lod tiles otherwise).
pub fn describe_tiles(c: &Content, dim: u32, seed: u64) -> Option<(Vec<i32>, Vec<usize>, Option<usize>)> {
    let d = describe_both(c, dim, seed, gpu_land_tiles_on(), true);
    if gpu_land_tiles_on() {
        log::info!(
            "GPU land tiles, dimension {dim}: {}",
            if d.as_ref().is_some_and(|d| d.2.is_some()) { "on" } else { "off, the shader has no GPU landform yet" }
        );
    }
    d
}

/// chiacraft (gpu-land tiles): the `params.land` of a distant tile's dispatch: 0 no GPU landform,
/// 2 each sample's tables, 3 the same compared with its CPU-made heights (`terrain.wgsl`
/// `column_at`).
pub fn land_mode(land: bool) -> u32 {
    match (land, checking()) {
        (false, _) => 0,
        (true, false) => 2,
        (true, true) => 3,
    }
}

/// `describe`, chiacraft (gpu-land): with `land`, the first CPU landform that has a GPU twin
/// (`Feature::gpu`) is made on the GPU (its feature record's last word 0, not among the CPU-made
/// ones) when the shader took its WGSL (`land_ready`); its index is the third value.
pub fn describe_with(c: &Content, dim: u32, seed: u64, land: bool) -> Option<(Vec<i32>, Vec<usize>, Option<usize>)> {
    describe_both(c, dim, seed, land, false)
}

/// `describe_with`; with `keep_cpu`, the GPU landform's CPU-made heights stay among the custom
/// ones too (its record's slot and last word both set).
fn describe_both(c: &Content, dim: u32, seed: u64, land: bool, keep_cpu: bool) -> Option<(Vec<i32>, Vec<usize>, Option<usize>)> {
    let def = &c.dims[dim as usize];
    let t = def.terrain.as_ref().filter(|_| def.builtin.is_none())?;
    if c.states.len() > 65536 {
        return None;
    }
    let mut w = vec![0i32; d::LEN as usize];
    let mut put = |at: u32, v: i32| w[at as usize] = v;
    put(d::STONE, t.stone as i32);
    put(d::BASE, t.base);
    put(d::CONT_SCALE, t.continent_scale);
    if let Some((level, water)) = t.sea {
        put(d::HAS_SEA, 1);
        put(d::SEA, level);
        put(d::WATER, water as i32);
    }
    if let Some(caves) = &t.caves {
        put(d::HAS_CAVES, 1);
        put(d::LAVA, caves.lava as i32);
        put(d::LAVA_FROM, caves.lava_from);
        put(d::LAVA_TO, caves.lava_to);
    }
    put(d::FIELDS, t.fields.len() as i32);
    put(d::FEATURES, t.features.len() as i32);
    put(d::RULES, t.rules.len() as i32);
    put(d::CAVE_BIOMES, t.cave_biomes.len() as i32);
    for (i, (_, salt)) in layout::SEEDS.iter().enumerate() {
        put(d::SEEDS + i as u32, seed32(seed, *salt) as i32);
    }
    // The records of fields, features and rules; their steps and conditions go after them.
    w[d::FIELD_OFF as usize] = w.len() as i32;
    let at = w.len();
    let fw = words::FIELD as usize;
    w.resize(at + t.fields.len() * fw, 0);
    for (i, f) in t.fields.iter().enumerate() {
        let (start, len) = steps(&mut w, &f.expr, seed);
        w[at + i * fw..at + (i + 1) * fw].copy_from_slice(&[start, len]);
    }
    w[d::FEAT_OFF as usize] = w.len() as i32;
    let at = w.len();
    let fw = words::FEATURE as usize;
    w.resize(at + t.features.len() * fw, 0);
    let mut custom = Vec::new();
    let on_gpu = land
        .then(|| t.features.iter().position(|f| f.gpu.is_some()))
        .flatten()
        .filter(|_| land_ready());
    for (i, f) in t.features.iter().enumerate() {
        let (height, mask) = (steps(&mut w, &f.height, seed), f.mask.as_ref().map_or((0, 0), |m| steps(&mut w, m, seed)));
        let slot = if f.custom.is_some() && (on_gpu != Some(i) || keep_cpu) {
            custom.push(i);
            custom.len() as i32 - 1
        } else {
            -1
        };
        let gpu = if on_gpu == Some(i) { 0 } else { -1 };
        w[at + i * fw..at + (i + 1) * fw].copy_from_slice(&[height.0, height.1, mask.0, mask.1, slot, gpu]);
    }
    w[d::RULE_OFF as usize] = w.len() as i32;
    let at = w.len();
    let rw = words::RULE as usize;
    w.resize(at + t.rules.len() * rw, 0);
    let opt = |v: Option<u32>| v.map_or(-1, |v| v as i32);
    for (i, r) in t.rules.iter().enumerate() {
        let conditions = w.len() as i32;
        for c in &r.ranges {
            w.extend_from_slice(&[c.field as i32, c.lo, c.hi, c.per_block, c.from]);
        }
        let under = r.under.map_or((-1, 0), |(b, n)| (b as i32, n));
        let deep = r.deep_top.map_or((-1, 0), |(b, y)| (b as i32, y));
        let bare = r.bare_above.map_or((0, 0), |y| (1, y));
        let rule: [i32; words::RULE as usize] = [
            r.biome as i32,
            r.height.0,
            r.height.1,
            conditions,
            r.ranges.len() as i32,
            opt(r.top),
            opt(r.filler),
            r.depth,
            under.0,
            under.1,
            deep.0,
            deep.1,
            opt(r.ice),
            bare.0,
            bare.1,
        ];
        w[at + i * rw..at + (i + 1) * rw].copy_from_slice(&rule);
    }
    w[d::CAVE_OFF as usize] = w.len() as i32;
    for (k, b) in t.cave_biomes.iter().enumerate() {
        let cave: [i32; words::CAVE as usize] =
            [b.biome as i32, b.depth, b.size, b.threshold, seed32(seed, weft_noise::fixed::salt::CAVE_BIOME ^ k as u64) as i32];
        w.extend_from_slice(&cave);
    }
    // chiacraft (G2): the ores the GPU puts after the blocks.
    let ores = gpu_ores(c, dim);
    w[d::ORES as usize] = ores as i32;
    w[d::ORE_OFF as usize] = w.len() as i32;
    if ores > 0 {
        let at = w.len();
        w.extend(crate::features::gpu_ore_words(c, dim, seed, at));
    }
    Some((w, custom, on_gpu))
}

/// chiacraft (gpu-land): `core:gpu_land`, read once.
pub fn gpu_land_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::by_name("core:gpu_land").is_some_and(|id| crate::config::get(id) != 0.0))
}

/// chiacraft (G2): how many of dimension `dim`'s first features the GPU puts into its cubes
/// (`features::gpu_ores`; 0 with `core:terrain_gpu_ores` off, read once).
pub fn gpu_ores(c: &Content, dim: u32) -> usize {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = *ON.get_or_init(|| crate::config::by_name("core:terrain_gpu_ores").is_some_and(|id| crate::config::get(id) != 0.0));
    if on { crate::features::gpu_ores(c, dim) } else { 0 }
}

/// chiacraft (gpu-land tiles): `core:gpu_land_tiles`, read once.
pub fn gpu_land_tiles_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::by_name("core:gpu_land_tiles").is_some_and(|id| crate::config::get(id) != 0.0))
}

/// chiacraft (gpu-land): set once the terrain shader compiled with the GPU landforms' WGSL.
static LAND_READY: AtomicBool = AtomicBool::new(false);

pub(in crate::client) fn land_ready() -> bool {
    LAND_READY.load(Ordering::Relaxed)
}

/// chiacraft (gpu-land): the GPU landform's WGSL (the first dimension's that has one) and the
/// entry the shader's `gpu_landform` calls; a stub returning 0 when there is none (or no content
/// yet: the title screen's precompile).
fn land_wgsl() -> (String, bool) {
    let land = crate::content::try_content().and_then(|c| {
        c.dims
            .iter()
            .filter_map(|d| d.terrain.as_ref())
            .flat_map(|t| t.features.iter())
            .find_map(|f| f.gpu.clone())
    });
    match land.filter(|_| gpu_land_on() || gpu_land_tiles_on()) {
        Some(g) => (
            format!(
                "{}\nfn gpu_landform(x: i32, z: i32, below: i32, t: u32) -> i32 {{\n    return {}(x, z, below, t);\n}}\n",
                g.source, g.entry
            ),
            true,
        ),
        None => (land_wgsl_stub(), false),
    }
}

/// chiacraft (Weft perf): whether any dimension's terrain has an `ERODE` step, the shader's
/// `TERRAIN_ERODE`. Its `erode` is the biggest case of `eval`, inlined at every call, so a shader
/// built for content without one leaves it out of the compile (the GPU's terrain is the same).
/// With no content yet, kept in.
fn erode_used() -> bool {
    crate::content::try_content().is_none_or(|c| {
        let has = |e: &Expr| e.0.iter().any(|s| s.kind == ek::ERODE);
        c.dims.iter().filter_map(|d| d.terrain.as_ref()).any(|t| {
            t.fields.iter().any(|f| has(&f.expr))
                || t.features
                    .iter()
                    .any(|f| has(&f.height) || f.mask.as_ref().is_some_and(has))
        })
    })
}

/// chiacraft (Weft perf): the `TERRAIN_ERODE` line put after the prelude.
pub(crate) fn erode_wgsl(used: bool) -> String {
    format!("const TERRAIN_ERODE: bool = {used};\n")
}

pub(crate) fn land_wgsl_stub() -> String {
    "fn gpu_landform(x: i32, z: i32, below: i32, t: u32) -> i32 {\n    return 0;\n}\n".to_string()
}

/// chiacraft (gpu-land): the tables the GPU landform `fi` of dimension `dim` reads for cube column
/// (`x`, `z`): its 256 columns and the cave corners (all inside it, and its +X/+Z edge).
pub fn land_tables(c: &Content, dim: u32, seed: u64, x: i32, z: i32, fi: usize) -> Arc<Vec<i32>> {
    let Some(t) = c.dims[dim as usize].terrain.as_ref() else { return Arc::new(Vec::new()) };
    let Some(g) = t.features.get(fi).and_then(|f| f.gpu.as_ref()) else { return Arc::new(Vec::new()) };
    Arc::new(g.tables(&t.fields(seed), [x * 16, z * 16, x * 16 + 16, z * 16 + 16]))
}

/// chiacraft: heights of the CPU-made features `custom` at the columns and corners of cube column
/// (`x`, `z`), for its jobs.
pub fn custom_heights(c: &Content, dim: u32, seed: u64, x: i32, z: i32, custom: &[usize]) -> Arc<Vec<i32>> {
    let def = &c.dims[dim as usize];
    def.custom_cache.get(seed, x, z, || {
        let Some(t) = def.terrain.as_ref() else { return Vec::new() };
        let f = t.fields(seed);
        let (ox, oz) = (x * 16, z * 16);
        // chiacraft (far-g4a): each feature's points in one call (`Feature::heights_at`).
        let (mut xs, mut zs) = (Vec::with_capacity(CUSTOM_WORDS), Vec::with_capacity(CUSTOM_WORDS));
        for ci in 0..CUSTOM_WORDS as i32 {
            let (x, z) = if ci < 256 { (ox + ci % 16, oz + ci / 16) } else { (ox + (ci - 256) % 5 * 4, oz + (ci - 256) / 5 * 4) };
            xs.push(x * 16);
            zs.push(z * 16);
        }
        let mut out = vec![0; custom.len() * CUSTOM_WORDS];
        for (k, &i) in custom.iter().enumerate() {
            let part = &mut out[k * CUSTOM_WORDS..(k + 1) * CUSTOM_WORDS];
            t.features[i].heights_at(&f, &xs, &zs, part);
            check_batch(&t.features[i], &f, &xs, &zs, part);
        }
        out
    })
}

/// chiacraft (far-g4a): with `core:terrain_check` on, a batch's heights against one call a
/// point's; differences are logged.
fn check_batch(feature: &crate::server::terrain::Feature, f: &weft_noise::fixed::Fields, xs: &[i32], zs: &[i32], got: &[i32]) {
    if !checking() {
        return;
    }
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static BATCHES: AtomicU64 = AtomicU64::new(0);
    static POINTS: AtomicU64 = AtomicU64::new(0);
    static DIFFER: AtomicU64 = AtomicU64::new(0);
    let differ = (0..got.len())
        .filter(|&i| feature.height_at(f, xs[i], zs[i]) != got[i])
        .count();
    let points = POINTS.fetch_add(got.len() as u64, Relaxed) + got.len() as u64;
    let total = DIFFER.fetch_add(differ as u64, Relaxed) + differ as u64;
    if differ > 0 {
        log::warn!("terrain check: {differ} of {} custom heights of {} differ from one call a point", got.len(), feature.name);
    }
    // A running tally, so a clean run shows the check ran (not only its silence).
    if BATCHES.fetch_add(1, Relaxed) % 500 == 0 {
        log::info!("terrain check: {points} batched custom heights compared so far, {total} differ");
    }
}

/// chiacraft: words per CPU-made feature in a distant tile's job (`terrain.wgsl` `lod_job`): its
/// samples', then its cave corners'.
pub const LOD_CUSTOM_WORDS: usize = (layout::lod::SAMPLES + layout::lod::CUSTOM_CORNERS * layout::lod::CUSTOM_CORNERS) as usize;

/// chiacraft: heights of the CPU-made features `custom` at distant tile `(origin, level)`'s samples
/// and, below level 3 where its caves read them, its cave corners (`terrain.wgsl` `lod`); far
/// tiles (`far`, `lod_far`) only at their `far_lod::SAMPLES`. Empty when there are none.
///
/// chiacraft (gpu-land tiles): with `land` (the tile terrain's GPU landform, `describe_tiles`),
/// after them a word per such point (as many as the heights of one feature) holding where its
/// group's tables start (from the first word after those), then the tables (`tile_land_tables`).
pub fn tile_custom(
    c: &Content,
    dim: u32,
    seed: u64,
    origin: glam::IVec2,
    level: u32,
    far: bool,
    prefilter: bool,
    custom: &[usize],
    land: Option<usize>,
) -> Vec<i32> {
    if custom.is_empty() && land.is_none() {
        return Vec::new();
    }
    let def = &c.dims[dim as usize];
    let Some(t) = def.terrain.as_ref() else { return Vec::new() };
    let f = t.fields(seed);
    let s = 1i32 << level;
    // Far tiles are made from the land's CPU heights (`describe_tiles`); lod tiles from the GPU's,
    // so there those are only made under `core:terrain_check`, to compare.
    let land = if far { None } else { land };
    let skip = land.filter(|_| !checking());
    // chiacraft (far-g4a): the points first, then each feature's heights at all of them in one
    // call (`Feature::heights_at`); the same words in the same order as one call a point.
    let mut points: Vec<(i32, i32)> = Vec::new();
    // Where the cave corners are not asked (level 3 and up), their words stay 0.
    let words;
    if far {
        let side = layout::far_lod::SIDE as i32;
        for k in 0..side * side {
            points.push((origin.x + (k % side - 1) * s, origin.y + (k / side - 1) * s));
        }
        words = points.len();
    } else {
        let (side, border) = (layout::lod::SIDE as i32, layout::lod::BORDER as i32);
        let corners = layout::lod::CUSTOM_CORNERS as i32;
        let corner0 = (origin - glam::IVec2::splat(border * s) + glam::IVec2::splat(s / 2)) >> 2i32;
        for k in 0..side * side {
            points.push((origin.x + (k % side - border) * s + s / 2, origin.y + (k / side - border) * s + s / 2));
        }
        if t.caves.is_some() && s < 8 {
            for k in 0..corners * corners {
                points.push(((corner0.x + k % corners) * 4, (corner0.y + k / corners) * 4));
            }
        } else if prefilter {
            // chiacraft (lod-morph, `lod::prefilter`): the cells' corners, `SIDE + 1` a side (at
            // level 2 with caves the cave corners above are these same points).
            let n = side + 1;
            for k in 0..n * n {
                points.push((origin.x + (k % n - border) * s, origin.y + (k / n - border) * s));
            }
        }
        words = LOD_CUSTOM_WORDS;
    }
    let asked = points.len();
    let xs: Vec<i32> = points.iter().map(|p| p.0 * 16).collect();
    let zs: Vec<i32> = points.iter().map(|p| p.1 * 16).collect();
    let mut out = vec![0; custom.len() * words];
    for (k, &i) in custom.iter().enumerate() {
        if skip == Some(i) {
            continue;
        }
        let part = &mut out[k * words..k * words + asked];
        t.features[i].heights_at(&f, &xs, &zs, part);
        check_batch(&t.features[i], &f, &xs, &zs, part);
    }
    if let Some(g) = land
        .and_then(|i| t.features.get(i))
        .and_then(|f| f.gpu.as_ref())
    {
        tile_land_tables(g, &f, &points, s, words, &mut out);
    }
    out
}

/// chiacraft (gpu-land tiles): a tile job's words after its first four (`len` of them, from
/// `at`) from its `custom` (`tile_custom`): the CPU-made heights and its last `land` words (one
/// per point, where its group's table starts) as they are; the tables after them appended to
/// `jobs`, each land word made to point at its table there.
pub(in crate::client) fn place_job(jobs: &mut Vec<i32>, at: usize, len: usize, land: usize, custom: &[i32]) {
    if custom.len() < len {
        // No heights made (a tile with no CPU-made features): zeros, and no land (-1).
        if custom.len() == len - land {
            jobs[at..at + custom.len()].copy_from_slice(custom);
        }
        jobs[at + len - land..at + len].fill(-1);
        return;
    }
    jobs[at..at + len].copy_from_slice(&custom[..len]);
    let base = jobs.len() as i32;
    jobs.extend_from_slice(&custom[len..]);
    for w in &mut jobs[at + len - land..at + len] {
        if *w >= 0 {
            *w += base;
        }
    }
}

/// chiacraft (gpu-land tiles, `core:terrain_check`): tiles of `kind` checked, `differ` of `n`
/// with a sample whose GPU landform differed from its CPU-made height; a running tally logged.
pub(in crate::client) fn count_tile_checks(kind: &str, differ: usize, n: usize) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static TILES: AtomicU64 = AtomicU64::new(0);
    static DIFFER: AtomicU64 = AtomicU64::new(0);
    let before = TILES.fetch_add(n as u64, Relaxed);
    let d = DIFFER.fetch_add(differ as u64, Relaxed) + differ as u64;
    if differ > 0 {
        log::warn!("terrain check: {differ} of {n} {kind} tiles with GPU land differ from the CPU's ({d} so far)");
    }
    if before / 500 != (before + n as u64) / 500 || before == 0 {
        log::info!("terrain check: {} tiles with GPU land compared with the CPU's, {d} differ", before + n as u64);
    }
}

/// chiacraft (gpu-land tiles, `core:terrain_check`): the sample a differing tile named
/// (`terrain.wgsl` `land_diff`: its point word, the GPU's height, the CPU's; Q4) logged with
/// where it lies, the first 40 of a run.
pub(in crate::client) fn log_tile_diff(kind: &str, origin: glam::IVec2, level: u32, far: bool, [ci, gpu, cpu]: [i32; 3]) {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static LOGGED: AtomicU32 = AtomicU32::new(0);
    if LOGGED.fetch_add(1, Relaxed) >= 40 {
        return;
    }
    let s = 1i32 << level;
    let at = if far {
        let side = layout::far_lod::SIDE as i32;
        Some((origin.x + (ci % side - 1) * s, origin.y + (ci / side - 1) * s))
    } else {
        let (side, border) = (layout::lod::SIDE as i32, layout::lod::BORDER as i32);
        (ci < side * side).then(|| (origin.x + (ci % side - border) * s + s / 2, origin.y + (ci / side - border) * s + s / 2))
    };
    log::warn!(
        "terrain check: {kind} tile {origin} level {level}: point {ci} at {at:?} (blocks; None: a cave corner) GPU land {gpu} CPU {cpu} (Q4)"
    );
}

/// chiacraft (gpu-land tiles): blocks a group of a tile's samples spans at most: one table each,
/// so the sites the group shares are looked up once and the GPU scans few records. The GPU scans a
/// group's records for each of its samples, so the work goes with the span squared: 128 made the
/// first batch of 64 tiles take over 2 s on the 5090 (gl4chk, the driver reset the device); 32 is
/// about a near cube column's (16) lists.
const LAND_GROUP_SPAN: i32 = 32;

/// chiacraft (gpu-land tiles): a tile's points (`points`, blocks, `step` apart) in groups by
/// where they lie (`LAND_GROUP_SPAN`), their tables from the landform `g`, appended to `out`: a word
/// per point slot (`words` of them; a slot past the points holds -1) with where its group's table
/// starts (from the first word after them), then the tables (`GpuLand::tables_groups`).
fn tile_land_tables(
    g: &crate::server::terrain::GpuLand,
    f: &weft_noise::fixed::Fields,
    points: &[(i32, i32)],
    step: i32,
    words: usize,
    out: &mut Vec<i32>,
) {
    let span = (LAND_GROUP_SPAN / step.max(1)).max(1) * step.max(1);
    let mut by: rustc_hash::FxHashMap<(i32, i32), u32> = Default::default();
    let mut group = Vec::with_capacity(points.len());
    for &(x, z) in points {
        let key = (x.div_euclid(span), z.div_euclid(span));
        let n = by.len() as u32;
        group.push(*by.entry(key).or_insert(n));
    }
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); by.len()];
    for (k, &gi) in group.iter().enumerate() {
        members[gi as usize].push(k);
    }
    let mut flat = Vec::with_capacity(points.len() * 2);
    let mut ends = Vec::with_capacity(members.len());
    for m in &members {
        for &k in m {
            flat.extend_from_slice(&[points[k].0, points[k].1]);
        }
        ends.push((flat.len() / 2) as u32);
    }
    // tile-key: skip (no tile's words change: the same tables, kept memory; `build.rs` `code_lines`)
    // chiacraft (rf2, 12-11, `core:alloc_reuse`): the tables in this thread's kept buffer
    // (bounded), not one made at the largest size asked so far (~4 MB) and freed each tile; `out`
    // grown once to its size.
    if crate::reuse::on() {
        crate::reuse::with_i32(|tables| {
            let room = g.tables_groups_into(f, &flat, &ends, tables);
            put_land_tables(&group, words, tables, out);
            room
        });
        return;
    }
    // tile-key: end skip
    let tables = g.tables_groups(f, &flat, &ends);
    let at = out.len();
    out.extend((0..words).map(|k| {
        group
            .get(k)
            .map_or(-1, |&gi| tables.get(gi as usize).copied().unwrap_or(-1))
    }));
    debug_assert_eq!(out.len() - at, words);
    out.extend_from_slice(&tables);
}

// tile-key: skip (no tile's words change: `tile_land_tables`' own end, into kept memory)
/// chiacraft (rf2, `core:alloc_reuse`): `tile_land_tables`' words and tables appended to `out` as
/// it appends them, `out` grown once.
fn put_land_tables(group: &[u32], words: usize, tables: &[i32], out: &mut Vec<i32>) {
    let at = out.len();
    out.reserve(words + tables.len());
    out.extend((0..words).map(|k| {
        group
            .get(k)
            .map_or(-1, |&gi| tables.get(gi as usize).copied().unwrap_or(-1))
    }));
    debug_assert_eq!(out.len() - at, words);
    out.extend_from_slice(tables);
}
// tile-key: end skip

/// Appends the steps of `e` (the noise seeds made from `seed`); returns where they start and how many.
fn steps(w: &mut Vec<i32>, e: &Expr, seed: u64) -> (i32, i32) {
    let start = w.len() as i32;
    for s in &e.0 {
        let noisy = matches!(s.kind, ek::NOISE | ek::SITE | ek::ERODE);
        w.extend_from_slice(&[s.kind as i32, if noisy { seed32(seed, s.salt) as i32 } else { 0 }, s.a, s.b, s.c]);
    }
    (start, e.0.len() as i32)
}

#[derive(Default)]
struct Slot {
    desc: Option<(BufferId, usize)>,
    desc_key: Option<(u32, u64)>,
    jobs: Option<(BufferId, usize)>,
    /// Two, so the next batch goes into one while what came back in the other is read.
    out: [Option<(BufferId, usize)>; 2],
    /// Which `out` the batch in flight writes.
    flight_out: usize,
    flight: Vec<Job>,
    /// What came back, while workers still read it.
    reading: [Option<Arc<Readback>>; 2],
    /// The same for distant terrain tiles (`lod`), read back right away (a few kilobytes each).
    lod_desc: Option<(BufferId, usize)>,
    lod_desc_key: Option<u64>,
    lod_jobs: Option<(BufferId, usize)>,
    lod_out: Option<(BufferId, usize)>,
    lod_flight: Vec<super::lod::LodJob>,
    /// chiacraft (gpu-land tiles): whether the tiles in flight carry check words.
    lod_checked: bool,
}

/// A frame slot's output buffer as workers read it, straight from where the GPU wrote it.
struct Readback {
    at: *const u32,
    len: usize,
    /// chiacraft (U1): the copy `at` points into, when it is one.
    _own: Option<Box<[u32]>>,
}

// The buffer is neither written nor freed while anyone holds this (`Slot::reading`); an owned copy
// (chiacraft U1) is its own.
unsafe impl Send for Readback {}
unsafe impl Sync for Readback {}

impl Readback {
    fn mapped(words: &[u32]) -> Self {
        Readback { at: words.as_ptr(), len: words.len(), _own: None }
    }

    /// chiacraft (U1, `core:readback_copy`): the words copied out, so the GPU's buffer can go back.
    fn copied(&self) -> Self {
        let own: Box<[u32]> = unsafe { std::slice::from_raw_parts(self.at, self.len) }.into();
        Readback { at: own.as_ptr(), len: own.len(), _own: Some(own) }
    }

    fn cube(&self, i: usize) -> &[u32] {
        assert!((i + 1) * OUT_WORDS <= self.len);
        unsafe { std::slice::from_raw_parts(self.at.add(i * OUT_WORDS), OUT_WORDS) }
    }
}

/// The main thread's end: dispatches batches into the frame and hands what came back to the
/// workers.
pub struct GpuTerrain {
    pipeline: Option<PipelineId>,
    /// chiacraft: the cube columns' pass before `pipeline` (`columns`), and Weft's one-pass way
    /// (`generate_each`, `core:terrain_columns` off).
    columns: Option<(PipelineId, PipelineId)>,
    lod_pipeline: Option<PipelineId>,
    lod_openings: Option<PipelineId>,
    pub far_lod_pipeline: Option<PipelineId>,
    rx: Receiver<Job>,
    queue: VecDeque<Job>,
    // Scratch for ranking a burst without moving the entire job queue.
    ranks: Vec<((u8, i64, std::cmp::Reverse<i32>), usize)>,
    /// chiacraft (lod-ab 11-29): the view the queue was last sorted for, and when the drops were logged.
    sorted_for: (glam::IVec2, i32),
    // tile-key: skip (cube scheduling)
    pub(super) admission: super::streaming::Admission,
    last_drops: [u64; 4],
    // tile-key: end skip
    dropped_logged: std::time::Instant,
    /// Distant terrain tiles asked for (`lod::Lod`).
    pub lod_tx: Sender<super::lod::LodJob>,
    pub lod_shader: Option<u64>,
    lod_rx: Receiver<super::lod::LodJob>,
    lod_queue: VecDeque<super::lod::LodJob>,
    light_frames: u8,
    slots: Vec<Slot>,
    /// (dim, seed) and its description, for cubes and for tiles.
    desc: Option<((u32, u64), Vec<i32>, usize, bool)>,
    /// Set once the pipeline works: the terrain thread sends jobs here instead of to the CPU.
    pub on: Arc<AtomicBool>,
    /// chiacraft (first-compile-5): made with no pipelines while its computes compiled ahead
    /// (`ready_now` makes them).
    deferred: bool,
}

/// The terrain's pipelines: label and entry point.
const PIPELINES: [(&str, &str); 4] =
    [("terrain", "generate"), ("terrain lod", "lod"), ("terrain columns", "columns"), ("terrain each", "generate_each")];
const LOD_OPENINGS: (&str, &str) = ("terrain lod openings", "lod_openings");
const FAR_LOD_PIPELINE: (&str, &str) = ("far terrain lod", "lod_far");

fn split_lod(shader: &weft_render::Shader) -> bool {
    shader
        .module
        .entry_points
        .iter()
        .any(|e| e.name == LOD_OPENINGS.1)
}

fn far_lod_enabled() -> bool {
    !crate::app::api::launch_options().contains_key("legacy-lod")
}

impl GpuTerrain {
    /// Its pipelines compiled ahead on another thread (`Backend::precompile`), from the title
    /// screen on: a phone's driver needs most of a minute for them the first time.
    pub fn precompile(gpu: &mut dyn Backend, assets: &crate::assets::Assets) {
        if !enabled() {
            return;
        }
        match Self::shader(assets, true).0 {
            Ok(s) => {
                for (label, entry) in PIPELINES
                    .into_iter()
                    .chain(split_lod(&s).then_some(LOD_OPENINGS))
                    .chain(far_lod_enabled().then_some(FAR_LOD_PIPELINE))
                {
                    gpu.precompile(&ComputeDesc { label, shader: &s, entry });
                }
            }
            Err(e) => log::error!("terrain shader: {e}"),
        }
    }

    // Not a shader packs may replace: it has to make the CPU's blocks exactly.
    /// chiacraft (gpu-land): with `land`, the GPU landform's WGSL spliced in after the prelude
    /// (`land_wgsl`); if that fails to compile, without it (the landform stays on the CPU). The
    /// second value: whether the landform's WGSL is in.
    fn shader(assets: &crate::assets::Assets, land: bool) -> (Result<weft_render::Shader, String>, bool) {
        let (wgsl, has) = land_wgsl();
        let erode = erode_wgsl(erode_used());
        let make = |extra: &str| {
            crate::packs::engine_shader(assets, "terrain.wgsl", &format!("{}{erode}{extra}", layout::prelude())).map_err(|e| e.0)
        };
        if land && has {
            match make(&wgsl) {
                Ok(s) => return (Ok(s), true),
                Err(e) => log::error!("GPU landform shader, its landform stays on the CPU: {e}"),
            }
        }
        (make(&land_wgsl_stub()), false)
    }

    pub fn new(gpu: &mut dyn Backend, assets: &crate::assets::Assets, rx: Receiver<Job>, on: Arc<AtomicBool>) -> GpuTerrain {
        // chiacraft (first-compile-5): its computes still compiling ahead (`precompile`, a cold
        // first start: 70-150 s on a 3060 laptop): the world opens without waiting for them, its
        // terrain made on the CPU (the same bits) and no distant tiles until `ready_now` makes the
        // pipelines from what they compiled.
        let deferred = enabled() && gpu.compiling();
        let (lod_tx, lod_rx) = crossbeam_channel::unbounded();
        let mut t = GpuTerrain {
            pipeline: None,
            columns: None,
            lod_pipeline: None,
            lod_openings: None,
            far_lod_pipeline: None,
            rx,
            queue: VecDeque::new(),
            ranks: Vec::new(),
            sorted_for: (glam::IVec2::ZERO, 0),
            // tile-key: skip (cube scheduling)
            admission: Default::default(),
            last_drops: super::terrain::drop_counts(),
            // tile-key: end skip
            dropped_logged: std::time::Instant::now(),
            lod_tx,
            lod_shader: None,
            lod_rx,
            lod_queue: VecDeque::new(),
            light_frames: 0,
            slots: Vec::new(),
            desc: None,
            on,
            deferred,
        };
        if deferred {
            log::info!("GPU terrain: its computes still compiling ahead; terrain made on the CPU until they are, distant tiles after");
        } else {
            t.make(gpu, assets);
        }
        t
    }

    /// chiacraft (first-compile-5): a deferred `new`'s pipelines made once the computes compiled
    /// ahead are in (`Backend::compiling` false: found compiled, no wait); the distant tiles'
    /// shader then, for `Lod::set_shader`. Call each frame; Some once.
    pub fn ready_now(&mut self, gpu: &mut dyn Backend, assets: &crate::assets::Assets) -> Option<Option<u64>> {
        if !self.deferred || gpu.compiling() {
            return None;
        }
        self.deferred = false;
        let started = std::time::Instant::now();
        self.make(gpu, assets);
        log::info!(
            "GPU terrain ready in {:.0} ms: {}",
            started.elapsed().as_secs_f32() * 1000.0,
            if self.pipeline.is_some() { "terrain on the GPU, distant tiles coming" } else { "unavailable, on the CPU" }
        );
        Some(self.lod_shader)
    }

    fn make(&mut self, gpu: &mut dyn Backend, assets: &crate::assets::Assets) {
        // chiacraft (joinclient, 12-05): the shader's making and each pipeline timed (the join's 2.5 s
        // in here on the laptop, lfs_b8).
        let t0 = std::time::Instant::now();
        let (shader, land) = Self::shader(assets, true);
        let took_shader = t0.elapsed();
        let mut took = Vec::new();
        let pipelines = shader.and_then(|s| {
            let mut create = |(label, entry): (&'static str, &'static str)| {
                let t = std::time::Instant::now();
                let made = gpu
                    .create_compute(&ComputeDesc { label, shader: &s, entry })
                    .map_err(|e| e.0);
                took.push((entry, t.elapsed()));
                made
            };
            let terrain = create(PIPELINES[0])?;
            let lod = match create(PIPELINES[1]) {
                Ok(lod) => lod,
                Err(e) => {
                    gpu.destroy_pipeline(terrain);
                    return Err(e);
                }
            };
            let columns = match (create(PIPELINES[2]), create(PIPELINES[3])) {
                (Ok(c), Ok(each)) => (c, each),
                (c, each) => {
                    let e = c
                        .as_ref()
                        .err()
                        .or(each.as_ref().err())
                        .cloned()
                        .unwrap_or_default();
                    for p in [c.ok(), each.ok()].into_iter().flatten() {
                        gpu.destroy_pipeline(p);
                    }
                    gpu.destroy_pipeline(lod);
                    gpu.destroy_pipeline(terrain);
                    return Err(e);
                }
            };
            let openings = match split_lod(&s).then(|| create(LOD_OPENINGS)).transpose() {
                Ok(p) => p,
                Err(e) => {
                    gpu.destroy_pipeline(columns.0);
                    gpu.destroy_pipeline(columns.1);
                    gpu.destroy_pipeline(lod);
                    gpu.destroy_pipeline(terrain);
                    return Err(e);
                }
            };
            let far = far_lod_enabled()
                .then(|| {
                    create(FAR_LOD_PIPELINE)
                        .inspect_err(|e| log::warn!("far LOD compute: {e}"))
                        .ok()
                })
                .flatten();
            Ok((terrain, lod, openings, far, s.hash, columns))
        });
        log::info!(
            "GPU terrain made in {} ms: shader {} ms, {}",
            t0.elapsed().as_millis(),
            took_shader.as_millis(),
            took.iter()
                .map(|(e, t)| format!("{e} {} ms", t.as_millis()))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let (pipeline, lod_pipeline, lod_openings, far_lod_pipeline, lod_shader, columns) = match pipelines {
            Ok((p, l, openings, far, hash, columns)) => (Some(p), Some(l), openings, far, Some(hash), Some(columns)),
            Err(e) => {
                log::error!("terrain on the GPU unavailable, generating on the CPU: {e}");
                (None, None, None, None, None, None)
            }
        };
        self.on
            .store(pipeline.is_some() && enabled(), Ordering::Relaxed);
        LAND_READY.store(pipeline.is_some() && land, Ordering::Relaxed);
        if gpu_land_on() || gpu_land_tiles_on() {
            log::info!(
                "GPU landform (near {}, tiles {}): {}",
                gpu_land_on(),
                gpu_land_tiles_on(),
                if pipeline.is_some() && land { "on" } else { "off, its landform stays on the CPU" }
            );
        }
        self.pipeline = pipeline;
        self.columns = columns;
        self.lod_pipeline = lod_pipeline;
        self.lod_openings = lod_openings;
        self.far_lod_pipeline = far_lod_pipeline;
        self.lod_shader = lod_shader;
    }

    /// Frees its buffers, once the workers reading them are done.
    pub fn destroy(&mut self, gpu: &mut dyn Backend) {
        for s in self.slots.drain(..) {
            while s.reading.iter().flatten().any(|r| Arc::strong_count(r) > 1) {
                std::thread::yield_now();
            }
            for (b, _) in [s.desc, s.jobs, s.out[0], s.out[1], s.lod_desc, s.lod_jobs, s.lod_out]
                .into_iter()
                .flatten()
            {
                gpu.destroy_buffer(b);
            }
        }
        let (columns, each) = self.columns.take().unzip();
        for p in [self.pipeline.take(), columns, each, self.lod_pipeline.take(), self.lod_openings.take(), self.far_lod_pipeline.take()]
            .into_iter()
            .flatten()
        {
            gpu.destroy_pipeline(p);
        }
    }

    /// Takes in what the GPU finished in this slot's last frame and records the next batches.
    pub fn frame(&mut self, gpu: &mut dyn Backend, list: &mut CommandList, slot: usize) {
        // chiacraft (phone-cpu-terrain 12-06): which path makes the terrain, said at the first
        // frame and whenever `core:terrain_gpu` changes (off by default on Android).
        {
            static SAID: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
            let on = enabled();
            if SAID.swap(1 + on as u8, Ordering::Relaxed) != 1 + on as u8 {
                log::info!(
                    "terrain: cubes and far tiles made on the {} (core:terrain_gpu {}{})",
                    if on { "GPU" } else { "CPU" },
                    on as u8,
                    if cfg!(target_os = "android") { "; off by default on Android" } else { "" }
                );
            }
        }
        let (Some(pipeline), Some(columns)) = (self.pipeline, self.columns) else { return };
        self.on.store(enabled(), Ordering::Relaxed);
        while self.slots.len() < gpu.frames_in_flight() {
            self.slots.push(Slot::default());
        }
        // chiacraft: the cube dispatch timed on its own (`core:gpu_probes`; the bench's per-cube time).
        crate::diag::probe(list, "gen_pre");
        // chiacraft (lodall, 12-07): CPU time of each part (`slow record` lines; sbX1 had one 30 ms frame).
        let part = crate::diag::span("terrain gpu/cubes");
        self.cubes(gpu, list, slot, columns, pipeline);
        drop(part);
        crate::diag::probe(list, "gen_cubes");
        let part = crate::diag::span("terrain gpu/tiles");
        self.tiles(gpu, list, slot);
        drop(part);
        // chiacraft (gpu-land tiles): the distant tiles' dispatch timed too (their GPU land).
        crate::diag::probe(list, "gen_tiles");
    }

    /// Distant terrain tiles: what came back goes to the workers to mesh, the next ones go up.
    fn tiles(&mut self, gpu: &mut dyn Backend, list: &mut CommandList, slot: usize) {
        use super::lod::LOD_WORDS_PER_TILE;
        use layout::lod;
        let Some(surface) = self.lod_pipeline else { return };
        let s = &mut self.slots[slot];
        if !s.lod_flight.is_empty() {
            let (out, _) = s.lod_out.unwrap();
            let n = s.lod_flight.len();
            // chiacraft (gpu-land tiles): the tiles' check words (`lod_check`), counted.
            if s.lod_checked {
                let at = n * (LOD_WORDS_PER_TILE + (layout::lod::SAMPLES * layout::lod::SCRATCH_WORDS) as usize);
                let flags: &[i32] = bytemuck::cast_slice(&gpu.mapped(out)[at * 4..(at + n * 4) * 4]);
                let mut differ = 0;
                for (job, w) in s.lod_flight.iter().zip(flags.chunks_exact(4)) {
                    if w[0] != 0 {
                        differ += 1;
                        log_tile_diff("lod", job.key.origin(), job.key.level, false, [w[1], w[2], w[3]]);
                    }
                }
                count_tile_checks("lod", differ, n);
            }
            let words: &[u32] = bytemuck::cast_slice(&gpu.mapped(out)[..n * LOD_WORDS_PER_TILE * 4]);
            for (i, job) in s.lod_flight.drain(..).enumerate() {
                super::lod::made(job, words[i * LOD_WORDS_PER_TILE..(i + 1) * LOD_WORDS_PER_TILE].to_vec());
            }
        }
        let before = self.lod_queue.len();
        self.lod_queue.extend(self.lod_rx.try_iter());
        // Count arrivals before cancellation. A new cover job can replace a
        // stale job in the same frame, leaving the length unchanged.
        let arrived = self.lod_queue.len() > before;
        // chiacraft (lod-ab fast flight, 11-29): a tile no longer wanted goes back unmade.
        self.lod_queue.retain(|j| j.still_wanted());
        // chiacraft (lod-ab 11-29, N1): far tiles to the GPU nearest the stretch to where the camera
        // will be (`lod::ahead`), not in asking order; at most a few hundred, sorted when new ones came.
        // chiacraft (lod-error-order, 12-11): with `core:lod_error_order` on, in request()'s order instead (`LodJob::queue_key`).
        if self.lod_queue.len() > 1
            && arrived
            && (super::lod::near_first_on() || super::lod::backpressure::error_order())
        {
            let stretch = super::lod::ahead::points();
            self.lod_queue
                .make_contiguous()
                .sort_by_cached_key(|j| (j.description().0, j.queue_key(stretch)));
        }
        // chiacraft (job-backpressure, 12-06): the queue's length for the flight measure, empty too.
        super::lod::timing::GPU_QUEUE.store(self.lod_queue.len() as u64, std::sync::atomic::Ordering::Relaxed);
        // At a capped frame rate a cold world can spend seconds waiting for
        // four tiles per frame even on a mostly idle GPU. Only grow a sustained
        // backlog while stationary. A cube dispatch, movement, missing timings
        // or a busy GPU immediately restores the ordinary limit.
        let backlog = self.lod_queue.len() >= 8 * LOD_LAND_BATCH
            && self.lod_queue.front().is_some_and(|job| job.has_land())
            && s.flight.is_empty()
            && super::lod::ahead::velocity().length_squared() < 1.0;
        if backlog {
            let ms = gpu.gpu_times().iter().sum::<f32>();
            let target = (super::frame_target() * 1000.0) as f32;
            if ms > 0.0 && ms < target * 0.40 {
                self.light_frames = self.light_frames.saturating_add(1);
            } else if !(ms > 0.0 && ms < target * 0.60) {
                self.light_frames = 0;
            }
        } else {
            self.light_frames = 0;
        }
        let Some(first) = self.lod_queue.front() else { return };
        let key = first.description().0;
        let mut batch = Vec::new();
        let most = if !first.has_land() {
            LOD_BATCH
        } else if self.light_frames >= 8 {
            2 * LOD_LAND_BATCH
        } else {
            LOD_LAND_BATCH
        };
        // tile-key: skip (dispatch count only, no changes to job contents)
        let most = if most == LOD_LAND_BATCH
            && !s.flight.is_empty()
            && self.lod_queue.len() <= 4 * LOD_LAND_BATCH
            && super::lod::ahead::velocity().length_squared() > 64.0 * 64.0
            && super::streaming::setting("core:stream_uploads", 1.0) != 0.0
        {
            // On a fast flyover, four landforms can add 2–3 ms on top of
            // cube generation. Keep the requested order and let larger
            // backlogs, idle cube slots and stationary loads run at full rate.
            LOD_LAND_BATCH / 2
        } else {
            most
        };
        // tile-key: end skip
        while batch.len() < most
            && self
                .lod_queue
                .front()
                .is_some_and(|j| j.description().0 == key)
        {
            batch.push(self.lod_queue.pop_front().unwrap());
        }
        // chiacraft (far-g4a 11-30): far-tile stage timers (`lod::timing`).
        if super::lod::timing::enabled() {
            super::lod::timing::GPU_QUEUE.store(self.lod_queue.len() as u64, std::sync::atomic::Ordering::Relaxed);
            for j in &batch {
                super::lod::timing::stamp(j.key, super::lod::timing::Stage::Dispatched);
            }
        }
        // chiacraft (lod-ab 11-29): the trace's dispatch step, with the queue left behind it.
        if super::lod::trace::on() {
            for j in &batch {
                // tile-key: skip (request diagnostics only)
                j.slot.set(super::lod::trace::Phase::Readback);
                // tile-key: end skip
                super::lod::trace::step(j.key, "gpu-dispatch", self.lod_queue.len(), false);
            }
        }
        // chiacraft: each tile's job carries its CPU-made features' heights (`tile_custom`).
        let custom = batch[0].custom_count();
        // chiacraft (gpu-land tiles): then a word per sample and cave corner with where its
        // group's land tables start; the tables after all the jobs (`tile_custom`).
        let land = land_mode(batch[0].has_land());
        let stride = 4 + custom * LOD_CUSTOM_WORDS + if land != 0 { LOD_CUSTOM_WORDS } else { 0 };
        let mut jobs = vec![0i32; batch.len() * stride];
        // tile-key: skip (capacity only, place_job still patches all offsets)
        let extra: usize = batch.iter().map(|job| job.custom.len().saturating_sub(stride - 4)).sum();
        jobs.reserve(extra);
        // tile-key: end skip
        log::debug!(target: "load", "lod dispatch {} tiles", batch.len());
        for (i, j) in batch.iter().enumerate() {
            let o = j.key.origin();
            let r = i * stride;
            // chiacraft (lod-morph): the fourth word, its cells' ground the highest of five columns.
            // chiacraft (lod-redesign, 12-10): bit 1, `core:lod_prefilter_wet`.
            let wet = j.prefilter && super::lod::prefilter_wet();
            jobs[r..r + 4].copy_from_slice(&[o.x, o.y, j.key.level as i32, j.prefilter as i32 | (wet as i32) << 1]);
            place_job(&mut jobs, r + 4, stride - 4, if land != 0 { LOD_CUSTOM_WORDS } else { 0 }, &j.custom);
        }
        let words = batch[0].description().1;
        let desc = sized(gpu, &mut s.lod_desc, words.len() * 4, usage::STORAGE | usage::HOST, "terrain lod desc");
        if s.lod_desc_key != Some(key) {
            gpu.mapped(desc)[..words.len() * 4].copy_from_slice(bytemuck::cast_slice(words));
            s.lod_desc_key = Some(key);
        }
        let jobs_buf =
            sized(gpu, &mut s.lod_jobs, (LOD_BATCH * stride).max(jobs.len()) * 4, usage::STORAGE | usage::HOST, "terrain lod jobs");
        gpu.mapped(jobs_buf)[..jobs.len() * 4].copy_from_slice(bytemuck::cast_slice(&jobs));
        let openings = self
            .lod_openings
            .filter(|_| words[d::HAS_CAVES as usize] != 0 && batch.iter().any(|j| 1u32 << j.key.level <= lod::CAVE_REACH));
        let scratch = if openings.is_some() { (lod::SAMPLES * lod::SCRATCH_WORDS) as usize } else { 0 };
        let tile_words = LOD_WORDS_PER_TILE + scratch;
        // chiacraft (gpu-land tiles, `core:terrain_check`): a word per tile after everything,
        // set when one of its samples' GPU landform differs from its CPU-made height
        // (`terrain.wgsl` `lod_check`), zeroed first.
        let checked = land == 3;
        let check_at = LOD_BATCH * (LOD_WORDS_PER_TILE + (lod::SAMPLES * lod::SCRATCH_WORDS) as usize);
        let out_words = if checked { check_at + LOD_BATCH * 4 } else { LOD_BATCH * tile_words };
        let out = sized(gpu, &mut s.lod_out, out_words * 4, usage::STORAGE | usage::READBACK, "terrain lod out");
        let flags = batch.len() * (LOD_WORDS_PER_TILE + (lod::SAMPLES * lod::SCRATCH_WORDS) as usize);
        if checked {
            list.push(Cmd::FillBuffer { buffer: out, offset: flags as u64 * 4, size: batch.len() as u64 * 16, value: 0 });
            list.push(Cmd::Barrier);
        }
        s.lod_checked = checked;
        let groups = lod::SIDE.div_ceil(lod::GROUP_SIDE);
        let tiles = batch.len() as u32;
        // Resource packs with the original single-pass kernel dispatch one workgroup per tile.
        let (x, y, z) = if self.lod_openings.is_some() { (groups, groups, tiles) } else { (tiles, 1, 1) };
        for pipeline in std::iter::once(surface).chain(openings) {
            list.push(Cmd::SetPipeline(pipeline));
            list.bind(binding::DESC, desc);
            list.bind(binding::JOBS, jobs_buf);
            list.bind(binding::OUT, out);
            list.push_constants(&[tiles, custom as u32, land]);
            list.push(Cmd::Dispatch { x, y, z });
            list.push(Cmd::Barrier);
        }
        s.lod_flight = batch;
    }

    /// Cubes: what came back goes to the workers to finish, the next batch goes up.
    // tile-key: skip (near cube dispatch and readback, separate from tiles())
    fn cubes(
        &mut self,
        gpu: &mut dyn Backend,
        list: &mut CommandList,
        slot: usize,
        (columns_pipeline, each): (PipelineId, PipelineId),
        pipeline: PipelineId,
    ) {
        self.admission.begin();
        let by_column = by_column();
        let s = &mut self.slots[slot];
        if !s.flight.is_empty() {
            let (out, _) = s.out[s.flight_out].unwrap();
            let words: &[u32] = bytemuck::cast_slice(&gpu.mapped(out)[..s.flight.len() * OUT_WORDS * 4]);
            let back = Arc::new(Readback::mapped(words));
            super::cube_times::stamp_all(s.flight.iter().map(|j| j.pos), super::cube_times::Stage::ReadBack);
            // A column's cubes come together: what they share is worked out first, once.
            let mut columns: rustc_hash::FxHashMap<(i32, i32), Vec<(usize, Job)>> = Default::default();
            for (i, job) in s.flight.drain(..).enumerate() {
                columns
                    .entry((job.pos.x, job.pos.z))
                    .or_default()
                    .push((i, job));
            }
            // chiacraft (gpu-land): with a GPU landform the jobs carry no CPU-made heights for
            // `warm`'s neighbour columns (X4), so the batch's columns are all kept first
            // (`Terrain::keep_given`), before any of its cube columns is warmed; one task does it,
            // then hands the unpacks out. Not under `core:terrain_check`, whose columns are kept
            // only once compared.
            let land: Vec<(u32, u64, i32, i32, usize)> = if checking() {
                Vec::new()
            } else {
                columns
                    .iter()
                    .filter(|(_, jobs)| !jobs[0].1.land.is_empty())
                    .map(|(&(x, z), jobs)| (jobs[0].1.dim, jobs[0].1.seed, x, z, jobs[0].0))
                    .collect()
            };
            // Unpacked on threads of their own (the other pools are busy while loading): the
            // slot waits for it.
            // chiacraft (near cubes, `core:unpack_near_first`): the columns taken nearest the stretch
            // the camera flies first, as finishing does (`UNPACKING`); off: in the batch's order.
            let spawn_all = move |back: Arc<Readback>| {
                let near_first = super::terrain::cube_queue_near() && unpack_near_first();
                let stretch = super::lod::ahead::points();
                for ((x, z), jobs) in columns {
                    let back = back.clone();
                    if near_first {
                        let score = cube_score(IVec3::new(x, 0, z), stretch);
                        UNPACKING.lock().unwrap().push(Unpacking {
                            score,
                            seq: FINISH_SEQ.fetch_add(1, Ordering::Relaxed),
                            x,
                            z,
                            jobs,
                            back,
                        });
                        unpacking().spawn(|| {
                            super::cube_times::busy(super::cube_times::UNPACK, || {
                                let Some(Unpacking { x, z, jobs, back, .. }) = pop_unpacking() else { return };
                                unpack_column(x, z, jobs, back)
                            })
                        });
                    } else {
                        unpacking().spawn(move || super::cube_times::busy(super::cube_times::UNPACK, || unpack_column(x, z, jobs, back)));
                    }
                }
            };
            let no_land = land.is_empty();
            let keep_all = move |back: Arc<Readback>| {
                if !land.is_empty() {
                    let c = content();
                    let (timed, t, n) = (super::cube_times::on(), std::time::Instant::now(), land.len() as u64);
                    for (dim, seed, x, z, i) in land {
                        if let Some(t) = c.dims[dim as usize].terrain.as_ref() {
                            t.keep_given(seed, x, z, &unpack_columns(back.cube(i)));
                        }
                    }
                    if timed {
                        use super::cube_times as ct;
                        ct::UNPACK_KEEP_BATCHES.fetch_add(1, Ordering::Relaxed);
                        ct::UNPACK_KEEP_COLS.fetch_add(n, Ordering::Relaxed);
                        ct::UNPACK_KEEP_NS.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
                    }
                }
                spawn_all(back);
            };
            // chiacraft (unpack order U1, `core:readback_copy`): the batch copied out at once on a
            // thread of its own, the GPU's buffer given back, then its columns kept and handed to
            // the unpacking pool; off: the keep task and every unpack queue on that pool, and the
            // slot takes no new batch until the last of them has copied its cubes.
            if readback_copy() {
                let mapped = back.clone();
                readback_copying().spawn(move || {
                    let t = std::time::Instant::now();
                    let owned = Arc::new(mapped.copied());
                    drop(mapped);
                    if super::cube_times::on() {
                        use super::cube_times as ct;
                        ct::COPY_BATCHES.fetch_add(1, Ordering::Relaxed);
                        ct::COPY_NS.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
                    }
                    keep_all(owned);
                });
            } else if no_land {
                keep_all(back.clone());
            } else {
                let b = back.clone();
                unpacking().spawn(move || keep_all(b));
            }
            s.reading[s.flight_out] = Some(back);
        }
        for r in &mut s.reading {
            if r.as_ref().is_some_and(|r| Arc::strong_count(r) == 1) {
                *r = None;
            }
        }
        // chiacraft (U0): how often a slot has no free read-back buffer, and when a job is taken
        // into the sorted queue.
        let timed = super::cube_times::on();
        if timed {
            super::cube_times::SLOT_TURNS.fetch_add(1, Ordering::Relaxed);
        }
        let Some(next) = (0..2).find(|&k| s.reading[k].is_none()) else {
            self.admission.frame.slot_busy = true;
            self.admission.frame.deferred = self.rx.len();
            self.admission.frame.queued = self.queue.len() + self.admission.frame.deferred;
            if timed {
                super::cube_times::SLOT_FULL.fetch_add(1, Ordering::Relaxed);
            }
            return;
        };
        let before = self.queue.len();
        let near = super::terrain::cube_queue_near();
        // A reversal can deliver tens of thousands of requests in a
        // single turn. Bound intake before moving and sorting the jobs,
        // even if producers keep sending. Three full dispatches leave
        // headroom to reject stale jobs and rank the nearby columns.
        // The channel retains the rest. Leave FIFO and observe-only
        // admission unchanged.
        let paced = near && self.admission.frame.mode == 2 && super::terrain::cube_view().1 > 0;
        let intake = if paced { 3 * BATCH } else { usize::MAX };
        let intake_span = crate::diag::span("cubes/intake");
        for job in self.rx.try_iter().take(intake) {
            if near && super::terrain::left_behind(job.pos) {
                super::terrain::drop_job(&job.done, job.epoch, job.pos, 0);
            } else {
                self.queue.push_back(job);
            }
        }
        drop(intake_span);
        if timed && self.queue.len() > before {
            super::cube_times::stamp_all(self.queue.iter().skip(before).map(|j| j.pos), super::cube_times::Stage::Queued);
        }
        // chiacraft (lod-ab 11-29, fast flight): when the view moved, what it left goes and the rest
        // is made nearest the centre now first (each column still top down); upstream's FIFO kept
        // seconds of jobs for places behind ahead of the new place's nearest cubes.
        let view = super::terrain::cube_view();
        let deferred = if paced { self.rx.len() } else { 0 };
        self.admission.frame.deferred = deferred;
        let plan = self.admission.plan(self.queue.len() + deferred, BATCH, view);
        let mut ordered = usize::MAX;
        if near {
            let prioritize = self.admission.frame.mode == 2;
            let lead = if plan.predict { plan.lead() } else { glam::DVec2::ZERO };
            let old = self.admission.sorted_lead;
            let lead_changed = lead.distance(old) >= 16.0 || (old != glam::DVec2::ZERO && lead.dot(old) <= 0.0);
            let congested = prioritize && self.queue.len() > plan.regular;
            self.admission.needs_order |= view != self.sorted_for || lead_changed || (congested && self.queue.len() > before);
            // Don't sort a large backlog on frames that cannot submit any work.
            if plan.ceiling == 0 {
                return;
            }
            if view.1 > 0 && self.admission.needs_order {
                let _order = crate::diag::span("cubes/order");
                self.sorted_for = view;
                self.admission.sorted_lead = lead;
                self.admission.needs_order = false;
                self.queue.retain(|j| {
                    let gone = super::terrain::left_behind(j.pos);
                    if gone {
                        super::terrain::drop_job(&j.done, j.epoch, j.pos, 0);
                    }
                    !gone
                });
                let mut late = 0;
                if paced && self.queue.len() > 2 * BATCH {
                    // On a reversal the backlog can exceed 60k cubes, but a
                    // submission can consume at most BATCH. Rank all survivors
                    // once, then select and sort only that prefix. The original
                    // queue index breaks equal ranks just like the stable sort.
                    let ranks = &mut self.ranks;
                    ranks.clear();
                    ranks.extend(self.queue.iter().enumerate().map(|(i, j)| {
                        let key = plan.rank(j.pos, prioritize);
                        late += usize::from(key.0 == 2);
                        (key, i)
                    }));
                    ordered = BATCH;
                    ranks.select_nth_unstable(ordered);
                    ranks.truncate(ordered);
                    ranks.sort_unstable();
                    // Pull each selected job into its slot. A source in the
                    // finished prefix was displaced by that slot's swap.
                    // Follow the recorded destination until outside the prefix.
                    for i in 0..ordered {
                        let mut src = ranks[i].1;
                        while src < i {
                            src = ranks[src].1;
                        }
                        self.queue.swap(i, src);
                        ranks[i].1 = src;
                    }
                    // The tail is unordered, even if the camera stops moving.
                    self.admission.needs_order = true;
                } else {
                    self.queue.make_contiguous().sort_by_cached_key(|j| {
                        let key = plan.rank(j.pos, prioritize);
                        late += usize::from(key.0 == 2);
                        key
                    });
                }
                self.admission.frame.late = late;
            }
            if self.dropped_logged.elapsed().as_secs() >= 10 {
                self.dropped_logged = std::time::Instant::now();
                // Keep the per-frame trace monotone, including the last partial window.
                let totals = super::terrain::drop_counts();
                let [a, b, c, early] = std::array::from_fn(|i| totals[i] - self.last_drops[i]);
                self.last_drops = totals;
                if a + b + c + early > 0 || !self.queue.is_empty() {
                    log::info!(
                        "cube jobs dropped out of view: {a} queued, {b} unpacked, {c} before finishing; {} queued now; {early} cubes shown before a neighbour (core:cube_hold_ms)",
                        self.queue.len()
                    );
                }
            }
        }
        let Some(first) = self.queue.front() else { return };
        let key = (first.dim, first.seed);
        if self.desc.as_ref().is_none_or(|d| d.0 != key) {
            let Some((words, custom, land)) = describe_with(content(), key.0, key.1, gpu_land_on()) else {
                // The terrain thread asked for a dimension the GPU cannot make: done by the CPU.
                for job in self.queue.drain(..) {
                    crate::client_terrain().spawn(move || cpu(job));
                }
                return;
            };
            self.desc = Some((key, words, custom.len(), land.is_some()));
        }
        let (_, words, custom, land) = self.desc.as_ref().unwrap();
        let land = *land as usize;
        let mut batch = Vec::new();
        // A stale layout can send a cube to the CPU without adding it to
        // batch. Count those pops too so we never dispatch an unranked job.
        while ordered > 0 && batch.len() < plan.ceiling && self.queue.front().is_some_and(|j| (j.dim, j.seed) == key) {
            if batch.len() >= plan.regular && !plan.urgent(self.queue.front().unwrap().pos) {
                break;
            }
            let job = self.queue.pop_front().unwrap();
            ordered -= 1;
            // chiacraft (compiled-terrain, 12-06): asked with another description's CPU-made
            // heights (before the GPU landform came on, `terrain::describe_gpu`): made on the CPU.
            if !job.custom.is_empty() && job.custom.len() != custom * CUSTOM_WORDS {
                if STALE_JOBS.fetch_add(1, Ordering::Relaxed) == 0 {
                    log::info!("GPU terrain: cubes asked before the GPU landform came on made on the CPU");
                }
                crate::client_terrain().spawn(move || cpu(job));
                continue;
            }
            batch.push(job);
        }
        if batch.is_empty() {
            return;
        }
        self.admission.frame.sent = batch.len();
        self.admission.frame.reserved = batch.len().saturating_sub(plan.regular);
        let sent = std::time::Instant::now();
        for job in &mut batch {
            job.ticket = self.admission.ticket(sent);
        }
        // chiacraft (gpu-land): with a GPU landform, one more word: where its column's tables
        // start in `jobs` (after the column list), -1 for none.
        let stride = 4 + custom * CUSTOM_WORDS + land;
        let mut jobs = vec![0i32; batch.len() * stride];
        // chiacraft: the batch's cube columns, each made once (`columns`): after the cubes' jobs,
        // the job each one reads its position and CPU-made heights from; a cube's fourth word is
        // its column's index. Cubes of one column with other CPU-made heights get one of their own.
        let mut column_of: rustc_hash::FxHashMap<(i32, i32), Vec<u32>> = Default::default();
        let mut column_jobs: Vec<i32> = Vec::new();
        for (i, j) in batch.iter().enumerate() {
            let r = i * stride;
            jobs[r..r + 3].copy_from_slice(&j.pos.to_array());
            let given = j.custom.len() == custom * CUSTOM_WORDS;
            if given {
                jobs[r + 4..r + 4 + custom * CUSTOM_WORDS].copy_from_slice(&j.custom);
            }
            let same = |k: &u32| {
                let o = &batch[column_jobs[*k as usize] as usize];
                (o.custom.len() == custom * CUSTOM_WORDS) == given && (!given || Arc::ptr_eq(&o.custom, &j.custom) || o.custom == j.custom)
            };
            let ks = column_of.entry((j.pos.x, j.pos.z)).or_default();
            let k = match ks.iter().copied().find(same) {
                Some(k) => k,
                None => {
                    column_jobs.push(i as i32);
                    ks.push(column_jobs.len() as u32 - 1);
                    column_jobs.len() as u32 - 1
                }
            };
            jobs[r + 3] = k as i32;
        }
        // Counted either way: how many columns a batch's cubes share, for the bench line.
        crate::diag::TERRAIN_GPU_COLUMNS_ALL.fetch_add(column_jobs.len() as u64, Ordering::Relaxed);
        if !by_column {
            column_jobs.clear();
        }
        jobs.extend_from_slice(&column_jobs);
        // chiacraft (gpu-land): each cube column's tables once, after the column list.
        if land == 1 {
            let mut at: rustc_hash::FxHashMap<*const Vec<i32>, i32> = Default::default();
            for (i, j) in batch.iter().enumerate() {
                let w = i * stride + 4 + custom * CUSTOM_WORDS;
                let start = if j.land.is_empty() {
                    -1
                } else {
                    *at.entry(Arc::as_ptr(&j.land)).or_insert_with(|| {
                        let start = jobs.len() as i32;
                        jobs.extend_from_slice(&j.land);
                        start
                    })
                };
                jobs[w] = start;
            }
        }
        let desc = sized(gpu, &mut s.desc, words.len() * 4, usage::STORAGE | usage::HOST, "terrain desc");
        if s.desc_key != Some(key) {
            gpu.mapped(desc)[..words.len() * 4].copy_from_slice(bytemuck::cast_slice(words));
            s.desc_key = Some(key);
        }
        let jobs_buf = sized(gpu, &mut s.jobs, (BATCH * (stride + 1)).max(jobs.len()) * 4, usage::STORAGE | usage::HOST, "terrain jobs");
        gpu.mapped(jobs_buf)[..jobs.len() * 4].copy_from_slice(bytemuck::cast_slice(&jobs));
        // The cubes' outputs, then the columns' (a batch has at most as many columns as cubes).
        let out_words = batch.len() * OUT_WORDS + column_jobs.len() * COLUMN_WORDS;
        let out = sized(gpu, &mut s.out[next], out_words.max(BATCH * OUT_WORDS) * 4, usage::STORAGE | usage::READBACK, "terrain out");
        s.flight_out = next;
        if by_column {
            list.push(Cmd::SetPipeline(columns_pipeline));
            list.bind(binding::DESC, desc);
            list.bind(binding::JOBS, jobs_buf);
            list.bind(binding::OUT, out);
            list.push_constants(&[batch.len() as u32, *custom as u32, land as u32]);
            list.push(Cmd::Dispatch { x: column_jobs.len() as u32, y: 1, z: 1 });
            list.push(Cmd::Barrier);
        }
        list.push(Cmd::SetPipeline(if by_column { pipeline } else { each }));
        list.bind(binding::DESC, desc);
        list.bind(binding::JOBS, jobs_buf);
        list.bind(binding::OUT, out);
        list.push_constants(&[batch.len() as u32, *custom as u32, land as u32]);
        list.push(Cmd::Dispatch { x: batch.len() as u32, y: 1, z: 1 });
        super::cube_times::stamp_all(batch.iter().map(|j| j.pos), super::cube_times::Stage::Dispatched);
        crate::diag::TERRAIN_GPU.add(batch.len() as u64);
        crate::diag::TERRAIN_GPU_ALL.fetch_add(batch.len() as u64, Ordering::Relaxed);
        list.push(Cmd::Barrier);
        s.flight = batch;
    }
    // tile-key: end skip
}

/// Copies a cube column's cubes out of what the GPU made, works out its starts (`features::warm`)
/// and hands its cubes on to be finished.
fn unpack_column(x: i32, z: i32, jobs: Vec<(usize, Job)>, back: Arc<Readback>) {
    use super::cube_times as ct;
    let timed = ct::on();
    let t = std::time::Instant::now();
    // chiacraft (U1, `core:unpack_drop_first`): cubes left behind dropped before
    // their copy and their column's starts are worked out (most of this pool's
    // work while flying fast went to columns the camera had passed).
    let first = super::terrain::cube_queue_near() && unpack_drop_first();
    if timed {
        ct::stamp_all(jobs.iter().map(|(_, j)| j.pos), ct::Stage::UnpackStart);
    }
    let (dim, seed) = (jobs[0].1.dim, jobs[0].1.seed);
    let mut dropped = 0u64;
    let made: Vec<(Job, Vec<u32>)> = jobs
        .into_iter()
        .filter_map(|(i, job)| {
            if first && super::terrain::left_behind(job.pos) {
                super::terrain::drop_job(&job.done, job.epoch, job.pos, 1);
                dropped += 1;
                return None;
            }
            Some((job, back.cube(i).to_vec()))
        })
        .collect();
    drop(back);
    if timed {
        use std::sync::atomic::Ordering::Relaxed;
        ct::UNPACK_COLUMNS.fetch_add(1, Relaxed);
        ct::UNPACK_COPIED.fetch_add(made.len() as u64, Relaxed);
        ct::UNPACK_DROPPED.fetch_add(dropped, Relaxed);
        ct::UNPACK_COPY_NS.fetch_add(t.elapsed().as_nanos() as u64, Relaxed);
    }
    if made.is_empty() {
        if timed {
            ct::UNPACK_SKIPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        return;
    }
    // chiacraft (gpu-land): with `core:terrain_check`, the column's heights made with the GPU
    // landform against the CPU's; on any difference its cubes are made on the CPU instead.
    if checking() && made.first().is_some_and(|(j, _)| !j.land.is_empty()) {
        let cols = unpack_columns(&made[0].1);
        let differ = content().dims[dim as usize]
            .terrain
            .as_ref()
            .map_or(0, |t| t.check_gpu_columns(seed, x, z, &cols));
        if differ > 0 {
            for (job, _) in made {
                crate::client_terrain().spawn(move || cpu(job));
            }
            return;
        }
    }
    // chiacraft (gpu-land): no CPU-made heights for `warm`'s columns (X4), so the GPU's columns
    // of this cube column kept before it (`finish` keeps them too, after).
    if made.first().is_some_and(|(j, _)| !j.land.is_empty()) {
        if let Some(t) = content().dims[dim as usize].terrain.as_ref() {
            t.keep_given(seed, x, z, &unpack_columns(&made[0].1));
        }
    }
    // chiacraft (unpack order U2, `core:unpack_warm`): 1 the column's starts worked out here, before
    // its cubes go on (as before); 2 on a pool of their own, nearest the flight first, its cubes
    // handed on at once; 0 not ahead at all, the column's first cube to be finished works them out
    // (the finish pool takes the nearest first). The starts are the same either way.
    match unpack_warm() {
        1 => warm_column(dim, seed, x, z),
        2 => {
            let score = cube_score(IVec3::new(x, 0, z), super::lod::ahead::points());
            WARMING
                .lock()
                .unwrap()
                .push(Warming { score, seq: FINISH_SEQ.fetch_add(1, Ordering::Relaxed), dim, seed, x, z });
            warming().spawn(|| {
                super::cube_times::busy(super::cube_times::WARM, || {
                    if let Some(Warming { dim, seed, x, z, .. }) = pop_warming() {
                        warm_column(dim, seed, x, z);
                    }
                })
            });
        }
        _ => {}
    }
    let near = super::terrain::cube_queue_near();
    for (job, words) in made {
        // chiacraft (lod-ab 11-29): never finished for a place left behind.
        if near && super::terrain::left_behind(job.pos) {
            super::terrain::drop_job(&job.done, job.epoch, job.pos, 1);
            continue;
        }
        super::cube_times::stamp(job.pos, super::cube_times::Stage::Unpacked);
        if !near {
            crate::client_terrain().spawn(move || {
                super::cube_times::busy(super::cube_times::FINISH, || {
                    super::cube_times::stamp(job.pos, super::cube_times::Stage::FinishStart);
                    finish(job, unpack(&words))
                })
            });
            continue;
        }
        // N1: each task the pool runs takes the best cube waiting, not its own: the
        // pool has no priorities, so the order lives in `FINISHING`.
        let score = cube_score(job.pos, super::lod::ahead::points());
        FINISHING
            .lock()
            .unwrap()
            .push(Finishing { score, seq: FINISH_SEQ.fetch_add(1, Ordering::Relaxed), job, words });
        crate::client_terrain().spawn(run_pooled);
    }
}

/// Works out the starts of cube column (`x`, `z`) (`features::warm`), timed with `core:load_times`.
fn warm_column(dim: u32, seed: u64, x: i32, z: i32) {
    use super::cube_times as ct;
    let timed = ct::on();
    let t = std::time::Instant::now();
    crate::features::warm(content(), dim, seed, x, z, timed);
    if timed {
        use std::sync::atomic::Ordering::Relaxed;
        ct::UNPACK_WARMED.fetch_add(1, Relaxed);
        ct::UNPACK_WARM_NS.fetch_add(t.elapsed().as_nanos() as u64, Relaxed);
    }
}

/// chiacraft (unpack order U2): a cube column waiting for its starts to be worked out on the warm
/// pool (`core:unpack_warm` 2), best (lowest score, then oldest) first.
struct Warming {
    score: i64,
    seq: u64,
    dim: u32,
    seed: u64,
    x: i32,
    z: i32,
}

impl PartialEq for Warming {
    fn eq(&self, o: &Self) -> bool {
        (self.score, self.seq) == (o.score, o.seq)
    }
}
impl Eq for Warming {}
impl PartialOrd for Warming {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Warming {
    // A max-heap: the lowest score, then the lowest number, is the greatest.
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        (o.score, o.seq).cmp(&(self.score, self.seq))
    }
}

static WARMING: std::sync::Mutex<std::collections::BinaryHeap<Warming>> = std::sync::Mutex::new(std::collections::BinaryHeap::new());
static WARM_SCORED: std::sync::Mutex<Option<Stretch>> = std::sync::Mutex::new(None);

fn pop_warming() -> Option<Warming> {
    let mut heap = WARMING.lock().unwrap();
    rescore(&mut heap, &WARM_SCORED, |w| IVec3::new(w.x, 0, w.z), |w| &mut w.score);
    heap.pop()
}

/// chiacraft (U2): `core:unpack_warm` (2 since U4; 1 as before), read once.
fn unpack_warm() -> u32 {
    static N: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *N.get_or_init(|| crate::config::by_name("core:unpack_warm").map_or(2, |id| crate::config::get(id) as u32))
}

/// The warm pool's threads (`core:unpack_warm` 2): as many as the unpacking pool's.
/// chiacraft (near-threads, 12-06): `core:warm_threads` sets it apart (0, default: the unpacking
/// pool's): at 20x view 32 the 4 were 100 % busy (c28, 5090 pack off).
pub fn warm_threads() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| match crate::config::by_name("core:warm_threads").map_or(0, |id| crate::config::get(id) as usize) {
        0 => unpack_threads(),
        n => n.clamp(1, 64),
    })
}

fn warming() -> &'static rayon::ThreadPool {
    static POOL: crate::Pool = crate::Pool::new();
    crate::pool(&POOL, "terrain warm", warm_threads(), true)
}

/// The best cube waiting in `FINISHING`, finished.
fn finish_best() {
    super::cube_times::busy(super::cube_times::FINISH, || {
        let Some(Finishing { job, words, .. }) = pop_finishing() else { return };
        if super::terrain::left_behind(job.pos) {
            super::terrain::drop_job(&job.done, job.epoch, job.pos, 2);
            return;
        }
        super::cube_times::stamp(job.pos, super::cube_times::Stage::FinishStart);
        finish(job, unpack(&words))
    })
}

/// chiacraft (near cubes C): mods' heights for cube columns asked (`custom_heights`), waiting for
/// the finish pool. With `core:custom_first` every task of the pool takes one of these before a
/// cube to finish (`run_pooled`): the pool has no priorities, and they waited behind every cube
/// queued before them (nc35 t4x1, Ultra view 32 at 20x: the "custom" stage 396-767 ms p50 at the
/// peak, the pool 99-100 % busy).
type Work = Box<dyn FnOnce() + Send>;

/// chiacraft (custom stage C3): a cube column's mods' heights waiting, best (lowest score: the
/// column's distance to the stretch the camera flies, then oldest) first, as the unpack and finish
/// queues are; before, a first-come queue (custom stage 290 ms p50 for near cubes at Ultra 20x,
/// the same in every band).
struct Custom {
    score: i64,
    seq: u64,
    x: i32,
    z: i32,
    work: Work,
}

impl PartialEq for Custom {
    fn eq(&self, o: &Self) -> bool {
        (self.score, self.seq) == (o.score, o.seq)
    }
}
impl Eq for Custom {}
impl PartialOrd for Custom {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Custom {
    // A max-heap: the lowest score, then the lowest number, is the greatest.
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        (o.score, o.seq).cmp(&(self.score, self.seq))
    }
}

static CUSTOMS: std::sync::Mutex<std::collections::BinaryHeap<Custom>> = std::sync::Mutex::new(std::collections::BinaryHeap::new());
static CUSTOM_SCORED: std::sync::Mutex<Option<Stretch>> = std::sync::Mutex::new(None);

fn pop_custom() -> Option<Work> {
    let mut heap = CUSTOMS.lock().unwrap();
    rescore(&mut heap, &CUSTOM_SCORED, |c| IVec3::new(c.x, 0, c.z), |c| &mut c.score);
    heap.pop().map(|c| c.work)
}

/// Runs `work` (cube column (`x`, `z`)'s mods' heights) on the finish pool: with
/// `core:custom_first` before any cube to finish, nearest the flight first (custom stage C3);
/// otherwise in turn behind them, as before. The same heights either way. (C2, a pool of their
/// own, was taken out: it hung loading after a /tp, nc59 c2a, cause unknown.)
pub fn spawn_custom(x: i32, z: i32, work: Work) {
    if !custom_first() {
        crate::client_terrain().spawn(work);
        return;
    }
    let score = cube_score(IVec3::new(x, 0, z), super::lod::ahead::points());
    CUSTOMS
        .lock()
        .unwrap()
        .push(Custom { score, seq: FINISH_SEQ.fetch_add(1, Ordering::Relaxed), x, z, work });
    crate::client_terrain().spawn(run_pooled);
}

/// One piece of the finish pool's queued work: a cube column's mods' heights if one waits (only
/// with `core:custom_first`), else the best cube to finish. As many tasks are spawned as pieces
/// are queued, so each piece is run once.
fn run_pooled() {
    match pop_custom() {
        Some(work) => work(),
        None => finish_best(),
    }
}

/// chiacraft (near cubes C): `core:custom_first`, read once.
fn custom_first() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::by_name("core:custom_first").is_some_and(|id| crate::config::get(id) != 0.0))
}

/// chiacraft (near cubes): a cube column back from the GPU waiting to be unpacked, best (lowest
/// score, then oldest) first (`core:unpack_near_first`).
struct Unpacking {
    score: i64,
    seq: u64,
    x: i32,
    z: i32,
    jobs: Vec<(usize, Job)>,
    back: Arc<Readback>,
}

impl PartialEq for Unpacking {
    fn eq(&self, o: &Self) -> bool {
        (self.score, self.seq) == (o.score, o.seq)
    }
}
impl Eq for Unpacking {}
impl PartialOrd for Unpacking {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Unpacking {
    // A max-heap: the lowest score, then the lowest number, is the greatest.
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        (o.score, o.seq).cmp(&(self.score, self.seq))
    }
}

static UNPACKING: std::sync::Mutex<std::collections::BinaryHeap<Unpacking>> = std::sync::Mutex::new(std::collections::BinaryHeap::new());

/// chiacraft (near cubes): `core:unpack_near_first`, read once.
fn unpack_near_first() -> bool {
    static ID: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    ID.get_or_init(|| crate::config::by_name("core:unpack_near_first"))
        .is_none_or(|id| crate::config::get(id) != 0.0)
}

/// The unpacking pool's threads: chiacraft (near cubes, 12-01) `core:unpack_threads` (4, as the
/// constant it was), read once when the pool starts.
pub fn unpack_threads() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| crate::config::by_name("core:unpack_threads").map_or(4, |id| (crate::config::get(id) as usize).clamp(1, 32)))
}

/// chiacraft (U1): `core:unpack_drop_first`, read as each column is unpacked.
fn unpack_drop_first() -> bool {
    static ID: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    ID.get_or_init(|| crate::config::by_name("core:unpack_drop_first"))
        .is_none_or(|id| crate::config::get(id) != 0.0)
}

fn unpacking() -> &'static rayon::ThreadPool {
    static POOL: crate::Pool = crate::Pool::new();
    crate::pool(&POOL, "terrain unpack", unpack_threads(), true)
}

fn enabled() -> bool {
    let c = content();
    c.game
        .catalog
        .ids(entries::CONFIG)
        .get("core:terrain_gpu")
        .is_none_or(|&id| crate::config::get(id) != 0.0)
}

/// chiacraft: `core:terrain_columns`: each cube column's columns once per batch (`columns`).
fn by_column() -> bool {
    content()
        .game
        .catalog
        .ids(entries::CONFIG)
        .get("core:terrain_columns")
        .is_none_or(|&id| crate::config::get(id) != 0.0)
}

pub(in crate::client) fn checking() -> bool {
    let c = content();
    c.game
        .catalog
        .ids(entries::CONFIG)
        .get("core:terrain_check")
        .is_some_and(|&id| crate::config::get(id) != 0.0)
}

/// A buffer of at least `bytes`, made again when too small.
fn sized(gpu: &mut dyn Backend, slot: &mut Option<(BufferId, usize)>, bytes: usize, usage: u32, label: &str) -> BufferId {
    match *slot {
        Some((b, size)) if size >= bytes => b,
        old => {
            if let Some((b, _)) = old {
                gpu.destroy_buffer(b);
            }
            let b = gpu.create_buffer(bytes.max(4) as u64, usage, label);
            *slot = Some((b, bytes));
            b
        }
    }
}

/// The CPU's way, for jobs the GPU cannot take.
fn cpu(job: Job) {
    let c = content();
    let mut cube = crate::server::dim::generate(c, job.dim, job.seed, job.pos);
    done(c, job, &mut cube);
}

/// Unpacks what the GPU made and finishes the cube like the CPU would.
/// A cube as the GPU made it: blocks, biomes, columns.
type Unpacked = (Vec<u32>, [u16; 256], [TerrainColumn; 256]);

/// A cube's columns as the GPU made them (`unpack`'s third part).
fn unpack_columns(w: &[u32]) -> [TerrainColumn; 256] {
    use crate::gpu_layout::terrain::out;
    let half = |at: usize, i: usize| ((w[at + i / 2] >> ((i & 1) * 16)) & 0xFFFF) as u16;
    std::array::from_fn(|i| TerrainColumn {
        height: w[out::HEIGHTS as usize + i] as i32,
        biome: half(out::COLUMN_BIOMES as usize, i) as u32,
    })
}

fn unpack(w: &[u32]) -> Unpacked {
    let blocks: Vec<u32> = (0..4096)
        .map(|i| (w[i / 2] >> ((i & 1) * 16)) & 0xFFFF)
        .collect();
    let half = |at: usize, i: usize| ((w[at + i / 2] >> ((i & 1) * 16)) & 0xFFFF) as u16;
    use crate::gpu_layout::terrain::out;
    let biomes: [u16; 256] = std::array::from_fn(|i| half(out::BIOMES as usize, i));
    let cols: [TerrainColumn; 256] = std::array::from_fn(|i| TerrainColumn {
        height: w[out::HEIGHTS as usize + i] as i32,
        biome: half(out::COLUMN_BIOMES as usize, i) as u32,
    });
    (blocks, biomes, cols)
}

/// chiacraft (lod-ab 11-29, N1): a cube's place in the queues, its column's distance (blocks) to the
/// stretch from the camera to where it will be (`lod::ahead`).
pub(super) fn cube_score(pos: IVec3, stretch: (glam::DVec2, glam::DVec2)) -> i64 {
    let p = glam::DVec2::new(pos.x as f64 * 16.0 + 8.0, pos.z as f64 * 16.0 + 8.0);
    super::lod::ahead::to_stretch(p, stretch) as i64
}

/// Cubes back from the GPU waiting to be finished, best (lowest score, then oldest) first.
struct Finishing {
    score: i64,
    seq: u64,
    job: Job,
    words: Vec<u32>,
}

impl PartialEq for Finishing {
    fn eq(&self, o: &Self) -> bool {
        (self.score, self.seq) == (o.score, o.seq)
    }
}
impl Eq for Finishing {}
impl PartialOrd for Finishing {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Finishing {
    // A max-heap: the lowest score, then the lowest number, is the greatest.
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        (o.score, o.seq).cmp(&(self.score, self.seq))
    }
}

static FINISHING: std::sync::Mutex<std::collections::BinaryHeap<Finishing>> = std::sync::Mutex::new(std::collections::BinaryHeap::new());
static FINISH_SEQ: AtomicU64 = AtomicU64::new(0);

/// chiacraft (unpack order U1, `core:queue_rescore`): how far (blocks) either end of the stretch
/// moves before a waiting queue's scores are worked out again.
const RESCORE_BLOCKS: f64 = 16.0;
pub(super) type Stretch = (glam::DVec2, glam::DVec2);
static UNPACK_SCORED: std::sync::Mutex<Option<Stretch>> = std::sync::Mutex::new(None);
static FINISH_SCORED: std::sync::Mutex<Option<Stretch>> = std::sync::Mutex::new(None);

/// chiacraft (U1): `heap`'s scores worked out again for the stretch now, when either end moved
/// `RESCORE_BLOCKS` or more since they were (`core:queue_rescore`); a score taken when the cube
/// came back is a place the camera has left at 20x within ~0.1 s. Off: kept as pushed, as before.
/// Only the order changes.
pub(super) fn rescore<T: Ord>(
    heap: &mut std::collections::BinaryHeap<T>,
    scored: &std::sync::Mutex<Option<Stretch>>,
    pos: impl Fn(&T) -> IVec3,
    score: impl Fn(&mut T) -> &mut i64,
) {
    if heap.len() < 2 || !queue_rescore() {
        return;
    }
    let now = super::lod::ahead::points();
    let mut last = scored.lock().unwrap();
    if last.is_some_and(|(a, b)| a.distance(now.0) < RESCORE_BLOCKS && b.distance(now.1) < RESCORE_BLOCKS) {
        return;
    }
    *last = Some(now);
    let t = std::time::Instant::now();
    let mut all = std::mem::take(heap).into_vec();
    for w in &mut all {
        let p = pos(w);
        *score(w) = cube_score(p, now);
    }
    let n = all.len() as u64;
    *heap = std::collections::BinaryHeap::from(all);
    if super::cube_times::on() {
        use super::cube_times as ct;
        ct::RESCORES.fetch_add(1, Ordering::Relaxed);
        ct::RESCORED.fetch_add(n, Ordering::Relaxed);
        ct::RESCORE_NS.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }
}

fn pop_unpacking() -> Option<Unpacking> {
    let mut heap = UNPACKING.lock().unwrap();
    rescore(&mut heap, &UNPACK_SCORED, |u| IVec3::new(u.x, 0, u.z), |u| &mut u.score);
    heap.pop()
}

fn pop_finishing() -> Option<Finishing> {
    let mut heap = FINISHING.lock().unwrap();
    rescore(&mut heap, &FINISH_SCORED, |f| f.job.pos, |f| &mut f.score);
    if !crate::features::skip_busy() {
        return heap.pop();
    }
    // chiacraft (load-priority, 12-06, `core:load_skip_busy`): a cube whose column's starts the warm
    // pool (or another finish task) is working out would wait for them inside `finish`: of the best
    // few, the first whose column is free goes; the ones passed over go back. All busy: the best.
    let mut passed = Vec::new();
    let mut taken = None;
    if finish_ready_first() {
        // chiacraft (near-threads, IDEAS:31, `core:finish_ready_first`): of the best 64, the first
        // whose column's starts are made already (nothing to work out or wait for), else the first
        // whose starts nobody is working out (this task works them out), else the best (waits).
        let c = content();
        let mut free = None;
        while passed.len() < READY_LOOK
            && let Some(f) = heap.pop()
        {
            let (d, s, x, z) = (f.job.dim, f.job.seed, f.job.pos.x, f.job.pos.z);
            if crate::features::starts_ready(c, d, s, x, z) {
                taken = Some(f);
                break;
            }
            if free.is_none() && !crate::features::starts_busy(c, d, s, x, z) {
                free = Some(passed.len());
            }
            passed.push(f);
        }
        if taken.is_none() && !passed.is_empty() {
            taken = Some(passed.remove(free.unwrap_or(0)));
        }
        heap.extend(passed);
        return taken;
    }
    while passed.len() < crate::features::SKIP_LOOK
        && let Some(f) = heap.pop()
    {
        if crate::features::starts_busy(content(), f.job.dim, f.job.seed, f.job.pos.x, f.job.pos.z) {
            passed.push(f);
        } else {
            taken = Some(f);
            break;
        }
    }
    let mut passed = passed.into_iter();
    let taken = taken.or_else(|| passed.next());
    heap.extend(passed);
    taken
}

/// How many of the best queued cubes `pop_finishing` looks through for one ready to finish.
const READY_LOOK: usize = 64;

/// chiacraft (near-threads, IDEAS:31): `core:finish_ready_first`, on unless set off, read once.
fn finish_ready_first() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::by_name("core:finish_ready_first").is_none_or(|id| crate::config::get(id) != 0.0))
}

/// chiacraft (U1): `core:queue_rescore` and `core:readback_copy`, read once.
fn queue_rescore() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::by_name("core:queue_rescore").is_some_and(|id| crate::config::get(id) != 0.0))
}

fn readback_copy() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::by_name("core:readback_copy").is_some_and(|id| crate::config::get(id) != 0.0))
}

/// chiacraft (U1): the one thread that copies batches out (`core:readback_copy`).
fn readback_copying() -> &'static rayon::ThreadPool {
    static POOL: crate::Pool = crate::Pool::new();
    crate::pool(&POOL, "terrain copy", 1, true)
}

fn finish(job: Job, (blocks, biomes, cols): Unpacked) {
    let t = std::time::Instant::now();
    let c = content();
    // chiacraft: its columns kept for the features of the cubes round it (`Terrain::keep_given`).
    if let Some(t) = c
        .dims
        .get(job.dim as usize)
        .and_then(|d| d.terrain.as_ref())
    {
        t.keep_given(job.seed, job.pos.x, job.pos.z, &cols);
    }
    // chiacraft (G1): two-phase finishing, the buried-only features left for phase B (`phase_b`).
    let cols = Arc::new(cols);
    let buried = if super::phase_b::on() { crate::features::buried_prefix(c, job.dim) } else { 0 };
    // chiacraft (G2): the first features the GPU put already.
    let from = gpu_ores(c, job.dim);
    let (mut cube, before) =
        crate::server::dim::finish_split(c, job.dim, job.seed, job.pos, blocks, biomes, Some(cols.clone()), false, buried, from);
    super::cube_times::stamp(job.pos, super::cube_times::Stage::PhaseA);
    GPU_CUBES.fetch_add(1, Ordering::Relaxed);
    let check = checking();
    if check {
        let want = crate::server::dim::generate(c, job.dim, job.seed, job.pos);
        // Split, its blocks are checked after phase B (`phase_b::check`).
        let differs = (0..4096).find(|&i| before.is_none() && cube.get(i) != want.get(i));
        let biome_differs = (0..256).find(|&i| cube.biome(i % 16, i / 16) != want.biome(i % 16, i / 16));
        // Light too, against the way it was done before (lit as it will be below).
        let mut lit = cube.clone();
        area::catch_up(&job.edits, job.pos, &mut lit);
        let mut old = lit.clone();
        crate::world::light::prelight(c, &mut lit, c.dims[job.dim as usize].sky_light);
        crate::world::light::prelight_reference(c, &mut old, c.dims[job.dim as usize].sky_light);
        let light_differs = (0..4096).find(|&i| lit.light(i) != old.light(i));
        if let Some(i) = light_differs {
            if GPU_MISMATCHES.fetch_add(1, Ordering::Relaxed) < 8 {
                log::warn!("prelight differs at cube {} block {i}: {:#x} instead of {:#x}", job.pos, lit.light(i), old.light(i));
            }
        }
        if differs.is_some() || biome_differs.is_some() {
            if GPU_MISMATCHES.fetch_add(1, Ordering::Relaxed) < 8 {
                match differs {
                    Some(i) => log::warn!("GPU terrain differs at cube {} block {i}: {} instead of {}", job.pos, cube.get(i), want.get(i)),
                    None => log::warn!("GPU terrain differs at cube {} in biomes", job.pos),
                }
            }
        }
    }
    let phase_b = before.map(|before| super::phase_b::Job {
        epoch: job.epoch,
        dim: job.dim,
        seed: job.seed,
        pos: job.pos,
        before,
        from,
        cols: Some(cols),
        edits: job.edits.clone(),
        done: job.done.clone(),
        air: (0..4096).any(|i| cube.get(i) == crate::content::AIR),
        check: check.then(|| (0..4096).map(|i| cube.get(i)).collect()),
    });
    done(c, job, &mut cube);
    if let Some(b) = phase_b {
        super::phase_b::push(b);
    }
    crate::diag::TERRAIN_FINISHED.add(1);
    crate::diag::TERRAIN_FINISH_NS.add(t.elapsed().as_nanos() as u64);
}

// tile-key: skip (near cube completions)
fn done(c: &Content, job: Job, cube: &mut Cube) {
    crate::server::dim::prepare(c, job.dim, &job.edits, job.pos, cube);
    super::cube_times::stamp(job.pos, super::cube_times::Stage::Prelit);
    if let Some(ticket) = &job.ticket {
        ticket.finished();
    }
    let _ = job
        .done
        .send((job.epoch, job.pos, std::mem::replace(cube, Cube::uniform(0, 0)), None));
}
// tile-key: end skip
