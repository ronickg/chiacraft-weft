//! Spots for the woods' and erosion's far shots (terrain-wins, 12-02): a river through plains or a
//! forest (riverside woods, forest edges), and the hillside the erosion cuts deepest (inland hills,
//! no ranges), each with a camera `dist` blocks south looking north, 60 blocks over the ground.
//!
//!     cargo run -p base_api --example woods_find -- <seed> [radius] [dist]

use base_api::land::{self as l};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: u64 = a.first().and_then(|s| s.parse().ok()).unwrap_or(1);
    let radius: i32 = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(4000);
    let dist: i32 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(400);
    let f = l::fields(seed);
    l::erosion::set_on(true);
    let ground = |x: i32, z: i32| l::height(&f, x * 16, z * 16) >> 4;
    let camera = |what: &str, x: i32, z: i32| {
        let cz = z + dist;
        let mut y = ground(x, z) + 60;
        for i in 0..=20 {
            y = y.max(ground(x, cz - dist * i / 20) + 25);
        }
        let pitch = ((ground(x, z) - y) as f64 / dist as f64)
            .atan()
            .to_degrees();
        println!("# {what} at {x} {z} ({}): chat /tp {x} {y} {cz}   look 0 {pitch:.1}", l::overworld_biome(&f, x * 16, z * 16));
    };
    let mut rivers = 0;
    let mut best: Option<(i32, i32, i32)> = None;
    for r in (256..radius).step_by(192) {
        let n = (r / 48).max(8);
        for i in 0..n {
            let ang = i as f64 * std::f64::consts::TAU / n as f64;
            let (x, z) = ((ang.cos() * r as f64) as i32, (ang.sin() * r as f64) as i32);
            let biome = l::overworld_biome(&f, x * 16, z * 16);
            if rivers < 2
                && matches!(biome, "plains" | "forest" | "birch_forest")
                && let Some(b) = l::bank(&f, x * 16, z * 16)
                && !b.in_water
                && b.wet > 2048
            {
                camera("riverside woods", x, z);
                rivers += 1;
            }
            // The erosion over a 64-block patch.
            let mut cut = 0;
            for k in 0..16 {
                cut += l::erosion(&f, (x + (k % 4) * 16) * 16, (z + (k / 4) * 16) * 16).abs();
            }
            if ground(x, z) > base_api::SEA + 20 && best.is_none_or(|b| cut > b.2) {
                best = Some((x, z, cut));
            }
        }
    }
    if let Some((x, z, cut)) = best {
        camera(&format!("eroded slopes (mean cut {:.1})", cut as f64 / 16.0 / 16.0), x, z);
    }
}
