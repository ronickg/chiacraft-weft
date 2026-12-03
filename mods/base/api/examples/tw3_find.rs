//! Spots for a biome's own winter shots (terrain-wins tw3, 12-02): a camera over a taiga and over
//! snowy plains whose view north (40 to 400 blocks out, 240 across) is all that biome on dry land,
//! 30 blocks over the highest ground in front of it.
//!
//!     cargo run -p base_api --example tw3_find

use base_api::land::{self as l};
fn main() {
    let f = l::fields(1);
    let ground = |x: i32, z: i32| l::land_height(&f, x * 16, z * 16) >> 4;
    for want in ["taiga", "snowy_plains"] {
        let mut best: Option<(i32, i32, i32)> = None;
        for r in (256..6000).step_by(128) {
            let n = (r / 48).max(8);
            for i in 0..n {
                let ang = i as f64 * std::f64::consts::TAU / n as f64;
                let (x, z) = ((ang.cos() * r as f64) as i32, (ang.sin() * r as f64) as i32);
                // The view north of the camera: 40..400 blocks, how much of it is the biome, and dry land.
                let mut hits = 0;
                for d in (40..400).step_by(20) {
                    for dx in [-120, -60, 0, 60, 120] {
                        let (px, pz) = (x + dx * d / 400, z - d);
                        if l::overworld_biome(&f, px * 16, pz * 16) == want && ground(px, pz) > base_api::SEA + 1 {
                            hits += 1;
                        }
                    }
                }
                if best.is_none_or(|b| hits > b.2) {
                    best = Some((x, z, hits));
                }
            }
            if best.is_some_and(|b| b.2 >= 90) {
                break;
            }
        }
        let (x, z, hits) = best.unwrap();
        let mut top = ground(x, z);
        for d in (0..400).step_by(10) {
            top = top.max(ground(x, z - d) - d / 12);
        }
        let y = top + 30;
        let pitch = ((ground(x, z - 200) - y) as f64 / 200.0)
            .atan()
            .to_degrees();
        println!("{want}: {hits}/90 of the view; chat /tp {x} {y} {z}   look 0 {pitch:.1}   (ground {})", ground(x, z));
    }
}
