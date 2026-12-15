//! chiacraft (lod-ab, 11-28): saved far columns kept compact, in blocks of 64 x 64 columns (the
//! unit of Distant Horizons' sections and of our level-0 tiles), and paged to disk.
//!
//! Upstream the client kept each column as its own `LodColumn` behind an `Arc` in a `BTreeMap`:
//! some 145 bytes a column with its spans' own allocation, 7.7 GB for an imported world's 53
//! million columns (lu29; the server keeps only the regions near players). Here a column is one
//! 20-byte record and its spans 12 bytes each in its block's one list (lu32: 1.7 GB); a column
//! is made a `LodColumn` again only when a tile asks for it.
//!
//! Paged (`ColumnStore::paged`, `core:lod_memory`), a block is written once, lz4-packed, to a
//! swap file when it is made, and only the blocks used last are held, up to a budget; another is
//! read back when a tile asks for it, as Distant Horizons reads its sections from its database
//! and Voxy its sections from RocksDB, both behind an LRU. Coarse tiles mostly read the merged
//! cells (`client::lod::merge`), which stay, so what is held is the near tiles' blocks. Which
//! columns a block has stays in memory (a 512-byte mask), so asking whether a cell has any
//! saved column never reads the disk.
//!
//! Blocks are shared (`Arc`), so a tile job's copy of the store costs a block list, and a change
//! makes only the blocks it touches again. A block's bytes on disk never change: a changed block
//! is a new one.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use glam::IVec2;
use rustc_hash::FxHashMap;

use super::lod_tops::{LodColumn, Span};

const SHIFT: i32 = 6;
const SIDE: i32 = 1 << SHIFT;
const COLUMNS: usize = (SIDE * SIDE) as usize;
const MASK_WORDS: usize = COLUMNS / 64;

/// One column, its spans `spans[at..at + len]` of its block.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Record {
    top: u32,
    under: u32,
    light: u32,
    /// A block of 4,096 columns may hold more than 65,535 spans (a dense town): u32.
    at: u32,
    y: i16,
    len: u8,
    /// Its `removed_scatter` is in the block's `scatter` (rare: a felled grove's sites).
    scatter: bool,
    /// chiacraft (far-cover): `LodColumn::plant`.
    plant: u32,
    /// chiacraft (farwater-beds, 12-06): `LodColumn::water` and `water_y`.
    water: u32,
    water_y: i32,
}

/// chiacraft (farwater-beds, 12-06): a record's bytes on disk (32: `water` and `water_y` added).
const RECORD_BYTES: usize = 32;

/// A span with heights as i16 (distant tiles keep heights as i16 too).
#[derive(Clone, Copy, PartialEq, Eq)]
struct Packed {
    bottom: i16,
    top: i16,
    block: u32,
    light: u32,
}

/// The saved columns of 64 x 64.
#[derive(Clone, Default)]
struct Block {
    /// Per column (z * 64 + x), 1 + its record's index, 0 for none.
    index: Vec<u16>,
    records: Vec<Record>,
    spans: Vec<Packed>,
    scatter: FxHashMap<u16, Vec<u32>>,
}

fn clamp16(v: i32) -> i16 {
    v.clamp(i16::MIN as i32, i16::MAX as i32) as i16
}

impl Block {
    fn get(&self, i: usize, x: i32, z: i32) -> Option<LodColumn> {
        let r = *self
            .records
            .get((*self.index.get(i)?).checked_sub(1)? as usize)?;
        let spans = self.spans[r.at as usize..r.at as usize + r.len as usize]
            .iter()
            .map(|s| Span { bottom: s.bottom as i32, top: s.top as i32, block: s.block, light: s.light })
            .collect();
        let removed_scatter = if r.scatter { self.scatter.get(&(i as u16)).cloned().unwrap_or_default() } else { Vec::new() };
        Some(LodColumn {
            x,
            z,
            y: r.y as i32,
            top: r.top,
            under: r.under,
            light: r.light,
            spans,
            removed_scatter,
            plant: r.plant,
            water: r.water,
            water_y: r.water_y,
        })
    }

