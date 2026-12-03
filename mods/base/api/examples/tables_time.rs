//! What the GPU landform's tables cost on the CPU a cube column (`land::gpu::tables`, the near
//! path's "custom" pool with `core:gpu_land`), the erosion off and on, over cube columns where the
//! erosion cuts and over all of a sweep (terrain-wins 12-03: the eroded slopes' load cost).
//!
//!     cargo run --release -p base_api --example tables_time -- <seed> <on|off>
//!
//! Each run times one pass cold (the river network and the tarns' streams are kept once worked
//! out, as a flight meets them new), so compare the arms in fresh processes.

use base_api::land as l;

fn main() {
    let seed = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let arm = std::env::args().nth(2).is_some_and(|a| a == "on");
    let f = l::fields(seed);
    // Cube columns over a 6000-block square, every 5th; those whose centre the erosion cuts.
    l::erosion::set_on(true);
    let all: Vec<(i32, i32)> = (-190..190)
        .step_by(5)
        .flat_map(|z| (-190..190).step_by(5).map(move |x| (x, z)))
        .collect();
    let cut: Vec<(i32, i32)> = all
        .iter()
        .copied()
        .filter(|&(x, z)| l::erosion(&f, (x * 16 + 8) * 16, (z * 16 + 8) * 16) != 0)
        .collect();
    println!("seed {seed}: {} cube columns, {} where the erosion cuts", all.len(), cut.len());
    // With a third argument `rivers`: the river network worked out first, so the cold pass times
    // the rest (the tarns' streams).
    if std::env::args().nth(3).is_some_and(|a| a == "rivers") {
        let r = l::RIVER_REGION * l::RIVER_NODE;
        for rz in -4..4 {
            for rx in -4..4 {
                l::river_region_stats(&f, rx * r, rz * r);
            }
        }
    }
    for (name, set) in [("cut", &cut), ("all", &all)] {
        for on in [arm, arm] {
            l::erosion::set_on(on);
            let mut out = Vec::new();
            let mut words = 0usize;
            let t = std::time::Instant::now();
            for &(x, z) in set.iter() {
                out.clear();
                l::gpu::tables(&f, [x * 16, z * 16, x * 16 + 16, z * 16 + 16], &mut out);
                words += out.len();
            }
            let us = t.elapsed().as_secs_f64() * 1e6 / set.len().max(1) as f64;
            println!(
                "  {name:3} erosion {:3}: {us:8.1} us a cube column ({} words each)",
                if on { "on" } else { "off" },
                words / set.len().max(1)
            );
        }
    }
}
