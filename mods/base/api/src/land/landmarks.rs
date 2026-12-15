//! Landmarks built from blocks (Ronald, 11-04: "all four"; the third proposal sheet): natural
//! arches and waterfalls off sea cliffs and tepuis' rims. A decoration builds them, each cube its own part, from sites
//! worked out once per cell and kept, so overhangs need no engine hook; distant terrain doesn't
//! show them.

// FxHash: std's SipHash took some 11% of a column's customs in these maps (Near loading speed, 12-03).
use rustc_hash::FxHashMap as HashMap;

use weft_sdk::noise::fixed::{self, Fields, div_floor, q12};

use super::{
    ARCH_CELL, ARCH_CHANCE, ARCH_DEPTH, ARCH_INNER, ARCH_THICK, FALL_CELL, FALL_CHANCE, FALL_CLIFF, Here, RockSet, TEPUI_AREA,
    TEPUI_CLIFF, TEPUI_FALL_CELL, TEPUI_FALL_CHANCE, TEPUI_FALL_CLIFF, TEPUI_FROM, height, rock_set, salt, tepuis,
};
use crate::SEA;

/// A natural arch: a half ring standing on two legs. Its middle (blocks), whether it spans
/// along x (else along z), its inner and outer radius and depth (blocks), the height its ring
/// starts from (the legs go down to the ground under them), and its rock.
#[derive(Clone, Copy, Debug)]
pub struct Arch {
    pub x: i32,
    pub z: i32,
    pub along_x: bool,
    pub inner: i32,
    pub outer: i32,
    pub depth: i32,
    pub base: i32,
    pub rocks: RockSet,
}

impl Arch {
    /// Whether the arch holds block (`x`, `y`, `z`), the ground under it being `ground` high.
    pub fn holds(&self, x: i32, y: i32, z: i32, ground: i32) -> bool {
        let (s, t) = if self.along_x { (x - self.x, z - self.z) } else { (z - self.z, x - self.x) };
        if t.abs() > self.depth / 2 || s.abs() > self.outer || y <= ground {
            return false;
        }
        let v = y - self.base;
        if v < 0 {
            // A leg, down to the ground.
            return s.abs() >= self.inner;
        }
        let d = s * s + v * v;
        d >= self.inner * self.inner && d <= self.outer * self.outer
    }

    /// The box it fills (blocks): x, z from and to, and its top.
    pub fn reach(&self) -> (i32, i32, i32, i32, i32) {
        let (a, b) = if self.along_x { (self.outer, self.depth / 2) } else { (self.depth / 2, self.outer) };
        (self.x - a, self.x + a, self.z - b, self.z + b, self.base + self.outer)
    }
}

/// A waterfall: a spring in a cliff's face at `spring` (blocks), spilling into the block in
/// front of it (`front`, x and z, the same height), which falls down to `bottom` (the sea's top
/// over the sea, a tepui's foot: the block over the ground in front).
#[derive(Clone, Copy, Debug)]
pub struct Waterfall {
    pub spring: [i32; 3],
    pub front: [i32; 2],
    pub bottom: i32,
}

/// Sites by (seed, cell), kept for every worker in 64 shards (cleared past 4096 a shard), each
/// made once: a worker asking for a cell another is making waits for that one's.
///
/// lod-ab round 3: the waterfalls were kept per thread (cleared past 4096), and each worker
/// searched each cell again (73 s of fly_load's workers). landmarks-column (12-06): the arches
/// too, and a cell asked by several workers at once (the join starts every worker in the same few
/// cells) was searched by each of them: a waterfall cell asks up to some thousands of heights.
type Sites<T> = [std::sync::Mutex<Option<HashMap<(u64, i32, i32), Site<T>>>>; 64];
type Site<T> = std::sync::Arc<std::sync::OnceLock<Option<T>>>;

static ARCHES: Sites<Arch> = [const { std::sync::Mutex::new(None) }; 64];
static FALLS: Sites<Waterfall> = [const { std::sync::Mutex::new(None) }; 64];
static TEPUI_FALLS: Sites<Waterfall> = [const { std::sync::Mutex::new(None) }; 64];

fn keep<T: Copy>(sites: &Sites<T>, key: (u64, i32, i32), make: impl FnOnce() -> Option<T>) -> Option<T> {
    let site = {
        let mut m = sites[(key.1.wrapping_mul(31).wrapping_add(key.2) as u32 % 64) as usize]
            .lock()
            .unwrap();
        let m = m.get_or_insert_with(HashMap::default);
        if let Some(s) = m.get(&key) {
            s.clone()
        } else {
            if m.len() > 4096 {
                m.clear();
            }
            m.entry(key).or_default().clone()
        }
    };
    *site.get_or_init(make)
}

