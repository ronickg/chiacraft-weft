//! What base's custom heights (`land::customs`, one call a point) cost a distant tile and a near
//! cube column, along popCg's 20x leg (z near 0, x 1145 down to -3475), first fresh (sites and
//! river regions not yet kept) then again; and whether `customs_batch` gives the same heights.
//! lod-ab (far-g4a, 11-30): G4a's measure, `reports/fast-flight-gpu.md`.
//!
//!     cargo run --release -p base_api --example customs_time -- <seed>

use base_api::land as l;
use std::time::Instant;

/// A tile's samples (`layout::lod`: 34 x 34, a border of one, at the middle of each cell).
const SIDE: i32 = 34;
const BORDER: i32 = 1;

fn tile_points(ox: i32, oz: i32, level: u32) -> (Vec<i32>, Vec<i32>) {
    let s = 1 << level;
    let (mut xs, mut zs) = (Vec::new(), Vec::new());
    for k in 0..SIDE * SIDE {
        xs.push((ox + (k % SIDE - BORDER) * s + s / 2) * 16);
        zs.push((oz + (k / SIDE - BORDER) * s + s / 2) * 16);
    }
    (xs, zs)
}

fn column_points(cx: i32, cz: i32) -> (Vec<i32>, Vec<i32>) {
    let (ox, oz) = (cx * 16, cz * 16);
    let (mut xs, mut zs) = (Vec::new(), Vec::new());
    for ci in 0..281 {
        let (x, z) = if ci < 256 { (ox + ci % 16, oz + ci / 16) } else { (ox + (ci - 256) % 5 * 4, oz + (ci - 256) / 5 * 4) };
        xs.push(x * 16);
        zs.push(z * 16);
    }
    (xs, zs)
}

fn main() {
    let seed = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let f = l::fields(seed);
    let mut differ = 0usize;
    let mut sum = 0i64;
    let mut run = |name: &str, sets: &[(Vec<i32>, Vec<i32>)]| {
        for pass in ["fresh", "again"] {
            let mut ms = Vec::new();
            for (xs, zs) in sets {
                let t = Instant::now();
                for i in 0..xs.len() {
                    sum += l::customs(&f, xs[i], zs[i]) as i64;
                }
                ms.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            ms.sort_by(f64::total_cmp);
            let mean = ms.iter().sum::<f64>() / ms.len() as f64;
            println!(
                "  {name:12} {pass}: {:.2} ms mean, p50 {:.2}, p95 {:.2}, max {:.2} ({} sets, {:.0} ns a point)",
                mean,
                ms[ms.len() / 2],
                ms[((ms.len() - 1) as f64 * 0.95).round() as usize],
                ms[ms.len() - 1],
                ms.len(),
                mean * 1e6 / sets[0].0.len() as f64
            );
        }
        for (xs, zs) in sets {
            let mut out = vec![0; xs.len()];
            l::customs_batch(&f, xs, zs, &mut out);
            differ += (0..xs.len())
                .filter(|&i| out[i] != l::customs(&f, xs[i], zs[i]))
                .count();
        }
    };
    println!("seed {seed}: custom heights along z near 0, x 1145 to -3475");
    for level in 0..=6u32 {
        let span = 32 << level;
        let sets: Vec<_> = (0..24i32)
            .map(|i| (1145 - i * 4620 / 24).div_euclid(span) * span)
            .map(|x| tile_points(x, -span / 2, level))
            .collect();
        run(&format!("tile L{level}"), &sets);
    }
    let sets: Vec<_> = (0..64i32)
        .map(|i| column_points((1145 - i * 4620 / 64).div_euclid(16), 3))
        .collect();
    run("cube column", &sets);
    println!("batch differs at {differ} points ({sum})");
}
