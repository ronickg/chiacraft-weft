//! chiacraft (horizon cull, 12-06): far tiles hidden behind nearer far land, found on the CPU
//! before they are drawn, with no last frame's depth (Lloyd & Egbert, "Horizon Occlusion Culling
//! for Real-time Rendering of Hierarchical Terrains", 2002; the old voxel-space y-buffer).
//!
//! Far land is a height field: under a tile's top faces it is solid walls down to the next top.
//! Each tile keeps an 8 x 8 grid of the lowest top over each of its cells ([`Occluder`], made from
//! its records at upload), and 4 x 4, 2 x 2 and 1 x 1 grids of the same for far tiles. The tiles go
//! nearest first. A cell, once wholly nearer than a tile, raises the horizon (the steepest slope it
//! is sure to block) over the azimuths it wholly spans; a tile whose highest point stays under the
//! horizon at every azimuth it spans is hidden. Each bound is the safe side of the real one, so what
//! it leaves out no pixel would show.
//!
//! The cells are the ground shrunk by [`EYE`] (Wonka, Wimmer & Schmalstieg, "Visibility
//! Preprocessing with Occluder Fusion for Urban Walkthroughs", 2000): what they hide from one eye,
//! the real ground hides from every eye within `EYE` of it (the ray from a moved eye passes within
//! `EYE` of where the first ray met a shrunk cell, so inside the ground). So the hidden set is found
//! again only once the eye moves that far or the ground under it changes (`world_render`).

use glam::DVec2;

use crate::client::lod::TileKey;
use crate::gpu_layout::lod_face as l;

/// Cells a tile side in its occluder grid.
const GRID: i32 = 8;
/// Azimuth bins around the camera, in [`azimuth`]'s measure.
const BINS: usize = 2048;
/// [`azimuth`]'s full turn.
const TURN: f64 = 4.0;

/// A direction's azimuth as the "diamond angle" (0 to 4 around, the same order as `atan2` with
/// none of its cost): bins in it partition directions as angle bins do, so the test stays exact.
fn azimuth(v: DVec2) -> f64 {
    let (x, y) = (v.x, v.y);
    if y >= 0.0 {
        if x >= 0.0 { y / (x + y).max(1e-12) } else { 1.0 - x / (y - x) }
    } else if x < 0.0 {
        2.0 - y / (-x - y)
    } else {
        3.0 + x / (x - y)
    }
}
/// No ground known under a cell.
const NONE: i16 = i16::MIN;
/// Blocks the eye may move before the hidden set is found again (the cells are shrunk by this).
pub(in crate::client) const EYE: f64 = 2.0;
/// A tile's occluder grid is the finest whose cells span this many bins (else 1 x 1).
const MIN_BINS: f64 = 4.0;

/// One shrunk cell: solid from below up to `top` over x, z from `lo` to `hi` (blocks).
#[derive(Clone, Copy)]
struct Block {
    lo: DVec2,
    hi: DVec2,
    top: f64,
}

/// A tile's lowest top over each of its `GRID` x `GRID` cells, in blocks (`NONE`: not all of the cell
/// is under a solid top: a leaf crown, a cutout or no record).
pub(in crate::client) struct Occluder {
    /// The shrunk cells of the 8 x 8, 4 x 4, 2 x 2 and 1 x 1 grids.
    grids: [Vec<Block>; 4],
}

