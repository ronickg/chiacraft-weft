//! Where the frozen biomes' sea-level ice lies near a point (seed 1): columns one block under the
//! sea (`SEA - 1`), whose sea cell the engine's fill turns to ice on dry ground (base's
//! `decor::dry_ice` clears it), and deeper ones, whose ice lies on water and stays. For the
//! `sea_ice` testkit check: `cargo run -p base_api --example ice_spots -- <x> <z> <radius>`.
use base_api::land as l;
fn main() {
    let a: Vec<i32> = std::env::args()
        .skip(1)
        .map(|s| s.parse().unwrap())
        .collect();
    let f = l::fields(1);
    let (mut dry, mut wet) = (Vec::new(), Vec::new());
    for z in a[1] - a[2]..=a[1] + a[2] {
        for x in a[0] - a[2]..=a[0] + a[2] {
            let (h, biome, _) = l::top(&f, x, z);
            if biome != "snowy_plains" || h >= base_api::SEA {
                continue;
            }
            if h == base_api::SEA - 1 { dry.push((x, z)) } else { wet.push((x, z, h)) }
        }
    }
    println!("# dry (ground {}): {}", base_api::SEA - 1, dry.len());
    for (x, z) in dry.iter().take(12) {
        println!("{x} {z}");
    }
    println!("# on water: {}", wet.len());
    wet.sort_by_key(|&(x, z, _)| (x - a[0]).abs() + (z - a[1]).abs());
    for (x, z, h) in wet.iter().take(12) {
        println!("{x} {z} ground {h}");
    }
}
