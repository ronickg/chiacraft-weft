//! noise-speed (12-05): base's custom heights asked a set at a time (`customs_batch`, inside a
//! grid scope) against one point a call (`customs`): every point must be the same, and how much
//! faster the batch is, for near cube columns (256 columns and the 25 corners) and distant tiles
//! (34 x 34 samples, levels 0-6). Sites and river regions are worked out in a first pass, so both
//! timed passes read the same kept caches.
//!
//!     nice -n 15 cargo run --release -p base_api --example grid_check -- <seed> <sets>

use base_api::land as l;
use std::time::Instant;

const SIDE: i32 = 34;

type Sets = Vec<(Vec<i32>, Vec<i32>)>;

fn tile_points(ox: i32, oz: i32, level: u32) -> (Vec<i32>, Vec<i32>) {
    let s = 1 << level;
    (0..SIDE * SIDE)
        .map(|k| (((ox + (k % SIDE - 1) * s + s / 2) * 16), ((oz + (k / SIDE - 1) * s + s / 2) * 16)))
        .unzip()
}

fn column_points(cx: i32, cz: i32) -> (Vec<i32>, Vec<i32>) {
    let (ox, oz) = (cx * 16, cz * 16);
    (0..281)
        .map(|ci| if ci < 256 { (ox + ci % 16, oz + ci / 16) } else { (ox + (ci - 256) % 5 * 4, oz + (ci - 256) / 5 * 4) })
        .map(|(x, z)| (x * 16, z * 16))
        .unzip()
}

fn main() {
    let mut a = std::env::args().skip(1);
    let seed: u64 = a.next().and_then(|s| s.parse().ok()).unwrap_or(1);
    let sets: i32 = a.next().and_then(|s| s.parse().ok()).unwrap_or(400);
    let f = l::fields(seed);
    l::erosion::set_on(true);
    let mut groups: Vec<(String, Sets)> = Vec::new();
    // Cube columns scattered over a 12,000-block square (hills, ranges, coasts, rivers).
    groups.push((
        "cube column".into(),
        (0..sets)
            .map(|i| column_points((i * 7919 % 751) - 375, (i * 104_729 % 743) - 371))
            .collect(),
    ));
    for level in 0..=6u32 {
        let span = 32 << level;
        groups.push((
            format!("tile L{level}"),
            (0..(sets / 8).max(4))
                .map(|i| tile_points(((i * 7919 % 97) - 48) * span, ((i * 104_729 % 89) - 44) * span, level))
                .collect(),
        ));
    }
    let (mut points, mut differ) = (0usize, 0usize);
    let mut sum = 0i64;
    for (name, sets) in &groups {
        // Keep the sites and river regions first.
        for (xs, zs) in sets {
            for k in 0..xs.len() {
                sum += l::customs(&f, xs[k], zs[k]) as i64;
            }
        }
        let (mut one, mut batch) = (0f64, 0f64);
        let mut n = 0usize;
        for round in 0..2 {
            for (xs, zs) in sets {
                let mut out = vec![0; xs.len()];
                let run_batch = |out: &mut Vec<i32>| {
                    let t = Instant::now();
                    l::customs_batch(&f, xs, zs, out);
                    t.elapsed().as_secs_f64()
                };
                let run_one = |out: &mut Vec<i32>| {
                    let t = Instant::now();
                    for k in 0..xs.len() {
                        out[k] = l::customs(&f, xs[k], zs[k]);
                    }
                    t.elapsed().as_secs_f64()
                };
                let mut single = vec![0; xs.len()];
                // Alternate which goes first, so neither always meets warmer caches.
                if round == 0 {
                    one += run_one(&mut single);
                    batch += run_batch(&mut out);
                } else {
                    batch += run_batch(&mut out);
                    one += run_one(&mut single);
                }
                differ += out.iter().zip(&single).filter(|(a, b)| a != b).count();
                points += xs.len();
                n += xs.len();
                sum += out.iter().map(|&v| v as i64).sum::<i64>();
            }
        }
        println!(
            "  {name:12} one by one {:6.0} ns a point, batch {:6.0} ns ({:.2}x)",
            one * 1e9 / n as f64,
            batch * 1e9 / n as f64,
            one / batch
        );
    }
    println!("seed {seed}: {points} points compared, {differ} differ ({sum})");
    assert_eq!(differ, 0, "customs_batch differs from customs");
}
