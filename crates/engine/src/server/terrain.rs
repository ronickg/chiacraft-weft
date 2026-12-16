//! Terrain described as data (`entry_kind::TERRAIN`): a base height plus height features, biome
//! rules that pick each column's biome and surface, water and caves. The dimension's mod
//! describes it, other mods edit it, and the merged result is evaluated here, so structures,
//! decorations and spawn search all read the same columns from one cache.
//!
//! Heights, masks and the fields rules look at are expressions (`abi::ExprStep`), run here and
//! by `shaders/terrain.wgsl` with the same integer math.
//!
//! chiacraft additions (kept beside upstream's expressions, ENGINE_CHANGES.md): a landform may
//! instead take its height from a CPU callback (`comp::terrain::CPU_HEIGHT`, `abi::FeatureArgs`)
//! over `weft_noise::fixed::Fields` (our land: rivers, lakes, karst, craters, reefs, tarns), whose
//! heights distant terrain gets from the CPU; the continent field's scale per dimension
//! (`comp::terrain::CONTINENT_SCALE`); what steep faces show for distant terrain
//! (`comp::terrain::FACES`); far crowns' leaves by the season (`comp::terrain::FAR_LEAVES`);
//! scatter thinning masks (`Mask`).

use std::sync::Arc;

use weft_abi::{self as abi, BiomeRule, Callback, ExprStep, ModId, TerrainColumn, expr as ek, rule_field as rf};
use weft_noise::cache::ColumnCache;
use weft_noise::fixed::{Fields, ONE, div_floor, erode, fbm, hash, perlin2, perlin3, q4, q12, ramp, salt, seed32, site};

use crate::entries::Entry;
use crate::gpu_layout::terrain::limit;

fn step(kind: u32, a: i32) -> ExprStep {
    ExprStep { kind, a, ..Default::default() }
}

fn noise(salt: u64, size: i32, octaves: i32) -> ExprStep {
    ExprStep { salt, b: octaves, ..step(ek::NOISE, size) }
}

/// The fields `edit.fields` names replace those of `rule`.
pub(crate) fn merge(rule: &mut BiomeRule, edit: &BiomeRule) {
    let has = |f: u32| edit.fields & f != 0;
    if has(rf::BIOME) {
        rule.biome.clone_from(&edit.biome);
    }
    if has(rf::RANGES) {
        for r in &edit.ranges {
            match rule.ranges.iter_mut().find(|x| x.name == r.name) {
                Some(x) => *x = r.clone(),
                None => rule.ranges.push(r.clone()),
            }
        }
    }
    if has(rf::HEIGHT) {
        rule.height = edit.height;
    }
    if has(rf::SURFACE) {
        (rule.top, rule.filler, rule.depth) = (edit.top.clone(), edit.filler.clone(), edit.depth);
    }
    if has(rf::UNDER) {
        (rule.under, rule.under_layers) = (edit.under.clone(), edit.under_layers);
    }
    if has(rf::DEEP_TOP) {
        (rule.deep_top, rule.deep_below) = (edit.deep_top.clone(), edit.deep_below);
    }
    if has(rf::BARE_ABOVE) {
        rule.bare_above = edit.bare_above;
    }
    if has(rf::FROZEN) {
        rule.ice.clone_from(&edit.ice);
    }
}

/// The most steps an expression may have.
const MAX_STEPS: usize = 256;

#[derive(Clone, Copy, Debug)]
pub struct Step {
    pub kind: u32,
    pub salt: u64,
    /// `ek::FIELD`: the field's index.
    pub a: i32,
    pub b: i32,
    pub c: i32,
}

/// An expression checked and with its field names turned into indices; empty means 0.
#[derive(Clone, Debug, Default)]
pub struct Expr(pub Vec<Step>);

/// The largest factor of a product, so it fits 32 bits.
const MUL_LIMIT: i32 = 46340;

impl Expr {
    /// `raw` checked; `field` finds the fields it may use by name.
    fn resolve(raw: &[ExprStep], field: &dyn Fn(&str) -> Option<usize>) -> Result<Expr, String> {
        if raw.len() > MAX_STEPS {
            return Err(format!("{} steps, at most {MAX_STEPS}", raw.len()));
        }
        let (mut depth, mut deepest) = (0usize, 0usize);
        let mut out = Vec::with_capacity(raw.len());
        for (i, s) in raw.iter().enumerate() {
            let pops = match s.kind {
                ek::CONST | ek::X | ek::Z | ek::FIELD => 0,
                ek::ABS | ek::RAMP => 1,
                ek::ADD | ek::SUB | ek::MUL | ek::DIV | ek::REM | ek::MIN | ek::MAX | ek::NOISE | ek::SITE => 2,
                ek::ERODE => 3,
                kind => return Err(format!("step {i} is of unknown kind {kind}")),
            };
            depth = depth
                .checked_sub(pops)
                .ok_or_else(|| format!("step {i} has too few values to work on"))?
                + 1;
            deepest = deepest.max(depth);
            let a = match s.kind {
                ek::FIELD => field(&s.name).ok_or_else(|| format!("no field named {}", s.name))? as i32,
                _ => s.a,
            };
            out.push(Step { kind: s.kind, salt: s.salt, a, b: s.b, c: s.c });
        }
        match depth {
            1 if deepest <= limit::DEPTH as usize => Ok(Expr(out)),
            1 => Err(format!("needs room for {deepest} values at once, at most {}", limit::DEPTH)),
            0 => Err("has no steps".into()),
            n => Err(format!("leaves {n} values instead of one")),
        }
    }

    /// Its value at (`x`, `z`) (Q4) given the values of the fields.
    pub fn eval(&self, fields: &[i32], seed: u64, x: i32, z: i32) -> i32 {
        let mut st = [0i32; limit::DEPTH as usize];
        let mut sp = 0usize;
        for s in &self.0 {
            let v = match s.kind {
                ek::CONST => s.a,
                ek::X => x,
                ek::Z => z,
                ek::FIELD => fields[s.a as usize],
                ek::ABS => {
                    sp -= 1;
                    st[sp].wrapping_abs()
                }
                ek::RAMP => {
                    sp -= 1;
                    ramp(st[sp], s.a, s.b)
                }
                ek::NOISE => {
                    sp -= 2;
                    fbm(seed32(seed, s.salt), st[sp], st[sp + 1], s.a, s.b as u32)
                }
                ek::SITE => {
                    sp -= 2;
                    site(seed32(seed, s.salt), st[sp], st[sp + 1], s.a, s.b, s.c)
                }
                ek::ERODE => {
                    sp -= 3;
                    erode(seed32(seed, s.salt), st[sp], st[sp + 1], st[sp + 2], s.a, s.b, s.c)
                }
                kind => {
                    sp -= 2;
                    let (l, r) = (st[sp], st[sp + 1]);
                    match kind {
                        ek::ADD => l.wrapping_add(r),
                        ek::SUB => l.wrapping_sub(r),
                        ek::MUL => (l.clamp(-MUL_LIMIT, MUL_LIMIT) * r.clamp(-MUL_LIMIT, MUL_LIMIT)) >> 12,
                        ek::DIV if r == 0 => 0,
                        ek::DIV => l.wrapping_div(r),
                        ek::REM => div_floor(l, r.max(1)).1,
                        ek::MIN => l.min(r),
                        _ => l.max(r),
                    }
                }
            };
            st[sp] = v;
            sp += 1;
        }
        if sp == 0 { 0 } else { st[0] }
    }

    /// chiacraft (cpu-terrain): its steps as the CPU compiler's (`weft_noise::expr::Op`).
    fn ops(&self) -> Vec<weft_noise::expr::Op> {
        use weft_noise::expr::Op;
        self.0
            .iter()
            .map(|s| match s.kind {
                ek::CONST => Op::Const(s.a),
                ek::X => Op::X,
                ek::Z => Op::Z,
                ek::FIELD => Op::Field(s.a as usize),
                ek::ADD => Op::Add,
                ek::SUB => Op::Sub,
                ek::MUL => Op::Mul,
                ek::DIV => Op::Div,
                ek::REM => Op::Rem,
                ek::MIN => Op::Min,
                ek::ABS => Op::Abs,
                ek::RAMP => Op::Ramp(s.a, s.b),
                ek::NOISE => Op::Noise { salt: s.salt, scale: s.a, octaves: s.b as u32 },
                ek::SITE => Op::Site { salt: s.salt, spacing: s.a, chance: s.b, radius: s.c },
                ek::ERODE => Op::Erode { salt: s.salt, scale: s.a, strength: s.b, gully: s.c },
                // `resolve` let no other kind through; MAX is what `eval` does with the rest.
                _ => Op::Max,
            })
            .collect()
    }

    /// Whether it uses the field with index `field`.
    fn uses(&self, field: usize) -> bool {
        self.0
            .iter()
            .any(|s| s.kind == ek::FIELD && s.a as usize == field)
    }
}

/// A named value over the world's columns that rules can ask for and expressions can use.
#[derive(Clone)]
pub struct Field {
    pub name: String,
    pub expr: Expr,
}

/// The height a feature adds is held to this (Q4, 16384 blocks) before its strength scales it.
const HEIGHT_LIMIT: i32 = 1 << 18;

#[derive(Clone)]
pub struct Feature {
    pub name: String,
    /// Q4.
    pub height: Expr,
    /// 0 to `ONE`; nothing is added where it isn't above 0. `None`: `ONE` everywhere.
    pub mask: Option<Expr>,
    /// chiacraft: its height from a CPU callback (`abi::FeatureArgs`) instead of `height`: the
    /// GPU can't run it, so distant terrain gets these heights from the CPU.
    pub custom: Option<(ModId, Callback)>,
    /// chiacraft (far-g4a): the same heights for many points in one call (`abi::FeatureBatchArgs`).
    pub custom_batch: Option<(ModId, Callback)>,
    /// chiacraft (gpu-land): its twin on the GPU (`abi::GpuLandform`), with `core:gpu_land` run
    /// there instead of `custom`, and the callback giving the tables it reads for an area.
    pub gpu: Option<GpuLand>,
}

/// chiacraft (gpu-land): a CPU landform's WGSL twin (`comp::terrain::GPU_HEIGHT`).
#[derive(Clone)]
pub struct GpuLand {
    pub source: std::sync::Arc<str>,
    pub entry: String,
    pub tables: (ModId, Callback),
}

impl GpuLand {
    /// The words its WGSL reads for the points (`x0..=x1`, `z0..=z1`, blocks) of one job.
    pub fn tables(&self, f: &Fields, [x0, z0, x1, z1]: [i32; 4]) -> Vec<i32> {
        self.ask(f, [x0, z0, x1, z1], &[], &[])
    }

    /// chiacraft (gpu-land tiles): the words for groups of points (`points` x, z pairs, blocks;
    /// group `g` up to pair `ends[g]`): a word per group holding where its table starts (from
    /// the first word), then the tables (`abi::GpuTablesArgs`).
    pub fn tables_groups(&self, f: &Fields, points: &[i32], ends: &[u32]) -> Vec<i32> {
        self.ask(f, [0; 4], points, ends)
    }

    /// chiacraft (rf2, 12-11, `core:alloc_reuse`): `tables_groups` into `out` (its words replaced),
    /// so a kept buffer can take them; the room it was asked to have (more than it holds after).
    pub fn tables_groups_into(&self, f: &Fields, points: &[i32], ends: &[u32], out: &mut Vec<i32>) -> usize {
        self.ask_into(f, [0; 4], points, ends, out)
    }

    fn ask(&self, f: &Fields, rect: [i32; 4], points: &[i32], ends: &[u32]) -> Vec<i32> {
        let mut out = Vec::new();
        let _ = self.ask_into(f, rect, points, ends, &mut out);
        out
    }

    fn ask_into(&self, f: &Fields, [x0, z0, x1, z1]: [i32; 4], points: &[i32], ends: &[u32], out: &mut Vec<i32>) -> usize {
        // A tile's tables run to tens of thousands of words: room for the largest of its kind
        // asked so far, so the mod's work is rarely done twice.
        use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
        static ROOM: [AtomicUsize; 2] = [AtomicUsize::new(1024), AtomicUsize::new(1024)];
        let room = &ROOM[usize::from(!ends.is_empty())];
        out.clear();
        out.resize(room.load(Relaxed), 0);
        loop {
            let mut args = abi::GpuTablesArgs {
                seed: f.seed,
                continent_scale: f.continent_scale,
                x0,
                z0,
                x1,
                z1,
                cap: out.len() as u32,
                len: 0,
                out: out.as_mut_ptr(),
                groups: ends.len() as u32,
                points: if ends.is_empty() { std::ptr::null() } else { points.as_ptr() },
                ends: if ends.is_empty() { std::ptr::null() } else { ends.as_ptr() },
            };
            crate::host::invoke(self.tables.0, self.tables.1, &mut args);
            let n = args.len as usize;
            if n <= out.len() {
                let asked = out.len();
                out.truncate(n);
                return asked;
            }
            room.fetch_max(n.next_power_of_two(), Relaxed);
            out.clear();
            out.resize(n, 0);
        }
    }
}

impl Feature {
    /// Its height (Q4) at (`x`, `z`) (Q4) given the fields' values, before its mask.
    pub fn height_with(&self, fields: &[i32], f: &Fields, x: i32, z: i32) -> i32 {
        match self.custom {
            Some(_) => self.height_at(f, x, z),
            None => self.height.eval(fields, f.seed, x, z),
        }
    }

    /// A CPU-made feature's height (Q4) at (`x`, `z`) (Q4), before its mask (distant terrain asks
    /// for these); 0 for one made of steps.
    pub fn height_at(&self, f: &Fields, x: i32, z: i32) -> i32 {
        let Some((owner, cb)) = self.custom else { return 0 };
        let mut args = abi::FeatureArgs { seed: f.seed, continent_scale: f.continent_scale, x, z, height: 0 };
        crate::host::invoke(owner, cb, &mut args);
        args.height
    }

    /// chiacraft (far-g4a): `height_at` at each (`xs[i]`, `zs[i]`) into `out[i]`: one call for
    /// them all where the mod gives a batch callback and `core:custom_batch` is on (the default),
    /// otherwise one call each. 0 for one made of steps.
    pub fn heights_at(&self, f: &Fields, xs: &[i32], zs: &[i32], out: &mut [i32]) {
        debug_assert!(xs.len() == zs.len() && zs.len() == out.len());
        match self.custom_batch.filter(|_| batch_on()) {
            Some((owner, cb)) if self.custom.is_some() => {
                let mut args = abi::FeatureBatchArgs {
                    seed: f.seed,
                    continent_scale: f.continent_scale,
                    n: out.len() as u32,
                    xs: xs.as_ptr(),
                    zs: zs.as_ptr(),
                    heights: out.as_mut_ptr(),
                };
                crate::host::invoke(owner, cb, &mut args);
            }
            _ => {
                for ((o, &x), &z) in out.iter_mut().zip(xs).zip(zs) {
                    *o = self.height_at(f, x, z);
                }
            }
        }
    }
}

