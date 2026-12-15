//! Diagnostics that cost nothing until switched on through the log channels (`log::CHANNELS`):
//! counters, periodic reports, the allocation counter and crash reports.

use std::alloc::{GlobalAlloc, Layout};
use std::cell::Cell;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use log::Level;
use weft_abi::ModId;

use crate::log::{Channel, on};

// ---------------------------------------------------------------- counters

pub struct Counter(AtomicU64);

impl Counter {
    pub const fn new() -> Counter {
        Counter(AtomicU64::new(0))
    }
    #[inline]
    pub fn add(&self, n: u64) {
        self.0.fetch_add(n, Ordering::Relaxed);
    }
    fn take(&self) -> u64 {
        self.0.swap(0, Ordering::Relaxed)
    }
}

impl Default for Counter {
    fn default() -> Self {
        Self::new()
    }
}

pub static LIGHT_CUBES: Counter = Counter::new();
pub static LIGHT_STEPS: Counter = Counter::new();
/// chiacraft (light-compact): time in `light_new`, `light_prelit` (per `LIGHT_CUBES`) and
/// `prelight` (per `PRELIT`), in ns.
pub static LIGHT_NS: Counter = Counter::new();
pub static PRELIT: Counter = Counter::new();
pub static PRELIT_NS: Counter = Counter::new();

/// Adds the time from its making to its drop to a counter.
pub struct Timed(&'static Counter, Instant);

pub fn timed(c: &'static Counter) -> Timed {
    Timed(c, Instant::now())
}

impl Drop for Timed {
    fn drop(&mut self) {
        self.0.add(self.1.elapsed().as_nanos() as u64);
    }
}
pub static MESHED: Counter = Counter::new();
pub static MESH_NS: Counter = Counter::new();
/// Client terrain: cubes the GPU made, time finishing cubes on workers, cubes the terrain thread
/// put in and the time it was busy.
pub static TERRAIN_GPU: Counter = Counter::new();
/// chiacraft: the most cubes dispatched to the GPU in one frame this second.
pub static TERRAIN_GPU_MOST: AtomicU64 = AtomicU64::new(0);
/// chiacraft: every cube dispatched to the GPU so far, never reset (a bench's count of them, with
/// its `gen_cubes` probe the GPU time per cube).
pub static TERRAIN_GPU_ALL: AtomicU64 = AtomicU64::new(0);
/// chiacraft: every cube column those cubes were made from (`terrain_gpu` `columns`), never reset.
pub static TERRAIN_GPU_COLUMNS_ALL: AtomicU64 = AtomicU64::new(0);
/// chiacraft: the client terrain thread's time by part (lod-ab: it is the load's limit).
pub const TERRAIN_PARTS: [&str; 14] = [
    "messages",
    "made",
    "insert: light runs",
    "insert: spread",
    "insert: ready",
    "request: bands",
    "request: fill",
    "request: list",
    "request: ask",
    "send",
    "insert: outward",
    "insert: around",
    "insert: look",
    "insert: hand over",
];
pub static TERRAIN_PART_NS: [AtomicU64; 14] = [const { AtomicU64::new(0) }; 14];
/// chiacraft (lod-ab): the client terrain thread's calls on the "terrain light" pool (light runs,
/// outward, around, ready): their wall time, the time their tasks took summed over the pool's
/// threads, how many calls and items. Work over wall is how many threads it had on average.
/// chiacraft (T2): "bands", the ground bands worked out ahead (`core:bands_ahead`; work only).
pub const TERRAIN_POOL_PARTS: [&str; 5] = ["light runs", "outward", "around", "ready", "bands"];
/// chiacraft (light-runs, 12-06): the client's `light_run` cubes by kind: how many and their time
/// summed over the pool's threads (`load` debug, a second).
pub const LIGHT_RUN_KINDS: [&str; 5] = ["air in full sky", "uniform other", "solid all through", "mixed joined", "mixed lit new"];
pub static LIGHT_RUN_N: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
pub static LIGHT_RUN_NS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
pub static TERRAIN_POOL_WALL_NS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
pub static TERRAIN_POOL_WORK_NS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
pub static TERRAIN_POOL_CALLS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
pub static TERRAIN_POOL_ITEMS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Runs `f` on pool part `i`'s item, adding its time to the part's work.
pub fn pool_work<R>(i: usize, f: impl FnOnce() -> R) -> R {
    let t = Instant::now();
    let r = f();
    let ns = t.elapsed().as_nanos() as u64;
    TERRAIN_POOL_WORK_NS[i].fetch_add(ns, Ordering::Relaxed);
    crate::client::cube_times::busy_add(crate::client::cube_times::LIGHT, ns);
    r
}

/// Counts a call of pool part `i` with `items`, its wall time since `t`.
pub fn pool_call(i: usize, items: usize, t: Instant) {
    TERRAIN_POOL_WALL_NS[i].fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
    TERRAIN_POOL_CALLS[i].fetch_add(1, Ordering::Relaxed);
    TERRAIN_POOL_ITEMS[i].fetch_add(items as u64, Ordering::Relaxed);
}

/// Adds the time since `t` to terrain thread part `i` and restarts `t`.
pub fn terrain_part(i: usize, t: &mut Instant) {
    let now = Instant::now();
    TERRAIN_PART_NS[i].fetch_add((now - *t).as_nanos() as u64, Ordering::Relaxed);
    *t = now;
}
pub static TERRAIN_FINISHED: Counter = Counter::new();
pub static TERRAIN_FINISH_NS: Counter = Counter::new();
pub static TERRAIN_JOINED: Counter = Counter::new();
pub static TERRAIN_BUSY_NS: Counter = Counter::new();
/// Near cubes' meshes handed to the GPU on the frame thread (`WorldRenderer::upload`), and the time.
pub static UPLOADS: Counter = Counter::new();
pub static UPLOAD_NS: Counter = Counter::new();
/// Distant terrain: tiles made (shown or cached) and asked for then called off.
pub static LOD_MADE: Counter = Counter::new();
pub static LOD_CALLED_OFF: Counter = Counter::new();
/// Distant terrain's work per tile: the CPU-made features' heights (tiles, time), the meshing
/// (tiles, time) and, for each tile made, the time from asking for it to having it.
pub static LOD_HEIGHTS: Counter = Counter::new();
pub static LOD_HEIGHTS_NS: Counter = Counter::new();
pub static LOD_MESHED: Counter = Counter::new();
pub static LOD_MESH_NS: Counter = Counter::new();
pub static LOD_AGE_NS: Counter = Counter::new();
/// Box tiles meshed and their quads by kind: ground tops, walls, crowns' tops and undersides,
/// crowns' sides and trunks.
static LOD_BOX: [Counter; 5] = [const { Counter::new() }; 5];

/// A box tile's quads by kind (`lod::mesh`).
pub fn lod_box_quads(q: [usize; 4]) {
    LOD_BOX[0].add(1);
    for (c, n) in LOD_BOX[1..].iter().zip(q) {
        c.add(n as u64);
    }
}
/// Calls to the dimension's steep faces (`Faces::block`) while meshing tiles, and their time.
pub static LOD_FACES: Counter = Counter::new();
pub static LOD_FACES_NS: Counter = Counter::new();
/// Distant terrain now: tiles wanted, wanted but not made (a coarser tile or nothing shows
/// there), and asked for.
pub static LOD_WANTED: AtomicU64 = AtomicU64::new(0);
pub static LOD_MISSING: AtomicU64 = AtomicU64::new(0);
pub static LOD_PENDING: AtomicU64 = AtomicU64::new(0);

/// Messages and bytes per message kind: `[0]` to clients, `[1]` to the server.
static NET: [[(AtomicU64, AtomicU64); 64]; 2] = [const { [const { (AtomicU64::new(0), AtomicU64::new(0)) }; 64] }; 2];

/// Every message sent counts once where it is handed over (`count` 1); network transports add
/// the bytes it took when they serialize it (`count` 0).
#[inline]
pub fn net_message(to_server: bool, kind: usize, count: u64, bytes: usize) {
    if on(Channel::Net, Level::Debug) {
        let c = &NET[to_server as usize][kind.min(63)];
        c.0.fetch_add(count, Ordering::Relaxed);
        c.1.fetch_add(bytes as u64, Ordering::Relaxed);
    }
}

/// The traffic counted since the last call (with the `net` channel at debug), one way: by message
/// kind, how many and how many bytes encoded (before compression). For a headless server's stats
/// line (`dedicated::stats`), where no frame report reads them.
pub fn take_net(to_server: bool) -> Vec<(&'static str, u64, u64)> {
    use crate::net::Message;
    let kinds = if to_server { crate::net::ToServer::KINDS } else { crate::net::ToClient::KINDS };
    NET[to_server as usize]
        .iter()
        .enumerate()
        .filter_map(|(k, c)| {
            let (count, bytes) = (c.0.swap(0, Ordering::Relaxed), c.1.swap(0, Ordering::Relaxed));
            (count + bytes > 0).then(|| (kinds.get(k).copied().unwrap_or("?"), count, bytes))
        })
        .collect()
}

// ---------------------------------------------------------------- allocations

static COUNT_ALLOCS: AtomicBool = AtomicBool::new(false);
static ALLOCS: Counter = Counter::new();
static ALLOC_BYTES: Counter = Counter::new();

/// The executable's global allocator: mimalloc (the system one on Windows serialized the
/// workers allocating cubes and meshes by the thousand while loading), counting while the
/// `alloc` channel is on.
pub struct CountingAlloc;

static INNER: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// chiacraft (memhunt, 12-07): bytes live in our allocator (handed out, not freed yet), counted
/// from the start, so the `alloc` channel can tell live data from what mimalloc keeps committed
/// (the 5090's 20x flight: ~8 GB committed against ~4.4 GB resident). Spread over shards, one per
/// thread (taken in turn), so threads seldom write the same cache line: a relaxed add a call.
const LIVE_SHARDS: usize = 64;

#[repr(align(128))]
struct Shard(AtomicI64);

static LIVE: [Shard; LIVE_SHARDS] = [const { Shard(AtomicI64::new(0)) }; LIVE_SHARDS];
static NEXT_SHARD: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    // A const initializer and no destructor: safe to read from inside the allocator, also while
    // the thread is being torn down.
    static SHARD: Cell<usize> = const { Cell::new(usize::MAX) };
    /// chiacraft (wd1a, 12-11): allocations left in which an unnamed shard is named again: a thread's
    /// first allocation comes before its name is set (WD1a's live-drop lines read "unnamed" throughout).
    static NAME_TRIES: Cell<u16> = const { Cell::new(256) };
}

