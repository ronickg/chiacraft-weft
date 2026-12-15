//! Volcanoes (Ronald, 12-15: "volcanoes with spraying lava ... striking from the air";
//! `notes/LAND_WONDERS.md`, step 1): cones in a volcanic province, each with a crater holding a
//! lava lake. Part of the base ground (`base_ground`), so the rivers, lakes and craters see them
//! and run off them, and of `customs` and its GPU twin (`gpu.wgsl`, `bl_volcano`), so the far view
//! draws them.
//!
//! The sites are the engine's own `fixed::site` points (the same hash, spacing, chance and
//! radius), so the surface field `VOLCANO_FIELD` (`Expr::sites`, read by the biome rules) puts
//! ash, basalt and the crater's magma on exactly the cones made here. A site is kept where the
//! province holds whole at its middle and round it (`kept`), so a cone is never cut by the
//! province's edge; a site the province leaves is only the field's flat old flow (lava plains).
//!
//! Integers only: the WGSL twin gives the same heights.

use rustc_hash::FxHashMap as HashMap;
use std::cell::RefCell;

use weft_sdk::noise::fixed::{self, ONE, div_floor, q4, q12};

use crate::SEA;

use super::{
    Here, VOLCANO_AREA, VOLCANO_CHANCE, VOLCANO_CRATER, VOLCANO_DEEPEST, VOLCANO_DEPTH, VOLCANO_FLOOR, VOLCANO_HEIGHT, VOLCANO_JITTER,
    VOLCANO_RADIUS, VOLCANO_RIBS, VOLCANO_SHIELD_CHANCE, VOLCANO_SPACING, base_ground_flat, salt,
};

/// Whether this thread's land has volcanoes: its pinned answer (`refresh` in the land's callbacks,
/// `set_on` off the game), else the world's setting in the game (`in_game`), else on.
pub static VOLCANOES: weft_sdk::Config<bool> = weft_sdk::Config::named("base:volcanoes");

std::thread_local! {
    static ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static SITES: RefCell<HashMap<(u64, i32, i32), Option<Volcano>>> = RefCell::new(HashMap::default());
    /// The last cell `add` asked about and the volcanoes of the cells round it.
    static AROUND: RefCell<((u64, i32, i32), Vec<Volcano>)> = const { RefCell::new(((0, i32::MIN, i32::MIN), Vec::new())) };
}

static IN_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The mod registered `VOLCANOES`: threads that never pinned it read the world's setting.
pub fn in_game() {
    IN_GAME.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether this thread's land has the volcanoes (on off the game: the checks and maps).
pub fn on() -> bool {
    ON.with(|o| o.get())
        .unwrap_or_else(|| !IN_GAME.load(std::sync::atomic::Ordering::Relaxed) || VOLCANOES.get())
}

/// Pins the volcanoes on or off for this thread's land.
pub fn set_on(on: bool) {
    ON.with(|o| o.set(Some(on)));
}

/// Pins this thread to the world's setting (the land's callbacks, as `erosion::refresh`).
pub fn refresh() {
    set_on(VOLCANOES.get());
}

/// The two kinds (`VOLCANO_SHIELD_CHANCE`): a steep stratovolcano with a deep crater, or a broad,
/// low shield with a pit.
pub const STRATO: i32 = 0;
pub const SHIELD: i32 = 1;

/// A volcano: its middle (blocks), foot radius, height, crater radius (Q4), its crater floor's
/// height (Q4, absolute), the ground at its middle before it (Q4), its kind, and its ribs: two
/// angular waves `k` times round, each turned by a phase (cos, sin in Q12).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Volcano {
    pub x: i32,
    pub z: i32,
    pub foot: i32,
    pub height: i32,
    pub crater: i32,
    pub floor: i32,
    pub ground: i32,
    pub kind: i32,
    pub ribs: [i32; 6],
}

impl Volcano {
    /// The crater floor's top block (y): the lava lake stands one over it.
    pub fn floor_y(&self) -> i32 {
        self.floor >> 4
    }

    /// The crater rim's height over the floor (blocks), about: the summit.
    pub fn summit_y(&self) -> i32 {
        (self.ground + ((self.height * profile(self.kind, self.crater * ONE / self.foot.max(1))) >> 12)) >> 4
    }

    /// The words the GPU twin reads for it (`gpu.wgsl`, `BLT_VOLCANO`).
    pub fn words(&self) -> [i32; 14] {
        let [k1, c1, s1, k2, c2, s2] = self.ribs;
        [self.x, self.z, self.foot, self.height, self.crater, self.floor, self.ground, self.kind, k1, c1, s1, k2, c2, s2]
    }
}

