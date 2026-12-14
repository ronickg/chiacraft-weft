//! chiacraft (living fire, 12-03): the flames near the camera, for the shader pack's flicker.
//!
//! Block light is baked into the meshes, so a pixel knows how much lamp light reaches it but not
//! from which lamp. The pack gets the nearest flames (`Scene::flames`): at a lamp-lit pixel it finds
//! the flames its level came from and flickers it by theirs, each flame on its own noise
//! (`flame_flicker` in `look.wgsl`). Nothing is meshed or lit again: the list is made each frame
//! from the lights the meshes already carry (`Mesh::lights`, bit 29 a flame) and the bodies' warm
//! lights. Ronald, 12-03: "Torches and flames should look like real fire and actually flicker."

use glam::{DVec3, IVec3};
use rustc_hash::FxHashMap;

/// At most this many flames go to the pack (`Scene::flames`): a lit room's few, a village's
/// nearest. Change `look.wgsl`'s `FLAMES` with it.
pub const FLAMES: usize = 32;

/// How far round the camera's cube the cubes' flames are gathered (cubes each way): a torch's
/// light reaches 14 blocks, so pools lit from up to about 2 cubes away are seen near enough to
/// flicker.
const REACH: i32 = 2;

/// A flame's own number, 0..0.96, by its cell: the same every frame, different from its neighbours'.
pub fn seed(p: IVec3) -> f32 {
    let h = (p.x as u32).wrapping_mul(0x9E37_79B1) ^ (p.y as u32).wrapping_mul(0x85EB_CA77) ^ (p.z as u32).wrapping_mul(0xC2B2_AE3D);
    let h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    let h = h ^ (h >> 12);
    (h >> 8) as f32 / (1u32 << 24) as f32 * 0.96
}

/// First the flickering lights as before, then just the steady lamps among
/// the nearest five sources (four local lights plus the fade boundary).
pub struct Nearby {
    pub flickering: usize,
    pub steady: usize,
    pub steady_mask: u32,
    pub rows: [[f32; 4]; FLAMES],
}

pub fn near(lights: [&FxHashMap<IVec3, Vec<u64>>; 2], cam: DVec3) -> Nearby {
    let home = cam.floor().as_ivec3() >> 4;
    let mut found: Vec<(f64, IVec3, u32, bool)> = Vec::new();
    for dz in -REACH..=REACH {
        for dy in -REACH..=REACH {
            for dx in -REACH..=REACH {
                let c = home + IVec3::new(dx, dy, dz);
                for (kind, table) in lights.iter().enumerate() {
                    let Some(list) = table.get(&c) else { continue };
                    for &w in list {
                        let w = w as u32;
                        let steady = w & (1 << 29) == 0;
                        // Only small block lights (bit 24). Body lights have
                        // their own handling, and lava must not fill the list.
                        if steady && (kind != 0 || w & (1 << 24) == 0) {
                            continue;
                        }
                        let p = c * 16 + IVec3::new((w & 15) as i32, (w >> 4 & 15) as i32, (w >> 8 & 15) as i32);
                        let level = (w >> 12 & 15).max(w >> 16 & 15).max(w >> 20 & 15);
                        if level == 0 {
                            continue;
                        }
                        let d = (p.as_dvec3() + 0.5 - cam).length_squared();
                        found.push((d, p, level, steady));
                    }
                }
            }
        }
    }
    // Keep equal-distance cells in a stable order. Prefer the flame
    // when both a body and a block occupy a cell.
    found.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.to_array().cmp(&b.1.to_array())).then(a.3.cmp(&b.3)));
    found.dedup_by_key(|f| f.1);
    let steady_mask = found.iter().take(5).enumerate().fold(0u32, |mask, (i, light)| mask | (u32::from(light.3) << i));
    let steady = steady_mask.count_ones() as usize;
    let mut rows = [[0.0f32; 4]; FLAMES];
    let mut flickering = 0;
    // Reserve only the tail slots we actually need. No steady light
    // enters the prefix that older shader packs animate.
    let mut tail = FLAMES - steady;
    for (_, p, level, fixed) in found {
        let slot = if fixed {
            if tail == FLAMES { continue; }
            tail += 1;
            tail - 1
        } else {
            if flickering == FLAMES - steady { break; }
            flickering += 1;
            flickering - 1
        };
        let rel = p.as_dvec3() + 0.5 - cam;
        rows[slot] = [rel.x as f32, rel.y as f32, rel.z as f32, level as f32 + seed(p)];
    }
    Nearby { flickering, steady, steady_mask, rows }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_stay_in_the_fraction_and_differ() {
        let a = seed(IVec3::new(10, 64, -3));
        let b = seed(IVec3::new(11, 64, -3));
        assert!((0.0..0.97).contains(&a) && (0.0..0.97).contains(&b));
        assert_ne!(a, b);
    }

    #[test]
    fn nearest_flames_first_and_only_flames() {
        let mut cubes: FxHashMap<IVec3, Vec<u64>> = FxHashMap::default();
        // A torch at (2, 3, 4) (flame, level 14), glowstone at (5, 5, 5) (no flame bit).
        let torch = 2 | 3 << 4 | 4 << 8 | 14 << 12 | 12 << 16 | 9 << 20 | 1 << 29;
        let glow = 5 | 5 << 4 | 5 << 8 | 15 << 12 | 15 << 16 | 15 << 20;
        cubes.insert(IVec3::ZERO, vec![torch as u64, glow as u64]);
        let none = FxHashMap::default();
        let Nearby { flickering: n, rows, .. } = near([&cubes, &none], DVec3::new(0.0, 0.0, 0.0));
        assert_eq!(n, 1);
        assert_eq!(rows[0][0], 2.5);
        assert_eq!(rows[0][3].floor(), 14.0);
    }
}