#[inline]
fn live(delta: i64) {
    let i = SHARD
        .try_with(|s| {
            let mut i = s.get();
            if i == usize::MAX {
                i = NEXT_SHARD.fetch_add(1, Ordering::Relaxed) % LIVE_SHARDS;
                s.set(i);
                name_shard(i);
            } else if SHARD_NAMES[i][0].load(Ordering::Relaxed) == 0 {
                let _ = NAME_TRIES.try_with(|t| {
                    if t.get() > 0 {
                        t.set(t.get() - 1);
                        name_shard(i);
                    }
                });
            }
            i
        })
        .unwrap_or(0);
    LIVE[i].0.fetch_add(delta, Ordering::Relaxed);
}

/// chiacraft (jh1, 12-11): the name of the thread that last took each shard (`live`), read without
/// our allocator, once a thread: `core:stall_probe`'s live-drop line says whose shards fell. Shards
/// are shared once more than 64 threads have run, so it names the latest, a pointer, not a proof.
static SHARD_NAMES: [[AtomicU8; crate::churn_probe::NAME]; LIVE_SHARDS] =
    [const { [const { AtomicU8::new(0) }; crate::churn_probe::NAME] }; LIVE_SHARDS];

fn name_shard(i: usize) {
    let (name, n) = crate::churn_probe::thread_name();
    for (k, cell) in SHARD_NAMES[i].iter().enumerate() {
        cell.store(if k < n { name[k] } else { 0 }, Ordering::Relaxed);
    }
}

fn shard_name(i: usize) -> String {
    let bytes: Vec<u8> = SHARD_NAMES[i].iter().map(|c| c.load(Ordering::Relaxed)).take_while(|&b| b != 0).collect();
    if bytes.is_empty() { "unnamed".to_string() } else { String::from_utf8_lossy(&bytes).into_owned() }
}

/// Bytes our allocator has handed out and not had back (`live`).
pub fn live_bytes() -> i64 {
    LIVE.iter().map(|s| s.0.load(Ordering::Relaxed)).sum()
}

/// chiacraft (wd1, 12-11): the live bytes of the calling thread's shard (`live`), 0 if it has none yet.
/// Other threads may share it (64 shards), so a drop in it is a rough reading of what this thread freed:
/// `core:purge_paced` steps on it, with an item count as the hard stop.
pub fn own_shard_live() -> i64 {
    match SHARD.try_with(|s| s.get()) {
        Ok(i) if i < LIVE_SHARDS => LIVE[i].0.load(Ordering::Relaxed),
        _ => 0,
    }
}

unsafe impl GlobalAlloc for CountingAlloc {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNT_ALLOCS.load(Ordering::Relaxed) {
            ALLOCS.add(1);
            ALLOC_BYTES.add(layout.size() as u64);
        }
        let p = unsafe { INNER.alloc(layout) };
        if !p.is_null() {
            live(layout.size() as i64);
            crate::churn_probe::alloced(layout.size());
        }
        p
    }
    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if COUNT_ALLOCS.load(Ordering::Relaxed) {
            ALLOCS.add(1);
            ALLOC_BYTES.add(layout.size() as u64);
        }
        let p = unsafe { INNER.alloc_zeroed(layout) };
        if !p.is_null() {
            live(layout.size() as i64);
            crate::churn_probe::alloced(layout.size());
        }
        p
    }
    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        live(-(layout.size() as i64));
        crate::churn_probe::freed(layout.size());
        unsafe { INNER.dealloc(ptr, layout) }
    }
    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if COUNT_ALLOCS.load(Ordering::Relaxed) {
            ALLOCS.add(1);
            ALLOC_BYTES.add(new_size as u64);
        }
        let p = unsafe { INNER.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            live(new_size as i64 - layout.size() as i64);
            crate::churn_probe::freed(layout.size());
            crate::churn_probe::alloced(new_size);
        }
        p
    }
}

unsafe extern "C" {
    fn mi_stats_get_json(buf_size: usize, buf: *mut std::ffi::c_char) -> *mut std::ffi::c_char;
    fn mi_free(p: *mut std::ffi::c_void);
}

/// chiacraft (memhunt, 12-07): mimalloc's own counts (its JSON stats; kept in release builds):
/// (committed now, committed peak, reserved now, committed inside its pages now, purged in all)
/// in bytes, and the process's commit now and at its peak as mimalloc reads them. None if the
/// stats can't be read.
pub fn mimalloc_stats() -> Option<[i64; 7]> {
    // SAFETY: mimalloc allocates the text (buf_size 0) and we give it back with `mi_free`.
    let text = unsafe {
        let p = mi_stats_get_json(0, std::ptr::null_mut());
        if p.is_null() {
            return None;
        }
        let t = std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned();
        mi_free(p.cast());
        t
    };
    let count = |name: &str, field: &str| -> Option<i64> {
        let at = text.find(&format!("\"{name}\": {{"))?;
        let rest = &text[at..];
        let f = rest.find(&format!("\"{field}\": "))? + field.len() + 4;
        rest[f..]
            .split(|c: char| !(c.is_ascii_digit() || c == '-'))
            .next()?
            .parse()
            .ok()
    };
    let value = |name: &str| -> Option<i64> {
        let at = text.find(&format!("\"{name}\": "))? + name.len() + 4;
        text[at..]
            .split(|c: char| !(c.is_ascii_digit() || c == '-'))
            .next()?
            .parse()
            .ok()
    };
    Some([
        count("committed", "current")?,
        count("committed", "peak")?,
        count("reserved", "current")?,
        count("page_committed", "current").unwrap_or(-1),
        value("purged")
            .or_else(|| count("purged", "total"))
            .unwrap_or(-1),
        value("commit_current").unwrap_or(-1),
        value("commit_peak").unwrap_or(-1),
    ])
}

// chiacraft (batch-unpack, 12-06): mimalloc's own option calls (compiled into libmimalloc-sys
// whatever its features; its Rust declarations need the `extended` feature and a crate more).
unsafe extern "C" {
    fn mi_option_get(option: std::ffi::c_int) -> std::ffi::c_long;
    fn mi_option_set(option: std::ffi::c_int, value: std::ffi::c_long);
}
/// `mi_option_purge_delay` in the mimalloc v3 that libmimalloc-sys 0.1.49 builds by default. Its
/// default there is 1000 ms (`v3/src/options.c`), not v2's 10 ms (corrected 12-11, WD1).
const MI_OPTION_PURGE_DELAY: std::ffi::c_int = 15;

/// chiacraft (batch-unpack, 12-06): while held, memory mimalloc frees goes back to the system at
/// once instead of after its purge delay (1000 ms in the v3 we build). With every import thread busy at once (none
/// left waiting on the storage), the pages each kept within that delay raised the demo_world
/// import's commit peak from 3.6-3.8 to 3.95 GB; MIMALLOC_PURGE_DELAY=0 brought it to 3.70 GB in
/// the same 42 s. The delay before is put back on drop.
pub struct PurgeAtOnce(std::ffi::c_long);

impl PurgeAtOnce {
    #[allow(clippy::new_without_default)] // a guard: made only to be held
    pub fn new() -> PurgeAtOnce {
        // SAFETY: plain option calls on the allocator this executable links (`CountingAlloc`).
        let before = unsafe { mi_option_get(MI_OPTION_PURGE_DELAY) };
        unsafe { mi_option_set(MI_OPTION_PURGE_DELAY, 0) };
        PurgeAtOnce(before)
    }
}

unsafe extern "C" {
    fn mi_collect(force: bool);
}

/// chiacraft (batch-unpack, 12-06): every rayon thread hands the free pages its mimalloc heap
/// still holds back to the system (`mi_collect(true)` only reaches the calling thread's heap).
/// Run after the import, so what it freed is not carried into the far land's rebuild.
pub fn collect_rayon_heaps() {
    // SAFETY: a plain allocator call, on each pool thread's own heap.
    rayon::broadcast(|_| unsafe { mi_collect(true) });
    unsafe { mi_collect(true) };
}

/// chiacraft (rf2, 12-11): the calling thread's mimalloc heap hands its free pages back to the system
/// (not forced: what is quick to give back), between the paced let-go's steps (`server::let_go`).
pub fn collect_own_heap() {
    // SAFETY: a plain allocator call, on the calling thread's own heap.
    unsafe { mi_collect(false) };
}

/// chiacraft (wd1, 12-11): everything mimalloc has scheduled to purge goes back to the system now,
/// whatever its delay (`mi_collect(true)`: the calling thread's heap and, forced, every arena).
/// The vendored mimalloc v3's purge delay is 1000 ms (`purge_delay`), and an arena's expiry is set at its first free and not moved: all freed in that
/// second is decommitted in one pass, by whichever thread next takes the slow path (WD1: ~1 GB, a
/// 33-59 ms frame ~1 s after a far let-go). `core:purge_paced` calls this after each small step.
pub fn purge_now() {
    // SAFETY: a plain allocator call.
    unsafe { mi_collect(true) };
}