/// The site of cell (`cx`, `cz`) as `fixed::site` places it: its middle and radius (blocks) and
/// its hash, if the cell has one.
fn point(seed: u32, cx: i32, cz: i32) -> Option<(i32, i32, i32, u32)> {
    let sp = q4(VOLCANO_SPACING).clamp(16, 512 * 16);
    let h = fixed::hash(seed, cx, 0, cz);
    let h2 = fixed::fmix(h);
    if (h & 4095) as i32 > q12(VOLCANO_CHANCE) {
        return None;
    }
    let r = ((q4(VOLCANO_RADIUS).clamp(16, 512 * 16) * (2048 + ((h >> 12) & 4095) as i32)) >> 12) >> 4;
    let px = (cx * sp + (((h2 & 4095) as i32 * sp) >> 12)) >> 4;
    let pz = (cz * sp + ((((h2 >> 12) & 4095) as i32 * sp) >> 12)) >> 4;
    Some((px, pz, r, h2))
}

/// Whether the province holds whole at (`x`, `z`) (blocks) and round it at `reach` blocks.
fn kept(f: &fixed::Fields, x: i32, z: i32, reach: i32) -> bool {
    [(0, 0), (reach, 0), (-reach, 0), (0, reach), (0, -reach)]
        .iter()
        .all(|&(dx, dz)| VOLCANO_AREA.value(f, (x + dx) * 16, (z + dz) * 16) >= ONE)
}

/// Cell (`cx`, `cz`)'s volcano, if it has one (spacing `VOLCANO_SPACING`), worked out once.
pub fn volcano(f: &fixed::Fields, cx: i32, cz: i32) -> Option<Volcano> {
    let key = (f.seed, cx, cz);
    if let Some(hit) = SITES.with(|c| c.borrow().get(&key).copied()) {
        return hit;
    }
    let seed = fixed::seed32(f.seed, salt::VOLCANOES);
    let site = point(seed, cx, cz).and_then(|(x, z, r, h2)| {
        // The foot where the field's `sites` reaches: sqrt(2) radii.
        let foot = r * 16 * 5793 / 4096;
        if !kept(f, x, z, (foot >> 4) * 7 / 10) {
            return None;
        }
        let ground = base_ground_flat(&Here::new(f, x * 16, z * 16));
        if ground < q4((SEA - VOLCANO_DEEPEST) as f64) {
            return None;
        }
        let k = fixed::fmix(h2 ^ 0x701C);
        let kind = if (k & 4095) < q12(VOLCANO_SHIELD_CHANCE) as u32 { SHIELD } else { STRATO };
        let k = kind as usize;
        // Height from the foot (its steepness), jittered.
        let jitter = ONE - q12(VOLCANO_JITTER) + ((k_bits(h2, 4) as i32 * 2 * q12(VOLCANO_JITTER)) >> 12);
        let height = ((((foot as i64 * q12(VOLCANO_HEIGHT[k]) as i64) >> 12) * jitter as i64) >> 12) as i32;
        let crater = (foot as i64 * q12(VOLCANO_CRATER[k]) as i64 >> 12) as i32;
        let rim = (height * profile(kind, crater * ONE / foot.max(1))) >> 12;
        let depth = q4(VOLCANO_DEPTH[k].1 as f64)
            .min(((crater as i64 * q12(VOLCANO_DEPTH[k].0) as i64) >> 12) as i32)
            .max(q4(4.0));
        // The floor at a block's middle, so its top block is the same everywhere and the lava
        // lake on it is level.
        let floor = (((ground + rim - depth) >> 4) << 4) + 8;
        let wave = |bits: u32| {
            let a = (bits & 1023) as f64 / 1024.0 * std::f64::consts::TAU;
            (q12(a.cos()), q12(a.sin()))
        };
        let (c1, s1) = wave(k_bits(h2, 16) as u32);
        let (c2, s2) = wave(fixed::fmix(h2 ^ 0x2B) >> 4);
        let k1 = 6 + (fixed::fmix(h2 ^ 0x31) % 5) as i32;
        let k2 = k1 + 3 + (fixed::fmix(h2 ^ 0x32) % 4) as i32;
        Some(Volcano { x, z, foot, height, crater, floor, ground, kind, ribs: [k1, c1, s1, k2, c2, s2] })
    });
    SITES.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 4096 {
            c.clear();
        }
        c.insert(key, site);
    });
    site
}

/// Twelve bits of a site's hash from `shift`, as a Q12 fraction's numerator.
fn k_bits(h: u32, shift: u32) -> u32 {
    fixed::fmix(h ^ (0x9E37 << shift)) & 4095
}

/// The flank's height over the land (Q12 of the volcano's height) at `s` (Q12 of the foot).
pub fn profile(kind: i32, s: i32) -> i32 {
    let s = s.clamp(0, ONE);
    if kind == SHIELD {
        // A broad dome: (1 - s^2)^2.
        let a = ONE - ((s * s) >> 12);
        (a * a) >> 12
    } else {
        // Concave, steepest at the top: (1 - s)^2.
        let a = ONE - s;
        (a * a) >> 12
    }
}

