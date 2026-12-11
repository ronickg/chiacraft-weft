//! chiacraft (rf2, 12-11, `core:churn_probe`, a diagnostic, off; read at start): who allocates and
//! frees in play. RF6 pooled the far land's index regions (none freed past the ring's room), yet
//! mimalloc purged 21.6 GB in 116 s of 20x flight (about 190 MB/s), and the stalls after its purges
//! stayed: the rest of the churn is someone else's. Every 10 s a line of the bytes freed and
//! allocated by thread name (threads of one name share a counter), each with the sizes most freed,
//! and a line for each sampled free of `BIG` or more with where it came from (our frames only).
//!
//! v2 (12-11, `core:alloc_reuse`'s proof): frees of every size sampled by bytes, so a site that
//! frees millions of 100 B pieces shows as well as one freeing 70 MB at once: each thread counts
//! the bytes it frees, and the free that carries its count past `STRIDE` is sampled with its
//! backtrace (at most `SITES_PER_SEC` a second in all). Every 10 s the samples grouped by our
//! frames and the size of the free, the most first, each with the bytes it stands for (`STRIDE` a
//! sample, so a share of what was freed, not an exact count): `churn site:` lines.
//!
//! The allocator (`diag::CountingAlloc`) calls `alloced` and `freed`; off, they are one relaxed load.
//! On, a thread's first call looks up its name without our allocator (the OS's thread description)
//! and finds its counter; each call is then two relaxed adds. A sampled big free captures a backtrace
//! (at most `BIG_PER_SEC` a second), guarded so the capture's own allocations are not counted.

use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant};

static ON: AtomicBool = AtomicBool::new(false);

/// Counters, one per thread name; past the last, "other".
const SLOTS: usize = 192;
/// Size buckets: bucket `b` holds sizes in `[2^(b-1), 2^b)` (bucket 0: size 0).
const BUCKETS: usize = 48;
pub(crate) const NAME: usize = 40;
/// A free this big or bigger may be sampled with its backtrace.
const BIG: usize = 4 << 20;
const BIG_PER_SEC: u64 = 10;
/// A thread's frees sampled once each this many bytes ...
const STRIDE: u64 = 128 << 20;
/// ... at most this many a second in all.
const SITES_PER_SEC: u64 = 25;
/// `churn site:` lines every `EVERY`.
const SITE_LINES: usize = 16;
const EVERY: Duration = Duration::from_secs(10);

struct Slot {
    /// 0 free, 1 being named, 2 named.
    state: AtomicU8,
    name: [AtomicU8; NAME],
    len: AtomicU8,
    alloc_bytes: AtomicU64,
    allocs: AtomicU64,
    free_bytes: [AtomicU64; BUCKETS],
    frees: [AtomicU64; BUCKETS],
}

#[allow(clippy::declare_interior_mutable_const)] // the template of a static array's slots
const SLOT: Slot = Slot {
    state: AtomicU8::new(0),
    name: [const { AtomicU8::new(0) }; NAME],
    len: AtomicU8::new(0),
    alloc_bytes: AtomicU64::new(0),
    allocs: AtomicU64::new(0),
    free_bytes: [const { AtomicU64::new(0) }; BUCKETS],
    frees: [const { AtomicU64::new(0) }; BUCKETS],
};

static TABLE: [Slot; SLOTS] = [SLOT; SLOTS];

thread_local! {
    // Const initializers and no destructors: safe to touch from inside the allocator, also while the
    // thread is torn down.
    static MINE: Cell<u16> = const { Cell::new(u16::MAX) };
    static INSIDE: Cell<bool> = const { Cell::new(false) };
    /// Bytes this thread freed since its last site sample.
    static FREED_HERE: Cell<u64> = const { Cell::new(0) };
    /// Calls since an unnamed thread last looked its name up again.
    static UNNAMED_CALLS: Cell<u32> = const { Cell::new(0) };
}

/// An unnamed thread looks its name up again this often (RF9: the far pools' threads stayed
/// "(unnamed)": their first allocation came before std named them, and the slot was kept).
const RENAME_EVERY: u32 = 4096;

