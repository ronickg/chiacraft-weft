//! chiacraft (shader-compile, 11-29): pipeline compiles kept within the machine's memory.
//!
//! NVIDIA's driver compiles a pipeline with every function inlined, and our shader pack's world
//! fragments came to ~10 M SPIR-V words each that way. On a 16 GB laptop (RTX 3060) the plain world
//! set compiling behind on 6-7 threads committed 60 GB: Windows ran out of virtual memory, the
//! surface was lost, and the driver's compiler aborted ("LLVM ERROR: out of memory"); a friend's
//! RTX 3070 died the same way. Here every compile asks the gate first: it starts only while what
//! the process has committed, with what the compiles in flight are expected to take and its own
//! guess, fits under a ceiling: the commit when nothing was compiling plus half of the memory the
//! machine has free (the smaller of free physical memory and the system's commit left). One
//! compile is always let through, so a warm never stops; a held one waits for another to finish.
//! Where the process's memory can't be read (macOS) nothing is held.
//!
//! A compile is also let through while all those in flight, at their whole guesses, and its own
//! fit in half of the memory free now (the ceiling does not follow the process's other growth).
//! An urgent compile (the engine's own shaders, which a world's opening waits for) is let through
//! beside the others while the urgent ones in flight with it fit in a quarter of the memory free
//! now (`URGENT_SHARE`): on a Pixel 10 (12-03) the engine's world set, found in the pipeline cache
//! (ms each), waited 412 s with the join behind the shader pack's one 10-minute compile. A pack's
//! compiles behind are never urgent: by size alone, four of them went in first and held the
//! join again.
//!
//! On a machine with under 4 GB (`small_memory`) none of that: one compile at a time, and one urgent
//! one beside it. The process's commit there counts what it has swapped out too.

use std::sync::{Condvar, Mutex};
use std::time::Duration;

/// What a compile is guessed to commit per expression of its entry point fully inlined
/// (`inlined_size`). From the laptop: ~60 GB over ~6.5 compiles of ~2.3 M expressions each
/// (the dev pack's world fragments), about 4 KB; refined from the 5090's runs in the notes.
pub(crate) const BYTES_PER_EXPRESSION: u64 = 4 * 1024;
/// And for any compile at all (a tiny shader still takes the compiler's own working set).
const BASE_BYTES: u64 = 32 << 20;

struct State {
    /// The guesses of the compiles in flight, and whether each went in as an urgent one.
    running: Vec<(u64, bool)>,
    /// Set when the first compile of a busy spell starts: the commit then (nothing compiling)
    /// and the ceiling from it.
    idle_commit: u64,
    ceiling: u64,
    /// Starts held at least once, and the highest commit seen, since the last `take_stats`.
    held: u32,
    peak: u64,
}

/// An urgent compile whose guess fits in this share of the memory free now, with the urgent ones
/// in flight, goes in at once (see the module).
const URGENT_SHARE: u64 = 4;

static STATE: Mutex<State> = Mutex::new(State { running: Vec::new(), idle_commit: 0, ceiling: 0, held: 0, peak: 0 });
static DONE: Condvar = Condvar::new();

/// A compile let through; dropping it says the compile is over.
pub(crate) struct Ticket(u64, bool);

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut s = STATE.lock().unwrap();
        if let Some(i) = s.running.iter().position(|&e| e == (self.0, self.1)) {
            s.running.swap_remove(i);
        }
        DONE.notify_all();
    }
}

