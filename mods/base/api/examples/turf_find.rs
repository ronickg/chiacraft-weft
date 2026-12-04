//! Turf spots in a biome for close-up pictures (variety C6, 12-03): the nearest points to a centre
//! where a 17-block square round them is all that biome and all soil (`land::top` a ground, not
//! rock, snow or water), so the alpine flowers have somewhere to grow in frame; the alpine shots at
//! the mountains' purest point stood on a bare rock face (al1). Prints testkit lines.
//!
//!     cargo run --release -p base_api --example turf_find -- <seed> <biome> <cx> <cz> <radius> [count]

use base_api::land as l;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: u64 = a.first().and_then(|s| s.parse().ok()).unwrap_or(1);
    let biome = a.get(1).cloned().unwrap_or_else(|| "mountains".into());
    let cx: i32 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
    let cz: i32 = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(0);
    let radius: i32 = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(1500);
    let count: usize = a.get(5).and_then(|s| s.parse().ok()).unwrap_or(3);
    let f = l::fields(seed);
    let soil = |x: i32, z: i32| {
        let (h, b, top) = l::top(&f, x, z);
        (b == biome.as_str() && matches!(top, l::Top::Ground(_))).then_some(h)
    };
    let mut found = Vec::new();
    'rings: for r in (0..=radius).step_by(8) {
        for z in (cz - r..=cz + r).step_by(8) {
            for x in (cx - r..=cx + r).step_by(8) {
                if (x - cx).abs() != r && (z - cz).abs() != r {
                    continue;
                }
                let Some(g) = soil(x, z) else { continue };
                let all = (-4..=4).all(|dz| (-4..=4).all(|dx| soil(x + dx * 2, z + dz * 2).is_some()));
                if !all
                    || found
                        .iter()
                        .any(|&(fx, fz, _): &(i32, i32, i32)| (fx - x).abs() < 64 && (fz - z).abs() < 64)
                {
                    continue;
                }
                found.push((x, z, g));
                if found.len() >= count {
                    break 'rings;
                }
            }
        }
    }
    if found.is_empty() {
        println!("# no all-soil {biome} square within {radius} of {cx} {cz} on seed {seed}");
    }
    for (x, z, g) in found {
        println!(
            "# {biome} turf at x {x} z {z} (ground {g}), {:.0} blocks from {cx} {cz}",
            (((x - cx).pow(2) + (z - cz).pow(2)) as f64).sqrt()
        );
        println!("#  close: chat /tp {x} {} {} / look 0 -30", g + 4, z + 6);
    }
}
