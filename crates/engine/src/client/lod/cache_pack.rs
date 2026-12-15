//! chiacraft (tile-pack, 12-09, `core:lod_cache_pack`): the far tile cache in one file, not a
//! file a tile. Today's cache (`cache.rs`) wrote each tile as a new file renamed over its slot:
//! about 2500 new files a 20x leg, each scanned by Defender, and two games flying at once
//! starved each other's region opens on the same disk (M1b: with no writes, 0 stall seconds
//! against 6 and 11). Here tiles are appended to `tiles-<generation>.pack`, found through an index kept
//! in memory (`tiles.idx` on disk, written now and then), read through one kept handle, and
//! written behind by one thread below normal priority, in batches, held back while the camera
//! moves fast (up to `HELD_MAX`) and written once it settles or the far terrain is let go.
//! An old cache (slot files, or an index that doesn't match its pack) is ignored and rebuilt.
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use rustc_hash::FxHashMap;

/// Past this (`core:lod_cache_pack_mb`) the pack is written again with its most recently used
/// half, in a new file. chiacraft (pack-size, 12-09): was 512 MB, keeping 256: one cold tfall run
/// (corner rebuild + 20x leg) wrote about 500 MB, so the warm rerun found half its tiles gone
/// (K1w: 3289 hits, 11087 misses). 512 = as before.
fn pack_max() -> u64 {
    let mb = crate::config::try_by_name("core:lod_cache_pack_mb").map_or(2048.0, crate::config::get);
    (mb.max(64.0) as u64) << 20
}
/// Tiles waiting to be written, held while the camera moves fast, at most (then written anyway);
/// less on phones.
const HELD_MAX: usize = if cfg!(target_os = "android") { 32 << 20 } else { 128 << 20 };
/// Faster than this (blocks a second), writes wait; they go once it has been slower for `SETTLE`.
const FAST: f64 = 40.0;
const SETTLE: Duration = Duration::from_secs(1);
/// The index is written at most this often while tiles are being added (and at `flush`).
const INDEX_EVERY: Duration = Duration::from_secs(15);
// chiacraft (pack-parts, 12-09): 2: each tile's signature parts stored beside it (`cache::Entry`);
// a pack of 1 is ignored.
const INDEX_MAGIC: [u8; 8] = *b"WLTPACK2";

/// chiacraft (tile-pack): `core:lod_cache_pack`, on; 0: a file a tile, as before.
pub(super) fn on() -> bool {
    // The slot files' own test reads their files.
    if cfg!(test) {
        return false;
    }
    crate::config::try_by_name("core:lod_cache_pack").is_none_or(|id| crate::config::get(id) > 0.5)
}

#[derive(Clone, Copy)]
struct Spot {
    at: u64,
    len: u32,
    used: u32,
}

struct State {
    dir: PathBuf,
    generation: u32,
    file: Arc<File>,
    end: u64,
    index: FxHashMap<u64, Spot>,
    /// Bytes of the pack still indexed.
    live: u64,
    /// Tiles stored and not written yet, by address; what loads read meanwhile.
    pending: FxHashMap<u64, Arc<Vec<u8>>>,
    pending_bytes: usize,
    tick: u32,
    index_dirty: bool,
    index_saved: Instant,
    /// `flush` asked: write now, moving or not.
    flush: bool,
    broken: bool,
    /// The held `tiles.lock` (none when shared), kept open while the game runs.
    _lock: Option<File>,
    /// chiacraft (pack-share, 12-09): another game holds the pack: read through a handle of our own
    /// with the index as it was at open, nothing stored (`Pack::open_shared`).
    shared: bool,
}

const STATS: usize = 16;

/// chiacraft (pack-parts, 12-09): what a look in the pack found, as `cache::Entry` judged it.
pub(super) enum Outcome {
    /// Its tile, decoded.
    Hit,
    /// None, or bytes that didn't decode.
    Miss,
    /// chiacraft (pack-early): an early tile (`cache::Entry::early`) given its place's last tile.
    Early,
    /// A tile stored under another signature: which of its parts (build, terrain, columns, flags) differ.
    Stale([bool; 4]),
}

