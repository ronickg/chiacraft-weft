//! Spots deep inside biomes for the variety plan's pictures (terrain-wins, 12-03): per biome, the
//! nearest point to spawn whose 96-block square round it is all that biome (or the purest found),
//! its ground, and testkit lines for two cameras: in the wood (6 over the ground, looking a little
//! down) and over it (60 up, 120 blocks south, looking north and down).
//!
//!     cargo run --release -p base_api --example variety_find -- <seed> <radius> <biome>...

use base_api::SEA;
use base_api::land as l;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: u64 = a.first().and_then(|s| s.parse().ok()).unwrap_or(1);
    let radius: i32 = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(3000);
    let f = l::fields(seed);
    let h = |x: i32, z: i32| l::height(&f, x * 16, z * 16) >> 4;
    for biome in &a[2..] {
        let share = |x: i32, z: i32| {
            let mut n = 0;
            for dz in -4..=4 {
                for dx in -4..=4 {
                    n += (l::overworld_biome(&f, (x + dx * 12) * 16, (z + dz * 12) * 16) == biome.as_str()) as i32;
                }
            }
            n as f64 / 81.0
        };
        let mut best: Option<(f64, i32, i32)> = None;
        'rings: for r in (0..=radius).step_by(32) {
            for z in (-r..=r).step_by(32) {
                for x in (-r..=r).step_by(32) {
                    if x.abs() != r && z.abs() != r {
                        continue;
                    }
                    if l::overworld_biome(&f, x * 16, z * 16) != biome.as_str() {
                        continue;
                    }
                    let s = share(x, z);
                    if best.is_none_or(|b| s > b.0) {
                        best = Some((s, x, z));
                    }
                    if s >= 0.99 {
                        break 'rings;
                    }
                }
            }
        }
        let Some((s, x, z)) = best else {
            println!("# no {biome} within {radius} of spawn on seed {seed}");
            continue;
        };
        let g = h(x, z).max(SEA);
        let far = h(x, z + 120).max(SEA).max(g);
        println!(
            "# {biome} at x {x} z {z} (ground {g}), {:.0} % of its 96-block square, {:.0} blocks from spawn",
            s * 100.0,
            ((x * x + z * z) as f64).sqrt()
        );
        println!("#  in the wood: chat /tp {x} {} {z} / look 180 -12", g + 6);
        println!("#  over it:     chat /tp {x} {} {} / look 0 -25", far + 60, z + 120);
    }
}
