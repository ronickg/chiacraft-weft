//! chiacraft (memory-cuts): a cube's biomes (one per column, 256 of them) shared between the
//! cubes that have the same: every cube of a column and most columns of a biome do. Each cube
//! carried its own 512 B box, and the client a copy for its column besides (about 110 MB at a
//! view of 32 and 850 MB at 64; reports/light-memory-mods-study.md, after FerriteCore's dedup).
//! Shared by value, not by column: cave biomes may differ by depth.

use std::sync::{Arc, LazyLock, Mutex, Weak};

use rustc_hash::FxHashMap;

/// A cube's biomes, `[z * 16 + x]`, shared (`share`).
pub type Biomes = Arc<[u16; 256]>;

const SHARDS: usize = 16;

#[derive(Default)]
struct Shard {
    map: FxHashMap<[u16; 256], Weak<[u16; 256]>>,
    /// Past this many entries the dead ones are dropped (then twice what is left, at least 256).
    cap: usize,
}

static TABLE: LazyLock<[Mutex<Shard>; SHARDS]> = LazyLock::new(|| std::array::from_fn(|_| Mutex::new(Shard::default())));

/// The one shared copy of `b`: the same array as every other cube's with these biomes while any
/// of them lives.
pub fn share(b: [u16; 256]) -> Biomes {
    use std::hash::{BuildHasher, BuildHasherDefault};
    let h = BuildHasherDefault::<rustc_hash::FxHasher>::default().hash_one(b);
    let mut s = TABLE[(h >> 59) as usize % SHARDS].lock().unwrap_or_else(|e| e.into_inner());
    if let Some(a) = s.map.get(&b).and_then(Weak::upgrade) {
        return a;
    }
    let a = Arc::new(b);
    if s.map.len() >= s.cap {
        s.map.retain(|_, w| w.strong_count() > 0);
        s.cap = (s.map.len() * 2).max(256);
    }
    s.map.insert(b, Arc::downgrade(&a));
    a
}

/// How many distinct biome arrays are alive, and their bytes (for a memory line).
pub fn live() -> (usize, usize) {
    let n: usize = TABLE
        .iter()
        .map(|s| s.lock().unwrap_or_else(|e| e.into_inner()).map.values().filter(|w| w.strong_count() > 0).count())
        .sum();
    (n, n * 512)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_biomes_are_one_array() {
        let mut b = [3u16; 256];
        b[7] = 9;
        let (x, y) = (share(b), share(b));
        assert!(Arc::ptr_eq(&x, &y));
        assert!(!Arc::ptr_eq(&x, &share([3; 256])));
        assert_eq!(x[7], 9);
    }

    /// A cube's biomes come back from its bytes the same, and as the one shared array.
    #[test]
    fn biomes_round_trip_shared() {
        use crate::world::cube::Cube;
        let mut b = [0u16; 256];
        for (i, v) in b.iter_mut().enumerate() {
            *v = (i % 5) as u16 + 1;
        }
        let mut cube = Cube::uniform(1, 0);
        cube.biomes = Some(share(b));
        let mut bytes = Vec::new();
        cube.write(&mut bytes, |s| s);
        let back = Cube::read(&mut &bytes[..], |s| s).expect("reads back");
        let got = back.biomes.clone().expect("biomes kept");
        assert_eq!(*got, b);
        assert!(Arc::ptr_eq(&got, cube.biomes.as_ref().unwrap()));
        assert_eq!(back.biome(3, 2), b[2 * 16 + 3]);
    }
}