/// chiacraft (far-g4a): `core:custom_batch`, CPU landforms' heights asked many points a call.
fn batch_on() -> bool {
    static ID: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    ID.get_or_init(|| crate::config::try_by_name("core:custom_batch"))
        .is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft: where a scatter's sites are thinned (`abi::ScatterDesc::thin`): an expression over
/// the standard fields (temperature, humidity, continent) only, run on the CPU near and far.
#[derive(Clone, Debug)]
pub struct Mask(Expr);

impl Mask {
    /// From the steps as sent; `None` for none or a malformed one (or one asking for a field of a
    /// terrain's own: thinning sees only the standard ones).
    pub fn from_steps(steps: &[ExprStep]) -> Option<Mask> {
        if steps.is_empty() {
            return None;
        }
        Expr::resolve(steps, &|n| STANDARD_FIELDS.iter().position(|s| *s == n))
            .ok()
            .map(Mask)
    }

    /// Its steps, its fields' indices in `STANDARD_FIELDS` order (temperature, humidity,
    /// continent), for distant terrain's description.
    pub fn expr(&self) -> &Expr {
        &self.0
    }

    /// Its value (Q12) at (`x`, `z`) (Q4).
    pub fn value(&self, f: &Fields, x: i32, z: i32) -> i32 {
        let v = [f.temperature(x, z), f.humidity(x, z), f.continent(x, z)];
        self.0.eval(&v, f.seed, x, z)
    }
}

/// A biome rule with names resolved: block states and biome ids.
#[derive(Clone)]
pub struct Rule {
    pub biome: u32,
    /// Index into `Terrain::fields`, then the range the field must be in (Q12).
    pub ranges: Vec<Cond>,
    pub height: (i32, i32),
    pub top: Option<u32>,
    pub filler: Option<u32>,
    pub depth: i32,
    pub under: Option<(u32, i32)>,
    pub deep_top: Option<(u32, i32)>,
    pub bare_above: Option<i32>,
    pub ice: Option<u32>,
}

/// A rule's condition: field `field` in `lo <= value < hi` (Q12). chiacraft (terrain-wins): the
/// value is the field less `per_block` (Q20 field units a block) times the column's height above
/// `from`, so a climate field can be cooled by height (`abi::RuleRange::per_block`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cond {
    pub field: usize,
    pub lo: i32,
    pub hi: i32,
    pub per_block: i32,
    pub from: i32,
}

impl Cond {
    /// The value this condition tests for a column `height` high whose field values are `v`: the
    /// same integers as `terrain.wgsl`'s rule loop.
    pub fn value(&self, v: &[i32], height: i32) -> i32 {
        let up = (height - self.from).clamp(-32767, 32767);
        v[self.field].wrapping_sub(self.per_block.wrapping_mul(up) >> 8)
    }

    pub fn holds(&self, v: &[i32], height: i32) -> bool {
        let x = self.value(v, height);
        x >= self.lo && x < self.hi
    }
}

/// `per_block` (field units a block) as `Cond::per_block` (Q20).
pub fn per_block_q20(per_block: f64) -> i32 {
    (per_block * (1 << 20) as f64)
        .round()
        .clamp(-65536.0, 65536.0) as i32
}

#[derive(Clone)]
pub struct Caves {
    pub lava: u32,
    pub lava_from: i32,
    pub lava_to: i32,
}

#[derive(Clone)]
pub struct CaveBiome {
    pub biome: u32,
    pub depth: i32,
    /// Q4, Q12.
    pub size: i32,
    pub threshold: i32,
}

/// The columns of one column of cubes.
pub struct Columns {
    pub cols: [TerrainColumn; 256],
    pub rules: [u32; 256],
}

pub struct Terrain {
    pub stone: u32,
    /// Q4.
    pub base: i32,
    pub sea: Option<(i32, u32)>,
    /// Computed in this order, each only from those before it. Those nothing uses are empty.
    pub fields: Vec<Field>,
    pub features: Vec<Feature>,
    pub rules: Vec<Rule>,
    pub caves: Option<Caves>,
    /// Biomes of cubes deep underground.
    pub cave_biomes: Vec<CaveBiome>,
    /// chiacraft: what steep faces show (`comp::terrain::FACES`): from what fall, whose callback.
    pub faces: Option<Faces>,
    /// chiacraft: far crowns' leaves by the time of year (`comp::terrain::FAR_LEAVES`), whose
    /// callback.
    pub far_leaves: Option<FarLeaves>,
    /// chiacraft (far-inland-water): water over columns above the sea for distant terrain
    /// (`comp::terrain::FAR_WATER`), whose callback.
    pub far_water: Option<FarWater>,
    /// chiacraft: the continent noise's scale (Q4, `comp::terrain::CONTINENT_SCALE`; the
    /// `continent` field follows it).
    pub continent_scale: i32,
    cache: ColumnCache<Columns>,
    /// chiacraft: the columns of cubes the GPU made (the same as `compute`'s: lod-ab checked
    /// 5 M of them), for the features of the cubes round them, which otherwise worked the whole
    /// cube column out again on the CPU.
    given: ColumnCache<[TerrainColumn; 256]>,
    /// Column heights every 4 blocks over a cube's columns and its +X/+Z edge (5 x 5): caves
    /// measure depth from this smoothed surface, so steep slopes do not leave single-column
    /// pillars.
    corners: ColumnCache<[i32; 25]>,
    /// chiacraft (unpack order U2, `core:column_memo`): single columns worked out (`column`), kept
    /// per cube column (`memo_word`; 0 not yet), so a column asked again is not worked out again:
    /// the starts of a cube column look into the columns round its sites (a site's slope, a wall
    /// near it) and the sites of the cube columns next to it ask many of the same.
    memo: ColumnCache<[std::sync::atomic::AtomicU64; 256]>,
    /// chiacraft (column-cheap, `core:lazy_fields`): which fields (bits, `fields` order) the
    /// features read, and each rule (`rules` order) — each with the fields those read in turn.
    feature_fields: u32,
    rule_fields: Vec<u32>,
    /// chiacraft (cpu-terrain, `core:terrain_cpu_compiled`): the expressions compiled for the last
    /// seed asked (`Terrain::cpu`).
    cpu: std::sync::Mutex<Option<Arc<CpuTerrain>>>,
}

/// chiacraft (cpu-terrain): `core:terrain_cpu_compiled`, on by default. Read once.
fn cpu_compiled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::try_by_name("core:terrain_cpu_compiled").is_some_and(|id| crate::config::get(id) != 0.0))
}

/// chiacraft (cpu-terrain): a terrain's expressions compiled for one seed (`weft_noise::expr`):
/// the fields in order, each feature's mask, and the heights of those made of steps.
struct CpuTerrain {
    seed: u64,
    fields: Vec<weft_noise::expr::Compiled>,
    masks: Vec<Option<weft_noise::expr::Compiled>>,
    heights: Vec<Option<weft_noise::expr::Compiled>>,
}

/// chiacraft (column-cheap): `core:lazy_fields`, on by default since nc94/nc97. Read once.
fn lazy_fields() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::config::try_by_name("core:lazy_fields").is_some_and(|id| crate::config::get(id) != 0.0))
}

/// chiacraft (U2): `core:column_memo`, off by default.
fn column_memo() -> bool {
    static ID: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    ID.get_or_init(|| crate::config::try_by_name("core:column_memo"))
        .is_some_and(|id| crate::config::get(id) != 0.0)
}

/// A column as the memo keeps it (never 0), if its biome fits.
fn memo_word(c: TerrainColumn) -> Option<u64> {
    (c.biome < 1 << 31).then(|| 1 << 63 | (c.biome as u64) << 32 | c.height as u32 as u64)
}

fn memo_column(w: u64) -> Option<TerrainColumn> {
    (w != 0).then(|| TerrainColumn { height: w as u32 as i32, biome: ((w >> 32) & 0x7FFF_FFFF) as u32 })
}

/// chiacraft (near cubes X4): words per CPU-made feature in a cube job (`terrain_gpu::custom_heights`).
const CUSTOM_WORDS: usize = crate::gpu_layout::terrain::words::CUSTOM as usize;

thread_local! {
    /// chiacraft (near cubes X4): while a `warm` runs on this thread with `core:site_customs` on,
    /// the dimension's cube jobs' CPU-made heights (`DimensionDef::custom_cache`): a column worked
    /// out takes them there instead of running mods' code again (`column_worked_out`).
    static JOB_CUSTOMS: std::cell::Cell<*const ColumnCache<Vec<i32>>> = const { std::cell::Cell::new(std::ptr::null()) };
}

/// Sets `JOB_CUSTOMS` to `cache` until dropped.
pub struct JobCustoms(std::marker::PhantomData<*const ()>);
impl JobCustoms {
    pub fn new(cache: &ColumnCache<Vec<i32>>) -> JobCustoms {
        JOB_CUSTOMS.with(|g| g.set(cache));
        JobCustoms(std::marker::PhantomData)
    }
}
impl Drop for JobCustoms {
    fn drop(&mut self) {
        JOB_CUSTOMS.with(|g| g.set(std::ptr::null()));
    }
}

/// `core:terrain_check`: columns from the jobs' custom heights compared with the CPU's.
pub(crate) fn check_on() -> bool {
    static ID: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    ID.get_or_init(|| crate::config::try_by_name("core:terrain_check"))
        .is_some_and(|id| crate::config::get(id) != 0.0)
}
static CUSTOMS_CHECKED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static CUSTOMS_DIFFER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BATCH_CHECKED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BATCH_DIFFER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// chiacraft: a clone (a content switch keeps a dimension's definition) is the same terrain with
/// empty caches: what they held is computed again on demand.
impl Clone for Terrain {
    fn clone(&self) -> Terrain {
        let mut t = Terrain::new(
            self.stone,
            self.base,
            self.sea,
            self.fields.clone(),
            self.features.clone(),
            self.rules.clone(),
            self.caves.clone(),
            self.cave_biomes.clone(),
        );
        (t.faces, t.far_leaves, t.continent_scale) = (self.faces, self.far_leaves, self.continent_scale);
        t.far_water = self.far_water;
        t
    }
}

/// chiacraft: steep faces as the generator's own passes make them (`comp::terrain::FACES`), for
/// distant terrain: ground falling `fall` blocks or more shows what `face` says.
#[derive(Clone, Copy)]
pub struct Faces {
    pub fall: i32,
    pub owner: ModId,
    pub face: Callback,
}

impl Faces {
    /// What the face at `pos` (its column `height` high) shows instead of `block`.
    #[allow(clippy::too_many_arguments)]
    pub fn block(&self, seed: u64, dim: u32, pos: [i32; 3], height: i32, biome: u32, fall: i32, block: u32) -> u32 {
        let mut a = abi::FaceArgs { seed, dim, pos, height, biome, fall, block };
        crate::host::invoke(self.owner, self.face, &mut a);
        a.block
    }
}

/// chiacraft: far crowns' leaves by the time of year (`comp::terrain::FAR_LEAVES`).
#[derive(Clone, Copy)]
pub struct FarLeaves {
    pub owner: ModId,
    pub call: Callback,
}

impl FarLeaves {
    /// The state crowns of `state` leaves are drawn in at day time `time`.
    pub fn state(&self, time: u64, state: u32) -> u32 {
        let mut a = abi::FarLeavesArgs { time, state };
        crate::host::invoke(self.owner, self.call, &mut a);
        a.state
    }
}

/// chiacraft (far-inland-water): water over columns above the sea (`comp::terrain::FAR_WATER`).
#[derive(Clone, Copy)]
pub struct FarWater {
    pub owner: ModId,
    pub call: Callback,
}

impl FarWater {
    /// The top block of the water over column (`x`, `z`), its ground `ground` high, if any.
    pub fn level(&self, seed: u64, dim: u32, x: i32, z: i32, ground: i32) -> Option<i32> {
        let mut a = abi::FarWaterArgs { seed, dim, x, z, ground, level: i32::MIN };
        crate::host::invoke(self.owner, self.call, &mut a);
        (a.level > ground).then_some(a.level)
    }
}

/// The standard fields' names, in the order `standard_fields` gives them.
const STANDARD_FIELDS: [&str; 3] = ["temperature", "humidity", "continent"];

/// The fields every terrain has, climate and continentalness (about -1.4..1.4, Q12), which
/// a terrain may declare again; the continent field's land masses `continent_scale` (Q4) across
/// (chiacraft). The same integers as `weft_noise::fixed::Fields` (our land's CPU copies read those).
fn standard_fields(continent_scale: i32) -> Vec<abi::TerrainField> {
    let field = |name: &str, value| abi::TerrainField { name: name.into(), value };
    vec![
        field(STANDARD_FIELDS[0], noise_field(salt::TEMPERATURE, 1100 * 16, 3, 5734, 0)),
        field(STANDARD_FIELDS[1], noise_field(salt::HUMIDITY, 800 * 16, 3, 5734, 0)),
        field(STANDARD_FIELDS[2], noise_field(salt::CONTINENT, continent_scale, 4, 6554, 614)),
    ]
}

/// `noise(salt, size (Q4), octaves) * scale (Q12) + add`, at the column.
fn noise_field(salt: u64, size: i32, octaves: i32, scale: i32, add: i32) -> Vec<ExprStep> {
    let mut v = vec![step(ek::X, 0), step(ek::Z, 0), noise(salt, size, octaves), step(ek::CONST, scale), step(ek::MUL, 0)];
    if add != 0 {
        v.extend([step(ek::CONST, add), step(ek::ADD, 0)]);
    }
    v
}

/// Looks up content by full name while terrains are built.
pub struct Names<'a> {
    /// Name to first block state.
    pub block: &'a dyn Fn(&str) -> Option<u32>,
    pub biome: &'a dyn Fn(&str) -> Option<u32>,
    /// A biome's own climate and surface, which its rules start from.
    pub biome_rule: &'a dyn Fn(&str) -> Option<&'a BiomeRule>,
    pub erosion: &'a dyn Fn(&str) -> Option<(f64, f64, f64, f64)>,
}

