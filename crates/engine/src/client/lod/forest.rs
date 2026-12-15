//! The ground and the things growing on it have different silhouettes. Bake the mod's
//! scatter shapes from several directions once. A tile only owns their roots and records.
use std::hash::{DefaultHasher, Hash};

use glam::{IVec2, IVec3, Vec2, Vec3};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use weft_noise::{hash, mix, unit};

use super::{Columns, TileKey, WORDS, sample_offset};
use crate::client::textures::GameTextures;
use crate::content::Content;
use crate::features::{Shape, grid_layout};
use crate::generation::Snapshot;
use crate::gpu_layout::forest::{ELEVATIONS, FRAME, VIEWS};
use crate::server::lod_tops::impostor_block;

const VARIANTS: usize = 4;
const GROVE: i32 = 4; // Scatter cells per side of a baked group.
/// chiacraft (far-tree-cover): the widest a grove is drawn, its model's width times this (`terrain.wgsl`
/// `FAR_TREE_MAG_MAX`): past it a coarser level's groves are fewer, not wider.
const MAX_MAGNIFICATION: f32 = 4.0;
const EXTENT: f32 = 1.7320508;

/// chiacraft (far-tree-cover, 12-07): where a far tile's groves' time goes (`far_records`, this
/// thread's last tile): patches tried, terrain columns asked and their µs, thinning (rules and the
/// mod's hook) µs. ftc16: 1.3 s a level 5-7 tile on four threads.
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct GroveCost {
    pub patches: u32,
    pub columns: u32,
    pub column_us: u64,
    pub thin_us: u64,
    pub grounds: u32,
    pub ground_us: u64,
}
thread_local! {
    static GROVE_COST: std::cell::Cell<GroveCost> = const { std::cell::Cell::new(GroveCost { patches: 0, columns: 0, column_us: 0, thin_us: 0, grounds: 0, ground_us: 0 }) };
}
fn grove_cost(f: impl FnOnce(&mut GroveCost)) {
    GROVE_COST.with(|c| {
        let mut v = c.get();
        f(&mut v);
        c.set(v);
    });
} // Radius of the normalized [-1, 1] object box.
const MIN_SHADOW_MARGIN: i32 = 12;

pub(super) fn shadow_margin(step: i32) -> i32 {
    MIN_SHADOW_MARGIN.max(2 * step)
}
type Voxels = Vec<(IVec3, u32)>;
type Colors = FxHashMap<u32, [FacePixels; 6]>;

struct FacePixels {
    side: usize,
    rgba: Box<[[u8; 4]]>,
}
pub(super) type Atlases = Vec<Vec<Vec<u8>>>;

/// chiacraft (lod-ab, 11-28): a face's texels before its tint, and its tint kind, so the atlases can
/// be baked again with the biome colours of the moment (`TintTable`).
struct RawFace {
    side: usize,
    rgba: std::sync::Arc<[[u8; 4]]>,
    tint: u8,
}

/// chiacraft: what a bake needs, kept for baking again: every model with its blocks and biome, and
/// the untinted faces of every state in them.
struct BakeInput {
    models: Vec<(Model, Voxels, u32)>,
    raw: FxHashMap<u32, [RawFace; 6]>,
}

/// chiacraft (lod-ab, 11-28): the biome tint colours a bake uses: the client's table of the moment
/// (`ClientWorld::biome_tints`, a mod's `set_biome_tints`: the seasons' leaves, base's Minecraft
/// colours), biome by biome, one colour per tint kind. Upstream baked the content's registered
/// colours once, so far forests never turned with the seasons.
#[derive(Clone, PartialEq, Hash)]
pub(super) struct TintTable {
    pub(super) table: Vec<u32>,
    pub(super) kinds: usize,
}

impl TintTable {
    /// chiacraft (far-trees-past-import, 12-10): the most any 8-bit channel of `now` moved from this
    /// (the baked table), over the tint kinds in `kinds` (bit k - 1: kind k; bit 63 also every kind
    /// past it) only: the table carries kinds no atlas face takes (base's snow line, a packed snow
    /// profile told every second in an imported world). `u32::MAX` when its shape changed.
    pub(super) fn moved(&self, now: &TintTable, kinds: u64) -> u32 {
        if self.kinds != now.kinds || self.table.len() != now.table.len() {
            return u32::MAX;
        }
        let used = |i: usize| kinds >> (i % self.kinds.max(1)).min(63) & 1 != 0;
        self.table
            .iter()
            .zip(&now.table)
            .enumerate()
            .filter(|&(i, _)| used(i))
            .flat_map(|(_, (&a, &b))| [16, 8, 0].map(|s| ((a >> s) & 255).abs_diff((b >> s) & 255)))
            .max()
            .unwrap_or(0)
    }

    fn get(&self, kind: u8, biome: u32) -> u32 {
        let Some(i) = (kind as usize).checked_sub(1) else { return 0xFF_FFFF };
        let row = if self.table.len() == self.kinds { 0 } else { biome as usize * self.kinds };
        self.table.get(row + i).copied().unwrap_or(0xFF_FFFF)
    }
}

#[derive(Clone, Copy, Hash)]
struct Model {
    atlas: u32,
    radius: i32,
    height: i32,
    canopy_center: IVec2,
    canopy_radius: i32,
}

struct Biome {
    chance: f32,
    trees: Vec<Option<Model>>,
    groves: [Option<Model>; VARIANTS],
}

struct Scatter {
    feature: usize,
    seed: u64,
    spacing: i32,
    template: bool,
    biomes: Vec<Option<Biome>>,
}

pub(super) struct Forest {
    /// chiacraft: kept for `rebake`.
    input: std::sync::Arc<BakeInput>,
    /// chiacraft (far-trees-past-import, 12-10): the tint kinds the atlases' faces take (bit k - 1:
    /// kind k; bit 63 also every kind past it), so only their colours bake again (`TintTable::moved`).
    kinds: u64,
    dim: u32,
    scatter: Vec<Scatter>,
    /// chiacraft (far-tree-cover): `Shapes`'s sample sites (`cover`).
    sites: Sites,
    /// chiacraft (lodall, 12-07): `Shapes`'s `Kept`, each scatter's share kept per biome (`cover`).
    kept: Kept,
}

/// chiacraft (far-tree-cover): a biome's tree cover on the coarsest far tiles (`Forest::cover`).
#[derive(Clone, Copy, Default)]
pub(super) struct TreeCover {
    /// The share of the ground under crowns, 0 to 1.
    pub share: f32,
    /// chiacraft (forest-floor, 12-07): the share of the ground under crowns seen from above (the
    /// crowns' area, not `share`'s low-angle silhouette), from the same trees: for the floor
    /// patches decorations lay thicker under crowns (`Cover::set_crowns`).
    pub ground: f32,
    /// The crowns' mean top above the ground, blocks.
    pub top: i32,
    pub leaves: Option<u32>,
    /// chiacraft (far-tree-cover #9, 12-07): the biome's main scatter for the coarse tiles' tree
    /// layer (`terrain.wgsl` `far_trees`): the share of its starts kept, its spacing and its grove
    /// models (atlas model, height, radius, all at `GROVE` scale).
    pub kept: f32,
    pub spacing: i32,
    pub groves: [Option<(u32, i32, i32)>; VARIANTS],
}

pub(super) struct TileForest {
    pub(super) instances: Vec<[u32; 4]>,
    pub(super) shadow: [[i32; super::GRID]; super::GRID],
    pub(super) y: (i32, i32),
}

/// chiacraft (joinclient, 12-05): every impostor feature's sample shapes in each biome, the slow
/// part of `Forest::new` (1.5 s on the 5090, 2.9 s on the laptop, jc_c: the whole of the entry's
/// one long frame). They need no textures, so they are made in the background (`Shapes::start`)
/// and the far land waits for them while the world opens. Indexed by feature, then biome.
pub(super) struct Shapes(Vec<Vec<Option<Vec<Voxels>>>>, Sites, Kept);

