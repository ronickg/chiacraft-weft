//! Ruins near seed's spawn, with the biome and ground at each, nearest first.
//!
//!     cargo run -p base_api --example ruins_find -- <seed> [radius]

use base_api::SEA;
use base_api::land as l;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: u64 = a.first().and_then(|s| s.parse().ok()).unwrap_or(1);
    let r: i32 = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(1500);
    let f = l::fields(seed);
    let [sx, _, sz] = l::spawn(seed);
    // As base's ruins.rs asks it: the ground at the column's block, in sixteenths.
    let dry = |x: i32, z: i32| l::height(&f, x * 16, z * 16) >> 4 >= SEA;
    let first = vitals::ruins::spawn_ruin(seed, [sx, sz], &dry);
    let mut all = vitals::ruins::ruins_near(seed, Some(first), sx, sz, r);
    all.sort_by_key(|q| (q.x - sx).pow(2) + (q.z - sz).pow(2));
    println!("# spawn {sx} {sz}");
    for q in all.iter().take(12) {
        println!(
            "ruin kind {} at {} {}: {} blocks from spawn, {} ground {}",
            q.kind,
            q.x,
            q.z,
            (((q.x - sx).pow(2) + (q.z - sz).pow(2)) as f64)
                .sqrt()
                .round(),
            l::overworld_biome(&f, q.x * 16, q.z * 16),
            l::height(&f, q.x, q.z)
        );
    }
}
