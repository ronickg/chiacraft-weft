//! 16^3 block storage. Palette indices are packed into u64 words with 4, 8 or 16 bits per block
//! (always a divisor of 64, so an index never straddles two words).

use super::placement::CellLayout;
use crate::net::codec::Wire;

pub const SIZE: usize = 16;
pub const VOLUME: usize = SIZE * SIZE * SIZE;

#[inline]
pub const fn index(x: usize, y: usize, z: usize) -> usize {
    (y * SIZE + z) * SIZE + x
}

/// The block at `index` `i`, within its cube.
#[inline]
pub const fn offset(i: usize) -> glam::IVec3 {
    glam::IVec3::new((i & 15) as i32, (i >> 8) as i32, ((i >> 4) & 15) as i32)
}

/// The cube at `i` in 0..27 of the 3 x 3 x 3 around a cube (13 is itself), as an offset.
#[inline]
pub const fn around(i: i32) -> glam::IVec3 {
    glam::IVec3::new(i % 3 - 1, i / 9 - 1, i / 3 % 3 - 1)
}

/// Every bit of `around_mask`.
pub const ALL_AROUND: u32 = (1 << 27) - 1;

/// The cubes whose meshes read the block at local `(x, y, z)`: itself and the neighbors it
/// borders (a mesh reads one block into each neighbor), bit `(dy + 1) * 9 + (dz + 1) * 3 + dx + 1`.
pub fn around_mask(x: i32, y: i32, z: i32) -> u32 {
    let sides = |v: i32| [v == 0, true, v == 15];
    let (sx, sy, sz) = (sides(x), sides(y), sides(z));
    let mut mask = 0;
    for dy in 0..3 {
        for dz in 0..3 {
            for dx in 0..3 {
                if sx[dx] && sy[dy] && sz[dz] {
                    mask |= 1 << (dy * 9 + dz * 3 + dx);
                }
            }
        }
    }
    mask
}

/// A cell of `main` and `extras` after `old` in it becomes `new`, air taking it out: the state it
/// stands for and what else is in it, `None` if `old` isn't there. With what it stood for gone
/// the next one does, not a liquid while there is something else.
pub fn cell_after(main: u32, extras: &[u32], old: u32, new: u32, is_liquid: impl Fn(u32) -> bool) -> Option<(u32, Vec<u32>)> {
    let mut rest = extras.to_vec();
    if main == old {
        if new != 0 || rest.is_empty() {
            return Some((new, rest));
        }
        let next = rest.iter().position(|&s| !is_liquid(s)).unwrap_or(0);
        let main = rest.remove(next);
        return Some((main, rest));
    }
    let at = rest.iter().position(|&s| s == old)?;
    if new == 0 {
        rest.remove(at);
    } else {
        rest[at] = new;
    }
    Some((main, rest))
}

#[derive(Clone, PartialEq)]
enum Blocks {
    Uniform(u32),
    Packed { palette: Vec<u32>, bits: u32, words: Box<[u64]> },
}

/// chiacraft (fast-flight-server): a cube's blocks as they were, without its light (`Cube::block_copy`).
#[derive(Clone)]
pub struct BlockCopy {
    blocks: Blocks,
    extras: std::collections::BTreeMap<u16, CellLayout>,
}

/// A cube's light, in the narrowest form that holds every value exactly (chiacraft, light-compact:
/// a mixed cube took 16 KiB, four times Minecraft's 4). Writes widen it only when a value does not
/// fit (`set_light`); `set_light_all`, `mask_light` and `read` narrow it again (`Light::of`).
#[derive(Clone, PartialEq)]
enum Light {
    Uniform(u32),
    /// Sky light 0..15 in four bits a block (two to a byte, even index low), and block light the
    /// same all through (`rest`, the word's bits 8..32): 2 KiB. Most mixed cubes: no torch near.
    Sky {
        rest: u32,
        sky: Box<[u8; VOLUME / 2]>,
    },
    /// Every channel 0..15, four bits each (sky, red, green, blue from the low bits): 8 KiB.
    Nibbles(Box<[u16; VOLUME]>),
    /// The whole word: a channel over 15 (the SDK allows brighter lights, which reach further).
    Full(Box<[u32; VOLUME]>),
}

