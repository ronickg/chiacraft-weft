//! What a shot's pixel looks at (terrain-wins, 12-02): casts a ray from a testkit camera (`/tp x y z`,
//! `look <yaw> <pitch>`, a vertical field of view, 1600x900) over `land::height` and prints the
//! column it hits: height, biome, the treeline's and the snow's sums there.
//!
//!     cargo run -p base_api --example tw_ray -- <erosion 0|1> <x> <y> <z> <yaw> <pitch> <fov> <px> <py> [<px> <py> ...]
use base_api::land::{self as l, Here};

fn main() {
    let a: Vec<f64> = std::env::args()
        .skip(1)
        .map(|s| s.parse().unwrap())
        .collect();
    l::erosion::set_on(a[0] != 0.0);
    let f = l::fields(1);
    let (cx, cy, cz, yaw, pitch, fov) = (a[1], a[2] + 1.62, a[3], a[4].to_radians(), a[5].to_radians(), a[6].to_radians());
    let ground = |x: i32, z: i32| l::height(&f, x * 16, z * 16) >> 4;
    for p in a[7..].chunks(2) {
        // Camera space: right, up, forward; yaw 0 looks toward -z, a positive pitch looks up.
        let t = (fov / 2.0).tan();
        let (sx, sy) = ((p[0] / 1600.0 * 2.0 - 1.0) * t * 1600.0 / 900.0, (1.0 - p[1] / 900.0 * 2.0) * t);
        let (fy, fh) = (pitch.sin(), pitch.cos());
        let fwd = [-yaw.sin() * fh, fy, -yaw.cos() * fh];
        let right = [yaw.cos(), 0.0, -yaw.sin()];
        let up = [right[1] * fwd[2] - right[2] * fwd[1], right[2] * fwd[0] - right[0] * fwd[2], right[0] * fwd[1] - right[1] * fwd[0]];
        let d: Vec<f64> = (0..3)
            .map(|i| fwd[i] + right[i] * sx + up[i] * sy)
            .collect();
        let n = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let mut hit = None;
        for s in 1..12000 {
            let r = s as f64 * 0.5;
            let (x, y, z) = (cx + d[0] / n * r, cy + d[1] / n * r, cz + d[2] / n * r);
            let (bx, bz) = (x.floor() as i32, z.floor() as i32);
            if y <= ground(bx, bz) as f64 + 1.0 || y <= base_api::SEA as f64 {
                hit = Some((bx, bz, r));
                break;
            }
        }
        let Some((x, z, r)) = hit else {
            println!("px {:?}: sky", p);
            continue;
        };
        let g = ground(x, z);
        let h = Here::new(&f, x * 16, z * 16);
        println!(
            "px ({}, {}): hits ({x}, {z}) {r:.0} blocks out, ground {g}, biome {}, treeline lowest {}, above_treeline {}, alpine_ground_cold {:.3} (tree {:.3}), snowy {}, temperature {:.3}",
            p[0],
            p[1],
            l::overworld_biome(&f, x * 16, z * 16),
            l::snow_line_lowest() - l::TREELINE_BELOW as i32 - l::ALPINE_REACH,
            l::above_treeline(&h, g),
            l::alpine_ground_cold(&h, g) as f64 / 4096.0,
            l::TREE_COLD,
            l::snowy(&f, x * 16, z * 16, g),
            h.temperature() as f64 / 4096.0,
        );
    }
}