/// chiacraft (rf2, 12-11, `core:stall_watchdog`, read at start, off; a diagnostic): a thread that
/// sleeps 1 ms at a time and logs each time it wakes late by more than its usual oversleep plus
/// `STALL_OVER`: a stall that holds it too is the whole process's (memory, the kernel), one it misses
/// is the frame thread's own (a lock, its work). Each line gives the time, so a slow frame's line can
/// be matched to it; a line a minute gives its baseline.
///
/// A sleep never touches memory, so it misses a stall on the process's address space (a big free's
/// decommit holding it while the frame thread faults or maps): each tick also commits, touches and
/// releases 64 KB straight from the system (`memory_probe`, Windows) and logs it past `STALL_OVER`.
pub fn start_stall_watchdog() {
    WATCHDOG_ON.store(true, Ordering::Relaxed);
    const STALL_OVER: Duration = Duration::from_millis(12);
    let spawned = std::thread::Builder::new().name("stall watchdog".into()).spawn(|| {
        let tick = Duration::from_millis(1);
        // Its usual sleep, from the first 500 (a 15.6 ms timer where 1 ms is not to be had).
        let mut first = Vec::with_capacity(500);
        for _ in 0..500 {
            let t = Instant::now();
            std::thread::sleep(tick);
            first.push(t.elapsed());
        }
        first.sort_unstable();
        let usual = first[first.len() / 2];
        let limit = usual + STALL_OVER;
        log::info!(target: "load", "stall watchdog: a 1 ms sleep takes {:.2} ms (median); logged past {:.1} ms", usual.as_secs_f64() * 1000.0, limit.as_secs_f64() * 1000.0);
        let (mut since, mut worst, mut late) = (Instant::now(), Duration::ZERO, 0u32);
        let (mut mem_worst, mut mem_late) = (Duration::ZERO, 0u32);
        loop {
            let t = Instant::now();
            std::thread::sleep(tick);
            let took = t.elapsed();
            worst = worst.max(took);
            if took > limit {
                late += 1;
                log::info!(target: "load", "stall watchdog: woke {:.1} ms late (slept {:.1} ms)", (took - usual).as_secs_f64() * 1000.0, took.as_secs_f64() * 1000.0);
            }
            if let Some(mem) = memory_probe() {
                mem_worst = mem_worst.max(mem);
                if mem > STALL_OVER {
                    mem_late += 1;
                    log::info!(target: "load", "stall watchdog: memory probe took {:.1} ms (64 KB commit, touch, release)", mem.as_secs_f64() * 1000.0);
                }
            }
            if since.elapsed() >= Duration::from_secs(60) {
                log::info!(
                    target: "load",
                    "stall watchdog: last minute {late} late, worst sleep {:.1} ms; memory probe {mem_late} slow, worst {:.2} ms",
                    worst.as_secs_f64() * 1000.0,
                    mem_worst.as_secs_f64() * 1000.0
                );
                (since, worst, late, mem_worst, mem_late) = (Instant::now(), Duration::ZERO, 0, Duration::ZERO, 0);
            }
        }
    });
    if let Err(e) = spawned {
        log::warn!("stall watchdog: no thread ({e})");
    }
}

static WATCHDOG_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// chiacraft (rf2, 12-11): `core:stall_watchdog` is on: the far table logs its buffers' growth and
/// big writes (`FarTable::cull`).
pub fn watchdog_on() -> bool {
    WATCHDOG_ON.load(Ordering::Relaxed)
}

/// chiacraft (rf2, 12-11): the watchdog's memory probe: how long committing, touching and releasing
/// 64 KB straight from the system takes (each step takes the process's address-space lock). None
/// where there is no probe (not Windows, or the system refused).
fn memory_probe() -> Option<Duration> {
    #[cfg(windows)]
    {
        unsafe extern "system" {
            fn VirtualAlloc(addr: *mut u8, size: usize, kind: u32, protect: u32) -> *mut u8;
            fn VirtualFree(addr: *mut u8, size: usize, kind: u32) -> i32;
        }
        const SIZE: usize = 64 << 10;
        const MEM_COMMIT: u32 = 0x1000;
        const MEM_RESERVE: u32 = 0x2000;
        const MEM_RELEASE: u32 = 0x8000;
        const PAGE_READWRITE: u32 = 0x04;
        let t = Instant::now();
        // SAFETY: a fresh private mapping of SIZE bytes, written only within it, then released whole.
        unsafe {
            let p = VirtualAlloc(std::ptr::null_mut(), SIZE, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
            if p.is_null() {
                return None;
            }
            for page in (0..SIZE).step_by(4096) {
                p.add(page).write_volatile(1);
            }
            VirtualFree(p, 0, MEM_RELEASE);
        }
        Some(t.elapsed())
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// chiacraft (host-alloc, 12-07): `core:alloc_purge`, read at start (Windows only, off): mimalloc
/// gives freed memory back to the system at once for the whole run, not after its purge delay
/// (1000 ms in the v3 we build). memhunt mh2 (5090, tf_ours route, MIMALLOC_PURGE_DELAY=0 against default, two arms
/// each): the commit peak 9.1 to 8.3 GB, the commit held mid-run the same; its frame cost is still
/// to be judged in an alone run. A `PurgeAtOnce` guard puts this back, not the 1000 ms, on drop.
pub fn purge_at_once_always() {
    if cfg!(windows) {
        // SAFETY: as in `PurgeAtOnce::new`.
        unsafe { mi_option_set(MI_OPTION_PURGE_DELAY, 0) };
        log::info!(target: "alloc", "alloc purge: mimalloc's purge delay 0 for the run (core:alloc_purge)");
    }
}

/// chiacraft (rf2, 12-11): `core:alloc_purge` 2, a diagnostic (Windows only): mimalloc never gives
/// freed memory back to the system this run (purge delay -1), so no decommit at all: RF5 (delay
/// 0) ended the stalls after the far land's let-go and RF6 (our regions pooled) did not, while
/// mimalloc purged 21.6 GB in flight; with none, the stalls left are not the purge's.
pub fn purge_never_always() {
    if cfg!(windows) {
        // SAFETY: as in `PurgeAtOnce::new`.
        unsafe { mi_option_set(MI_OPTION_PURGE_DELAY, -1) };
        log::info!(target: "alloc", "alloc purge: mimalloc never purges this run (purge delay -1, core:alloc_purge 2)");
    }
}

impl Drop for PurgeAtOnce {
    fn drop(&mut self) {
        // SAFETY: as in `new`.
        unsafe { mi_option_set(MI_OPTION_PURGE_DELAY, self.0) };
    }
}

/// Resident memory of the process in bytes, 0 where unknown.
#[cfg(windows)]
pub fn memory() -> u64 {
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        page_faults: u32,
        peak_working_set: usize,
        working_set: usize,
        quota_peak_paged: usize,
        quota_paged: usize,
        quota_peak_non_paged: usize,
        quota_non_paged: usize,
        pagefile: usize,
        peak_pagefile: usize,
    }
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
        fn K32GetProcessMemoryInfo(process: *mut core::ffi::c_void, counters: *mut Counters, cb: u32) -> i32;
    }
    let mut c = Counters { cb: size_of::<Counters>() as u32, ..Default::default() };
    if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) } != 0 {
        PAGE_FAULTS.store(c.page_faults as u64, Ordering::Relaxed);
        PEAK.fetch_max(c.peak_working_set as u64, Ordering::Relaxed);
        COMMIT_PEAK.fetch_max(c.peak_pagefile as u64, Ordering::Relaxed);
        COMMIT_NOW.store(c.pagefile as u64, Ordering::Relaxed);
        c.working_set as u64
    } else {
        0
    }
}

/// chiacraft (memory-cuts): the most resident memory the process has had (Windows' peak working
/// set, Linux's `VmHWM`), in bytes; 0 where unknown. Imports log it at their end.
#[cfg(windows)]
pub fn memory_peak() -> u64 {
    memory();
    PEAK.load(Ordering::Relaxed)
}

#[cfg(windows)]
static PEAK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// chiacraft (batch-unpack, 12-06): the most private memory the process has committed (Windows'
/// `PeakPagefileUsage`), in bytes; 0 where unknown. Unlike the peak working set, Windows does not
/// trim it when other programs want the RAM: one demo_world import commit read 2.16 and 2.97 GB
/// of working set beside other games.
#[cfg(windows)]
pub fn commit_peak() -> u64 {
    memory();
    COMMIT_PEAK.load(Ordering::Relaxed)
}

#[cfg(windows)]
static COMMIT_PEAK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// chiacraft (batch-unpack, 12-06): the private memory the process has committed now (Windows'
/// `PagefileUsage`), in bytes; 0 where unknown. With `memory()`, for what an import left behind.
#[cfg(windows)]
pub fn commit_now() -> u64 {
    memory();
    COMMIT_NOW.load(Ordering::Relaxed)
}

#[cfg(windows)]
static COMMIT_NOW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(not(windows))]
pub fn commit_now() -> u64 {
    0
}

/// chiacraft (cover-batch, 12-10): the process's page faults so far (Windows' `PageFaultCount`, soft
/// and hard); 0 where unknown. A join's long step logs its share (R7: the far cover's 29-34 s, 1.6M).
#[cfg(windows)]
pub fn page_faults() -> u64 {
    memory();
    PAGE_FAULTS.load(Ordering::Relaxed)
}

#[cfg(windows)]
static PAGE_FAULTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(not(windows))]
pub fn page_faults() -> u64 {
    0
}

/// chiacraft (cover-batch, 12-10): physical memory free for the process now (Windows'
/// `ullAvailPhys`), in bytes; 0 where unknown.
#[cfg(windows)]
pub fn free_ram() -> u64 {
    #[repr(C)]
    struct Status {
        length: u32,
        load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(status: *mut Status) -> i32;
    }
    let mut st = Status {
        length: size_of::<Status>() as u32,
        load: 0,
        total_phys: 0,
        avail_phys: 0,
        total_page_file: 0,
        avail_page_file: 0,
        total_virtual: 0,
        avail_virtual: 0,
        avail_extended_virtual: 0,
    };
    // SAFETY: a plain query into a struct of the size it is told.
    if unsafe { GlobalMemoryStatusEx(&mut st) } != 0 { st.avail_phys } else { 0 }
}

#[cfg(not(windows))]
pub fn free_ram() -> u64 {
    0
}