/// Cell (`cx`, `cz`)'s arch, if it has one: in the strata land on level ground, or standing in
/// the shallow sea off a cliff coast.
fn arch(f: &Fields, cx: i32, cz: i32) -> Option<Arch> {
    keep(&ARCHES, (f.seed, cx, cz), || {
        let hash = fixed::hash(fixed::seed32(f.seed, salt::ARCHES), cx, 0, cz);
        if (fixed::fmix(hash) & 4095) >= q12(ARCH_CHANCE) as u32 {
            return None;
        }
        let h2 = fixed::fmix(hash ^ 0xA2C4);
        let pick = |v: u32, (lo, hi): (i32, i32)| lo + (v % (hi - lo + 1) as u32) as i32;
        let (inner, thick, depth) = (pick(h2, ARCH_INNER), pick(h2 >> 6, ARCH_THICK), pick(h2 >> 12, ARCH_DEPTH));
        let outer = inner + thick;
        let margin = outer + 2;
        let span = (ARCH_CELL - 2 * margin) as u32;
        let x = cx * ARCH_CELL + margin + (hash % span) as i32;
        let z = cz * ARCH_CELL + margin + ((hash >> 12) % span) as i32;
        let along_x = h2 >> 20 & 1 == 0;
        let ground = |x: i32, z: i32| height(f, x * 16, z * 16) >> 4;
        let leg = (inner + outer) / 2;
        let (l1, l2) = if along_x { (ground(x - leg, z), ground(x + leg, z)) } else { (ground(x, z - leg), ground(x, z + leg)) };
        let here = ground(x, z);
        if (SEA - 5..SEA).contains(&here) && l1 < SEA && l2 < SEA {
            // A sea arch: in shallow water with cliffs (high land) near.
            let cliff = (0..16).find_map(|k| {
                let a = k as f64 / 16.0 * std::f64::consts::TAU;
                (4..=16).step_by(2).find_map(|d| {
                    let (px, pz) = (x + (a.cos() * d as f64) as i32, z + (a.sin() * d as f64) as i32);
                    (ground(px, pz) >= SEA + 6).then_some((px, pz))
                })
            })?;
            let rocks = rock_set(f, cliff.0 * 16, cliff.1 * 16, ground(cliff.0, cliff.1), false);
            return Some(Arch { x, z, along_x, inner, outer, depth, base: SEA - 1, rocks });
        }
        let rocks = rock_set(f, x * 16, z * 16, here, false);
        (rocks == RockSet::Strata && here > SEA + 2 && (l1 - l2).abs() <= 4 && (here - l1.max(l2)).abs() <= 6).then_some(Arch {
            x,
            z,
            along_x,
            inner,
            outer,
            depth,
            base: l1.max(l2) - 1,
            rocks,
        })
    })
}

/// Cell (`cx`, `cz`)'s waterfall, if it has one: the first sea cliff `FALL_CLIFF` or more over
/// the sea found in the cell (every 8 blocks, then the block itself), where a spring two under
/// the top opens only to its front, over water.
fn waterfall(f: &Fields, cx: i32, cz: i32) -> Option<Waterfall> {
    keep(&FALLS, (f.seed, cx, cz), || {
        let hash = fixed::hash(fixed::seed32(f.seed, salt::FALLS), cx, 0, cz);
        if (fixed::fmix(hash) & 4095) >= q12(FALL_CHANCE) as u32 {
            return None;
        }
        let (x0, z0) = (cx * FALL_CELL, cz * FALL_CELL);
        // Start the search somewhere in the cell, so the falls don't line up.
        let off = (hash % (FALL_CELL / 8) as u32) as i32;
        // noise-speed (12-06): the search's points every 8 blocks are a grid (`fixed::with_grid`):
        // a noise asked at most of them is worked out for all at once. The same heights.
        let n = FALL_CELL / 8;
        let (xs, zs): (Vec<i32>, Vec<i32>) = (0..n * n)
            .map(|k| ((x0 + k % n * 8 + 4) * 16, (z0 + k / n * 8 + 4) * 16))
            .unzip();
        fixed::with_grid(&xs, &zs, || fall_search(f, cx, cz, off))
    })
}

/// `waterfall`'s search of cell (`cx`, `cz`), from the column `off` (of eight blocks) on.
fn fall_search(f: &Fields, cx: i32, cz: i32, off: i32) -> Option<Waterfall> {
    let ground = |x: i32, z: i32| height(f, x * 16, z * 16) >> 4;
    let dirs = [(1, 0), (-1, 0), (0, 1), (0, -1)];
    let (x0, z0) = (cx * FALL_CELL, cz * FALL_CELL);
    for j in 0..FALL_CELL / 8 {
        for i in 0..FALL_CELL / 8 {
            let (sx, sz) = (x0 + ((i + off) % (FALL_CELL / 8)) * 8 + 4, z0 + j * 8 + 4);
            if ground(sx, sz) < SEA + FALL_CLIFF
                || !dirs
                    .iter()
                    .any(|(dx, dz)| ground(sx + dx * 4, sz + dz * 4) < SEA)
            {
                continue;
            }
            for dz in -4..=4 {
                for dx in -4..=4 {
                    let (x, z) = (sx + dx, sz + dz);
                    let h = ground(x, z);
                    if h < SEA + FALL_CLIFF {
                        continue;
                    }
                    let y = h - 2;
                    for (ex, ez) in dirs {
                        let (fx, fz) = (x + ex, z + ez);
                        // Over water, the sides of the spring solid at its height.
                        if ground(fx, fz) < SEA && ground(x + ez, z + ex) >= y && ground(x - ez, z - ex) >= y {
                            return Some(Waterfall { spring: [x, y, z], front: [fx, fz], bottom: SEA + 1 });
                        }
                    }
                }
            }
        }
    }
    None
}

