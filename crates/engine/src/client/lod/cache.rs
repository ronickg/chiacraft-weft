//! A bounded, disposable cache of finished tile meshes. Collisions replace a slot.
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::{Counts, LodMesh, MAX_QUADS, TileKey};
use rustc_hash::FxHashMap;

// Bump when the packed face or file format changes.
const VERSION: u32 = 10;
// chiacraft (cave-sky, 12-03): the mesher's sources, hashed at build time (`build.rs`): any change to
// them makes a new key, with no hand bump (upstream: VERSION only; nc88 cs8 drew cs7's cached
// sinkhole walls after the mesher changed).
const MESHER: &str = env!("WEFT_LOD_MESHER");
/// chiacraft (tile-key, 12-09): the code that shapes a tile without the selection, view and probe
/// blocks marked in `lod.rs` (and `lod_tops.rs`'s marked bookkeeping), with `terrain_gpu.rs`
/// (`build.rs`); `MESHER` hashed every byte of its files, comments too, so any edit to `lod.rs`
/// made every cached tile again, while `terrain_gpu.rs`'s CPU parts were not in it at all.
const TILE_CODE: &str = env!("WEFT_LOD_TILE_CODE");

// tile-key: skip (key migration only)
// bd43ada27 and d6b334b6b produced the same far geometry. Keep
// the newer key for writes, and recompute the entire older signature on reads.
// Any change to tile-producing code changes TILE_CODE and ends the migration.
const STREAMING_KEY: &str = "6600f143bbc8aac0";
const PRE_STREAMING_KEY: &str = "61bf6bcd8e80b510";
const SPLIT_KEY: &str = "4f1528c59a6ced72";
fn build_id(source: &str) -> u64 {
    let mut h = DefaultHasher::new();
    (VERSION, source).hash(&mut h);
    h.finish()
}

fn code() -> &'static str {
    if crate::config::try_by_name("core:lod_cache_code_rules").is_some_and(|id| crate::config::get(id) == 0.0) {
        MESHER
    } else if TILE_CODE == SPLIT_KEY {
        STREAMING_KEY
    } else {
        TILE_CODE
    }
}
// tile-key: end skip
pub(super) const SLOTS: u64 = 4096;
const MAX_FILE: usize = 128 << 10;
const HEADER: usize = size_of::<Counts>() + 8;

pub(super) struct Entry {
    path: PathBuf,
    alternate: PathBuf,
    signature: u64,
    previous_signature: Option<u64>,
    /// chiacraft (tile-pack, 12-09): the tile's place in the pack (`cache_pack`, with
    /// `core:lod_cache_pack`): its (dim, seed, key) hash; None: slot files, as before.
    pack: Option<(std::sync::Arc<super::cache_pack::Pack>, u64)>,
    /// chiacraft (pack-parts, 12-09): the signature's parts, stored beside the tile in the pack so a
    /// stale one says what changed: the build (`VERSION`, `MESHER`), the terrain's signature, the
    /// columns' (and edits') hash, and the flags (`cells`, `imported`, `form`) as bits.
    parts: [u64; 4],
    /// chiacraft (pack-early, 12-09): made before its imported columns came (`Lod`'s ask):
    /// never stored, and its place's last tile taken whatever its columns hash.
    early: bool,
    /// Tree crowns reach beyond the column sampling margin. Keep the last complete
    /// tile on disk until the wider footprint used by ImportSites::sig is ready.
    sites_pending: bool,
}

/// Pack entries: signature, checksum, the parts, then the compressed tile.
const PARTS: usize = 32;