#[cfg(not(windows))]
pub fn commit_peak() -> u64 {
    0
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn memory_peak() -> u64 {
    proc_kb("/proc/self/status", "VmHWM:")
}

#[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
pub fn memory_peak() -> u64 {
    0
}

/// A `<key> <value> kB` line of a `/proc` file, in bytes (0 where it is missing).
#[cfg(any(target_os = "linux", target_os = "android"))]
fn proc_kb(path: &str, key: &str) -> u64 {
    let Ok(src) = std::fs::read_to_string(path) else { return 0 };
    let kb = src
        .lines()
        .find_map(|line| line.strip_prefix(key))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    kb * 1024
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn memory() -> u64 {
    proc_kb("/proc/self/status", "VmRSS:")
}

/// chiacraft (memory-leaks, 12-06): on macOS (and iOS) the task's physical footprint
/// (`task_info(TASK_VM_INFO).phys_footprint`, what Activity Monitor's Memory column shows: resident
/// and compressed memory the process owns), where this was 0 and the Mac's memory lines read 0.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub fn memory() -> u64 {
    // `task_vm_info_data_t` as 64-bit words: virtual_size, region_count + page_size, resident_size,
    // resident_size_peak, device, device_peak, internal, internal_peak, external, external_peak, reusable,
    // reusable_peak, purgeable_volatile_pmap, _resident, _virtual, compressed, compressed_peak,
    // compressed_lifetime, then phys_footprint (word 18, the end of TASK_VM_INFO_REV1); room for the
    // later revisions after it.
    const TASK_VM_INFO: i32 = 22;
    const PHYS_FOOTPRINT: usize = 18;
    unsafe extern "C" {
        static mach_task_self_: u32;
        fn task_info(task: u32, flavor: i32, info: *mut i32, count: *mut u32) -> i32;
    }
    let mut info = [0u64; 64];
    // In 32-bit words (`natural_t`), as `TASK_VM_INFO_COUNT`.
    let mut count = (info.len() * 2) as u32;
    let kr = unsafe { task_info(mach_task_self_, TASK_VM_INFO, info.as_mut_ptr().cast(), &mut count) };
    if kr != 0 || (count as usize) < (PHYS_FOOTPRINT + 1) * 2 {
        return 0;
    }
    info[PHYS_FOOTPRINT]
}

#[cfg(not(any(windows, target_os = "linux", target_os = "android", target_os = "macos", target_os = "ios")))]
pub fn memory() -> u64 {
    0
}

/// Physical memory of the machine in bytes, 0 where unknown.
#[cfg(windows)]
pub fn total_memory() -> u64 {
    #[repr(C)]
    struct Status {
        length: u32,
        load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page: u64,
        avail_page: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended: u64,
    }
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(status: *mut Status) -> i32;
    }
    let mut s = Status {
        length: size_of::<Status>() as u32,
        load: 0,
        total_phys: 0,
        avail_phys: 0,
        total_page: 0,
        avail_page: 0,
        total_virtual: 0,
        avail_virtual: 0,
        avail_extended: 0,
    };
    if unsafe { GlobalMemoryStatusEx(&mut s) } != 0 { s.total_phys } else { 0 }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn total_memory() -> u64 {
    proc_kb("/proc/meminfo", "MemTotal:")
}

#[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
pub fn total_memory() -> u64 {
    0
}

/// The processor's marketing name ("AMD Ryzen 9 5900X") from CPUID, without the trademark and
/// core count noise; the OS identifier string where CPUID has no name.
pub fn cpu_name() -> String {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        if __cpuid(0x8000_0000).eax >= 0x8000_0004 {
            let mut bytes = Vec::with_capacity(48);
            for leaf in 0x8000_0002u32..=0x8000_0004 {
                let r = __cpuid(leaf);
                for v in [r.eax, r.ebx, r.ecx, r.edx] {
                    bytes.extend_from_slice(&v.to_le_bytes());
                }
            }
            let raw = String::from_utf8_lossy(&bytes)
                .trim_matches(|c: char| c == '\0' || c.is_whitespace())
                .to_string();
            let name = tidy_cpu_name(&raw);
            if !name.is_empty() {
                return name;
            }
        }
    }
    std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_default()
}

#[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
fn tidy_cpu_name(raw: &str) -> String {
    let mut s = raw
        .replace("(R)", "")
        .replace("(TM)", "")
        .replace("(tm)", "");
    // Intel: "... CPU @ 3.60GHz"; AMD: "... 12-Core Processor".
    if let Some(i) = s.find(" @ ") {
        s.truncate(i);
    }
    let words: Vec<&str> = s
        .split_whitespace()
        .filter(|w| !w.ends_with("-Core") && *w != "Processor" && *w != "CPU")
        .collect();
    words.join(" ")
}

// ---------------------------------------------------------------- per-mod time

/// Mod callback time and calls between two looks, without resetting what other readers see.
#[derive(Default)]
pub struct ModWindow {
    last: Vec<(u64, u64)>,
    at: Option<Instant>,
}

impl ModWindow {
    /// (mod id, nanoseconds, calls) since the previous call, and the seconds that covers.
    pub fn take(&mut self) -> (Vec<(String, u64, u64)>, f64) {
        let Some(c) = crate::content::try_content() else { return (Vec::new(), 0.0) };
        let now: Vec<(u64, u64)> = (0..c.mods.len())
            .map(|i| crate::host::mod_totals(ModId(i as u32)))
            .collect();
        let secs = self.at.map_or(0.0, |t| t.elapsed().as_secs_f64());
        if self.at.is_none() {
            // The first look only sets the baseline.
            self.last = now.clone();
        }
        let out = c
            .mods
            .iter()
            .zip(&now)
            .enumerate()
            .map(|(i, (m, n))| {
                let (ns, calls) = self.last.get(i).copied().unwrap_or_default();
                (m.id.clone(), n.0 - ns, n.1 - calls)
            })
            .collect();
        self.last = now;
        self.at = Some(Instant::now());
        (out, secs)
    }
}

// ---------------------------------------------------------------- periodic reports

/// What the app hands over each frame for the `frame` and `summary` reports.
pub struct FrameSample<'a> {
    pub frame_ms: f32,
    pub cpu: &'a [f32; 5],
    /// chiacraft (lod-ab): the frame `frame_ms` timed is the last one (from its start to this
    /// one's): its CPU steps, and the time between its end and this frame's start.
    pub last_cpu: &'a [f32; 5],
    pub gap_ms: f32,
    pub cpu_id: u64,
    pub profile: Option<&'a weft_render::GpuProfile>,
    pub client_cubes: usize,
    pub client_entities: usize,
    pub pending_meshes: usize,
    pub server: Option<&'a crate::server::Shared>,
}

