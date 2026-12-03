//! The near cubes' land as the server's threads ask it: `customs_batch` over every cube column of
//! a square (each column's 16 by 16 points, every `step` blocks), cold, shared out over `threads`
//! threads by turns. Wall time and CPU time a cube column (terrain-wins 12-03: the lake, tarn,
//! crater and karst sites were kept per thread, so each thread worked them out again).
//!
//!     cargo run --release -p base_api --example customs_par -- <seed> <threads> <x> <z> <size> [step]

use base_api::land as l;

fn main() {
    let a: Vec<i32> = std::env::args()
        .skip(1)
        .filter_map(|s| s.parse().ok())
        .collect();
    let (seed, threads, cx, cz, size) = (a[0] as u64, a[1] as usize, a[2], a[3], a[4]);
    let step = a.get(5).copied().unwrap_or(4);
    let cols: Vec<(i32, i32)> = (0..size)
        .flat_map(|j| (0..size).map(move |i| (cx + i, cz + j)))
        .collect();
    let cols = std::sync::Arc::new(cols);
    let t = std::time::Instant::now();
    let (cpu, sum): (u128, i64) = (0..threads)
        .map(|k| {
            let cols = cols.clone();
            std::thread::spawn(move || {
                let f = l::fields(seed);
                l::erosion::set_on(true);
                let t = std::time::Instant::now();
                let (mut xs, mut zs) = (Vec::new(), Vec::new());
                let mut sum = 0i64;
                for &(x, z) in cols.iter().skip(k).step_by(threads) {
                    xs.clear();
                    zs.clear();
                    for bz in (0..16).step_by(step as usize) {
                        for bx in (0..16).step_by(step as usize) {
                            xs.push((x * 16 + bx) * 16);
                            zs.push((z * 16 + bz) * 16);
                        }
                    }
                    let mut out = vec![0; xs.len()];
                    l::customs_batch(&f, &xs, &zs, &mut out);
                    sum += out.iter().map(|&v| v as i64).sum::<i64>();
                }
                (t.elapsed().as_micros(), sum)
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|h| h.join().unwrap())
        .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    let n = cols.len() as f64;
    println!(
        "seed {seed}, {threads} threads, {} cube columns from ({cx}, {cz}), step {step}: wall {:.0} us, CPU {:.0} us a cube column, sum {sum}",
        cols.len(),
        t.elapsed().as_micros() as f64 / n,
        cpu as f64 / n
    );
}
