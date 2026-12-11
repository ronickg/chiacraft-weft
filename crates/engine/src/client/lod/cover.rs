//! Low vegetation contributes to the surface color without more geometry.
use std::hash::{DefaultHasher, Hash};

use glam::{IVec2, Vec3};
use rustc_hash::FxHashMap;
use weft_abi::{Callback, ModId, RenderLayer, SurfaceCoverArgs, SurfaceCoverSample};

use super::{CELLS, Columns, GRID, TileKey, corner_y, sample_offset};
use crate::client::textures::GameTextures;
use crate::client::{looks, mesher};
use crate::content::Content;
use crate::gpu_layout::lod_color_gain;

pub(super) type Colors = [[Option<Cell>; GRID]; GRID];
/// chiacraft (far-tree-cover, 12-09): a far cell's sampled plants (`Cover::colors`), each its state
/// (0 none) and its block's x and z offset in the cell.
pub(super) type PlantSamples = [(u32, u8, u8); 4];

#[derive(Clone, Copy)]
pub(super) struct Cell {
    pub texture: u32,
    pub gain: u16,
    pub height: f32,
    pub pattern: u16,
    /// chiacraft (forest-floor, 12-07): a floor cell's (`colors`' `floor`) share of the ground
    /// under floor patches, `gain` then the floor's colour over the ground texture's; 0 otherwise.
    pub share: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Appearance {
    pub gain: u16,
    pub pattern: Option<u16>,
    /// chiacraft (forest-floor, 12-07): a top face's floor share in `lod_face::FLOOR_LEVELS`
    /// steps (`gpu_layout::lod_set_floor`), `gain` the floor's; 0: `gain` replaces the tint.
    pub floor: u8,
}

#[derive(Clone, Copy)]
struct Material {
    texture: u32,
    rgb: Vec3,
    opacity: f32,
    tint: u8,
    height: f32,
}

impl Material {
    fn color(self, c: &Content, biome: u16) -> Vec3 {
        let tint = c.kind_color(self.tint, Some(biome));
        self.rgb * Vec3::from_array([16, 8, 0].map(|s| ((tint >> s) & 255) as f32 / 255.0))
    }
}

/// chiacraft (cover-batch, 12-10): `core:cover_texels_batch`, on unless set off: the far cover's
/// texels for textures not yet uploaded decoded at once in parallel (`impostor_prefetch`), and the
/// distant terrain made after the join's texture preload (`client::lod`). 0: as before.
pub(super) fn texels_batch() -> bool {
    crate::config::try_by_name("core:cover_texels_batch").is_none_or(|id| crate::config::get(id) != 0.0)
}

pub(super) struct Cover {
    hooks: Vec<(ModId, Callback)>,
    ground: FxHashMap<u32, Material>,
    plants: Vec<Option<Material>>,
    /// chiacraft (forest-floor, 12-07): each solid state's top face, for a floor block a hook
    /// lays over the ground (`SurfaceCoverSample::floor`).
    floors: Vec<Option<Material>>,
    /// chiacraft (forest-floor, 12-07): each biome's share of ground under crowns (the far
    /// forest's tree cover, `set_crowns`), for the hooks' samples (`SurfaceCoverSample::crowns`).
    crowns: Vec<f32>,
}

impl Cover {
    /// chiacraft (far-cover): plant `state`'s colour in `biome` as far tufts draw it, its
    /// texture's mean in its tint.
    pub(super) fn plant_color(&self, c: &Content, state: u32, biome: u16) -> Option<Vec3> {
        self.plants
            .get(state as usize)
            .copied()
            .flatten()
            .map(|m| m.color(c, biome))
    }