/// `core:light_compact` (on): mixed cubes' light in the packed forms; off, in 32-bit words as
/// upstream. Read only when a cube's light changes form, not per block.
fn compact_on() -> bool {
    crate::config::try_by_name("core:light_compact").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// A cube's biomes, one per column. Equal arrays are one shared copy (FerriteCore's method:
/// keep one copy of data that is the same across instances): every cube of a column above its
/// caves, and most cave cubes, carry the same 512 bytes.
pub type Biomes = std::sync::Arc<[u16; 256]>;

/// The shared copy of `b` while `core:biome_share` is on (any live equal array, else a new
/// one); off, a fresh copy per cube as upstream.
pub fn share_biomes(b: &[u16; 256]) -> Biomes {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::{Arc, Mutex, Weak};
    type Shard = Mutex<(rustc_hash::FxHashMap<u64, Vec<Weak<[u16; 256]>>>, usize)>;
    static SHARDS: std::sync::OnceLock<Vec<Shard>> = std::sync::OnceLock::new();
    if !crate::config::try_by_name("core:biome_share").is_none_or(|id| crate::config::get(id) != 0.0) {
        return Arc::new(*b);
    }
    let mut h = rustc_hash::FxBuildHasher.build_hasher();
    for w in b.chunks_exact(4) {
        h.write_u64(u64::from(w[0]) | u64::from(w[1]) << 16 | u64::from(w[2]) << 32 | u64::from(w[3]) << 48);
    }
    let key = h.finish();
    let shards = SHARDS.get_or_init(|| (0..16).map(|_| Mutex::new(Default::default())).collect());
    let mut shard = shards[(key >> 60) as usize].lock().unwrap();
    let (map, next_prune) = &mut *shard;
    let list = map.entry(key).or_default();
    for w in list.iter() {
        if let Some(a) = w.upgrade() {
            if *a == *b {
                return a;
            }
        }
    }
    let a = Arc::new(*b);
    list.retain(|w| w.strong_count() > 0);
    list.push(Arc::downgrade(&a));
    // Arrays no cube holds any more go when the table has doubled since it was last swept.
    if map.len() > *next_prune {
        map.retain(|_, l| {
            l.retain(|w| w.strong_count() > 0);
            !l.is_empty()
        });
        *next_prune = map.len() * 2 + 1024;
    }
    a
}

/// Changes `b` through `f` and shares the result again.
pub fn edit_biomes(b: &mut Biomes, f: impl FnOnce(&mut [u16; 256])) {
    let mut v = **b;
    f(&mut v);
    if v != **b {
        *b = share_biomes(&v);
    }
}

/// `v` in four bits a channel, when every channel is 0..15.
#[inline]
fn pack16(v: u32) -> Option<u16> {
    (v & 0xF0F0_F0F0 == 0).then(|| (v & 0xF | (v >> 4) & 0xF0 | (v >> 8) & 0xF00 | (v >> 12) & 0xF000) as u16)
}

#[inline]
fn unpack16(n: u16) -> u32 {
    let n = n as u32;
    n & 0xF | (n & 0xF0) << 4 | (n & 0xF00) << 8 | (n & 0xF000) << 12
}

#[inline]
fn nibble(sky: &[u8; VOLUME / 2], i: usize) -> u32 {
    (sky[i >> 1] >> ((i & 1) * 4)) as u32 & 0xF
}

#[inline]
fn set_nibble(sky: &mut [u8; VOLUME / 2], i: usize, v: u32) {
    let shift = (i & 1) * 4;
    sky[i >> 1] = (sky[i >> 1] & !(0xF << shift)) | ((v as u8 & 0xF) << shift);
}

impl Light {
    /// The narrowest form of these values. One pass decides the form (folds the compiler
    /// vectorises), a second fills it: light-compact-speed, the three `all` passes and the
    /// nibble-at-a-time sky cost prelight ~4 us a cube.
    fn of(l: &[u32; VOLUME]) -> Light {
        let first = l[0];
        let (mut diff, mut over_sky, mut wide) = (0u32, 0u32, 0u32);
        for &v in l.iter() {
            diff |= v ^ first;
            over_sky |= (v ^ first) & !0xFF | v & 0xF0;
            wide |= v & 0xF0F0_F0F0;
        }
        if diff == 0 {
            return Light::Uniform(first);
        }
        if !compact_on() {
            return Light::Full(Box::new(*l));
        }
        if over_sky == 0 {
            let sky = Box::new(std::array::from_fn(|k| (l[2 * k] & 0xF | (l[2 * k + 1] & 0xF) << 4) as u8));
            return Light::Sky { rest: first & !0xFF, sky };
        }
        if wide == 0 {
            return Light::Nibbles(Box::new(std::array::from_fn(|i| {
                let v = l[i];
                (v & 0xF | (v >> 4) & 0xF0 | (v >> 8) & 0xF00 | (v >> 12) & 0xF000) as u16
            })));
        }
        Light::Full(Box::new(*l))
    }

    /// As `of`, from one byte array per channel (sky, then R, G, B: `prelight`'s own arrays),
    /// with no 32-bit words in between.
    fn of_channels(l: &[[u8; VOLUME]; 4]) -> Light {
        let mut same = [true; 4];
        let mut over = [0u8; 4];
        for c in 0..4 {
            let first = l[c][0];
            let (mut d, mut o) = (0u8, 0u8);
            for &v in l[c].iter() {
                d |= v ^ first;
                o |= v;
            }
            same[c] = d == 0;
            over[c] = o & 0xF0;
        }
        let word = |i: usize| l[0][i] as u32 | (l[1][i] as u32) << 8 | (l[2][i] as u32) << 16 | (l[3][i] as u32) << 24;
        if same.iter().all(|&s| s) {
            return Light::Uniform(word(0));
        }
        if !compact_on() {
            return Light::Full(Box::new(std::array::from_fn(word)));
        }
        if same[1] && same[2] && same[3] && over[0] == 0 {
            let sky = Box::new(std::array::from_fn(|k| l[0][2 * k] | l[0][2 * k + 1] << 4));
            return Light::Sky { rest: word(0) & !0xFF, sky };
        }
        if over.iter().all(|&o| o == 0) {
            return Light::Nibbles(Box::new(std::array::from_fn(|i| {
                l[0][i] as u16 | (l[1][i] as u16) << 4 | (l[2][i] as u16) << 8 | (l[3][i] as u16) << 12
            })));
        }
        Light::Full(Box::new(std::array::from_fn(word)))
    }

    #[inline]
    fn get(&self, i: usize) -> u32 {
        match self {
            Light::Uniform(v) => *v,
            Light::Sky { rest, sky } => rest | nibble(sky, i),
            Light::Nibbles(n) => unpack16(n[i]),
            Light::Full(l) => l[i],
        }
    }

    fn all(&self) -> Box<[u32; VOLUME]> {
        match self {
            Light::Full(l) => l.clone(),
            _ => Box::new(std::array::from_fn(|i| self.get(i))),
        }
    }

    /// Bytes it takes beside the cube (`Cube::light_bytes`).
    fn bytes(&self) -> usize {
        match self {
            Light::Uniform(_) => 0,
            Light::Sky { .. } => VOLUME / 2,
            Light::Nibbles(_) => VOLUME * 2,
            Light::Full(_) => VOLUME * 4,
        }
    }
}

/// How many cubes hold their light in each form (uniform, sky, nibbles, full) and the bytes it
/// takes, for the `light memory` log line.
#[derive(Default, Clone, Debug)]
pub struct LightCensus {
    pub forms: [u32; 4],
    pub bytes: usize,
    /// Cubes with biomes, and the distinct arrays they hold (by address).
    pub biome_cubes: u32,
    pub biome_arrays: rustc_hash::FxHashSet<usize>,
}

impl LightCensus {
    pub fn add(&mut self, c: &Cube) {
        let k = match &c.light {
            Light::Uniform(_) => 0,
            Light::Sky { .. } => 1,
            Light::Nibbles(_) => 2,
            Light::Full(_) => 3,
        };
        self.forms[k] += 1;
        self.bytes += c.light.bytes();
        if let Some(b) = &c.biomes {
            self.biome_cubes += 1;
            self.biome_arrays.insert(std::sync::Arc::as_ptr(b) as usize);
        }
    }
    /// What the same cubes took before light-compact: 16 KiB each but the uniform ones.
    pub fn wide_bytes(&self) -> usize {
        (self.forms[1] + self.forms[2] + self.forms[3]) as usize * VOLUME * 4
    }
}

/// Light word: sky level in bits 0..8, block light red/green/blue in 8..16, 16..24, 24..32.
#[derive(Clone)]
pub struct Cube {
    blocks: Blocks,
    /// Blocks sharing a cell with the one `get` gives, by index; nearly always none at all. A
    /// cell of air has none.
    extras: std::collections::BTreeMap<u16, CellLayout>,
    shape_light: std::sync::OnceLock<rustc_hash::FxHashMap<u16, crate::content::Tight>>,
    light: Light,
    pub biomes: Option<Biomes>,
    /// World time it was simulated to when it was last unloaded (0: never), for growth to catch
    /// up on.
    pub ticked: u64,
    /// The last area edit of its dimension it got (`server::area`), so a saved cube gets the
    /// ones made while it was away, once.
    pub edits: u32,
    /// Just generated: the entities and the rest its features bring, for the server to put in
    /// when it joins the world. Never saved nor sent.
    pub generated: Option<Box<crate::features::Generated>>,
}

impl Cube {
    /// Same blocks in the same encoding (light and the rest aside).
    pub fn same_blocks(&self, other: &Cube) -> bool {
        self.blocks == other.blocks && self.extras == other.extras
    }

    /// chiacraft (fast-flight-server): its blocks alone (no light), to tell later whether it still
    /// has them (`same_as`).
    pub fn block_copy(&self) -> BlockCopy {
        BlockCopy { blocks: self.blocks.clone(), extras: self.extras.clone() }
    }

    /// chiacraft (fast-flight-server): the same blocks as `copy`, in the same encoding.
    pub fn same_as(&self, copy: &BlockCopy) -> bool {
        self.blocks == copy.blocks && self.extras == copy.extras
    }

    pub fn uniform(state: u32, light: u32) -> Cube {
        Cube {
            blocks: Blocks::Uniform(state),
            shape_light: Default::default(),
            extras: Default::default(),
            light: Light::Uniform(light),
            biomes: None,
            ticked: 0,
            edits: 0,
            generated: None,
        }
    }

    pub fn from_states(states: &[u32; VOLUME]) -> Cube {
        let mut c = Cube::uniform(states[0], 0);
        if states.iter().all(|&s| s == states[0]) {
            return c;
        }
        let mut palette: Vec<u32> = Vec::new();
        let mut last = u32::MAX;
        let mut last_i = 0u32;
        let mut indices = [0u16; VOLUME];
        for (i, &s) in states.iter().enumerate() {
            if s != last {
                last = s;
                last_i = match palette.iter().position(|&p| p == s) {
                    Some(p) => p as u32,
                    None => {
                        palette.push(s);
                        palette.len() as u32 - 1
                    }
                };
            }
            indices[i] = last_i as u16;
        }
        let bits = bits_for(palette.len());
        // A word at a time, like `decode`.
        let words: Box<[u64]> = indices
            .chunks_exact(64 / bits as usize)
            .map(|group| {
                group
                    .iter()
                    .enumerate()
                    .fold(0u64, |w, (k, &p)| w | (p as u64) << (k as u32 * bits))
            })
            .collect();
        c.blocks = Blocks::Packed { palette, bits, words };
        c
    }

    /// Every block's position in `palette()`, without looking its state up there.
    pub fn palette_indices(&self, out: &mut [u8; VOLUME]) {
        match &self.blocks {
            Blocks::Uniform(_) => out.fill(0),
            Blocks::Packed { bits, words, .. } => {
                let (per, mask) = (64 / *bits as usize, (1u64 << *bits) - 1);
                for (w, &word) in words.iter().enumerate() {
                    for k in 0..per {
                        out[w * per + k] = ((word >> (k as u32 * *bits)) & mask) as u8;
                    }
                }
            }
        }
    }

    #[inline]
    pub fn get(&self, i: usize) -> u32 {
        match &self.blocks {
            Blocks::Uniform(s) => *s,
            Blocks::Packed { palette, bits, words } => palette[take(words, *bits, i) as usize],
        }
    }

    /// What else is in the cell at `i`.
    #[inline]
    pub fn extras(&self, i: usize) -> &[u32] {
        if self.extras.is_empty() {
            return &[];
        }
        &self.layout(i).extras
    }

    #[inline]
    pub fn layout(&self, i: usize) -> &CellLayout {
        if self.extras.is_empty() {
            return &crate::world::placement::EMPTY_LAYOUT;
        }
        self.extras
            .get(&(i as u16))
            .unwrap_or(&crate::world::placement::EMPTY_LAYOUT)
    }

    pub fn light_material(&self, c: &crate::content::Content, i: usize) -> crate::content::Tight {
        if !self.extras.is_empty()
            && let Some(t) = self
                .shape_light
                .get_or_init(|| {
                    self.layouts()
                        .map(|(i, layout)| (i as u16, layout.light(c, self.get(i))))
                        .collect()
                })
                .get(&(i as u16))
        {
            return *t;
        }
        c.tight[self.get(i) as usize]
    }

    pub fn layouts(&self) -> impl Iterator<Item = (usize, &CellLayout)> {
        self.extras.iter().map(|(&i, v)| (i as usize, v))
    }

    pub fn all_extras(&self) -> impl Iterator<Item = (usize, &[u32])> {
        self.layouts().map(|(i, v)| (i, v.extras.as_slice()))
    }

    pub fn set_extras(&mut self, i: usize, extras: Vec<u32>) {
        self.set_layout(i, CellLayout { extras, ..CellLayout::EMPTY });
    }

    pub fn set_layout(&mut self, i: usize, layout: CellLayout) {
        self.shape_light.take();
        if layout == CellLayout::EMPTY {
            self.extras.remove(&(i as u16));
        } else {
            self.extras.insert(i as u16, layout);
        }
    }

    /// Writes the block of a cell, returning the previous state; what else was in it is gone.
    pub fn set(&mut self, i: usize, state: u32) -> u32 {
        if !self.extras.is_empty() {
            self.shape_light.take();
        }
        if !self.extras.is_empty() {
            self.extras.remove(&(i as u16));
        }
        match &mut self.blocks {
            Blocks::Uniform(s) => {
                let old = *s;
                if old == state {
                    return old;
                }
                let palette = vec![old, state];
                let mut words = vec![0u64; VOLUME * 4 / 64].into_boxed_slice();
                put(&mut words, 4, i, 1);
                self.blocks = Blocks::Packed { palette, bits: 4, words };
                old
            }
            Blocks::Packed { palette, bits, words } => {
                let old = palette[take(words, *bits, i) as usize];
                if old == state {
                    return old;
                }
                let p = match palette.iter().position(|&p| p == state) {
                    Some(p) => p,
                    None => {
                        palette.push(state);
                        let needed = bits_for(palette.len());
                        if needed > *bits {
                            let mut grown = vec![0u64; VOLUME * needed as usize / 64].into_boxed_slice();
                            for j in 0..VOLUME {
                                put(&mut grown, needed, j, take(words, *bits, j));
                            }
                            *words = grown;
                            *bits = needed;
                        }
                        palette.len() - 1
                    }
                };
                put(words, *bits, i, p as u32);
                old
            }
        }
    }

    pub fn decode(&self, out: &mut [u32; VOLUME]) {
        match &self.blocks {
            Blocks::Uniform(s) => out.fill(*s),
            Blocks::Packed { palette, bits, words } => {
                let per = 64 / *bits as usize;
                let mask = (1u64 << *bits) - 1;
                for (w, &word) in words.iter().enumerate() {
                    for k in 0..per {
                        out[w * per + k] = palette[((word >> (k as u32 * *bits)) & mask) as usize];
                    }
                }
            }
        }
    }

    /// How this differs from `old` for meshes: `None` when every block and light value is the
    /// same, else the cubes around whose meshes read a changed one (`around_mask`), itself
    /// included.
    pub fn changed_around(&self, old: &Cube) -> Option<u32> {
        let same_blocks = match (&self.blocks, &old.blocks) {
            (Blocks::Uniform(a), Blocks::Uniform(b)) => a == b,
            (Blocks::Packed { palette: p, bits: b, words: w }, Blocks::Packed { palette: op, bits: ob, words: ow }) => {
                p == op && b == ob && w == ow
            }
            _ => false,
        };
        let same_extras = self.extras == old.extras;
        // Two forms of the same values are told apart below, block by block.
        let same_light = self.light == old.light;
        if same_blocks && same_light && same_extras {
            return None;
        }
        if let (Blocks::Uniform(_), Blocks::Uniform(_), Light::Uniform(_), Light::Uniform(_)) =
            (&self.blocks, &old.blocks, &self.light, &old.light)
        {
            return Some(ALL_AROUND);
        }
        // Something changed; inside blocks are read by this cube alone, so only the outer
        // layer decides which neighbors care.
        let mut mask = 1 << 13;
        if !same_extras {
            for i in self
                .extras
                .keys()
                .chain(old.extras.keys())
                .map(|&i| i as usize)
            {
                if self.layout(i) != old.layout(i) {
                    let at = offset(i);
                    mask |= around_mask(at.x, at.y, at.z);
                }
            }
        }
        for y in 0..16 {
            for z in 0..16 {
                let inner = (1..15).contains(&y) && (1..15).contains(&z);
                let step = if inner { 15 } else { 1 };
                for x in (0..16).step_by(step) {
                    let i = index(x, y, z);
                    if (!same_blocks && self.get(i) != old.get(i)) || (!same_light && self.light(i) != old.light(i)) {
                        mask |= around_mask(x as i32, y as i32, z as i32);
                    }
                }
                if mask == ALL_AROUND {
                    return Some(mask);
                }
            }
        }
        Some(mask)
    }

    /// `Some(state)` when every block is the same and nothing else is in any cell.
    pub fn uniform_state(&self) -> Option<u32> {
        match &self.blocks {
            Blocks::Uniform(s) if self.extras.is_empty() => Some(*s),
            _ => None,
        }
    }

    /// States that may occur in the cube (can contain stale entries after edits).
    pub fn palette(&self) -> &[u32] {
        match &self.blocks {
            Blocks::Uniform(s) => std::slice::from_ref(s),
            Blocks::Packed { palette, .. } => palette,
        }
    }

    /// Drops unused palette entries and shrinks the bit width; collapses to uniform if possible.
    pub fn compact(&mut self) {
        if let Blocks::Packed { .. } = self.blocks {
            let mut states = Box::new([0u32; VOLUME]);
            self.decode(&mut states);
            let light = std::mem::replace(&mut self.light, Light::Uniform(0));
            let (biomes, ticked, edits, extras) = (self.biomes.take(), self.ticked, self.edits, std::mem::take(&mut self.extras));
            *self = Cube::from_states(&states);
            self.light = light;
            (self.biomes, self.ticked, self.edits, self.extras) = (biomes, ticked, edits, extras);
        }
        self.mask_light(!0);
    }

    /// Keeps only the light bits in `keep`; then the narrowest form that holds it (light the same
    /// all through becomes uniform again).
    pub fn mask_light(&mut self, keep: u32) {
        if let Light::Uniform(v) = &mut self.light {
            *v &= keep;
            return;
        }
        let mut l = self.light.all();
        if keep != !0 {
            l.iter_mut().for_each(|v| *v &= keep);
        }
        self.light = Light::of(&l);
    }

    #[inline]
    pub fn light(&self, i: usize) -> u32 {
        self.light.get(i)
    }

    /// Bytes its light takes beside the cube itself (0 when uniform).
    pub fn light_bytes(&self) -> usize {
        self.light.bytes()
    }

    #[inline]
    pub fn set_light(&mut self, i: usize, v: u32) {
        match &mut self.light {
            Light::Uniform(u) => {
                if *u == v {
                    return;
                }
                let u = *u;
                // The narrowest form holding both the old value everywhere and `v`.
                let compact = compact_on();
                self.light = if !compact {
                    Light::Full(Box::new([u; VOLUME]))
                } else if u & !0xFF == v & !0xFF && (u | v) & 0xF0 == 0 {
                    Light::Sky { rest: u & !0xFF, sky: Box::new([(u as u8 & 0xF) * 0x11; VOLUME / 2]) }
                } else if let (Some(a), Some(_)) = (pack16(u), pack16(v)) {
                    Light::Nibbles(Box::new([a; VOLUME]))
                } else {
                    Light::Full(Box::new([u; VOLUME]))
                };
            }
            Light::Sky { rest, sky } => {
                if v & !0xFF == *rest && v & 0xF0 == 0 {
                    set_nibble(sky, i, v);
                    return;
                }
                let (rest, wide) = (*rest, pack16(*rest).is_none() || pack16(v).is_none());
                self.light = if wide {
                    Light::Full(Box::new(std::array::from_fn(|j| rest | nibble(sky, j))))
                } else {
                    Light::Nibbles(Box::new(std::array::from_fn(|j| pack16(rest | nibble(sky, j)).unwrap())))
                };
            }
            Light::Nibbles(n) => match pack16(v) {
                Some(p) => {
                    n[i] = p;
                    return;
                }
                None => self.light = Light::Full(Box::new(std::array::from_fn(|j| unpack16(n[j])))),
            },
            Light::Full(l) => {
                l[i] = v;
                return;
            }
        }
        // Widened above: now it fits.
        self.set_light(i, v);
    }

    pub fn fill_light(&mut self, v: u32) {
        self.light = Light::Uniform(v);
    }

    /// Sets every light value, kept in the narrowest form that holds them.
    pub fn set_light_all(&mut self, l: Box<[u32; VOLUME]>) {
        self.light = Light::of(&l);
    }

    /// As `set_light_all`, from one byte array per channel (sky, R, G, B).
    pub fn set_light_channels(&mut self, l: &[[u8; VOLUME]; 4]) {
        self.light = Light::of_channels(l);
    }

    /// Light in 32-bit words, for a light pass writing cell by cell: every write then a store,
    /// no form changes in between. `narrow_light` when the pass is done (`Lighter`'s drop).
    pub fn widen_light(&mut self) {
        if !matches!(self.light, Light::Full(_)) && compact_on() {
            self.light = Light::Full(self.light.all());
        }
    }

    /// The narrowest form again after `widen_light`.
    pub fn narrow_light(&mut self) {
        // Off, upstream's storage: a pass leaves its cubes as they were written.
        if let (Light::Full(l), true) = (&self.light, compact_on()) {
            self.light = Light::of(l);
        }
    }

    /// Light values `start..start + out.len()` (a row), into `out`.
    pub fn light_row(&self, start: usize, out: &mut [u32]) {
        match &self.light {
            Light::Uniform(v) => out.fill(*v),
            Light::Full(l) => out.copy_from_slice(&l[start..start + out.len()]),
            l => out
                .iter_mut()
                .enumerate()
                .for_each(|(k, o)| *o = l.get(start + k)),
        }
    }

    pub fn uniform_light(&self) -> Option<u32> {
        match &self.light {
            Light::Uniform(v) => Some(*v),
            _ => None,
        }
    }

    pub fn biome(&self, x: usize, z: usize) -> u16 {
        self.biomes.as_ref().map_or(0, |b| b[z * 16 + x])
    }

    // ------------------------------------------------------------ serialization

    /// Layout: palette len u16, palette as u32 (already translated by the caller), bits u8, words,
    /// light tag + data, biome tag + data. Compression is the caller's job.
    pub fn write(&self, out: &mut Vec<u8>, map: impl Fn(u32) -> u32) {
        match &self.blocks {
            Blocks::Uniform(s) => {
                out.extend_from_slice(&1u16.to_le_bytes());
                out.extend_from_slice(&map(*s).to_le_bytes());
                out.push(0);
            }
            Blocks::Packed { palette, bits, words } => {
                out.extend_from_slice(&(palette.len() as u16).to_le_bytes());
                for &p in palette {
                    out.extend_from_slice(&map(p).to_le_bytes());
                }
                out.push(*bits as u8);
                for w in words.iter() {
                    out.extend_from_slice(&w.to_le_bytes());
                }
            }
        }
        match &self.light {
            Light::Uniform(v) => {
                out.push(0);
                out.extend_from_slice(&v.to_le_bytes());
            }
            Light::Full(l) => {
                out.push(1);
                for v in l.iter() {
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
            // chiacraft (light-compact): the packed forms as they are held.
            Light::Nibbles(n) => {
                out.push(2);
                for v in n.iter() {
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
            Light::Sky { rest, sky } => {
                out.push(3);
                out.extend_from_slice(&rest.to_le_bytes());
                out.extend_from_slice(&sky[..]);
            }
        }
        // Bit 0: biomes follow, bit 1: the simulated time, bit 2: the last area edit, bit 3: what
        // else was in cells in older saves, bit 4: placement layouts.
        out.push(
            self.biomes.is_some() as u8
                | ((self.ticked != 0) as u8) << 1
                | ((self.edits != 0) as u8) << 2
                | (!self.extras.is_empty() as u8) << 4,
        );
        if let Some(b) = &self.biomes {
            for v in b.iter() {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        if self.ticked != 0 {
            out.extend_from_slice(&self.ticked.to_le_bytes());
        }
        if self.edits != 0 {
            out.extend_from_slice(&self.edits.to_le_bytes());
        }
        if !self.extras.is_empty() {
            out.extend_from_slice(&(self.extras.len() as u16).to_le_bytes());
            for (i, layout) in &self.extras {
                out.extend_from_slice(&i.to_le_bytes());
                let mut layout = layout.clone();
                layout.map_states(&map);
                out.extend(layout.to_bytes());
            }
        }
    }

    pub fn read(data: &mut &[u8], map: impl Fn(u32) -> u32) -> Option<Cube> {
        let mut r = crate::net::codec::R(*data);
        let n = u16::from_le_bytes(r.take(2)?.try_into().ok()?) as usize;
        let mut palette = Vec::with_capacity(n);
        for _ in 0..n {
            palette.push(map(u32::from_le_bytes(r.take(4)?.try_into().ok()?)));
        }
        let bits = r.take(1)?[0] as u32;
        let blocks = if bits == 0 {
            Blocks::Uniform(*palette.first()?)
        } else {
            if !matches!(bits, 4 | 8 | 16) || palette.len() > 1 << bits {
                return None;
            }
            let count = VOLUME * bits as usize / 64;
            let raw = r.take(count * 8)?;
            let words: Box<[u64]> = raw
                .chunks_exact(8)
                .map(|c| u64::from_le_bytes(c.try_into().unwrap()))
                .collect();
            Blocks::Packed { palette, bits, words }
        };
        let light = match r.take(1)?[0] {
            0 => Light::Uniform(u32::from_le_bytes(r.take(4)?.try_into().ok()?)),
            2 => {
                let raw = r.take(VOLUME * 2)?;
                let mut n = Box::new([0u16; VOLUME]);
                for (d, c) in n.iter_mut().zip(raw.chunks_exact(2)) {
                    *d = u16::from_le_bytes([c[0], c[1]]);
                }
                Light::Nibbles(n)
            }
            3 => {
                let rest = u32::from_le_bytes(r.take(4)?.try_into().ok()?);
                let sky: Box<[u8; VOLUME / 2]> = Box::new(r.take(VOLUME / 2)?.try_into().ok()?);
                // As held: sky in the low byte's nibbles only.
                Light::Sky { rest: rest & !0xFF, sky }
            }
            _ => {
                let raw = r.take(VOLUME * 4)?;
                let mut l = Box::new([0u32; VOLUME]);
                for (d, c) in l.iter_mut().zip(raw.chunks_exact(4)) {
                    *d = u32::from_le_bytes(c.try_into().unwrap());
                }
                // Older saves and full words: narrowed as they come in.
                Light::of(&l)
            }
        };
        let flags = r.take(1)?[0];
        let biomes = if flags & 1 != 0 {
            let mut b = [0u16; 256];
            for (d, c) in b.iter_mut().zip(r.take(512)?.chunks_exact(2)) {
                *d = u16::from_le_bytes([c[0], c[1]]);
            }
            Some(share_biomes(&b))
        } else {
            None
        };
        let ticked = if flags & 2 != 0 { u64::from_le_bytes(r.take(8)?.try_into().ok()?) } else { 0 };
        let edits = if flags & 4 != 0 { u32::from_le_bytes(r.take(4)?.try_into().ok()?) } else { 0 };
        let mut extras = std::collections::BTreeMap::new();
        if flags & 8 != 0 {
            let cells = u16::from_le_bytes(r.take(2)?.try_into().ok()?);
            for _ in 0..cells {
                let i = u16::from_le_bytes(r.take(2)?.try_into().ok()?);
                let n = u16::from_le_bytes(r.take(2)?.try_into().ok()?);
                let mut parts = Vec::with_capacity(n as usize);
                for _ in 0..n {
                    parts.push(map(u32::from_le_bytes(r.take(4)?.try_into().ok()?)));
                }
                if i as usize >= VOLUME {
                    return None;
                }
                extras.insert(i, CellLayout { extras: parts, ..CellLayout::EMPTY });
            }
        }
        if flags & 16 != 0 {
            for _ in 0..r.u16()? {
                let i = r.u16()?;
                if i as usize >= VOLUME {
                    return None;
                }
                let mut layout = CellLayout::get(&mut r)?;
                layout.map_states(&map);
                extras.insert(i, layout);
            }
        }
        *data = r.0;
        Some(Cube { blocks, extras, shape_light: Default::default(), light, biomes, ticked, edits, generated: None })
    }
}

fn bits_for(n: usize) -> u32 {
    match n {
        0..=16 => 4,
        17..=256 => 8,
        _ => 16,
    }
}

/// Values per word as a shift: widths are powers of two (`bits_for`), so a read is shifts and
/// masks instead of a division (most of what reading a block cost).
#[inline]
fn per_shift(bits: u32) -> u32 {
    6 - bits.trailing_zeros()
}

#[inline]
fn take(words: &[u64], bits: u32, i: usize) -> u32 {
    let ps = per_shift(bits);
    let w = words[i >> ps];
    ((w >> ((i as u32 & ((1 << ps) - 1)) * bits)) & ((1u64 << bits) - 1)) as u32
}

#[inline]
fn put(words: &mut [u64], bits: u32, i: usize, v: u32) {
    let ps = per_shift(bits);
    let shift = (i as u32 & ((1 << ps) - 1)) * bits;
    let mask = ((1u64 << bits) - 1) << shift;
    let w = &mut words[i >> ps];
    *w = (*w & !mask) | ((v as u64) << shift);
}

/// Bit of the face pair (`a`, `b`) in a connectivity mask; faces in `DIRS` order.
pub const fn face_pair(a: usize, b: usize) -> u16 {
    let (a, b) = if a < b { (a, b) } else { (b, a) };
    // Pairs (0,1)..(4,5) numbered in order: 5 + 4 + 3 + 2 + 1 = 15 bits.
    1 << (a * (11 - a) / 2 + b - a - 1)
}

pub const ALL_CONNECTED: u16 = 0x7FFF;

/// Faces reachable from face `from` through the inside of a cube with connectivity `conn`.
pub fn exits(conn: u16, from: usize) -> u8 {
    (0..6)
        .filter(|&f| f != from && conn & face_pair(from, f) != 0)
        .fold(0, |m, f| m | 1 << f)
}

impl Cube {
    /// Which faces see each other through blocks `open` lets through: a `face_pair` bit for every
    /// pair joined by a path of open blocks. Used to load only what can be seen.
    pub fn connectivity(&self, open: impl Fn(u32) -> bool) -> u16 {
        if let Some(s) = self.uniform_state() {
            return if open(s) { ALL_CONNECTED } else { 0 };
        }
        let mut states = [0u32; VOLUME];
        self.decode(&mut states);
        let mut free = [0u64; VOLUME / 64];
        for (i, &s) in states.iter().enumerate() {
            if open(s) {
                free[i / 64] |= 1 << (i % 64);
            }
        }
        let mut conn = 0u16;
        let mut stack: Vec<u16> = Vec::new();
        for start in 0..VOLUME {
            if free[start / 64] & 1 << (start % 64) == 0 {
                continue;
            }
            free[start / 64] &= !(1 << (start % 64));
            stack.push(start as u16);
            let mut faces = 0u8;
            while let Some(i) = stack.pop() {
                let i = i as usize;
                let (x, y, z) = (i & 15, i >> 8, (i >> 4) & 15);
                let edge = [x == 0, x == 15, y == 0, y == 15, z == 0, z == 15];
                for (f, &on) in edge.iter().enumerate() {
                    if on {
                        faces |= 1 << f;
                    }
                }
                let mut visit = |n: usize| {
                    if free[n / 64] & 1 << (n % 64) != 0 {
                        free[n / 64] &= !(1 << (n % 64));
                        stack.push(n as u16);
                    }
                };
                if x > 0 {
                    visit(i - 1);
                }
                if x < 15 {
                    visit(i + 1);
                }
                if y > 0 {
                    visit(i - 256);
                }
                if y < 15 {
                    visit(i + 256);
                }
                if z > 0 {
                    visit(i - 16);
                }
                if z < 15 {
                    visit(i + 16);
                }
            }
            for a in 0..6 {
                for b in a + 1..6 {
                    if faces & (1 << a) != 0 && faces & (1 << b) != 0 {
                        conn |= face_pair(a, b);
                    }
                }
            }
            if conn == ALL_CONNECTED {
                break;
            }
        }
        conn
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_grows_palette() {
        let mut c = Cube::uniform(0, 0);
        for i in 0..300 {
            c.set(i * 13 % VOLUME, i as u32 + 1);
        }
        for i in 0..300 {
            assert_eq!(c.get(i * 13 % VOLUME), i as u32 + 1);
        }
        let mut buf = Vec::new();
        c.write(&mut buf, |s| s);
        let back = Cube::read(&mut &buf[..], |s| s).unwrap();
        for i in 0..VOLUME {
            assert_eq!(back.get(i), c.get(i));
        }
    }

    #[test]
    fn extras_stay_with_their_cell() {
        let mut c = Cube::uniform(1, 0);
        c.set(10, 2);
        c.set_extras(10, vec![3, 4]);
        assert_eq!(c.uniform_state(), None);
        let mut buf = Vec::new();
        c.write(&mut buf, |s| s + 100);
        let mut back = Cube::read(&mut &buf[..], |s| s - 100).unwrap();
        assert_eq!(back.extras(10), [3, 4]);
        assert!(back.extras(11).is_empty());
        back.compact();
        assert_eq!(back.extras(10), [3, 4]);
        back.set(10, 5);
        assert!(back.extras(10).is_empty());
    }

    #[test]
    fn the_next_part_stands_for_a_cell() {
        let liquid = |s: u32| s == 3;
        // Not a liquid (3) while there is something else.
        assert_eq!(cell_after(2, &[3, 4], 2, 0, liquid), Some((4, vec![3])));
        assert_eq!(cell_after(4, &[3], 4, 0, liquid), Some((3, vec![])));
        assert_eq!(cell_after(3, &[], 3, 0, liquid), Some((0, vec![])));
        assert_eq!(cell_after(2, &[3, 4], 4, 0, liquid), Some((2, vec![3])));
        assert_eq!(cell_after(2, &[3, 4], 4, 7, liquid), Some((2, vec![3, 7])));
        assert_eq!(cell_after(2, &[3, 4], 2, 7, liquid), Some((7, vec![3, 4])));
        assert_eq!(cell_after(2, &[3, 4], 9, 0, liquid), None);
    }

    #[test]
    fn connectivity() {
        let mut bits = std::collections::HashSet::new();
        for a in 0..6 {
            for b in a + 1..6 {
                assert!(bits.insert(face_pair(a, b)), "pair bits must be distinct");
                assert_eq!(face_pair(a, b), face_pair(b, a));
            }
        }
        assert_eq!(bits.iter().fold(0, |m, b| m | b), ALL_CONNECTED);
        // Solid cube with a straight air tunnel along x: only -X and +X see each other.
        let mut c = Cube::uniform(1, 0);
        for x in 0..16 {
            c.set(index(x, 8, 8), 0);
        }
        let conn = c.connectivity(|s| s == 0);
        assert_eq!(conn, face_pair(0, 1));
        assert_eq!(exits(conn, 0), 0b10);
        assert_eq!(Cube::uniform(0, 0).connectivity(|s| s == 0), ALL_CONNECTED);
        assert_eq!(Cube::uniform(1, 0).connectivity(|s| s == 0), 0);
    }

    #[test]
    fn compact_collapses() {
        let mut c = Cube::uniform(5, 0);
        c.set(10, 7);
        c.set(10, 5);
        c.compact();
        assert_eq!(c.uniform_state(), Some(5));
    }

    /// light-compact: every write reads back exactly, the form widening only as far as needed,
    /// and a write/read round trip keeps form and values.
    #[test]
    fn light_from_channels() {
        let form = |l: &Light| match l {
            Light::Uniform(_) => 0,
            Light::Sky { .. } => 1,
            Light::Nibbles(_) => 2,
            Light::Full(_) => 3,
        };
        // Uniform; sky only; sky with a uniform block light; nibbles; one channel past 15.
        let cases: [fn(usize) -> [u8; 4]; 5] = [
            |_| [15, 0, 0, 0],
            |i| [(i % 16) as u8, 0, 0, 0],
            |i| [(i * 7 % 16) as u8, 3, 3, 3],
            |i| [(i % 16) as u8, (i / 16 % 16) as u8, 0, (i / 256) as u8],
            |i| [(i % 16) as u8, if i == 99 { 35 } else { 2 }, 0, 0],
        ];
        for (k, f) in cases.iter().enumerate() {
            let mut ch = [[0u8; VOLUME]; 4];
            for i in 0..VOLUME {
                let v = f(i);
                for c in 0..4 {
                    ch[c][i] = v[c];
                }
            }
            let words: Box<[u32; VOLUME]> = Box::new(std::array::from_fn(|i| {
                ch[0][i] as u32 | (ch[1][i] as u32) << 8 | (ch[2][i] as u32) << 16 | (ch[3][i] as u32) << 24
            }));
            let (a, b) = (Light::of_channels(&ch), Light::of(&words));
            assert_eq!(form(&a), [0, 1, 1, 2, 3][k], "case {k}");
            assert_eq!(form(&a), form(&b), "case {k}");
            assert!((0..VOLUME).all(|i| a.get(i) == words[i] && b.get(i) == words[i]), "case {k}");
        }
        // Widened for a pass and narrowed after: the same values, the narrow form again.
        let mut c = Cube::uniform(0, 15);
        c.set_light(5, 3);
        c.widen_light();
        assert_eq!(form(&c.light), 3);
        c.set_light(6, 0x0000_0700);
        c.narrow_light();
        assert_eq!(form(&c.light), 2);
        assert!((0..VOLUME).all(|i| c.light(i)
            == match i {
                5 => 3,
                6 => 0x700,
                _ => 15,
            }));
    }

    #[test]
    fn light_forms() {
        for v in [0u32, 0xF, 0x0F0F_0F0F, 0x0A0B_0C0D, 0x0000_0F00] {
            assert_eq!(unpack16(pack16(v).unwrap()), v);
        }
        assert!(pack16(0x10).is_none() && pack16(0x2300_0000).is_none());
        let form = |c: &Cube| match &c.light {
            Light::Uniform(_) => 0,
            Light::Sky { .. } => 1,
            Light::Nibbles(_) => 2,
            Light::Full(_) => 3,
        };
        let mut c = Cube::uniform(0, 15);
        let mut want = [15u32; VOLUME];
        let mut put = |c: &mut Cube, i: usize, v: u32, f: u8| {
            c.set_light(i, v);
            want[i] = v;
            assert_eq!(form(c), f, "after {v:#x} at {i}");
            assert!((0..VOLUME).all(|j| c.light(j) == want[j]));
        };
        put(&mut c, 7, 15, 0);
        put(&mut c, 7, 3, 1);
        put(&mut c, 8, 0, 1);
        put(&mut c, 9, 0x0E0D_0C05, 2);
        put(&mut c, 10, 0x2300_000F, 3);
        let mut out = Vec::new();
        c.write(&mut out, |s| s);
        let back = Cube::read(&mut &out[..], |s| s).unwrap();
        assert!((0..VOLUME).all(|j| back.light(j) == want[j]));
        // Read back, the 35 is still there: full stays full.
        assert_eq!(form(&back), 3);
        // Without the bright one it narrows to nibbles, then to sky only, then uniform.
        c.set_light(10, 15);
        c.mask_light(!0);
        assert_eq!(form(&c), 2);
        c.set_light(9, 15);
        c.mask_light(!0);
        assert_eq!(form(&c), 1);
        let mut out = Vec::new();
        c.write(&mut out, |s| s);
        let back = Cube::read(&mut &out[..], |s| s).unwrap();
        assert_eq!(form(&back), 1);
        assert!((0..VOLUME).all(|j| back.light(j) == c.light(j)));
        c.set_light(7, 15);
        c.set_light(8, 15);
        c.mask_light(!0);
        assert_eq!(form(&c), 0);
        // Sky dropped from a sky-only cube: uniform again.
        c.set_light(1, 4);
        c.mask_light(!0xFF);
        assert_eq!(c.uniform_light(), Some(0));
        let mut row = [0u32; 16];
        c.set_light(17, 0x0300_0002);
        c.light_row(16, &mut row);
        assert_eq!(row[1], 0x0300_0002);
        assert_eq!(row[0], 0);
    }
}
