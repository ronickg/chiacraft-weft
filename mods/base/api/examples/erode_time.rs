//! What the erosion filter costs on the CPU a column (`land::erosion`), where it cuts and over a
//! cube column's 256 + 25 points as `customs_batch` asks them (terrain-wins 12-03: the built-in
//! server's CPU terrain pays it on every cube). Repeats `<passes>` times for a profiler.
//!
//!     cargo run --release -p base_api --example erode_time -- <seed> <passes>

use base_api::land as l;

fn main() {
    let mut a = std::env::args().skip(1);
    let seed = a.next().and_then(|s| s.parse().ok()).unwrap_or(1);
    let passes: usize = a.next().and_then(|s| s.parse().ok()).unwrap_or(5);
    let f = l::fields(seed);
    l::erosion::set_on(true);
    // Cube columns whose centre the erosion cuts, over a 6000-block square.
    let cols: Vec<(i32, i32)> = (-190..190)
        .step_by(3)
        .flat_map(|z| (-190..190).step_by(3).map(move |x| (x, z)))
        .filter(|&(x, z)| l::erosion(&f, (x * 16 + 8) * 16, (z * 16 + 8) * 16) != 0)
        .collect();
    let (mut xs, mut zs) = (Vec::new(), Vec::new());
    for &(cx, cz) in &cols {
        for ci in 0..281 {
            let (x, z) = if ci < 256 {
                (cx * 16 + ci % 16, cz * 16 + ci / 16)
            } else {
                (cx * 16 + (ci - 256) % 5 * 4, cz * 16 + (ci - 256) / 5 * 4)
            };
            xs.push(x * 16);
            zs.push(z * 16);
        }
    }
    let mut sum = 0i64;
    for pass in 0..passes {
        let t = std::time::Instant::now();
        for (&x, &z) in xs.iter().zip(&zs) {
            sum += l::erosion(&f, x, z) as i64;
        }
        let ns = t.elapsed().as_nanos() as f64 / xs.len() as f64;
        println!(
            "pass {pass}: {} cube columns, {ns:.0} ns a point (erosion with its ground), {:.0} us a cube column",
            cols.len(),
            ns * 281.0 / 1000.0
        );
    }
    println!("checksum {sum}");
}
