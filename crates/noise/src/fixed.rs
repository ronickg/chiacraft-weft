//! Noise in 32-bit integers only (wrapping arithmetic, shifts, integer division), so the CPU and
//! the GPU compute the same bits: WGSL has neither doubles nor 64-bit integers, and float
//! results may differ between GPUs. The engine's `shaders/terrain.wgsl` is a line-by-line
//! copy; keep them in step (testkit's `gpu_terrain` and `core:terrain_check` compare cubes).
//!
//! Positions are in 1/16 block (`Q4`), noise values, weights and fractions in 1/4096 (`Q12`).

/// What the terrain's noises are salted with, one name each: the CPU uses these and the GPU gets
/// the seeds made from them (`gpu_layout::terrain::SEEDS`).
pub mod salt {
    pub const CONTINENT: u64 = 0x11;
    pub const TEMPERATURE: u64 = 0x22;
    pub const HUMIDITY: u64 = 0x33;
    pub const HILLS: u64 = 0x55;
    pub const MOUNTAINS: u64 = 0x66;
    pub const PLATEAUS: u64 = 0x77;
    pub const CANYONS: u64 = 0x88;
    pub const DUNES: u64 = 0x99;
    pub const CRATERS: u64 = 0xC7A7;
    /// The two noodle cave fields, the cheese caverns and the cavern roof's patches.
    pub const CAVE_A: u64 = 0xC1;
    pub const CAVE_B: u64 = 0xC2;
    pub const CAVERN: u64 = 0xC3;
    pub const CAVERN_ROOF: u64 = 0xC4;
    pub const LAVA: u64 = 0x1A7A;
    /// Cave biome `k` uses `CAVE_BIOME ^ k`.
    pub const CAVE_BIOME: u64 = 0xCB10;
}

/// 1.0 in Q12.
pub const ONE: i32 = 4096;

#[inline]
pub fn fmix(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2_AE35);
    h ^ (h >> 16)
}

#[inline]
pub fn hash(seed: u32, x: i32, y: i32, z: i32) -> u32 {
    fmix(seed ^ fmix(x as u32 ^ fmix(y as u32 ^ fmix(z as u32 ^ 0x27D4_EB2F))))
}

/// A 32-bit seed for one field of a 64-bit world seed.
pub fn seed32(seed: u64, salt: u64) -> u32 {
    let s = seed ^ salt;
    fmix(s as u32 ^ fmix((s >> 32) as u32))
}

/// Floor division and the remainder in `0..d` (`d > 0`).
#[inline]
pub fn div_floor(p: i32, d: i32) -> (i32, i32) {
    let mut q = p / d;
    if p % d != 0 && p < 0 {
        q -= 1;
    }
    (q, p - q * d)
}

/// Cell and Q12 fraction of position `p` (Q4) on a lattice of `scale` (Q4, at most 2^20).
#[inline]
fn lattice(p: i32, scale: i32) -> (i32, i32) {
    let s = scale.clamp(1, (1 << 20) - 1);
    let (cell, r) = div_floor(p, s);
    (cell, ((r as u32 * 4096) / s as u32) as i32)
}

/// Perlin's 6t^5 - 15t^4 + 10t^3 (Q12) in Horner's form, the bracket kept in Q16 and the partial
/// products with 5 and 6 more bits, so no step drops the small t's bits: t^3 first, truncated to
/// Q12, was 0 for every t under 256 and then jumped (the old fade's error up to 10 of 4096 and its
/// steps up to 9, which a mountain range's narrow ramp made a straight 2-3 block cliff along every
/// lattice's 1/16 line, terrain-wins 12-02). Now within 1.1 of the curve, never falling, steps of 2
/// at most; the largest product is 2^30, so `terrain.wgsl` repeats it in 32 bits.
#[inline]
fn fade(t: i32) -> i32 {
    let b = ((t * (t * 6 - 15 * ONE)) >> 8) + ((10 * ONE) << 4);
    let c = (t * b) >> 11;
    let d = (t * c) >> 11;
    (t * d) >> 18
}

#[inline]
fn lerp(a: i32, b: i32, t: i32) -> i32 {
    a + (((b - a) * t) >> 12)
}

// chiacraft (noise-speed): the gradients from small tables instead of a `match`. The same
// integers (`gradients_match_the_cases`), but no jump that mispredicts whenever neighbouring
// columns fall in different lattice cells (`perlin2` on a 7-block lattice 37 -> 15 ns on the Mac,
// `reports/fast-noise-study.md`). `terrain.wgsl` keeps its `switch`: the bits are the same.
const G2X: [i32; 8] = [1, 1, -1, -1, 1, -1, 0, 0];
const G2Y: [i32; 8] = [1, -1, 1, -1, 0, 0, 1, -1];
const G3X: [i32; 12] = [1, -1, 1, -1, 1, -1, 1, -1, 0, 0, 0, 0];
const G3Y: [i32; 12] = [1, 1, -1, -1, 0, 0, 0, 0, 1, -1, 1, -1];
const G3Z: [i32; 12] = [0, 0, 0, 0, 1, 1, -1, -1, 1, 1, -1, -1];