    pub(super) fn new(
        c: &Content,
        dim: u32,
        faces: &[[(u32, u32); 6]],
        textures: &GameTextures,
        signature: &mut DefaultHasher,
    ) -> Option<Self> {
        let def = &c.dims[dim as usize];
        let hooks: Vec<_> = def
            .features
            .iter()
            .filter_map(|f| f.surface_cover)
            .collect();
        if hooks.is_empty() {
            return None;
        }
        let terrain = def.terrain.as_ref()?;
        for biome in &c.biomes {
            biome.tints.hash(signature);
        }
        // chiacraft (cover-batch, 12-10): the faces each part needs, picked before any texel is read.
        let ground_states: Vec<u32> = std::iter::once(terrain.stone)
            .chain(
                terrain
                    .rules
                    .iter()
                    .flat_map(|r| [r.top, r.deep_top.map(|v| v.0)].into_iter().flatten()),
            )
            .collect();
        let floor_faces: Vec<Option<(u32, u32)>> = c
            .states
            .iter()
            .enumerate()
            .map(|(id, state)| (id != 0 && state.solid() && state.layer == RenderLayer::Opaque).then(|| faces[id][3]))
            .collect();
        let looks = looks::current();
        let projection = c.components.id(weft_abi::comp::feature::SURFACE_PROJECTION);
        let plant_faces: Vec<Option<(f32, (u32, u32))>> = c
            .states
            .iter()
            .enumerate()
            .map(|(id, state)| {
                let opted_in = projection.is_some_and(|tag| c.components.has(crate::components::BLOCK, id as u32, tag));
                if !opted_in && (state.layer != RenderLayer::Cutout || state.solid()) {
                    return None;
                }
                // For a tall plant use the canopy, whose texture can differ from its stem.
                let model = looks.drawn(id as u32, state);
                let (height, tex, dir) = model
                    .boxes
                    .iter()
                    .flat_map(|b| {
                        (0..6).filter_map(move |dir| {
                            mesher::box_face(b, dir)?;
                            Some((b.max[1], b.textures[dir], dir))
                        })
                    })
                    .max_by(|a, b| a.0.total_cmp(&b.0))?;
                let first = mesher::face_layers(c, state, tex & crate::gpu_layout::face::TEX_MASK, dir)[0];
                Some((height, (first.tex, first.tint as u32)))
            })
            .collect();
        // chiacraft (cover-batch, `core:cover_texels_batch`): every texture not yet uploaded decoded
        // at once in parallel, only its small mips kept, so the reads below all hit them.
        let t0 = std::time::Instant::now();
        let (hits0, misses0) = crate::client::textures::impostor_counts();
        let faults0 = crate::diag::page_faults();
        let commit0 = crate::diag::commit_now();
        let prefetched = if texels_batch() {
            textures.impostor_prefetch(
                ground_states
                    .iter()
                    .map(|&st| faces[st as usize][3].0)
                    .chain(floor_faces.iter().flatten().map(|f| f.0))
                    .chain(plant_faces.iter().flatten().map(|p| p.1.0)),
            )
        } else {
            0
        };
        let t_prefetch = t0.elapsed();
        let mut cache = FxHashMap::default();
        let mut material = |(tex, tint)| {
            let (rgb, opacity) = *cache.entry(tex).or_insert_with(|| {
                let pixels = textures.impostor_texels(tex, 4);
                pixels.hash(signature);
                let mut rgb = Vec3::ZERO;
                let mut alpha = 0.0;
                for [r, g, b, a] in pixels {
                    rgb += Vec3::new(r as f32, g as f32, b as f32) * a as f32;
                    alpha += a as f32;
                }
                (rgb / (255.0 * alpha.max(1.0)), alpha / (16.0 * 255.0))
            });
            Material { texture: tex, rgb, opacity, tint: tint as u8, height: 0.0 }
        };
        let mut ground = FxHashMap::default();
        for state in ground_states {
            ground
                .entry(state)
                .or_insert_with(|| material(faces[state as usize][3]));
        }
        let floors = floor_faces
            .into_iter()
            .map(|f| f.map(&mut material))
            .collect();
        let plants = plant_faces
            .into_iter()
            .map(|p| p.map(|(height, face)| Material { height: height.clamp(0.0, 3.0), ..material(face) }))
            .collect();
        let (hits, misses) = crate::client::textures::impostor_counts();
        log::info!(
            target: "load",
            "far cover: {:.0} ms ({:.0} ms prefetching {prefetched} textures, core:cover_texels_batch {}); texel reads {} from kept mips, {} decoded whole; page faults {}; committed {} MB (+{} MB, peak {} MB); free RAM {} MB",
            t0.elapsed().as_secs_f64() * 1e3,
            t_prefetch.as_secs_f64() * 1e3,
            texels_batch() as u8,
            hits - hits0,
            misses - misses0,
            crate::diag::page_faults().saturating_sub(faults0),
            crate::diag::commit_now() >> 20,
            crate::diag::commit_now().saturating_sub(commit0) >> 20,
            crate::diag::commit_peak() >> 20,
            crate::diag::free_ram() >> 20,
        );
        Some(Self { hooks, ground, plants, floors, crowns: Vec::new() })
    }