const EROSION_FADE: f64 = 0.5;
const REGION_EDGE: f64 = 0.15;

fn field_expr(name: &str) -> Vec<ExprStep> {
    vec![ExprStep { name: name.to_string(), ..step(ek::FIELD, 0) }]
}

fn ramp_expr(name: &str, from: f64, to: f64) -> Vec<ExprStep> {
    let mut v = field_expr(name);
    v.push(ExprStep { a: q12(from), b: q12(to), ..step(ek::RAMP, 0) });
    v
}

fn mul_expr(a: Vec<ExprStep>, b: Vec<ExprStep>) -> Vec<ExprStep> {
    if a.is_empty() {
        return b;
    }
    if b.is_empty() {
        return a;
    }
    let mut a = a;
    a.extend(b);
    a.push(step(ek::MUL, 0));
    a
}

fn invert_expr(a: Vec<ExprStep>) -> Vec<ExprStep> {
    let mut v = vec![step(ek::CONST, ONE)];
    v.extend(a);
    v.push(step(ek::SUB, 0));
    v
}

fn climate_field(name: &str) -> bool {
    name == "temperature" || name == "humidity"
}

fn eroded_height(range_height: f64, scale: f64, strength: f64, gully_weight: f64) -> Vec<ExprStep> {
    vec![
        step(ek::X, 0),
        step(ek::Z, 0),
        step(ek::CONST, q4(range_height)),
        ExprStep { salt: salt::MOUNTAINS, b: q12(strength), c: q12(gully_weight), ..step(ek::ERODE, q4(scale)) },
    ]
}

fn region_of(ranges: &[abi::RuleRange]) -> Vec<abi::RuleRange> {
    let mut r: Vec<_> = ranges
        .iter()
        .filter(|r| !climate_field(&r.name))
        .cloned()
        .collect();
    r.sort_by(|a, b| a.name.cmp(&b.name));
    r
}

fn same_region(a: &[abi::RuleRange], b: &[abi::RuleRange]) -> bool {
    let (a, b) = (region_of(a), region_of(b));
    a.len() == b.len()
        && a.iter()
            .zip(&b)
            .all(|(p, q)| p.name == q.name && p.min.to_bits() == q.min.to_bits() && p.max.to_bits() == q.max.to_bits())
}

fn region_mask(ranges: &[abi::RuleRange]) -> Vec<ExprStep> {
    let mut mask = Vec::new();
    for r in region_of(ranges) {
        let part = match (r.min.is_finite(), r.max.is_finite()) {
            (false, false) => continue,
            (true, false) => field_expr(&r.name),
            (false, true) => ramp_expr(&r.name, r.max + REGION_EDGE, r.max - REGION_EDGE),
            (true, true) => mul_expr(
                ramp_expr(&r.name, r.min - REGION_EDGE, r.min + REGION_EDGE),
                ramp_expr(&r.name, r.max + REGION_EDGE, r.max - REGION_EDGE),
            ),
        };
        mask = mul_expr(mask, part);
    }
    mask
}

fn hinge(rows: &[(&[abi::RuleRange], f64, f64)], field: &str) -> Option<f64> {
    let (mut lo, mut hi) = (None, None);
    for (ranges, _, _) in rows {
        for r in ranges.iter().filter(|r| r.name == field) {
            if r.min.is_finite() && !r.max.is_finite() {
                lo = Some(lo.map_or(r.min, |v: f64| v.min(r.min)));
            }
            if r.max.is_finite() && !r.min.is_finite() {
                hi = Some(hi.map_or(r.max, |v: f64| v.max(r.max)));
            }
        }
    }
    match (hi, lo) {
        (Some(h), Some(l)) => Some((h + l) / 2.0),
        (Some(h), None) => Some(h),
        (None, Some(l)) => Some(l),
        (None, None) => None,
    }
}

fn climate_mask(ranges: &[abi::RuleRange], field: &str, hinge: Option<f64>) -> Vec<ExprStep> {
    let Some(r) = ranges.iter().find(|r| r.name == field) else { return Vec::new() };
    let (has_lo, has_hi) = (r.min.is_finite(), r.max.is_finite());
    if !has_lo && !has_hi {
        return Vec::new();
    }
    if has_lo && has_hi {
        return mul_expr(ramp_expr(field, r.min - EROSION_FADE * 0.5, r.min), ramp_expr(field, r.max + EROSION_FADE * 0.5, r.max));
    }
    let at = hinge.unwrap_or(if has_lo { r.min } else { r.max });
    if has_hi { ramp_expr(field, at, at - EROSION_FADE) } else { ramp_expr(field, at, at + EROSION_FADE) }
}

fn erosion_landforms(rules: &[BiomeRule], names: &Names) -> Vec<abi::Landform> {
    struct Row {
        biome: String,
        height: f64,
        scale: f64,
        strength: f64,
        gully: f64,
        ranges: Vec<abi::RuleRange>,
    }
    let mut rows = Vec::new();
    for own in rules {
        if own.name != own.biome {
            continue;
        }
        let Some((height, scale, strength, gully)) = (names.erosion)(&own.biome) else { continue };
        if height <= 0.0 || scale <= 0.0 {
            continue;
        }
        let mut merged = (names.biome_rule)(&own.biome).cloned();
        let ranges = match &mut merged {
            Some(m) => {
                merge(m, own);
                std::mem::take(&mut m.ranges)
            }
            None => own.ranges.clone(),
        };
        rows.push(Row { biome: own.biome.clone(), height, scale, strength, gully, ranges });
    }
    let mut used = vec![false; rows.len()];
    let mut out = Vec::new();
    for i in 0..rows.len() {
        if used[i] {
            continue;
        }
        let mut group = vec![i];
        used[i] = true;
        for j in i + 1..rows.len() {
            if !used[j] && same_region(&rows[i].ranges, &rows[j].ranges) {
                used[j] = true;
                group.push(j);
            }
        }
        let picked: Vec<_> = group
            .iter()
            .map(|&n| (rows[n].ranges.as_slice(), rows[n].height, rows[n].scale))
            .collect();
        let hinge_t = hinge(&picked, "temperature");
        let hinge_h = hinge(&picked, "humidity");
        let climates: Vec<_> = group
            .iter()
            .map(|&n| mul_expr(climate_mask(&rows[n].ranges, "temperature", hinge_t), climate_mask(&rows[n].ranges, "humidity", hinge_h)))
            .collect();
        for (k, &n) in group.iter().enumerate() {
            let climate = if climates[k].is_empty() {
                let mut acc = Vec::new();
                for (i, c) in climates.iter().enumerate() {
                    if i != k && !c.is_empty() {
                        acc = mul_expr(acc, invert_expr(c.clone()));
                    }
                }
                acc
            } else {
                climates[k].clone()
            };
            out.push(abi::Landform {
                name: rows[n].biome.clone(),
                height: eroded_height(rows[n].height, rows[n].scale, rows[n].strength, rows[n].gully),
                mask: mul_expr(region_mask(&rows[n].ranges), climate),
            });
        }
    }
    out
}

/// The terrain a folded `entry_kind::TERRAIN` entry describes; missing names are `errors`.
pub fn build(dimension: &str, e: &Entry, names: &Names, errors: &mut Vec<String>) -> Terrain {
    use abi::comp::terrain as t;
    // chiacraft: the continent scale (blocks), the noise's own when not given.
    let mut continent_scale = weft_noise::fixed::CONTINENT_SCALE;
    if let Some(v) = e.get::<f64>(t::CONTINENT_SCALE) {
        if v >= 1.0 {
            continent_scale = q4(v).min(1 << 24);
        } else {
            errors.push(format!("the continent scale of {dimension} must be at least a block, not {v}"));
        }
    }
    let mut field_defs = standard_fields(continent_scale);
    for f in e.or::<Vec<abi::TerrainField>>(t::FIELDS, Vec::new()) {
        match field_defs.iter_mut().find(|x| x.name == f.name) {
            Some(x) => {
                log::info!("the terrain of {dimension} gets another {} field", f.name);
                *x = f;
            }
            None => field_defs.push(f),
        }
    }
    let mut feature_defs: Vec<abi::Landform> = Vec::new();
    for f in e.or::<Vec<abi::Landform>>(t::LANDFORMS, Vec::new()) {
        if !f.name.is_empty() && feature_defs.iter().any(|x| x.name == f.name) {
            errors.push(format!("the terrain of {dimension} has two features named {}", f.name));
        } else {
            feature_defs.push(f);
        }
    }
    for m in e.or::<Vec<abi::LandformMask>>(t::MASKS, Vec::new()) {
        match feature_defs.iter_mut().find(|f| f.name == m.name) {
            Some(f) if f.mask.is_empty() => f.mask = m.mask,
            Some(f) => {
                f.mask.extend(m.mask);
                f.mask.push(step(ek::MUL, 0));
            }
            None => errors.push(format!("the terrain of {dimension} has no feature {} to mask", m.name)),
        }
    }
    let mut rule_defs: Vec<BiomeRule> = Vec::new();
    for r in e.or::<Vec<BiomeRule>>(t::RULES, Vec::new()) {
        if rule_defs.iter().any(|x| x.name == r.name) {
            errors.push(format!("the terrain of {dimension} has two biome rules named {} (name the new one, or replace the old)", r.name));
        } else {
            rule_defs.push(r);
        }
    }
    for edit in e.or::<Vec<BiomeRule>>(t::RULE_EDITS, Vec::new()) {
        match rule_defs.iter_mut().find(|r| r.name == edit.name) {
            Some(r) => merge(r, &edit),
            None => errors.push(format!("the terrain of {dimension} has no biome rule {} to edit", edit.name)),
        }
    }
    for f in erosion_landforms(&rule_defs, names) {
        if feature_defs.iter().any(|x| x.name == f.name) {
            errors.push(format!("the terrain of {dimension} has two features named {}", f.name));
        } else {
            feature_defs.push(f);
        }
    }

    let block = |name: &str, what: &str, errors: &mut Vec<String>| -> Option<u32> {
        if name.is_empty() {
            return None;
        }
        let b = (names.block)(name);
        if b.is_none() {
            errors.push(format!("terrain of {dimension}: unknown block {name} ({what})"));
        }
        b
    };
    let stone = match e.text(t::STONE).filter(|s| !s.is_empty()) {
        Some(s) => block(s, "stone", errors).unwrap_or(0),
        None => {
            errors.push(format!("terrain of {dimension}: no stone block (`.stone(..)`)"));
            0
        }
    };
    let sea = e
        .get::<abi::TerrainSea>(t::SEA)
        .and_then(|s| Some((s.level, block(&s.block, "sea", errors)?)));
    let caves = e
        .get::<abi::TerrainCaves>(t::CAVES)
        .and_then(|c| Some(Caves { lava: block(&c.lava, "lava", errors)?, lava_from: c.from, lava_to: c.to }));
    if field_defs.len() > limit::FIELDS as usize {
        errors.push(format!("terrain of {dimension}: {} fields, at most {}", field_defs.len(), limit::FIELDS));
        field_defs.truncate(limit::FIELDS as usize);
    }
    let mut fields: Vec<Field> = Vec::with_capacity(field_defs.len());
    for (i, f) in field_defs.iter().enumerate() {
        let expr = Expr::resolve(&f.value, &|n| field_defs[..i].iter().position(|x| x.name == n)).unwrap_or_else(|e| {
            errors.push(format!("terrain of {dimension}: field {}: {e}", f.name));
            Expr::default()
        });
        fields.push(Field { name: f.name.clone(), expr });
    }
    let field_at = |n: &str| field_defs.iter().position(|f| f.name == n);
    let mut features: Vec<Feature> = Vec::with_capacity(feature_defs.len());
    for f in &feature_defs {
        let what = format!("terrain of {dimension}: feature {}", f.name);
        let height = Expr::resolve(&f.height, &field_at);
        let mask = (!f.mask.is_empty())
            .then(|| Expr::resolve(&f.mask, &field_at))
            .transpose();
        // chiacraft: a CPU feature's height is its callback's; `height` is left empty (0).
        let custom = e.callback(&format!("{}{}", t::CPU_HEIGHT, f.name));
        let height = if custom.is_some() { Ok(Expr::default()) } else { height };
        let custom_batch = e.callback(&format!("{}{}", t::CPU_HEIGHT_BATCH, f.name));
        // chiacraft (gpu-land): a CPU landform's GPU twin, with its tables.
        let gpu = custom.and_then(|_| {
            let src = e.get::<abi::GpuLandform>(&format!("{}{}", t::GPU_HEIGHT, f.name))?;
            let tables = e.callback(&format!("{}{}", t::GPU_TABLES, f.name))?;
            Some(GpuLand { source: src.source.into(), entry: src.entry, tables })
        });
        match (height, mask) {
            (Ok(height), Ok(mask)) => features.push(Feature { name: f.name.clone(), height, mask, custom, custom_batch, gpu }),
            (h, m) => errors.extend(
                h.err()
                    .map(|e| format!("{what}: height {e}"))
                    .into_iter()
                    .chain(m.err().map(|e| format!("{what}: mask {e}"))),
            ),
        }
    }
    let mut rules = Vec::with_capacity(rule_defs.len());
    for own in &rule_defs {
        let mut merged = (names.biome_rule)(&own.biome).cloned();
        let r = match &mut merged {
            Some(m) => {
                merge(m, own);
                m.name.clone_from(&own.name);
                &*m
            }
            None => own,
        };
        let biome = (names.biome)(&r.biome).unwrap_or_else(|| {
            errors.push(format!("terrain of {dimension}: unknown biome {}", r.biome));
            0
        });
        let ranges = r
            .ranges
            .iter()
            .filter_map(|x| {
                let i = field_at(&x.name);
                if i.is_none() {
                    errors.push(format!("terrain of {dimension}: biome rule {} asks for field {}, which it doesn't have", r.name, x.name));
                }
                Some(Cond { field: i?, lo: q12(x.min), hi: q12(x.max), per_block: per_block_q20(x.per_block), from: x.from })
            })
            .collect();
        let what = format!("biome rule {}", r.name);
        rules.push(Rule {
            biome,
            ranges,
            height: (r.height[0], r.height[1]),
            top: block(&r.top, &what, errors),
            filler: block(&r.filler, &what, errors),
            depth: r.depth,
            under: block(&r.under, &what, errors).map(|b| (b, r.under_layers)),
            deep_top: block(&r.deep_top, &what, errors).map(|b| (b, r.deep_below)),
            bare_above: (r.bare_above != i32::MAX).then_some(r.bare_above),
            ice: block(&r.ice, &what, errors),
        });
    }
    let cave_biomes = e
        .or::<Vec<abi::CaveBiome>>(t::CAVE_BIOMES, Vec::new())
        .iter()
        .map(|c| CaveBiome {
            biome: (names.biome)(&c.name).unwrap_or_else(|| {
                errors.push(format!("terrain of {dimension}: unknown cave biome {}", c.name));
                0
            }),
            depth: c.depth,
            size: q4(c.size),
            threshold: q12(c.threshold),
        })
        .collect();
    // What no feature or rule looks at, directly or through another field, is not computed.
    let mut needed: Vec<bool> = (0..fields.len())
        .map(|i| {
            features
                .iter()
                .any(|f| f.height.uses(i) || f.mask.as_ref().is_some_and(|m| m.uses(i)))
                || rules.iter().any(|r| r.ranges.iter().any(|x| x.field == i))
        })
        .collect();
    for i in (0..fields.len()).rev() {
        for j in 0..i {
            needed[j] |= needed[i] && fields[i].expr.uses(j);
        }
    }
    for (f, needed) in fields.iter_mut().zip(needed) {
        if !needed {
            f.expr = Expr::default();
        }
    }
    let mut terrain = Terrain::new(stone, q4(e.or(t::BASE_HEIGHT, 64.0)), sea, fields, features, rules, caves, cave_biomes);
    terrain.faces = e
        .callback(t::FACES)
        .map(|(owner, face)| Faces { fall: e.or(t::FACE_FALL, 0i32), owner, face });
    terrain.far_leaves = e
        .callback(t::FAR_LEAVES)
        .map(|(owner, call)| FarLeaves { owner, call });
    terrain.far_water = e
        .callback(t::FAR_WATER)
        .map(|(owner, call)| FarWater { owner, call });
    terrain.continent_scale = continent_scale;
    terrain
}

