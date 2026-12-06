//! What our integer noise costs and what two exact speedups would save (fast-noise study, 12-05,
//! `reports/fast-noise-study.md`). Research only: the variants here are prototypes, checked to give
//! the very same integers as `weft_noise::fixed`, and nothing in the game uses them.
//!
//! 1. Each primitive alone: `hash`, `perlin2` at a large and a small scale, `fbm` of 3 and 4
//!    octaves, `perlin3` (the caves' node), and `fixed::erode`'s cost for scale.
//! 2. `perlin2` with its three integer divisions per axis replaced by Lemire's exact
//!    multiply-high division (`fastdiv`): same bits, no `udiv`/`sdiv`.
//! 3. `perlin2` with its gradient from two small tables instead of an 8-way `match` (which
//!    mispredicts once neighbouring columns fall in different cells). Same bits.
//! 4. `fbm` over a whole 16 x 16 cube column at once: each lattice cell's four corner hashes
//!    worked out once and shared by every column in it, the fades worked out once per row and per
//!    line. Same bits.
//!
//!     nice -n 15 cargo run --release -p base_api --example noise_profile -- [millions]

use std::hint::black_box;
use std::time::Instant;
use weft_sdk::noise::fixed::{self, ONE, fbm, hash, perlin2, perlin3, seed32};

// --- exact division by an invariant divisor (Lemire, Kaser, Kurz 2019) ---

#[derive(Clone, Copy)]
struct Div {
    d: u32,
    m: u64,
}

impl Div {
    fn new(d: u32) -> Div {
        Div { d, m: (u64::MAX / d as u64).wrapping_add(1) }
    }
    #[inline]
    fn div(self, n: u32) -> u32 {
        if self.d == 1 {
            return n;
        }
        ((self.m as u128 * n as u128) >> 64) as u32
    }
}

/// The offset that makes every Q4 position non-negative before the unsigned division: a multiple
/// of the divisor near 2^30 (Q4 positions of a 30 M-block world stay under 2^29).
#[inline]
fn lattice_fast(p: i32, s: i32, dv: Div, off_cells: i32) -> (i32, i32) {
    let u = (p as i64 + off_cells as i64 * s as i64) as u32;
    let q = dv.div(u);
    let r = u - q * s as u32;
    (q as i32 - off_cells, dv.div(r * 4096) as i32)
}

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

#[inline]
fn grad2(h: u32, x: i32, y: i32) -> i32 {
    match h & 7 {
        0 => x + y,
        1 => x - y,
        2 => -x + y,
        3 => -x - y,
        4 => x,
        5 => -x,
        6 => y,
        _ => -y,
    }
}

/// `grad2` without a branch: the same eight gradients from two tables (x * gx + y * gy).
const GX: [i32; 8] = [1, 1, -1, -1, 1, -1, 0, 0];
const GY: [i32; 8] = [1, -1, 1, -1, 0, 0, 1, -1];

#[inline]
fn grad2_bl(h: u32, x: i32, y: i32) -> i32 {
    let i = (h & 7) as usize;
    x * GX[i] + y * GY[i]
}

/// `fixed::perlin2` with its own divisions and the branchless gradient.
fn perlin2_bl(seed: u32, x: i32, y: i32, scale: i32) -> i32 {
    let s = scale.clamp(1, (1 << 20) - 1);
    let (xi, xr) = fixed::div_floor(x, s);
    let (yi, yr) = fixed::div_floor(y, s);
    let (xf, yf) = (((xr as u32 * 4096) / s as u32) as i32, ((yr as u32 * 4096) / s as u32) as i32);
    let (u, v) = (fade(xf), fade(yf));
    let g = |dx: i32, dy: i32| grad2_bl(hash(seed, xi + dx, yi + dy, 0), xf - dx * ONE, yf - dy * ONE);
    let a = lerp(g(0, 0), g(1, 0), u);
    let b = lerp(g(0, 1), g(1, 1), u);
    (lerp(a, b, v) * 2867) >> 12
}