impl Occluder {
    /// From a tile's opaque records (`ALWAYS`, first in its pages): their solid top faces.
    pub(in crate::client) fn of(key: TileKey, always: &[[u32; 4]]) -> Option<Occluder> {
        let size = key.size();
        let cell = size / GRID;
        if cell < 1 {
            return None;
        }
        let pad = if key.level == 0 { l::DETAIL_PAD as i32 } else { 0 };
        let scale = 1
            << key
                .level
                .saturating_sub(crate::gpu_layout::lod_draw::PACKED_LEVEL);
        let mut min = [i16::MAX; (GRID * GRID) as usize];
        let mut area = [0i64; (GRID * GRID) as usize];
        for q in always {
            let dir = (q[0] >> l::DIR_SHIFT) & crate::gpu_layout::face::DIR_MASK;
            if dir != 3 || q[0] & (1 << l::PARTIAL_SHIFT) != 0 {
                continue;
            }
            // A merged cell of leaves is a crown: air under it (world.wgsl `cell_leaves`).
            let tint = (q[0] >> l::TINT_SHIFT) & crate::gpu_layout::tint::MASK;
            if q[3] & (1 << l::COVER_SHIFT) != 0 && matches!(tint, l::FILLED_LEAVES | l::TABLE_LEAVES) {
                continue;
            }
            let x0 = ((q[0] & l::POS_MASK) as i32 - pad) * scale;
            let z0 = (((q[0] >> l::Z_SHIFT) & l::POS_MASK) as i32 - pad) * scale;
            let w = ((q[3] & ((1 << l::SIZE_BITS) - 1)) as i32 + 1) * scale;
            let d = (((q[3] >> l::DEPTH_SHIFT) & ((1 << l::SIZE_BITS) - 1)) as i32 + 1) * scale;
            let y = (q[2] & l::HALF_MASK) as u16 as i16 as i32;
            let top = y + ((q[2] >> l::HALF_SHIFT) & l::HEIGHT_MASK) as i32;
            let (x1, z1) = ((x0 + w).min(size), (z0 + d).min(size));
            let (x0, z0) = (x0.max(0), z0.max(0));
            if x1 <= x0 || z1 <= z0 {
                continue;
            }
            for cz in z0 / cell..=(z1 - 1) / cell {
                for cx in x0 / cell..=(x1 - 1) / cell {
                    let i = (cz * GRID + cx) as usize;
                    let ox = (x1.min((cx + 1) * cell) - x0.max(cx * cell)) as i64;
                    let oz = (z1.min((cz + 1) * cell) - z0.max(cz * cell)) as i64;
                    area[i] += ox * oz;
                    min[i] = min[i].min(top.clamp(i16::MIN as i32 + 1, i16::MAX as i32) as i16);
                }
            }
        }
        let whole = (cell as i64) * (cell as i64);
        for i in 0..min.len() {
            // Tops of a height field don't overlap: a cell they cover is covered once.
            if area[i] < whole {
                min[i] = NONE;
            }
        }
        let origin = key.origin().as_dvec2();
        let mut raw = min.to_vec();
        let mut n = GRID;
        let grids: [Vec<Block>; 4] = std::array::from_fn(|_| {
            let cells = shrink(&raw, n, f64::from(size) / f64::from(n), origin);
            if n > 1 {
                raw = coarser(&raw, n);
                n /= 2;
            }
            cells
        });
        grids
            .iter()
            .any(|g| !g.is_empty())
            .then_some(Occluder { grids })
    }
}

/// The grid half as fine: each cell the lowest of its four (`NONE` if any is).
fn coarser(raw: &[i16], n: i32) -> Vec<i16> {
    let h = n / 2;
    (0..h * h)
        .map(|i| {
            let (x, z) = (i % h * 2, i / h * 2);
            let four = [
                raw[(z * n + x) as usize],
                raw[(z * n + x + 1) as usize],
                raw[((z + 1) * n + x) as usize],
                raw[((z + 1) * n + x + 1) as usize],
            ];
            if four.contains(&NONE) { NONE } else { four.into_iter().min().unwrap_or(NONE) }
        })
        .collect()
}

