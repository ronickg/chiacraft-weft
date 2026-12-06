//! noise-speed (12-06): every waterfall cell (256 blocks square) over an area, fresh: how long a
//! cell's search takes and a checksum of what it found (springs and fronts), to compare builds.
//!
//!     nice -n 15 cargo run --release -p base_api --example fall_check -- <seed> <cells a side>

use base_api::land as l;
use std::time::Instant;

fn main() {
    let mut a = std::env::args().skip(1);
    let seed: u64 = a.next().and_then(|s| s.parse().ok()).unwrap_or(1);
    let side: i32 = a.next().and_then(|s| s.parse().ok()).unwrap_or(30);
    let f = l::fields(seed);
    let cell = l::FALL_CELL;
    let (mut found, mut sum) = (0usize, 0i64);
    let t = Instant::now();
    for cz in -side / 2..side - side / 2 {
        for cx in -side / 2..side - side / 2 {
            for w in l::landmarks::waterfalls_near(&f, cx * cell + cell / 2, cz * cell + cell / 2, cell / 2 - 1) {
                found += 1;
                sum = sum.wrapping_mul(31).wrapping_add(
                    (w.spring[0] as i64) * 7
                        + (w.spring[1] as i64) * 13
                        + (w.spring[2] as i64) * 17
                        + (w.front[0] as i64) * 19
                        + w.front[1] as i64,
                );
            }
        }
    }
    let n = (side * side) as f64;
    println!("seed {seed}: {} cells, {:.2} ms a cell fresh, {found} waterfalls ({sum})", side * side, t.elapsed().as_secs_f64() * 1e3 / n);
}
