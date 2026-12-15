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

impl Nearby {
    /// One visibility estimate per light for the rain halo. The screen
    /// depth alone cannot tell whether a source outside the view is hidden.
    /// Four six-bit fields fit exactly in the spare f32 of flame_info.
    pub(super) fn mist_occlusion(&self, world: &super::world::ClientWorld, eye: DVec3) -> u32 {
        let mut bits = 0;
        let mut steady = 0;
        let content = crate::content::content();
        let opaque = |p| {
            world.cube(crate::world::cube_of(p)).is_some_and(|cube| {
                cube.light_material(content, crate::world::local_index(p)).dark()
            })
        };
        for i in 0..(self.flickering + self.steady).min(4) {
            // Match local_lamp's merge without moving the flicker rows.
            let slot = if self.steady_mask & (1 << i) != 0 {
                steady += 1;
                FLAMES - self.steady + steady - 1
            } else {
                i - steady
            };
            let [x, y, z, _] = self.rows[slot];
            let rel = DVec3::new(x as f64, y as f64, z as f64);
            if rel.length_squared() >= 16.0 * 16.0 {
                continue;
            }
            // Trace from inside the emitter towards the eye. The eight
            // corners soften the silhouette as the eye passes a wall.
            let lamp = (eye + rel).floor().as_ivec3();
            let mut blocked = 0.0;
            for corner in 0..8 {
                let p = DVec3::new((corner & 1) as f64, ((corner >> 1) & 1) as f64, (corner >> 2) as f64);
                let start = lamp.as_dvec3() + DVec3::splat(0.18) + p * 0.64;
                blocked += obstruction(lamp, start, eye, &opaque);
            }
            bits |= ((blocked * (63.0 / 8.0)).round() as u32) << (6 * i);
        }
        bits
    }
}

// Walk grid crossings rather than stepping at fixed intervals. Ignore
// the emitter itself and taper glancing hits over a tenth of a block.
fn obstruction(mut cell: IVec3, start: DVec3, eye: DVec3, opaque: &impl Fn(IVec3) -> bool) -> f64 {
    let ray = eye - start;
    let step = ray.signum().as_ivec3();
    let stride = DVec3::ONE / ray.abs().max(DVec3::splat(1e-12));
    let boundary = cell + step.max(IVec3::ZERO);
    let mut next = (boundary.as_dvec3() - start).abs() * stride;
    let mut distance = 0.0;
    loop {
        let t = next.min_element();
        if t >= 1.0 {
            break;
        }
        for axis in 0..3 {
            if next[axis] <= t + 1e-10 {
                next[axis] += stride[axis];
                cell[axis] += step[axis];
            }
        }
        if opaque(cell) {
            distance += (next.min_element().min(1.0) - t) * ray.length();
            if distance >= 0.1 {
                return 1.0;
            }
        }
    }
    let x = 10.0 * distance;
    x * x * (3.0 - 2.0 * x)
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
