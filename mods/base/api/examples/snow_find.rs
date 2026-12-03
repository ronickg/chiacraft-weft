//! Spots for the snow's far shots (terrain-wins, 12-02): mountain peaks that cross the lasting snow
//! line in a cold, a temperate and a warm climate, each with two cameras `dist` blocks away (from the
//! south looking north at the sun-facing slopes, from the north looking south at the pole-facing
//! ones), and a desert seen from snowy ground (a far desert must not take the player's winter).
//! Cameras clear the ground under their line of sight by 15 blocks.
//!
//!     cargo run -p base_api --example snow_find -- <seed> [radius] [dist]

use base_api::land::{self as l};
use weft_sdk::noise::fixed::q12;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let seed: u64 = a.first().and_then(|s| s.parse().ok()).unwrap_or(1);
    let radius: i32 = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(8000);
    let dist: i32 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(2000);
    let f = l::fields(seed);
    let ground = |x: i32, z: i32| l::land_height(&f, x * 16, z * 16) >> 4;
    let temp = |x: i32, z: i32| f.temperature(x * 16, z * 16);
    // The highest peak per 1024-block cell, with how far it rises over its snow line.
    let mut peaks: Vec<(i32, i32, i32, i32, i32)> = Vec::new();
    let cell = 1024;
    for cz in (-radius / cell)..(radius / cell) {
        for cx in (-radius / cell)..(radius / cell) {
            let mut best: Option<(i32, i32, i32)> = None;
            for z in (cz * cell..(cz + 1) * cell).step_by(32) {
                for x in (cx * cell..(cx + 1) * cell).step_by(32) {
                    let h = ground(x, z);
                    if best.is_none_or(|b| h > b.2) {
                        best = Some((x, z, h));
                    }
                }
            }
            let (x, z, h) = best.unwrap();
            let t = temp(x, z);
            let over = h - l::snow_line(t);
            if over > 5 && over < 60 {
                peaks.push((x, z, h, t, over));
            }
        }
    }
    let band = |t: i32| {
        if t < q12(l::TAIGA_BELOW) {
            "cold"
        } else if t < q12(0.08) {
            "temperate"
        } else {
            "warm"
        }
    };
    let eye = |px: i32, pz: i32, ph: i32, cx: i32, cz: i32| {
        // Clear the ground along the line by 15 blocks; eye no lower than the peak less 40.
        let mut y = ph - 40;
        for i in 0..=40 {
            let (x, z) = (cx + (px - cx) * i / 40, cz + (pz - cz) * i / 40);
            let g = ground(x, z) + 15;
            if i < 36 {
                y = y.max(g);
            }
        }
        y
    };
    for kind in ["cold", "temperate", "warm"] {
        let mut ps: Vec<_> = peaks.iter().filter(|p| band(p.3) == kind).collect();
        ps.sort_by_key(|p| (p.0 as i64).pow(2) + (p.1 as i64).pow(2));
        for &&(x, z, h, t, over) in ps.iter().take(2) {
            println!(
                "# {kind} peak at {x} {z}, ground {h}, temperature {:.2}, line {} (over by {over}), biome {}",
                t as f64 / 4096.0,
                l::snow_line(t),
                l::overworld_biome(&f, x * 16, z * 16)
            );
            for (name, cz, yaw) in [("south", z + dist, 0), ("north", z - dist, 180)] {
                let y = eye(x, z, h, x, cz);
                let pitch = ((h as f64 * 0.85 - y as f64) / dist as f64)
                    .atan()
                    .to_degrees();
                println!("#   from the {name}: chat /tp {x} {y} {cz}   look {yaw} {pitch:.1}");
            }
        }
    }
    // A desert seen from snowy ground 1.5-3.5 km away.
    let mut done = 0;
    'outer: for r in (0..radius).step_by(256) {
        for i in 0..(r / 64).max(1) {
            let ang = i as f64 * std::f64::consts::TAU / (r / 64).max(1) as f64;
            let (x, z) = ((ang.cos() * r as f64) as i32, (ang.sin() * r as f64) as i32);
            if l::overworld_biome(&f, x * 16, z * 16) != "desert" {
                continue;
            }
            for k in 0..16 {
                let a2 = k as f64 * std::f64::consts::TAU / 16.0;
                for d in [1500, 2500, 3500] {
                    let (cx, cz) = (x + (a2.cos() * d as f64) as i32, z + (a2.sin() * d as f64) as i32);
                    let b = l::overworld_biome(&f, cx * 16, cz * 16);
                    if b == "snowy_plains" || b == "taiga" {
                        let y = eye(x, z, ground(x, z), cx, cz);
                        let yaw = ((x - cx) as f64)
                            .atan2(-(z - cz) as f64)
                            .to_degrees()
                            .rem_euclid(360.0);
                        let pitch = ((ground(x, z) as f64 - y as f64) / d as f64)
                            .atan()
                            .to_degrees();
                        println!("# desert at {x} {z} from {b} {d} blocks away: chat /tp {cx} {y} {cz}   look {yaw:.0} {pitch:.1}");
                        done += 1;
                        if done >= 2 {
                            break 'outer;
                        }
                        continue 'outer;
                    }
                }
            }
        }
    }
}
