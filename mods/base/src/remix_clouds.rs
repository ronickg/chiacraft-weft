//! RTX Remix's procedural cloud shapes, for `base:look_remix_clouds` (look.wgsl `remix_clouds`).
//!
//! A port of `CloudMeshGenerator` (the density field each palette mesh is marched from) and the
//! palette seeding of `CloudRenderer` in RTX Remix for Minecraft
//! (<https://github.com/NVIDIAGameWorks/rtx-remix-minecraft> at 7d2ba9f, Apache License 2.0; see the
//! shader pack's NOTICE). Changed: written in Rust; the field is kept as a volume for the shader to
//! sample (its zero crossing is the mod's marching-cubes surface, iso 0.12 already taken off)
//! instead of being meshed.
//!
//! The 32 palette volumes are laid out for one 2D R8 texture: each volume's 45 y slices (69 x 61
//! texels, x across, z down) side by side, the 32 volumes one under another (3105 x 1952 texels,
//! about 6 MB). A texel holds the density d as `(d * 2 + 0.5) * 255`, so 127.5 is the surface and
//! ±0.25 around it keeps its precision.

pub const GRID_X: usize = 69;
pub const GRID_Y: usize = 45;
pub const GRID_Z: usize = 61;
pub const ORIGIN: [f32; 3] = [-51.0, -22.5, -45.0];
pub const STEP: [f32; 3] = [1.5, 1.25, 1.5];
pub const PALETTE_SIZE: usize = 32;
pub const ATLAS_W: usize = GRID_X * GRID_Y;
pub const ATLAS_H: usize = GRID_Z * PALETTE_SIZE;

const PALETTE_SEED: u64 = 0x434C_4F55_4450_5546;
const MAX_GROWTH_CELLS: usize = 128;
const COVERAGE_RADIUS: [f32; 3] = [14.0, 8.5, 14.0];
const COVERAGE_BLUR_PASSES: usize = 3;
const BASE_NOISE_SCALE: f32 = 26.0;
const BASE_WORLEY_SCALE: f32 = 18.0;
const DETAIL_WORLEY_SCALE: f32 = 7.0;
const ISO_LEVEL: f32 = 0.12;
const GROWTH_STEP: [f32; 3] = [4.5, 3.5, 4.5];
const MIN_CELL: [i32; 3] = [-9, -4, -8];
const MAX_CELL: [i32; 3] = [9, 7, 8];
const N: usize = GRID_X * GRID_Y * GRID_Z;

/// `CloudPlacement.mix` (splitmix64's finaliser).
pub fn mix(mut v: u64) -> u64 {
    v ^= v >> 30;
    v = v.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    v ^= v >> 27;
    v = v.wrapping_mul(0x94d0_49bb_1331_11eb);
    v ^ (v >> 31)
}

/// `CloudRenderer.paletteIndex`: which palette shape a placed cloud of `seed` draws.
pub fn palette_index(seed: u64) -> usize {
    (mix(seed.wrapping_add(5)) % PALETTE_SIZE as u64) as usize
}

/// The seed of palette entry `i` (`CloudRenderer.schedulePaletteGeneration`).
pub fn palette_seed(i: usize) -> u64 {
    mix(PALETTE_SEED.wrapping_add(i as u64))
}

fn index(x: usize, y: usize, z: usize) -> usize {
    (z * GRID_Y + y) * GRID_X + x
}
fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}
fn smoothstep(low: f32, high: f32, v: f32) -> f32 {
    let t = clamp01((v - low) / (high - low));
    t * t * (3.0 - 2.0 * t)
}
fn smooth(v: f32) -> f32 {
    v * v * (3.0 - 2.0 * v)
}
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn remap01(v: f32, low: f32, high: f32) -> f32 {
    clamp01((v - low) / (high - low).max(1.0e-5))
}
fn grid_index(value: f32, axis: usize, size: usize) -> usize {
    (((value - ORIGIN[axis]) / STEP[axis]).floor() as i64).clamp(0, size as i64 - 1) as usize
}

struct Workspace {
    density: Vec<f32>,
    coverage: Vec<f32>,
    scratch: Vec<f32>,
    cells: Vec<[i32; 3]>,
    random_state: u64,
    noise_seed: u64,
}