/// Waits until a compile guessed to take `guess` bytes fits (see the module), then lets it
/// through. None if `stop` was set while it waited (a cancelled warm). `urgent`: something waits
/// on it (see the module).
pub(crate) fn enter(guess: u64, label: &str, stop: Option<&std::sync::atomic::AtomicBool>, urgent: bool) -> Option<Ticket> {
    let guess = guess + BASE_BYTES;
    let mut s = STATE.lock().unwrap();
    let mut said = false;
    // While held, a line every 30 s (held, not stuck: the warm's own per-pipeline lines start only
    // once a compile is let through).
    let held_since = std::time::Instant::now();
    let mut next_note = 30;
    loop {
        if stop.is_some_and(|f| f.load(std::sync::atomic::Ordering::Relaxed)) {
            return None;
        }
        let Some((commit, free)) = memory() else { break };
        if s.running.is_empty() {
            s.idle_commit = commit;
            s.ceiling = commit + budget().unwrap_or(free / 2);
            break;
        }
        s.peak = s.peak.max(commit);
        // The larger of what is committed now and what the compiles in flight were guessed to
        // reach: a compile commits as it goes, so early on the commit alone says too little.
        let expected = commit.max(s.idle_commit + s.running.iter().map(|r| r.0).sum::<u64>());
        if small_memory() {
            // A machine with under 4 GB: one compile at a time, and one urgent one beside it
            // (chiacraft, 12-04: on a 2.8 GB Infinix six of the pack's compiles went in within two
            // seconds by the free-memory rule below, and Android's low-memory killer ended the game).
            if urgent && !s.running.iter().any(|r| r.1) {
                s.running.push((guess, true));
                return Some(Ticket(guess, true));
            }
        } else {
            if expected + guess <= s.ceiling {
                break;
            }
            // Urgent: with the urgent ones in flight, within a share of what is free now.
            let urgent_running: u64 = s.running.iter().filter(|r| r.1).map(|r| r.0).sum();
            let share = budget().map_or(free, |b| b.min(free)) / URGENT_SHARE;
            if urgent && urgent_running + guess <= share {
                s.running.push((guess, true));
                return Some(Ticket(guess, true));
            }
            // Or by what is free now: every compile in flight counted at its whole guess (some of
            // it committed already, so counted twice: the safe side), within half of the memory
            // free. The ceiling above is fixed when the spell starts, and the world opening
            // meanwhile (a phone's 2.9 GB ceiling under a 3.2 GB process, 12-03) held every later
            // compile for good.
            if budget().is_none() && s.running.iter().map(|r| r.0).sum::<u64>() + guess <= free / 2 {
                break;
            }
        }
        if !said {
            said = true;
            s.held += 1;
            log::info!(
                "compile of {label} waits for memory: {:.1} GB committed or expected and its ~{:.1} GB over the {:.1} GB ceiling ({} compiling)",
                gb(expected),
                gb(guess),
                gb(s.ceiling),
                s.running.len()
            );
        }
        let waited = held_since.elapsed().as_secs();
        if waited >= next_note {
            next_note += 30;
            log::info!("compile held for memory: {label}, {waited} s ({} compiling)", s.running.len());
        }
        s = DONE.wait_timeout(s, Duration::from_millis(250)).unwrap().0;
    }
    s.running.push((guess, false));
    Some(Ticket(guess, false))
}

/// `WEFT_COMPILE_MEMORY_GB`: the compiles' budget over the idle commit in GB, in place of half
/// the free memory (to try a small machine's limit on a big one).
fn budget() -> Option<u64> {
    static BUDGET: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *BUDGET.get_or_init(|| {
        std::env::var("WEFT_COMPILE_MEMORY_GB")
            .ok()?
            .parse::<f64>()
            .ok()
            .map(|g| (g * (1u64 << 30) as f64) as u64)
    })
}

/// The starts held and the highest commit seen since the last call (for the warm's log line),
/// and the ceiling.
pub(crate) fn take_stats() -> (u32, u64, u64) {
    let mut s = STATE.lock().unwrap();
    let out = (s.held, s.peak, s.ceiling);
    s.held = 0;
    s.peak = 0;
    out
}

pub(crate) fn gb(bytes: u64) -> f64 {
    bytes as f64 / (1u64 << 30) as f64
}