fn fbm_bl(seed: u32, x: i32, z: i32, scale: i32, octaves: u32) -> i32 {
    let (mut sum, mut norm) = (0i32, 0i32);
    for o in 0..octaves.min(12) {
        let amp = ONE >> o;
        sum += (perlin2_bl(seed.wrapping_add(o * 7919), x, z, (scale >> o).max(1)) * amp) >> 12;
        norm += amp;
    }
    if norm == 0 { 0 } else { sum * ONE / norm }
}

/// A lattice prepared once per call site (scale clamped as `fixed::lattice` clamps it).
#[derive(Clone, Copy)]
struct Lat {
    s: i32,
    dv: Div,
    off: i32,
}

impl Lat {
    fn new(scale: i32) -> Lat {
        let s = scale.clamp(1, (1 << 20) - 1);
        Lat { s, dv: Div::new(s as u32), off: (1 << 30) / s }
    }
}

fn perlin2_fast(seed: u32, x: i32, y: i32, l: Lat) -> i32 {
    let (xi, xf) = lattice_fast(x, l.s, l.dv, l.off);
    let (yi, yf) = lattice_fast(y, l.s, l.dv, l.off);
    let (u, v) = (fade(xf), fade(yf));
    let g = |dx: i32, dy: i32| grad2(hash(seed, xi + dx, yi + dy, 0), xf - dx * ONE, yf - dy * ONE);
    let a = lerp(g(0, 0), g(1, 0), u);
    let b = lerp(g(0, 1), g(1, 1), u);
    (lerp(a, b, v) * 2867) >> 12
}

fn fbm_fast(seed: u32, x: i32, z: i32, lats: &[Lat]) -> i32 {
    let (mut sum, mut norm) = (0i32, 0i32);
    for (o, l) in lats.iter().enumerate() {
        let amp = ONE >> o;
        sum += (perlin2_fast(seed.wrapping_add(o as u32 * 7919), x, z, *l) * amp) >> 12;
        norm += amp;
    }
    if norm == 0 { 0 } else { sum * ONE / norm }
}

fn lats(scale: i32, octaves: u32) -> Vec<Lat> {
    (0..octaves.min(12))
        .map(|o| Lat::new((scale >> o).max(1)))
        .collect()
}

/// `fbm` at the 16 x 16 columns of a cube column (Q4 origin `ox`, `oz`, a block apart), each
/// lattice cell's corner hashes once.
fn fbm_grid16(seed: u32, ox: i32, oz: i32, scale: i32, octaves: u32, out: &mut [i32; 256]) {
    let mut sum = [0i32; 256];
    let mut norm = 0i32;
    for o in 0..octaves.min(12) {
        let amp = ONE >> o;
        let sd = seed.wrapping_add(o * 7919);
        let l = Lat::new((scale >> o).max(1));
        // Per axis: cell and fade, once for 16 positions.
        let mut xs = [(0i32, 0i32, 0i32); 16];
        let mut zs = [(0i32, 0i32, 0i32); 16];
        for i in 0..16 {
            let (c, f) = lattice_fast(ox + i as i32 * 16, l.s, l.dv, l.off);
            xs[i] = (c, f, fade(f));
            let (c, f) = lattice_fast(oz + i as i32 * 16, l.s, l.dv, l.off);
            zs[i] = (c, f, fade(f));
        }
        // Corner hashes per cell touched (a 16-block cube column spans at most 17 cells a side
        // at the finest scale of 1 block, usually 1-2).
        let (cx0, cz0) = (xs[0].0, zs[0].0);
        let nx = (xs[15].0 - cx0 + 2) as usize;
        let nz = (zs[15].0 - cz0 + 2) as usize;
        let mut hs = [0u32; 18 * 18];
        for j in 0..nz {
            for i in 0..nx {
                hs[j * nx + i] = hash(sd, cx0 + i as i32, cz0 + j as i32, 0);
            }
        }
        for (k, &(zc, zf, v)) in zs.iter().enumerate() {
            let j = (zc - cz0) as usize;
            for (i, &(xc, xf, u)) in xs.iter().enumerate() {
                let c = (xc - cx0) as usize;
                let g = |dx: usize, dz: usize| {
                    grad2_bl(hs[(j + dz) * nx + c + dx], xf - dx as i32 * ONE, zf - dz as i32 * ONE)
                };
                let a = lerp(g(0, 0), g(1, 0), u);
                let b = lerp(g(0, 1), g(1, 1), u);
                let p = (lerp(a, b, v) * 2867) >> 12;
                sum[k * 16 + i] += (p * amp) >> 12;
            }
        }
        norm += amp;
    }
    for (o, s) in out.iter_mut().zip(sum) {
        *o = if norm == 0 { 0 } else { s * ONE / norm };
    }
}

