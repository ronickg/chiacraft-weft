//! feat7-speed (12-06): tarn water's asks (`base:decoration/7`, the biggest feature total in the
//! 5090 join after noise-speed) over an area, as the decoration makes them: each cube column's
//! highest tarn near (`tarns_near`, 8 + 2 cells round its middle) and, where it has one, each of its
//! 256 columns' water level (`tarn_level`, else `stream_bed` + 1). How long they take on `threads`
//! fresh workers each taking every `threads`-th cube column (as the engine's workers do), then on
//! one more thread, and a checksum of every answer, to compare builds.
//!
//!     nice -n 15 cargo run --release -p base_api --example tarn_check -- <seed> <x> <z> <cube columns a side> <threads>

use base_api::land as l;
use std::time::Instant;

fn cube_column(f: &weft_sdk::noise::fixed::Fields, ox: i32, oz: i32) -> (bool, i64) {
    let top = l::tarns_near(f, ox + 8, oz + 8, 8 + 2 * l::TARN_CELL)
        .iter()
        .map(|t| t.3)
        .max();
    let Some(top) = top else { return (false, 0) };
    let mut sum = top as i64;
    for i in 0..256 {
        let (x, z) = (ox + i % 16, oz + i / 16);
        let level = l::tarn_level(f, x, z).or_else(|| l::stream_bed(f, x, z).map(|b| b + 1));
        sum = sum
            .wrapping_mul(31)
            .wrapping_add(level.map_or(-7, |v| v as i64));
    }
    (true, sum)
}

fn main() {
    let mut a = std::env::args().skip(1);
    let seed: u64 = a.next().and_then(|s| s.parse().ok()).unwrap_or(1);
    let cx: i32 = a.next().and_then(|s| s.parse().ok()).unwrap_or(-4232);
    let cz: i32 = a.next().and_then(|s| s.parse().ok()).unwrap_or(-392);
    let side: i32 = a.next().and_then(|s| s.parse().ok()).unwrap_or(64);
    let threads: usize = a.next().and_then(|s| s.parse().ok()).unwrap_or(14);
    let cols: std::sync::Arc<Vec<(i32, i32)>> = (0..side * side)
        .map(|k| ((cx >> 4) + k % side - side / 2, (cz >> 4) + k / side - side / 2))
        .map(|(x, z)| (x * 16, z * 16))
        .collect::<Vec<_>>()
        .into();
    let all = move |part: usize, of: usize| {
        let f = l::fields(seed);
        let (mut near, mut sum) = (0usize, 0i64);
        for (k, &(ox, oz)) in cols.iter().enumerate() {
            if k % of != part {
                continue;
            }
            let (n, s) = cube_column(&f, ox, oz);
            near += n as usize;
            sum = sum.wrapping_add(s.wrapping_mul(k as i64 + 1));
        }
        (near, sum)
    };
    // The workers first, fresh (a build that keeps cells for every worker would otherwise find
    // them all made by the one thread), then one more thread after them.
    let n = (side * side) as f64;
    let t = Instant::now();
    let parts: Vec<_> = (0..threads)
        .map(|p| {
            let all = all.clone();
            std::thread::spawn(move || {
                let t = Instant::now();
                let r = all(p, threads);
                (r, t.elapsed().as_secs_f64())
            })
        })
        .collect();
    let (mut near, mut sum, mut busy) = (0usize, 0i64, 0.0);
    for p in parts {
        let ((n, s), b) = p.join().unwrap();
        near += n;
        sum = sum.wrapping_add(s);
        busy += b;
    }
    let wall = t.elapsed().as_secs_f64();
    let t = Instant::now();
    let (near1, sum1) = std::thread::spawn(move || all(0, 1)).join().unwrap();
    println!(
        "seed {seed} at ({cx}, {cz}): {} cube columns, {near} with a tarn near ({sum}); {threads} fresh threads {:.1} us a cube column of busy time, {:.0} ms wall; one thread after them {:.1} us{}",
        side * side,
        busy * 1e6 / n,
        wall * 1e3,
        t.elapsed().as_secs_f64() * 1e6 / n,
        if (near1, sum1) == (near, sum) { "" } else { " DIFFERS" }
    );
}