/// The calling thread's name, read without our allocator: (bytes, length). Also `diag`'s shard names.
pub(crate) fn thread_name() -> ([u8; NAME], usize) {
    let mut out = [0u8; NAME];
    #[cfg(windows)]
    {
        unsafe extern "system" {
            fn GetCurrentThread() -> isize;
            fn GetThreadDescription(thread: isize, description: *mut *mut u16) -> i32;
            fn LocalFree(mem: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
        }
        let mut p: *mut u16 = std::ptr::null_mut();
        // SAFETY: the OS allocates the text (its own heap, not ours) and we give it back with LocalFree.
        let ok = unsafe { GetThreadDescription(GetCurrentThread(), &mut p) } >= 0;
        let mut n = 0;
        if ok && !p.is_null() {
            while n < NAME {
                // SAFETY: a NUL-terminated wide string from the OS; read up to its NUL.
                let c = unsafe { *p.add(n) };
                if c == 0 {
                    break;
                }
                out[n] = if c < 128 { c as u8 } else { b'?' };
                n += 1;
            }
        }
        if !p.is_null() {
            // SAFETY: as above.
            unsafe { LocalFree(p.cast()) };
        }
        (out, n)
    }
    #[cfg(all(unix, not(target_os = "android")))]
    {
        let mut buf = [0 as libc::c_char; NAME];
        // SAFETY: a buffer of NAME bytes, NUL-terminated by the call.
        let ok = unsafe { libc::pthread_getname_np(libc::pthread_self(), buf.as_mut_ptr(), NAME) } == 0;
        let mut n = 0;
        if ok {
            while n < NAME - 1 && buf[n] != 0 {
                out[n] = buf[n] as u8;
                n += 1;
            }
        }
        (out, n)
    }
    #[cfg(not(any(windows, all(unix, not(target_os = "android")))))]
    {
        (out, 0)
    }
}

/// The calling thread's counter: the slot of its name, claimed on its first call.
fn slot() -> usize {
    MINE.try_with(|m| {
        let i = m.get();
        if i != u16::MAX {
            if TABLE[i as usize].len.load(Ordering::Relaxed) != 0 || i as usize == SLOTS - 1 {
                return i as usize;
            }
            let calls = UNNAMED_CALLS.try_with(|c| {
                let n = c.get().wrapping_add(1);
                c.set(n);
                n
            });
            if calls.is_ok_and(|n| n % RENAME_EVERY != 0) {
                return i as usize;
            }
            let (name, n) = thread_name();
            if n == 0 {
                return i as usize;
            }
            let i = find_or_claim(&name[..n]);
            m.set(i as u16);
            return i;
        }
        let (name, n) = thread_name();
        let i = find_or_claim(&name[..n]);
        m.set(i as u16);
        i
    })
    .unwrap_or(SLOTS - 1)
}

fn find_or_claim(name: &[u8]) -> usize {
    let same = |s: &Slot| {
        s.len.load(Ordering::Acquire) as usize == name.len()
            && s.name.iter().zip(name).all(|(a, &b)| a.load(Ordering::Relaxed) == b)
    };
    for (i, s) in TABLE.iter().enumerate().take(SLOTS - 1) {
        match s.state.load(Ordering::Acquire) {
            2 if same(s) => return i,
            0 if s.state.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_ok() => {
                for (a, &b) in s.name.iter().zip(name) {
                    a.store(b, Ordering::Relaxed);
                }
                s.len.store(name.len() as u8, Ordering::Release);
                s.state.store(2, Ordering::Release);
                return i;
            }
            1 => {
                // Another thread is naming it: wait the few instructions it takes.
                while s.state.load(Ordering::Acquire) == 1 {
                    std::hint::spin_loop();
                }
                if same(s) {
                    return i;
                }
            }
            _ => {}
        }
    }
    SLOTS - 1
}

fn bucket(size: usize) -> usize {
    ((usize::BITS - size.leading_zeros()) as usize).min(BUCKETS - 1)
}

#[inline]
pub fn alloced(size: usize) {
    if !ON.load(Ordering::Relaxed) {
        return;
    }
    if INSIDE.try_with(|f| f.get()).unwrap_or(true) {
        return;
    }
    let s = &TABLE[slot()];
    s.alloc_bytes.fetch_add(size as u64, Ordering::Relaxed);
    s.allocs.fetch_add(1, Ordering::Relaxed);
}

#[inline]
pub fn freed(size: usize) {
    if !ON.load(Ordering::Relaxed) {
        return;
    }
    if INSIDE.try_with(|f| f.get()).unwrap_or(true) {
        return;
    }
    let i = slot();
    let s = &TABLE[i];
    let b = bucket(size);
    s.free_bytes[b].fetch_add(size as u64, Ordering::Relaxed);
    s.frees[b].fetch_add(1, Ordering::Relaxed);
    if size >= BIG {
        big(size, i);
    }
    let crossed = FREED_HERE
        .try_with(|c| {
            let n = c.get() + size as u64;
            c.set(n % STRIDE);
            n >= STRIDE
        })
        .unwrap_or(false);
    if crossed {
        site(size, i);
    }
}

struct Sample {
    size: usize,
    slot: usize,
    trace: std::backtrace::Backtrace,
}

static SAMPLES: Mutex<Vec<Sample>> = Mutex::new(Vec::new());
/// Byte-weighted samples (`site`), and the last one's time and how many the rate dropped.
static SITES: Mutex<Vec<Sample>> = Mutex::new(Vec::new());
static SITE_LAST_MS: AtomicU64 = AtomicU64::new(0);
static SITE_DROPPED: AtomicU64 = AtomicU64::new(0);
static BIG_LAST_MS: AtomicU64 = AtomicU64::new(0);
static BIG_SEEN: AtomicU64 = AtomicU64::new(0);
static BIG_BYTES: AtomicU64 = AtomicU64::new(0);

fn start_time() -> Instant {
    static T: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *T.get_or_init(Instant::now)
}

fn big(size: usize, slot: usize) {
    BIG_SEEN.fetch_add(1, Ordering::Relaxed);
    BIG_BYTES.fetch_add(size as u64, Ordering::Relaxed);
    let now = start_time().elapsed().as_millis() as u64;
    let last = BIG_LAST_MS.load(Ordering::Relaxed);
    if now < last + 1000 / BIG_PER_SEC
        || BIG_LAST_MS
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    let _ = INSIDE.try_with(|f| {
        f.set(true);
        let trace = std::backtrace::Backtrace::force_capture();
        if let Ok(mut v) = SAMPLES.try_lock()
            && v.len() < 64
        {
            v.push(Sample { size, slot, trace });
        }
        f.set(false);
    });
}

fn site(size: usize, slot: usize) {
    let now = start_time().elapsed().as_millis() as u64;
    let last = SITE_LAST_MS.load(Ordering::Relaxed);
    if now < last + 1000 / SITES_PER_SEC
        || SITE_LAST_MS
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        SITE_DROPPED.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let _ = INSIDE.try_with(|f| {
        f.set(true);
        let trace = std::backtrace::Backtrace::force_capture();
        if let Ok(mut v) = SITES.try_lock()
            && v.len() < 512
        {
            v.push(Sample { size, slot, trace });
        }
        f.set(false);
    });
}

fn name_of(i: usize) -> String {
    if i == SLOTS - 1 {
        return "other".into();
    }
    let s = &TABLE[i];
    let n = s.len.load(Ordering::Acquire) as usize;
    let bytes: Vec<u8> = s.name[..n].iter().map(|a| a.load(Ordering::Relaxed)).collect();
    let name = String::from_utf8_lossy(&bytes).into_owned();
    if name.is_empty() { "(unnamed)".into() } else { name }
}

fn size_text(b: usize) -> String {
    let lo = if b == 0 { 0 } else { 1usize << (b - 1) };
    match lo {
        0..1024 => format!("{lo} B+"),
        1024..1048576 => format!("{} KB+", lo >> 10),
        _ => format!("{} MB+", lo >> 20),
    }
}

/// Our frames of a backtrace, innermost first, without the allocator's and std's (a few).
fn our_frames(trace: &std::backtrace::Backtrace) -> String {
    let text = trace.to_string();
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((_, sym)) = line.trim().split_once(": ") else { continue };
        let ours = ["weft_engine::", "weft::", "base::", "animals::", "portals::", "packages::", "weft_"]
            .iter()
            .any(|p| sym.starts_with(p) || sym.starts_with(&format!("<{p}")));
        if !ours || sym.contains("churn_probe") || sym.contains("CountingAlloc") || sym.contains("diag::") {
            continue;
        }
        // Drop the hash suffix.
        let sym = sym.rsplit_once("::h").filter(|(_, h)| h.len() == 16).map_or(sym, |(s, _)| s);
        if out.last() != Some(&sym) {
            out.push(sym);
        }
        if out.len() == 8 {
            break;
        }
    }
    // Only the allocator's own frame of ours (RF9: 4 MB frees with nothing above `__rust_dealloc`):
    // the frames above it whoever's they are, past the backtrace's and the allocator's, so the free's
    // owner (a library, a thread's end) shows.
    if out.iter().all(|f| f.contains("__rust_dealloc") || f.contains("__rust_realloc")) {
        let mut any = Vec::new();
        for line in text.lines() {
            let Some((_, sym)) = line.trim().split_once(": ") else { continue };
            let skip = ["std::backtrace", "backtrace::", "churn_probe", "CountingAlloc", "diag::", "__rust_", "alloc::alloc::", "mi_", "core::ptr::drop_in_place<alloc::vec"];
            if skip.iter().any(|k| sym.contains(k)) {
                continue;
            }
            let sym = sym.rsplit_once("::h").filter(|(_, h)| h.len() == 16).map_or(sym, |(s, _)| s);
            if any.last() != Some(&sym) {
                any.push(sym);
            }
            if any.len() == 8 {
                break;
            }
        }
        return format!("(not ours) {}", if any.is_empty() { "(no frames)".to_string() } else { any.join(" <- ") });
    }
    if out.is_empty() { "(no frames of ours)".into() } else { out.join(" <- ") }
}