impl Workspace {
    fn new() -> Self {
        Workspace {
            density: vec![0.0; N],
            coverage: vec![0.0; N],
            scratch: vec![0.0; N],
            cells: Vec::with_capacity(MAX_GROWTH_CELLS),
            random_state: 0,
            noise_seed: 0,
        }
    }

    fn next_long(&mut self) -> u64 {
        self.random_state = self.random_state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        mix(self.random_state)
    }
    fn next_int(&mut self, bound: i32) -> i32 {
        ((self.next_long() & 0x7fff_ffff) as i32) % bound
    }
    fn next_float(&mut self) -> f32 {
        (self.next_long() >> 40) as f32 * (1.0 / (1u64 << 24) as f32)
    }
    fn signed_float(&mut self) -> f32 {
        self.next_float() * 2.0 - 1.0
    }

    fn configure(&mut self, seed: u64) {
        self.random_state = seed;
        self.noise_seed = mix(seed ^ 0x5741_5250_4E4F_4953);
        let growth = 80 + self.next_int(33) as usize;
        self.cells.clear();
        for c in [[0, 0, 0], [-1, 0, 0], [1, 0, 0], [0, 0, -1], [0, 0, 1], [0, 1, 0], [0, -1, 0]] {
            self.cells.push(c);
        }
        for i in self.cells.len()..growth {
            self.grow_cell(i);
        }
        self.coverage.fill(0.0);
        for i in 0..growth {
            let c = self.cells[i];
            // Java evaluates the arguments left to right: x's jitter first.
            let x = c[0] as f32 * GROWTH_STEP[0] + self.signed_float();
            let y = c[1] as f32 * GROWTH_STEP[1] + self.signed_float() * 0.75;
            let z = c[2] as f32 * GROWTH_STEP[2] + self.signed_float();
            self.splat([x, y, z]);
        }
        for _ in 0..COVERAGE_BLUR_PASSES {
            self.blur();
        }
    }

    fn grow_cell(&mut self, index: usize) {
        for _ in 0..128 {
            let recent = index.min(16) as i32;
            let parent =
                if self.next_float() < 0.35 { index as i32 - 1 - self.next_int(recent) } else { self.next_int(index as i32) } as usize;
            let mut c = self.cells[parent];
            let v = self.next_int(100);
            match v {
                0..=17 => c[0] -= 1,
                18..=35 => c[0] += 1,
                36..=53 => c[2] -= 1,
                54..=71 => c[2] += 1,
                72..=91 => c[1] += 1,
                _ => c[1] -= 1,
            }
            let inside = (0..3).all(|a| c[a] >= MIN_CELL[a] && c[a] <= MAX_CELL[a]);
            if inside && !self.cells[..index].contains(&c) {
                self.cells.push(c);
                return;
            }
        }
        panic!("cloud growth exhausted its lattice");
    }

    fn splat(&mut self, centre: [f32; 3]) {
        let lo: [usize; 3] = std::array::from_fn(|a| grid_index(centre[a] - COVERAGE_RADIUS[a], a, [GRID_X, GRID_Y, GRID_Z][a]));
        let hi: [usize; 3] = std::array::from_fn(|a| grid_index(centre[a] + COVERAGE_RADIUS[a], a, [GRID_X, GRID_Y, GRID_Z][a]));
        for z in lo[2]..=hi[2] {
            let dz = (ORIGIN[2] + z as f32 * STEP[2] - centre[2]) / COVERAGE_RADIUS[2];
            for y in lo[1]..=hi[1] {
                let dy = (ORIGIN[1] + y as f32 * STEP[1] - centre[1]) / COVERAGE_RADIUS[1];
                for x in lo[0]..=hi[0] {
                    let dx = (ORIGIN[0] + x as f32 * STEP[0] - centre[0]) / COVERAGE_RADIUS[0];
                    let d = (dx * dx + dy * dy + dz * dz).sqrt();
                    if d < 1.0 {
                        let i = index(x, y, z);
                        self.coverage[i] = self.coverage[i].max(smoothstep(1.0, 0.0, d));
                    }
                }
            }
        }
    }

    fn coverage_at(&self, x: i64, y: i64, z: i64) -> f32 {
        if x < 0 || y < 0 || z < 0 || x >= GRID_X as i64 || y >= GRID_Y as i64 || z >= GRID_Z as i64 {
            return 0.0;
        }
        self.coverage[index(x as usize, y as usize, z as usize)]
    }

