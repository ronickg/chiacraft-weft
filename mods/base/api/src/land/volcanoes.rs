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
    CALDERA_ABOVE_SEA, CALDERA_CHANCE, CALDERA_CRATER, CALDERA_DEPTH, CALDERA_HEIGHT, CALDERA_ISLAND, CALDERA_ISLAND_RISE, CALDERA_LAKE,
    CALDERA_RADIUS, CALDERA_SPACING, CINDER_CHANCE, CINDER_CRATER, CINDER_DEPTH, CINDER_HEIGHT, CINDER_RADIUS, CINDER_SPACING, Here,
    VOLCANO_AREA, VOLCANO_CHANCE, VOLCANO_CRATER, VOLCANO_DEEPEST, VOLCANO_DEPTH, VOLCANO_FLOOR, VOLCANO_HEIGHT, VOLCANO_JITTER,
    VOLCANO_RADIUS, VOLCANO_RIBS, VOLCANO_SHIELD_CHANCE, VOLCANO_SPACING, base_ground_flat, salt,
};

/// Whether this thread's land has volcanoes: its pinned answer (`refresh` in the land's callbacks,
/// `set_on` off the game), else the world's setting in the game (`in_game`), else on.
pub static VOLCANOES: weft_sdk::Config<bool> = weft_sdk::Config::named("base:volcanoes");

/// The sites worked out, by grid, seed and cell.
type Sites = HashMap<(u8, u64, i32, i32), Option<Volcano>>;

std::thread_local! {
    static ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// Each grid's sites (`Grid` as the key's first word), worked out once.
    static SITES: RefCell<Sites> = RefCell::new(HashMap::default());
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

/// The kinds: a steep stratovolcano with a deep crater, or a broad, low shield with a pit
/// (`VOLCANO_SHIELD_CHANCE`), both on the volcanoes' sites; a caldera with its lake and island
/// (`CALDERA_*`), and a small cinder cone (`CINDER_*`), each on sites of their own.
pub const STRATO: i32 = 0;
pub const SHIELD: i32 = 1;
pub const CALDERA: i32 = 2;
pub const CINDER: i32 = 3;

/// The three grids of sites, each with its salt, spacing, chance and radius.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Grid {
    Volcanoes,
    Calderas,
    Cinders,
}

impl Grid {
    fn salt(self) -> u64 {
        match self {
            Grid::Volcanoes => salt::VOLCANOES,
            Grid::Calderas => salt::CALDERAS,
            Grid::Cinders => salt::CINDERS,
        }
    }

    /// Spacing, chance and radius (blocks), as the field's `Expr::sites` takes them.
    pub fn sites(self) -> (f64, f64, f64) {
        match self {
            Grid::Volcanoes => (VOLCANO_SPACING, VOLCANO_CHANCE, VOLCANO_RADIUS),
            Grid::Calderas => (CALDERA_SPACING, CALDERA_CHANCE, CALDERA_RADIUS),
            Grid::Cinders => (CINDER_SPACING, CINDER_CHANCE, CINDER_RADIUS),
        }
    }

    /// The widest foot a site of it has (blocks): radius times 1.5 times sqrt(2), and a block.
    fn reach(self) -> i32 {
        (self.sites().2 * 1.5 * 1.4143) as i32 + 1
    }
}

/// A volcano: its middle (blocks), foot radius, height, crater radius (Q4), its crater floor's
/// height (Q4, absolute), the ground at its middle before it (Q4), its kind, its ribs: two
/// angular waves `k` times round, each turned by a phase (cos, sin in Q12), and a caldera's lake's
/// top block (y; 0 for none).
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
    pub lake: i32,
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
    pub fn words(&self) -> [i32; 15] {
        let [k1, c1, s1, k2, c2, s2] = self.ribs;
        [self.x, self.z, self.foot, self.height, self.crater, self.floor, self.ground, self.kind, k1, c1, s1, k2, c2, s2, self.lake]
    }

    /// Whether it has a lava lake and erupts (a stratovolcano or a shield).
    pub fn erupts(&self) -> bool {
        self.kind == STRATO || self.kind == SHIELD
    }

    /// A caldera's island's height over its floor (Q4) at its middle: out of the lake by
    /// `CALDERA_ISLAND_RISE`.
    pub fn island(&self) -> i32 {
        if self.kind != CALDERA || self.lake == 0 { 0 } else { ((self.lake << 4) + 8 + q4(CALDERA_ISLAND_RISE) - self.floor).max(0) }
    }
}