thread_local! {
    static ONE_COLUMN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// chiacraft (unpack order U3): inside a `features::warm` with `core:warm_single_columns`.
    static WARM_SINGLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// chiacraft (unpack order U3, `core:warm_single_columns`): runs `f` (a cube column's starts worked
/// out) with a column `Terrain::column` has to work out worked out alone, not its whole cube column:
/// a tree's plan looking at the slope or a wall by its site (`land::site_on_rock`,
/// `site_under_wall`) asked one or a few columns of the cube column next to it, which the GPU had
/// not handed over yet, and paid for all 256 (some 5 ms; nc52: 1.5-2k of them per 5 s at Ultra 20x,
/// 9-10 s of the warm pool's 14). The same `compute` per column; `surface_block` is untouched (its
/// own `one_column` leaves the cave test out). Put back on the way out, a panic included.
pub fn warm_single<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            WARM_SINGLE.set(self.0);
        }
    }
    let _restore = Restore(WARM_SINGLE.replace(true));
    f()
}

/// chiacraft: runs `f` with this thread's `Terrain::surface_block` working out only the column
/// asked for (distant terrain's faces: far cells, each in a cube column of its own). The flag is
/// put back on the way out, a panic included, so a pool thread doing near work after can't keep it.
pub fn one_column<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            ONE_COLUMN.set(self.0);
        }
    }
    let _restore = Restore(ONE_COLUMN.replace(true));
    f()
}

impl Terrain {
    fn new(
        stone: u32,
        base: i32,
        sea: Option<(i32, u32)>,
        fields: Vec<Field>,
        features: Vec<Feature>,
        rules: Vec<Rule>,
        caves: Option<Caves>,
        cave_biomes: Vec<CaveBiome>,
    ) -> Terrain {
        // Each field with those it reads, those reading others in turn (a field reads only those
        // before it).
        let mut with: Vec<u32> = Vec::with_capacity(fields.len());
        for (i, f) in fields.iter().enumerate() {
            let read = (0..i)
                .filter(|&j| f.expr.uses(j))
                .fold(1u32 << i, |m, j| m | with[j]);
            with.push(read);
        }
        let reads = |e: &Expr| {
            (0..fields.len())
                .filter(|&j| e.uses(j))
                .fold(0u32, |m, j| m | with[j])
        };
        let feature_fields = features
            .iter()
            .fold(0, |m, f| m | reads(&f.height) | f.mask.as_ref().map_or(0, reads));
        let rule_fields = rules
            .iter()
            .map(|r| {
                r.ranges
                    .iter()
                    .fold(0, |m, c| m | with.get(c.field).copied().unwrap_or(0))
            })
            .collect();
        Terrain {
            feature_fields,
            rule_fields,
            stone,
            base,
            sea,
            fields,
            features,
            rules,
            caves,
            cave_biomes,
            faces: None,
            far_leaves: None,
            far_water: None,
            continent_scale: weft_noise::fixed::CONTINENT_SCALE,
            cache: ColumnCache::new(32768),
            given: ColumnCache::new(32768),
            memo: ColumnCache::new(8192),
            corners: ColumnCache::new(32768),
            cpu: std::sync::Mutex::new(None),
        }
    }

    /// chiacraft: the noise fields of world `seed` in this terrain (its continent scale), as the
    /// custom features and scatter thinning read them.
    pub fn fields(&self, seed: u64) -> Fields {
        Fields::with_continent_scale(seed, self.continent_scale)
    }

    /// The fields' values (Q12) at (`x`, `z`) (Q4), in `Terrain::fields` order.
    pub fn field_values(&self, seed: u64, x: i32, z: i32) -> [i32; limit::FIELDS as usize] {
        let mut v = [0i32; limit::FIELDS as usize];
        for (i, f) in self.fields.iter().enumerate() {
            v[i] = f.expr.eval(&v, seed, x, z);
        }
        v
    }

    /// chiacraft (column-cheap): the fields in `want` (bits, with those they read) not yet in
    /// `done` into `v`, in order: the same values `field_values` gives them.
    fn fields_in(&self, want: u32, v: &mut [i32; limit::FIELDS as usize], done: &mut u32, seed: u64, x: i32, z: i32) {
        let mut todo = want & !*done;
        while todo != 0 {
            let i = todo.trailing_zeros() as usize;
            todo &= todo - 1;
            if let Some(f) = self.fields.get(i) {
                v[i] = f.expr.eval(v, seed, x, z);
            }
        }
        *done |= want;
    }

    /// `rule_for`, the fields of a rule worked out only once the height is in its range
    /// (`core:lazy_fields`): the same rule.
    fn rule_lazy(&self, v: &mut [i32; limit::FIELDS as usize], done: &mut u32, seed: u64, x: i32, z: i32, height: i32) -> usize {
        for (k, b) in self.rules.iter().enumerate() {
            if height >= b.height.0 && height <= b.height.1 {
                self.fields_in(self.rule_fields[k], v, done, seed, x, z);
                if b.ranges.iter().all(|c| c.holds(v, height)) {
                    return k;
                }
            }
        }
        self.rules.len().saturating_sub(1)
    }

    /// The rule of column (`x`, `z`) (Q4) `height` high, from its fields alone.
    fn rule_at(&self, seed: u64, x: i32, z: i32, height: i32) -> usize {
        if lazy_fields() {
            let (mut v, mut done) = ([0i32; limit::FIELDS as usize], 0);
            self.rule_lazy(&mut v, &mut done, seed, x, z, height)
        } else {
            self.rule_for(&self.field_values(seed, x, z), height)
        }
    }

    pub fn sea_level(&self) -> Option<i32> {
        self.sea.map(|s| s.0)
    }

    /// Height, biome and rule of column (`x`, `z`).
    fn compute(&self, seed: u64, x: i32, z: i32) -> (TerrainColumn, u32) {
        self.compute_with(seed, x, z, None)
    }

    /// `compute`, chiacraft (near cubes X4): with `customs`, the CPU-made features' heights taken
    /// from a cube column's job words (`terrain_gpu::custom_heights`: per such feature in order,
    /// `CUSTOM` words, the column's at `ci`) instead of running their code again.
    fn compute_with(&self, seed: u64, x: i32, z: i32, customs: Option<(&[i32], usize)>) -> (TerrainColumn, u32) {
        self.compute_as(seed, x, z, customs, lazy_fields())
    }