    /// chiacraft (rf2, `core:alloc_reuse`): `get` into `out`, its lists refilled in place.
    fn get_into(&self, i: usize, x: i32, z: i32, out: &mut LodColumn) -> bool {
        let Some(r) = self
            .index
            .get(i)
            .and_then(|&n| n.checked_sub(1))
            .and_then(|n| self.records.get(n as usize))
            .copied()
        else {
            return false;
        };
        out.spans.clear();
        out.spans.extend(
            self.spans[r.at as usize..r.at as usize + r.len as usize]
                .iter()
                .map(|s| Span { bottom: s.bottom as i32, top: s.top as i32, block: s.block, light: s.light }),
        );
        out.removed_scatter.clear();
        if r.scatter
            && let Some(s) = self.scatter.get(&(i as u16))
        {
            out.removed_scatter.extend_from_slice(s);
        }
        (out.x, out.z, out.y, out.top, out.under, out.light) = (x, z, r.y as i32, r.top, r.under, r.light);
        (out.plant, out.water, out.water_y) = (r.plant, r.water, r.water_y);
        true
    }

    /// Made again from its columns as they are after `changes` (None: gone).
    fn rebuilt(&self, origin: IVec2, changes: &FxHashMap<usize, Option<&LodColumn>>) -> Block {
        let mut out = Block { index: vec![0; COLUMNS], ..Block::default() };
        for i in 0..COLUMNS {
            let (x, z) = (origin.x + (i as i32 % SIDE), origin.y + (i as i32 / SIDE));
            let col = match changes.get(&i) {
                Some(new) => new.cloned(),
                None => self.get(i, x, z),
            };
            let Some(col) = col else { continue };
            let at = out.spans.len();
            out.spans
                .extend(col.spans.iter().take(u8::MAX as usize).map(|s| Packed {
                    bottom: clamp16(s.bottom),
                    top: clamp16(s.top),
                    block: s.block,
                    light: s.light,
                }));
            let scatter = !col.removed_scatter.is_empty();
            if scatter {
                out.scatter.insert(i as u16, col.removed_scatter);
            }
            out.records.push(Record {
                y: clamp16(col.y),
                top: col.top,
                under: col.under,
                light: col.light,
                at: at as u32,
                len: (out.spans.len() - at) as u8,
                scatter,
                plant: col.plant,
                water: col.water,
                water_y: col.water_y,
            });
            out.index[i] = out.records.len() as u16;
        }
        out.records.shrink_to_fit();
        out.spans.shrink_to_fit();
        out
    }

    fn bytes(&self) -> usize {
        self.index.capacity() * 2
            + self.records.capacity() * size_of::<Record>()
            + self.spans.capacity() * size_of::<Packed>()
            + self
                .scatter
                .values()
                .map(|v| v.capacity() * 4 + 32)
                .sum::<usize>()
    }

    /// Which columns it has, a bit each.
    fn mask(&self) -> Box<[u64; MASK_WORDS]> {
        let mut mask = Box::new([0u64; MASK_WORDS]);
        for (i, &v) in self.index.iter().enumerate() {
            if v != 0 {
                mask[i / 64] |= 1 << (i % 64);
            }
        }
        mask
    }

    /// Its bytes as they go to disk (before lz4): counts, the index, records, spans, scatter,
    /// all little-endian. Step 2's file format and the swap's are the same.
    fn encode(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(12 + COLUMNS * 2 + self.records.len() * RECORD_BYTES + self.spans.len() * 12);
        for n in [self.records.len(), self.spans.len(), self.scatter.len()] {
            b.extend_from_slice(&(n as u32).to_le_bytes());
        }
        for v in &self.index {
            b.extend_from_slice(&v.to_le_bytes());
        }
        for r in &self.records {
            for v in [r.top, r.under, r.light, r.at] {
                b.extend_from_slice(&v.to_le_bytes());
            }
            b.extend_from_slice(&r.y.to_le_bytes());
            b.push(r.len);
            b.push(r.scatter as u8);
            b.extend_from_slice(&r.plant.to_le_bytes());
            b.extend_from_slice(&r.water.to_le_bytes());
            b.extend_from_slice(&r.water_y.to_le_bytes());
        }
        for s in &self.spans {
            b.extend_from_slice(&s.bottom.to_le_bytes());
            b.extend_from_slice(&s.top.to_le_bytes());
            b.extend_from_slice(&s.block.to_le_bytes());
            b.extend_from_slice(&s.light.to_le_bytes());
        }
        let mut keys: Vec<_> = self.scatter.keys().copied().collect();
        keys.sort_unstable();
        for k in keys {
            let sites = &self.scatter[&k];
            b.extend_from_slice(&k.to_le_bytes());
            b.extend_from_slice(&(sites.len() as u32).to_le_bytes());
            for s in sites {
                b.extend_from_slice(&s.to_le_bytes());
            }
        }
        b
    }