/// The site of cell (`cx`, `cz`) as `fixed::site` places it: its middle and radius (blocks) and
/// its hash, if the cell has one.
fn point(grid: Grid, seed: u32, cx: i32, cz: i32) -> Option<(i32, i32, i32, u32)> {
    let (spacing, chance, radius) = grid.sites();
    let sp = q4(spacing).clamp(16, 512 * 16);
    let h = fixed::hash(seed, cx, 0, cz);
    let h2 = fixed::fmix(h);
    if (h & 4095) as i32 > q12(chance) {
        return None;
    }
    let r = ((q4(radius).clamp(16, 512 * 16) * (2048 + ((h >> 12) & 4095) as i32)) >> 12) >> 4;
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
    site(f, Grid::Volcanoes, cx, cz)
}

/// Cell (`cx`, `cz`) of `grid`'s site, if it has one, worked out once.
pub fn site(f: &fixed::Fields, grid: Grid, cx: i32, cz: i32) -> Option<Volcano> {
    let key = (grid as u8, f.seed, cx, cz);
    if let Some(hit) = SITES.with(|c| c.borrow().get(&key).copied()) {
        return hit;
    }
    let seed = fixed::seed32(f.seed, grid.salt());
    let site = point(grid, seed, cx, cz).and_then(|(x, z, r, h2)| build(f, grid, x, z, r, h2));
    SITES.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 16384 {
            c.clear();
        }
        c.insert(key, site);
    });
    site
}

/// The volcano at a site of `grid` (middle `x`, `z`, radius `r`, blocks; hash `h2`), if the
/// province keeps it.
fn build(f: &fixed::Fields, grid: Grid, x: i32, z: i32, r: i32, h2: u32) -> Option<Volcano> {
    // The foot where the field's `sites` reaches: sqrt(2) radii.
    let foot = r * 16 * 5793 / 4096;
    if !kept(f, x, z, (foot >> 4) * 7 / 10) {
        return None;
    }
    let ground = base_ground_flat(&Here::new(f, x * 16, z * 16));
    if ground < q4((SEA - VOLCANO_DEEPEST) as f64) {
        return None;
    }
    let kind = match grid {
        Grid::Calderas => CALDERA,
        Grid::Cinders => CINDER,
        Grid::Volcanoes => {
            let k = fixed::fmix(h2 ^ 0x701C);
            if (k & 4095) < q12(VOLCANO_SHIELD_CHANCE) as u32 { SHIELD } else { STRATO }
        }
    };
    let (high, wide, (share, most)) = match kind {
        CALDERA => (CALDERA_HEIGHT, CALDERA_CRATER, CALDERA_DEPTH),
        CINDER => (CINDER_HEIGHT, CINDER_CRATER, CINDER_DEPTH),
        k => (VOLCANO_HEIGHT[k as usize], VOLCANO_CRATER[k as usize], VOLCANO_DEPTH[k as usize]),
    };
    // Height from the foot (its steepness), jittered.
    let jitter = ONE - q12(VOLCANO_JITTER) + ((k_bits(h2, 4) as i32 * 2 * q12(VOLCANO_JITTER)) >> 12);
    let height = ((((foot as i64 * q12(high) as i64) >> 12) * jitter as i64) >> 12) as i32;
    let crater = ((foot as i64 * q12(wide) as i64) >> 12) as i32;
    let rim = (height * profile(kind, crater * ONE / foot.max(1))) >> 12;
    let mut depth = q4(most as f64)
        .min(((crater as i64 * q12(share) as i64) >> 12) as i32)
        .max(q4(4.0));
    let mut lake = 0;
    if kind == CALDERA {
        // The floor over the sea (its lake is its own), at least 4 under the rim.
        let lowest = q4((SEA + CALDERA_ABOVE_SEA) as f64);
        depth = depth.min(ground + rim - lowest).max(q4(4.0));
    }
    // The floor at a block's middle, so its top block is the same everywhere and the lava
    // lake on it is level.
    let floor = (((ground + rim - depth) >> 4) << 4) + 8;
    if kind == CALDERA && floor >= q4((SEA + CALDERA_ABOVE_SEA) as f64) {
        // The lake: a share of the drop from the rim, two blocks at least.
        lake = (floor >> 4) + (((ground + rim - floor) * q12(CALDERA_LAKE)) >> 16).max(2);
    }
    let wave = |bits: u32| {
        let a = (bits & 1023) as f64 / 1024.0 * std::f64::consts::TAU;
        (q12(a.cos()), q12(a.sin()))
    };
    let (c1, s1) = wave(k_bits(h2, 16));
    let (c2, s2) = wave(fixed::fmix(h2 ^ 0x2B) >> 4);
    let k1 = 6 + (fixed::fmix(h2 ^ 0x31) % 5) as i32;
    let k2 = k1 + 3 + (fixed::fmix(h2 ^ 0x32) % 4) as i32;
    Some(Volcano { x, z, foot, height, crater, floor, ground, kind, ribs: [k1, c1, s1, k2, c2, s2], lake })
}