    /// chiacraft (far-tree-cover, 12-09, `core:far_plant_tint`): `samples`' plants as floor: their
    /// colour times the share of the ground they cover (a crossed plant's, as the tint below), scaled
    /// by the setting; zero with it at 0, the default.
    fn plant_floor<'a>(&self, c: &Content, samples: impl Iterator<Item = &'a SurfaceCoverSample>) -> (Vec3, f32) {
        let strength = crate::config::try_by_name("core:far_plant_tint")
            .map_or(0.0, crate::config::get)
            .clamp(0.0, 1.0) as f32;
        let (mut rgb, mut share) = (Vec3::ZERO, 0.0);
        if strength <= 0.0 {
            return (rgb, share);
        }
        for sample in samples {
            if let Some(plant) = self.plants.get(sample.plant as usize).copied().flatten() {
                let w = (plant.opacity * 1.6).min(0.8) * strength;
                rgb += plant.color(c, sample.biome as u16) * w;
                share += w;
            }
        }
        (rgb, share)
    }

    /// chiacraft (forest-floor, 12-07): each biome's tree cover (`forest::Forest::cover`'s share).
    pub(super) fn set_crowns(&mut self, crowns: Vec<f32>) {
        self.crowns = crowns;
    }

    /// chiacraft (far-cover, 12-04): with `states` (a level-0 tile, one sample a cell) also each
    /// cell's plant state, so the tile's far plants are read without generating its cubes.
    /// (far-tree-cover, 12-09) Coarser cells give each of their samples' plants (up to four) and its
    /// block's offset in the cell; the slots past a cell's samples stay none.
    /// chiacraft (forest-floor, 12-07): each biome's floor for the GPU-made tiles (`far_description`):
    /// the hooks asked over a grid of columns on the biome's top ground, the mean colour of the
    /// floor they lay (its tint in the biome) and the share of the ground it covers. None where
    /// none is laid.
    pub(super) fn biome_floors(&self, c: &Content, dim: u32) -> Vec<Option<(Vec3, f32)>> {
        const SIDE: i32 = 64;
        const STEP: i32 = 13;
        let Some(terrain) = c.dims[dim as usize].terrain.as_ref() else { return Vec::new() };
        (0..c.biomes.len() as u32)
            .map(|b| {
                let top = terrain
                    .rules
                    .iter()
                    .filter(|r| r.biome == b)
                    .find_map(|r| r.top)?;
                let mut samples: Vec<SurfaceCoverSample> = (0..SIDE * SIDE)
                    .map(|k| SurfaceCoverSample {
                        surface: [(k % SIDE) * STEP, 4096, (k / SIDE) * STEP].into(),
                        biome: b,
                        ground: top,
                        plant: 0,
                        span: 1,
                        floor: 0,
                        floor_share: 0.0,
                        crowns: self.crowns.get(b as usize).copied().unwrap_or(0.0),
                    })
                    .collect();
                let mut args = SurfaceCoverArgs { seed: 0x5EED, samples: samples.as_mut_ptr(), len: samples.len() };
                for &(owner, cb) in &self.hooks {
                    crate::host::invoke(owner, cb, &mut args);
                }
                let (mut rgb, mut share) = (Vec3::ZERO, 0.0);
                for sample in &samples {
                    if let Some(f) = self.floors.get(sample.floor as usize).copied().flatten() {
                        let w = sample.floor_share.clamp(0.0, 1.0);
                        rgb += f.color(c, b as u16) * w;
                        share += w;
                    }
                }
                // chiacraft (far-tree-cover, 12-09): and its plants, as `colors`' floor does.
                let (prgb, pshare) = self.plant_floor(c, samples.iter());
                rgb += prgb;
                share += pshare;
                let mean = share / samples.len() as f32;
                if share > 0.0 {
                    log::info!(
                        "far forest floor: {}: share {mean:.3} of its ground (crowns {:.2})",
                        c.biomes[b as usize].name,
                        self.crowns.get(b as usize).copied().unwrap_or(0.0)
                    );
                }
                (share > 0.0).then(|| (rgb / share, mean))
            })
            .collect()
    }