fn time(name: &str, n: usize, mut f: impl FnMut(usize) -> i64) -> f64 {
    let mut sum = 0i64;
    let t = Instant::now();
    for i in 0..n {
        sum = sum.wrapping_add(f(i));
    }
    let ns = t.elapsed().as_nanos() as f64 / n as f64;
    println!("  {name:44} {ns:7.2} ns  ({})", black_box(sum) & 0xff);
    ns
}

fn main() {
    let millions: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(4);
    let n = millions * 1_000_000;
    let seed = seed32(1, fixed::salt::HILLS);
    // Positions a block and a bit apart over a wide square (Q4), as columns are asked.
    let pos = |i: usize| -> (i32, i32) {
        let i = i as i32;
        ((i % 4001 - 2000) * 16 * 3 + 5, (i / 4001 % 4001 - 2000) * 16 * 3 + 11)
    };
    println!("{n} calls each, ns a call (a column)");

    println!("primitives:");
    time("hash (4 fmix)", n, |i| hash(seed, i as i32, 7, 0) as i64);
    let p2l = time("perlin2, 1100-block lattice", n, |i| {
        let (x, z) = pos(i);
        perlin2(seed, x, z, 1100 * 16) as i64
    });
    let p2s = time("perlin2, 7-block lattice", n, |i| {
        let (x, z) = pos(i);
        perlin2(seed, x, z, 7 * 16) as i64
    });
    let f3 = time("fbm 3 octaves (temperature)", n, |i| {
        let (x, z) = pos(i);
        fbm(seed, x, z, 1100 * 16, 3) as i64
    });
    let f4 = time("fbm 4 octaves (hills, 60 blocks)", n, |i| {
        let (x, z) = pos(i);
        fbm(seed, x, z, 60 * 16, 4) as i64
    });
    time("perlin3 (one cave field at a node)", n, |i| {
        let (x, z) = pos(i);
        perlin3(seed, x, (i as i32 % 300) * 64, z, 48 * 16, 32 * 16, 48 * 16) as i64
    });

    println!("exact multiply-high division instead of udiv/sdiv:");
    let l_big = Lat::new(1100 * 16);
    let l_small = Lat::new(7 * 16);
    let p2lf = time("perlin2_fast, 1100-block lattice", n, |i| {
        let (x, z) = pos(i);
        perlin2_fast(seed, x, z, l_big) as i64
    });
    let p2sf = time("perlin2_fast, 7-block lattice", n, |i| {
        let (x, z) = pos(i);
        perlin2_fast(seed, x, z, l_small) as i64
    });
    let l3 = lats(1100 * 16, 3);
    let l4 = lats(60 * 16, 4);
    let f3f = time("fbm_fast 3 octaves", n, |i| {
        let (x, z) = pos(i);
        fbm_fast(seed, x, z, &l3) as i64
    });
    let f4f = time("fbm_fast 4 octaves", n, |i| {
        let (x, z) = pos(i);
        fbm_fast(seed, x, z, &l4) as i64
    });

    println!("branchless gradient (tables instead of the match), divisions as now:");
    let p2lb = time("perlin2_bl, 1100-block lattice", n, |i| {
        let (x, z) = pos(i);
        perlin2_bl(seed, x, z, 1100 * 16) as i64
    });
    let p2sb = time("perlin2_bl, 7-block lattice", n, |i| {
        let (x, z) = pos(i);
        perlin2_bl(seed, x, z, 7 * 16) as i64
    });
    let f3b = time("fbm_bl 3 octaves", n, |i| {
        let (x, z) = pos(i);
        fbm_bl(seed, x, z, 1100 * 16, 3) as i64
    });
    let f4b = time("fbm_bl 4 octaves", n, |i| {
        let (x, z) = pos(i);
        fbm_bl(seed, x, z, 60 * 16, 4) as i64
    });
    println!(
        "  branchless: perlin2 {:.2}x (large) {:.2}x (small), fbm3 {:.2}x, fbm4 {:.2}x",
        p2l / p2lb,
        p2s / p2sb,
        f3 / f3b,
        f4 / f4b
    );

    // Same bits: every variant against `fixed` at many positions, scales and signs.
    let mut differ = 0usize;
    for i in 0..2_000_000usize {
        let (x, z) = pos(i * 7919);
        let (x, z) = (x.wrapping_mul(if i % 3 == 0 { -37 } else { 1 }), z + (i as i32 % 97) * 13);
        for s in [16, 17, 7 * 16, 60 * 16 + 3, 1100 * 16, (1 << 20) - 1] {
            differ += (perlin2(seed, x, z, s) != perlin2_fast(seed, x, z, Lat::new(s))) as usize;
        }
        differ += (fbm(seed, x, z, 60 * 16, 4) != fbm_fast(seed, x, z, &l4)) as usize;
        differ += (fbm(seed, x, z, 60 * 16, 4) != fbm_bl(seed, x, z, 60 * 16, 4)) as usize;
        differ += (perlin2(seed, x, z, 7 * 16) != perlin2_bl(seed, x, z, 7 * 16)) as usize;
    }
    println!("  fast and branchless variants differ from fixed at {differ} of 18M points");

    println!("a whole 16 x 16 cube column at once (ns a column):");
    let cols = (n / 256).max(1);
    let corner = |k: usize| -> (i32, i32) {
        let k = k as i32;
        ((k % 701 - 350) * 256 + 3 * 16, (k / 701 % 701 - 350) * 256 + 5 * 16)
    };
    for (name, scale, oct) in [("temperature, 1100 blocks x3", 1100 * 16, 3u32), ("hills, 60 blocks x4", 60 * 16, 4), ("fine, 8 blocks x3", 8 * 16, 3)] {
        let one = {
            let t = Instant::now();
            let mut s = 0i64;
            for k in 0..cols {
                let (ox, oz) = corner(k);
                for j in 0..16 {
                    for i in 0..16 {
                        s += fbm(seed, ox + i * 16, oz + j * 16, scale, oct) as i64;
                    }
                }
            }
            black_box(s);
            t.elapsed().as_nanos() as f64 / (cols * 256) as f64
        };
        let grid = {
            let t = Instant::now();
            let mut s = 0i64;
            let mut out = [0i32; 256];
            for k in 0..cols {
                let (ox, oz) = corner(k);
                fbm_grid16(seed, ox, oz, scale, oct, &mut out);
                s += out.iter().map(|&v| v as i64).sum::<i64>();
            }
            black_box(s);
            t.elapsed().as_nanos() as f64 / (cols * 256) as f64
        };
        let mut bad = 0;
        let mut out = [0i32; 256];
        for k in 0..2000 {
            let (ox, oz) = corner(k * 31);
            let (ox, oz) = if k % 2 == 0 { (-ox - 12345, oz) } else { (ox, -oz - 777) };
            fbm_grid16(seed, ox, oz, scale, oct, &mut out);
            for j in 0..16 {
                for i in 0..16 {
                    bad += (out[j * 16 + i] != fbm(seed, ox + i as i32 * 16, oz + j as i32 * 16, scale, oct)) as usize;
                }
            }
        }
        println!("  {name:30} per column {one:6.2} ns, grid {grid:6.2} ns ({:.1}x), differ at {bad} of 512000", one / grid);
    }

    println!(
        "summary: division swap perlin2 {:.2}x (large) {:.2}x (small), fbm3 {:.2}x, fbm4 {:.2}x",
        p2l / p2lf,
        p2s / p2sf,
        f3 / f3f,
        f4 / f4f
    );
}