pub(super) struct Pack {
    state: Mutex<State>,
    wake: Condvar,
    /// Since the last log line: tiles written, their bytes, batches, hits, misses, ms held back;
    /// then (pack-parts) tiles found stale (stored with another signature), and of those, the
    /// ones whose build, terrain, columns or flags part differed (`note`).
    stats: [AtomicU64; STATS],
}

/// The pack of cache folder `dir`, opened (and its writer started) the first time; None when
/// `core:lod_cache_pack` is off or it could not be opened (slot files then). chiacraft
/// (pack-share, 12-09): one another game holds is read, not written (`Pack::open_shared`).
pub(super) fn get(dir: &Path) -> Option<Arc<Pack>> {
    if !on() {
        return None;
    }
    let mut packs = PACKS.lock();
    let packs = packs.get_or_insert_with(Default::default);
    packs
        .entry(dir.to_path_buf())
        .or_insert_with(|| match Pack::open(dir) {
            Ok(p) => Some(p),
            Err(e) => {
                log::warn!("far tile cache pack in {}: {e}; a file a tile instead", dir.display());
                None
            }
        })
        .clone()
}

/// The pack's waiting tiles written now and its index saved (the far terrain let go), waiting at
/// most `limit`.
pub(super) fn flush(dir: &Path, limit: Duration) {
    let pack = PACKS
        .lock()
        .as_ref()
        .and_then(|m| m.get(dir).cloned().flatten());
    if let Some(p) = pack {
        p.flush(limit);
    }
}

type Packs = FxHashMap<PathBuf, Option<Arc<Pack>>>;
/// Each cache folder's pack, opened once (None: it could not be, slot files then).
static PACKS: Mutex<Option<Packs>> = Mutex::new(None);