    /// chiacraft (forest-floor, 12-07): `floor`: the cells are their floor's instead (the patches a
    /// decoration lays over the ground, `SurfaceCoverSample::floor`): its colour's gain over the
    /// ground texture and the share of the cell it covers (`Cell::share`), only cells with floor
    /// having one, for the tile's top faces (`lod_face::FLOOR`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn colors(
        &self,
        c: &Content,
        seed: u64,
        key: TileKey,
        words: &[u32],
        columns: &Columns,
        mut states: Option<&mut [[PlantSamples; GRID]; GRID]>,
        floor: bool,
    ) -> Colors {
        let mut colors = [[None; GRID]; GRID];
        let s = 1 << key.level;
        let side = s.min(2);
        let n = (side * side) as usize;
        let origin = key.origin();
        let mut samples = Vec::new();
        let mut own = Vec::new();
        let mut cells = Vec::new();
        for j in -1..=CELLS {
            for i in -1..=CELLS {
                let k = sample_offset(i, j);
                let state = words[k] >> 16;
                let Some(&ground) = self.ground.get(&state) else { continue };
                let p = origin + IVec2::new(i * s, j * s);
                if words[k + 2] != 0 {
                    continue;
                }
                let y = corner_y(words, i, j);
                let biome = words[k + 1] as u16;
                cells.push((i, j, ground, ground.color(c, biome)));
                let stride = s / side;
                for dz in 0..side {
                    for dx in 0..side {
                        let x = p.x + dx * stride;
                        let z = p.y + dz * stride;
                        let h = weft_noise::hash(seed, x as i64, 0, z as i64);
                        let bx = x + (h as i32 & (stride - 1));
                        let bz = z + ((h >> 32) as i32 & (stride - 1));
                        let saved = columns.get(&IVec2::new(bx, bz));
                        // An imported world's saved ground has its own floor (forest-floor).
                        own.push(saved.is_none_or(|col| col.top == 0));
                        let (y, ground) = saved
                            .filter(|col| col.top != 0)
                            .map_or((y, state), |col| (col.y, col.top));
                        let plant_y = y + 1;
                        let occupied = saved.is_some_and(|col| {
                            col.spans
                                .iter()
                                .any(|span| span.bottom <= plant_y && plant_y <= span.top)
                        });
                        // chiacraft (farwater-beds, 12-06): no cover on a bed under water of its own.
                        let wet = saved.is_some_and(|col| col.has_water());
                        let ground = if occupied || wet { 0 } else { ground };
                        samples.push(SurfaceCoverSample {
                            surface: [bx, y, bz].into(),
                            biome: biome as u32,
                            ground,
                            plant: 0,
                            span: stride as u32,
                            floor: 0,
                            floor_share: 0.0,
                            crowns: self.crowns.get(biome as usize).copied().unwrap_or(0.0),
                        });
                    }
                }
            }
        }
        if samples.is_empty() {
            return colors;
        }
        let mut args = SurfaceCoverArgs { seed, samples: samples.as_mut_ptr(), len: samples.len() };
        for &(owner, cb) in &self.hooks {
            crate::host::invoke(owner, cb, &mut args);
        }
        for (((i, j, material, ground), samples), own) in cells
            .into_iter()
            .zip(samples.chunks_exact(n))
            .zip(own.chunks_exact(n))
        {
            if let Some(states) = states.as_deref_mut() {
                // chiacraft (far-tree-cover, 12-09): every sample's plant, at its block in the cell
                // (`far_plant_samples`), the first as before.
                let corner = origin + IVec2::new(i * s, j * s);
                let cell = &mut states[(i + 1) as usize][(j + 1) as usize];
                for (slot, sample) in cell.iter_mut().zip(samples) {
                    *slot = (sample.plant, (sample.surface.x - corner.x) as u8, (sample.surface.z - corner.y) as u8);
                }
            }
            if floor {
                // The floor's own colour (untinted by the ground's biome: the shader tints the
                // ground from the live table and mixes this in by the share after, the seasons
                // kept) and the share of the cell it covers.
                let (mut rgb, mut share) = (Vec3::ZERO, 0.0);
                for (sample, &own) in samples.iter().zip(own) {
                    let Some(f) = self
                        .floors
                        .get(sample.floor as usize)
                        .copied()
                        .flatten()
                        .filter(|_| own)
                    else {
                        continue;
                    };
                    let w = sample.floor_share.clamp(0.0, 1.0);
                    rgb += f.color(c, sample.biome as u16) * w;
                    share += w;
                }
                // chiacraft (far-tree-cover, 12-09, `core:far_plant_tint`): the samples' plants on the
                // ground beside the floor, as much as they cover it, so cover past the tufts' levels
                // reads as grass and scrub darkening the ground, not bare (ftc47: records past level 2
                // are under a pixel tall).
                let (prgb, pshare) = self.plant_floor(
                    c,
                    samples
                        .iter()
                        .zip(own)
                        .filter(|&(_, &own)| own)
                        .map(|(s, _)| s),
                );
                rgb += prgb;
                share += pshare;
                if share > 0.0 {
                    let gain = rgb / share / material.rgb.max(Vec3::splat(1.0 / 255.0));
                    colors[(i + 1) as usize][(j + 1) as usize] = Some(Cell {
                        texture: material.texture,
                        gain: lod_color_gain(gain.to_array()),
                        height: 0.0,
                        pattern: 0,
                        share: share / n as f32,
                    });
                }
                continue;
            }
            let mut delta = Vec3::ZERO;
            let mut height = 0.0;
            let mut pattern = 0;
            let mut thickest = 0.0;
            for sample in samples {
                if let Some(plant) = self.plants.get(sample.plant as usize).copied().flatten() {
                    // A crossed plant shows more than one face from an oblique view.
                    let cover = (plant.opacity * 1.6).min(0.8);
                    delta += (plant.color(c, sample.biome as u16) - ground) * cover;
                    let reach = plant.height * cover;
                    height += reach;
                    if reach > thickest {
                        thickest = reach;
                        pattern = plant.texture as u16;
                    }
                }
            }
            if height > 0.0 {
                // Apply color relative to the original texture so its full contrast survives.
                let color = ground + delta / n as f32;
                let gain = color / material.rgb.max(Vec3::splat(1.0 / 255.0));
                colors[(i + 1) as usize][(j + 1) as usize] = Some(Cell {
                    texture: material.texture,
                    gain: lod_color_gain(gain.to_array()),
                    height: height * 2.0 / n as f32,
                    pattern,
                    share: 0.0,
                });
            }
        }
        colors
    }
}