/// chiacraft (lodall, 12-07): per impostor feature, then biome, the share of its starts its fit,
/// thinning and share keep at the sample sites (`Forest::cover`; 1 in a biome with no site).
/// Worked out in the background with the shapes: on the frame thread, `cover` took 5.0 s on the
/// laptop when the far tiles started (riverside trees' share callback, ~15 ms a site: the
/// Medium preset's one 5 s frame in lap_la2, pack off).
type Kept = Vec<Vec<f32>>;

/// chiacraft (far-tree-cover): the sample sites `Shapes::new` found: biome, root (above the
/// ground) and the ground's block, kept to weigh each scatter's tree cover by how many of its
/// starts its thinning keeps (`Forest::cover`).
type Sites = Vec<(u32, IVec3, u32)>;

impl Shapes {
    /// `Shapes::new` on the background pool.
    pub(super) fn start(dim: u32, seed: u64) -> crossbeam_channel::Receiver<Shapes> {
        let (tx, rx) = crossbeam_channel::bounded(1);
        crate::background().spawn(move || {
            let started = std::time::Instant::now();
            let shapes = Shapes::new(crate::content::content(), dim, seed);
            log::debug!(target: "load", "distant forest: sample shapes made in {:.0} ms (background)", started.elapsed().as_secs_f64() * 1e3);
            let _ = tx.send(shapes);
        });
        rx
    }

    fn new(c: &Content, dim: u32, seed: u64) -> Self {
        // An imported world's land carries its own trees and draws none of ours (`instances`).
        // chiacraft (far-trees-past-import, 12-10): but past its edge it does: the shapes are made.
        if super::imported(dim) && !super::far_trees_past_import() {
            return Shapes(Vec::new(), Vec::new(), Vec::new());
        }
        let def = &c.dims[dim as usize];
        // Mod callbacks can inspect their actual substrate. Take representative surface sites
        // from this seed, preferring the requested biome and a ground accepted by the feature.
        // chiacraft (lod-ab, 11-27): none when no feature is an impostor, and worked out on every
        // core: on base's CPU landform each site took ~18 ms, 9.2 s on the frame thread at every
        // world load (fly_load), with nothing to draw.
        let any = def.features.iter().any(|f| f.impostor_grid().is_some());
        let sites: Vec<_> = (0..if any { 512u64 } else { 0 })
            .into_par_iter()
            .filter_map(|i| {
                let h = mix(i);
                let x = (h as i16) as i32;
                let z = ((h >> 32) as i16) as i32;
                let col = def.column(seed, x, z)?;
                if col.height == i32::MIN {
                    return None;
                }
                Some((col.biome, IVec3::new(x, col.height + 1, z), def.surface_block(seed, x, z)))
            })
            .collect();
        let fields = def.fields(seed);
        let mut out = Vec::with_capacity(def.features.len());
        let mut kept = Vec::with_capacity(def.features.len());
        for (feature, f) in def.features.iter().enumerate() {
            let Some((_, chance)) = f.impostor_grid() else {
                out.push(Vec::new());
                kept.push(Vec::new());
                continue;
            };
            // chiacraft (lodall, 12-07): what `Forest::cover` keeps of this scatter at each site,
            // every site on every core, then the mean per biome (`Kept`).
            let at_site: Vec<f32> = sites
                .par_iter()
                .map(|&(b, p, ground)| {
                    let fits = (f.y[0]..=f.y[1]).contains(&p.y)
                        && (f.fit.over_water || def.sea_level().is_none_or(|sea| p.y > sea))
                        && f.fit.ground.is_none_or(|m| c.matchers.has(m, ground));
                    if !fits || chance.in_biome(c, b) <= 0.0 {
                        return 0.0;
                    }
                    let thin = f.thin.as_ref().map_or(1.0, |t| {
                        if t.applies_in(c, b) && t.mask.value(&fields, p.x * 16, p.z * 16) > 0 {
                            if t.keep == 0 { 0.0 } else { 1.0 / t.keep as f32 }
                        } else {
                            1.0
                        }
                    });
                    let share = crate::features::share_taken(f.grade.as_ref(), f.thin_share, &fields, p.x, p.z, p.y - 1);
                    thin * (1.0 - share as f32 / 4096.0)
                })
                .collect();
            let mut sum = vec![(0.0f32, 0u32); c.biomes.len()];
            for (&(b, _, _), &k) in sites.iter().zip(&at_site) {
                if let Some(s) = sum.get_mut(b as usize) {
                    *s = (s.0 + k, s.1 + 1);
                }
            }
            kept.push(
                sum.iter()
                    .map(|&(k, n)| if n == 0 { 1.0 } else { k / n as f32 })
                    .collect(),
            );
            let template = matches!(f.shape, Shape::Template(_));
            let variants = if template { f.transforms.len() } else { VARIANTS };
            let snapshot = Snapshot::new(c, dim, seed, f.stage);
            let skip = |b: u32| {
                chance.in_biome(c, b) <= 0.0
                    || f.biome
                        .as_ref()
                        .is_some_and(|mask| !crate::refs::has(mask, b))
            };
            // chiacraft (join-speed, 12-03): every biome's sample shapes made at once, on every
            // core; the rest below goes in order as before, so the atlases and the signature are
            // the same. One biome after another it was 1.5-2.1 s on the frame thread at every
            // join on the 5090 (ero0, lc9: "forest 2071 ms").
            let per_biome: Vec<Option<Vec<Voxels>>> = (0..c.biomes.len() as u32)
                .into_par_iter()
                .map(|b| {
                    if skip(b) {
                        return None;
                    }
                    let fits = |p: IVec3, ground| {
                        (f.y[0]..=f.y[1]).contains(&p.y)
                            && (f.fit.over_water || def.sea_level().is_none_or(|sea| p.y > sea))
                            && f.fit.ground.is_none_or(|m| c.matchers.has(m, ground))
                    };
                    let mut roots: Vec<_> = sites
                        .iter()
                        .filter(|&&(biome, p, g)| biome == b && fits(p, g))
                        .map(|s| s.1)
                        .collect();
                    roots.extend(
                        sites
                            .iter()
                            .filter(|s| s.0 != b && fits(s.1, s.2))
                            .map(|s| s.1),
                    );
                    let samples: Vec<Voxels> = (0..variants)
                        .map(|variant| {
                            let transform = f.transforms[variant % f.transforms.len()];
                            roots
                                .iter()
                                .cycle()
                                .skip(variant)
                                .take(48.min(roots.len()))
                                .enumerate()
                                .find_map(|(attempt, &root)| {
                                    let random = mix((variant * 48 + attempt) as u64);
                                    let mut blocks =
                                        crate::features::sample(snapshot, feature, root - IVec3::Y * f.fit.buried, b, random, transform);
                                    // A coating such as moss should not expand the silhouette by a full block.
                                    blocks.retain(|&(_, state)| impostor_block(c, state));
                                    (!blocks.is_empty()).then_some(blocks)
                                })
                                .unwrap_or_default()
                        })
                        .collect();
                    Some(samples)
                })
                .collect();
            out.push(per_biome);
        }
        Shapes(out, sites, kept)
    }
}

