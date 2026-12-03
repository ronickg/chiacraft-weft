//! Banks for the alders' pictures (variety B6, 12-03): per biome, the nearest stretch of river or
//! lake bank to spawn where the riverside scatter keeps most of its sites (`riverside_share` under half, Q12)
//! on 12 or more of the 25 points of a 32-block square, and a testkit camera over it.
//!
//!     cargo run --release -p base_api --example bank_find -- <seed> <radius> <biome>...

use base_api::SEA;
use base_api::land as l;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: u64 = a.first().and_then(|s| s.parse().ok()).unwrap_or(1);
    let radius: i32 = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(3000);
    let f = l::fields(seed);
    for biome in &a[2..] {
        let kept = |x: i32, z: i32| {
            let mut n = 0;
            for dz in -2..=2 {
                for dx in -2..=2 {
                    let (px, pz) = (x + dx * 8, z + dz * 8);
                    n += (l::overworld_biome(&f, px * 16, pz * 16) == biome.as_str() && l::riverside_share(&f, px, pz, 0) < 2048) as i32;
                }
            }
            n
        };
        let mut found = None;
        'rings: for r in (0..=radius).step_by(16) {
            for z in (-r..=r).step_by(16) {
                for x in (-r..=r).step_by(16) {
                    if (x.abs() != r && z.abs() != r) || l::overworld_biome(&f, x * 16, z * 16) != biome.as_str() {
                        continue;
                    }
                    if kept(x, z) >= 12 {
                        found = Some((x, z));
                        break 'rings;
                    }
                }
            }
        }
        let Some((x, z)) = found else {
            println!("# no {biome} bank within {radius} of spawn on seed {seed}");
            continue;
        };
        let g = (l::height(&f, x * 16, z * 16) >> 4).max(SEA);
        println!("# {biome} bank at x {x} z {z} (ground {g})");
        println!("#  over it: chat /tp {x} {} {} / look 0 -30", g + 30, z + 50);
    }
}