/// The interval's byte-weighted samples grouped by our frames and size, the most first.
fn sites_lines(mb: &impl Fn(u64) -> f64) {
    let samples = std::mem::take(&mut *SITES.lock().unwrap_or_else(|e| e.into_inner()));
    let dropped = SITE_DROPPED.swap(0, Ordering::Relaxed);
    if samples.is_empty() {
        return;
    }
    // (frames, size bucket) -> (samples, threads seen).
    let mut groups: Vec<(String, usize, u64, Vec<String>)> = Vec::new();
    for s in &samples {
        let (frames, b, thread) = (our_frames(&s.trace), bucket(s.size), name_of(s.slot));
        let thread = thread.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ').to_string();
        match groups.iter_mut().find(|g| g.0 == frames && g.1 == b) {
            Some(g) => {
                g.2 += 1;
                if !g.3.contains(&thread) {
                    g.3.push(thread);
                }
            }
            None => groups.push((frames, b, 1, vec![thread])),
        }
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.2));
    let n = samples.len() as u64;
    log::info!(
        target: "load",
        "churn sites: last {} s {n} samples (one a {} MB a thread freed; {dropped} more past {}/s not taken), {} groups",
        EVERY.as_secs(),
        STRIDE >> 20,
        SITES_PER_SEC,
        groups.len()
    );
    for (frames, b, k, threads) in groups.iter().take(SITE_LINES) {
        log::info!(
            target: "load",
            "churn site: {k} of {n} (~{:.0} MB) frees of {} on {}: {}",
            mb(k * STRIDE),
            size_text(*b),
            threads.join(", "),
            frames
        );
    }
}