impl Forest {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        c: &Content,
        dim: u32,
        seed: u64,
        faces: &[[(u32, u32); 6]],
        textures: &GameTextures,
        tints: TintTable,
        shapes: Shapes,
        signature: &mut DefaultHasher,
    ) -> (Self, crossbeam_channel::Receiver<Atlases>) {
        let mut scatter = Vec::new();
        let mut models = Vec::new();
        let mut texels: FxHashMap<(u32, usize), std::sync::Arc<[[u8; 4]]>> = FxHashMap::default();
        let mut raw: FxHashMap<u32, [RawFace; 6]> = FxHashMap::default();
        let def = &c.dims[dim as usize];
        let leaves = c.components.id("leaves");
        let (sites, kept) = (shapes.1, shapes.2);
        let mut shapes = shapes.0;
        for (feature, f) in def.features.iter().enumerate() {
            let Some((spacing, chance)) = f.impostor_grid() else { continue };
            let template = matches!(f.shape, Shape::Template(_));
            let mut biomes = Vec::new();
            // The sample shapes made in the background (`Shapes`), one list per biome.
            let mut per_biome = shapes
                .get_mut(feature)
                .map(std::mem::take)
                .unwrap_or_default();
            per_biome.resize_with(c.biomes.len(), || None);
            for b in 0..c.biomes.len() as u32 {
                let chance = chance.in_biome(c, b);
                let Some(mut samples) = per_biome[b as usize].take() else {
                    biomes.push(None);
                    continue;
                };
                let Some(example) = samples.iter().find(|shape| !shape.is_empty()).cloned() else {
                    biomes.push(None);
                    continue;
                };
                if !template {
                    for shape in samples.iter_mut().filter(|shape| shape.is_empty()) {
                        *shape = example.clone();
                    }
                }
                // chiacraft: the faces untinted (`RawFace`), tinted at the bake (`bake_all`).
                for &(_, state) in samples.iter().flatten() {
                    raw.entry(state).or_insert_with(|| {
                        let foliage = leaves.is_some_and(|tag| c.components.has(crate::components::BLOCK, state, tag));
                        std::array::from_fn(|dir| {
                            let (tex, tint) = faces[state as usize][dir];
                            // Keep individual leaf holes in the bake instead of averaging the whole face.
                            let side = if foliage { 16 } else { 4 };
                            let rgba = texels
                                .entry((tex, side))
                                .or_insert_with(|| textures.impostor_texels(tex, side).into())
                                .clone();
                            RawFace { side, rgba, tint: tint as u8 }
                        })
                    });
                }
                let mut register = |blocks: Voxels| {
                    let radius = blocks
                        .iter()
                        .map(|(p, _)| (-p.x).max(p.x + 1).max(-p.z).max(p.z + 1))
                        .max()?;
                    let height = blocks.iter().map(|(p, _)| p.y + 1).max()?;
                    let canopy: FxHashSet<_> = blocks
                        .iter()
                        .filter(|(p, _)| p.y >= height / 2)
                        .map(|(p, _)| IVec2::new(p.x, p.z))
                        .collect();
                    let area = canopy.len() as f32;
                    let center = canopy.iter().map(|p| p.as_vec2() + 0.5).sum::<Vec2>() / area;
                    let model = Model {
                        radius,
                        height,
                        atlas: models.len() as u32,
                        canopy_center: center.round().as_ivec2(),
                        canopy_radius: (area / std::f32::consts::PI).sqrt().ceil() as i32,
                    };
                    model.hash(signature);
                    models.push((model, blocks, b));
                    Some(model)
                };
                let trees: Vec<_> = samples.iter().cloned().map(&mut register).collect();
                let groves = std::array::from_fn(|v| {
                    if spacing > (1 << super::MAX_LEVEL) / 2 {
                        return None;
                    }
                    let mut blocks = Vec::new();
                    for z in 0..GROVE {
                        for x in 0..GROVE {
                            let h = hash(mix(v as u64), x as i64, 0, z as i64);
                            if unit(h.rotate_left(17)) >= chance as f64 {
                                continue;
                            }
                            let ((dx, dz), _, random, _) = grid_layout(c, f, (x, z), spacing, h);
                            let v = variant(random, template, samples.len());
                            let offset = IVec3::new(dx - GROVE * spacing / 2, 0, dz - GROVE * spacing / 2);
                            blocks.extend(samples[v].iter().map(|&(p, s)| (p + offset, s)));
                        }
                    }
                    register(blocks)
                });
                (b, chance.to_bits(), &trees, groves).hash(signature);
                biomes.push(Some(Biome { chance, trees, groves }));
            }
            if biomes.iter().any(Option::is_some) {
                let ground = f.fit.ground.map(|m| c.matchers.set(m));
                (feature, f.salt, spacing, f.y, f.fit.buried, f.fit.over_water, ground).hash(signature);
                scatter.push(Scatter { feature, seed: seed ^ f.salt, spacing, template, biomes });
            }
        }
        let input = std::sync::Arc::new(BakeInput { models, raw });
        let kinds = input
            .raw
            .values()
            .flatten()
            .filter_map(|f| f.tint.checked_sub(1))
            .fold(0u64, |m, k| m | 1 << k.min(63));
        let forest = Self { input, kinds, dim, scatter, sites, kept };
        let rx = forest.rebake(tints);
        (forest, rx)
    }

    /// chiacraft (lod-ab, 11-28): every atlas baked again, in the background, with `tints` (the
    /// biome colours of the moment); the same atlases in the same order, for `WorldRenderer::
    /// refill_forest`.
    /// chiacraft (far-tree-cover, 12-06): each biome's tree cover for the coarsest far tiles
    /// (`terrain.wgsl` `far_corner`), from the same scatter the finer tiles draw their trees from:
    /// the share of the ground under crowns (each impostor scatter's chance times its sample
    /// crowns' mean area over its cell, the scatters overlapping at random), the crowns' mean top
    /// above the ground, and the leaf block most of them show. Coarse tiles past `FAR_LEVEL` drew
    /// no trees at all, so a forest came in only with the finer tiles (Ronald, 12-06: "trees still
    /// just load in way too late"). As Distant Horizons' coarse columns (a leaf beats air when it
    /// merges four columns into one), a forest is a canopy at its crowns' height there.
    pub(super) fn cover(&self, c: &Content) -> Vec<TreeCover> {
        // chiacraft (far-trees-past-import, 12-10): an imported world's coarse tiles keep no canopy of
        // ours, as when its shapes were none (`Shapes::new`); our trees past its edge are groves only.
        if super::imported(self.dim) {
            return Vec::new();
        }
        // How far a block of height hides the ground behind it, seen from the coarse tiles'
        // distances (1-4 km, from a few to a hundred blocks up: a view under 20 degrees).
        const FAR_VIEW_RUN: f32 = 3.0;
        let leaves = c.components.id("leaves");
        let mut out = vec![TreeCover::default(); c.biomes.len()];
        let mut open = vec![1.0f32; c.biomes.len()];
        let mut open_ground = vec![1.0f32; c.biomes.len()];
        let mut tops = vec![(0.0f32, 0.0f32); c.biomes.len()];
        let mut leaf_votes: Vec<FxHashMap<u32, f32>> = vec![FxHashMap::default(); c.biomes.len()];
        // chiacraft (far-tree-cover #9): the scatter with the most trees standing, per biome.
        let mut main = vec![0.0f32; c.biomes.len()];
        let def = &c.dims[self.dim as usize];
        for rule in &self.scatter {
            let cell = (rule.spacing * rule.spacing) as f32;
            let f = &def.features[rule.feature];
            for (b, biome) in rule.biomes.iter().enumerate() {
                let Some(biome) = biome else { continue };
                let models: Vec<&Model> = biome.trees.iter().flatten().collect();
                if models.is_empty() || biome.chance <= 0.0 {
                    continue;
                }
                // How many of its starts the scatter keeps in this biome, at the sample sites
                // there: its fit, its thinning (a cherry grove's patches, a forest's clearings)
                // and its share (the treeline, the slopes), as `instances` keeps them.
                // Worked out with the shapes, in the background (`Kept`).
                let kept = self
                    .kept
                    .get(rule.feature)
                    .and_then(|k| k.get(b))
                    .copied()
                    .unwrap_or(1.0);
                // What the trees hide of the ground seen from far off, at a low angle (12-07): a
                // tree hides its crown's width times its height over the view's slope, so narrow
                // tall conifers close up a taiga as broad crowns a forest; seen from above (their
                // crowns' area) a taiga was a fifth covered (ftc3) and read bare where the finer
                // tiles drew it dark.
                let silhouette = models
                    .iter()
                    .map(|m| 2.0 * m.canopy_radius as f32 * m.height as f32)
                    .sum::<f32>()
                    / models.len() as f32;
                let starts = biome.chance * kept / cell;
                let share = 1.0 - (-starts * silhouette * FAR_VIEW_RUN).exp();
                log::info!(
                    "far tree cover: {} in {}: chance {:.2}, kept {:.2} at {} sites, silhouette {:.0} over {:.0}, share {:.2}",
                    f.name,
                    c.biomes[b].name,
                    biome.chance,
                    kept,
                    self.sites.iter().filter(|s| s.0 == b as u32).count(),
                    silhouette,
                    cell,
                    share
                );
                open[b] *= 1.0 - share;
                let area = models
                    .iter()
                    .map(|m| std::f32::consts::PI * (m.canopy_radius as f32).powi(2))
                    .sum::<f32>()
                    / models.len() as f32;
                open_ground[b] *= (-starts * area).exp();
                // Heights and leaves weighed by how many trees of the scatter stand (not its
                // share, which saturates: a forest's few cherry groves outvoted its oaks, ftc6).
                let weight = starts * silhouette;
                if weight > main[b] && biome.groves.iter().any(Option::is_some) {
                    main[b] = weight;
                    let o = &mut out[b];
                    o.kept = kept;
                    o.spacing = rule.spacing;
                    o.groves = biome
                        .groves
                        .map(|g| g.map(|m| (m.atlas, m.height, m.radius)));
                }
                for m in &models {
                    let w = weight / models.len() as f32;
                    tops[b].0 += w * m.height as f32;
                    tops[b].1 += w;
                    // The model's leaves: what its top half is mostly made of.
                    if let Some((_, blocks, _)) = self.input.models.get(m.atlas as usize) {
                        for &(_, state) in blocks.iter().filter(|(p, _)| p.y >= m.height / 2) {
                            if leaves.is_some_and(|tag| c.components.has(crate::components::BLOCK, state, tag)) {
                                *leaf_votes[b].entry(state).or_default() += w;
                            }
                        }
                    }
                }
            }
        }
        for (b, cover) in out.iter_mut().enumerate() {
            cover.share = 1.0 - open[b];
            cover.ground = 1.0 - open_ground[b];
            if tops[b].1 > 0.0 {
                cover.top = (tops[b].0 / tops[b].1).round() as i32;
            }
            cover.leaves = leaf_votes[b]
                .iter()
                .max_by(|a, b| a.1.total_cmp(b.1).then(b.0.cmp(a.0)))
                .map(|(&state, _)| state);
            if cover.share > 0.0 {
                log::info!(
                    "far tree cover: {}: share {:.2}, top {}, leaves {}",
                    c.biomes[b].name,
                    cover.share,
                    cover.top,
                    cover.leaves.map_or("none".to_string(), |s| c.state_name(s))
                );
            }
        }
        out
    }

    /// chiacraft (far-tree-cover): whether a tree scatter may stand on `state` (its `fit.ground`),
    /// so the coarse tiles' tree cover leaves bare rock, snow, sand and the like bare.
    pub(super) fn tree_ground(&self, c: &Content, state: u32) -> bool {
        let def = &c.dims[self.dim as usize];
        self.scatter.iter().any(|rule| {
            def.features[rule.feature]
                .fit
                .ground
                .is_none_or(|m| c.matchers.has(m, state))
        })
    }

    /// chiacraft (far-trees-past-import, 12-10): the tint kinds the atlases take (`TintTable::moved`).
    pub(super) fn tint_kinds(&self) -> u64 {
        self.kinds
    }

    pub(super) fn rebake(&self, tints: TintTable) -> crossbeam_channel::Receiver<Atlases> {
        let input = self.input.clone();
        let (tx, rx) = crossbeam_channel::bounded(1);
        crate::background().spawn(move || {
            let _ = tx.send(bake_all(&input, &tints));
        });
        rx
    }

    /// The tile's trees and groves. `tile`: its samples and heights (a CPU-meshed tile); none for a
    /// GPU-made far tile, whose ground is then read from the terrain formula at each site (chiacraft,
    /// far-tree-cover 12-07: one rule at every level, so the groves agree at the handover).
    pub(super) fn instances(
        &self,
        c: &Content,
        key: TileKey,
        tile: Option<(&[u32], &[[i32; super::GRID]; super::GRID])>,
        columns: &Columns,
        sites: Option<&super::ImportSites>,
    ) -> TileForest {
        let mut result = TileForest { instances: Vec::new(), shadow: [[0; super::GRID]; super::GRID], y: (i32::MAX, i32::MIN) };
        // chiacraft (lod-ab fb1): an imported world's land carries its own trees, none of ours.
        // chiacraft (far-trees-past-import, 12-10, `core:far_trees_past_import`): past its edge ours
        // stand, as the cubes' there do: a tree whose site and crown stand on no saved column, in
        // regions whose columns are all in (`ImportSites`); none till the server's list has come.
        if key.level == 0 {
            return result;
        }
        let origin = key.origin();
        let step = 1 << key.level;
        let margin = shadow_margin(step);
        let import = if super::imported(self.dim) {
            if !super::far_trees_past_import() {
                return result;
            }
            let Some(sites) = sites else { return result };
            // Wholly over the import's columns (its tile and the crowns' margin): none of ours.
            let end = origin + IVec2::splat(key.size() - 1);
            if sites.all_imported(origin - IVec2::splat(margin), end + IVec2::splat(margin)) {
                PastImport { inside: 1, ..PastImport::default() }.log(key, tile.is_none());
                return result;
            }
            Some(sites)
        } else {
            None
        };
        let mut tally = PastImport::default();
        let def = &c.dims[self.dim as usize];
        for rule in &self.scatter {
            if !rule.template
                && let Some((words, _)) = tile
                && !words.chunks_exact(WORDS).any(|w| {
                    rule.biomes
                        .get((w[1] & 0xffff) as usize)
                        .is_some_and(Option::is_some)
                })
            {
                continue;
            }
            let f = &def.features[rule.feature];
            let fields = def.fields(rule.seed ^ f.salt);
            // A coarse tile samples at most one grove per terrain cell, even at the horizon.
            // chiacraft (far-tree-cover, 12-07): a GPU-made far tile (no `tile`) one per two cells or
            // more, always groves (a far tile's trees region holds `far_lod::TREES`): its patches,
            // 4 x spacing times a power of two as the finer tiles', are every other one of theirs.
            let groups = if tile.is_none() {
                GROVE
                    << ((2 * step) as u32)
                        .div_ceil((GROVE * rule.spacing) as u32)
                        .max(1)
                        .next_power_of_two()
                        .ilog2()
            } else if step / 2 < rule.spacing {
                1
            } else {
                GROVE << (step / (GROVE * rule.spacing)).max(1).ilog2()
            };
            let stride = groups * rule.spacing;
            let end = origin + IVec2::splat(key.size() - 1);
            // Refine only patches containing saved columns. An edited forest then uses
            // individual sites beside the edits while the rest keeps its ordinary draw cost.
            let mut edited = FxHashSet::default();
            if groups > 1 {
                for (site, _) in columns
                    .iter()
                    .filter(|(_, col)| col.top != 0 || col.removed_scatter.contains(&f.id))
                {
                    let mut n = groups;
                    while n >= GROVE {
                        let width = n * rule.spacing;
                        edited.insert((n, site.x.div_euclid(width), site.y.div_euclid(width)));
                        n /= 2;
                    }
                }
            }
            let mut patches = Vec::new();
            // Include the crowns just across the tile edge. The sampled terrain border
            // supplies their height and biome even if the adjacent mesh isn't ready.
            for z in origin.y.saturating_sub(margin).div_euclid(stride)..=end.y.saturating_add(margin).div_euclid(stride) {
                for x in origin.x.saturating_sub(margin).div_euclid(stride)..=end.x.saturating_add(margin).div_euclid(stride) {
                    patches.push((groups, x, z));
                }
            }
            while let Some((groups, x, z)) = patches.pop() {
                if edited.contains(&(groups, x, z)) {
                    let div = if groups == GROVE { GROVE } else { 2 };
                    for dz in 0..div {
                        for dx in 0..div {
                            patches.push((groups / div, x * div + dx, z * div + dz));
                        }
                    }
                    continue;
                }
                let stride = groups * rule.spacing;
                let h = hash(rule.seed, x as i64, 0, z as i64);
                let (site, foot, random) = if groups == 1 {
                    let ((wx, wz), foot, random, _) = grid_layout(c, f, (x, z), stride, h);
                    (IVec2::new(wx, wz), foot, random)
                } else {
                    // chiacraft (far-tree-cover, 12-07): a grove stands on its patch's corner and is
                    // decided by that corner's world x/z, so the patches of the level above are every
                    // other one of these (`groups` doubles) and keep their grove, variant and thinning:
                    // a grove doesn't come or go when its tile changes level, it grows (ftc10: at the
                    // middle the sites moved with every level, and the horizon's trees swapped).
                    let site = IVec2::new(x * stride, z * stride);
                    (site, IVec3::ZERO, hash(hash(rule.seed, site.x as i64, 0, site.y as i64), 1, 2, 3))
                };
                let local = site - origin;
                if local.min_element() < -margin || local.max_element() >= key.size() + margin {
                    continue;
                }
                if let Some(sites) = import {
                    match sites.site(site) {
                        super::Site::Ours => {}
                        super::Site::Imported => {
                            tally.imported += 1;
                            tally.imported_box = Some(grow(tally.imported_box, site));
                            continue;
                        }
                        super::Site::Pending => {
                            tally.pending += 1;
                            continue;
                        }
                    }
                }
                let cell = local
                    .div_euclid(IVec2::splat(step))
                    .clamp(IVec2::splat(-1), IVec2::splat(super::CELLS));
                let k = sample_offset(cell.x, cell.y);
                // chiacraft (lod-ab, lu28): nor where the saved ground at a tree's own site isn't
                // the formula's: the tree was dug out with it, or the land was never ours (an
                // imported world's, where impostors stood on water and in the sky).
                if columns
                    .get(&site)
                    .is_some_and(|col| col.removed_scatter.contains(&f.id) || groups == 1 && col.top != 0)
                {
                    continue;
                }
                let seed = rule.seed ^ f.salt;
                let (model, base, tree_biome) = if groups == 1 && rule.template {
                    let Some(start) = crate::features::start_at(c, def, self.dim, seed, rule.feature, (x, z)) else { continue };
                    if !start
                        .lod_blocks(Snapshot::new(c, self.dim, seed, f.stage))
                        .iter()
                        .any(|&(_, state)| impostor_block(c, state))
                    {
                        continue;
                    }
                    let mid = start.pos + foot / 2;
                    let Some(col) = def.column(seed, mid.x, mid.z) else { continue };
                    let Some(b) = rule.biomes.get(col.biome as usize).and_then(Option::as_ref) else { continue };
                    let shift = import.map_or(0, |s| s.root_shift(site, col.height));
                    (b.trees[variant(random, rule.template, b.trees.len())], start.pos.y + shift, col.biome as u32)
                } else {
                    let (biome, base, water, ground) = if let Some((words, heights)) = tile {
                        let surface = words[k + 2];
                        if surface >> 16 == 0 && surface != 0 && !f.fit.over_caves {
                            continue;
                        }
                        (words[k + 1] & 0xffff, super::column(heights, cell.x, cell.y) + 1, surface >> 16 != 0, Some(words[k] >> 16))
                    } else {
                        // chiacraft (far-tree-cover, 12-07): the ground block only once the cheap
                        // tests pass, below (ftc17: the columns were all of a tile's 0.5-1 s).
                        let t = std::time::Instant::now();
                        let col = def.column(seed, site.x, site.y);
                        grove_cost(|g| {
                            g.patches += 1;
                            g.columns += 1;
                            g.column_us += t.elapsed().as_micros() as u64;
                        });
                        let Some(col) = col else { continue };
                        let water = def.sea_level().is_some_and(|sea| col.height < sea);
                        (col.biome, col.height + 1, water, None)
                    };
                    let Some(b) = rule.biomes.get(biome as usize).and_then(Option::as_ref) else { continue };
                    if water && !f.fit.over_water || !(f.y[0]..=f.y[1]).contains(&base) {
                        continue;
                    }
                    // chiacraft: thinned where it stands as the near starts are (`Thin::removes`,
                    // `features::grid_start`), so far forests keep their groves and clearings; a
                    // grove is kept or not as its middle's start would be.
                    let t = std::time::Instant::now();
                    let thinned = f
                        .thin
                        .as_ref()
                        .is_some_and(|t| t.removes(c, &fields, site.x, site.y, biome, random))
                        || crate::features::thinned_by_share(f.grade.as_ref(), f.thin_share, &fields, site.x, site.y, base - 1, random);
                    if tile.is_none() {
                        grove_cost(|g| g.thin_us += t.elapsed().as_micros() as u64);
                    }
                    if thinned {
                        continue;
                    }
                    if let Some(m) = f.fit.ground {
                        // chiacraft (far-tree-cover, 12-07): a GPU-made far tile's grove asks its
                        // site's top block alone (`terrain::one_column`, as distant terrain's faces),
                        // not its whole cube column's 256 (ftc17: 0.3 ms a patch, 1500 patches a tile).
                        let ground = ground.unwrap_or_else(|| {
                            let t = std::time::Instant::now();
                            let g = crate::server::terrain::one_column(|| def.surface_block(seed, site.x, site.y));
                            grove_cost(|c| {
                                c.grounds += 1;
                                c.ground_us += t.elapsed().as_micros() as u64;
                            });
                            g
                        });
                        if !c.matchers.has(m, ground) {
                            continue;
                        }
                    }
                    let model = if groups == 1 {
                        if unit(h.rotate_left(17)) >= b.chance as f64 {
                            continue;
                        }
                        b.trees[variant(random, false, b.trees.len())]
                    } else {
                        b.groves[variant(random, false, VARIANTS)]
                    };
                    (model, base - f.fit.buried, biome)
                };
                let Some(model) = model else { continue };
                // At most `MAX_MAGNIFICATION` wide (ftc9: groves 8x wide were plates off the slopes; ftc11: at
                // 2x level 5 drew a quarter of the forest; 4x, seated, draws all of it).
                let magnification = if groups == 1 { 1.0 } else { (groups as f32 / GROVE as f32).min(MAX_MAGNIFICATION) };
                let radius = model.radius as f32 * magnification;
                let offset = model.canopy_center.as_vec2() * magnification;
                let canopy = (model.canopy_radius as f32 * magnification).min(margin as f32 - offset.abs().max_element());
                // chiacraft (far-trees-past-import): nor where its crown reaches over the import's columns
                // (or a region still on its way) a radius out along x and z, as its ground is read below.
                if let Some(sites) = import {
                    let r = radius.ceil() as i32;
                    if [(r, 0), (-r, 0), (0, r), (0, -r)]
                        .into_iter()
                        .any(|(dx, dz)| sites.site(site + IVec2::new(dx, dz)) != super::Site::Ours)
                    {
                        tally.crown_over += 1;
                        continue;
                    }
                }
                // Beyond a Minecraft import we fill unsaved land with our own
                // forest. Isolated 95-block redwoods tower over the imported
                // canopy. Roll off the excess above 20 blocks toward 36, at
                // every detail level. Keep native trees and saved blocks intact.
                let height = if import.is_some() && model.height > 20 {
                    let excess = model.height - 20;
                    20 + (16 * excess + (16 + excess) / 2) / (16 + excess)
                } else {
                    model.height
                };
                if canopy > 0.0
                    && let Some((_, heights)) = tile
                {
                    result.shade(local.as_vec2() + offset, step, canopy, base + height, heights);
                }
                // A far tile's grove stands on the lowest ground a radius out along x and z, so on a
                // slope its downhill side doesn't float (`terrain.wgsl` `far_trees`, ftc9).
                let base = if tile.is_none() && groups > 1 {
                    let r = radius.round() as i32;
                    let t = std::time::Instant::now();
                    let b = [(r, 0), (-r, 0), (0, r), (0, -r)]
                        .into_iter()
                        .filter_map(|(dx, dz)| def.column(seed, site.x + dx, site.y + dz))
                        .fold(base, |b, col| b.min(col.height + 1 - f.fit.buried));
                    grove_cost(|g| {
                        g.columns += 4;
                        g.column_us += t.elapsed().as_micros() as u64;
                    });
                    b
                } else {
                    base
                };
                if local.min_element() < 0 || local.max_element() >= key.size() || result.instances.len() >= super::MAX_QUADS {
                    continue;
                }
                if import.is_some() {
                    tally.ours += 1;
                    tally.ours_box = Some(grow(tally.ours_box, site));
                }
                let p = local / key.scale();
                result.instances.push([
                    p.x as u32 | (p.y as u32) << 16,
                    base as u16 as u32 | (height as u32) << 16,
                    radius.to_bits(),
                    instance_atlas(model.atlas, tree_biome),
                ]);
                result.y.0 = result.y.0.min(base);
                result.y.1 = result.y.1.max(base + height);
            }
        }
        if import.is_some() {
            tally.log(key, tile.is_none());
        }
        result
    }
}

