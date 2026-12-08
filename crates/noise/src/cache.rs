//! Data computed once per column of cubes (heightmaps, biomes) and shared by every cube of it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

const SHARDS: usize = 32;

type Shard<T> = HashMap<(u64, i32, i32), Arc<OnceLock<Arc<T>>>>;

/// Generation runs on many threads at once, so the map is split into locked shards; a shard that
/// grows past its share of the capacity drops a quarter of its entries (clearing it whole made a
/// view of 64, some 13k columns, compute most columns twice).
pub struct ColumnCache<T> {
    shards: [Mutex<Shard<T>>; SHARDS],
    /// chiacraft (near cubes, warm A): atomic, so a cache made before the settings were read can
    /// be sized after (`set_capacity`).
    per_shard: AtomicUsize,
}

impl<T> ColumnCache<T> {
    pub fn new(capacity: usize) -> ColumnCache<T> {
        ColumnCache {
            shards: std::array::from_fn(|_| Mutex::new(HashMap::new())),
            per_shard: AtomicUsize::new(capacity.div_ceil(SHARDS).max(1)),
        }
    }

    /// chiacraft (near cubes, warm A): how many it may hold from now on (a shard over its share
    /// drops a quarter at its next new entry, as before).
    pub fn set_capacity(&self, capacity: usize) {
        self.per_shard
            .store(capacity.div_ceil(SHARDS).max(1), Ordering::Relaxed);
    }

    fn shard(&self, x: i32, z: i32) -> MutexGuard<'_, Shard<T>> {
        let h = crate::hash(0, x as i64, 0, z as i64) as u32;
        self.shards[(h >> 27) as usize % SHARDS]
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// How many cube columns it holds (computed or being computed).
    pub fn len(&self) -> usize {
        self.shards
            .iter()
            .map(|s| s.lock().unwrap_or_else(|e| e.into_inner()).len())
            .sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The value for cube column (`x`, `z`) under `seed` if it is computed already.
    pub fn peek(&self, seed: u64, x: i32, z: i32) -> Option<Arc<T>> {
        self.shard(x, z)
            .get(&(seed, x, z))
            .and_then(|c| c.get().cloned())
    }

    /// chiacraft (load-priority, 12-06): another thread is computing the value for cube column
    /// (`x`, `z`) under `seed` right now: a `get` would wait for it.
    pub fn busy(&self, seed: u64, x: i32, z: i32) -> bool {
        self.shard(x, z)
            .get(&(seed, x, z))
            .is_some_and(|c| c.get().is_none())
    }

    /// The value for cube column (`x`, `z`) under `seed`, computing it with `make` on a miss.
    /// Threads asking while it is computed wait for it: the cubes of a column come together,
    /// and each computed it again.
    pub fn get(&self, seed: u64, x: i32, z: i32, make: impl FnOnce() -> T) -> Arc<T> {
        let cell = {
            let mut map = self.shard(x, z);
            match map.get(&(seed, x, z)) {
                Some(cell) => cell.clone(),
                None => {
                    if map.len() >= self.per_shard.load(Ordering::Relaxed) {
                        let mut n = 0usize;
                        map.retain(|_, _| {
                            n += 1;
                            n % 4 != 0
                        });
                    }
                    map.entry((seed, x, z)).or_default().clone()
                }
            }
        };
        // chiacraft (near-threads, 12-06): time a thread waited here for another computing it.
        if let Some(v) = cell.get() {
            return v.clone();
        }
        let t = std::time::Instant::now();
        let mut ran = false;
        let v = cell
            .get_or_init(|| {
                ran = true;
                Arc::new(make())
            })
            .clone();
        if !ran {
            WAIT_NS.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
            WAITS.fetch_add(1, Ordering::Relaxed);
        }
        v
    }
}

/// chiacraft (near-threads, 12-06): time threads waited in `ColumnCache::get` for another thread
/// computing the same column or grid cell (every cache: heights, biomes, grid starts), and how many
/// waits; read and reset by the client's load line (`core:load_times`).
pub static WAIT_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static WAITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