    /// `compute_with`, chiacraft (column-cheap): with `lazy`, only the features' fields first, a
    /// rule's when the height is known and in its range (`core:lazy_fields`); the same column.
    fn compute_as(&self, seed: u64, x: i32, z: i32, customs: Option<(&[i32], usize)>, lazy: bool) -> (TerrainColumn, u32) {
        let (fx, fz) = (x * 16, z * 16);
        let (mut v, mut done) = if lazy {
            let (mut v, mut done) = ([0i32; limit::FIELDS as usize], 0);
            self.fields_in(self.feature_fields, &mut v, &mut done, seed, fx, fz);
            (v, done)
        } else {
            (self.field_values(seed, fx, fz), u32::MAX)
        };
        let f = self.fields(seed);
        let mut h = self.base;
        // chiacraft (12-01, debug): inside a counted `warm`, the CPU-made features' time apart.
        let counting = crate::features::warm_stats::COUNTING.with(|k| k.get());
        let mut k = 0usize;
        for feat in &self.features {
            let slot = k;
            k += feat.custom.is_some() as usize;
            let w = feat
                .mask
                .as_ref()
                .map_or(ONE, |m| m.eval(&v, seed, fx, fz).min(ONE));
            if w > 0 {
                if let (Some((words, ci)), Some(_)) = (customs, feat.custom) {
                    let fh = words[slot * CUSTOM_WORDS + ci];
                    h = h.wrapping_add((w * fh.clamp(-HEIGHT_LIMIT, HEIGHT_LIMIT)) >> 12);
                    continue;
                }
                let t = (counting && feat.custom.is_some()).then(std::time::Instant::now);
                let fh = feat.height_with(&v, &f, fx, fz);
                if let Some(t) = t {
                    crate::features::warm_stats::COLUMN_CUSTOM_NS
                        .fetch_add(t.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
                }
                h = h.wrapping_add((w * fh.clamp(-HEIGHT_LIMIT, HEIGHT_LIMIT)) >> 12);
            }
        }
        let height = h >> 4;
        let rule = if lazy { self.rule_lazy(&mut v, &mut done, seed, fx, fz, height) } else { self.rule_for(&v, height) };
        (TerrainColumn { height, biome: self.rules.get(rule).map_or(0, |r| r.biome) }, rule as u32)
    }

    /// The rule of a column `height` high with field values `v` (`compute`'s choice).
    fn rule_for(&self, v: &[i32; limit::FIELDS as usize], height: i32) -> usize {
        self.rules
            .iter()
            .position(|b| height >= b.height.0 && height <= b.height.1 && b.ranges.iter().all(|c| c.holds(v, height)))
            .unwrap_or(self.rules.len().saturating_sub(1))
    }

    /// chiacraft (near cubes B, `core:site_surface`): the block at the top of column (`x`, `z`),
    /// `h` high (`column`'s height), as `read` gives it, without its whole cube column: the rule
    /// from the cache when the cube column is there, else from the field values alone (`compute`
    /// without the features, whose only part in the rule is the height). And where it came from: 0
    /// the cache, 1 the field values.
    pub fn site_surface(&self, seed: u64, x: i32, z: i32, h: i32) -> (u32, usize) {
        let i = (z.rem_euclid(16) * 16 + x.rem_euclid(16)) as usize;
        let (rule, from) = match self.cache.peek(seed, x.div_euclid(16), z.div_euclid(16)) {
            Some(c) => (c.rules[i], 0),
            None => (self.rule_at(seed, x * 16, z * 16, h) as u32, 1),
        };
        (self.state(seed, h, h, rule, self.carved_with(seed, x, h, z, h)), from)
    }

    /// Column (`x`, `z`) from the cache when its cube column is there, computed otherwise (a
    /// single lookup should not cost a whole cube column).
    pub fn column(&self, seed: u64, x: i32, z: i32) -> TerrainColumn {
        let i = ((z & 15) * 16 + (x & 15)) as usize;
        // chiacraft (12-01, debug, `core:load_times`): inside a counted `warm`, where each column
        // asked came from (`warm_stats::COLUMN_FROM`: the GPU's, the cache, worked out here).
        let counting = crate::features::warm_stats::COUNTING.with(|k| k.get());
        if let Some(c) = self.given.peek(seed, x >> 4, z >> 4) {
            if counting {
                crate::features::warm_stats::column_from(0, None);
            }
            return c[i];
        }
        if let Some(c) = self.cache.peek(seed, x >> 4, z >> 4) {
            if counting {
                crate::features::warm_stats::column_from(1, None);
            }
            return c.cols[i];
        }
        let memo = column_memo().then(|| {
            self.memo
                .get(seed, x >> 4, z >> 4, || std::array::from_fn(|_| Default::default()))
        });
        if let Some(c) = memo
            .as_ref()
            .and_then(|m| memo_column(m[i].load(std::sync::atomic::Ordering::Relaxed)))
        {
            if counting {
                crate::features::warm_stats::MEMO_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            return c;
        }
        let t = counting.then(std::time::Instant::now);
        let (col, from) = self.column_worked_out(seed, x, z, i);
        if let Some(t) = t {
            if from == 2 {
                crate::features::warm_stats::worked(x, z, t.elapsed().as_nanos() as u64);
            }
            crate::features::warm_stats::column_from(from, Some(t));
        }
        if let (Some(m), Some(w)) = (memo, memo_word(col)) {
            m[i].store(w, std::sync::atomic::Ordering::Relaxed);
        }
        col
    }

    /// chiacraft (terrain thread T2, `core:load_times`): where `column` takes (`x`, `z`) from: 0 the
    /// GPU's columns, 1 the cache, 3 the cube jobs' CPU-made heights (in a `JobCustoms`), 2 worked
    /// out with mods' code (`warm_stats::COLUMN_FROM`'s numbers).
    pub fn column_source(&self, seed: u64, x: i32, z: i32) -> usize {
        let (cx, cz) = (x >> 4, z >> 4);
        if self.given.peek(seed, cx, cz).is_some() {
            0
        } else if self.cache.peek(seed, cx, cz).is_some() {
            1
        } else if self.job_words(seed, cx, cz).is_some() {
            3
        } else {
            2
        }
    }

    /// Column (`x`, `z`), not in a cache, and how it was worked out (`warm_stats::COLUMN_FROM`: 2
    /// with mods' code, 3 with the cube jobs' CPU-made heights).
    fn column_worked_out(&self, seed: u64, x: i32, z: i32, i: usize) -> (TerrainColumn, usize) {
        // chiacraft (near cubes X4, `core:site_customs`): in a `warm`, a column whose cube column
        // the GPU was asked for takes the CPU-made features' heights its job carries.
        if let Some(words) = self.job_words(seed, x >> 4, z >> 4) {
            let (col, jobs) = self.compute_from_jobs(seed, x, z, &words, i);
            return (col.0, if jobs { 3 } else { 2 });
        }
        // chiacraft: a feature generating a cube asks the columns round it, many times each
        // (base's decorations: its four neighbours per surface column, a cave mouth's ring);
        // a cube the GPU made never filled the cache, so each ask worked a column out again
        // (lod-ab, 11-27: most of 480 s on workers loading fly_load's view). There the whole
        // cube column is worked out once and kept. The same `compute` per column.
        let col = if crate::generation::generating() && !ONE_COLUMN.get() && !WARM_SINGLE.get() {
            self.columns(seed, x >> 4, z >> 4).cols[i]
        } else {
            self.compute(seed, x, z).0
        };
        (col, 2)
    }

    /// chiacraft (near cubes X4): inside a `warm` with `core:site_customs` on (`JobCustoms`), the
    /// CPU-made features' heights of cube column (`cx`, `cz`) its GPU job carries, if it had one.
    fn job_words(&self, seed: u64, cx: i32, cz: i32) -> Option<Arc<Vec<i32>>> {
        let given = JOB_CUSTOMS.with(|g| g.get());
        if given.is_null() {
            return None;
        }
        // Safety: set by `JobCustoms` for the length of a `warm`, which borrows the cache.
        let cache = unsafe { &*given };
        cache
            .peek(seed, cx, cz)
            .filter(|w| !w.is_empty() && w.len() == self.custom_count() * CUSTOM_WORDS)
    }

    /// chiacraft (near cubes X4): column (`x`, `z`) with the CPU-made features' heights from its
    /// cube job's `words` (the column's at `ci`), and whether they were used. With
    /// `core:terrain_check` on it is also worked out the old way; a difference is logged and the
    /// old way's column kept, so it can never change the world.
    fn compute_from_jobs(&self, seed: u64, x: i32, z: i32, words: &[i32], ci: usize) -> ((TerrainColumn, u32), bool) {
        let col = self.compute_with(seed, x, z, Some((words, ci)));
        if check_on() {
            let plain = self.compute(seed, x, z);
            if plain != col {
                let n = CUSTOMS_DIFFER.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                if n <= 20 || n.is_multiple_of(1000) {
                    log::warn!(
                        "terrain check: column {x} {z} from the jobs' custom heights {col:?} differs from the CPU's {plain:?} ({n} so far)"
                    );
                }
                return (plain, false);
            }
            let n = CUSTOMS_CHECKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            if n == 1 || n.is_multiple_of(20_000) {
                log::info!(
                    "terrain check: {n} columns from the jobs' custom heights the same as the CPU's, {} differ",
                    CUSTOMS_DIFFER.load(std::sync::atomic::Ordering::Relaxed)
                );
            }
        }
        (col, true)
    }

    /// chiacraft (gpu-land, `core:terrain_check`): how many of cube column (`cx`, `cz`)'s columns
    /// `cols` (made on the GPU with a GPU landform) differ from the CPU's, worked out again here;
    /// the first few differences are logged, and a running tally.
    pub fn check_gpu_columns(&self, seed: u64, cx: i32, cz: i32, cols: &[TerrainColumn; 256]) -> usize {
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
        static COLUMNS: AtomicU64 = AtomicU64::new(0);
        static DIFFER: AtomicU64 = AtomicU64::new(0);
        static CUBE_COLUMNS: AtomicU64 = AtomicU64::new(0);
        let mut differ = 0;
        for (i, got) in cols.iter().enumerate() {
            let (x, z) = (cx * 16 + (i % 16) as i32, cz * 16 + (i / 16) as i32);
            let want = self.compute(seed, x, z).0;
            if want != *got {
                differ += 1;
                let n = DIFFER.fetch_add(1, Relaxed) + 1;
                if n <= 20 || n.is_multiple_of(1000) {
                    log::warn!("terrain check: GPU land column {x} {z} {got:?} differs from the CPU's {want:?} ({n} so far)");
                }
            }
        }
        let n = COLUMNS.fetch_add(256, Relaxed) + 256;
        if CUBE_COLUMNS.fetch_add(1, Relaxed).is_multiple_of(500) {
            log::info!("terrain check: {n} GPU land columns compared with the CPU's, {} differ", DIFFER.load(Relaxed));
        }
        differ
    }

    /// The features made on the CPU (mods' code).
    fn custom_count(&self) -> usize {
        self.features.iter().filter(|f| f.custom.is_some()).count()
    }

    /// chiacraft: cube columns held in the caches and their bytes (lod-ab's load profile).
    pub fn cached(&self) -> (usize, usize) {
        let (n, g) = (self.cache.len(), self.given.len());
        (n + g, n * (std::mem::size_of::<Columns>() + 64) + g * (std::mem::size_of::<[TerrainColumn; 256]>() + 64))
    }

    /// chiacraft: keeps the columns of cube column (`cx`, `cz`) as the GPU made them.
    pub fn keep_given(&self, seed: u64, cx: i32, cz: i32, cols: &[TerrainColumn; 256]) {
        if self.given.peek(seed, cx, cz).is_none() {
            self.given.get(seed, cx, cz, || *cols);
        }
    }

    /// Samples nearby terrain columns. Cave biomes are searched at the origin's cube level.
    pub fn locate_biome(&self, seed: u64, origin: glam::IVec3, biome: u32, radius: i32) -> Option<glam::IVec3> {
        let surface = self.rules.iter().any(|r| r.biome == biome);
        let cave = self.cave_biomes.iter().any(|r| r.biome == biome);
        if !surface && !cave {
            return None;
        }
        let sample = |dx: i32, dz: i32| {
            let x = origin.x.checked_add(dx)?;
            let z = origin.z.checked_add(dz)?;
            let col = self.column(seed, x, z);
            let oy = origin.y & !15;
            let i = ((z & 15) * 16 + (x & 15)) as usize;
            if cave
                && self
                    .cave_biome(seed, x & !15, oy, z & !15, i, col.height)
                    .map(u32::from)
                    == Some(biome)
            {
                Some(glam::IVec3::new(x, origin.y, z))
            } else if surface && col.biome == biome {
                Some(glam::IVec3::new(x, col.height.saturating_add(1), z))
            } else {
                None
            }
        };
        if let Some(pos) = sample(0, 0) {
            return Some(pos);
        }
        let step = (radius / 128).max(16);
        let mut best = None;
        let mut distance = i64::from(radius).pow(2) + 1;
        for ring in 1..=radius / step {
            let side = ring * step;
            if i64::from(side).pow(2) >= distance {
                break;
            }
            for along in (-side..side).step_by(step as usize) {
                for (dx, dz) in [(side, along), (-along, side), (-side, -along), (along, -side)] {
                    let d = i64::from(dx).pow(2) + i64::from(dz).pow(2);
                    if d < distance
                        && let Some(pos) = sample(dx, dz)
                    {
                        best = Some(pos);
                        distance = d;
                    }
                }
            }
        }
        best
    }

    /// chiacraft (cpu-terrain): the expressions compiled for `seed`, kept for the last seed asked.
    fn cpu(&self, seed: u64) -> Arc<CpuTerrain> {
        let mut g = self.cpu.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = g.as_ref().filter(|c| c.seed == seed) {
            return c.clone();
        }
        use weft_noise::expr::Compiled;
        let c = Arc::new(CpuTerrain {
            seed,
            fields: self
                .fields
                .iter()
                .map(|f| Compiled::new(&f.expr.ops(), seed))
                .collect(),
            masks: self
                .features
                .iter()
                .map(|f| f.mask.as_ref().map(|m| Compiled::new(&m.ops(), seed)))
                .collect(),
            heights: self
                .features
                .iter()
                .map(|f| {
                    f.custom
                        .is_none()
                        .then(|| Compiled::new(&f.height.ops(), seed))
                })
                .collect(),
        });
        *g = Some(c.clone());
        c
    }

    /// chiacraft (cpu-terrain, `core:terrain_cpu_compiled`): cube column (`cx`, `cz`)'s columns
    /// as `compute` (or with the CPU-made heights of its job's `words`, `compute_with`) works each
    /// out, the 256 at once: every field, then feature by feature its mask and, where that is
    /// above 0, its height, each a compiled batch (`weft_noise::expr`); then each column's rule
    /// from all its fields (`rule_for`, the rule `rule_lazy` finds too).
    fn columns_batch(&self, seed: u64, cx: i32, cz: i32, words: Option<&[i32]>) -> Columns {
        use weft_noise::expr::{ALL, Batch, LANES};
        let cpu = self.cpu(seed);
        let (mut xs, mut zs) = ([0i32; LANES], [0i32; LANES]);
        for i in 0..LANES {
            xs[i] = (cx * 16 + (i % 16) as i32) * 16;
            zs[i] = (cz * 16 + (i / 16) as i32) * 16;
        }
        let grid = Some((cx * 256, cz * 256, 16));
        let mut fv = vec![[0i32; LANES]; cpu.fields.len()];
        for k in 0..fv.len() {
            let (done, rest) = fv.split_at_mut(k);
            cpu.fields[k].batch(&Batch { xs: &xs, zs: &zs, fields: done, idx: &ALL, grid }, &mut rest[0]);
        }
        let b = Batch { xs: &xs, zs: &zs, fields: &fv, idx: &ALL, grid };
        let f = self.fields(seed);
        let counting = crate::features::warm_stats::COUNTING.with(|k| k.get());
        let mut h = [self.base; LANES];
        let (mut w, mut fh, mut idx) = ([0i32; LANES], [0i32; LANES], [0u8; LANES]);
        let mut slot = 0usize;
        for (k, feat) in self.features.iter().enumerate() {
            let s = slot;
            slot += feat.custom.is_some() as usize;
            match &cpu.masks[k] {
                Some(m) => {
                    m.batch(&b, &mut w);
                    for v in w.iter_mut() {
                        *v = (*v).min(ONE);
                    }
                }
                None => w.fill(ONE),
            }
            let mut n = 0;
            for (i, &v) in w.iter().enumerate() {
                if v > 0 {
                    idx[n] = i as u8;
                    n += 1;
                }
            }
            if n == 0 {
                continue;
            }
            match (&cpu.heights[k], words) {
                (Some(c), _) => c.batch(&Batch { idx: &idx[..n], ..b }, &mut fh[..n]),
                (None, Some(words)) => {
                    for j in 0..n {
                        fh[j] = words[s * CUSTOM_WORDS + idx[j] as usize];
                    }
                }
                (None, None) => {
                    let t = counting.then(std::time::Instant::now);
                    for j in 0..n {
                        let i = idx[j] as usize;
                        fh[j] = feat.height_at(&f, xs[i], zs[i]);
                    }
                    if let Some(t) = t {
                        crate::features::warm_stats::COLUMN_CUSTOM_NS
                            .fetch_add(t.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
                    }
                }
            }
            for j in 0..n {
                let i = idx[j] as usize;
                h[i] = h[i].wrapping_add((w[i] * fh[j].clamp(-HEIGHT_LIMIT, HEIGHT_LIMIT)) >> 12);
            }
        }
        let mut c = Columns { cols: [TerrainColumn::default(); 256], rules: [0; 256] };
        let mut v = [0i32; limit::FIELDS as usize];
        for i in 0..LANES {
            for (k, f) in fv.iter().enumerate() {
                v[k] = f[i];
            }
            let height = h[i] >> 4;
            let rule = self.rule_for(&v, height);
            c.cols[i] = TerrainColumn { height, biome: self.rules.get(rule).map_or(0, |r| r.biome) };
            c.rules[i] = rule as u32;
        }
        c
    }

    /// The columns of cube column (`cx`, `cz`).
    pub fn columns(&self, seed: u64, cx: i32, cz: i32) -> Arc<Columns> {
        self.cache.get(seed, cx, cz, || {
            let mut c = Columns { cols: [TerrainColumn::default(); 256], rules: [0; 256] };
            // chiacraft (near cubes X4): in a `warm` (`surface_block` reads the cube column whole),
            // the CPU-made features' heights from the cube's GPU job when it had one.
            let words = self.job_words(seed, cx, cz);
            // chiacraft (cpu-terrain): the 256 at once with the compiled expressions; with
            // `core:terrain_check` on, also one by one the old way, a difference logged and the old
            // way's kept (as `compute_from_jobs`), so it can never change the world.
            let batch = cpu_compiled().then(|| self.columns_batch(seed, cx, cz, words.as_deref().map(|w| &w[..])));
            if batch.is_none() || check_on() {
                // chiacraft (noise-speed, 12-06): the 256 columns' noise worked out a grid at a time
                // (`fixed::with_grid`: an fbm asked at every column's own point is read from one
                // `fbm_grid` of the cube column; any other point as before). The same integers.
                let (xs, zs): (Vec<i32>, Vec<i32>) = (0..256)
                    .map(|i| ((cx * 16 + i % 16) * 16, (cz * 16 + i / 16) * 16))
                    .unzip();
                weft_noise::fixed::with_grid(&xs, &zs, || {
                    for i in 0..256 {
                        let (x, z) = (cx * 16 + (i % 16) as i32, cz * 16 + (i / 16) as i32);
                        (c.cols[i], c.rules[i]) = match &words {
                            Some(w) => self.compute_from_jobs(seed, x, z, w, i).0,
                            None => self.compute(seed, x, z),
                        };
                    }
                });
            }
            match batch {
                Some(b) if check_on() => {
                    let n = (0..256)
                        .filter(|&i| b.cols[i] != c.cols[i] || b.rules[i] != c.rules[i])
                        .count() as u64;
                    let all = BATCH_CHECKED.fetch_add(256, std::sync::atomic::Ordering::Relaxed) + 256;
                    let bad = BATCH_DIFFER.fetch_add(n, std::sync::atomic::Ordering::Relaxed) + n;
                    if n > 0 || all.is_power_of_two() {
                        log::info!("terrain check: compiled cube columns, {bad} of {all} columns differ (cube column {cx} {cz}: {n})");
                    }
                }
                Some(b) => c = b,
                None => {}
            }
            use crate::features::warm_stats as ws;
            if words.is_some() {
                ws::JOB_CUBE_COLUMNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            } else if ws::COUNTING.with(|k| k.get()) {
                ws::MOD_CUBE_COLUMNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            c
        })
    }

    /// Whether caves took the block at the surface of column (`x`, `z`): decorations placed from
    /// outside the cube (trees) and spawn search check it so they do not float over pits.
    pub fn surface_carved(&self, seed: u64, x: i32, z: i32) -> bool {
        let h = self.column(seed, x, z).height;
        self.carved_at(seed, x, h, z)
    }

    fn carved_at(&self, seed: u64, x: i32, y: i32, z: i32) -> bool {
        self.carved_with(seed, x, y, z, self.column(seed, x, z).height)
    }

    /// `carved_at` with column (`x`, `z`)'s height `h` known.
    fn carved_with(&self, seed: u64, x: i32, y: i32, z: i32, h: i32) -> bool {
        if self.caves.is_none() || y > h || self.sea.is_some_and(|s| h <= s.0 && y > h - 4) {
            return false;
        }
        let (gx, gy, gz) = (x.div_euclid(4) * 4, y.div_euclid(4) * 4, z.div_euclid(4) * 4);
        let (t, c) = interpolate(
            |dy, dz, dx| cave_node(seed, gx + dx as i32 * 4, gy + dy as i32 * 4, gz + dz as i32 * 4),
            (x - gx) as usize,
            (y - gy) as usize,
            (z - gz) as usize,
        );
        let corners = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dz)| self.column(seed, gx + dx * 4, gz + dz * 4).height);
        carves(t > 0, c, cavern_roof(seed, x, z), smooth4(corners, x - gx, z - gz) - y * 16)
    }

    /// chiacraft (lodstall, 12-05): column (`x`, `z`) and its top block from the formula alone,
    /// past every cache: `column` and `surface_block` answer from the GPU's columns or the cubes'
    /// cache when they hold it, which a run may or may not have filled yet. The saved LOD index's
    /// key (`lod_tops::index_key`) samples this, so the same build and world give the same key
    /// (the laptop's lfs_b6 rebuilt an index lfs_a6 had written with the same exe).
    pub fn formula_column(&self, seed: u64, x: i32, z: i32) -> (TerrainColumn, u32) {
        let (col, rule) = self.compute_as(seed, x, z, None, false);
        (col, self.surface_of(rule, col.height))
    }

    /// What rule `rule` puts at the top of a column `h` high, before caves.
    fn surface_of(&self, rule: u32, h: i32) -> u32 {
        let Some(r) = self.rules.get(rule as usize) else { return self.stone };
        if r.bare_above.is_some_and(|y| h > y) {
            return self.stone;
        }
        match r.deep_top {
            Some((b, below)) if h < below => b,
            _ => r.top.unwrap_or(self.stone),
        }
    }

    /// The block generation leaves at the top of column (`x`, `z`), 0 where caves took it: the
    /// ground of a decoration on the lowest layer of a cube is in the cube below.
    pub fn surface_block(&self, seed: u64, x: i32, z: i32) -> u32 {
        // chiacraft: distant terrain asks this (through the dimension's faces) for steep cells far
        // apart, where no cube is: there its own column only, as all 256 of the cube (every
        // feature, mods' included) cost 1-2 ms a call, and the cave test is left out too (a cave
        // mouth at the top of a far wall is too small to see from there).
        if ONE_COLUMN.get() {
            let i = (z.rem_euclid(16) * 16 + x.rem_euclid(16)) as usize;
            let (col, rule) = match self.cache.peek(seed, x.div_euclid(16), z.div_euclid(16)) {
                Some(c) => (c.cols[i], c.rules[i]),
                None => self.compute(seed, x, z),
            };
            return self.surface_of(rule, col.height);
        }
        self.read(seed, x, self.column(seed, x, z).height, z)
    }

    /// chiacraft (finish pool S2): `read` of one cell from its own column only, as `site_surface`
    /// reads one: the column from the GPU's, the cache, the memo or worked out alone (`column`),
    /// its rule from the cache when its cube column is there, else from the column's fields;
    /// `read` works out the whole cube column (256 columns) when it isn't cached.
    pub fn read_point(&self, seed: u64, x: i32, y: i32, z: i32) -> u32 {
        let h = self.column(seed, x, z).height;
        let i = (z.rem_euclid(16) * 16 + x.rem_euclid(16)) as usize;
        let rule = match self.cache.peek(seed, x.div_euclid(16), z.div_euclid(16)) {
            Some(c) => c.rules[i],
            None => self.rule_at(seed, x * 16, z * 16, h) as u32,
        };
        self.state(seed, y, h, rule, self.carved_with(seed, x, y, z, h))
    }

    /// The same cell evaluation as cube generation, without generating a cube.
    pub fn read(&self, seed: u64, x: i32, y: i32, z: i32) -> u32 {
        let cols = self.columns(seed, x.div_euclid(16), z.div_euclid(16));
        let i = (z.rem_euclid(16) * 16 + x.rem_euclid(16)) as usize;
        self.state(seed, y, cols.cols[i].height, cols.rules[i], self.carved_at(seed, x, y, z))
    }

    fn state(&self, seed: u64, y: i32, h: i32, rule: u32, carved: bool) -> u32 {
        let sea = self.sea.map_or(i32::MIN, |s| s.0);
        let rule_def = self.rules.get(rule as usize);
        if let Some(c) = self.caves.as_ref().filter(|_| carved) {
            return match lake(seed, y).filter(|_| (c.lava_from..c.lava_to).contains(&y)) {
                Some(true) => c.lava,
                Some(false) => self.stone,
                None => 0,
            };
        }
        if y > h {
            return if y <= sea {
                if y == sea {
                    rule_def
                        .and_then(|r| r.ice)
                        .unwrap_or_else(|| self.sea.map_or(0, |s| s.1))
                } else {
                    self.sea.map_or(0, |s| s.1)
                }
            } else {
                0
            };
        }
        if rule_def.and_then(|r| r.bare_above).is_some_and(|v| h > v) {
            return self.stone;
        }
        if y == h {
            return self.surface_of(rule, h);
        }
        let depth = rule_def.map_or(0, |r| r.depth);
        if y >= h - depth {
            return match rule_def.and_then(|r| r.under) {
                Some((b, layers)) if y < h - depth + layers => b,
                _ => rule_def.and_then(|r| r.filler).unwrap_or(self.stone),
            };
        }
        self.stone
    }

    fn smooth(corners: &[i32; 25], x: usize, z: usize) -> i32 {
        let (cx, cz) = (x / 4, z / 4);
        let c = |dx: usize, dz: usize| corners[(cz + dz) * 5 + cx + dx];
        smooth4([c(0, 0), c(1, 0), c(0, 1), c(1, 1)], (x % 4) as i32, (z % 4) as i32)
    }

    fn cave_biome(&self, seed: u64, ox: i32, oy: i32, oz: i32, i: usize, height: i32) -> Option<u16> {
        self.cave_biomes.iter().enumerate().find_map(|(k, b)| {
            (oy + 15 < height - b.depth
                && (b.threshold <= -ONE
                    || perlin3(
                        seed32(seed, salt::CAVE_BIOME ^ k as u64),
                        (ox + (i % 16) as i32) * 16,
                        (oy + 8) * 16,
                        (oz + (i / 16) as i32) * 16,
                        b.size,
                        b.size,
                        b.size,
                    ) > b.threshold))
                .then_some(b.biome as u16)
        })
    }

    /// Replace leftover surface biome IDs in saved deep cubes. The extra depth
    /// leaves the old surface alone if the terrain profile has changed since saving.
    pub(super) fn backfill_cave_biomes(&self, seed: u64, pos: glam::IVec3, biomes: &mut [u16; 256]) {
        let Some(fallback) = self.cave_biomes.iter().find(|b| b.threshold <= -ONE) else { return };
        let [ox, oy, oz] = (pos * 16).to_array();
        let cols = self.columns(seed, pos.x, pos.z);
        for (i, (id, col)) in biomes.iter_mut().zip(&cols.cols).enumerate() {
            let saved = u32::from(*id);
            if oy + 47 < col.height.saturating_sub(fallback.depth)
                && self.rules.iter().any(|r| r.biome == saved)
                && !self.cave_biomes.iter().any(|b| b.biome == saved)
            {
                *id = self
                    .cave_biome(seed, ox, oy, oz, i, col.height)
                    .unwrap_or(*id);
            }
        }
    }

    /// Fills cube `pos` with stone, surface layers, water and caves and sets its biomes; returns
    /// its columns.
    pub fn generate(&self, seed: u64, pos: [i32; 3], blocks: &mut [u32], biomes: &mut [u16; 256]) -> Arc<Columns> {
        let [cx, cy, cz] = pos;
        let (ox, oy, oz) = (cx * 16, cy * 16, cz * 16);
        let cols = self.columns(seed, cx, cz);
        for (i, c) in cols.cols.iter().enumerate() {
            biomes[i] = self
                .cave_biome(seed, ox, oy, oz, i, c.height)
                .unwrap_or(c.biome as u16);
        }
        let max_h = cols.cols.iter().map(|c| c.height).max().unwrap_or(0);
        let sea = self.sea.map_or(i32::MIN, |s| s.0);
        if oy > max_h.max(sea) + 16 {
            return cols;
        }
        // Decided per block from its column alone, so neighboring cubes agree: tunnels may open
        // onto the surface, caverns close up under it except where `cavern_roof` lets them out.
        let cave = match &self.caves {
            Some(_) if oy <= max_h => Some(cave_fields(seed, ox, oy, oz)),
            _ => None,
        };
        let corners = self.corners.get(seed, cx, cz, || {
            std::array::from_fn(|i| {
                self.column(seed, ox + (i % 5) as i32 * 4, oz + (i / 5) as i32 * 4)
                    .height
            })
        });
        for z in 0..16usize {
            for x in 0..16usize {
                let i = z * 16 + x;
                let h = cols.cols[i].height;
                let closed = if cave.is_some() { cavern_roof(seed, ox + x as i32, oz + z as i32) } else { 0 };
                let smooth = Self::smooth(&corners, x, z);
                // Keeps a seal under water so seas and canyons do not drain into caves.
                let carved = |ly: usize| {
                    let Some(cave) = &cave else { return false };
                    let wy = oy + ly as i32;
                    let (tunnel, cavern) = cave[(ly * 16 + z) * 16 + x];
                    wy <= h && !(h <= sea && wy > h - 4) && carves(tunnel, cavern, closed, smooth - wy * 16)
                };
                for y in 0..16usize {
                    let wy = oy + y as i32;
                    blocks[(y * 16 + z) * 16 + x] = self.state(seed, wy, h, cols.rules[i], carved(y));
                }
            }
        }
        cols
    }
}

/// Cave fields for the cube, sampled every 4 blocks on a grid aligned to the world and
/// trilinearly interpolated: whether a tunnel passes, and how far inside a cavern (> 0, Q12)
/// the block is.
fn cave_fields(seed: u64, ox: i32, oy: i32, oz: i32) -> Vec<(bool, i32)> {
    const G: usize = 5;
    let mut grid = [[[(0i32, 0i32); G]; G]; G];
    for (gy, row) in grid.iter_mut().enumerate() {
        for (gz, line) in row.iter_mut().enumerate() {
            for (gx, v) in line.iter_mut().enumerate() {
                *v = cave_node(seed, ox + gx as i32 * 4, oy + gy as i32 * 4, oz + gz as i32 * 4);
            }
        }
    }
    let mut out = vec![(false, 0i32); 4096];
    for y in 0..16 {
        for z in 0..16 {
            for x in 0..16 {
                let (t, c) = interpolate(|dy, dz, dx| grid[y / 4 + dy][z / 4 + dz][x / 4 + dx], x % 4, y % 4, z % 4);
                out[(y * 16 + z) * 16 + x] = (t > 0, c);
            }
        }
    }
    out
}

/// Trilinear blend of grid nodes (`node(dy, dz, dx)`) at offset (x, y, z) inside a 4-block cell.
fn interpolate(node: impl Fn(usize, usize, usize) -> (i32, i32), x: usize, y: usize, z: usize) -> (i32, i32) {
    let (fx, fy, fz) = (x as i32 * 1024, y as i32 * 1024, z as i32 * 1024);
    let l = |a: i32, b: i32, t: i32| a + (((b - a) * t) >> 12);
    let field = |k: usize| {
        let c = |dy, dz, dx| {
            let v = node(dy, dz, dx);
            if k == 0 { v.0 } else { v.1 }
        };
        l(
            l(l(c(0, 0, 0), c(0, 0, 1), fx), l(c(0, 1, 0), c(0, 1, 1), fx), fz),
            l(l(c(1, 0, 0), c(1, 0, 1), fx), l(c(1, 1, 0), c(1, 1, 1), fx), fz),
            fy,
        )
    };
    (field(0), field(1))
}

/// Bilinear blend (Q4) of corner heights 4 blocks apart at offset (x, z) inside the cell.
fn smooth4(c: [i32; 4], x: i32, z: i32) -> i32 {
    (c[0] * (4 - x) + c[1] * x) * (4 - z) + (c[2] * (4 - x) + c[3] * x) * z
}

/// Whether a cave takes a block `depth` (Q4) under the smoothed surface. Near the surface a
/// cavern needs to be ever deeper inside its noise, so its ceiling domes over instead of breaking
/// through; where `cavern_roof` opens (`closed` < 1) it widens towards the surface into a pit.
fn carves(tunnel: bool, cavern: i32, closed: i32, depth: i32) -> bool {
    let d = depth.clamp(-(1 << 16), 1 << 16);
    let near = (ONE - d * ONE / (12 * 16)).max(0);
    let pit = (ONE - d * ONE / (24 * 16)).max(0);
    let need = ((((closed * 1024) >> 12) * near) >> 12) - (((((ONE - closed) * PIT) >> 12) * pit) >> 12);
    tunnel || cavern > need
}

/// What a cave holds at height `wy` instead of air: in about half of the 64-block bands of height
/// a lake crosses every cave at one level, 4 blocks of lava on 2 of stone, so lakes are flat,
/// span the whole cave and never hang over open space. `Some(true)` lava, `Some(false)` stone.
fn lake(seed: u64, wy: i32) -> Option<bool> {
    let band = div_floor(wy, 64).0;
    let h = hash(seed32(seed, salt::LAVA), 0, band, 0);
    if h & 1 == 0 {
        return None;
    }
    let level = band * 64 + 16 + ((h >> 8) % 32) as i32;
    match level - wy {
        1..=4 => Some(true),
        5..=6 => Some(false),
        _ => None,
    }
}

/// Cave fields at a grid node (every 4 blocks): tunnels, caverns (Q12).
fn cave_node(seed: u64, x: i32, y: i32, z: i32) -> (i32, i32) {
    let (x, y, z) = (x * 16, y * 16, z * 16);
    let a = perlin3(seed32(seed, salt::CAVE_A), x, y, z, 48 * 16, 32 * 16, 48 * 16);
    let b = perlin3(seed32(seed, salt::CAVE_B), x, y, z, 48 * 16, 32 * 16, 48 * 16);
    // Two thin noise zero-crossings intersect into winding tunnels.
    let spaghetti = 328 - (a.abs() + b.abs());
    let cheese = perlin3(seed32(seed, salt::CAVERN), x, y, z, 90 * 16, 50 * 16, 90 * 16) - 1720;
    (spaghetti, cheese)
}

/// 1 where caverns stay under a roof, falling to 0 in patches where they may open into wide pits
/// like vanilla's cave entrances (Q12).
const PIT: i32 = 492;

fn cavern_roof(seed: u64, x: i32, z: i32) -> i32 {
    ramp(perlin2(seed32(seed, salt::CAVERN_ROOF), x * 16, z * 16, 120 * 16), 1638, 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::entries::RawEntry;
    use abi::{comp::terrain as t, value_op as vo};

    fn expr(steps: Vec<ExprStep>) -> Expr {
        Expr::resolve(&steps, &|_| None).unwrap()
    }

    /// `noise * height`, Q4 sizes and heights from blocks.
    fn hills(height: i32, size: i32) -> Feature {
        let height =
            expr(vec![step(ek::X, 0), step(ek::Z, 0), noise(salt::HILLS, size * 16, 4), step(ek::CONST, height * 16), step(ek::MUL, 0)]);
        Feature { name: String::new(), height, mask: None, custom: None, custom_batch: None, gpu: None }
    }

    /// Ridge lines `width` blocks apart, squared, with rough detail on top.
    fn mountains(height: i32, width: i32) -> Feature {
        let ridge = |out: &mut Vec<ExprStep>| {
            out.extend([
                step(ek::CONST, ONE),
                step(ek::X, 0),
                step(ek::Z, 0),
                noise(salt::MOUNTAINS, width * 16, 4),
                step(ek::CONST, 2 * ONE),
                step(ek::MUL, 0),
                step(ek::ABS, 0),
                step(ek::CONST, ONE),
                step(ek::MIN, 0),
                step(ek::SUB, 0),
            ]);
        };
        let mut steps = Vec::new();
        ridge(&mut steps);
        ridge(&mut steps);
        steps.extend([step(ek::MUL, 0), step(ek::CONST, height * 16), step(ek::MUL, 0)]);
        steps.extend([
            step(ek::X, 0),
            step(ek::Z, 0),
            noise(salt::HILLS, 60 * 16, 4),
            step(ek::CONST, height * 16),
            step(ek::MUL, 0),
            step(ek::CONST, 7),
            step(ek::DIV, 0),
            step(ek::ADD, 0),
        ]);
        Feature { name: String::new(), height: expr(steps), mask: None, custom: None, custom_batch: None, gpu: None }
    }

    fn rule(biome: u32) -> Rule {
        Rule {
            biome,
            ranges: Vec::new(),
            height: (i32::MIN, i32::MAX),
            top: None,
            filler: None,
            depth: 3,
            under: None,
            deep_top: None,
            bare_above: None,
            ice: None,
        }
    }

    fn terrain(features: Vec<Feature>, rules: Vec<Rule>, lava: Option<u32>, base: f64) -> Terrain {
        Terrain::new(
            1,
            q4(base),
            None,
            Vec::new(),
            features,
            rules,
            lava.map(|lava| Caves { lava, lava_from: if lava == 1 { 1 } else { i32::MIN }, lava_to: 11 }),
            Vec::new(),
        )
    }

    fn cube(t: &Terrain, seed: u64, pos: [i32; 3]) -> Vec<u32> {
        let mut blocks = vec![0u32; 4096];
        t.generate(seed, pos, &mut blocks, &mut [0; 256]);
        blocks
    }

    #[test]
    fn deep_cave_fallback_covers_new_and_saved_cubes() {
        let mut t = terrain(Vec::new(), vec![rule(1)], None, 64.0);
        t.cave_biomes
            .push(CaveBiome { biome: 2, depth: 48, size: 96 * 16, threshold: -ONE });
        let mut biomes = [0; 256];
        let mut blocks = [0; 4096];
        t.generate(5, [0, 3, 0], &mut blocks, &mut biomes);
        assert_eq!(biomes, [1; 256]);
        t.generate(5, [0, -625, 0], &mut blocks, &mut biomes);
        assert_eq!(biomes, [2; 256]);
        biomes.fill(1);
        biomes[0] = 3; // A custom saved biome, outside the surface rules.
        t.backfill_cave_biomes(5, glam::IVec3::new(0, 3, 0), &mut biomes);
        assert_eq!(biomes[1], 1);
        t.backfill_cave_biomes(5, glam::IVec3::new(0, -625, 0), &mut biomes);
        assert_eq!(biomes[0], 3);
        assert_eq!(biomes[1..], [2; 255]);
    }

    #[test]
    fn masks_ramp_both_ways() {
        assert_eq!(ramp(2048, 0, ONE), 2048);
        assert_eq!(ramp(-819, 0, -1638), 2048);
        assert_eq!(ramp(2 * ONE, 0, ONE), ONE);
    }

    /// Caverns end under a roof, not at the bottom of the surface cube (that leaves flat stone
    /// slabs hanging over open space).
    #[test]
    fn caverns_keep_a_roof() {
        let t = terrain(vec![hills(16, 110), mountains(150, 260)], Vec::new(), Some(1), 64.0);
        let (mut columns, mut breached) = (0, 0);
        for cx in -3..3 {
            for cz in -3..3 {
                let heights: Vec<i32> = (0..256)
                    .map(|i| {
                        t.column(7, cx * 16 + (i % 16) as i32, cz * 16 + (i / 16) as i32)
                            .height
                    })
                    .collect();
                let top = heights.iter().max().unwrap() >> 4;
                let bottom = (heights.iter().min().unwrap() >> 4) - 1;
                // Air within the column, by height.
                let mut air = std::collections::HashSet::new();
                for cy in bottom..=top {
                    for (i, &b) in cube(&t, 7, [cx, cy, cz]).iter().enumerate() {
                        if b == 0 {
                            air.insert((i % 256, cy * 16 + (i / 256) as i32));
                        }
                    }
                }
                for (i, &h) in heights.iter().enumerate() {
                    if cavern_roof(7, cx * 16 + (i % 16) as i32, cz * 16 + (i / 16) as i32) < ONE {
                        continue;
                    }
                    columns += 1;
                    // Open space in the 8 blocks under the surface means the cave reached up.
                    let open = (h - 8..h).filter(|&y| air.contains(&(i, y))).count();
                    if open >= 6 {
                        breached += 1;
                    }
                }
            }
        }
        assert!(breached * 50 < columns, "{breached} of {columns} columns open under the surface");
    }

    /// The point check trees use agrees with what generation carved.
    #[test]
    fn surface_carved_matches_generation() {
        let t = terrain(vec![hills(16, 110)], Vec::new(), Some(1), 64.0);
        let mut checked = 0;
        for cx in -4..4 {
            for cz in -4..4 {
                for i in 0..256 {
                    let (x, z) = (cx * 16 + (i % 16) as i32, cz * 16 + (i / 16) as i32);
                    let h = t.column(3, x, z).height;
                    let air = cube(&t, 3, [cx, h >> 4, cz])[((h & 15) as usize * 16 + i / 16) * 16 + i % 16] == 0;
                    assert_eq!(air, t.surface_carved(3, x, z), "at {x} {z}");
                    checked += 1;
                }
            }
        }
        assert_eq!(checked, 16384);
    }

    /// The point check decorations use agrees with what generation put there.
    #[test]
    fn surface_block_matches_generation() {
        let t = terrain(vec![hills(16, 110)], Vec::new(), Some(1), 64.0);
        for cx in -2..2 {
            for cz in -2..2 {
                for i in 0..256 {
                    let (x, z) = (cx * 16 + (i % 16) as i32, cz * 16 + (i / 16) as i32);
                    let h = t.column(3, x, z).height;
                    let made = cube(&t, 3, [cx, h >> 4, cz])[((h & 15) as usize * 16 + i / 16) * 16 + i % 16];
                    assert_eq!(made, t.surface_block(3, x, z), "at {x} {z}");
                }
            }
        }
    }

    /// Point reads and cube generation share material, cave, sea and surface decisions.
    #[test]
    fn reads_match_cubes() {
        let mut r = rule(0);
        r.top = Some(3);
        r.filler = Some(4);
        r.under = Some((5, 2));
        r.ice = Some(6);
        r.deep_top = Some((8, 62));
        r.bare_above = Some(72);
        let mut t = terrain(vec![hills(16, 110)], vec![r], Some(7), 64.0);
        t.sea = Some((64, 2));
        for seed in [3, 11] {
            for cx in -1..=1 {
                for cz in -1..=1 {
                    for cy in [-2, 0, 3, 4, 5] {
                        let made = cube(&t, seed, [cx, cy, cz]);
                        for i in (0..4096).step_by(13) {
                            let (x, y, z) = (cx * 16 + (i % 16) as i32, cy * 16 + (i / 256) as i32, cz * 16 + (i / 16 % 16) as i32);
                            assert_eq!(made[i], t.read(seed, x, y, z), "seed {seed}, at {x} {y} {z}");
                        }
                    }
                }
            }
        }
    }

    /// Lava lakes lie on stone, not in every open block between two heights (lava hanging
    /// over caves below).
    #[test]
    fn lava_lakes_rest_on_stone() {
        let t = terrain(vec![hills(16, 110)], Vec::new(), Some(7), 64.0);
        let (mut lava, mut hanging) = (0, 0);
        for cx in -3..3 {
            for cz in -3..3 {
                let column: rustc_hash::FxHashMap<i32, Vec<u32>> = (-32..1).map(|cy| (cy, cube(&t, 9, [cx, cy, cz]))).collect();
                let at = |i: usize, y: i32| {
                    column
                        .get(&(y >> 4))
                        .map(|b| b[((y & 15) as usize * 16 + i / 16) * 16 + i % 16])
                };
                for i in 0..256 {
                    for y in -511..16 {
                        if at(i, y) == Some(7) {
                            lava += 1;
                            if at(i, y - 1) == Some(0) {
                                hanging += 1;
                            }
                        }
                    }
                }
            }
        }
        assert!(lava > 0, "no lakes at all");
        assert_eq!(hanging, 0, "{hanging} of {lava} lava blocks over air");
    }

    /// chiacraft (column-cheap): `core:lazy_fields` works out a rule's fields only when the height
    /// is in its range; every column comes out the same as with all the fields worked out first:
    /// fields reading fields, a mask reading one, rules by height and by fields only rules read.
    #[test]
    fn lazy_fields_change_nothing() {
        let st = |kind: u32, salt: u64, a: i32, b: i32| Step { kind, salt, a, b, c: 0 };
        let noise = |salt: u64, size: i32| vec![st(ek::X, 0, 0, 0), st(ek::Z, 0, 0, 0), st(ek::NOISE, salt, size, 3)];
        let field = |name: &str, steps: Vec<Step>| Field { name: name.into(), expr: Expr(steps) };
        let mut reads_first = noise(2, 900);
        reads_first.extend([st(ek::FIELD, 0, 0, 0), st(ek::ADD, 0, 0, 0)]);
        let fields =
            vec![field("a", noise(1, 1200)), field("b", reads_first), field("rule_only", noise(3, 700)), field("high_only", noise(4, 500))];
        let mut hills = noise(5, 600);
        hills.extend([st(ek::CONST, 0, 40 * 16, 0), st(ek::MUL, 0, 0, 0)]);
        let feature = Feature {
            name: "hills".into(),
            height: Expr(hills),
            mask: Some(Expr(vec![st(ek::FIELD, 0, 0, 0)])),
            custom: None,
            custom_batch: None,
            gpu: None,
        };
        let cond = |field: usize, lo: i32| Cond { field, lo, hi: i32::MAX, per_block: 0, from: 0 };
        let rules = vec![
            Rule { height: (80, i32::MAX), ranges: vec![cond(3, 0), cond(1, -500)], ..rule(1) },
            Rule { ranges: vec![cond(2, 300)], ..rule(2) },
            Rule { height: (i32::MIN, 64), ranges: vec![cond(1, 0)], ..rule(3) },
            rule(4),
        ];
        let t = Terrain::new(1, q4(64.0), None, fields, vec![feature], rules, None, Vec::new());
        for i in 0..4096 {
            let (x, z) = (i % 64 * 37 - 1200, i / 64 * 41 - 900);
            assert_eq!(t.compute_as(7, x, z, None, false), t.compute_as(7, x, z, None, true), "column ({x}, {z})");
        }
    }

    #[test]
    fn first_matching_rule_wins() {
        let low = |b| Rule { height: (i32::MIN, 60), ..rule(b) };
        assert_eq!(
            terrain(Vec::new(), vec![low(1), rule(2)], None, 70.0)
                .column(1, 0, 0)
                .biome,
            2
        );
        assert_eq!(
            terrain(Vec::new(), vec![low(1), rule(2)], None, 50.0)
                .column(1, 0, 0)
                .biome,
            1
        );
    }

    fn biome_rule(name: &str, biome: &str) -> BiomeRule {
        BiomeRule {
            name: if name.is_empty() { biome } else { name }.into(),
            fields: rf::BIOME,
            biome: biome.into(),
            height: [i32::MIN, i32::MAX],
            depth: 3,
            deep_below: i32::MIN,
            bare_above: i32::MAX,
            ..Default::default()
        }
    }

    /// A terrain entry of stone `a:stone`, then `ops` (operation, component, value, anchor) in order.
    struct Ops(Entry, Vec<String>);

    impl Ops {
        fn new() -> Ops {
            Ops(Entry::default(), Vec::new()).op(vo::SET, t::STONE, "a:stone".to_string(), "")
        }

        fn op<V: abi::data::Data>(mut self, op: u32, name: &str, v: V, anchor: &str) -> Ops {
            let mut o = RawEntry::engine(abi::entry_kind::TERRAIN, "")
                .set(name, v)
                .ops
                .remove(0);
            (o.op, o.anchor) = (op, anchor.into());
            self.0.apply(&o, weft_abi::ModId(0), &mut self.1);
            self
        }

        fn push<V: abi::data::Data>(self, name: &str, v: V) -> Ops {
            self.op(vo::PUSH, name, v, "")
        }

        fn build(mut self, names: &Names) -> (Terrain, Vec<String>) {
            let t = build("a:dim", &self.0, names, &mut self.1);
            (t, self.1)
        }
    }

    fn built(ops: Ops) -> (Vec<u32>, Vec<String>) {
        let biomes = ["a:plains", "a:desert", "b:savanna", "b:dunes", "a:snow"];
        let names = Names {
            block: &|n| (n == "a:stone").then_some(1),
            biome: &|n| biomes.iter().position(|b| *b == n).map(|i| i as u32),
            biome_rule: &|_| None,
            erosion: &|_| None,
        };
        let (t, errors) = ops.build(&names);
        (t.rules.iter().map(|r| r.biome).collect(), errors)
    }

    /// Edits find rules by name (a biome's own name by default) and keep the owner's order around them.
    #[test]
    fn edits_insert_by_name() {
        let base = || {
            Ops::new()
                .push(t::RULES, biome_rule("", "a:desert"))
                .push(t::RULES, biome_rule("", "a:plains"))
        };
        let ops = base()
            .op(vo::INSERT_BEFORE, t::RULES, biome_rule("", "b:savanna"), "a:desert")
            .op(vo::INSERT_AFTER, t::RULES, biome_rule("", "b:dunes"), "a:desert");
        assert_eq!(built(ops), (vec![2, 1, 3, 0], vec![]));

        let ops = base()
            .op(vo::REPLACE_ITEM, t::RULES, biome_rule("", "b:dunes"), "a:desert")
            .op(vo::REMOVE_ITEM, t::RULES, BiomeRule::default(), "a:plains");
        assert_eq!(built(ops).0, vec![3]);

        // A second rule of the same biome needs a name of its own.
        let ops = base().op(vo::INSERT_BEFORE, t::RULES, biome_rule("", "a:desert"), "a:plains");
        assert_eq!(built(ops).1.len(), 1);
        let ops = base().op(vo::INSERT_BEFORE, t::RULES, biome_rule("b:hot_coast", "a:desert"), "a:plains");
        assert_eq!(built(ops), (vec![1, 1, 0], vec![]));

        // An edit whose target is missing says so, like any list edit, and changes nothing.
        let ops = base().op(vo::INSERT_BEFORE, t::RULES, biome_rule("", "b:savanna"), "a:jungle");
        let (rules, errors) = built(ops);
        assert_eq!((rules, errors.len()), (vec![1, 0], 1));

        // One rule edited: only the fields the edit gives.
        let mut taller = biome_rule("a:desert", "");
        (taller.fields, taller.height) = (rf::HEIGHT, [0, 99]);
        let (t, errors) = base().push(t::RULE_EDITS, taller).build(&Names {
            block: &|_| Some(1),
            biome: &|n| (n == "a:desert").then_some(7),
            erosion: &|_| None,
            biome_rule: &|_| None,
        });
        assert_eq!((t.rules[0].biome, t.rules[0].height, errors.len()), (7, (0, 99), 1), "a:plains is unknown here");
    }

    /// A rule starts from its biome's climate and surface and overrides only what it sets.
    #[test]
    fn rules_inherit_the_biome() {
        let range = |name: &str, min, max| abi::RuleRange { name: name.into(), min, max, ..Default::default() };
        let mut desert = biome_rule("", "a:desert");
        desert.fields = rf::RANGES | rf::SURFACE;
        desert.ranges = vec![range("temperature", 0.35, f64::INFINITY)];
        (desert.top, desert.filler, desert.depth) = ("a:sand".into(), "a:sand".into(), 3);
        let mut coast = biome_rule("a:coast", "a:desert");
        coast.fields |= rf::RANGES | rf::HEIGHT;
        coast.ranges = vec![range("temperature", 0.0, 1.0)];
        coast.height = [0, 64];
        let names = Names {
            block: &|n| Some(if n == "a:sand" { 2 } else { 1 }),
            biome: &|_| Some(0),
            erosion: &|_| None,
            biome_rule: &|n| (n == "a:desert").then_some(&desert),
        };
        let (t, errors) = Ops::new()
            .push(t::RULES, coast)
            .push(t::RULES, biome_rule("", "a:desert"))
            .build(&names);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            (&t.rules[0].ranges[..], t.rules[0].height, t.rules[0].top),
            (&[Cond { field: 0, lo: 0, hi: ONE, per_block: 0, from: 0 }][..], (0, 64), Some(2))
        );
        assert_eq!(
            (&t.rules[1].ranges[..], t.rules[1].height, t.rules[1].top),
            (&[Cond { field: 0, lo: q12(0.35), hi: 1 << 18, per_block: 0, from: 0 }][..], (i32::MIN, i32::MAX), Some(2))
        );
    }

    /// chiacraft (terrain-wins): a condition cooled by height tests the field less its cooling,
    /// the integers `terrain.wgsl` takes (`Cond::value`).
    #[test]
    fn cooled_conditions_read_the_height() {
        let c = Cond { field: 0, lo: i32::MIN, hi: q12(-0.5), per_block: per_block_q20(1.0 / 60.0), from: 63 };
        let v = [0];
        assert_eq!(c.value(&v, 63), 0);
        assert!(!c.holds(&v, 63 + 29), "half a unit needs 30 blocks up");
        assert!(c.holds(&v, 63 + 31));
        assert!(c.value(&v, 0) > 0, "below `from` it warms");
    }

    #[test]
    fn expressions_are_checked() {
        let none = |_: &str| None;
        let ok = |steps: Vec<ExprStep>| Expr::resolve(&steps, &none).map(|_| ());
        assert!(ok(vec![step(ek::X, 0), step(ek::Z, 0), step(ek::ADD, 0)]).is_ok());
        assert!(ok(vec![step(ek::ADD, 0)]).is_err(), "nothing to add");
        assert!(ok(vec![step(ek::X, 0), step(ek::Z, 0)]).is_err(), "two values left");
        assert!(ok(vec![]).is_err());
        assert!(ok(vec![step(99, 0)]).is_err(), "unknown step");
        assert!(ok(vec![step(ek::NOISE, 0)]).is_err(), "noise needs x and z");
        let deep = vec![step(ek::X, 0); limit::DEPTH as usize + 1];
        let mut deep: Vec<ExprStep> = deep;
        deep.extend(vec![step(ek::ADD, 0); limit::DEPTH as usize]);
        assert!(ok(deep).is_err(), "too deep");
        let mut by_name = step(ek::FIELD, 0);
        by_name.name = "wet".into();
        assert!(ok(vec![by_name.clone()]).is_err(), "no such field");
        assert_eq!(
            Expr::resolve(&[by_name], &|n| (n == "wet").then_some(5))
                .unwrap()
                .0[0]
                .a,
            5
        );
    }

    #[test]
    fn expressions_compute() {
        let at = |steps: Vec<ExprStep>| expr(steps).eval(&[], 5, 160, -48);
        assert_eq!(at(vec![step(ek::X, 0), step(ek::Z, 0), step(ek::SUB, 0)]), 208);
        // Fixed point: 2.5 * 1.5, and the factors held where the product still fits.
        assert_eq!(at(vec![step(ek::CONST, 10240), step(ek::CONST, 6144), step(ek::MUL, 0)]), 15360);
        assert_eq!(at(vec![step(ek::CONST, i32::MAX), step(ek::CONST, i32::MAX), step(ek::MUL, 0)]), (MUL_LIMIT * MUL_LIMIT) >> 12);
        // Integers round toward zero, a zero divisor gives 0, a remainder is never negative.
        assert_eq!(at(vec![step(ek::CONST, -7), step(ek::CONST, 2), step(ek::DIV, 0)]), -3);
        assert_eq!(at(vec![step(ek::CONST, 7), step(ek::CONST, 0), step(ek::DIV, 0)]), 0);
        assert_eq!(at(vec![step(ek::CONST, -7), step(ek::CONST, 5), step(ek::REM, 0)]), 3);
        assert_eq!(at(vec![step(ek::CONST, i32::MIN), step(ek::ABS, 0)]), i32::MIN);
        let ramp = |from, to| ExprStep { b: to, ..step(ek::RAMP, from) };
        assert_eq!(at(vec![step(ek::CONST, 2048), ramp(0, ONE)]), 2048);
        assert_eq!(at(vec![step(ek::CONST, -819), ramp(0, -1638)]), 2048);
        // Noise takes the position from the stack, so it can be moved (a warp).
        let noise = |x, z| expr(vec![step(ek::CONST, x), step(ek::CONST, z), noise(7, 100 * 16, 3)]).eval(&[], 5, 0, 0);
        assert_eq!(noise(160, -48), fbm(seed32(5, 7), 160, -48, 100 * 16, 3));
        let hills = hills(16, 110).height.eval(&[], 5, 160, -48);
        assert_eq!(hills, (fbm(seed32(5, salt::HILLS), 160, -48, 110 * 16, 4) * 16 * 16) >> 12);
    }

    /// Fields and features see the fields they name, later ones see earlier ones, and the standard
    /// ones nothing asks for are never computed.
    #[test]
    fn fields_are_resolved_and_pruned() {
        let field = |name: &str, value: Vec<ExprStep>| abi::TerrainField { name: name.into(), value };
        let by_name = |n: &str| ExprStep { name: n.into(), ..step(ek::FIELD, 0) };
        let wet_range = |name: &str| {
            let mut r = biome_rule("", "a:desert");
            r.fields |= rf::RANGES;
            r.ranges = vec![abi::RuleRange { name: name.into(), min: 0.5, max: f64::INFINITY, ..Default::default() }];
            r
        };
        let names = Names { block: &|_| Some(1), biome: &|_| Some(0), biome_rule: &|_| None, erosion: &|_| None };
        // `wet` is twice the humidity; `damp` uses `wet`; only `damp` is asked for.
        let (t, errors) = Ops::new()
            .push(t::FIELDS, field("wet", vec![by_name("humidity"), step(ek::CONST, 2 * ONE), step(ek::MUL, 0)]))
            .push(t::FIELDS, field("damp", vec![by_name("wet"), step(ek::CONST, 100), step(ek::ADD, 0)]))
            .push(t::RULES, wet_range("damp"))
            .build(&names);
        assert!(errors.is_empty(), "{errors:?}");
        let used: Vec<(&str, bool)> = t
            .fields
            .iter()
            .map(|f| (f.name.as_str(), !f.expr.0.is_empty()))
            .collect();
        assert_eq!(used, [("temperature", false), ("humidity", true), ("continent", false), ("wet", true), ("damp", true)]);
        // A field can't use one declared after it, and a rule can't ask for one that is not there.
        let (_, errors) = Ops::new()
            .push(t::FIELDS, field("early", vec![by_name("late")]))
            .push(t::FIELDS, field("late", vec![step(ek::X, 0)]))
            .build(&names);
        assert_eq!(errors.len(), 1, "{errors:?}");
        let (_, errors) = Ops::new()
            .push(t::RULES, wet_range("nothing"))
            .build(&names);
        assert_eq!(errors.len(), 1, "{errors:?}");
        // Declared again, the standard temperature is replaced where it stands.
        let (t, _) = Ops::new()
            .push(t::FIELDS, field("temperature", vec![step(ek::CONST, 7)]))
            .push(t::RULES, wet_range("temperature"))
            .build(&names);
        assert_eq!(t.fields[0].expr.eval(&[], 1, 0, 0), 7);
    }

    #[test]
    fn far_surface_block_is_the_column_s_own_before_caves() {
        // Distant terrain's faces (`one_column`): what the top of the column is, its own column
        // worked out once, caves left out; the near answer where caves didn't take the surface.
        let t = terrain(vec![hills(16, 110)], Vec::new(), Some(1), 64.0);
        let mut same = 0;
        for i in 0..256 {
            let (x, z) = (i % 16, i / 16);
            let near = t.surface_block(3, x, z);
            let far = one_column(|| t.surface_block(3, x, z));
            assert_ne!(far, 0, "at {x} {z}: caves never take a far face's top");
            if near != 0 {
                assert_eq!(far, near, "at {x} {z}");
                same += 1;
            }
        }
        assert!(same > 0);
    }

    /// chiacraft: the standard fields are `weft_noise::fixed::Fields` to the integer (our land's CPU
    /// copies read those), at the default continent scale and at a dimension's own.
    #[test]
    fn standard_fields_match_the_cpu_fields() {
        let names = Names { block: &|_| Some(1), biome: &|_| Some(0), biome_rule: &|_| None, erosion: &|_| None };
        let ranged = |name: &str| {
            let mut r = biome_rule("", "a:land");
            r.name = format!("a:{name}");
            r.fields |= rf::RANGES;
            r.ranges = vec![abi::RuleRange { name: name.into(), min: -10.0, max: 10.0, ..Default::default() }];
            r
        };
        for scale in [None, Some(1800.0)] {
            let mut ops = Ops::new()
                .push(t::RULES, ranged("temperature"))
                .push(t::RULES, ranged("humidity"))
                .push(t::RULES, ranged("continent"));
            if let Some(v) = scale {
                ops = ops.op(vo::SET, t::CONTINENT_SCALE, v, "");
            }
            let (t, errors) = ops.build(&names);
            assert!(errors.is_empty(), "{errors:?}");
            for seed in [1u64, 42] {
                let f = t.fields(seed);
                for (x, z) in [(0, 0), (12_345, -6_789), (-40_000, 33_333), (2_000_000, -1_500_000)] {
                    let v = t.field_values(seed, x, z);
                    assert_eq!(
                        [v[0], v[1], v[2]],
                        [f.temperature(x, z), f.humidity(x, z), f.continent(x, z)],
                        "seed {seed} at {x} {z}, scale {scale:?}"
                    );
                }
            }
        }
    }

    /// chiacraft: the continent scale defaults to the noise's own and follows its component; under
    /// a block is an error.
    #[test]
    fn continent_scale_defaults_and_follows_its_component() {
        let names = Names { block: &|_| Some(1), biome: &|_| Some(0), biome_rule: &|_| None, erosion: &|_| None };
        let make = |v: Option<f64>| {
            let mut ops = Ops::new();
            if let Some(v) = v {
                ops = ops.op(vo::SET, t::CONTINENT_SCALE, v, "");
            }
            let (t, errors) = ops.build(&names);
            (t.continent_scale, errors.len())
        };
        assert_eq!(make(None), (weft_noise::fixed::CONTINENT_SCALE, 0));
        assert_eq!(make(Some(1800.0)), (q4(1800.0), 0));
        assert_eq!(make(Some(0.5)), (weft_noise::fixed::CONTINENT_SCALE, 1));
    }
}