/// chiacraft (far-trees-past-import, 12-10): a far tile's tree sites in an imported world: ours, on the
/// import's columns, with a crown over them, in regions on their way; and where the ours and the
/// import's stood (min, max x/z).
#[derive(Default)]
pub(super) struct PastImport {
    /// The tile lies wholly over the import's columns (none of ours looked for).
    pub(super) inside: u32,
    pub(super) ours: u32,
    pub(super) imported: u32,
    /// Trees whose crown reaches over the import's columns: left out (levels 1+), or (level 0) the
    /// blocks of ours cut there.
    pub(super) crown_over: u32,
    pub(super) pending: u32,
    pub(super) ours_box: Option<(IVec2, IVec2)>,
    pub(super) imported_box: Option<(IVec2, IVec2)>,
}

pub(super) fn grow(b: Option<(IVec2, IVec2)>, p: IVec2) -> (IVec2, IVec2) {
    b.map_or((p, p), |(lo, hi)| (lo.min(p), hi.max(p)))
}

impl PastImport {
    /// A line for a tile at the import's edge (ours and the import's, or ours and a region on its way),
    /// and every 10 s the totals so far: the proof the rule holds is in the numbers (the Manager, 12-10).
    pub(super) fn log(&self, key: TileKey, gpu: bool) {
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
        static SUMS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
        static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
        // chiacraft (far-trees-past-import): every level-0 tile with any of it too (the band past the
        // cubes, where the ghosts stood: the Manager wants it proved from numbers).
        let edge = self.ours > 0 && (self.imported + self.crown_over + self.pending) > 0
            || key.level == 0 && (self.ours + self.imported + self.crown_over + self.pending) > 0;
        for (i, n) in [1, self.ours, self.imported, self.crown_over, self.pending, u32::from(edge), self.inside]
            .into_iter()
            .enumerate()
        {
            SUMS[i].fetch_add(u64::from(n), Relaxed);
        }
        if edge {
            let b = |b: Option<(IVec2, IVec2)>| {
                b.map_or_else(|| "none".to_string(), |(lo, hi)| format!("x {}..{} z {}..{}", lo.x, hi.x, lo.y, hi.y))
            };
            log::info!(
                "far trees past import: tile {key:?} ({}): {} ours at {}; {} on the import's columns at {}; {} {} over them; {} in regions on their way",
                if key.level == 0 {
                    "l0 blocks"
                } else if gpu {
                    "gpu"
                } else {
                    "cpu"
                },
                self.ours,
                b(self.ours_box),
                self.imported,
                b(self.imported_box),
                self.crown_over,
                if key.level == 0 { "blocks cut" } else { "crowns" },
                self.pending
            );
        }
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(10)) {
            *last = Some(std::time::Instant::now());
            let [t, o, i, c, p, e, w] = SUMS.each_ref().map(|v| v.load(Relaxed));
            log::info!(
                "far trees past import so far: {t} tiles ({w} wholly the import's, {e} at the edge): {o} sites ours, {i} on the import's columns, {c} crowns over them, {p} in regions on their way"
            );
        }
    }
}

