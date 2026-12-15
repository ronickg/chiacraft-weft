//! Block geometry in a one-block terrain tile, outside the loaded cubes.
use std::sync::Arc;

use glam::{IVec2, IVec3, Vec2};
use rustc_hash::{FxHashMap, FxHashSet};
use weft_abi::RenderLayer;

use super::{CELLS, Columns, GRID, TileKey, forest, quad};
use crate::client::{looks, mesher};
use crate::features::{grid_layout, start_at};
use crate::generation::Snapshot;
use crate::gpu_layout::{face, lod_color_gain, lod_face, lod_plant_box, lod_set_gain};
use crate::server::lod_tops::{LodColumn, Span, impostor_block};

pub(super) struct Structures {
    pub(super) columns: Columns,
    pub(super) outside: FxHashMap<IVec2, (u32, Vec<Span>)>,
}

pub(super) struct Detail<'a> {
    snapshot: Snapshot<'a>,
    cubes: FxHashMap<IVec3, Arc<Vec<u32>>>,
    /// chiacraft (finish pool S5b): whether no later feature touches a cube (`Snapshot::spares_trees`).
    spared: FxHashMap<IVec3, bool>,
}

impl<'a> Detail<'a> {
    pub(super) fn new(snapshot: Snapshot<'a>) -> Self {
        Self { snapshot, cubes: FxHashMap::default(), spared: FxHashMap::default() }
    }

    /// `plant`: asked by `plant` (else by `structures`), for the counters (finish pool D0).
    fn block(&mut self, p: IVec3, plant: bool) -> u32 {
        let side = IVec3::splat(16);
        let cube = p.div_euclid(side);
        let def = self.snapshot.def();
        if !(def.min_cube_y..=def.max_cube_y).contains(&cube.y) {
            return 0;
        }
        let snapshot = self.snapshot;
        let i = crate::world::local_index(p.rem_euclid(side));
        if let Some(v) = self.cubes.get(&cube) {
            return v[i];
        }
        // chiacraft (finish pool S5b, `core:tree_point`): a tree's block as a point where no
        // feature after the trees may write into its cube.
        if !plant
            && crate::generation::tree_point_on()
            && *self
                .spared
                .entry(cube)
                .or_insert_with(|| snapshot.spares_trees(cube))
            && let Some(s) = snapshot.tree_point(p)
        {
            return s;
        }
        self.cubes.entry(cube).or_insert_with(|| {
            let t = std::time::Instant::now();
            let (v, made) = snapshot.cube_made(cube);
            crate::generation::detail_cube(snapshot.dim, cube, plant, made, t.elapsed().as_nanos() as u64);
            v
        })[i]
    }