/// `cos(k (theta + phase))` (Q12) of the direction (`ux`, `uz`) (Q12, unit), by the complex power.
fn wave(ux: i32, uz: i32, k: i32, c: i32, s: i32) -> i32 {
    let (mut re, mut im) = (c, s);
    for _ in 0..k {
        let r = (re * ux - im * uz) >> 12;
        im = (re * uz + im * ux) >> 12;
        re = r;
    }
    re
}

/// What volcano `v` adds at (`x`, `z`) (Q4) to ground `base` (Q4: the ground before it, asked
/// only inside its crater).
pub fn shape(v: &Volcano, x: i32, z: i32, base: impl FnOnce() -> i32) -> i32 {
    let (ex, ez) = (x - v.x * 16, z - v.z * 16);
    let reach = v.foot + 16;
    if ex.abs() > reach || ez.abs() > reach {
        return 0;
    }
    let d = ((ex * ex + ez * ez) as u32).isqrt() as i32;
    if d >= v.foot {
        return 0;
    }
    let s = d * ONE / v.foot;
    let sc = v.crater * ONE / v.foot.max(1);
    if s < sc {
        // The crater: a flat floor, then its wall up to the rim.
        let sf = (sc * q12(VOLCANO_FLOOR)) >> 12;
        let base = base();
        if s <= sf {
            return v.floor - base;
        }
        let rim = base + ((v.height * profile(v.kind, sc)) >> 12);
        let t = (s - sf) * ONE / (sc - sf).max(1);
        let eased = (((t * t) >> 12) * (3 * ONE - 2 * t)) >> 12;
        return v.floor + (((rim - v.floor) * eased) >> 12) - base;
    }
    let flank = (v.height * profile(v.kind, s)) >> 12;
    // The ribs: gullies and ridges down the flank, none at the rim and the foot.
    let t = (s - sc) * ONE / (ONE - sc).max(1);
    let w = (4 * t * (ONE - t)) >> 12;
    let (ux, uz) = (ex * ONE / d.max(1), ez * ONE / d.max(1));
    let [k1, c1, s1, k2, c2, s2] = v.ribs;
    let g = (3 * wave(ux, uz, k1, c1, s1) + 2 * wave(ux, uz, k2, c2, s2)) / 5;
    let amp = (v.height * q12(VOLCANO_RIBS)) >> 12;
    flank + ((((amp * w) >> 12) * g) >> 12)
}

/// What the volcanoes add at (`x`, `z`) (Q4) to ground `base` (Q4, asked only in a crater):
/// the highest of the cones round (two may meet).
pub fn add(h: &Here, base: impl Fn() -> i32) -> i32 {
    if !on() {
        return 0;
    }
    let (bx, bz) = (h.x >> 4, h.z >> 4);
    let sp = VOLCANO_SPACING as i32;
    let (cx, cz) = (div_floor(bx, sp).0, div_floor(bz, sp).0);
    // The volcanoes of the 3 by 3 cells round this column's, kept for the cell: columns come in
    // runs over one cell (a cube column, a far tile), so most ask one comparison, not 9 lookups.
    // (Nothing in `shape` or `base` asks `add` again: the ground under a volcano is without them.)
    AROUND.with(|a| {
        let mut a = a.borrow_mut();
        if a.0 != (h.f.seed, cx, cz) {
            a.0 = (h.f.seed, cx, cz);
            a.1.clear();
            for dz in -1..=1 {
                for dx in -1..=1 {
                    if let Some(v) = volcano(h.f, cx + dx, cz + dz) {
                        a.1.push(v);
                    }
                }
            }
        }
        let mut best: Option<i32> = None;
        for v in &a.1 {
            let (ex, ez) = (bx - v.x, bz - v.z);
            if ex * ex + ez * ez >= (v.foot >> 4) * (v.foot >> 4) + 64 {
                continue;
            }
            let y = shape(v, h.x, h.z, &base);
            best = Some(best.map_or(y, |b| b.max(y)));
        }
        best.unwrap_or(0)
    })
}

/// The volcanoes whose middles are within `r` blocks of (`x`, `z`) (blocks).
pub fn near(f: &fixed::Fields, x: i32, z: i32, r: i32) -> Vec<Volcano> {
    if !on() {
        return Vec::new();
    }
    let sp = VOLCANO_SPACING as i32;
    let mut out = Vec::new();
    for cz in div_floor(z - r, sp).0..=div_floor(z + r, sp).0 {
        for cx in div_floor(x - r, sp).0..=div_floor(x + r, sp).0 {
            if let Some(v) = volcano(f, cx, cz)
                && (v.x - x).abs() <= r
                && (v.z - z).abs() <= r
            {
                out.push(v);
            }
        }
    }
    out
}