impl Forest {
    /// chiacraft (far-tree-cover, 12-07): a GPU-made far tile's groves by `instances`' own rule, its
    /// ground from the terrain formula, as `vs_forest_far` reads them (x/z in sixteenths of a step).
    pub(super) fn far_records(&self, c: &Content, key: TileKey, sites: Option<&super::ImportSites>) -> Vec<[u32; 4]> {
        let (scale, step) = (key.scale() as u32, 1u32 << key.level);
        GROVE_COST.with(|g| g.set(GroveCost::default()));
        let mut out = self
            .instances(c, key, None, &Columns::default(), sites)
            .instances;
        for r in &mut out {
            let (x, z) = (r[0] & 0xffff, r[0] >> 16);
            r[0] = (x * scale * 16 / step) | ((z * scale * 16 / step) << 16);
        }
        out
    }
}

/// This thread's last `far_records` tile's cost.
pub(super) fn last_grove_cost() -> GroveCost {
    GROVE_COST.with(|g| g.get())
}

fn variant(random: u64, template: bool, count: usize) -> usize {
    let choice = if template { random >> 40 } else { random };
    (choice % count as u64) as usize
}

impl Forest {
    /// Maximum reach of the crown probes in instances(), including groves.
    pub(super) fn crown_reach(&self) -> i32 {
        self.input.models.iter().map(|(m, _, _)| (m.radius as f32 * MAX_MAGNIFICATION).ceil() as i32).max().unwrap_or(0)
    }
}