impl Entry {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        dir: &Path,
        dim: u32,
        seed: u64,
        key: TileKey,
        terrain: u64,
        columns: u64,
        cells: bool,
        form: (bool, bool, bool, bool, bool, bool, u8, u8),
        (past, sites_pending): (u64, bool),
    ) -> Self {
        let mut hash = DefaultHasher::new();
        (dim, seed, key).hash(&mut hash);
        let address = hash.finish();
        let slot = address % SLOTS;
        let other = (slot + ((address >> 32) | 1)) % SLOTS;
        // chiacraft (lod-ab, 12-03): the merged-cell form (`cells`: `core:lod_merge` and the cubes'
        // reach, `wants_cells`) is in the key: a tile made in whole cells and the same tile made a
        // column wide shared one entry wherever their column hashes matched. And (lod-ab fb1) an
        // imported world's tiles have no far forest of ours (`imported`). And (lod-ab step 2)
        // `form`: `core:lod_crowns`, which changes merged cells' trees, and `core:lod_leaf_table`,
        // how far leaves carry their tint; and (worldpass) `core:lod_cull_filled`; and (lod-morph)
        // `core:lod_prefilter` at the tile's level (`super::prefilter`); and (forest-floor)
        // `core:far_forest_floor`, the floor patches' colour on the tops; and (farwalls) whether the tile is at
        // `core:lod_canopy_level` or above (risers' grass canopy); and (far-tree-cover, 12-08) whether the
        // tile has plants at this `core:lod_detail` (`far_plant_levels`): 0 none, else (12-09) the records a
        // cell may carry (`far_plant_samples`), and `core:far_plant_tint`.
        let imported = super::imported(dim);
        // chiacraft (far-trees-past-import, 12-10): and `past`, what our far trees over it depend on in an
        // imported world (`super::past_import_sig`: the regions on their way, those with saved columns
        // there); 0 outside one.
        let current = code();
        // chiacraft (far-relief, 12-09): `core:far_span_ao`, a structure's corner shade from its spans.
        let ao = super::span_ao();
        // chiacraft (far-thin, 12-10): `core:far_thin`, thin blocks' own boxes in merged cells.
        let thin = super::far_thin();
        // chiacraft (lod-redesign stage 2, 12-10): `core:far_glass_see`, far glass in the see-through part.
        let glass = super::far_glass_see();
        // chiacraft (lod-redesign, 12-10): `core:lod_prefilter_wet`, where the tile is prefiltered.
        let wet = super::prefilter(key.level) && super::prefilter_wet();
        let signature = |source: &str| {
            let mut h = hash.clone();
            (VERSION, source, terrain, columns, cells, imported, form, past).hash(&mut h);
            (ao, thin, glass, wet).hash(&mut h);
            h.finish()
        };
        // chiacraft (pack-form, 12-09, `core:lod_cache_form_place`): in the pack a tile made in
        // merged cells and the same tile made a column wide have places of their own. PE: near the
        // camera on and after the 20x leg one replaced the other (stale by flags, 60-210 a 10 s
        // line), each visit undoing the last.
        let place = if cells && form_place() {
            let mut h = DefaultHasher::new();
            (address, "cells").hash(&mut h);
            h.finish()
        } else {
            address
        };
        let pack = super::cache_pack::get(dir).map(|p| (p, place));
        let build = build_id(current);
        let flags = [cells, imported, form.0, form.1, form.2, form.3, form.4, form.5]
            .iter()
            .enumerate()
            .fold(0u64, |bits, (i, &on)| bits | (on as u64) << i)
            | (form.6 as u64) << 8
            | (form.7 as u64) << 16
            // Stand-ins compare these flags before the full column signature is known.
            | (ao as u64) << 24
            | (thin as u64) << 25
            | (glass as u64) << 26
            | (wet as u64) << 27
            | ((past != 0) as u64) << 28;
        Self {
            path: dir.join(format!("{slot:03x}")),
            alternate: dir.join(format!("{other:03x}")),
            signature: signature(current),
            previous_signature: (TILE_CODE == SPLIT_KEY && current == STREAMING_KEY).then(|| signature(PRE_STREAMING_KEY)),
            pack,
            parts: [build, terrain, columns, flags],
            early: false,
            sites_pending,
        }
    }

    pub(super) fn set_early(&mut self, early: bool) {
        self.early = early;
    }

    fn accepts(&self, signature: u64) -> bool {
        signature == self.signature || self.previous_signature == Some(signature)
    }

    pub(super) fn load(&mut self, key: TileKey) -> Option<LodMesh> {
        if let Some((pack, address)) = &self.pack {
            use super::cache_pack::Outcome;
            let (outcome, mesh) = match pack.load(*address) {
                Some(raw) if raw.len() >= 16 + PARTS && self.accepts(u64::from_le_bytes(raw[..8].try_into().unwrap())) => {
                    let mesh = self.decode_split(key, &raw[..16], &raw[16 + PARTS..]);
                    (if mesh.is_some() { Outcome::Hit } else { Outcome::Miss }, mesh)
                }
                Some(raw) if raw.len() >= 16 + PARTS => {
                    let stored: [u64; 4] = std::array::from_fn(|i| u64::from_le_bytes(raw[16 + i * 8..24 + i * 8].try_into().unwrap()));
                    let mut differs: [bool; 4] = std::array::from_fn(|i| stored[i] != self.parts[i]);
                    // A compatible build with changed columns is still a column miss.
                    if differs[0] && self.previous_signature.is_some() && stored[0] == build_id(PRE_STREAMING_KEY) {
                        differs[0] = false;
                    }
                    // Early: the last tile here, made from whole columns, stands in until they come.
                    if self.early && differs == [false, false, true, false] && stored[2] != empty_columns() {
                        let signature = u64::from_le_bytes(raw[..8].try_into().unwrap());
                        if let Some(mesh) = self.decode_with(signature, key, &raw[..16], &raw[16 + PARTS..]) {
                            pack.note(Outcome::Early);
                            return Some(mesh);
                        }
                    }
                    stale_example(key, &stored, &self.parts);
                    (Outcome::Stale(differs), None)
                }
                _ => (Outcome::Miss, None),
            };
            pack.note(outcome);
            return mesh;
        }
        let mut first_occupied = false;
        let mut write_alternate = false;
        for (i, path) in [&self.path, &self.alternate].into_iter().enumerate() {
            let Ok(mut file) = File::open(path) else {
                write_alternate = i == 1 && first_occupied;
                continue;
            };
            first_occupied |= i == 0;
            let mut tag = [0; 8];
            if file.read_exact(&mut tag).is_err() || !self.accepts(u64::from_le_bytes(tag)) {
                continue;
            }
            let mut data = Vec::from(tag);
            file.take(MAX_FILE as u64 - 7).read_to_end(&mut data).ok()?;
            if let Some(mesh) = self.decode(key, &data) {
                return Some(mesh);
            }
            write_alternate = i == 1;
            break;
        }
        if write_alternate {
            std::mem::swap(&mut self.path, &mut self.alternate);
        }
        None
    }

    fn decode(&self, key: TileKey, data: &[u8]) -> Option<LodMesh> {
        if data.len() > MAX_FILE {
            return None;
        }
        self.decode_split(key, data.get(..16)?, data.get(16..)?)
    }

    /// A tile from its head (signature, checksum) and its compressed bytes.
    fn decode_split(&self, key: TileKey, head: &[u8], compressed: &[u8]) -> Option<LodMesh> {
        let signature = u64::from_le_bytes(head.get(..8)?.try_into().ok()?);
        if !self.accepts(signature) {
            return None;
        }
        self.decode_with(signature, key, head, compressed)
    }

    /// `decode_split` for a tile stored under `signature`.
    fn decode_with(&self, signature: u64, key: TileKey, head: &[u8], compressed: &[u8]) -> Option<LodMesh> {
        if head.len() != 16 || head[..8] != signature.to_le_bytes() || compressed.len() > MAX_FILE {
            return None;
        }
        let size = u32::from_le_bytes(compressed.get(..4)?.try_into().ok()?) as usize;
        if !(HEADER..=HEADER + MAX_QUADS * 16).contains(&size)
            || (size - HEADER) % 16 != 0
            || head[8..16] != checksum(compressed).to_le_bytes()
        {
            return None;
        }
        let raw = lz4_flex::decompress_size_prepended(compressed).ok()?;
        if raw.len() != size {
            return None;
        }
        let y = (i32::from_le_bytes(raw[..4].try_into().ok()?), i32::from_le_bytes(raw[4..8].try_into().ok()?));
        let counts: Counts = bytemuck::pod_read_unaligned(&raw[8..HEADER]);
        let n = (size - HEADER) / 16;
        if counts.iter().flatten().map(|&n| n as u64).sum::<u64>() != n as u64 || y.1.checked_sub(y.0)? < 0 {
            return None;
        }
        let quads = raw[HEADER..]
            .chunks_exact(16)
            .map(bytemuck::pod_read_unaligned)
            .collect();
        Some(LodMesh { key, counts, y, quads })
    }

    pub(super) fn store(&self, mesh: &LodMesh) {
        if mesh.quads.len() > MAX_QUADS || no_write() || self.early || self.sites_pending {
            return;
        }
        let mut raw = Vec::with_capacity(HEADER + mesh.quads.len() * 16);
        raw.extend_from_slice(&mesh.y.0.to_le_bytes());
        raw.extend_from_slice(&mesh.y.1.to_le_bytes());
        raw.extend_from_slice(bytemuck::bytes_of(&mesh.counts));
        raw.extend_from_slice(bytemuck::cast_slice(&mesh.quads));
        let data = lz4_flex::compress_prepend_size(&raw);
        if data.len() + 16 > MAX_FILE {
            return;
        }
        if let Some((pack, address)) = &self.pack {
            let mut bytes = Vec::with_capacity(16 + PARTS + data.len());
            bytes.extend_from_slice(&self.signature.to_le_bytes());
            bytes.extend_from_slice(&checksum(&data).to_le_bytes());
            for part in self.parts {
                bytes.extend_from_slice(&part.to_le_bytes());
            }
            bytes.extend_from_slice(&data);
            pack.store(*address, bytes);
            return;
        }
        // The write limiter's queue (below) is for slot files; the pack writes behind itself.
        if write_rate().is_some() {
            later(self.path.clone(), self.signature, data);
            return;
        }
        write_entry(&self.path, self.signature, &data);
    }
}