    fn decode(b: &[u8]) -> Option<Block> {
        let mut at = 0;
        let mut take = |n: usize| -> Option<Vec<u8>> {
            let s = b.get(at..at + n)?.to_vec();
            at += n;
            Some(s)
        };
        let u32_ = |s: &[u8]| u32::from_le_bytes(s.try_into().unwrap());
        let (records, spans, scatter) = (u32_(&take(4)?) as usize, u32_(&take(4)?) as usize, u32_(&take(4)?) as usize);
        let index = take(COLUMNS * 2)?
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let records = take(records * RECORD_BYTES)?
            .chunks_exact(RECORD_BYTES)
            .map(|c| Record {
                top: u32_(&c[0..4]),
                under: u32_(&c[4..8]),
                light: u32_(&c[8..12]),
                at: u32_(&c[12..16]),
                y: i16::from_le_bytes([c[16], c[17]]),
                len: c[18],
                scatter: c[19] != 0,
                plant: u32_(&c[20..24]),
                water: u32_(&c[24..28]),
                water_y: u32_(&c[28..32]) as i32,
            })
            .collect();
        let spans = take(spans * 12)?
            .chunks_exact(12)
            .map(|c| Packed {
                bottom: i16::from_le_bytes([c[0], c[1]]),
                top: i16::from_le_bytes([c[2], c[3]]),
                block: u32_(&c[4..8]),
                light: u32_(&c[8..12]),
            })
            .collect();
        let mut out = FxHashMap::default();
        for _ in 0..scatter {
            let k = take(2)?;
            let k = u16::from_le_bytes([k[0], k[1]]);
            let n = u32_(&take(4)?) as usize;
            out.insert(k, take(n * 4)?.chunks_exact(4).map(u32_).collect());
        }
        Some(Block { index, records, spans, scatter: out })
    }
}

/// The swap file and which blocks are held.
struct Pager {
    /// The file and its end. `None` once dropped (Windows deletes no open file).
    file: Mutex<Option<(File, u64)>>,
    path: PathBuf,
    budget: usize,
    held: AtomicUsize,
    tick: AtomicU64,
    blocks: Mutex<Vec<Weak<Slot>>>,
}