#[derive(Default)]
pub struct Reporter {
    second: Option<Instant>,
    summary: Option<Instant>,
    frames: u32,
    frame_sum: f64,
    frame_max: f32,
    cpu: [f64; 5],
    gpu: [f64; crate::bench::GPU_N],
    /// chiacraft: each GPU part's longest frame this second.
    gpu_max: [f32; crate::bench::GPU_N],
    gpu_frames: u32,
    /// chiacraft: each GPU probe's ms summed this second, and over how many frames.
    probes: Vec<(&'static str, f64, u32)>,
    mods: ModWindow,
    /// chiacraft (lod-redesign, 12-10): the frame thread's CPU time (user, kernel; ms) and the process's page
    /// faults at the last frame, for a slow frame's `thread` part (`thread_clock`).
    clock: Option<(f64, f64, u64)>,
}

/// chiacraft (lod-redesign, 12-10): the calling thread's CPU time so far (user, kernel; ms) and the process's
/// page faults so far (Windows; None elsewhere). Across a slow frame: a thread that ran the whole time was busy
/// (its CPU near the frame's ms), one that ran little was off its core (preempted, or waiting on a lock, a
/// page fault or the driver); faults show whether memory was paged in.
fn thread_clock() -> Option<(f64, f64, u64)> {
    #[cfg(windows)]
    {
        #[repr(C)]
        #[derive(Default)]
        struct Counters {
            cb: u32,
            page_faults: u32,
            rest: [usize; 8],
        }
        unsafe extern "system" {
            fn GetCurrentThread() -> isize;
            fn GetCurrentProcess() -> isize;
            fn GetThreadTimes(thread: isize, created: *mut u64, exited: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
            fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, cb: u32) -> i32;
        }
        let (mut c, mut e, mut k, mut u) = (0u64, 0u64, 0u64, 0u64);
        let cb = size_of::<Counters>() as u32;
        let mut m = Counters { cb, ..Default::default() };
        // SAFETY: plain Win32 calls on the current thread and process with out-pointers to locals.
        let ok = unsafe {
            GetThreadTimes(GetCurrentThread(), &mut c, &mut e, &mut k, &mut u) != 0
                && K32GetProcessMemoryInfo(GetCurrentProcess(), &mut m, cb) != 0
        };
        // 100 ns units.
        ok.then(|| (u as f64 / 1e4, k as f64 / 1e4, m.page_faults as u64))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// chiacraft (wd1, 12-11): `core:stall_probe` (a diagnostic, off; read live). WD1: frames of 30-55 ms in
/// "rec: world draw" ~1 s after a far let-go's thread ended, the frame thread waiting (cpu 0) or in the
/// kernel, in some 5090 runs and not others (RF6, RF2on1, RF10b, RF13b: 2 each). With it on, each slow
/// frame line adds what freed memory in the 3 s before: the let-go and pool-give jobs that ended (what,
/// items, how long they took, whether their thread ended, how long ago), and mimalloc's purged bytes
/// since its last reading (taken once a second while on).
fn stall_probe_on() -> bool {
    crate::config::try_by_name("core:stall_probe").is_some_and(|id| crate::config::get(id) != 0.0)
}

struct Freed {
    at: Instant,
    what: &'static str,
    items: usize,
    took: Duration,
    ended: bool,
}

static FREED: std::sync::Mutex<std::collections::VecDeque<Freed>> = std::sync::Mutex::new(std::collections::VecDeque::new());
static PURGE_MARK: std::sync::Mutex<Option<(Instant, i64)>> = std::sync::Mutex::new(None);
/// chiacraft (jh1, 12-11): live bytes, by shard, at the last 1 s reading (`stall_probe_tick`).
static LIVE_MARK: std::sync::Mutex<Option<(Instant, [i64; LIVE_SHARDS])>> = std::sync::Mutex::new(None);
/// A fall in live bytes over one reading this big gets a line (`stall_probe_tick`).
const LIVE_DROP: i64 = 256 << 20;

/// A far let-go or pool give done (`started` when it began; `ended`: its thread ends now), for the
/// stall probe. Kept 3 s, 32 at most.
pub fn note_freed(what: &'static str, items: usize, started: Instant, ended: bool) {
    if !stall_probe_on() {
        return;
    }
    let mut q = FREED.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    while q.front().is_some_and(|f| now - f.at > Duration::from_secs(3)) || q.len() >= 32 {
        q.pop_front();
    }
    q.push_back(Freed { at: now, what, items, took: now - started, ended });
}

/// Once a second while the probe is on: mimalloc's purged-in-all, for the slow frame's delta.
fn stall_probe_tick() {
    if !stall_probe_on() {
        return;
    }
    let mut mark = PURGE_MARK.lock().unwrap_or_else(|e| e.into_inner());
    if mark.is_none_or(|(t, _)| t.elapsed() >= Duration::from_secs(1))
        && let Some(st) = mimalloc_stats()
    {
        *mark = Some((Instant::now(), st[4]));
    }
    drop(mark);
    // JH1: a fall in live bytes of `LIVE_DROP` or more since the last reading, which mimalloc's purge
    // hands back ~1 s later in one pass: by how much, and the shards that fell most with the threads
    // that last took them (the 1.2 GB purge at ~15 s of a join had no far let-go before it).
    let mut live = LIVE_MARK.lock().unwrap_or_else(|e| e.into_inner());
    if live.is_none_or(|(t, _)| t.elapsed() >= Duration::from_secs(1)) {
        let now: [i64; LIVE_SHARDS] = std::array::from_fn(|i| LIVE[i].0.load(Ordering::Relaxed));
        if let Some((t, before)) = *live {
            let (a, b): (i64, i64) = (before.iter().sum(), now.iter().sum());
            if a - b >= LIVE_DROP {
                let mut fell: Vec<(usize, i64)> = (0..LIVE_SHARDS).map(|i| (i, before[i] - now[i])).filter(|f| f.1 > 0).collect();
                fell.sort_by_key(|f| std::cmp::Reverse(f.1));
                let top: Vec<String> = fell.iter().take(4).map(|&(i, d)| format!("{} -{:.0} MB", shard_name(i), d as f64 / 1048576.0)).collect();
                log::info!(
                    target: "alloc",
                    "stall probe: live bytes fell {:.0} MB in the last {:.0} ms ({:.2} -> {:.2} GB); most by shard (its last thread): {}",
                    (a - b) as f64 / 1048576.0,
                    t.elapsed().as_secs_f64() * 1000.0,
                    a as f64 / (1u64 << 30) as f64,
                    b as f64 / (1u64 << 30) as f64,
                    top.join(", ")
                );
            }
        }
        *live = Some((Instant::now(), now));
    }
}

fn stall_probe_text() -> String {
    if !stall_probe_on() {
        return String::new();
    }
    let now = Instant::now();
    let purged = match (*PURGE_MARK.lock().unwrap_or_else(|e| e.into_inner()), mimalloc_stats()) {
        (Some((t, before)), Some(st)) if before >= 0 && st[4] >= 0 => {
            format!("purged {:.0} MB in the last {:.0} ms", (st[4] - before) as f64 / 1048576.0, (now - t).as_secs_f64() * 1000.0)
        }
        _ => "purged unknown".to_string(),
    };
    let q = FREED.lock().unwrap_or_else(|e| e.into_inner());
    let freed: Vec<String> = q
        .iter()
        .filter(|f| now - f.at <= Duration::from_secs(3))
        .map(|f| {
            format!(
                "{} {} items in {:.0} ms{} {:.0} ms ago",
                f.what,
                f.items,
                f.took.as_secs_f64() * 1000.0,
                if f.ended { ", thread ended" } else { "" },
                (now - f.at).as_secs_f64() * 1000.0
            )
        })
        .collect();
    format!(" | stall probe: {purged}; freed in the last 3 s: {}", if freed.is_empty() { "none".to_string() } else { freed.join("; ") })
}

impl Reporter {
    pub fn frame(&mut self, s: &FrameSample) {
        COUNT_ALLOCS.store(on(Channel::Alloc, Level::Debug), Ordering::Relaxed);
        stall_probe_tick();
        let now = Instant::now();
        if self.summary.is_none() {
            self.mods.take();
        }
        let second = *self.second.get_or_insert(now);
        let summary = *self.summary.get_or_insert(now);
        let clock = thread_clock();
        let last_clock = std::mem::replace(&mut self.clock, clock);
        // chiacraft (lod-ab): a frame over 30 ms, its whole timeline: its CPU steps and the wait
        // after it until the next frame started, the GPU parts of the last frame the GPU finished,
        // and its update parts over 0.5 ms.
        let profile = s.profile.filter(|p| p.parts.len() == crate::bench::GPU_N);
        let gpu = profile.map_or(&[][..], |p| p.parts.as_slice());
        let labels = profile.map_or(&[][..], |p| p.probes.as_slice());
        let gpu_id = profile.map_or(0, |p| p.id);
        if s.frame_ms > 30.0 && on(Channel::Frame, Level::Debug) {
            let cpu: Vec<String> = crate::bench::CPU_PARTS
                .iter()
                .zip(s.last_cpu)
                .map(|(k, v)| format!("{k} {v:.1}"))
                .collect();
            let gpu: Vec<String> = crate::bench::GPU_PARTS
                .iter()
                .zip(gpu)
                .filter(|(_, v)| **v >= 0.1)
                .map(|(k, v)| format!("{k} {v:.1}"))
                .collect();
            let parts: Vec<String> = frame_parts(0.5)
                .iter()
                .map(|(k, v)| format!("{k} {v:.1}"))
                .collect();
            // chiacraft (turn-stutter, 12-06): with `core:gpu_probes`, that GPU frame's probes over
            // 2 ms each, the steps inside its parts (a turn's 45 ms "pre_world": which step).
            let probes: Vec<String> = labels
                .iter()
                .filter(|(_, v)| *v >= 2.0)
                .map(|(n, v)| format!("{n} {v:.1}"))
                .collect();
            // chiacraft (lod-redesign, 12-10): the frame thread's own CPU over the frame and the page faults (the
            // 35-75 ms hitches land in a different step each time: busy, or off its core?).
            let thread = match (last_clock, clock) {
                (Some(a), Some(b)) => format!(
                    " | thread cpu {:.1} (kernel {:.1}), page faults {}",
                    (b.0 - a.0) + (b.1 - a.1),
                    b.1 - a.1,
                    b.2.wrapping_sub(a.2)
                ),
                _ => String::new(),
            };
            // chiacraft (wd1, 12-11, `core:stall_probe`): what freed memory just before (WD1's world-draw stalls).
            let stall = stall_probe_text();
            log::debug!(target: "frame", "slow frame {:.1} ms: cpu {}, between frames {:.1} | gpu {} | update {}{}{thread}{stall} | cpu_id {} gpu_id {gpu_id}", s.frame_ms, cpu.join(", "), s.gap_ms, gpu.join(", "), parts.join(", "), if probes.is_empty() { String::new() } else { format!(" | probes {}", probes.join(", ")) }, s.cpu_id);
        }
        self.frames += 1;
        self.frame_sum += s.frame_ms as f64;
        self.frame_max = self.frame_max.max(s.frame_ms);
        for (a, v) in self.cpu.iter_mut().zip(s.cpu) {
            *a += *v as f64;
        }
        for &(n, v) in labels {
            match self.probes.iter_mut().find(|p| p.0 == n) {
                Some(p) => (p.1, p.2) = (p.1 + v as f64, p.2 + 1),
                None => self.probes.push((n, v as f64, 1)),
            }
        }
        if gpu.len() >= crate::bench::GPU_N {
            for (a, v) in self.gpu.iter_mut().zip(gpu) {
                *a += *v as f64;
            }
            for (a, v) in self.gpu_max.iter_mut().zip(gpu) {
                *a = a.max(*v);
            }
            self.gpu_frames += 1;
        }
        let elapsed = (now - second).as_secs_f64();
        if elapsed >= 1.0 {
            self.second = Some(now);
            self.per_second(s, elapsed);
        }
        if (now - summary).as_secs_f64() >= 10.0 && on(Channel::Summary, Level::Debug) {
            self.summary = Some(now);
            self.summarize(s);
        }
    }

    fn per_second(&mut self, s: &FrameSample, secs: f64) {
        let n = self.frames.max(1) as f64;
        if on(Channel::Frame, Level::Debug) {
            let cpu: Vec<String> = crate::bench::CPU_PARTS
                .iter()
                .zip(self.cpu)
                .map(|(k, v)| format!("{k} {:.2}", v / n))
                .collect();
            let g = self.gpu_frames.max(1) as f64;
            let gpu: Vec<String> = crate::bench::GPU_PARTS
                .iter()
                .zip(self.gpu)
                .zip(self.gpu_max)
                .map(|((k, v), m)| format!("{k} {:.2} (max {m:.1})", v / g))
                .collect();
            let server = s.server.map_or(String::new(), |sh| {
                let phases: Vec<String> = crate::server::PHASES
                    .iter()
                    .zip(&sh.phase_us)
                    .map(|(k, v)| format!("{k} {:.2}", v.load(Ordering::Relaxed) as f64 / 1000.0))
                    .collect();
                format!(" | server {:.2} ms: {}", sh.tick_us.load(Ordering::Relaxed) as f64 / 1000.0, phases.join(", "))
            });
            log::debug!(target: "frame", "{:.0} fps, frame avg {:.2} max {:.2} ms | cpu {} | gpu {}{server}", self.frames as f64 / secs, self.frame_sum / n, self.frame_max, cpu.join(", "), gpu.join(", "));
            log_parts(n);
            if !self.probes.is_empty() {
                let probes: Vec<String> = self
                    .probes
                    .iter()
                    .map(|(k, v, c)| format!("{k} {:.2}", v / (*c).max(1) as f64))
                    .collect();
                log::debug!(target: "frame", "gpu probes ms (each the time since the mark or probe before it): {}", probes.join(", "));
            }
        }
        if on(Channel::Net, Level::Debug) {
            for (dir, name) in [(0, "to clients"), (1, "to server")] {
                let mut parts = Vec::new();
                for (k, c) in NET[dir].iter().enumerate() {
                    let (count, bytes) = (c.0.swap(0, Ordering::Relaxed), c.1.swap(0, Ordering::Relaxed));
                    if count > 0 {
                        use crate::net::Message;
                        let kind = if dir == 0 { crate::net::ToClient::KINDS } else { crate::net::ToServer::KINDS }
                            .get(k)
                            .copied()
                            .unwrap_or("?");
                        parts.push(if bytes > 0 { format!("{kind} {count} ({})", size(bytes)) } else { format!("{kind} {count}") });
                    }
                }
                if !parts.is_empty() {
                    log::debug!(target: "net", "{name} per {secs:.1} s: {}", parts.join(", "));
                }
            }
        }
        if on(Channel::Light, Level::Debug) {
            let (cubes, steps, ns) = (LIGHT_CUBES.take(), LIGHT_STEPS.take(), LIGHT_NS.take());
            let (pre, pre_ns) = (PRELIT.take(), PRELIT_NS.take());
            if cubes + steps + pre > 0 {
                log::debug!(
                    target: "light",
                    "{cubes} cubes lit, {steps} flood steps in {secs:.1} s ({:.0} us a cube); {pre} prelit ({:.0} us each)",
                    ns as f64 / cubes.max(1) as f64 / 1000.0,
                    pre_ns as f64 / pre.max(1) as f64 / 1000.0
                );
            }
        }
        if on(Channel::Load, Level::Debug) {
            let (gpu, fin, fin_ns, joined, busy) =
                (TERRAIN_GPU.take(), TERRAIN_FINISHED.take(), TERRAIN_FINISH_NS.take(), TERRAIN_JOINED.take(), TERRAIN_BUSY_NS.take());
            let (uploads, upload_ns) = (UPLOADS.take(), UPLOAD_NS.take());
            if gpu + fin + joined + uploads > 0 {
                log::debug!(
                    target: "load",
                    "terrain per {secs:.1} s: {gpu} from the GPU (at most {} a frame), {fin} finished ({:.0} us each on a worker), {joined} put in, terrain thread busy {:.0}%; {uploads} meshes uploaded ({:.1} us each on the frame thread)",
                    TERRAIN_GPU_MOST.swap(0, Ordering::Relaxed),
                    fin_ns as f64 / fin.max(1) as f64 / 1000.0,
                    busy as f64 / secs / 1e7,
                    upload_ns as f64 / uploads.max(1) as f64 / 1000.0
                );
            }
            let parts: Vec<String> = TERRAIN_PARTS
                .iter()
                .zip(&TERRAIN_PART_NS)
                .map(|(k, v)| format!("{k} {:.0}", v.swap(0, Ordering::Relaxed) as f64 / secs / 1e6))
                .collect();
            if busy > 0 {
                log::debug!(target: "load", "terrain thread ms a second: {}", parts.join(", "));
                let pool: Vec<String> = (0..5)
                    .map(|i| {
                        let wall = TERRAIN_POOL_WALL_NS[i].swap(0, Ordering::Relaxed) as f64;
                        let work = TERRAIN_POOL_WORK_NS[i].swap(0, Ordering::Relaxed) as f64;
                        let calls = TERRAIN_POOL_CALLS[i].swap(0, Ordering::Relaxed);
                        let items = TERRAIN_POOL_ITEMS[i].swap(0, Ordering::Relaxed);
                        format!(
                            "{} wall {:.0} work {:.0} ({:.1} threads) in {calls} calls, {items} items",
                            TERRAIN_POOL_PARTS[i],
                            wall / secs / 1e6,
                            work / secs / 1e6,
                            work / wall.max(1.0)
                        )
                    })
                    .collect();
                log::debug!(target: "load", "terrain light pool ms a second ({} threads): {}", crate::client::terrain::pool().current_num_threads(), pool.join("; "));
                let kinds: Vec<String> = (0..5)
                    .map(|i| {
                        let n = LIGHT_RUN_N[i].swap(0, Ordering::Relaxed);
                        let ns = LIGHT_RUN_NS[i].swap(0, Ordering::Relaxed) as f64;
                        format!("{} {n} cubes {:.0} ms ({:.0} us each)", LIGHT_RUN_KINDS[i], ns / secs / 1e6, ns / 1e3 / n.max(1) as f64)
                    })
                    .collect();
                log::debug!(target: "load", "client light runs a second by cube: {}", kinds.join("; "));
            }
            let (made, off, age) = (LOD_MADE.take(), LOD_CALLED_OFF.take(), LOD_AGE_NS.take());
            let (heights, heights_ns, meshed, mesh_ns) = (LOD_HEIGHTS.take(), LOD_HEIGHTS_NS.take(), LOD_MESHED.take(), LOD_MESH_NS.take());
            let (faces, faces_ns) = (LOD_FACES.take(), LOD_FACES_NS.take());
            let boxq: Vec<u64> = LOD_BOX.iter().map(Counter::take).collect();
            if boxq[0] > 0 {
                let per = |n: u64| n / boxq[0];
                log::debug!(
                    target: "load",
                    "distant terrain box tiles per {secs:.1} s: {}, quads each: {} tops, {} walls, {} crown tops and undersides, {} crown sides and trunks",
                    boxq[0],
                    per(boxq[1]),
                    per(boxq[2]),
                    per(boxq[3]),
                    per(boxq[4])
                );
            }
            let missing = LOD_MISSING.load(Ordering::Relaxed);
            if made + off > 0 || missing > 0 {
                log::debug!(
                    target: "load",
                    "distant terrain per {secs:.1} s: {made} tiles made ({:.0} ms from asked to made), {off} called off, {} wanted, {missing} not made yet, {} asked; heights {:.0} us, mesh {:.0} us each, of which {:.0} us in {:.0} face calls",
                    age as f64 / made.max(1) as f64 / 1e6,
                    LOD_WANTED.load(Ordering::Relaxed),
                    LOD_PENDING.load(Ordering::Relaxed),
                    heights_ns as f64 / heights.max(1) as f64 / 1000.0,
                    mesh_ns as f64 / meshed.max(1) as f64 / 1000.0,
                    faces_ns as f64 / meshed.max(1) as f64 / 1000.0,
                    faces as f64 / meshed.max(1) as f64,
                );
            }
        }
        if on(Channel::Mesh, Level::Debug) {
            let (meshed, ns) = (MESHED.take(), MESH_NS.take());
            if meshed > 0 || s.pending_meshes > 0 {
                log::debug!(target: "mesh", "{meshed} meshed in {secs:.1} s, {:.0} us each on a worker, {} waiting", ns as f64 / meshed.max(1) as f64 / 1000.0, s.pending_meshes);
            }
        }
        if on(Channel::Alloc, Level::Debug) {
            let (n, bytes) = (ALLOCS.take(), ALLOC_BYTES.take());
            log::debug!(target: "alloc", "{:.0} allocations/s, {}/s, {} resident", n as f64 / secs, size((bytes as f64 / secs) as u64), size(memory()));
            // chiacraft (memhunt, 12-07): live data against what mimalloc holds and the process commits.
            let live = live_bytes();
            let mb = |b: i64| b as f64 / 1048576.0;
            match mimalloc_stats() {
                Some([committed, committed_peak, reserved, in_pages, purged, commit, commit_peak]) => log::debug!(
                    target: "alloc",
                    "memory: live {:.0} MB; mimalloc committed {:.0} MB (peak {:.0}), in pages {:.0}, reserved {:.0}, purged {:.0} in all; kept free {:.0} MB; process commit {:.0} MB (peak {:.0}), outside mimalloc {:.0} MB, resident {:.0} MB",
                    mb(live),
                    mb(committed),
                    mb(committed_peak),
                    mb(in_pages),
                    mb(reserved),
                    mb(purged),
                    mb(committed - live),
                    mb(commit),
                    mb(commit_peak),
                    mb(commit - committed),
                    memory() as f64 / 1048576.0
                ),
                None => log::debug!(target: "alloc", "memory: live {:.0} MB; mimalloc stats not readable", mb(live)),
            }
        }
        self.frames = 0;
        self.frame_sum = 0.0;
        self.frame_max = 0.0;
        self.cpu = [0.0; 5];
        self.gpu = [0.0; crate::bench::GPU_N];
        self.gpu_max = [0.0; crate::bench::GPU_N];
        self.gpu_frames = 0;
        self.probes.clear();
    }

    fn summarize(&mut self, s: &FrameSample) {
        let (mods, secs) = self.mods.take();
        let ticks = (secs * crate::world::TPS as f64).max(1.0);
        let mut mods: Vec<(String, u64, u64)> = mods.into_iter().filter(|m| m.2 > 0).collect();
        mods.sort_by(|a, b| b.1.cmp(&a.1));
        let mods: Vec<String> = mods
            .iter()
            .take(5)
            .map(|(id, ns, calls)| format!("{id} {:.3} ms/{:.0} calls", *ns as f64 / 1e6 / ticks, *calls as f64 / ticks))
            .collect();
        let server = s.server.map_or(String::new(), |sh| {
            format!(
                "tick {:.2} ms (max {:.2}), {} regions, {} cubes, {} entities | ",
                sh.tick_us.load(Ordering::Relaxed) as f64 / 1000.0,
                sh.tick_max_us.swap(0, Ordering::Relaxed) as f64 / 1000.0,
                sh.regions.load(Ordering::Relaxed),
                sh.cubes.load(Ordering::Relaxed),
                sh.entities.load(Ordering::Relaxed),
            )
        });
        log::debug!(
            target: "summary",
            "{server}client {} cubes, {} entities | {} resident | mods per tick: {}",
            s.client_cubes,
            s.client_entities,
            size(memory()),
            if mods.is_empty() { "-".to_string() } else { mods.join(", ") }
        );
    }
}

#[cfg(test)]
mod cpu_tests {
    #[test]
    fn cpu_names_lose_the_noise() {
        assert_eq!(super::tidy_cpu_name("AMD Ryzen 9 5900X 12-Core Processor"), "AMD Ryzen 9 5900X");
        assert_eq!(super::tidy_cpu_name("Intel(R) Core(TM) i7-8700K CPU @ 3.70GHz"), "Intel Core i7-8700K");
    }
}

pub fn size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.2} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.1} KB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}