impl TileForest {
    pub(super) fn shade(&mut self, local: Vec2, step: i32, radius: f32, top: i32, heights: &[[i32; super::GRID]; super::GRID]) {
        let p = local / step as f32;
        let r = radius / step as f32;
        let extent = (r + 0.35).max(0.75);
        let min = (p - extent).floor().as_ivec2().max(IVec2::splat(-1));
        let max = (p + extent)
            .floor()
            .as_ivec2()
            .min(IVec2::splat(super::CELLS));
        let strength = 8.0 * (r / extent).min(1.0);
        for j in min.y..=max.y {
            for i in min.x..=max.x {
                if super::column(heights, i, j) >= top {
                    continue;
                }
                let dist = (IVec2::new(i, j).as_vec2() + 0.5 - p).length() / extent;
                let light = ((1.0 - dist).clamp(0.0, 1.0) * strength).round() as i32;
                let cell = &mut self.shadow[(i + 1) as usize][(j + 1) as usize];
                *cell = (*cell).max(light);
            }
        }
    }
}

/// chiacraft (terrain-wins, 12-02): a tree record's last word: its atlas in the low 16 bits (a model
/// here, a texture index once uploaded: both under `MAX_TEXTURES`), its biome + 1 in the high 16 for
/// the pack's snow on it (`vs_forest`; 0 unknown: the camera's snow).
pub(crate) fn instance_atlas(atlas: u32, biome: u32) -> u32 {
    debug_assert!(atlas < weft_render::MAX_TEXTURES);
    atlas & 0xffff | biome.saturating_add(1).min(0xffff) << 16
}