/// chiacraft (pack-form, 12-09): `core:lod_cache_form_place`, on; 0: one place a tile, its forms
/// replacing each other, as before.
fn form_place() -> bool {
    crate::config::try_by_name("core:lod_cache_form_place").is_none_or(|id| crate::config::get(id) > 0.5)
}

/// The columns hash of a tile with no saved columns (`tile_columns` hashing nothing).
fn empty_columns() -> u64 {
    DefaultHasher::new().finish()
}

/// chiacraft (pack-parts, 12-09): the first few stale tiles of a run, each with its stored and
/// current signature parts (build, terrain, columns, flags), on the load channel.
fn stale_example(key: TileKey, stored: &[u64; 4], now: &[u64; 4]) {
    static SHOWN: AtomicU64 = AtomicU64::new(0);
    if SHOWN.fetch_add(1, Ordering::Relaxed) < 8 {
        log::info!(
            target: "load",
            "far tile cache pack: stale tile {key:?}: stored build {:016x} terrain {:016x} columns {:016x} flags {:b}; now {:016x} {:016x} {:016x} {:b}",
            stored[0],
            stored[1],
            stored[2],
            stored[3],
            now[0],
            now[1],
            now[2],
            now[3]
        );
    }
}

fn write_entry(path: &Path, signature: u64, data: &[u8]) {
    replace(path, |file| {
        file.write_all(&signature.to_le_bytes())?;
        file.write_all(&checksum(data).to_le_bytes())?;
        file.write_all(data)
    });
}