// ---------------------------------------------------------------- crash reports

thread_local! {
    static CURRENT_MOD: Cell<u32> = const { Cell::new(u32::MAX) };
    /// Whether this thread is the server's (its own or its pool's): mod time here is the
    /// server's, the rest (drawing, the client's hooks) is not counted per tick.
    static SERVER: Cell<bool> = const { Cell::new(false) };
    /// Nanoseconds the mod calls made inside the one running took, so it isn't charged them too.
    static INNER_NS: Cell<u64> = const { Cell::new(0) };
}

/// This thread is the server's (`host::invoke` charges mod time here to `mod_totals`).
pub fn mark_server_thread() {
    SERVER.with(|s| s.set(true));
}

/// Whether this thread is the server's.
#[inline]
pub fn on_server() -> bool {
    SERVER.with(|s| s.get())
}

/// A mod call starts: what its caller's inner calls took so far, to give back at the end.
#[inline]
pub fn inner_start() -> u64 {
    INNER_NS.with(|c| c.replace(0))
}

/// A mod call that took `ns` ends: its own time (less the calls it made), and the caller's inner
/// time now (`saved` and this call).
#[inline]
pub fn inner_end(saved: u64, ns: u64) -> u64 {
    INNER_NS.with(|c| {
        let inner = c.replace(saved + ns);
        ns.saturating_sub(inner)
    })
}

/// Marks this thread as running `m`'s code; returns what to restore afterwards.
#[inline]
pub fn enter_mod(m: ModId) -> u32 {
    CURRENT_MOD.with(|c| c.replace(m.0))
}

#[inline]
pub fn leave_mod(prev: u32) {
    CURRENT_MOD.with(|c| c.set(prev));
}

fn current_mod() -> Option<String> {
    let m = CURRENT_MOD.try_with(|c| c.get()).unwrap_or(u32::MAX);
    (m != u32::MAX).then(|| crate::modloader::mod_id_name(ModId(m)).to_string())
}

