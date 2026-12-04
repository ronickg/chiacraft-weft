//! Biomes column by column round a point, to see whether an edge follows a chunk line (mc-look's
//! moor-in seam along x 1248, 12-03). One letter per biome, a legend after.
//!
//!     cargo run --release -p base_api --example edge_grid -- <seed> <x0> <z0> <w> <h>

use base_api::land as l;

fn main() {
    let a: Vec<i32> = std::env::args()
        .skip(1)
        .filter_map(|s| s.parse().ok())
        .collect();
    let (seed, x0, z0, w, h) = (a[0] as u64, a[1], a[2], a[3], a[4]);
    let f = l::fields(seed);
    let mut names: Vec<String> = Vec::new();
    for z in (z0..z0 + h).step_by(2) {
        let mut row = format!("{z:6} ");
        for x in x0..x0 + w {
            let (_, b, _) = l::top(&f, x, z);
            let i = names.iter().position(|n| *n == b).unwrap_or_else(|| {
                names.push(b.to_string());
                names.len() - 1
            });
            if x % 16 == 0 {
                row.push('|');
            }
            row.push((b'a' + i as u8) as char);
        }
        println!("{row}");
    }
    for (i, n) in names.iter().enumerate() {
        println!("{} {n}", (b'a' + i as u8) as char);
    }
}