/// chiacraft (lod-cache-rate, 12-09, `core:lod_cache_write_rate`): tile files written a second by one
/// background writer, `None` at 0 (each written at once by the mesh job, as before). M1b (shared cold
/// pair, 5090): with no tile files written the far readers' starvation was gone in both games (0 stall
/// seconds against 2-11, reads 5500 a second against 700-2100): a flight wrote thousands of new files
/// a second, and each new file's scan held up the server's region opens.
fn write_rate() -> Option<u32> {
    let rate = crate::config::try_by_name("core:lod_cache_write_rate").map_or(64.0, crate::config::get);
    (rate >= 1.0).then_some(rate as u32)
}

/// Tiles waiting for the writer at most; more are dropped (the cache is disposable: a dropped tile
/// is made again on its next visit).
const WRITE_QUEUE: usize = 512;

type WriteJob = (PathBuf, u64, Vec<u8>);

/// chiacraft (lod-cache-rate): `store`'s write for the writer thread, dropped when its queue is full.
fn later(path: PathBuf, signature: u64, data: Vec<u8>) {
    static TX: std::sync::OnceLock<crossbeam_channel::Sender<WriteJob>> = std::sync::OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = crossbeam_channel::bounded::<WriteJob>(WRITE_QUEUE);
        let _ = std::thread::Builder::new()
            .name("lod-cache-writer".into())
            .spawn(move || writer(rx));
        tx
    });
    if tx.try_send((path, signature, data)).is_err() {
        WRITES[1].fetch_add(1, Ordering::Relaxed);
    }
}