    pub(super) fn structures(
        &mut self,
        key: TileKey,
        saved: &Columns,
        heights: &[[i32; GRID]; GRID],
        grove: &mut forest::TileForest,
        sites: Option<&super::ImportSites>,
    ) -> Structures {
        let snap = self.snapshot;
        let def = snap.def();
        let origin = key.origin();
        let end = origin + IVec2::splat(CELLS - 1);
        let margin = forest::shadow_margin(1);
        let mut generated = FxHashMap::<IVec2, Vec<Span>>::default();
        // chiacraft (far-trees-past-import): roots ours, on the import's columns, in regions on their way;
        // blocks of ours cut over the import's columns (`forest::PastImport`).
        let mut tally = forest::PastImport::default();
        for (fi, feature) in def.features.iter().enumerate() {
            let Some((spacing, _)) = feature.impostor_grid() else { continue };
            let s = IVec2::splat(spacing);
            let split = feature.reach[0] >= lod_face::DETAIL_PAD as i32;
            let search = if split { feature.reach[0].max(margin) } else { margin };
            let lo = (origin - search).div_euclid(s);
            let hi = (end + search).div_euclid(s);
            for z in lo.y..=hi.y {
                for x in lo.x..=hi.x {
                    let hash = weft_noise::hash(snap.seed ^ feature.salt, x as i64, 0, z as i64);
                    let ((wx, wz), ..) = grid_layout(snap.c, feature, (x, z), spacing, hash);
                    let root = IVec2::new(wx, wz);
                    // chiacraft (lod-ab, lu28): nor where the saved ground at its root isn't the
                    // formula's (dug out, or an imported world's land: `forest::instances`).
                    if saved
                        .get(&root)
                        .is_some_and(|col| col.removed_scatter.contains(&feature.id) || col.top != 0)
                    {
                        continue;
                    }
                    // chiacraft (far-trees-past-import, 12-10): in an imported world, only past its edge
                    // (`super::ImportSites`): a root on the import's columns or in a region on its way, none.
                    if let Some(s) = sites {
                        match s.site(root) {
                            super::Site::Ours => {}
                            super::Site::Imported => {
                                if root.cmpge(origin).all() && root.cmple(end).all() {
                                    tally.imported += 1;
                                    tally.imported_box = Some(forest::grow(tally.imported_box, root));
                                }
                                continue;
                            }
                            super::Site::Pending => {
                                tally.pending += 1;
                                continue;
                            }
                        }
                    }
                    let Some(start) = start_at(snap.c, def, snap.dim, snap.seed, fi, (x, z)) else { continue };
                    let own = root.cmpge(origin).all() && root.cmple(end).all();
                    if sites.is_some() && own {
                        tally.ours += 1;
                        tally.ours_box = Some(forest::grow(tally.ours_box, root));
                    }
                    let shift = sites.map_or(0, |s| s.root_shift(root, start.pos.y - 1));
                    let top = start.hi.y + 1;
                    let middle = start.pos.y + (top - start.pos.y).max(0) / 2;
                    let mut canopy = FxHashSet::default();
                    for &(p, state) in start.lod_blocks(Snapshot { before: feature.stage, ..snap }) {
                        if !impostor_block(snap.c, state) {
                            continue;
                        }
                        let at = IVec2::new(p.x, p.z);
                        if p.y >= middle {
                            canopy.insert(at);
                        }
                        let here = if split { at.cmpge(origin).all() && at.cmple(end).all() } else { own };
                        let local = at - origin;
                        if here && sites.is_some_and(|s| s.site(at) != super::Site::Ours) {
                            tally.crown_over += 1;
                        }
                        if here
                            && local.min_element() >= -(lod_face::DETAIL_PAD as i32)
                            && local.max_element() <= (lod_face::POS_MASK - lod_face::DETAIL_PAD) as i32
                            && self.block(p, false) == state
                            // chiacraft (far-trees-past-import): its blocks over the import's columns stay
                            // the import's, as the cubes keep a saved cube's blocks.
                            && sites.is_none_or(|s| s.site(at) == super::Site::Ours)
                            && !saved.get(&at).is_some_and(|col| {
                                col.top != 0 && p.y <= col.y || col.spans.iter().any(|s| s.bottom <= p.y && p.y <= s.top)
                            })
                        {
                            generated
                                .entry(at)
                                .or_default()
                                .push(Span { bottom: p.y + shift, top: p.y + shift, block: state, light: 0 });
                        }
                    }
                    if !canopy.is_empty() {
                        let area = canopy.len() as f32;
                        let center = canopy
                            .iter()
                            .map(|&p| (p - origin).as_vec2() + 0.5)
                            .sum::<Vec2>()
                            / area;
                        let radius = (area / std::f32::consts::PI).sqrt().min(margin as f32);
                        grove.shade(center, 1, radius, top + shift, heights);
                    }
                }
            }
        }
        if sites.is_some() {
            tally.log(key, false);
        }
        let mut columns = saved.clone();
        let mut outside = FxHashMap::default();
        for (p, mut spans) in generated {
            if p.cmplt(origin).any() || p.cmpgt(end).any() {
                let biome = def.column(snap.seed, p.x, p.y).map_or(0, |c| c.biome);
                outside.insert(p, (biome, spans.clone()));
            }
            let column = columns.entry(p).or_insert_with(|| {
                Arc::new(LodColumn {
                    x: p.x,
                    z: p.y,
                    y: 0,
                    top: 0,
                    under: 0,
                    light: 0,
                    spans: Vec::new(),
                    removed_scatter: Vec::new(),
                    plant: 0,
                    // chiacraft (farwater-beds, 12-06): no water of its own.
                    water: 0,
                    water_y: 0,
                })
            });
            let column = Arc::make_mut(column);
            spans.append(&mut column.spans);
            spans.sort_unstable_by_key(|s| (s.bottom, s.block));
            spans.dedup();
            spans.dedup_by(|s, prev| {
                if s.bottom == prev.top + 1 && s.block == prev.block && s.light == prev.light {
                    prev.top = s.top;
                    true
                } else {
                    false
                }
            });
            column.spans = spans;
        }
        Structures { columns, outside }
    }