/// chiacraft: every model's atlas, its faces tinted by `tints` at its biome (one palette per biome).
fn bake_all(input: &BakeInput, tints: &TintTable) -> Atlases {
    let mut states: FxHashMap<u32, FxHashSet<u32>> = FxHashMap::default();
    for (_, blocks, b) in &input.models {
        states
            .entry(*b)
            .or_default()
            .extend(blocks.iter().map(|&(_, s)| s));
    }
    let palettes: FxHashMap<u32, Colors> = states
        .into_par_iter()
        .map(|(b, states)| {
            let colors = states
                .into_iter()
                .filter_map(|state| {
                    let faces = input.raw.get(&state)?;
                    Some((state, std::array::from_fn(|dir| tinted(&faces[dir], tints.get(faces[dir].tint, b), dir))))
                })
                .collect();
            (b, colors)
        })
        .collect();
    input
        .models
        .par_iter()
        .map(|(model, blocks, b)| bake(*model, blocks, &palettes[b]))
        .collect()
}

/// A face's texels times its tint and its direction's shade, as upstream baked them.
fn tinted(face: &RawFace, tint: u32, dir: usize) -> FacePixels {
    let shade = [0.6, 0.6, 0.5, 1.0, 0.8, 0.8][dir];
    let rgba = face
        .rgba
        .iter()
        .map(|&[r, g, b, a]| {
            let rgb = [r, g, b];
            let rgb: [u8; 3] = std::array::from_fn(|i| {
                let tint = ((tint >> (16 - 8 * i)) & 255) as f32 / 255.0;
                (rgb[i] as f32 * tint * shade) as u8
            });
            [rgb[0], rgb[1], rgb[2], a]
        })
        .collect();
    FacePixels { side: face.side, rgba }
}

/// Raycast the occupied blocks orthographically. Empty pixels between limbs and crowns survive
/// in the atlas. Both the bake and the vertex shader use the normalized object box, so a grove
/// can cover a wider area at lower detail without making the trees taller.
fn bake(model: Model, blocks: &[(IVec3, u32)], colors: &Colors) -> Vec<Vec<u8>> {
    let full_width = model.radius * 2;
    // Sampling above twice the atlas resolution cannot contribute silhouette detail. In
    // particular, empty space between widely spaced trees must not allocate a huge voxel grid.
    let width = full_width.min((2 * FRAME) as i32);
    let height = model.height.min((2 * FRAME) as i32);
    let size = Vec3::new(width as f32, height as f32, width as f32);
    let half = size * 0.5;
    let dims = size.as_ivec3();
    let mut grid = vec![0; width as usize * width as usize * height as usize];
    let index = |p: IVec3| ((p.y * width + p.z) * width + p.x) as usize;
    for &(p, state) in blocks {
        let p = p + IVec3::new(model.radius, 0, model.radius);
        let quantize = |v: i32, actual: i32, target: i32| (v as i64 * target as i64 / actual as i64) as i32;
        grid[index(IVec3::new(quantize(p.x, full_width, width), quantize(p.y, model.height, height), quantize(p.z, full_width, width)))] =
            state;
    }
    let atlas = FRAME * VIEWS;
    let mut pixels = vec![0; (atlas * atlas * 4) as usize];
    for row in 0..ELEVATIONS {
        let pitch = (row as f32 / (ELEVATIONS - 1) as f32 - 0.5) * std::f32::consts::PI;
        for col in 0..VIEWS {
            let yaw = col as f32 * std::f32::consts::TAU / VIEWS as f32;
            let normal = Vec3::new(yaw.sin() * pitch.cos(), pitch.sin(), yaw.cos() * pitch.cos());
            let right = Vec3::new(yaw.cos(), 0.0, -yaw.sin());
            let up = normal.cross(right);
            let ray = -normal * half;
            // Parallel axes must never win a DDA step (including rays on a slab boundary).
            let inv = ray.map(|v| if v.abs() < 1e-6 { 1e20 } else { v.recip() });
            let step = ray.signum().as_ivec3();
            for y in 0..FRAME {
                for x in 0..FRAME {
                    let u = ((x as f32 + 0.5) / FRAME as f32 * 2.0 - 1.0) * EXTENT;
                    let v = (1.0 - (y as f32 + 0.5) / FRAME as f32 * 2.0) * EXTENT;
                    let start = (right * u + up * v + normal * 2.0) * half + half;
                    let a = -start * inv;
                    let b = (size - start) * inv;
                    let near = a.min(b);
                    let t = near.max_element();
                    if t >= a.max(b).min_element() {
                        continue;
                    }
                    let mut axis = if near.x == t {
                        0
                    } else if near.y == t {
                        1
                    } else {
                        2
                    };
                    let mut p = (start + ray * (t + 1e-4))
                        .floor()
                        .as_ivec3()
                        .clamp(IVec3::ZERO, dims - IVec3::ONE);
                    let edge = p.as_vec3() + ray.map(|d| if d > 0.0 { 1.0 } else { 0.0 });
                    let mut next = ((edge - start) * inv).abs();
                    for i in 0..3 {
                        if ray[i].abs() < 1e-6 {
                            next[i] = f32::INFINITY;
                        }
                    }
                    let mut hit = t;
                    let mut rgb = Vec3::ZERO;
                    let mut alpha = 0.0;
                    while p.cmpge(IVec3::ZERO).all() && p.cmplt(dims).all() {
                        let state = grid[index(p)];
                        if state != 0 {
                            let dir = axis * 2 + (step[axis] < 0) as usize;
                            let at = (start + ray * hit) * Vec3::new(full_width as f32, model.height as f32, full_width as f32) / size;
                            let uv = match axis {
                                0 => [at.z, -at.y],
                                1 => [at.x, at.z],
                                _ => [at.x, -at.y],
                            };
                            let face = &colors[&state][dir];
                            let [u, v] = uv.map(|v| ((v.rem_euclid(1.0) * face.side as f32) as usize).min(face.side - 1));
                            let [r, g, b, a] = face.rgba[v * face.side + u];
                            let mut outside = p;
                            outside[axis] -= step[axis];
                            let shade = if outside.cmpge(IVec3::ZERO).all()
                                && outside.cmplt(dims).all()
                                && (1..=3).any(|dy| outside.y + dy < dims.y && grid[index(outside + IVec3::Y * dy)] != 0)
                            {
                                0.78
                            } else {
                                1.0
                            };
                            let cover = (1.0 - alpha) * a as f32 / 255.0;
                            rgb += shade * cover * Vec3::new(r as f32, g as f32, b as f32);
                            alpha += cover;
                            if alpha >= 0.99 {
                                break;
                            }
                        }
                        axis = if next.x < next.y && next.x < next.z {
                            0
                        } else if next.y < next.z {
                            1
                        } else {
                            2
                        };
                        hit = next[axis];
                        p[axis] += step[axis];
                        next[axis] += inv[axis].abs();
                    }
                    if alpha > 0.0 {
                        let pixel = (((row * FRAME + y) * atlas + col * FRAME + x) * 4) as usize;
                        pixels[pixel..pixel + 3].copy_from_slice(&(rgb / alpha).to_array().map(|v| v.round() as u8));
                        pixels[pixel + 3] = (alpha * 255.0).round() as u8;
                    }
                }
            }
        }
    }
    let mut mips = crate::assets::mip_chain(pixels, atlas);
    mips.truncate(FRAME.ilog2() as usize + 1);
    for (level, mip) in mips.iter_mut().enumerate() {
        mip.truncate(((atlas >> level) * ((ELEVATIONS * FRAME) >> level) * 4) as usize);
    }
    keep_coverage(&mut mips, atlas);
    if model.height > 20 {
        keep_trunks(&mut mips, atlas);
    }
    mips
}

