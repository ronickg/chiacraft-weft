//! The GPU landform's tables (`land::gpu::tables`) as a flight asks them: every cube column of a
//! square, cold, shared out over `threads` threads by turns (as the game's pools take them), wall
//! time and CPU time a cube column (terrain-wins 12-03: the reefs' shore grids, kept per thread,
//! were worked out once per thread that met a region).
//!
//!     cargo run --release -p base_api --example tables_par -- <seed> <threads> <x> <z> <size>

use base_api::land as l;

fn main() {
    let a: Vec<i32> = std::env::args()
        .skip(1)
        .filter_map(|s| s.parse().ok())
        .collect();
    let (seed, threads, cx, cz, size) = (a[0] as u64, a[1] as usize, a[2], a[3], a[4]);
    let cols: Vec<(i32, i32)> = (0..size)
        .flat_map(|j| (0..size).map(move |i| (cx + i, cz + j)))
        .collect();
    let cols = std::sync::Arc::new(cols);
    let t = std::time::Instant::now();
    let cpu: u128 = (0..threads)
        .map(|k| {
            let cols = cols.clone();
            std::thread::spawn(move || {
                let f = l::fields(seed);
                l::erosion::set_on(true);
                let t = std::time::Instant::now();
                let mut out = Vec::new();
                for &(x, z) in cols.iter().skip(k).step_by(threads) {
                    out.clear();
                    l::gpu::tables(&f, [x * 16, z * 16, x * 16 + 16, z * 16 + 16], &mut out);
                }
                t.elapsed().as_micros()
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|h| h.join().unwrap())
        .sum();
    let n = cols.len() as f64;
    println!(
        "seed {seed}, {threads} threads, {} cube columns from ({cx}, {cz}): wall {:.0} us, CPU {:.0} us a cube column",
        cols.len(),
        t.elapsed().as_micros() as f64 / n,
        cpu as f64 / n
    );
}