    fn blur(&mut self) {
        for z in 0..GRID_Z {
            for y in 0..GRID_Y {
                for x in 0..GRID_X {
                    let (xi, yi, zi) = (x as i64, y as i64, z as i64);
                    let n = self.coverage_at(xi - 1, yi, zi)
                        + self.coverage_at(xi + 1, yi, zi)
                        + self.coverage_at(xi, yi - 1, zi)
                        + self.coverage_at(xi, yi + 1, zi)
                        + self.coverage_at(xi, yi, zi - 1)
                        + self.coverage_at(xi, yi, zi + 1);
                    self.scratch[index(x, y, z)] = self.coverage[index(x, y, z)] * 0.5 + n / 12.0;
                }
            }
        }
        std::mem::swap(&mut self.coverage, &mut self.scratch);
    }

    fn sample_grid(&mut self) {
        let mut i = 0;
        for z in 0..GRID_Z {
            let pz = ORIGIN[2] + z as f32 * STEP[2];
            for y in 0..GRID_Y {
                let py = ORIGIN[1] + y as f32 * STEP[1];
                for x in 0..GRID_X {
                    let px = ORIGIN[0] + x as f32 * STEP[0];
                    self.density[i] = self.procedural_density(px, py, pz, self.coverage[i]);
                    i += 1;
                }
            }
        }
    }

    fn procedural_density(&self, x: f32, y: f32, z: f32, coverage: f32) -> f32 {
        let gx = (x - ORIGIN[0]) / STEP[0];
        let gy = (y - ORIGIN[1]) / STEP[1];
        let gz = (z - ORIGIN[2]) / STEP[2];
        let boundary = gx.min(GRID_X as f32 - 1.0 - gx).min(
            gy.min(GRID_Y as f32 - 1.0 - gy)
                .min(gz.min(GRID_Z as f32 - 1.0 - gz)),
        );
        let mask = clamp01(coverage * 1.35) * smoothstep(1.0, 4.0, boundary);
        if mask <= 0.001 {
            return -ISO_LEVEL;
        }
        let height = clamp01((y - ORIGIN[1]) / ((GRID_Y - 1) as f32 * STEP[1]));
        let profile = smoothstep(0.12, 0.23, height) * (1.0 - smoothstep(0.68, 0.97, height));
        let s = BASE_NOISE_SCALE;
        let perlin = clamp01(self.perlin_fbm(x / s, y / s, z / s) * 1.25 + 0.15);
        let w = BASE_WORLEY_SCALE;
        let worley0 = self.inverted_worley(x / w, y / w, z / w, 0x43A1_9E37);
        let h = w * 0.5;
        let worley1 = self.inverted_worley(x / h, y / h, z / h, 0x72B5_85EB);
        let worley = worley0 * 0.7 + worley1 * 0.3;
        let perlin_worley = clamp01((perlin - (1.0 - worley)) / worley.max(1.0e-3));
        let mut shaped = remap01(perlin_worley, 1.0 - mask * 0.88, 1.0) * profile;
        let d = DETAIL_WORLEY_SCALE;
        let detail = self.inverted_worley(x / d, y / d, z / d, 0x1AB7_C2B2);
        let erosion = lerp(1.0 - detail, detail, smoothstep(0.12, 0.4, height));
        let edge = 1.0 - smoothstep(0.22, 0.68, shaped);
        shaped -= erosion * edge * 0.04;
        shaped - ISO_LEVEL
    }

    fn perlin_fbm(&self, x: f32, y: f32, z: f32) -> f32 {
        let mut r = self.value_noise(x, y, z, 0x1234_5678) * 0.571_428_6;
        r += self.value_noise(x * 2.0, y * 2.0, z * 2.0, 0x2537_9E37) * 0.285_714_3;
        r += self.value_noise(x * 4.0, y * 4.0, z * 4.0, 0x9182_85EB) * 0.142_857_1;
        r
    }