/// Area coverage alone can spend every surviving texel on the crown of a tall
/// tree. In the horizontal views preserve vertical runs that reach the ground.
/// Work from the original silhouette so a branch or a gap never grows into a
/// trunk. No change to the full-size view, or to the views looking up or down.
fn keep_trunks(mips: &mut [Vec<u8>], atlas: u32) {
    let (full, smaller) = mips.split_first_mut().unwrap();
    let middle = ELEVATIONS / 2 * FRAME;
    let ground = (FRAME as f32 * 0.5 * (1.0 + EXTENT.recip())).round() as u32;
    let alpha = |x, y| full[(((middle + y) * atlas + x) * 4 + 3) as usize];
    for x in 0..atlas {
        let mut top = ground;
        while top > FRAME / 2 && alpha(x, top - 1) >= 192 {
            top -= 1;
        }
        if ground - top < 3 {
            continue;
        }
        for (i, pixels) in smaller.iter_mut().enumerate() {
            let step = 2u32 << i;
            if FRAME / step < 2 {
                break;
            }
            // Enough opacity to survive filtering between two texels. Weight
            // partial rows by their overlap to stop at the original ground.
            // At 2x2 each texel covers half the billboard. A smaller boost
            // keeps overlapping stems from forming a solid wall on the ridge.
            let gain = if FRAME / step == 2 { 2.0 } else { 2.5 };
            for y in top / step..ground.div_ceil(step) {
                let rows = ground.min((y + 1) * step) - top.max(y * step);
                let floor = (gain * FOREST_CUT * 255.0 * rows as f32 / step as f32).round() as u8;
                let at = (((middle / step + y) * (atlas / step) + x / step) * 4 + 3) as usize;
                pixels[at] = pixels[at].max(floor);
            }
        }
    }
}

/// The alpha test both forest shaders cut the atlas at (`fs_forest`, the engine's and the pack's).
const FOREST_CUT: f32 = 0.32;

/// chiacraft (lod-ab, 11-28): each view's smaller mips with their alpha scaled so as many texels
/// pass `FOREST_CUT` as at full size (Castaño, "Computing Alpha Mipmaps", 2010, as
/// `assets::coverage_mips` does for cutout blocks). Plain averages let a crown's edge and gaps
/// fall under the test level by level, so far crowns shrank to small blobs over open floor where
/// the near trees, and Minecraft's far canopy, read closed (pk5n against pk5nb, vd3b). Each level
/// is measured on its own unscaled average; the scale is the smallest of 12 halvings in 0..16
/// that reaches the full size's coverage.
fn keep_coverage(mips: &mut [Vec<u8>], atlas: u32) {
    let cut = FOREST_CUT * 255.0;
    for row in 0..ELEVATIONS {
        for col in 0..VIEWS {
            let texels = |level: usize| {
                let (w, f) = (atlas >> level, FRAME >> level);
                (row * f..(row + 1) * f).flat_map(move |y| (col * f..(col + 1) * f).map(move |x| ((y * w + x) * 4 + 3) as usize))
            };
            let covered = |px: &[u8], level: usize, scale: f32| {
                let n = texels(level)
                    .filter(|&i| px[i] as f32 * scale > cut)
                    .count();
                n as f32 / ((FRAME >> level) * (FRAME >> level)) as f32
            };
            let want = covered(&mips[0], 0, 1.0);
            if want <= 0.0 {
                continue;
            }
            for (level, px) in mips.iter_mut().enumerate().skip(1) {
                if FRAME >> level == 0 {
                    break;
                }
                let (mut lo, mut hi) = (0.0f32, 16.0f32);
                for _ in 0..12 {
                    let mid = 0.5 * (lo + hi);
                    if covered(px, level, mid) < want {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                for i in texels(level) {
                    px[i] = (px[i] as f32 * hi).round().min(255.0) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn tint_moves_by_channel() {
        let t = |table: Vec<u32>| super::TintTable { table, kinds: 2 };
        // Two biomes of two kinds; the atlases take kind 1 only (bit 0).
        assert_eq!(t(vec![0x10_20_30, 0, 0, 0]).moved(&t(vec![0x10_20_30, 0, 0, 0]), 1), 0);
        assert_eq!(t(vec![0x10_20_30, 0, 0, 0]).moved(&t(vec![0x11_20_30, 0, 0, 0]), 1), 1);
        assert_eq!(t(vec![0, 0, 0x10_20_30, 0]).moved(&t(vec![0, 0, 0x10_20_33, 0]), 1), 3);
        // Kind 2 (a packed snow profile, say) moving does not count unless taken.
        assert_eq!(t(vec![0, 0, 0, 0]).moved(&t(vec![0, 0xff_ff_ff, 0, 0]), 1), 0);
        assert_eq!(t(vec![0, 0, 0, 0]).moved(&t(vec![0, 0xff_ff_ff, 0, 0]), 3), 255);
        assert_eq!(t(vec![0, 0, 0, 0]).moved(&t(vec![0, 0, 0, 0, 0, 0]), 1), u32::MAX);
    }

    use super::*;

    /// chiacraft (far-tree-cover #9): the coarse tiles' tree layer magnifies a grove model as these
    /// make it (`GROVE` cells a side) and reads the biome table as `lod::far_description` writes it
    /// (cover, leaves, ceiling, the main scatter, then a word per grove variant).
    #[test]
    fn far_trees_match_the_groves() {
        let terrain = include_str!("../../../assets/shaders/terrain.wgsl");
        assert!(terrain.contains(&format!("const FAR_TREE_GROVE: f32 = {GROVE}.0;")));
        assert!(terrain.contains(&format!("const FAR_BIOME_WORDS: u32 = {}u;", 6 + VARIANTS)));
        assert!(terrain.contains("word = u32(desc[row + 4u + ((h >> 8u) + v) % 4u]);"));
        assert_eq!(VARIANTS, 4);
    }

    /// chiacraft (terrain-wins): a tree record keeps its atlas and its biome apart, and the shaders
    /// read them so (`vs_forest`).
    #[test]
    fn instance_atlas_keeps_atlas_and_biome() {
        let w = instance_atlas(0xfffe, 30);
        assert_eq!((w & 0xffff, w >> 16), (0xfffe, 31));
        assert_eq!(instance_atlas(7, u32::MAX) >> 16, 0xffff);
        let engine = include_str!("../../../assets/shaders/world.wgsl");
        assert!(engine.contains("out.layer = records[f + 3u] & 0xffffu;"));
        let pack = include_str!("../../../../../mods/base/shaderpack/world.wgsl");
        assert_eq!(
            pack.matches("out.layer = records[f + 3u] & 0xffffu;")
                .count(),
            2
        );
        assert_eq!(
            pack.matches("out.slot = (records[f + 3u] >> 16u) << 16u;")
                .count(),
            2
        );
    }

    #[test]
    fn atlas_keeps_directional_silhouettes_and_transparent_faces() {
        let model = Model { radius: 4, height: 5, atlas: 0, canopy_center: IVec2::ZERO, canopy_radius: 4 };
        let fence: Vec<_> = (-4..4)
            .flat_map(|x| (0..5).map(move |y| (IVec3::new(x, y, 0), 1)))
            .collect();
        let mut colors = Colors::default();
        let pixels = |alpha| std::array::from_fn(|_| FacePixels { side: 4, rgba: Box::new([[180, 100, 50, alpha]; 16]) });
        colors.insert(1, pixels(255));
        let mips = bake(model, &fence, &colors);
        let solid = |view: u32| {
            (0..FRAME)
                .flat_map(|y| (0..FRAME).map(move |x| (((ELEVATIONS / 2) * FRAME + y) * FRAME * VIEWS + view * FRAME + x) as usize))
                .filter(|&i| mips[0][i * 4 + 3] != 0)
                .count()
        };
        assert!(solid(0) > 4 * solid(VIEWS / 4));
        assert!(solid(VIEWS / 4) > 0);
        for (level, data) in mips.iter().enumerate() {
            assert_eq!(data.len(), (VIEWS * ELEVATIONS * (FRAME >> level).pow(2) * 4) as usize);
        }
        colors.insert(1, pixels(0));
        assert!(
            bake(model, &fence, &colors)[0]
                .chunks_exact(4)
                .all(|p| p[3] == 0)
        );
    }
}