/// The size of `entry` with every function it calls inlined, in naga expressions (each callee's
/// own, once per call): what a driver that inlines everything compiles.
pub(crate) fn inlined_size(module: &naga::Module, entry: &str) -> u64 {
    fn calls(block: &naga::Block, out: &mut Vec<naga::Handle<naga::Function>>) {
        for s in block.iter() {
            match s {
                naga::Statement::Call { function, .. } => out.push(*function),
                naga::Statement::Block(b) => calls(b, out),
                naga::Statement::If { accept, reject, .. } => {
                    calls(accept, out);
                    calls(reject, out);
                }
                naga::Statement::Loop { body, continuing, .. } => {
                    calls(body, out);
                    calls(continuing, out);
                }
                naga::Statement::Switch { cases, .. } => cases.iter().for_each(|c| calls(&c.body, out)),
                _ => {}
            }
        }
    }
    fn size(f: &naga::Function, module: &naga::Module, memo: &mut std::collections::HashMap<naga::Handle<naga::Function>, u64>) -> u64 {
        let mut out = Vec::new();
        calls(&f.body, &mut out);
        let mut n = f.expressions.len() as u64;
        for h in out {
            let one = match memo.get(&h) {
                Some(&v) => v,
                None => {
                    let v = size(&module.functions[h], module, memo);
                    memo.insert(h, v);
                    v
                }
            };
            n += one;
        }
        n
    }
    module
        .entry_points
        .iter()
        .find(|e| e.name == entry)
        .map_or(0, |e| size(&e.function, module, &mut Default::default()))
}

/// The guess for a compile of these entry points (`inlined_size` x `BYTES_PER_EXPRESSION`).
pub(crate) fn guess(module: &naga::Module, entries: &[&str]) -> u64 {
    entries.iter().map(|e| inlined_size(module, e)).sum::<u64>() * BYTES_PER_EXPRESSION
}

/// What the process has committed and what the machine has free, in bytes.
#[cfg(windows)]
fn memory() -> Option<(u64, u64)> {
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
    #[repr(C)]
    #[derive(Default)]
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
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
        fn K32GetProcessMemoryInfo(process: *mut core::ffi::c_void, counters: *mut Counters, cb: u32) -> i32;
        fn GlobalMemoryStatusEx(status: *mut Status) -> i32;
    }
    let mut c = Counters { cb: size_of::<Counters>() as u32, ..Default::default() };
    let mut s = Status { length: size_of::<Status>() as u32, ..Default::default() };
    // `pagefile` is the process's private commit; `avail_page` the system's commit limit left
    // (what ran out on the laptop), `avail_phys` its free RAM.
    unsafe {
        (K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) != 0 && GlobalMemoryStatusEx(&mut s) != 0)
            .then(|| (c.pagefile as u64, s.avail_phys.min(s.avail_page)))
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn memory() -> Option<(u64, u64)> {
    let kb = |path: &str, key: &str| -> Option<u64> {
        std::fs::read_to_string(path)
            .ok()?
            .lines()
            .find_map(|l| l.strip_prefix(key))?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()
            .map(|v| v * 1024)
    };
    // chiacraft (12-04): what is swapped out counts too: on a 2.8 GB phone the game held 1.2 GB
    // resident and ~0.45 GB swapped when Android's low-memory killer ended it mid-compile.
    let swapped = kb("/proc/self/status", "VmSwap:").unwrap_or(0);
    Some((kb("/proc/self/status", "VmRSS:")? + swapped, kb("/proc/meminfo", "MemAvailable:")?))
}

/// chiacraft: a machine with under 4 GB of memory (Linux and Android: `MemTotal`).
#[cfg(any(target_os = "linux", target_os = "android"))]
fn small_memory() -> bool {
    static SMALL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SMALL.get_or_init(|| {
        std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|t| t.lines().find_map(|l| l.strip_prefix("MemTotal:")).and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok()))
            .is_some_and(|kb| kb < 4 << 20)
    })
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn small_memory() -> bool {
    false
}

#[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
fn memory() -> Option<(u64, u64)> {
    None
}