/// Tile files written and dropped since the last writer line.
static WRITES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// chiacraft (lod-cache-rate): writes the queued tiles at `core:lod_cache_write_rate` a second at
/// most, dropping the oldest when half the queue is behind (the tiles flown past), and
/// says every 10 s what it wrote and dropped.
fn writer(rx: crossbeam_channel::Receiver<WriteJob>) {
    use std::time::{Duration, Instant};
    let mut line = Instant::now();
    let mut next = Instant::now();
    while let Ok(mut job) = rx.recv() {
        // Far behind (half the queue): the oldest dropped, the tiles flown past.
        while rx.len() >= WRITE_QUEUE / 2 {
            let Ok(newer) = rx.try_recv() else { break };
            WRITES[1].fetch_add(1, Ordering::Relaxed);
            job = newer;
        }
        write_one(&job);
        next = pace(next);
        if line.elapsed() >= Duration::from_secs(10) {
            line = Instant::now();
            let written = WRITES[0].swap(0, Ordering::Relaxed);
            let dropped = WRITES[1].swap(0, Ordering::Relaxed);
            if written + dropped > 0 {
                log::info!(
                    "lod cache: {written} tile files written, {dropped} dropped in 10 s (at most {} a second, core:lod_cache_write_rate)",
                    write_rate().unwrap_or(0)
                );
            }
        }
    }

    fn write_one(job: &WriteJob) {
        write_entry(&job.0, job.1, &job.2);
        WRITES[0].fetch_add(1, Ordering::Relaxed);
    }

    /// Sleeps till the next write's turn at the rate now set; the next turn.
    fn pace(next: Instant) -> Instant {
        let gap = Duration::from_secs_f64(1.0 / write_rate().unwrap_or(1_000_000) as f64);
        let now = Instant::now();
        let at = next.max(now.checked_sub(gap).unwrap_or(now)) + gap;
        if at > now {
            std::thread::sleep(at - now);
        }
        at
    }
}

// tile-key: skip (storage only, no change to ordinary mesh contents)
/// The native GPU far path bypasses Entry. Cache its two deterministic CPU
/// inputs independently: terrain need not wait for the grove worker. GPU
/// buffers and their frame-specific offsets are always rebuilt locally.
pub(super) struct FarInputs {
    dir: PathBuf,
    dim: u32,
    seed: u64,
    signature: u64,
}

impl FarInputs {
    pub(super) fn new(dir: &Path, dim: u32, seed: u64, terrain: u64, custom: &[usize]) -> Self {
        let mut h = DefaultHasher::new();
        (VERSION, code(), terrain, custom).hash(&mut h);
        Self { dir: dir.to_owned(), dim, seed, signature: h.finish() }
    }

    pub(super) fn heights(&self, key: TileKey, features: usize, make: impl FnOnce() -> Vec<i32>) -> Vec<i32> {
        let count = features * crate::gpu_layout::terrain::far_lod::SAMPLES as usize;
        if count == 0 || crate::client::terrain_gpu::checking() {
            return make();
        }
        self.cached(key, None, count..=count, make)
    }

    pub(super) fn groves(&self, key: TileKey, imported: bool, make: impl FnOnce() -> Vec<[u32; 4]>) -> Vec<[u32; 4]> {
        self.cached(key, Some(imported), 0..=crate::gpu_layout::terrain::far_lod::TREES as usize, make)
    }