static CRASH_DIR: OnceLock<PathBuf> = OnceLock::new();

pub(crate) fn vulkan_startup_faulted() -> bool {
    #[cfg(windows)]
    return native::fault_marker().is_some_and(|p| p.is_file());
    #[cfg(not(windows))]
    false
}

pub(crate) fn renderer_starting(vulkan: bool) {
    #[cfg(windows)]
    native::VULKAN_STARTING.store(vulkan, Ordering::Relaxed);
    #[cfg(not(windows))]
    let _ = vulkan;
}

pub(crate) fn renderer_started() {
    #[cfg(windows)]
    if native::VULKAN_STARTING.load(Ordering::Relaxed)
        && native::VULKAN_STARTING.swap(false, Ordering::Relaxed)
        && let Some(path) = native::fault_marker()
    {
        let _ = std::fs::remove_file(path);
    }
}

/// Panics and (on Windows) native faults write `crash-reports/crash-<time>.txt` naming the mod
/// that was running, with a backtrace and the last log lines.
pub fn install_crash_handler(run_dir: &std::path::Path) {
    let _ = CRASH_DIR.set(run_dir.join("crash-reports"));
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "panic".into());
        let at = info
            .location()
            .map(|l| format!(" at {}:{}", l.file(), l.line()))
            .unwrap_or_default();
        write_report(&format!("panic{at}: {msg}"));
        previous(info);
    }));
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    native::install();
}

/// chiacraft: a native fault's report, once per process: the first faulting thread writes it, and
/// a fault on another thread meanwhile (two warm threads in one driver's compiler: the crash
/// breadcrumb's run A2 on a Mac, 11-29) waits for it, up to 10 s, before the process ends.
/// Without the wait the second fault ended the process at once: an empty `compile-crash.txt` and
/// no report.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn native_report(what: impl FnOnce() -> String) {
    use std::sync::atomic::{AtomicU8, Ordering};
    // 0 none yet, 1 being written, 2 written.
    static STATE: AtomicU8 = AtomicU8::new(0);
    if STATE
        .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        write_report(&what());
        STATE.store(2, Ordering::Release);
        return;
    }
    let start = std::time::Instant::now();
    while STATE.load(Ordering::Acquire) == 1 && start.elapsed() < std::time::Duration::from_secs(10) {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn write_report(what: &str) {
    let Some(dir) = CRASH_DIR.get() else { return };
    let thread = std::thread::current()
        .name()
        .unwrap_or("unnamed")
        .to_string();
    let mut r = String::new();
    r.push_str(&format!("Weft {} crash report, {}\n\n", env!("CARGO_PKG_VERSION"), crate::log::now_stamp()));
    r.push_str(&format!("What:   {what}\nThread: {thread}\n"));
    match current_mod() {
        Some(m) => r.push_str(&format!("Mod:    {m} (its code was running when this happened)\n")),
        None => r.push_str("Mod:    none (engine code)\n"),
    }
    if let Some(c) = crate::content::try_content() {
        let mods: Vec<String> = c
            .mods
            .iter()
            .map(|m| format!("{} {}", m.id, m.version))
            .collect();
        r.push_str(&format!("Mods:   {}\n", mods.join(", ")));
    }
    r.push_str(&format!(
        "System: {} {}, {} threads\n",
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::thread::available_parallelism().map_or(0, |n| n.get())
    ));
    compile_crumbs(&mut r, what, dir);
    let mut tail = String::from("\nLast log lines:\n");
    for line in crate::log::recent() {
        tail.push_str(&line);
        tail.push('\n');
    }
    // chiacraft: written first without the backtrace, then again with it: capturing one in a
    // signal handler faulted again on macOS and the process died with no report (the crash
    // breadcrumb's proof run, 11-29); the lines above and the last log lines are what matter.
    let _ = std::fs::create_dir_all(dir);
    let path = dir.join(format!("crash-{}.txt", crate::log::now_stamp()));
    let _ = std::fs::write(&path, format!("{r}\nBacktrace: (not captured yet)\n{tail}"));
    r.push_str(&format!("\nBacktrace:\n{}\n", std::backtrace::Backtrace::force_capture()));
    r.push_str(&tail);
    if std::fs::write(&path, r).is_ok() {
        log::error!("{what}; crash report saved to {}", path.display());
    }
    crate::log::flush();
}

/// chiacraft: the pipelines being compiled when it happened (`weft_render::crumb`): this thread's
/// (`Compiling:`) and the others'. A native fault on a thread compiling one of a tagged set (a
/// driver's compiler: NVIDIA's `nvgpucomp64.dll` on an RTX 3070, 11-29) also leaves
/// `compile-crash.txt` in the run dir with that set, so the next start leaves out only it
/// (`Running::compile_crash`); a fault on a thread compiling nothing, the sets the others compiled.
fn compile_crumbs(r: &mut String, what: &str, dir: &std::path::Path) {
    let here = weft_render::crumb::here();
    let others = weft_render::crumb::others();
    match &here {
        Some(c) => r.push_str(&format!("Compiling: {c}\n")),
        None => r.push_str("Compiling: nothing on this thread\n"),
    }
    for c in &others {
        r.push_str(&format!("Also compiling (another thread): {c}\n"));
    }
    if what.starts_with("panic") {
        return;
    }
    let tags: Vec<&weft_render::crumb::WarmTag> = match here.as_ref().and_then(|c| c.tag.as_ref()) {
        Some(t) => vec![t],
        None => others.iter().filter_map(|c| c.tag.as_ref()).collect(),
    };
    if tags.is_empty() {
        return;
    }
    let mut text = String::new();
    for t in tags {
        let line = format!("{}\t{}\n", t.set, t.shaders);
        if !text.contains(&line) {
            text.push_str(&line);
        }
    }
    if let Some(run_dir) = dir.parent() {
        let _ = std::fs::write(run_dir.join(COMPILE_CRASH), text);
    }
}

/// chiacraft: in the run dir after a crash while a tagged set compiled (`compile_crumbs`): one
/// line per set, `set<TAB>shaders` (`weft_render::crumb::WarmTag`).
pub const COMPILE_CRASH: &str = "compile-crash.txt";

#[cfg(windows)]
mod native {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};

    pub(super) static VULKAN_STARTING: AtomicBool = AtomicBool::new(false);

    pub(super) fn fault_marker() -> Option<PathBuf> {
        Some(
            super::CRASH_DIR
                .get()?
                .parent()?
                .join("vulkan-startup-fault"),
        )
    }

    #[repr(C)]
    struct ExceptionPointers {
        record: *const u32,
        context: *const core::ffi::c_void,
    }

    unsafe extern "system" {
        fn SetUnhandledExceptionFilter(f: Option<unsafe extern "system" fn(*const ExceptionPointers) -> i32>) -> *const core::ffi::c_void;
        fn GetModuleHandleExW(flags: u32, name: *const u16, module: *mut *mut core::ffi::c_void) -> i32;
        fn GetModuleFileNameW(module: *mut core::ffi::c_void, name: *mut u16, size: u32) -> u32;
        fn GetCurrentThreadStackLimits(low: *mut usize, high: *mut usize);
    }

    /// chiacraft: where the fault was, for a report whose backtrace starts in the dispatcher (a
    /// driver fault on the main thread showed only `_chkstk`, 11-26): the faulting address and its
    /// module, the address it touched, and the stack pointer against this thread's stack.
    fn where_(info: &ExceptionPointers) -> String {
        let mut out = String::new();
        unsafe {
            if let Some(rec) = (info.record as *const u8).as_ref() {
                let rec = rec as *const u8;
                let addr = *(rec.add(16) as *const usize);
                let params = *(rec.add(24) as *const u32);
                let mut module: *mut core::ffi::c_void = core::ptr::null_mut();
                // FROM_ADDRESS | UNCHANGED_REFCOUNT
                let mut name = String::from("?");
                if GetModuleHandleExW(0x4 | 0x2, addr as *const u16, &mut module) != 0 {
                    let mut buf = [0u16; 260];
                    let n = GetModuleFileNameW(module, buf.as_mut_ptr(), 260) as usize;
                    name = String::from_utf16_lossy(&buf[..n.min(260)]);
                }
                out.push_str(&format!("; at {addr:#x} in {name} (+{:#x})", addr.wrapping_sub(module as usize)));
                if params >= 2 {
                    let kind = *(rec.add(32) as *const usize);
                    let target = *(rec.add(40) as *const usize);
                    out.push_str(&format!(
                        ", {} {target:#x}",
                        ["reading", "writing", "?", "?", "?", "?", "?", "?", "executing"][kind.min(8)]
                    ));
                }
            }
            if let Some(ctx) = (info.context as *const u8).as_ref() {
                let rsp = *((ctx as *const u8).add(0x98) as *const usize);
                let (mut low, mut high) = (0usize, 0usize);
                GetCurrentThreadStackLimits(&mut low, &mut high);
                out.push_str(&format!("; rsp {rsp:#x}, stack {low:#x}..{high:#x} ({} KB used)", high.saturating_sub(rsp) / 1024));
            }
        }
        out
    }

    pub fn install() {
        unsafe { SetUnhandledExceptionFilter(Some(filter)) };
    }

    unsafe extern "system" fn filter(info: *const ExceptionPointers) -> i32 {
        super::native_report(|| {
            let code = unsafe {
                info.as_ref()
                    .and_then(|i| i.record.as_ref())
                    .copied()
                    .unwrap_or(0)
            };
            let name = match code {
                0xC000_0005 => "access violation",
                0xC000_001D => "illegal instruction",
                0xC000_0094 => "integer division by zero",
                0xC000_00FD => "stack overflow",
                _ => "native exception",
            };
            if code == 0xC000_0005
                && VULKAN_STARTING.load(Ordering::Relaxed)
                && let Some(path) = fault_marker()
            {
                let _ = std::fs::write(path, b"Vulkan access violation before the first frame\n");
            }
            let at = unsafe { info.as_ref() }.map_or(String::new(), where_);
            format!("{name} (code {code:#010x}){at}")
        });
        // Let Windows end the process as it would have.
        0
    }
}