impl Pack {
    fn open(dir: &Path) -> std::io::Result<Arc<Pack>> {
        fs::create_dir_all(dir)?;
        // One game writes a cache: it holds `tiles.lock` (a file of its own: on Windows a lock on
        // the pack itself would stop the others' reads of it). chiacraft (pack-share, 12-09): a
        // second one in the same folder (two copies of the game, or a server and a client on one
        // PC) reads the pack and stores nothing, never a file a tile: that write storm is what
        // starved every game on the machine (M1b).
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("tiles.lock"))?;
        // A previous writer can publish a new generation right up to releasing the lock.
        let shared = lock.try_lock().is_err();
        let (generation, end, index) = read_index(dir).unwrap_or_default();
        let path = pack_path(dir, generation);
        if shared {
            return Self::open_shared(dir, generation, end, index);
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;
        let len = file.metadata()?.len();
        // An index ahead of its pack (a pack cut short) is no index; tiles past its end (written
        // after the index was) are not indexed: room taken until the next compaction.
        let index = if len >= end { index } else { FxHashMap::default() };
        let end = if index.is_empty() {
            if len > 0 {
                file.set_len(0)?;
            }
            0
        } else {
            len
        };
        // Older generations, left by a stop mid-compaction.
        if let Ok(list) = fs::read_dir(dir) {
            for e in list.flatten() {
                let name = e.file_name();
                let name = name.to_string_lossy();
                if name.starts_with("tiles-") && name.ends_with(".pack") && e.path() != path {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
        let live = index.values().map(|s| s.len as u64).sum();
        let tick = index.values().map(|s| s.used).max().unwrap_or(0);
        log::info!("far tile cache pack {}: {} tiles, {} MB ({} MB in use)", path.display(), index.len(), end >> 20, live >> 20);
        let pack = Arc::new(Pack {
            state: Mutex::new(State {
                dir: dir.to_path_buf(),
                generation,
                file: Arc::new(file),
                end,
                index,
                live,
                pending: FxHashMap::default(),
                pending_bytes: 0,
                tick,
                index_dirty: false,
                index_saved: Instant::now(),
                flush: false,
                broken: false,
                _lock: Some(lock),
                shared: false,
            }),
            wake: Condvar::new(),
            stats: [const { AtomicU64::new(0) }; STATS],
        });
        let writer = pack.clone();
        std::thread::Builder::new()
            .name("far tile cache".into())
            .spawn(move || {
                crate::lower_priority();
                writer.write_loop();
            })?;
        Ok(pack)
    }

    /// chiacraft (pack-share, 12-09): the pack another game holds, read only: the index as saved
    /// (`generation`, `end`, `index`), its file opened to read (an index naming a file that's gone,
    /// as after the holder compacted, is an empty cache). Tiles it adds later are not seen; ones it
    /// moves on compacting still read through this handle (removing an open file on Windows waits
    /// for its handles). Every tile read is checked against its signature and checksum as ever.
    /// No writer, nothing stored.
    fn open_shared(dir: &Path, generation: u32, end: u64, index: FxHashMap<u64, Spot>) -> std::io::Result<Arc<Pack>> {
        let path = pack_path(dir, generation);
        let file = File::open(&path)?;
        let len = file.metadata()?.len();
        let index = if len >= end { index } else { FxHashMap::default() };
        let live = index.values().map(|s| s.len as u64).sum();
        log::info!(
            "far tile cache pack {}: held by another game; read only, nothing stored: {} tiles ({} MB in use)",
            path.display(),
            index.len(),
            live >> 20
        );
        Ok(Arc::new(Pack {
            state: Mutex::new(State {
                dir: dir.to_path_buf(),
                generation,
                file: Arc::new(file),
                end,
                index,
                live,
                pending: FxHashMap::default(),
                pending_bytes: 0,
                tick: 0,
                index_dirty: false,
                index_saved: Instant::now(),
                flush: false,
                broken: false,
                _lock: None,
                shared: true,
            }),
            wake: Condvar::new(),
            stats: [const { AtomicU64::new(0) }; STATS],
        }))
    }

    /// The stored bytes of tile `address` (`Entry`'s format), if any.
    pub(super) fn load(&self, address: u64) -> Option<Vec<u8>> {
        let (file, spot) = {
            let mut s = self.state.lock();
            if let Some(bytes) = s.pending.get(&address) {
                let bytes = bytes.clone();
                drop(s);
                return Some((*bytes).clone());
            }
            s.tick += 1;
            let tick = s.tick;
            let spot = s.index.get_mut(&address)?;
            spot.used = tick;
            let spot = *spot;
            (s.file.clone(), spot)
        };
        let mut buf = vec![0; spot.len as usize];
        read_at(&file, &mut buf, spot.at).ok().map(|()| buf)
    }

    /// chiacraft (pack-parts): counts what a look found, for the 10 s line. Until 12-09 a tile found
    /// by its address counted as a hit even when its signature then failed (Q: 97% "hits", 101 tiles
    /// from the cache).
    pub(super) fn note(&self, outcome: Outcome) {
        match outcome {
            Outcome::Hit => self.stats[3].fetch_add(1, Ordering::Relaxed),
            Outcome::Miss => self.stats[4].fetch_add(1, Ordering::Relaxed),
            Outcome::Early => self.stats[11].fetch_add(1, Ordering::Relaxed),
            Outcome::Stale(parts) => {
                for (i, differs) in parts.into_iter().enumerate() {
                    if differs {
                        self.stats[7 + i].fetch_add(1, Ordering::Relaxed);
                    }
                }
                self.stats[6].fetch_add(1, Ordering::Relaxed)
            }
        };
    }

    /// Keep CPU input hits separate from the ordinary mesh hit rate.
    pub(super) fn note_input(&self, groves: bool, hit: bool) {
        let index = 12 + 2 * usize::from(groves) + usize::from(!hit);
        self.stats[index].fetch_add(1, Ordering::Relaxed);
    }

    /// Tile `address`'s bytes to write behind; loads see them at once.
    pub(super) fn store(&self, address: u64, bytes: Vec<u8>) {
        let mut s = self.state.lock();
        if s.broken || s.shared {
            return;
        }
        let before = s.pending_bytes;
        s.pending_bytes += bytes.len();
        if let Some(old) = s.pending.insert(address, Arc::new(bytes)) {
            s.pending_bytes -= old.len();
        }
        // The writer already wakes periodically. Avoid one wake and one
        // write per tile during steady refinement. A flush always wakes it.
        let crossed = |limit| before < limit && s.pending_bytes >= limit;
        if crossed(1 << 20) || crossed(HELD_MAX) {
            self.wake.notify_one();
        }
    }

    fn flush(&self, limit: Duration) {
        let until = Instant::now() + limit;
        let mut s = self.state.lock();
        if s.shared {
            return;
        }
        s.flush = true;
        self.wake.notify_all();
        while (s.flush || !s.pending.is_empty()) && !s.broken && Instant::now() < until {
            self.wake
                .wait_until(&mut s, until.min(Instant::now() + Duration::from_millis(50)));
        }
    }

    fn write_loop(&self) {
        let mut slow_since: Option<Instant> = None;
        let mut held_since: Option<Instant> = None;
        let mut logged = Instant::now();
        let mut retry_compact = Backoff::default();
        // Hits, misses and stale tiles over the run, for the line's running hit rate.
        let mut run = [0u64; 3];
        loop {
            let mut s = self.state.lock();
            if !s.flush {
                self.wake.wait_for(&mut s, Duration::from_millis(250));
            }
            if s.broken {
                return;
            }
            // Held back while the camera moves fast, up to `HELD_MAX`.
            let fast = super::ahead::speed() > FAST;
            let settled = if fast {
                slow_since = None;
                false
            } else {
                slow_since.get_or_insert_with(Instant::now).elapsed() >= SETTLE
            };
            let write = !s.pending.is_empty() && (s.flush || settled || s.pending_bytes >= HELD_MAX);
            if !s.pending.is_empty() && !write {
                held_since.get_or_insert_with(Instant::now);
            }
            if write {
                if let Some(t) = held_since.take() {
                    self.stats[5].fetch_add(t.elapsed().as_millis() as u64, Ordering::Relaxed);
                }
                let batch: Vec<(u64, Arc<Vec<u8>>)> = s.pending.iter().map(|(&a, b)| (a, b.clone())).collect();
                let (file, at) = (s.file.clone(), s.end);
                let total: u64 = batch.iter().map(|(_, b)| b.len() as u64).sum();
                s.end += total;
                drop(s);
                let mut buf = Vec::with_capacity(total as usize);
                for (_, b) in &batch {
                    buf.extend_from_slice(b);
                }
                let written = write_at(&file, &buf, at);
                s = self.state.lock();
                if let Err(e) = written {
                    log::warn!("far tile cache pack: writing {} tiles: {e}; no more writes this run", batch.len());
                    s.broken = true;
                    s.pending.clear();
                    s.pending_bytes = 0;
                    self.wake.notify_all();
                    return;
                }
                let mut off = at;
                for (address, bytes) in &batch {
                    s.tick += 1;
                    let spot = Spot { at: off, len: bytes.len() as u32, used: s.tick };
                    off += bytes.len() as u64;
                    if let Some(old) = s.index.insert(*address, spot) {
                        s.live -= old.len as u64;
                    }
                    s.live += spot.len as u64;
                    // Stored again meanwhile: that one waits for the next batch.
                    if s.pending
                        .get(address)
                        .is_some_and(|p| Arc::ptr_eq(p, bytes))
                    {
                        s.pending.remove(address);
                        s.pending_bytes -= bytes.len();
                    }
                }
                s.index_dirty = true;
                self.stats[0].fetch_add(batch.len() as u64, Ordering::Relaxed);
                self.stats[1].fetch_add(total, Ordering::Relaxed);
                self.stats[2].fetch_add(1, Ordering::Relaxed);
                drop(s);
                retry_compact.run(Instant::now(), || self.compact(pack_max()));
                s = self.state.lock();
            }
            let flushing = s.flush && s.pending.is_empty();
            if s.index_dirty && (flushing || (settled && s.index_saved.elapsed() >= INDEX_EVERY)) {
                match save_index(&s.dir, s.generation, s.end, &s.index) {
                    Ok(()) => s.index_dirty = false,
                    Err(e) => log::warn!("far tile cache pack: saving index: {e}"),
                }
                s.index_saved = Instant::now();
            }
            if flushing {
                s.flush = false;
                self.wake.notify_all();
            }
            let (tiles, mb, live) = (s.index.len(), s.end >> 20, s.live >> 20);
            let waiting = (s.pending.len(), s.pending_bytes >> 20);
            drop(s);
            if logged.elapsed() >= Duration::from_secs(10) {
                logged = Instant::now();
                let st: Vec<u64> = self
                    .stats
                    .iter()
                    .map(|a| a.swap(0, Ordering::Relaxed))
                    .collect();
                if st[12..].iter().any(|&n| n > 0) {
                    log::info!(target: "load", "far inputs: heights {} hits {} misses, groves {} hits {} misses",
                        st[12], st[13], st[14], st[15]);
                }
                if st.iter().any(|&n| n > 0) {
                    run[0] += st[3];
                    run[1] += st[4];
                    run[2] += st[6];
                    let rate = |h: u64, m: u64| if h + m == 0 { 0.0 } else { 100.0 * h as f64 / (h + m) as f64 };
                    log::info!(
                        target: "load",
                        "far tile cache pack: {} tiles written in {} batches ({:.1} MB), {} hits, {} misses, {} stale (build {}, terrain {}, columns {}, flags {}), {} early stand-ins ({:.0}% from the cache; run {} hits, {} misses, {} stale, {:.0}%), held {:.1} s while moving; {} waiting ({} MB); {} tiles in a {} MB pack ({} MB in use)",
                        st[0],
                        st[2],
                        st[1] as f64 / 1048576.0,
                        st[3],
                        st[4],
                        st[6],
                        st[7],
                        st[8],
                        st[9],
                        st[10],
                        st[11],
                        rate(st[3], st[4] + st[6]),
                        run[0],
                        run[1],
                        run[2],
                        rate(run[0], run[1] + run[2]),
                        st[5] as f64 / 1000.0,
                        waiting.0,
                        waiting.1,
                        tiles,
                        mb,
                        live
                    );
                }
            }
        }
    }

    /// Past `max` (`pack_max`), the most recently used tiles up to half of it copied to a new
    /// generation's file, which takes over; the old one is removed (or at the next start, if still
    /// open). chiacraft (lod-cache-publish, 12-11): nothing is copied unless the index can be written
    /// now (`writable`): a failing index write otherwise copied up to half the pack (~1 GB) a try.
    fn compact(&self, max: u64) -> std::io::Result<()> {
        let (old_file, old_generation, dir, mut keep) = {
            let mut s = self.state.lock();
            if s.end <= max {
                return Ok(());
            }
            writable(&mut s)?;
            let mut all: Vec<(u64, Spot)> = s.index.iter().map(|(&a, &sp)| (a, sp)).collect();
            all.sort_unstable_by_key(|(_, sp)| std::cmp::Reverse(sp.used));
            let mut bytes = 0;
            all.retain(|(_, sp)| {
                bytes += sp.len as u64;
                bytes <= max / 2
            });
            (s.file.clone(), s.generation, s.dir.clone(), all)
        };
        keep.sort_unstable_by_key(|(_, sp)| sp.at);
        let generation = old_generation.wrapping_add(1);
        let path = pack_path(&dir, generation);
        let copied = (|| -> std::io::Result<(File, FxHashMap<u64, Spot>, u64)> {
            let mut out = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(true)
                .open(&path)?;
            let mut index = FxHashMap::default();
            let mut at = 0u64;
            let mut buf = Vec::new();
            for (address, sp) in &keep {
                buf.resize(sp.len as usize, 0);
                read_at(&old_file, &mut buf, sp.at)?;
                out.write_all(&buf)?;
                index.insert(*address, Spot { at, len: sp.len, used: sp.used });
                at += sp.len as u64;
            }
            out.flush()?;
            // Publish while the old file and index still agree. Only this thread writes the pack.
            // A failed rename leaves both the on-disk generation and the live state unchanged.
            save_index(&dir, generation, at, &index)?;
            Ok((out, index, at))
        })();
        match copied {
            Ok((out, index, end)) => {
                let mut s = self.state.lock();
                // No tile was written meanwhile: this thread is the only writer. Loads' last uses
                // since the snapshot are lost: harmless.
                s.live = index.values().map(|sp| sp.len as u64).sum();
                s.file = Arc::new(out);
                s.generation = generation;
                s.end = end;
                s.index = index;
                s.index_dirty = false;
                s.index_saved = Instant::now();
                drop(s);
                let _ = fs::remove_file(pack_path(&dir, old_generation));
                log::info!("far tile cache pack: {} tiles kept, {} MB, in {}", keep.len(), end >> 20, path.display());
            }
            Err(e) => {
                let _ = fs::remove_file(&path);
                return Err(e);
            }
        }
        Ok(())
    }
}

fn pack_path(dir: &Path, generation: u32) -> PathBuf {
    dir.join(format!("tiles-{generation}.pack"))
}

/// chiacraft (lod-cache-publish, 12-11): whether `tiles.idx` can be written now (a file written and
/// removed beside it, and the index itself opened to write), before a compaction copies anything.
/// A cache folder gone under the running game (the compaction failure we've seen) is made again, and
/// its `tiles.lock` taken before anything is written there: the lock held is the old folder's (PR 2
/// left the folder missing for that reason). Another game holding the new folder's lock: no more
/// writes this run, never two writers.
fn writable(s: &mut State) -> std::io::Result<()> {
    if !s.dir.is_dir() {
        fs::create_dir_all(&s.dir)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(s.dir.join("tiles.lock"))?;
        if lock.try_lock().is_err() {
            s.broken = true;
            return Err(std::io::Error::other("the cache folder was made again and another game holds it; no more writes this run"));
        }
        s._lock = Some(lock);
        s.index_dirty = true;
        log::warn!("far tile cache pack: {} was gone; made again, its lock taken", s.dir.display());
    }
    let probe = s.dir.join(format!("tiles.idx.{}.probe", std::process::id()));
    let wrote = fs::write(&probe, INDEX_MAGIC);
    let _ = fs::remove_file(&probe);
    wrote?;
    let index = s.dir.join("tiles.idx");
    if index.exists() {
        OpenOptions::new().write(true).open(&index)?;
    }
    Ok(())
}

/// chiacraft (lod-cache-publish, 12-11): a failed compaction is tried again after `INDEX_EVERY`
/// (15 s), then twice as long after each failure, up to `BACKOFF_MOST`; a success (or nothing due)
/// starts over.
#[derive(Default)]
struct Backoff {
    next: Option<Instant>,
    wait: Duration,
}

const BACKOFF_MOST: Duration = Duration::from_secs(300);

impl Backoff {
    /// `f` run at `now` unless still waiting; whether it ran.
    fn run(&mut self, now: Instant, f: impl FnOnce() -> std::io::Result<()>) -> bool {
        if self.next.is_some_and(|t| now < t) {
            return false;
        }
        match f() {
            Ok(()) => *self = Self::default(),
            Err(e) => {
                self.wait = if self.wait.is_zero() { INDEX_EVERY } else { (self.wait * 2).min(BACKOFF_MOST) };
                self.next = Some(now + self.wait);
                log::warn!("far tile cache pack: compacting: {e}; next try in {:?} at the earliest", self.wait);
            }
        }
        true
    }
}

/// `tiles.idx`: magic, generation, the pack's end, the tile count, then address, place, length,
/// last use of each; a checksum over all of it last.
fn save_index(dir: &Path, generation: u32, end: u64, index: &FxHashMap<u64, Spot>) -> std::io::Result<()> {
    let mut out = Vec::with_capacity(28 + index.len() * 24 + 8);
    out.extend_from_slice(&INDEX_MAGIC);
    out.extend_from_slice(&generation.to_le_bytes());
    out.extend_from_slice(&end.to_le_bytes());
    out.extend_from_slice(&(index.len() as u64).to_le_bytes());
    for (address, sp) in index {
        out.extend_from_slice(&address.to_le_bytes());
        out.extend_from_slice(&sp.at.to_le_bytes());
        out.extend_from_slice(&sp.len.to_le_bytes());
        out.extend_from_slice(&sp.used.to_le_bytes());
    }
    let sum = super::cache::checksum(&out);
    out.extend_from_slice(&sum.to_le_bytes());
    let path = dir.join("tiles.idx");
    let tmp = dir.join(format!("tiles.idx.{}", std::process::id()));
    let result = fs::write(&tmp, &out).and_then(|_| fs::rename(&tmp, &path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn read_index(dir: &Path) -> Option<(u32, u64, FxHashMap<u64, Spot>)> {
    let mut raw = Vec::new();
    File::open(dir.join("tiles.idx"))
        .ok()?
        .read_to_end(&mut raw)
        .ok()?;
    let body = raw.get(..raw.len().checked_sub(8)?)?;
    if body.len() < 28 || body[..8] != INDEX_MAGIC || raw[body.len()..] != super::cache::checksum(body).to_le_bytes() {
        return None;
    }
    let u64_at = |o: usize| u64::from_le_bytes(body[o..o + 8].try_into().unwrap());
    let u32_at = |o: usize| u32::from_le_bytes(body[o..o + 4].try_into().unwrap());
    let generation = u32_at(8);
    let end = u64_at(12);
    let n = u64_at(20) as usize;
    if body.len() != 28 + n.checked_mul(24)? {
        return None;
    }
    let mut index = FxHashMap::default();
    for i in 0..n {
        let o = 28 + i * 24;
        let sp = Spot { at: u64_at(o + 8), len: u32_at(o + 16), used: u32_at(o + 20) };
        if sp.at + sp.len as u64 <= end {
            index.insert(u64_at(o), sp);
        }
    }
    Some((generation, end, index))
}

/// All of `buf` from `at`, positional (Windows: moves only this handle's position, unused).
fn read_at(f: &File, buf: &mut [u8], at: u64) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        f.read_exact_at(buf, at)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut done = 0;
        while done < buf.len() {
            match f.seek_read(&mut buf[done..], at + done as u64) {
                Ok(0) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => done += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

fn write_at(f: &File, buf: &[u8], at: u64) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        f.write_all_at(buf, at)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut done = 0;
        while done < buf.len() {
            match f.seek_write(&buf[done..], at + done as u64) {
                Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
                Ok(n) => done += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// chiacraft (lod-cache-publish): an index that can't be written leaves the old pack and index as
    /// they were, readable, nothing copied, and compaction tried at most once a backoff step.
    #[test]
    fn read_only_index_keeps_the_old_pack_and_backs_off() {
        let dir = std::env::temp_dir().join(format!("weft-pack-ro-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // Generation 0: two tiles, indexed.
        let tiles: [(u64, Vec<u8>); 2] = [(1, vec![7; 4096]), (2, vec![9; 4096])];
        let mut index = FxHashMap::default();
        let mut bytes = Vec::new();
        for (i, (address, tile)) in tiles.iter().enumerate() {
            index.insert(*address, Spot { at: bytes.len() as u64, len: tile.len() as u32, used: i as u32 + 1 });
            bytes.extend_from_slice(tile);
        }
        fs::write(pack_path(&dir, 0), &bytes).unwrap();
        save_index(&dir, 0, bytes.len() as u64, &index).unwrap();
        let idx = dir.join("tiles.idx");
        let mut perms = fs::metadata(&idx).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&idx, perms.clone()).unwrap();

        let pack = Pack::open(&dir).unwrap();
        let mut backoff = Backoff::default();
        let mut tries = 0;
        let t0 = Instant::now();
        // A write batch every second for ten minutes, each past a 4 KB `max`: tries at 0, 15, 45,
        // 105, 225 and 465 s (waits 15, 30, 60, 120, 240, then 300).
        for second in 0..600 {
            backoff.run(t0 + Duration::from_secs(second), || {
                tries += 1;
                pack.compact(4096)
            });
        }
        assert_eq!(tries, 6);
        assert!(!pack_path(&dir, 1).exists(), "nothing copied");
        assert_eq!(pack.load(1).as_deref(), Some(&tiles[0].1[..]));
        assert_eq!(pack.load(2).as_deref(), Some(&tiles[1].1[..]));
        let (generation, end, on_disk) = read_index(&dir).unwrap();
        assert_eq!((generation, end, on_disk.len()), (0, bytes.len() as u64, 2));

        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        let _ = fs::set_permissions(&idx, perms);
        let _ = fs::remove_dir_all(&dir);
    }
}