/// Every site of the three grids whose foot reaches the square from (`x0`, `z0`) to (`x1`, `z1`)
/// (blocks, inclusive).
pub fn all_in(f: &fixed::Fields, x0: i32, z0: i32, x1: i32, z1: i32) -> Vec<Volcano> {
    let mut out = Vec::new();
    if !on() {
        return out;
    }
    for grid in [Grid::Volcanoes, Grid::Calderas, Grid::Cinders] {
        let sp = grid.sites().0 as i32;
        let reach = grid.reach();
        for cz in div_floor(z0 - reach, sp).0..=div_floor(z1 + reach, sp).0 {
            for cx in div_floor(x0 - reach, sp).0..=div_floor(x1 + reach, sp).0 {
                if let Some(v) = site(f, grid, cx, cz) {
                    let r = (v.foot >> 4) + 2;
                    if v.x + r >= x0 && v.x - r <= x1 && v.z + r >= z0 && v.z - r <= z1 {
                        out.push(v);
                    }
                }
            }
        }
    }
    out
}

/// Twelve bits of a site's hash from `shift`, as a Q12 fraction's numerator.
fn k_bits(h: u32, shift: u32) -> u32 {
    fixed::fmix(h ^ (0x9E37 << shift)) & 4095
}

/// The flank's height over the land (Q12 of the volcano's height) at `s` (Q12 of the foot).
pub fn profile(kind: i32, s: i32) -> i32 {
    let s = s.clamp(0, ONE);
    if kind == CINDER {
        // Straight flanks, as scoria rests.
        return ONE - s;
    }
    if kind == SHIELD || kind == CALDERA {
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
            // A caldera's island: a cone of cinders out of its lake.
            let island = v.island();
            if island > 0 {
                let ri = ((v.crater as i64 * q12(CALDERA_ISLAND) as i64) >> 12) as i32;
                if d < ri {
                    return v.floor + ((island as i64 * (ri - d) as i64) / ri.max(1) as i64) as i32 - base;
                }
            }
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
            // The volcanoes, calderas and cinder cones reaching the cell.
            a.1 = all_in(h.f, cx * sp, cz * sp, cx * sp + sp - 1, cz * sp + sp - 1);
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

/// The top block of a caldera's lake over column (`x`, `z`) (blocks), if one's crater holds it
/// (the column's ground under it is the caller's to compare): the far view's water. Only the
/// calderas' own cells, worked out once each.
pub fn caldera_lake(f: &fixed::Fields, x: i32, z: i32) -> Option<i32> {
    if !on() {
        return None;
    }
    let grid = Grid::Calderas;
    let sp = grid.sites().0 as i32;
    let reach = grid.reach();
    for cz in div_floor(z - reach, sp).0..=div_floor(z + reach, sp).0 {
        for cx in div_floor(x - reach, sp).0..=div_floor(x + reach, sp).0 {
            if let Some(v) = site(f, grid, cx, cz)
                && v.lake != 0
            {
                let (dx, dz) = (x - v.x, z - v.z);
                let rim = (v.crater >> 4) - 1;
                if dx * dx + dz * dz <= rim * rim {
                    return Some(v.lake);
                }
            }
        }
    }
    None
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