    fn cached<T: bytemuck::Pod>(
        &self,
        key: TileKey,
        grove_import: Option<bool>,
        count: std::ops::RangeInclusive<usize>,
        make: impl FnOnce() -> Vec<T>,
    ) -> Vec<T> {
        let Some(pack) = super::cache_pack::get(&self.dir) else { return make() };
        let mut h = DefaultHasher::new();
        // Imports roll off tall trees even outside the imported grid.
        let groves = grove_import.is_some();
        let kind = if grove_import == Some(true) { "import-groves-v1" } else { "far-input-v1" };
        (kind, self.dim, self.seed, key, groves).hash(&mut h);
        let address = h.finish();
        self.signature.hash(&mut h);
        let signature = h.finish().to_le_bytes();
        let decode = |bytes: Vec<u8>| -> Option<Vec<T>> {
            let data = bytes.get(16..)?;
            if bytes[..8] != signature || bytes[8..16] != checksum(data).to_le_bytes() {
                return None;
            }
            let size = u32::from_le_bytes(data.get(..4)?.try_into().ok()?) as usize;
            let n = size / size_of::<T>();
            if size % size_of::<T>() != 0 || !count.contains(&n) {
                return None;
            }
            let mut values = vec![T::zeroed(); n];
            let read = lz4_flex::block::decompress_into(&data[4..], bytemuck::cast_slice_mut(&mut values)).ok()?;
            (read == size).then_some(values)
        };
        let hit = pack.load(address).and_then(decode);
        pack.note_input(groves, hit.is_some());
        if let Some(values) = hit {
            return values;
        }
        let values = make();
        if !no_write()
            && grove_import.is_none_or(|import| import == super::imported(self.dim) && (!import || super::far_trees_past_import()))
            && count.contains(&values.len())
            && std::mem::size_of_val(values.as_slice()) <= MAX_FILE
        {
            let data = lz4_flex::compress_prepend_size(bytemuck::cast_slice(&values));
            let mut bytes = Vec::with_capacity(16 + data.len());
            bytes.extend_from_slice(&signature);
            bytes.extend_from_slice(&checksum(&data).to_le_bytes());
            bytes.extend_from_slice(&data);
            pack.store(address, bytes);
        }
        values
    }
}
// tile-key: end skip

/// The small height index lets selection descend directly to cached detail on a new visit.
/// Geometry still goes through Entry::load with the current terrain and saved-column signatures.
pub(super) type Heights = FxHashMap<TileKey, (i32, i32)>;

// A pack can hold a full panorama and a zoom pass. The old two-choice slot
// count is unrelated to its capacity. Keep each view index under 321 KiB.
pub(super) const VIEW_ROWS: usize = 16_384;

fn view_file(dir: &Path, dim: u32, seed: u64, terrain: u64) -> (PathBuf, [u8; 8]) {
    let mut hash = DefaultHasher::new();
    (dim, seed).hash(&mut hash);
    // At most 64 world/dimension indices, about 20 MiB across all worlds.
    let path = dir.join(format!("view-{:02x}", hash.finish() % 64));
    (VERSION, code(), terrain).hash(&mut hash);
    (path, hash.finish().to_le_bytes())
}

pub(super) fn read_heights(dir: &Path, dim: u32, seed: u64, terrain: u64) -> Heights {
    let read = || -> Option<Heights> {
        let mut data = Vec::new();
        let (path, signature) = view_file(dir, dim, seed, terrain);
        File::open(path)
            .ok()?
            .take(17 + VIEW_ROWS as u64 * 20)
            .read_to_end(&mut data)
            .ok()?;
        let rows = data.get(16..)?;
        if rows.len() % 20 != 0 || rows.len() / 20 > VIEW_ROWS || data[..8] != signature || data[8..16] != checksum(rows).to_le_bytes()
        {
            return None;
        }
        let mut heights = Heights::default();
        for row in rows.chunks_exact(20) {
            let [level, x, z, lo, hi] = std::array::from_fn(|i| i32::from_le_bytes(row[i * 4..i * 4 + 4].try_into().unwrap()));
            if (0..=super::MAX_LEVEL as i32).contains(&level) && lo <= hi {
                heights.insert(TileKey { level: level as u32, x, z }, (lo, hi));
            }
        }
        Some(heights)
    };
    read().unwrap_or_default()
}