/// Linux has no exception filter: these arrive as signals instead. The report is written from
/// the handler, then the default action is put back and the signal raised again, so the process
/// still dies with the same signal it would have.
///
/// Writing the report is not async-signal-safe (it allocates, takes the log lock and reads the
/// backtrace), so this is best effort like the Windows filter: a fault taken while one of those
/// locks is held reports as much as it can and then re-raises.
/// chiacraft: macOS too (a fault on a Mac wrote no report at all; the proof runs of the crash
/// breadcrumb need one there).
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod native {

    pub fn install() {
        // SAFETY: `sa_sigaction` holds a valid handler with the signature `SA_SIGINFO` asks for,
        // and the struct is zeroed before its fields are set.
        unsafe {
            for sig in [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGFPE] {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = handler as *const () as usize;
                // chiacraft: not reset on the first delivery (`SA_RESETHAND`): a fault on another
                // thread while the report is written comes here too and waits for it
                // (`native_report`); the handler puts the default action back itself to re-raise.
                action.sa_flags = libc::SA_SIGINFO;
                libc::sigemptyset(&mut action.sa_mask);
                libc::sigaction(sig, &action, std::ptr::null_mut());
            }
        }
    }

    extern "C" fn handler(sig: libc::c_int, _info: *mut libc::siginfo_t, _ctx: *mut libc::c_void) {
        super::native_report(|| {
            let name = match sig {
                libc::SIGSEGV => "segmentation fault",
                libc::SIGBUS => "bus error",
                libc::SIGILL => "illegal instruction",
                libc::SIGFPE => "arithmetic exception",
                _ => "native signal",
            };
            format!("{name} (signal {sig})")
        });
        // SAFETY: restoring the default action and re-raising is the documented way to die from a
        // handler; async-signal-safe.
        unsafe {
            libc::signal(sig, libc::SIG_DFL);
            libc::raise(sig);
        }
    }
}

// ---------------------------------------------------------------- slow frames, step by step

thread_local! {
    static SPANS: std::cell::RefCell<Vec<(&'static str, f32)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A frame record's step a frame times until it is dropped (`span`); only on the frame thread.
pub struct Span(&'static str, Instant);

thread_local! {
    /// The parts of this thread's per-frame work (`part`): (name, ms summed, most in one frame,
    /// this frame's so far), logged once a second as `update split` (`--log frame=debug`).
    static PARTS: std::cell::RefCell<Vec<(&'static str, f64, f32, f32)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Times a part of the frame's update until dropped, summed over a second (`log_parts`). Costs an
/// `Instant::now` pair; nothing else until the frame channel is on.
pub struct Part(&'static str, Instant);

pub fn part(name: &'static str) -> Part {
    Part(name, Instant::now())
}

impl Drop for Part {
    fn drop(&mut self) {
        let ms = self.1.elapsed().as_secs_f32() * 1000.0;
        PARTS.with(|p| {
            let mut p = p.borrow_mut();
            match p.iter_mut().find(|e| e.0 == self.0) {
                Some(e) => e.3 += ms,
                None => p.push((self.0, 0.0, 0.0, ms)),
            }
        });
    }
}

thread_local! {
    /// chiacraft (lod-ab): the last ended frame's parts (`end_parts`), for `slow frame`.
    static LAST_PARTS: std::cell::RefCell<Vec<(&'static str, f32)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// chiacraft (lod-ab): the last ended frame's parts over `min` ms, slowest first (`slow frame`).
fn frame_parts(min: f32) -> Vec<(&'static str, f32)> {
    let mut v: Vec<_> = LAST_PARTS.with(|p| p.borrow().iter().filter(|e| e.1 > min).copied().collect());
    v.sort_by(|a, b| b.1.total_cmp(&a.1));
    v
}

/// Correlate CPU spikes with FLIGHT1 even when debug logging is off. These
/// scopes can nest. Use the previous update, just like the elapsed frame.
pub(crate) fn trace_update(id: u64, frame_s: f64, update_ms: f32) {
    if frame_s < 1.0 / 60.0 && update_ms < 6.0 {
        return;
    }
    let parts = frame_parts(0.25);
    log::info!(target: "frame", "UPDATE1 {id} {parts:.3?}");
}

/// Ends a frame for `part`: each part's time this frame goes into its sum and maximum.
pub fn end_parts() {
    PARTS.with(|p| {
        LAST_PARTS.with(|l| {
            let mut last = l.borrow_mut();
            last.clear();
            last.extend(p.borrow().iter().map(|e| (e.0, e.3)));
        });
        for e in p.borrow_mut().iter_mut() {
            (e.1, e.2, e.3) = (e.1 + e.3 as f64, e.2.max(e.3), 0.0);
        }
    });
}

/// The parts' average and maximum per frame over `frames` frames, slowest first, and starts again.
/// chiacraft (lod-flight, 12-07): this frame's times so far (`end_parts` has not taken them yet)
/// stay: taken with the rest, the frame that ran when this report came (after a long frame, the
/// slow one) logged no parts in its `slow frame` line.
fn log_parts(frames: f64) {
    let parts: Vec<_> = PARTS.with(|p| {
        let mut p = p.borrow_mut();
        let out = p
            .iter()
            .filter(|e| e.1 > 0.0)
            .map(|e| (e.0, e.1 / frames.max(1.0), e.2))
            .collect();
        p.retain(|e| e.3 > 0.0);
        for e in p.iter_mut() {
            (e.1, e.2) = (0.0, 0.0);
        }
        out
    });
    if parts.is_empty() {
        return;
    }
    let mut parts = parts;
    parts.sort_by(|a, b| b.1.total_cmp(&a.1));
    let line: Vec<String> = parts
        .iter()
        .map(|(k, avg, max)| format!("{k} {avg:.2} (max {max:.1})"))
        .collect();
    log::debug!(target: "frame", "update split ms a frame: {}", line.join(", "));
}

/// A named GPU timestamp (`Cmd::Probe`) where `core:gpu_probes` is on: the GPU time since the
/// mark or probe before it is `name`'s in a bench line.
pub fn probe(list: &mut weft_render::CommandList, name: &'static str) {
    if crate::settings::gpu_probes() {
        list.push(weft_render::Cmd::Probe(name));
    }
}

/// Times a step of recording the frame: a frame whose record took long logs its steps
/// (`slow_record`). Nested ones ("render/world") are listed too, before the step they are in.
pub fn span(name: &'static str) -> Span {
    Span(name, Instant::now())
}

impl Drop for Span {
    fn drop(&mut self) {
        let ms = self.1.elapsed().as_secs_f32() * 1000.0;
        SPANS.with(|s| s.borrow_mut().push((self.0, ms)));
    }
}

/// Recording frames over this many ms log their steps (`span`).
const SLOW_RECORD_MS: f32 = 20.0;

/// chiacraft (lod-ab): ends a frame's main-thread steps before its record: with
/// `--log frame=debug`, a "ui" part over `SLOW_RECORD_MS` logs its timed steps ("main/...", and
/// any span the client's update left), slowest first; the record's own spans start after.
pub fn slow_main(ui_ms: f32) {
    if ui_ms < SLOW_RECORD_MS {
        SPANS.with(|s| s.borrow_mut().clear());
        return;
    }
    let mut spans = SPANS.with(|s| std::mem::take(&mut *s.borrow_mut()));
    spans.sort_by(|a, b| b.1.total_cmp(&a.1));
    let steps: Vec<String> = spans
        .iter()
        .filter(|s| s.1 >= 0.05)
        .map(|(name, ms)| format!("{name} {ms:.2}"))
        .collect();
    log::debug!(target: "frame", "slow main {ui_ms:.1} ms: {}", steps.join(", "));
}

/// chiacraft (recspans, 12-07): with `--log frame=debug`, once a second the mean per frame of record and
/// of each timed step in it (`span`; nested ones count inside their parent too), so where the frame thread's
/// record goes shows on every frame, not only the slow ones.
fn record_means(record_ms: f32, spans: &[(&'static str, f32)]) {
    thread_local! {
        static MEANS: std::cell::RefCell<(Option<Instant>, u32, f32, Vec<(&'static str, f32)>)> =
            const { std::cell::RefCell::new((None, 0, 0.0, Vec::new())) };
    }
    if !log::log_enabled!(target: "frame", log::Level::Debug) {
        return;
    }
    MEANS.with(|m| {
        let mut m = m.borrow_mut();
        let start = *m.0.get_or_insert_with(Instant::now);
        m.1 += 1;
        m.2 += record_ms;
        for &(name, ms) in spans {
            match m.3.iter_mut().find(|e| e.0 == name) {
                Some(e) => e.1 += ms,
                None => m.3.push((name, ms)),
            }
        }
        if start.elapsed().as_secs_f32() >= 1.0 {
            let n = m.1.max(1) as f32;
            let mut steps = std::mem::take(&mut m.3);
            steps.sort_by(|a, b| b.1.total_cmp(&a.1));
            let parts: Vec<String> = steps
                .iter()
                .filter(|s| s.1 / n >= 0.01)
                .map(|(name, ms)| format!("{name} {:.3}", ms / n))
                .collect();
            log::debug!(target: "frame", "record per frame {:.3} ms over {} frames: {}", m.2 / n, m.1, parts.join(", "));
            *m = (Some(Instant::now()), 0, 0.0, Vec::new());
        }
    });
}

/// Ends a frame's record: with `--log frame=debug`, one that took `record_ms` over
/// `SLOW_RECORD_MS` logs its timed steps, slowest first. The hitches standing still in Ronald's
/// window (11-04: 25-77 ms frames about once a second, nothing loading) were all in "record".
/// With frame tracing, also report sub-budget stalls against the submitted frame ID.
pub fn slow_record(record_ms: f32, frame_id: u64) {
    let trace = record_ms >= 8.0 && crate::app::api::launch_options().contains_key("frame-trace");
    let spans = SPANS.with(|s| {
        let mut spans = s.borrow_mut();
        record_means(record_ms, &spans);
        if trace || record_ms >= SLOW_RECORD_MS {
            Some(std::mem::take(&mut *spans))
        } else {
            spans.clear();
            None
        }
    });
    let Some(mut spans) = spans else { return };
    spans.sort_by(|a, b| b.1.total_cmp(&a.1));
    let steps: Vec<String> = spans
        .iter()
        .filter(|s| s.1 >= 0.05)
        .map(|(name, ms)| format!("{name} {ms:.2}"))
        .collect();
    if trace {
        log::info!(target: "frame", "RECORD1 {frame_id} {record_ms:.3} {}", steps.join(", "));
    }
    if record_ms >= SLOW_RECORD_MS {
        log::debug!(target: "frame", "slow record {record_ms:.1} ms: {}", steps.join(", "));
    }
}