impl Pager {
    fn new(budget: usize) -> std::io::Result<Pager> {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join("weft-lod-swap");
        std::fs::create_dir_all(&dir)?;
        if N.load(Ordering::Relaxed) == 0 {
            // Left by a game that crashed. Another game's open swap: Windows refuses (std opens
            // without sharing deletes), and on unix its file is already unlinked.
            for e in std::fs::read_dir(&dir)?.flatten() {
                let _ = std::fs::remove_file(e.path());
            }
        }
        let path = dir.join(format!("{}-{}.swap", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)?;
        #[cfg(unix)]
        let _ = std::fs::remove_file(&path);
        Ok(Pager {
            file: Mutex::new(Some((file, 0))),
            path,
            budget,
            held: AtomicUsize::new(0),
            tick: AtomicU64::new(0),
            blocks: Mutex::new(Vec::new()),
        })
    }

    fn write(&self, block: &Block) -> std::io::Result<(u64, u32)> {
        let packed = lz4_flex::compress_prepend_size(&block.encode());
        let mut guard = self.file.lock().unwrap();
        let (file, end) = guard.as_mut().ok_or(std::io::ErrorKind::NotFound)?;
        file.seek(SeekFrom::Start(*end))?;
        file.write_all(&packed)?;
        let at = *end;
        *end += packed.len() as u64;
        Ok((at, packed.len() as u32))
    }

    fn read(&self, at: u64, len: u32) -> Option<Block> {
        if crate::reuse::on() {
            return self.read_reuse(at, len);
        }
        let mut packed = vec![0; len as usize];
        {
            let mut guard = self.file.lock().unwrap();
            let (file, _) = guard.as_mut()?;
            file.seek(SeekFrom::Start(at)).ok()?;
            file.read_exact(&mut packed).ok()?;
        }
        Block::decode(&lz4_flex::decompress_size_prepended(&packed).ok()?)
    }

    /// chiacraft (rf2, 12-11, `core:alloc_reuse`): `read` with its packed and unpacked bytes in kept
    /// buffers (`reuse::take_bytes`, bounded), not two new ones freed after each block (RF9: ~1.9 GB
    /// in 10 s of 20x flight, 128 KB+ frees). The same block.
    fn read_reuse(&self, at: u64, len: u32) -> Option<Block> {
        use crate::reuse::{FILE, UNPACKED};
        let (mut packed, mut b) = (crate::reuse::take_bytes(FILE), crate::reuse::take_bytes(UNPACKED));
        let out = (|| {
            packed.resize(len as usize, 0);
            {
                let mut guard = self.file.lock().unwrap();
                let (file, _) = guard.as_mut()?;
                file.seek(SeekFrom::Start(at)).ok()?;
                file.read_exact(&mut packed).ok()?;
            }
            let (size, rest) = lz4_flex::block::uncompressed_size(&packed).ok()?;
            b.resize(size, 0);
            let n = lz4_flex::block::decompress_into(rest, &mut b).ok()?;
            (n == size).then_some(())?;
            Block::decode(&b)
        })();
        crate::reuse::put_bytes(FILE, packed);
        crate::reuse::put_bytes(UNPACKED, b);
        out
    }

    fn on_disk(&self) -> u64 {
        self.file
            .lock()
            .unwrap()
            .as_ref()
            .map_or(0, |(_, end)| *end)
    }

    /// `slot`'s block is held now: if that is over the budget, the ones used longest ago go
    /// until a quarter of it is free again.
    fn hold(&self, slot: &Arc<Slot>) {
        let mut blocks = self.blocks.lock().unwrap();
        blocks.push(Arc::downgrade(slot));
        if self.held.fetch_add(slot.bytes, Ordering::Relaxed) + slot.bytes <= self.budget {
            return;
        }
        blocks.retain(|w| w.strong_count() > 0);
        let mut by_use: Vec<_> = blocks
            .iter()
            .filter_map(Weak::upgrade)
            .map(|s| (s.used.load(Ordering::Relaxed), s))
            .collect();
        by_use.sort_unstable_by_key(|(used, _)| *used);
        let target = self.budget / 4 * 3;
        for (_, s) in by_use {
            if self.held.load(Ordering::Relaxed) <= target {
                break;
            }
            if s.block.lock().unwrap().take().is_some() {
                self.held.fetch_sub(s.bytes, Ordering::Relaxed);
            }
        }
        blocks.retain(|w| {
            w.upgrade()
                .is_some_and(|s| s.block.lock().unwrap().is_some())
        });
    }
}

impl Drop for Pager {
    fn drop(&mut self) {
        drop(self.file.lock().unwrap().take());
        let _ = std::fs::remove_file(&self.path);
    }
}

/// One block: held, on disk, or both.
struct Slot {
    pager: Option<Arc<Pager>>,
    /// Where its bytes are in the swap file (a paged block).
    at: u64,
    len: u32,
    columns: usize,
    spans: usize,
    /// Its size when held.
    bytes: usize,
    // Keep one representative ground sample resident for the weather map.
    // Reading a storm must never page terrain in on the render thread.
    weather: Option<(u16, i16)>,
    mask: Box<[u64; MASK_WORDS]>,
    block: Mutex<Option<Arc<Block>>>,
    used: AtomicU64,
    /// chiacraft (rf1, 12-11, `core:lod_merge_versions`): the client's columns version when this block
    /// last changed (`ColumnStore::set_at`, `stamp`): a merged cell over it made before is made again
    /// (`client::lod::merge`), with no per-cell mark. 0: not kept.
    changed: AtomicU64,
}

impl Slot {
    /// A slot for `block`, written to the swap first when paged. A block the swap could not take
    /// stays held for good.
    fn new(pager: &Option<Arc<Pager>>, block: Block) -> Arc<Slot> {
        let written = pager.as_ref().map(|p| p.write(&block));
        if let Some(Err(e)) = &written {
            log::warn!("lod swap: could not write a block ({e}); it stays in memory");
        }
        let (at, len) = match written {
            Some(Ok(w)) => w,
            _ => (0, 0),
        };
        let slot = Arc::new(Slot {
            pager: pager.clone().filter(|_| len > 0),
            at,
            len,
            columns: block.records.len(),
            spans: block.spans.len(),
            bytes: block.bytes(),
            weather: block.index.get((SIDE * (SIDE / 2) + SIDE / 2) as usize)
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| block.records.get(i as usize))
                .and_then(|r| super::lod_tops::light_biome(r.light).map(|b| (b, r.y))),
            mask: block.mask(),
            block: Mutex::new(Some(Arc::new(block))),
            used: AtomicU64::new(
                pager
                    .as_ref()
                    .map_or(0, |p| p.tick.fetch_add(1, Ordering::Relaxed)),
            ),
            changed: AtomicU64::new(0),
        });
        if let Some(p) = &slot.pager {
            p.hold(&slot);
        }
        slot
    }