    fn value_noise(&self, x: f32, y: f32, z: f32, channel: u64) -> f32 {
        let (x0, y0, z0) = (x.floor() as i32, y.floor() as i32, z.floor() as i32);
        let tx = smooth(x - x0 as f32);
        let ty = smooth(y - y0 as f32);
        let tz = smooth(z - z0 as f32);
        let u = |dx: i32, dy: i32, dz: i32| self.unit_lattice(x0 + dx, y0 + dy, z0 + dz, channel);
        let x00 = lerp(u(0, 0, 0), u(1, 0, 0), tx);
        let x10 = lerp(u(0, 1, 0), u(1, 1, 0), tx);
        let x01 = lerp(u(0, 0, 1), u(1, 0, 1), tx);
        let x11 = lerp(u(0, 1, 1), u(1, 1, 1), tx);
        lerp(lerp(x00, x10, ty), lerp(x01, x11, ty), tz)
    }

    fn inverted_worley(&self, x: f32, y: f32, z: f32, channel: u64) -> f32 {
        let (cx, cy, cz) = (x.floor() as i32, y.floor() as i32, z.floor() as i32);
        let mut nearest = f32::INFINITY;
        for dz in -1..=1 {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (px, py, pz) = (cx + dx, cy + dy, cz + dz);
                    let fx = px as f32 + self.unit_lattice(px, py, pz, channel);
                    let fy = py as f32 + self.unit_lattice(px, py, pz, channel ^ 0x68BC_21EB);
                    let fz = pz as f32 + self.unit_lattice(px, py, pz, channel ^ 0x967A_889B);
                    let (ox, oy, oz) = (fx - x, fy - y, fz - z);
                    nearest = nearest.min(ox * ox + oy * oy + oz * oz);
                }
            }
        }
        1.0 - clamp01(nearest.sqrt())
    }

    fn unit_lattice(&self, x: i32, y: i32, z: i32, channel: u64) -> f32 {
        // Java: (long) x * 0x9E37_79B9L, the int sign-extended, the product wrapping.
        let c = (x as i64).wrapping_mul(0x9E37_79B9) as u64
            ^ (y as i64).wrapping_mul(0x85EB_CA6B) as u64
            ^ (z as i64).wrapping_mul(0xC2B2_AE35) as u64;
        let v = mix(self.noise_seed ^ channel ^ c);
        (v >> 40) as f32 * (1.0 / (1u64 << 24) as f32)
    }
}

/// One palette entry's density field (`CloudMeshGenerator.generate` up to the marching cubes),
/// indexed `(z * GRID_Y + y) * GRID_X + x`, the surface at 0.
pub fn density(seed: u64) -> Vec<f32> {
    let mut w = Workspace::new();
    w.configure(seed);
    w.sample_grid();
    w.density
}

/// A density as the atlas stores it.
pub fn encode(d: f32) -> u8 {
    ((d * 2.0 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8
}

/// The whole palette as the R8 atlas described above (`ATLAS_W` x `ATLAS_H`, rows top to bottom).
pub fn atlas() -> Vec<u8> {
    let mut out = vec![0u8; ATLAS_W * ATLAS_H];
    for p in 0..PALETTE_SIZE {
        let d = density(palette_seed(p));
        for z in 0..GRID_Z {
            let row = (p * GRID_Z + z) * ATLAS_W;
            for y in 0..GRID_Y {
                for x in 0..GRID_X {
                    out[row + y * GRID_X + x] = encode(d[index(x, y, z)]);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_matches_splitmix() {
        // splitmix64's finaliser of 0 after one golden step: the stream's well-known first value.
        assert_eq!(mix(0x9e37_79b9_7f4a_7c15), 0xe220_a839_7b1d_cdaf);
    }

    #[test]
    fn every_palette_entry_has_a_cloud_inside_the_grid() {
        for p in 0..PALETTE_SIZE {
            let d = density(palette_seed(p));
            let inside = d.iter().filter(|v| **v > 0.0).count();
            assert!(inside > 1000, "palette {p}: {inside} cells inside");
            // The boundary fade keeps the grid's outer layer empty.
            for y in 0..GRID_Y {
                for z in 0..GRID_Z {
                    assert!(d[index(0, y, z)] < 0.0 && d[index(GRID_X - 1, y, z)] < 0.0);
                }
            }
        }
    }

    #[test]
    fn atlas_size() {
        assert_eq!(atlas().len(), 3105 * 1952);
    }
}