/// Starts counting and a thread that writes the lines every `EVERY`.
pub fn start() {
    start_time();
    ON.store(true, Ordering::Relaxed);
    let spawned = std::thread::Builder::new().name("churn probe".into()).spawn(|| {
        let mut before_free = vec![[0u64; BUCKETS]; SLOTS];
        let mut before_alloc = vec![0u64; SLOTS];
        let mut before_purged = crate::diag::mimalloc_stats().map_or(0, |s| s[4]);
        loop {
            std::thread::sleep(EVERY);
            let mb = |b: u64| b as f64 / (1u64 << 20) as f64;
            // Freed and allocated in this interval, summed by name.
            let mut rows: Vec<(String, u64, u64, u64, [u64; BUCKETS])> = Vec::new();
            for i in 0..SLOTS {
                let s = &TABLE[i];
                if i < SLOTS - 1 && s.state.load(Ordering::Acquire) != 2 {
                    continue;
                }
                let mut by = [0u64; BUCKETS];
                let mut freed = 0;
                let mut frees = 0;
                for b in 0..BUCKETS {
                    let v = s.free_bytes[b].load(Ordering::Relaxed);
                    by[b] = v - before_free[i][b];
                    before_free[i][b] = v;
                    freed += by[b];
                    frees += s.frees[b].load(Ordering::Relaxed);
                }
                let a = s.alloc_bytes.load(Ordering::Relaxed);
                let alloc = a - before_alloc[i];
                before_alloc[i] = a;
                if freed == 0 && alloc == 0 {
                    continue;
                }
                let name = name_of(i);
                match rows.iter_mut().find(|r| r.0 == name) {
                    Some(r) => {
                        r.1 += freed;
                        r.2 += alloc;
                        r.3 += frees;
                        for (x, y) in r.4.iter_mut().zip(by) {
                            *x += y;
                        }
                    }
                    None => rows.push((name, freed, alloc, frees, by)),
                }
            }
            rows.sort_by_key(|r| std::cmp::Reverse(r.1));
            let total_freed: u64 = rows.iter().map(|r| r.1).sum();
            let total_alloc: u64 = rows.iter().map(|r| r.2).sum();
            let purged = crate::diag::mimalloc_stats().map_or(0, |s| s[4]);
            let top: Vec<String> = rows
                .iter()
                .take(10)
                .map(|(name, freed, alloc, _, by)| {
                    let mut sizes: Vec<(usize, u64)> = by.iter().copied().enumerate().filter(|&(_, v)| v > 0).collect();
                    sizes.sort_by_key(|s| std::cmp::Reverse(s.1));
                    let sizes: Vec<String> = sizes.iter().take(3).map(|&(b, v)| format!("{} {:.0} MB", size_text(b), mb(v))).collect();
                    format!("{name} freed {:.0} MB, allocated {:.0} MB [{}]", mb(*freed), mb(*alloc), sizes.join(", "))
                })
                .collect();
            log::info!(
                target: "load",
                "churn: last {} s freed {:.0} MB, allocated {:.0} MB, mimalloc purged {:.0} MB; big frees (>= {} MB) {} ({:.0} MB); reuse {} (kept buffers shrunk back {}); by thread: {}",
                EVERY.as_secs(),
                mb(total_freed),
                mb(total_alloc),
                mb((purged - before_purged).max(0) as u64),
                BIG >> 20,
                BIG_SEEN.swap(0, Ordering::Relaxed),
                mb(BIG_BYTES.swap(0, Ordering::Relaxed)),
                if crate::reuse::on() { "on" } else { "off" },
                crate::reuse::take_shrunk(),
                top.join("; ")
            );
            before_purged = purged;
            let samples = std::mem::take(&mut *SAMPLES.lock().unwrap_or_else(|e| e.into_inner()));
            for s in samples.iter().take(12) {
                log::info!(
                    target: "load",
                    "churn big free: {:.1} MB on {}: {}",
                    s.size as f64 / (1u64 << 20) as f64,
                    name_of(s.slot),
                    our_frames(&s.trace)
                );
            }
            sites_lines(&mb);
        }
    });
    if let Err(e) = spawned {
        log::warn!("churn probe: no thread ({e})");
        ON.store(false, Ordering::Relaxed);
    }
}