pub(super) fn write_heights(dir: &Path, dim: u32, seed: u64, terrain: u64, tiles: impl Iterator<Item = (TileKey, (i32, i32))>) {
    let mut rows = Vec::new();
    for (key, (lo, hi)) in tiles.filter(|(_, (lo, hi))| lo <= hi).take(VIEW_ROWS) {
        for value in [key.level as i32, key.x, key.z, lo, hi] {
            rows.extend_from_slice(&value.to_le_bytes());
        }
    }
    let (path, signature) = view_file(dir, dim, seed, terrain);
    replace(&path, |file| {
        file.write_all(&signature)?;
        file.write_all(&checksum(&rows).to_le_bytes())?;
        file.write_all(&rows)
    });
}

/// chiacraft (tile-pack, 12-09): the pack's waiting tiles written and its index saved (the far
/// terrain let go), waiting at most two seconds.
pub(super) fn flush(dir: &Path) {
    super::cache_pack::flush(dir, std::time::Duration::from_secs(2));
}

/// chiacraft (far-readers, 12-08, `core:lod_cache_no_write`): a test of whether this cache's file
/// writes (one new file per tile) stall other file work: tiles still read from it, none written.
fn no_write() -> bool {
    crate::config::try_by_name("core:lod_cache_no_write").is_some_and(|id| crate::config::get(id) > 0.5)
}

// A second client can use the same cache, or an edit can catch a job in flight.
fn replace(path: &Path, write: impl FnOnce(&mut File) -> std::io::Result<()>) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let tmp = path.with_extension(format!("{}.{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let open = || File::create(&tmp);
    let file = open().or_else(|e| {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(e);
        }
        fs::create_dir_all(path.parent().unwrap())?;
        open()
    });
    let Ok(mut file) = file else { return };
    let written = write(&mut file);
    drop(file);
    if written.and_then(|_| fs::rename(&tmp, path)).is_err() {
        let _ = fs::remove_file(tmp);
    }
}

pub(super) fn checksum(data: &[u8]) -> u64 {
    let mut hash = DefaultHasher::new();
    hash.write(data);
    hash.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mesh_round_trip_and_invalid_entries() {
        let dir = std::env::temp_dir().join(format!("weft-lod-cache-{}-{:?}", std::process::id(), std::thread::current().id()));
        fs::create_dir_all(&dir).unwrap();
        let key = TileKey { level: 4, x: -3, z: 8 };
        let mut entry = Entry::new(&dir, 3, 42, key, 17, 21, false, (false, false, false, false, false, false, 0, 0), (0, false));
        let mut counts = Counts::default();
        counts[0][3] = 1;
        counts[2][1] = 1;
        let mesh = LodMesh { key, counts, y: (-64, 120), quads: vec![[7, 6, 5, 4], [9, 10, 11, 12]] };
        entry.store(&mesh);
        let loaded = entry.load(key).unwrap();
        assert_eq!((loaded.counts, loaded.y, loaded.quads), (mesh.counts, mesh.y, mesh.quads));
        let bytes = fs::read(&entry.path).unwrap();
        for (terrain, edits) in [(18, 21), (17, 22)] {
            assert!(
                Entry::new(&dir, 3, 42, key, terrain, edits, false, (false, false, false, false, false, false, 0, 0), (0, false))
                    .decode(key, &bytes)
                    .is_none()
            );
        }
        for len in 0..bytes.len() {
            assert!(entry.decode(key, &bytes[..len]).is_none());
        }
        let mut corrupt = bytes;
        *corrupt.last_mut().unwrap() ^= 1;
        assert!(entry.decode(key, &corrupt).is_none());
        let other = TileKey { level: 0, x: -19, z: 32 };
        let heights = Heights::from_iter([(key, mesh.y), (other, (-5, 17))]);
        write_heights(&dir, 3, 42, 17, heights.iter().map(|(&k, &y)| (k, y)));
        assert_eq!(read_heights(&dir, 3, 42, 17), heights);
        assert!(read_heights(&dir, 3, 42, 18).is_empty());
        assert!(read_heights(&dir, 3, 43, 17).is_empty());
        fs::remove_file(view_file(&dir, 3, 42, 17).0).unwrap();
        fs::remove_file(entry.path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