    /// The block over the ground at `p`, from its generated cube (a far plant where no cover hook says).
    pub(super) fn plant_at(&mut self, p: IVec3) -> u32 {
        self.block(p, true)
    }
}

/// chiacraft (far-cover, 12-04): a far cell's plant `state` (if it is one: cutout, not solid) as
/// a west record for the pack's tuft and, at block resolution, an east record for the
/// other diagonal of a crossed model. The plain renderer draws both planes. Returns the
/// plant's top (`y` for none).
#[allow(clippy::too_many_arguments)]
pub(super) fn plant_record(
    c: &crate::content::Content,
    cell: IVec2,
    cell_width: i32,
    y: i32,
    state: u32,
    biome: u32,
    light: u32,
    color: Option<glam::Vec3>,
    (xs, zs): ([u32; 2], [u32; 2]),
    out: &mut Vec<[u32; 4]>,
) -> i32 {
    let info = &c.states[state as usize];
    if state == 0 || info.layer != RenderLayer::Cutout || info.solid() {
        return y;
    }
    let model = looks::current();
    let drawn = model.drawn(state, info);
    let Some(bx) = drawn.boxes.iter().find(|b| b.flat).or(drawn.boxes.first()) else {
        return y;
    };
    let Some(dir) = [0usize, 4, 1, 5, 2, 3]
        .into_iter()
        .find(|&d| mesher::box_face(bx, d).is_some())
    else {
        return y;
    };
    let pic = mesher::face_layers(c, info, bx.textures[dir] & face::TEX_MASK, dir)[0];
    let rgb = c.kind_color(pic.tint, Some(biome as u16));
    // Match the ground's packed coordinates. The vertex shader applies
    // the remaining tile scale. Store the width in the unused AO byte
    // so the fractional endpoints span this cell, even above level zero.
    let origin = cell * cell_width;
    let mut q = quad(0, origin.x, y, origin.y, (1, 1, 1), pic.tex, 0, biome, cell_width as u32, light, 1);
    // The model's height in sixteenths (the pack stands an upright tuft this tall: `vs_lod`).
    let top = drawn.boxes.iter().map(|b| b.max[1]).fold(0.0f32, f32::max);
    // ModelBox coordinates are in blocks. Keep the height of tall models
    // instead of interpreting 2 blocks as 2 sixteenths.
    let top = (top * 16.0).round().clamp(4.0, 31.0) as u32;
    // (far-tree-cover, 12-09) Its x and z edges: the whole cell, or a coarse cell's sample's share of it
    // around the sample's block (`far_plant_samples`), where its plane or tuft stands.
    // A plant starts at y, leaving the five low height bits for tint kind
    // and a live-biome flag. A full cell needs no z endpoints. Reuse those
    // ten bits for the biome as on leaves. The pack detects a full cell by
    // x span alone, and keeps its RGB565 tuft colour and height.
    let live = xs == [0, 16] && zs == [0, 16] && biome < 1024;
    let z = if live { [biome & 31, biome >> 5] } else { zs };
    let flags = (u32::from(pic.tint) & 15) | (u32::from(live) << 4);
    q = lod_plant_box(q, [xs[0], flags, z[0]], [xs[1], top, z[1]]);
    // Its texture's mean in its tint (`Cover`'s plant colour) where known: the tint alone left a
    // grass tuft whose texture holds its colour white (hv68: far tufts pink-beige, luma 191).
    let tinted = [16, 8, 0].map(|n| ((rgb >> n) & 255) as f32 / 255.0);
    lod_set_gain(&mut q, lod_color_gain(color.map_or(tinted, |v| v.to_array())));
    q[0] |= lod_face::PLANT << lod_face::TINT_SHIFT;
    out.push(q);
    if cell_width == 1 && bx.flat && drawn.boxes.iter().any(|b| b.flat && b.tilt.degrees != bx.tilt.degrees) {
        q[0] |= 1 << lod_face::DIR_SHIFT;
        out.push(q);
    }
    y + top.div_ceil(16) as i32
}