/// Cell (`cx`, `cz`)'s waterfall off a tepui, if it has one: the first rim found in the cell
/// (its tops by the tepuis' noise every 8 blocks, beside a foot 8 blocks off; then the blocks
/// round it) standing `TEPUI_FALL_CLIFF` or more over the ground in front, a spring two under its
/// top opening only to its front.
fn tepui_fall(f: &Fields, cx: i32, cz: i32) -> Option<Waterfall> {
    if !tepuis::on() {
        return None;
    }
    keep(&TEPUI_FALLS, (f.seed, cx, cz), || {
        let hash = fixed::hash(fixed::seed32(f.seed, salt::TEPUI_FALLS), cx, 0, cz);
        if (fixed::fmix(hash) & 4095) >= q12(TEPUI_FALL_CHANCE) as u32 {
            return None;
        }
        let c = TEPUI_FALL_CELL;
        let (x0, z0) = (cx * c, cz * c);
        // Most cells are nowhere near a tepui: the area at their corners and middle first.
        let near = [(0, 0), (c, 0), (0, c), (c, c), (c / 2, c / 2)]
            .iter()
            .any(|(dx, dz)| TEPUI_AREA.at(&Here::new(f, (x0 + dx) * 16, (z0 + dz) * 16)) > 0);
        if !near {
            return None;
        }
        let top = q12(TEPUI_FROM + TEPUI_CLIFF);
        let foot = q12(TEPUI_FROM);
        let n = |x: i32, z: i32| tepuis::noise(f, x * 16, z * 16);
        let ground = |x: i32, z: i32| height(f, x * 16, z * 16) >> 4;
        let dirs = [(1, 0), (-1, 0), (0, 1), (0, -1)];
        let off = (hash % (c / 8) as u32) as i32;
        for j in 0..c / 8 {
            for i in 0..c / 8 {
                let (sx, sz) = (x0 + ((i + off) % (c / 8)) * 8 + 4, z0 + j * 8 + 4);
                if n(sx, sz) < top || !dirs.iter().any(|(dx, dz)| n(sx + dx * 8, sz + dz * 8) < foot) {
                    continue;
                }
                for dz in -4..=4 {
                    for dx in -4..=4 {
                        let (x, z) = (sx + dx, sz + dz);
                        let h = ground(x, z);
                        let y = h - 2;
                        for (ex, ez) in dirs {
                            let (fx, fz) = (x + ex, z + ez);
                            let below = ground(fx, fz);
                            if below <= h - TEPUI_FALL_CLIFF
                                && ground(x + ez, z + ex) >= y
                                && ground(x - ez, z - ex) >= y
                            {
                                return Some(Waterfall { spring: [x, y, z], front: [fx, fz], bottom: below + 1 });
                            }
                        }
                    }
                }
            }
        }
        None
    })
}

/// The arches whose box comes within `r` blocks of (`x`, `z`) (blocks).
pub fn arches_near(f: &Fields, x: i32, z: i32, r: i32) -> Vec<Arch> {
    let mut out = Vec::new();
    for cz in div_floor(z - r, ARCH_CELL).0..=div_floor(z + r, ARCH_CELL).0 {
        for cx in div_floor(x - r, ARCH_CELL).0..=div_floor(x + r, ARCH_CELL).0 {
            if let Some(a) = arch(f, cx, cz) {
                let (x0, x1, z0, z1, _) = a.reach();
                if x1 >= x - r && x0 <= x + r && z1 >= z - r && z0 <= z + r {
                    out.push(a);
                }
            }
        }
    }
    out
}

/// The waterfalls (off sea cliffs and tepuis) within `r` blocks of (`x`, `z`) (blocks).
pub fn waterfalls_near(f: &Fields, x: i32, z: i32, r: i32) -> Vec<Waterfall> {
    let mut out = Vec::new();
    for cz in div_floor(z - r, FALL_CELL).0..=div_floor(z + r, FALL_CELL).0 {
        for cx in div_floor(x - r, FALL_CELL).0..=div_floor(x + r, FALL_CELL).0 {
            if let Some(w) = waterfall(f, cx, cz)
                && (w.spring[0] - x).abs() <= r + 1
                && (w.spring[2] - z).abs() <= r + 1
            {
                out.push(w);
            }
        }
    }
    let c = TEPUI_FALL_CELL;
    for cz in div_floor(z - r, c).0..=div_floor(z + r, c).0 {
        for cx in div_floor(x - r, c).0..=div_floor(x + r, c).0 {
            if let Some(w) = tepui_fall(f, cx, cz)
                && (w.spring[0] - x).abs() <= r + 1
                && (w.spring[2] - z).abs() <= r + 1
            {
                out.push(w);
            }
        }
    }
    out
}
