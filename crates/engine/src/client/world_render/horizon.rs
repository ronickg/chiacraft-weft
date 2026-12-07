//! chiacraft (horizon cull, 12-06): far tiles hidden behind nearer far land, found on the CPU
//! before they are drawn, with no last frame's depth (Lloyd & Egbert, "Horizon Occlusion Culling
//! for Real-time Rendering of Hierarchical Terrains", 2002; the old voxel-space y-buffer).
//!
//! Far land is a height field: under a tile's top faces it is solid walls down to the next top.
//! Each tile keeps an 8 x 8 grid of the lowest top over each of its cells ([`Occluder`], made from
//! its records at upload). The tiles go nearest first. A cell, once wholly nearer than a tile, raises
//! the horizon (the steepest slope it is sure to block) over the azimuths it wholly spans; a tile
//! whose highest point stays under the horizon at every azimuth it spans is hidden. Each bound is
//! the safe side of the real one, so what it leaves out no pixel would show.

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

/// A tile's lowest top over each of its `GRID` x `GRID` cells, in blocks (`NONE`: not all of the cell
/// is under a solid top: a leaf crown, a cutout or no record).
pub(in crate::client) struct Occluder {
    min: [i16; (GRID * GRID) as usize],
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
        min.iter().any(|&m| m != NONE).then_some(Occluder { min })
    }
}

/// What one tile is to the test: its box (x, z from `lo` to `hi` in blocks, highest `top`).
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
    let flat = DVec2::new(eye.x, eye.z);
    let mut order: Vec<(f64, usize)> = tiles
        .iter()
        .enumerate()
        .map(|(i, t)| (reach(flat, t.1.lo, t.1.hi).0, i))
        .collect();
    order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    // Each cell to come, nearest far edge first: (its far distance, its bins, the slope it blocks).
    let mut cells: Vec<(f64, (usize, usize), f64)> = Vec::new();
    for t in tiles {
        let Some(occ) = t.2 else { continue };
        let size = t.0.size() as f64;
        let cell = size / GRID as f64;
        let origin = t.0.origin().as_dvec2();
        for cz in 0..GRID {
            for cx in 0..GRID {
                let m = occ.min[(cz * GRID + cx) as usize];
                if m == NONE {
                    continue;
                }
                let lo = origin + DVec2::new(cx as f64, cz as f64) * cell;
                let hi = lo + DVec2::splat(cell);
                let Some(span) = bins(flat, lo, hi, true) else { continue };
                let (near, far) = reach(flat, lo, hi);
                // The ground is solid up to `m` (less the margin) over the cell: a ray crossing it is
                // blocked below this slope (the gentlest such over where it may cross).
                let h = m as f64 - margin - eye.y;
                let slope = if h > 0.0 { h / far } else { h / near.max(1e-3) };
                cells.push((far, span, slope));
            }
        }
    }
    cells.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut horizon = vec![f64::NEG_INFINITY; BINS];
    let mut next = 0;
    let mut out = vec![false; tiles.len()];
    for (near, i) in order {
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