#[inline]
fn grad2(h: u32, x: i32, y: i32) -> i32 {
    let i = (h & 7) as usize;
    x * G2X[i] + y * G2Y[i]
}

#[inline]
fn grad3(h: u32, x: i32, y: i32, z: i32) -> i32 {
    let i = (h % 12) as usize;
    x * G3X[i] + y * G3Y[i] + z * G3Z[i]
}

/// About -1..1 (Q12) at (`x`, `y`) (Q4), `scale` (Q4) per lattice cell.
pub fn perlin2(seed: u32, x: i32, y: i32, scale: i32) -> i32 {
    let (xi, xf) = lattice(x, scale);
    let (yi, yf) = lattice(y, scale);
    let (u, v) = (fade(xf), fade(yf));
    let g = |dx: i32, dy: i32| grad2(hash(seed, xi + dx, yi + dy, 0), xf - dx * ONE, yf - dy * ONE);
    let a = lerp(g(0, 0), g(1, 0), u);
    let b = lerp(g(0, 1), g(1, 1), u);
    (lerp(a, b, v) * 2867) >> 12
}

/// Like `perlin2` in three dimensions, with a scale per axis.
pub fn perlin3(seed: u32, x: i32, y: i32, z: i32, sx: i32, sy: i32, sz: i32) -> i32 {
    let (xi, xf) = lattice(x, sx);
    let (yi, yf) = lattice(y, sy);
    let (zi, zf) = lattice(z, sz);
    let (u, v, w) = (fade(xf), fade(yf), fade(zf));
    let g = |dx: i32, dy: i32, dz: i32| grad3(hash(seed, xi + dx, yi + dy, zi + dz), xf - dx * ONE, yf - dy * ONE, zf - dz * ONE);
    let x00 = lerp(g(0, 0, 0), g(1, 0, 0), u);
    let x10 = lerp(g(0, 1, 0), g(1, 1, 0), u);
    let x01 = lerp(g(0, 0, 1), g(1, 0, 1), u);
    let x11 = lerp(g(0, 1, 1), g(1, 1, 1), u);
    lerp(lerp(x00, x10, v), lerp(x01, x11, v), w)
}

/// Octaves of `perlin2`, each twice as fine and half as strong, about -1..1. Inside a grid scope
/// (`with_grid`) a point of the grid reads the whole grid's values, worked out at once
/// (`fbm_grid`) once the same noise has been asked there a few times: the same integers.
pub fn fbm(seed: u32, x: i32, z: i32, scale: i32, octaves: u32) -> i32 {
    if GRID_ON.with(|g| g.get())
        && let Some(v) = grid::lookup(seed, x, z, scale, octaves)
    {
        return v;
    }
    fbm_point(seed, x, z, scale, octaves)
}

fn fbm_point(seed: u32, x: i32, z: i32, scale: i32, octaves: u32) -> i32 {
    let (mut sum, mut norm) = (0i32, 0i32);
    for o in 0..octaves.min(12) {
        let amp = ONE >> o;
        sum += (perlin2(seed.wrapping_add(o * 7919), x, z, (scale >> o).max(1)) * amp) >> 12;
        norm += amp;
    }
    if norm == 0 { 0 } else { sum * ONE / norm }
}

/// `fbm` at the `nx` x `nz` points (`ox` + `i` * `step`, `oz` + `j` * `step`) (Q4) into `out`
/// (row by row, x fastest): exactly `fbm` at each (`grid_matches_fbm`). Per octave each axis's
/// cells and fades are worked out once, and each lattice cell's corner hashes once where cells
/// hold several points, so a cube column's 16 x 16 cost about a quarter of asking them one by one.
#[allow(clippy::too_many_arguments)]
pub fn fbm_grid(seed: u32, ox: i32, oz: i32, step: i32, nx: usize, nz: usize, scale: i32, octaves: u32, out: &mut [i32]) {
    let n = nx * nz;
    let out = &mut out[..n];
    out.fill(0);
    if n == 0 {
        return;
    }
    let mut norm = 0i32;
    let mut xs = Vec::with_capacity(nx);
    let mut zs = Vec::with_capacity(nz);
    let mut hs: Vec<u32> = Vec::new();
    for o in 0..octaves.min(12) {
        let amp = ONE >> o;
        let sd = seed.wrapping_add(o * 7919);
        let sc = (scale >> o).max(1);
        xs.clear();
        zs.clear();
        for i in 0..nx {
            let (c, f) = lattice(ox.wrapping_add(i as i32 * step), sc);
            xs.push((c, f, fade(f)));
        }
        for j in 0..nz {
            let (c, f) = lattice(oz.wrapping_add(j as i32 * step), sc);
            zs.push((c, f, fade(f)));
        }
        let (cx0, cz0) = (xs[0].0, zs[0].0);
        let w = (xs[nx - 1].0 - cx0) as i64 + 2;
        let h = (zs[nz - 1].0 - cz0) as i64 + 2;
        let table = w > 0 && h > 0 && w * h <= 4 * n as i64;
        if table {
            let w = w as usize;
            hs.clear();
            hs.extend(
                (0..h as i32)
                    .flat_map(|j| (0..w as i32).map(move |i| (i, j)))
                    .map(|(i, j)| hash(sd, cx0 + i, cz0 + j, 0)),
            );
        }
        for (j, &(zc, zf, v)) in zs.iter().enumerate() {
            let row = &mut out[j * nx..(j + 1) * nx];
            for (i, &(xc, xf, u)) in xs.iter().enumerate() {
                let g = |dx: i32, dz: i32| {
                    let hh = if table {
                        hs[((zc - cz0 + dz) as i64 * w + (xc - cx0 + dx) as i64) as usize]
                    } else {
                        hash(sd, xc + dx, zc + dz, 0)
                    };
                    grad2(hh, xf - dx * ONE, zf - dz * ONE)
                };
                let a = lerp(g(0, 0), g(1, 0), u);
                let b = lerp(g(0, 1), g(1, 1), u);
                let p = (lerp(a, b, v) * 2867) >> 12;
                row[i] += (p * amp) >> 12;
            }
        }
        norm += amp;
    }
    for o in out.iter_mut() {
        *o = if norm == 0 { 0 } else { *o * ONE / norm };
    }
}