/// A grid's cells (`n` a side, `cell` blocks each) shrunk by [`EYE`]: each lowered to the lowest of
/// it and its eight neighbours less `EYE`, and drawn in by `EYE` on each side with a neighbour
/// missing (a cell is at least `EYE` wide, so a ball of `EYE` round a point left reaches no further
/// than those neighbours, all of it in the ground).
fn shrink(raw: &[i16], n: i32, cell: f64, origin: DVec2) -> Vec<Block> {
    let at = |x: i32, z: i32| if x < 0 || z < 0 || x >= n || z >= n { NONE } else { raw[(z * n + x) as usize] };
    let mut out = Vec::new();
    for z in 0..n {
        for x in 0..n {
            let m = at(x, z);
            if m == NONE {
                continue;
            }
            let mut top = f64::from(m);
            let (mut x0, mut x1, mut z0, mut z1) = (false, false, false, false);
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let v = at(x + dx, z + dz);
                    if v != NONE {
                        top = top.min(f64::from(v));
                        continue;
                    }
                    x0 |= dx < 0;
                    x1 |= dx > 0;
                    z0 |= dz < 0;
                    z1 |= dz > 0;
                }
            }
            let at0 = origin + DVec2::new(f64::from(x), f64::from(z)) * cell;
            let lo = at0 + DVec2::new(if x0 { EYE } else { 0.0 }, if z0 { EYE } else { 0.0 });
            let hi = at0 + DVec2::splat(cell) - DVec2::new(if x1 { EYE } else { 0.0 }, if z1 { EYE } else { 0.0 });
            if hi.x > lo.x && hi.y > lo.y {
                out.push(Block { lo, hi, top: top - EYE });
            }
        }
    }
    out
}

/// What one tile is to the test: its box (x, z from `lo` to `hi` in blocks, highest `top`).
#[derive(Clone, Copy)]
pub(in crate::client) struct TileBox {
    pub lo: DVec2,
    pub hi: DVec2,
    pub top: f64,
}

/// Distances from `eye` to the nearest and farthest points of the rectangle from `lo` to `hi`.
fn reach(eye: DVec2, lo: DVec2, hi: DVec2) -> (f64, f64) {
    let near = (eye.clamp(lo, hi) - eye).length();
    let far = (lo - eye).abs().max((hi - eye).abs()).length();
    (near, far)
}

/// The bins from `first` to `last` (inclusive, wrapping) the rectangle spans as seen from `eye`, or
/// None with `eye` in or at it. `whole`: only the bins every ray of which crosses it, else every bin
/// any of it reaches.
fn bins(eye: DVec2, lo: DVec2, hi: DVec2, whole: bool) -> Option<(usize, usize)> {
    if eye.x >= lo.x - 0.5 && eye.x <= hi.x + 0.5 && eye.y >= lo.y - 0.5 && eye.y <= hi.y + 0.5 {
        return None;
    }
    let mid = azimuth((lo + hi) * 0.5 - eye);
    let (mut a, mut b) = (0.0f64, 0.0f64);
    for c in [lo, DVec2::new(hi.x, lo.y), hi, DVec2::new(lo.x, hi.y)] {
        let mut t = azimuth(c - eye) - mid;
        if t > TURN / 2.0 {
            t -= TURN;
        } else if t < -TURN / 2.0 {
            t += TURN;
        }
        a = a.min(t);
        b = b.max(t);
    }
    let per = BINS as f64 / TURN;
    let (from, to) = ((mid + a) * per, (mid + b) * per);
    let (first, last) = if whole { (from.ceil(), to.floor() - 1.0) } else { (from.floor(), to.ceil() - 1.0) };
    if last < first {
        return None;
    }
    let wrap = |v: f64| (v as i64).rem_euclid(BINS as i64) as usize;
    Some((wrap(first), wrap(last)))
}

fn each_bin(span: (usize, usize), mut f: impl FnMut(usize)) {
    let (first, last) = span;
    let mut i = first;
    loop {
        f(i);
        if i == last {
            break;
        }
        i = (i + 1) % BINS;
    }
}