    fn has(&self, i: usize) -> bool {
        self.mask[i / 64] & (1 << (i % 64)) != 0
    }

    /// Its block, read back from the swap if it had gone.
    fn block(self: &Arc<Slot>) -> Arc<Block> {
        let mut held = self.block.lock().unwrap();
        if let Some(p) = &self.pager {
            self.used
                .store(p.tick.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
        }
        if let Some(b) = &*held {
            return b.clone();
        }
        let pager = self
            .pager
            .as_ref()
            .expect("an unpaged block is always held");
        let block = Arc::new(pager.read(self.at, self.len).unwrap_or_else(|| {
            log::warn!("lod swap: a block could not be read back; its columns are left out");
            Block { index: vec![0; COLUMNS], ..Block::default() }
        }));
        *held = Some(block.clone());
        drop(held);
        pager.hold(self);
        block
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(p) = &self.pager
            && self.block.get_mut().unwrap().is_some()
        {
            p.held.fetch_sub(self.bytes, Ordering::Relaxed);
        }
    }
}

/// Every saved far column of a dimension, compact.
#[derive(Clone, Default)]
pub struct ColumnStore {
    blocks: FxHashMap<IVec2, Arc<Slot>>,
    len: usize,
    pager: Option<Arc<Pager>>,
}

/// chiacraft (join-speed): the store's block of column `x`, `z`: columns given together by
/// block are each block's one rebuild (`ColumnStore::set`).
pub fn block_of(x: i32, z: i32) -> IVec2 {
    split(x, z).0
}

/// chiacraft (join-speed): a block's side in columns.
pub const BLOCK_SIDE: i32 = SIDE;

fn split(x: i32, z: i32) -> (IVec2, usize) {
    (IVec2::new(x >> SHIFT, z >> SHIFT), ((z & (SIDE - 1)) * SIDE + (x & (SIDE - 1))) as usize)
}

impl ColumnStore {
    /// One that holds about `budget` bytes of blocks and pages the rest to a swap file; all held
    /// if the swap can't be made.
    pub fn paged(budget: usize) -> ColumnStore {
        match Pager::new(budget) {
            Ok(p) => ColumnStore { pager: Some(Arc::new(p)), ..ColumnStore::default() },
            Err(e) => {
                log::warn!("lod swap: none ({e}); saved far columns stay in memory");
                ColumnStore::default()
            }
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The column at `x`, `z`, made a `LodColumn` again.
    pub fn get(&self, x: i32, z: i32) -> Option<LodColumn> {
        let (b, i) = split(x, z);
        let slot = self.blocks.get(&b)?;
        if !slot.has(i) {
            return None;
        }
        slot.block().get(i, x, z)
    }

    /// chiacraft (rf2, 12-11, `core:alloc_reuse`): `get` into `out`, its lists refilled in place (no
    /// new column, no new span list); false (and `out` as it was) for none.
    pub fn get_into(&self, x: i32, z: i32, out: &mut LodColumn) -> bool {
        let (b, i) = split(x, z);
        let Some(slot) = self.blocks.get(&b) else { return false };
        slot.has(i) && slot.block().get_into(i, x, z, out)
    }

    /// Camera visibility must never page a block back in or wait on a worker.
    /// Read only the ground record, ignoring canopies, buildings and water.
    pub(crate) fn resident_ground(&self, x: i32, z: i32) -> Option<i32> {
        let (b, i) = split(x, z);
        let slot = self.blocks.get(&b)?;
        let held = slot.block.try_lock().ok()?;
        let block = held.as_ref()?;
        let record = block.records.get(block.index.get(i)?.checked_sub(1)? as usize)?;
        (record.top != 0).then_some(record.y as i32)
    }

    pub(crate) fn weather_sample(&self, cell: IVec2) -> Option<(u16, i16)> {
        self.blocks.get(&cell)?.weather
    }

    pub fn contains(&self, x: i32, z: i32) -> bool {
        let (b, i) = split(x, z);
        self.blocks.get(&b).is_some_and(|slot| slot.has(i))
    }

    /// Whether any column in `x0..x0 + w` by `z0..z0 + h` is saved (never reads the disk).
    pub fn any_in(&self, x0: i32, z0: i32, w: i32, h: i32) -> bool {
        let (bx0, bz0, bx1, bz1) = (x0 >> SHIFT, z0 >> SHIFT, (x0 + w - 1) >> SHIFT, (z0 + h - 1) >> SHIFT);
        for bz in bz0..=bz1 {
            for bx in bx0..=bx1 {
                let Some(slot) = self.blocks.get(&IVec2::new(bx, bz)) else { continue };
                if slot.columns == 0 {
                    continue;
                }
                let o = IVec2::new(bx << SHIFT, bz << SHIFT);
                let (lx0, lz0) = ((x0 - o.x).max(0), (z0 - o.y).max(0));
                let (lx1, lz1) = ((x0 + w - o.x).min(SIDE), (z0 + h - o.y).min(SIDE));
                if lx0 == 0 && lz0 == 0 && lx1 == SIDE && lz1 == SIDE {
                    return true;
                }
                for lz in lz0..lz1 {
                    if (lx0..lx1).any(|lx| slot.has((lz * SIDE + lx) as usize)) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// chiacraft (far-trees-past-import, 12-10): whether every column in `x0..x0 + w` by `z0..z0 + h` is
    /// saved (never reads the disk): a far tile wholly over an imported world's land.
    pub fn all_in(&self, x0: i32, z0: i32, w: i32, h: i32) -> bool {
        let (bx0, bz0, bx1, bz1) = (x0 >> SHIFT, z0 >> SHIFT, (x0 + w - 1) >> SHIFT, (z0 + h - 1) >> SHIFT);
        for bz in bz0..=bz1 {
            for bx in bx0..=bx1 {
                let Some(slot) = self.blocks.get(&IVec2::new(bx, bz)) else { return false };
                if slot.columns == (SIDE * SIDE) as usize {
                    continue;
                }
                let o = IVec2::new(bx << SHIFT, bz << SHIFT);
                let (lx0, lz0) = ((x0 - o.x).max(0), (z0 - o.y).max(0));
                let (lx1, lz1) = ((x0 + w - o.x).min(SIDE), (z0 + h - o.y).min(SIDE));
                for lz in lz0..lz1 {
                    if !(lx0..lx1).all(|lx| slot.has((lz * SIDE + lx) as usize)) {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// Every saved column in `x0..=x1` by `z0..=z1`.
    pub fn each_in(&self, x0: i32, z0: i32, x1: i32, z1: i32, mut f: impl FnMut(LodColumn)) {
        for bz in (z0 >> SHIFT)..=(z1 >> SHIFT) {
            for bx in (x0 >> SHIFT)..=(x1 >> SHIFT) {
                let Some(slot) = self.blocks.get(&IVec2::new(bx, bz)) else { continue };
                let o = IVec2::new(bx << SHIFT, bz << SHIFT);
                let (lx0, lx1) = ((x0 - o.x).max(0), (x1 - o.x).min(SIDE - 1));
                let (lz0, lz1) = ((z0 - o.y).max(0), (z1 - o.y).min(SIDE - 1));
                let any = (lz0..=lz1).any(|lz| (lx0..=lx1).any(|lx| slot.has((lz * SIDE + lx) as usize)));
                if !any {
                    continue;
                }
                let block = slot.block();
                for lz in lz0..=lz1 {
                    for lx in lx0..=lx1 {
                        if let Some(col) = block.get((lz * SIDE + lx) as usize, o.x + lx, o.y + lz) {
                            f(col);
                        }
                    }
                }
            }
        }
    }

    /// Sets the columns given (`None`: gone), each block they touch made again once. Returns
    /// which of them changed.
    pub fn set<'a>(&mut self, cols: impl IntoIterator<Item = (IVec2, Option<&'a LodColumn>)>) -> Vec<IVec2> {
        self.set_at(cols, None)
    }

    /// chiacraft (rf1, 12-11, `core:lod_merge_versions`): `set`, with each block it makes again stamped
    /// `version` (`changed_at`); a block left with no column is kept, empty, so its stamp stays.
    pub fn set_at<'a>(&mut self, cols: impl IntoIterator<Item = (IVec2, Option<&'a LodColumn>)>, version: Option<u64>) -> Vec<IVec2> {
        let mut by_block: FxHashMap<IVec2, FxHashMap<usize, Option<&LodColumn>>> = FxHashMap::default();
        let mut held: FxHashMap<IVec2, Arc<Block>> = FxHashMap::default();
        let mut changed = Vec::new();
        for (p, col) in cols {
            let (b, i) = split(p.x, p.y);
            let old = match self.blocks.get(&b) {
                Some(slot) if slot.has(i) => held
                    .entry(b)
                    .or_insert_with(|| slot.block())
                    .get(i, p.x, p.y),
                _ => None,
            };
            if old.as_ref() == col {
                continue;
            }
            changed.push(p);
            by_block.entry(b).or_default().insert(i, col);
        }
        for (b, changes) in by_block {
            let origin = b * SIDE;
            let before = self.blocks.get(&b).map_or(0, |s| s.columns);
            let old = held
                .remove(&b)
                .or_else(|| self.blocks.get(&b).map(|s| s.block()));
            let empty = Block { index: vec![0; COLUMNS], ..Block::default() };
            let new = old.as_deref().unwrap_or(&empty).rebuilt(origin, &changes);
            self.len = self.len + new.records.len() - before;
            if new.records.is_empty() && version.is_none() {
                self.blocks.remove(&b);
            } else {
                let slot = Slot::new(&self.pager, new);
                if let Some(v) = version {
                    slot.changed.store(v, Ordering::Relaxed);
                }
                self.blocks.insert(b, slot);
            }
        }
        changed
    }

    /// chiacraft (rf1, `core:lod_merge_versions`): the version block `b` (`block_of`) last changed at
    /// (0: none kept, or no such block).
    pub fn changed_at(&self, b: IVec2) -> u64 {
        self.blocks.get(&b).map_or(0, |s| s.changed.load(Ordering::Relaxed))
    }

    /// chiacraft (rf1, `core:lod_column_intake`): blocks `blocks` changed at `version` (made on the intake
    /// thread, stamped by the frame as it takes them).
    pub fn stamp(&self, blocks: &[IVec2], version: u64) {
        for b in blocks {
            if let Some(s) = self.blocks.get(b) {
                s.changed.store(version, Ordering::Relaxed);
            }
        }
    }

    /// Blocks, columns, spans, bytes held and bytes on disk (the lod memory log).
    pub fn stats(&self) -> (usize, usize, usize, usize, u64) {
        let spans = self.blocks.values().map(|s| s.spans).sum();
        let overhead = self.blocks.len() * (size_of::<Slot>() + MASK_WORDS * 8 + 48) + self.blocks.capacity() * 24;
        let held = match &self.pager {
            Some(p) => p.held.load(Ordering::Relaxed),
            None => self.blocks.values().map(|s| s.bytes).sum(),
        };
        (self.blocks.len(), self.len, spans, held + overhead, self.pager.as_ref().map_or(0, |p| p.on_disk()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(x: i32, z: i32, y: i32, spans: &[(i32, i32, u32)]) -> LodColumn {
        LodColumn {
            x,
            z,
            y,
            top: 1,
            under: 2,
            light: 3,
            spans: spans
                .iter()
                .map(|&(bottom, top, block)| Span { bottom, top, block, light: 0 })
                .collect(),
            removed_scatter: Vec::new(),
            plant: 0,
            water: 0,
            water_y: 0,
        }
    }

    fn columns_come_back(mut store: ColumnStore) {
        let a = col(-1, 70, 64, &[(65, 70, 9)]);
        let b = LodColumn { removed_scatter: vec![4, 7], ..col(130, -5, 12, &[]) };
        let changed = store.set([(IVec2::new(-1, 70), Some(&a)), (IVec2::new(130, -5), Some(&b))]);
        assert_eq!(changed.len(), 2);
        assert_eq!(store.len(), 2);
        assert_eq!(store.get(-1, 70).as_ref(), Some(&a));
        assert_eq!(store.get(130, -5).as_ref(), Some(&b));
        assert_eq!(store.get(0, 70), None);
        assert!(store.set([(IVec2::new(-1, 70), Some(&a))]).is_empty(), "the same again is no change");
        assert!(store.any_in(-64, 64, 64, 64));
        assert!(!store.any_in(0, 0, 64, 64));
        let mut seen = Vec::new();
        store.each_in(-10, 0, 200, 100, |c| seen.push((c.x, c.z)));
        assert_eq!(seen, [(-1, 70)]);
        store.set([(IVec2::new(-1, 70), None)]);
        assert_eq!(store.len(), 1);
        assert_eq!(store.get(-1, 70), None);
    }

    #[test]
    fn columns_come_back_as_set_and_changes_are_reported() {
        columns_come_back(ColumnStore::default());
    }

    #[test]
    fn paged_columns_come_back_from_the_swap() {
        // A budget of nothing: every block goes to the swap as soon as another is held.
        columns_come_back(ColumnStore::paged(0));
        let mut store = ColumnStore::paged(0);
        let cols: Vec<_> = (0..40)
            .map(|i| col(i * 64, i * 7, i, &[(i, i + 3, i as u32)]))
            .collect();
        store.set(cols.iter().map(|c| (IVec2::new(c.x, c.z), Some(c))));
        for c in &cols {
            assert_eq!(store.get(c.x, c.z).as_ref(), Some(c));
        }
        assert!(store.stats().4 > 0, "written to disk");
    }

    #[test]
    fn all_in_needs_every_column() {
        let mut store = ColumnStore::default();
        let cols: Vec<LodColumn> = (0..100)
            .flat_map(|z| (0..100).map(move |x| col(x, z, 70, &[])))
            .collect();
        store.set(cols.iter().map(|c| (IVec2::new(c.x, c.z), Some(c))));
        assert!(store.all_in(0, 0, 100, 100));
        assert!(store.all_in(10, 70, 5, 30));
        assert!(!store.all_in(0, 0, 101, 100));
        assert!(!store.all_in(-1, 0, 2, 2));
        store.set([(IVec2::new(50, 50), None)]);
        assert!(!store.all_in(40, 40, 20, 20));
        assert!(store.all_in(51, 40, 20, 20));
    }

    #[test]
    fn a_block_survives_its_bytes() {
        let mut changes = FxHashMap::default();
        let a = LodColumn { removed_scatter: vec![1, 2, 3], ..col(5, 9, -40, &[(1, 2, 3), (-300, 4000, 7)]) };
        changes.insert(9 * 64 + 5, Some(&a));
        let block = Block { index: vec![0; COLUMNS], ..Block::default() }.rebuilt(IVec2::ZERO, &changes);
        let back = Block::decode(&block.encode()).unwrap();
        assert_eq!(back.get(9 * 64 + 5, 5, 9).as_ref(), Some(&a));
        assert!(back.records == block.records && back.spans == block.spans && back.index == block.index);
    }
}