thread_local! {
    static GRID_ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` with a grid scope over the points (`xs[i]`, `zs[i]`) (Q4) when they lie on a regular
/// lattice that they fill at least half of (a cube column's 256 and its 25 corners, a distant
/// tile's samples): within it `fbm` on that lattice reads whole grids (`fbm_grid`). Off the
/// lattice, or for scattered points, `fbm` works each point out as before. Scopes nest.
pub fn with_grid<R>(xs: &[i32], zs: &[i32], f: impl FnOnce() -> R) -> R {
    match grid::Grid::of(xs, zs) {
        Some(g) => grid::scoped(g, f),
        None => f(),
    }
}

mod grid {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::hash::{BuildHasherDefault, Hasher};

    /// After how many asks at points of the grid a noise is worked out for the whole of it: a
    /// noise only a few columns need (behind a mask) stays per point.
    const FILL_AFTER: u32 = 12;

    #[derive(Default)]
    pub(super) struct Mix(u64);

    impl Hasher for Mix {
        fn finish(&self) -> u64 {
            self.0
        }
        fn write(&mut self, bytes: &[u8]) {
            for &b in bytes {
                self.write_u32(b as u32);
            }
        }
        fn write_u32(&mut self, v: u32) {
            self.0 = (self.0 ^ v as u64)
                .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                .rotate_left(29);
        }
        fn write_i32(&mut self, v: i32) {
            self.write_u32(v as u32);
        }
    }

    enum Slot {
        Asked(u32),
        Done(Box<[i32]>),
    }

    pub(super) struct Grid {
        ox: i32,
        oz: i32,
        step: i32,
        nx: usize,
        nz: usize,
        noises: HashMap<(u32, i32, u32), Slot, BuildHasherDefault<Mix>>,
    }

    fn gcd(mut a: i64, mut b: i64) -> i64 {
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a.abs()
    }

    impl Grid {
        pub(super) fn of(xs: &[i32], zs: &[i32]) -> Option<Grid> {
            if xs.len() < 16 || xs.len() != zs.len() {
                return None;
            }
            let (x0, x1) = (*xs.iter().min()?, *xs.iter().max()?);
            let (z0, z1) = (*zs.iter().min()?, *zs.iter().max()?);
            let mut step = 0i64;
            for (&x, &z) in xs.iter().zip(zs) {
                step = gcd(step, x as i64 - x0 as i64);
                step = gcd(step, z as i64 - z0 as i64);
            }
            if step == 0 || step > 1 << 20 {
                return None;
            }
            let nx = ((x1 as i64 - x0 as i64) / step + 1) as usize;
            let nz = ((z1 as i64 - z0 as i64) / step + 1) as usize;
            if nx.saturating_mul(nz) > 2 * xs.len() {
                return None;
            }
            Some(Grid { ox: x0, oz: z0, step: step as i32, nx, nz, noises: HashMap::default() })
        }

        fn index(&self, x: i32, z: i32) -> Option<usize> {
            let (dx, dz) = (x as i64 - self.ox as i64, z as i64 - self.oz as i64);
            let s = self.step as i64;
            if dx < 0 || dz < 0 || dx % s != 0 || dz % s != 0 {
                return None;
            }
            let (i, j) = ((dx / s) as usize, (dz / s) as usize);
            (i < self.nx && j < self.nz).then_some(j * self.nx + i)
        }
    }

    thread_local! {
        static GRID: RefCell<Option<Grid>> = const { RefCell::new(None) };
    }

    pub(super) fn scoped<R>(g: Grid, f: impl FnOnce() -> R) -> R {
        struct Restore(Option<Grid>, bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                let (old, on) = (self.0.take(), self.1);
                GRID.with(|c| *c.borrow_mut() = old);
                GRID_ON.with(|c| c.set(on));
            }
        }
        let old = GRID.with(|c| c.borrow_mut().replace(g));
        let on = GRID_ON.with(|c| c.replace(true));
        let _restore = Restore(old, on);
        f()
    }

    pub(super) fn lookup(seed: u32, x: i32, z: i32, scale: i32, octaves: u32) -> Option<i32> {
        GRID.with(|c| {
            let mut c = c.borrow_mut();
            let g = c.as_mut()?;
            let i = g.index(x, z)?;
            let (ox, oz, step, nx, nz) = (g.ox, g.oz, g.step, g.nx, g.nz);
            let slot = g
                .noises
                .entry((seed, scale, octaves.min(12)))
                .or_insert(Slot::Asked(0));
            match slot {
                Slot::Done(v) => Some(v[i]),
                Slot::Asked(k) if *k + 1 < FILL_AFTER => {
                    *k += 1;
                    None
                }
                Slot::Asked(_) => {
                    let mut v = vec![0; nx * nz].into_boxed_slice();
                    fbm_grid(seed, ox, oz, step, nx, nz, scale, octaves, &mut v);
                    let out = v[i];
                    *slot = Slot::Done(v);
                    Some(out)
                }
            }
        })
    }
}

/// 0 at `from`, 1 at `to` (Q12), linear in between; `from > to` gives a falling edge.
pub fn ramp(v: i32, from: i32, to: i32) -> i32 {
    if to == from {
        return if v >= to { ONE } else { 0 };
    }
    // Parameters are within +-2^18 (`q12` clamps), so this stays in 32 bits.
    ((v.wrapping_sub(from)).clamp(-(1 << 18), 1 << 18) * ONE / (to - from)).clamp(0, ONE)
}

/// To Q12 (and Q4 below), rounded, for parameters given as decimals; out of range (an open
/// range's infinity) saturates at +-2^18, far past any field.
pub fn q12(v: f64) -> i32 {
    (v * 4096.0)
        .round()
        .clamp(-(1 << 18) as f64, (1 << 18) as f64) as i32
}

pub fn q4(v: f64) -> i32 {
    (v * 16.0).round().clamp(i32::MIN as f64, i32::MAX as f64) as i32
}

/// How wide the continent noise's land and sea are by default (Q4: 900 blocks).
pub const CONTINENT_SCALE: i32 = 900 * 16;

/// The world's noise fields at Q4 positions, Q12 values. A dimension can make its land masses
/// larger or smaller (`continent_scale`, Q4; `abi::terrain_op::CONTINENT_SCALE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fields {
    pub seed: u64,
    pub continent_scale: i32,
}

impl Fields {
    /// The fields of `seed` with the default continent scale.
    pub const fn new(seed: u64) -> Fields {
        Fields { seed, continent_scale: CONTINENT_SCALE }
    }

    /// The fields of `seed` with land masses `continent_scale` (Q4) across.
    pub const fn with_continent_scale(seed: u64, continent_scale: i32) -> Fields {
        Fields { seed, continent_scale }
    }

    pub fn fbm(&self, salt: u64, x: i32, z: i32, scale: i32, octaves: u32) -> i32 {
        fbm(seed32(self.seed, salt), x, z, scale, octaves)
    }

    pub fn ridge(&self, salt: u64, x: i32, z: i32, scale: i32) -> i32 {
        ONE - (self.fbm(salt, x, z, scale, 4) * 2).abs().min(ONE)
    }

    pub fn continent(&self, x: i32, z: i32) -> i32 {
        ((self.fbm(salt::CONTINENT, x, z, self.continent_scale, 4) * 6554) >> 12) + 614
    }

    pub fn temperature(&self, x: i32, z: i32) -> i32 {
        (self.fbm(salt::TEMPERATURE, x, z, 1100 * 16, 3) * 5734) >> 12
    }

    pub fn humidity(&self, x: i32, z: i32) -> i32 {
        (self.fbm(salt::HUMIDITY, x, z, 800 * 16, 3) * 5734) >> 12
    }
}

/// The terrain presets: height (Q4) at (`x`, `z`) (Q4); parameters in Q4 (heights, sizes).
pub mod shape {
    use super::*;

    pub fn continents(f: &Fields, x: i32, z: i32, depth: i32) -> i32 {
        ((f.continent(x, z) * 5 / 2).clamp(-ONE, ONE) * depth) >> 12
    }

    pub fn hills(f: &Fields, x: i32, z: i32, height: i32, size: i32) -> i32 {
        (f.fbm(salt::HILLS, x, z, size, 4) * height) >> 12
    }

    pub fn mountains(f: &Fields, x: i32, z: i32, height: i32, width: i32) -> i32 {
        let r = f.ridge(salt::MOUNTAINS, x, z, width);
        ((((r * r) >> 12) * height) >> 12) + ((f.fbm(salt::HILLS, x, z, 60 * 16, 4) * height) >> 12) / 7
    }

    pub fn plateaus(f: &Fields, x: i32, z: i32, height: i32, size: i32, step: i32) -> i32 {
        let v = (ramp(f.fbm(salt::PLATEAUS, x, z, size, 3), 0, 1024) * height) >> 12;
        let step = step.max(1);
        div_floor(v, step).0 * step
    }

    pub fn canyons(f: &Fields, x: i32, z: i32, depth: i32, width: i32) -> i32 {
        let r = f.ridge(salt::CANYONS, x, z, width.min(1 << 20) * 40);
        -((ramp(r, 3994, ONE) * depth) >> 12)
    }

    pub fn dunes(f: &Fields, x: i32, z: i32, height: i32, wavelength: i32) -> i32 {
        let wl = wavelength.clamp(1, (1 << 18) - 1);
        let warp = (f.fbm(salt::DUNES, x, z, wl * 4, 2) * wl) >> 12;
        let t = div_floor(x + z / 2 + warp, wl).1 * ONE / wl;
        // Gentle windward slope, steep lee side.
        let profile = if t < 3277 { t * ONE / 3277 } else { (ONE - t) * ONE / 819 };
        (profile * height) >> 12
    }

    pub fn craters(f: &Fields, x: i32, z: i32, radius: i32, depth: i32, spacing: i32) -> i32 {
        let sp = spacing.clamp(16, 512 * 16);
        let (cx, cz) = (div_floor(x, sp).0, div_floor(z, sp).0);
        let seed = seed32(f.seed, salt::CRATERS);
        let (bx, bz) = (x >> 4, z >> 4);
        let mut total = 0;
        for dz in -1..=1 {
            for dx in -1..=1 {
                let h = hash(seed, cx + dx, 0, cz + dz);
                let h2 = fmix(h);
                if (h & 4095) as i32 > 2458 {
                    continue;
                }
                // In blocks from here on: squares of Q4 distances overflow 32 bits.
                let r = ((radius.clamp(16, 512 * 16) * (2048 + ((h >> 12) & 4095) as i32)) >> 12) >> 4;
                let r2 = (r * r).max(1);
                let px = ((cx + dx) * sp + (((h2 & 4095) as i32 * sp) >> 12)) >> 4;
                let pz = ((cz + dz) * sp + ((((h2 >> 12) & 4095) as i32 * sp) >> 12)) >> 4;
                let d2 = (bx - px) * (bx - px) + (bz - pz) * (bz - pz);
                if d2 >= r2 * 2 {
                    continue;
                }
                let d = ((d2 as u32 * 4096) / r2 as u32) as i32;
                if d < ONE {
                    total -= ((ONE - d) * depth) >> 12;
                } else if d < 6554 {
                    let rim = (ONE - (d - 5325).abs() * ONE / 1229).max(0);
                    total += ((rim * depth) >> 12) / 4;
                }
            }
        }
        total
    }
}

/// Where `weft_abi::expr::SITE` looks: the square of the distance from (`x`, `z`) (Q4) to the
/// nearest point of the grid cells around, in units of that point's radius (Q12). A cell of
/// `spacing` (Q4) holds one point at a seeded spot with chance `chance` (Q12), and its radius is
/// `radius` (Q4) times 0.5 to 1.5. 8192 where none is within reach.
pub fn site(seed: u32, x: i32, z: i32, spacing: i32, chance: i32, radius: i32) -> i32 {
    let sp = spacing.clamp(16, 512 * 16);
    let (cx, cz) = (div_floor(x, sp).0, div_floor(z, sp).0);
    let (bx, bz) = (x >> 4, z >> 4);
    let mut nearest = 2 * ONE;
    for dz in -1..=1 {
        for dx in -1..=1 {
            let h = hash(seed, cx + dx, 0, cz + dz);
            let h2 = fmix(h);
            if (h & 4095) as i32 > chance {
                continue;
            }
            // In blocks from here on: squares of Q4 distances overflow 32 bits.
            let r = ((radius.clamp(16, 512 * 16) * (2048 + ((h >> 12) & 4095) as i32)) >> 12) >> 4;
            let r2 = (r * r).max(1);
            let px = ((cx + dx) * sp + (((h2 & 4095) as i32 * sp) >> 12)) >> 4;
            let pz = ((cz + dz) * sp + ((((h2 >> 12) & 4095) as i32 * sp) >> 12)) >> 4;
            let d2 = (bx - px) * (bx - px) + (bz - pz) * (bz - pz);
            if d2 >= r2 * 2 {
                continue;
            }
            nearest = nearest.min(((d2 as u32 * 4096) / r2 as u32) as i32);
        }
    }
    nearest
}

fn isqrt(n: u32) -> u32 {
    let mut bit = 1u32 << 30;
    let mut rest = n;
    let mut root = 0u32;
    while bit > rest {
        bit >>= 2;
    }
    while bit != 0 {
        let trial = root + bit;
        if rest >= trial {
            rest -= trial;
            root = (root >> 1) + bit;
        } else {
            root >>= 1;
        }
        bit >>= 2;
    }
    root
}

const SIN_Q: [i32; 257] = [
    0, 25, 50, 75, 101, 126, 151, 176, 201, 226, 251, 276, 301, 326, 351, 376, 401, 426, 451, 476, 501, 526, 551, 576, 601, 626, 651, 675,
    700, 725, 750, 774, 799, 824, 848, 873, 897, 922, 946, 971, 995, 1020, 1044, 1068, 1092, 1117, 1141, 1165, 1189, 1213, 1237, 1261,
    1285, 1309, 1332, 1356, 1380, 1404, 1427, 1451, 1474, 1498, 1521, 1544, 1567, 1591, 1614, 1637, 1660, 1683, 1706, 1729, 1751, 1774,
    1797, 1819, 1842, 1864, 1886, 1909, 1931, 1953, 1975, 1997, 2019, 2041, 2062, 2084, 2106, 2127, 2149, 2170, 2191, 2213, 2234, 2255,
    2276, 2296, 2317, 2338, 2359, 2379, 2399, 2420, 2440, 2460, 2480, 2500, 2520, 2540, 2559, 2579, 2598, 2618, 2637, 2656, 2675, 2694,
    2713, 2732, 2751, 2769, 2788, 2806, 2824, 2843, 2861, 2878, 2896, 2914, 2932, 2949, 2967, 2984, 3001, 3018, 3035, 3052, 3068, 3085,
    3102, 3118, 3134, 3150, 3166, 3182, 3198, 3214, 3229, 3244, 3260, 3275, 3290, 3305, 3320, 3334, 3349, 3363, 3378, 3392, 3406, 3420,
    3433, 3447, 3461, 3474, 3487, 3500, 3513, 3526, 3539, 3551, 3564, 3576, 3588, 3600, 3612, 3624, 3636, 3647, 3659, 3670, 3681, 3692,
    3703, 3713, 3724, 3734, 3745, 3755, 3765, 3775, 3784, 3794, 3803, 3812, 3822, 3831, 3839, 3848, 3857, 3865, 3873, 3881, 3889, 3897,
    3905, 3912, 3920, 3927, 3934, 3941, 3948, 3954, 3961, 3967, 3973, 3979, 3985, 3991, 3996, 4002, 4007, 4012, 4017, 4022, 4027, 4031,
    4036, 4040, 4044, 4048, 4052, 4055, 4059, 4062, 4065, 4068, 4071, 4074, 4076, 4079, 4081, 4083, 4085, 4087, 4088, 4090, 4091, 4092,
    4093, 4094, 4095, 4095, 4096, 4096, 4096,
];

const GAUSS_Q: [i32; 65] = [
    4050, 3772, 3513, 3272, 3046, 2836, 2641, 2458, 2288, 2130, 1982, 1844, 1716, 1597, 1485, 1381, 1284, 1194, 1110, 1031, 958, 890, 827,
    767, 712, 661, 613, 568, 526, 488, 451, 418, 386, 357, 330, 304, 280, 258, 238, 218, 200, 184, 168, 154, 140, 128, 116, 105, 95, 85,
    76, 68, 60, 53, 46, 40, 34, 29, 24, 19, 15, 11, 7, 3, 0,
];

const TAU_Q: i32 = 25736;
const QUARTER: i32 = 6434;
const GAUSS_END: i32 = 9216;

fn sin_quarter(r: i32) -> i32 {
    let pos = r * 256;
    let idx = pos / QUARTER;
    if idx >= 256 {
        return SIN_Q[256];
    }
    let frac = pos - idx * QUARTER;
    SIN_Q[idx as usize] + (SIN_Q[idx as usize + 1] - SIN_Q[idx as usize]) * frac / QUARTER
}

fn sin_cos(angle: i32) -> (i32, i32) {
    let mut a = angle % TAU_Q;
    if a < 0 {
        a += TAU_Q;
    }
    let quad = a / QUARTER;
    let r = a - quad * QUARTER;
    let s = sin_quarter(r);
    let c = sin_quarter(QUARTER - r);
    match quad {
        0 => (s, c),
        1 => (c, -s),
        2 => (-s, -c),
        _ => (-c, s),
    }
}

fn gauss_weight(d2: i32) -> i32 {
    if d2 <= 0 {
        return GAUSS_Q[0];
    }
    if d2 >= GAUSS_END {
        return 0;
    }
    let pos = d2 * 64;
    let idx = (pos / GAUSS_END) as usize;
    let frac = pos - idx as i32 * GAUSS_END;
    GAUSS_Q[idx] + (GAUSS_Q[idx + 1] - GAUSS_Q[idx]) * frac / GAUSS_END
}

fn unit(x: i32, z: i32) -> (i32, i32) {
    let (mut x, mut z) = (x, z);
    let big = x.abs().max(z.abs());
    if big == 0 {
        return (0, 0);
    }
    if big > 16384 {
        let s = big / 16384 + 1;
        x /= s;
        z /= s;
    }
    let len = isqrt((x * x + z * z) as u32) as i32;
    if len < 8 {
        return (0, 0);
    }
    ((x * ONE) / len, (z * ONE) / len)
}

const COL_RELIEF: i32 = 2401;
const PEAK_FACE: i32 = 3773;
const SUMMIT_ISOLATION: i32 = 139;
const FACE_RUN: i32 = 80;

fn range_shape(seed: u32, x: i32, z: i32, width: i32) -> i32 {
    let d = (fbm(seed, x, z, width, 2).abs() * 3).min(ONE);
    let d2 = d * d >> 12;
    let d3 = d2 * d >> 12;
    let crest = (ONE - 3 * d2 + 2 * d3).clamp(0, ONE);
    let along = fbm(seed.wrapping_add(1), x, z, (width * SUMMIT_ISOLATION / FACE_RUN).max(1), 2);
    let span = (along + ONE).clamp(0, ONE * 2) / 2;
    let col = ONE * COL_RELIEF / PEAK_FACE;
    let factor = col + (ONE - col) * span / ONE;
    (crest * factor) >> 12
}

fn ease_out(t: i32) -> i32 {
    let v = ONE - t.clamp(0, ONE);
    ONE - (v * v >> 12)
}

fn smooth_start(t: i32, s: i32) -> i32 {
    let t = t.max(0);
    if s <= 0 {
        return t.min(ONE);
    }
    if t >= s { (t - s / 2).min(ONE) } else { (t * t / s) >> 1 }
}

fn pow_inv_3_2(t: i32) -> i32 {
    let u = ONE - t.clamp(0, ONE);
    let root = isqrt(u as u32 * ONE as u32) as i32;
    ONE - (u * root >> 12)
}

fn stripes(jitter: u32, x: i32, z: i32, cell: i32, dx: i32, dz: i32) -> (i32, i32) {
    if dx == 0 && dz == 0 || cell < 16 {
        return (0, 0);
    }
    let (cx, fx) = div_floor(x, cell);
    let (cz, fz) = div_floor(z, cell);
    let px = fx * ONE / cell;
    let pz = fz * ONE / cell;
    let mut pc = 0i32;
    let mut ps = 0i32;
    let mut ws = 0i32;
    for j in -1..=2 {
        for i in -1..=2 {
            let h = hash(jitter, cx + i, 0, cz + j);
            let rx = (h & 4095) as i32 - 2048;
            let rz = ((h >> 12) & 4095) as i32 - 2048;
            let vx = px - i * ONE - rx;
            let vz = pz - j * ONE - rz;
            let d2 = (vx * vx >> 12) + (vz * vz >> 12);
            let w = gauss_weight(d2);
            if w == 0 {
                continue;
            }
            let across = (vx * -dz + vz * dx) >> 12;
            let (s, c) = sin_cos((across * 7 / 10) * TAU_Q / ONE + QUARTER);
            pc += c * w >> 12;
            ps += s * w >> 12;
            ws += w;
        }
    }
    if ws == 0 {
        return (0, 0);
    }
    let mut ic = (pc * ONE / ws).clamp(-8192, 8192);
    let mut isn = (ps * ONE / ws).clamp(-8192, 8192);
    let mag = isqrt((ic * ic + isn * isn) as u32) as i32;
    if mag >= 8 {
        let target = (mag * 2).min(ONE);
        ic = ic * target / mag;
        isn = isn * target / mag;
    }
    (ic, isn)
}

fn hillside(at: &impl Fn(i32, i32) -> i32, x: i32, z: i32, base: i32, step: i32) -> (i32, i32, i32) {
    let (px, nx) = (at(x + step, z), at(x - step, z));
    let (pz, nz) = (at(x, z + step), at(x, z - step));
    let sx = (px - nx) * ONE / (step * 2);
    let sz = (pz - nz) * ONE / (step * 2);
    let mut drop = 0i32;
    let (mut dx, mut dz) = (0i32, 0i32);
    for (d, ox, oz) in [(base - px, -step, 0), (base - nx, step, 0), (base - pz, 0, -step), (base - nz, 0, step)] {
        if d > drop {
            drop = d;
            dx = ox;
            dz = oz;
        }
    }
    let sided = (drop.max(0) * ONE / step).min(8 * ONE);
    let central = isqrt((sx.abs().min(8 * ONE) as u32).pow(2) + (sz.abs().min(8 * ONE) as u32).pow(2)) as i32;
    let (ux, uz) = if central >= sided / 2 { unit(sx, sz) } else { unit(dx, dz) };
    (ux, uz, central.max(sided))
}

fn eroded(seed: u32, x: i32, z: i32, height: i32, scale: i32, gain: i32, gully: i32) -> i32 {
    let height = height.clamp(0, 4096 * 16);
    let scale = scale.clamp(1, 1 << 16);
    let width = (scale * 200 / 45).clamp(64, (1 << 20) - 1);
    if height == 0 {
        return 0;
    }
    let at = |x: i32, z: i32| range_shape(seed, x, z, width) * height >> 12;
    let base = at(x, z);
    let (ux, uz, slope_len) = hillside(&at, x, z, base, 4 * 16);
    let (mut gx, mut gz) = (ux * 7 / 10, uz * 7 / 10);
    let mut fade = ((base - height / 2) * ONE / (height * 3 / 10).max(1)).clamp(-ONE, ONE);
    let mut mask = ease_out(smooth_start(slope_len, 2048));
    let gain = gain.clamp(0, ONE * 4);
    let gully = gully.clamp(0, ONE * 4);
    let mut cell = (scale * 7 / 10).max(4 * 16);
    let mut strength = (scale * gain) >> 12;
    let mut round_mul = 1i32;
    let mut delta = 0i32;
    let mut magnitude = 0i32;
    for _ in 0..5 {
        let (dirx, dirz) = unit(gx, gz);
        let (c, s) = stripes(seed, x, z, cell, dirx, dirz);
        let faded = (fade * (ONE - mask) + ((c * gully) >> 12) * mask) >> 12;
        delta += faded * strength >> 12;
        magnitude += strength;
        fade = faded;
        let sgn = if s > 0 {
            1
        } else if s < 0 {
            -1
        } else {
            0
        };
        gx += (dirz * sgn * 2830) >> 12;
        gz += (-dirx * sgn * 2830) >> 12;
        let rounding = (c + ONE / 2).clamp(0, ONE) * round_mul / 10;
        let new_mask = ease_out(smooth_start(s.abs() * 5 / 4, rounding * 5 / 4));
        mask = pow_inv_3_2(mask) * new_mask >> 12;
        cell /= 2;
        strength /= 2;
        round_mul *= 2;
        if cell < 2 * 16 {
            break;
        }
    }
    delta -= magnitude * 65 / 100;
    let shore = (8 * 16).min(base);
    (base + delta).max(shore).max(0)
}

pub fn erode(seed: u32, x: i32, z: i32, height: i32, scale: i32, strength: i32, gully: i32) -> i32 {
    let step = 4 * 16;
    let (cx, fx) = div_floor(x, step);
    let (cz, fz) = div_floor(z, step);
    let x0 = cx * step;
    let z0 = cz * step;
    let mut h = [0; 4];
    for i in 0..4i32 {
        h[i as usize] = eroded(seed, x0 + step * (i & 1), z0 + step * (i >> 1), height, scale, strength, gully);
    }
    let a = h[0] * (step - fx) + h[1] * fx;
    let b = h[2] * (step - fx) + h[3] * fx;
    (a * (step - fz) + b * fz) / (step * step)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The gradient tables give what the cases gave (`terrain.wgsl` keeps the cases).
    #[test]
    fn gradients_match_the_cases() {
        let case2 = |h: u32, x: i32, y: i32| match h & 7 {
            0 => x + y,
            1 => x - y,
            2 => -x + y,
            3 => -x - y,
            4 => x,
            5 => -x,
            6 => y,
            _ => -y,
        };
        let case3 = |h: u32, x: i32, y: i32, z: i32| match h % 12 {
            0 => x + y,
            1 => -x + y,
            2 => x - y,
            3 => -x - y,
            4 => x + z,
            5 => -x + z,
            6 => x - z,
            7 => -x - z,
            8 => y + z,
            9 => -y + z,
            10 => y - z,
            _ => -y - z,
        };
        for h in 0..10_000u32 {
            let h = fmix(h);
            for (x, y, z) in [(4096, -3, 77), (-1, 2048, -4096), (0, 0, 1), (123, 456, -789)] {
                assert_eq!(grad2(h, x, y), case2(h, x, y));
                assert_eq!(grad3(h, x, y, z), case3(h, x, y, z));
            }
        }
    }

    /// `fbm_grid` and a grid scope give `fbm` point by point, at block and coarser steps, both
    /// signs, fine and coarse scales.
    #[test]
    fn grid_matches_fbm() {
        let seed = seed32(7, salt::HILLS);
        for (ox, oz, step) in [(-12345, 777, 16), (4096, -65536, 16), (-160_000, 3200, 64 * 16), (31, -17, 3)] {
            for (scale, octaves) in [(16, 3), (7 * 16, 3), (60 * 16, 4), (1100 * 16, 3), ((1 << 20) + 5, 2)] {
                let mut out = vec![0; 17 * 13];
                fbm_grid(seed, ox, oz, step, 17, 13, scale, octaves, &mut out);
                for j in 0..13 {
                    for i in 0..17 {
                        let (x, z) = (ox + i as i32 * step, oz + j as i32 * step);
                        assert_eq!(out[j * 17 + i], fbm_point(seed, x, z, scale, octaves), "{ox} {oz} {step} {scale} {i} {j}");
                    }
                }
                let (xs, zs): (Vec<i32>, Vec<i32>) = (0..17 * 13)
                    .map(|k| (ox + (k % 17) * step, oz + (k / 17) * step))
                    .unzip();
                with_grid(&xs, &zs, || {
                    for _ in 0..2 {
                        for k in 0..xs.len() {
                            assert_eq!(fbm(seed, xs[k], zs[k], scale, octaves), fbm_point(seed, xs[k], zs[k], scale, octaves));
                            // Off the grid: per point.
                            assert_eq!(fbm(seed, xs[k] + 1, zs[k], scale, octaves), fbm_point(seed, xs[k] + 1, zs[k], scale, octaves));
                        }
                    }
                });
            }
        }
    }

    /// The fade runs 0 to 1, never falls back, keeps within 1.5 of Perlin's curve and steps by 2 at
    /// most (the old t^3-first form was 0 under 256, then jumped 9).
    #[test]
    fn fade_is_smooth() {
        assert_eq!(fade(0), 0);
        assert_eq!(fade(ONE), ONE);
        let curve = |t: i32| {
            let u = t as f64 / ONE as f64;
            (6.0 * u.powi(5) - 15.0 * u.powi(4) + 10.0 * u.powi(3)) * ONE as f64
        };
        for t in 0..ONE {
            let step = fade(t + 1) - fade(t);
            assert!((0..=2).contains(&step), "fade steps {step} at {t}");
            assert!((fade(t) as f64 - curve(t)).abs() < 1.5, "fade({t}) = {}", fade(t));
        }
    }
}