/// Which of `tiles` (with their occluders) far land nearer than them hides, seen from `eye` (x, y,
/// z in blocks). `margin`: blocks a tile may reach under or over its records (drawn a little lower,
/// walls pushed back).
pub(in crate::client) fn hidden(eye: glam::DVec3, tiles: &[(TileKey, TileBox, Option<&Occluder>)], margin: f64) -> Vec<bool> {
    // chiacraft (rf2, 12-11, `core:alloc_reuse`): the scratch kept for the next run, bounded to its
    // usual use (RF8: ~4 MB of cells made and freed each run). Kept in one shared slot, not on the
    // thread: each run has a thread of its own (`world_render` horizon runs), so a thread's own
    // went with it (RF10: 4 MB thread-local frees at each run's thread exit).
    static KEPT: std::sync::Mutex<Option<Scratch>> = std::sync::Mutex::new(None);
    if crate::reuse::on() {
        let mut k = KEPT.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
        let out = hidden_in(&mut k, eye, tiles, margin);
        k.settle();
        *KEPT.lock().unwrap_or_else(|e| e.into_inner()) = Some(k);
        out
    } else {
        hidden_in(&mut Scratch::default(), eye, tiles, margin)
    }
}

/// `hidden`'s working lists.
#[derive(Default)]
struct Scratch {
    order: Vec<(f64, usize)>,
    cells: Vec<(f64, (usize, usize), f64)>,
    horizon: Vec<f64>,
    bounds: [crate::reuse::Bound; 3],
}

impl Scratch {
    /// Each list shrunk back when kept far over its usual use.
    fn settle(&mut self) {
        let (o, c, h) = (self.order.len(), self.cells.len(), self.horizon.len());
        let [bo, bc, bh] = &mut self.bounds;
        bo.settle(&mut self.order, o);
        bc.settle(&mut self.cells, c);
        bh.settle(&mut self.horizon, h);
    }
}

fn hidden_in(k: &mut Scratch, eye: glam::DVec3, tiles: &[(TileKey, TileBox, Option<&Occluder>)], margin: f64) -> Vec<bool> {
    let flat = DVec2::new(eye.x, eye.z);
    let Scratch { order, cells, horizon, .. } = k;
    order.clear();
    order.extend(tiles.iter().enumerate().map(|(i, t)| (reach(flat, t.1.lo, t.1.hi).0, i)));
    order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    // A cell farther than every tile's nearest point hides none of them.
    let last = order.last().map_or(0.0, |o| o.0);
    let per_radian = BINS as f64 / std::f64::consts::TAU;
    // Each cell to come, nearest far edge first: (its far distance, its bins, the slope it blocks).
    cells.clear();
    for t in tiles {
        let Some(occ) = t.2 else { continue };
        let size = f64::from(t.0.size());
        let near = reach(flat, t.1.lo, t.1.hi).0.max(1.0);
        // The finest grid whose cells span MIN_BINS from here (a far tile's narrow cells add little).
        let g = (0..4)
            .find(|&g| size / f64::from(GRID >> g) * per_radian / near >= MIN_BINS)
            .unwrap_or(3);
        for c in &occ.grids[g] {
            let (near, far) = reach(flat, c.lo, c.hi);
            if near > last {
                continue;
            }
            let Some(span) = bins(flat, c.lo, c.hi, true) else { continue };
            // The ground is solid up to `top` (less the margin) over the cell: a ray crossing it is
            // blocked below this slope (the gentlest such over where it may cross).
            let h = c.top - margin - eye.y;
            let slope = if h > 0.0 { h / far } else { h / near.max(1e-3) };
            cells.push((far, span, slope));
        }
    }
    cells.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    horizon.clear();
    horizon.resize(BINS, f64::NEG_INFINITY);
    let mut next = 0;
    let mut out = vec![false; tiles.len()];
    for &(near, i) in order.iter() {
        while next < cells.len() && cells[next].0 <= near {
            let (_, span, slope) = cells[next];
            each_bin(span, |b| horizon[b] = horizon[b].max(slope));
            next += 1;
        }
        let t = &tiles[i].1;
        let Some(span) = bins(flat, t.lo, t.hi, false) else { continue };
        let far = reach(flat, t.lo, t.hi).1;
        let h = t.top + margin - eye.y;
        // Its steepest point: the top at its nearest (above the eye) or farthest (below).
        let slope = if h > 0.0 { h / near.max(1e-3) } else { h / far };
        let mut under = true;
        each_bin(span, |b| under &= slope < horizon[b]);
        out[i] = under;
    }
    out
}
