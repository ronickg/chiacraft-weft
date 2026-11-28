//! Minecraft's swamp grass (1.21.1 `BiomeSpecialEffects.GrassColorModifier.SWAMP`): a swamp's and a
//! mangrove swamp's grass is 0x4c763c where `Biome.BIOME_INFO_NOISE` at (x, z) * 0.0225 is under
//! -0.1, else 0x6a7039. The noise is one octave of `PerlinSimplexNoise` from
//! `WorldgenRandom(LegacyRandomSource(2345))`; read from the 1.21.1 jar's bytecode (lod-ab, 11-28)
//! and checked against values from its own classes (`TESTS`).

use std::sync::OnceLock;

/// Java's `Random` (Minecraft's `LegacyRandomSource`, which `WorldgenRandom` hands `next` to).
struct JavaRandom(i64);

impl JavaRandom {
    fn new(seed: i64) -> Self {
        JavaRandom((seed ^ 0x5DEECE66D) & ((1 << 48) - 1))
    }
    fn next(&mut self, bits: u32) -> i32 {
        self.0 = (self.0.wrapping_mul(0x5DEECE66D).wrapping_add(0xB)) & ((1 << 48) - 1);
        (self.0 >> (48 - bits)) as i32
    }
    fn next_double(&mut self) -> f64 {
        let (a, b) = (self.next(26) as i64, self.next(27) as i64);
        ((a << 27) + b) as f64 * 1.110223e-16_f32 as f64
    }
    fn next_int(&mut self, bound: i32) -> i32 {
        if bound & bound.wrapping_neg() == bound {
            return ((bound as i64 * self.next(31) as i64) >> 31) as i32;
        }
        loop {
            let r = self.next(31);
            let m = r % bound;
            if r.wrapping_sub(m).wrapping_add(bound - 1) >= 0 {
                return m;
            }
        }
    }
}

/// Minecraft's `SimplexNoise`, its 2D `getValue`.
struct Simplex {
    p: [i32; 256],
}

const GRADIENT: [[f64; 3]; 16] = [
    [1.0, 1.0, 0.0],
    [-1.0, 1.0, 0.0],
    [1.0, -1.0, 0.0],
    [-1.0, -1.0, 0.0],
    [1.0, 0.0, 1.0],
    [-1.0, 0.0, 1.0],
    [1.0, 0.0, -1.0],
    [-1.0, 0.0, -1.0],
    [0.0, 1.0, 1.0],
    [0.0, -1.0, 1.0],
    [0.0, 1.0, -1.0],
    [0.0, -1.0, -1.0],
    [1.0, 1.0, 0.0],
    [0.0, -1.0, 1.0],
    [-1.0, 1.0, 0.0],
    [0.0, -1.0, -1.0],
];

impl Simplex {
    fn new(r: &mut JavaRandom) -> Self {
        // Its offsets (xo, yo, zo), unused without noise offsets, still take their draws.
        for _ in 0..3 {
            r.next_double();
        }
        let mut p = [0i32; 256];
        for (i, v) in p.iter_mut().enumerate() {
            *v = i as i32;
        }
        for i in 0..256 {
            let j = r.next_int(256 - i as i32) as usize;
            p.swap(i, i + j);
        }
        Simplex { p }
    }
    fn p(&self, i: i32) -> i32 {
        self.p[(i & 255) as usize]
    }
    fn corner(g: usize, x: f64, y: f64) -> f64 {
        let t = 0.5 - x * x - y * y;
        if t < 0.0 {
            0.0
        } else {
            let t = t * t;
            t * t * (GRADIENT[g][0] * x + GRADIENT[g][1] * y)
        }
    }
    fn value(&self, d: f64, e: f64) -> f64 {
        let s3 = 3f64.sqrt();
        let f2 = 0.5 * (s3 - 1.0);
        let g2 = (3.0 - s3) / 6.0;
        let f = (d + e) * f2;
        let i = floor(d + f);
        let j = floor(e + f);
        let g = (i + j) as f64 * g2;
        let l = d - (i as f64 - g);
        let m = e - (j as f64 - g);
        let (n, o) = if l > m { (1, 0) } else { (0, 1) };
        let p = l - n as f64 + g2;
        let q = m - o as f64 + g2;
        let r = l - 1.0 + 2.0 * g2;
        let s = m - 1.0 + 2.0 * g2;
        let (t, u) = (i & 255, j & 255);
        let v = self.p(t + self.p(u)) % 12;
        let w = self.p(t + n + self.p(u + o)) % 12;
        let x = self.p(t + 1 + self.p(u + 1)) % 12;
        70.0 * (Self::corner(v as usize, l, m) + Self::corner(w as usize, p, q) + Self::corner(x as usize, r, s))
    }
}

/// Minecraft's `Mth.floor`.
fn floor(d: f64) -> i32 {
    let i = d as i32;
    if d < i as f64 { i - 1 } else { i }
}

fn noise() -> &'static Simplex {
    static N: OnceLock<Simplex> = OnceLock::new();
    N.get_or_init(|| Simplex::new(&mut JavaRandom::new(2345)))
}

/// `BIOME_INFO_NOISE.getValue(x * 0.0225, z * 0.0225, false)` at block column (x, z).
pub fn info_noise(x: i32, z: i32) -> f64 {
    noise().value(x as f64 * 0.0225, z as f64 * 0.0225)
}

/// Whether a swamp's grass at block column (x, z) is Minecraft's darker 0x4c763c.
pub fn dark_grass(x: i32, z: i32) -> bool {
    info_noise(x, z) < -0.1
}

/// (x, z, value) from Minecraft 1.21.1's own classes (`eoj` = `PerlinSimplexNoise`, lod-ab 11-28);
/// of a 4000-block square sampled every 7 blocks, 142,326 of 327,184 columns were dark.
#[allow(clippy::excessive_precision)] // as Java printed them
pub const TESTS: [(i32, i32, f64); 16] = [
    (0, 0, 0.0),
    (1, 1, 0.097642574913688160),
    (17, -5, 0.043982933767003040),
    (-300, 600, 0.52930051827017510),
    (716, 876, 0.49224320449899470),
    (1188, 660, 0.22534384208198022),
    (-4232, -392, 0.90212057071059170),
    (100000, -100000, 0.0),
    (37, 91, 0.77824964299795860),
    (-1, -1, -0.097642574913688010),
    (250, 170, -0.62946253918575500),
    (942, 22, -0.43978349510317160),
    (5000, 5000, -0.32563858643180776),
    (-12345, 6789, -0.068658267683873860),
    (3, 4, 0.26652835178178870),
    (64, -64, -0.72834739269744110),
];

#[cfg(test)]
mod tests {
    #[test]
    fn matches_minecraft() {
        for (x, z, want) in super::TESTS {
            assert!((super::info_noise(x, z) - want).abs() < 1e-12, "({x}, {z})");
        }
    }
}
