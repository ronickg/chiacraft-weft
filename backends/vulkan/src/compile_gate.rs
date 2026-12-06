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
//! chiacraft (first-compile, 12-04): compiles start in order (the engine's own world set first, then
//! the warm's slowest-first order), each fragment's guess carried by whichever pipeline starts it,
//! planned by the guesses against the spell's budget, with the machine's free memory as the hard
//! guard (`enter`).
//! chiacraft (android-shaders, 12-04): what is swapped out counts in the commit (Linux, Android), and
//! on a machine with under 4 GB (`small_memory`), where the floor holds the compiles to one at a
//! time, one of the engine's own world set may still start beside a running one of a pack's: a
//! pack's fragment takes minutes alone on a 2.8 GB phone (Infinix X6725, 97 s for the translucent
//! one), and a world's opening waits on the engine's set (`Lane::World`).

use std::sync::{Condvar, Mutex};
use std::time::Duration;

/// What a compile is guessed to commit per expression of its entry point fully inlined
/// (`inlined_size`). From the laptop: ~60 GB over ~6.5 compiles of ~2.3 M expressions each
/// (the dev pack's world fragments), about 4 KB; refined from the 5090's runs in the notes.
pub(crate) const BYTES_PER_EXPRESSION: u64 = 4 * 1024;
/// And for any compile at all (a tiny shader still takes the compiler's own working set).
const BASE_BYTES: u64 = 32 << 20;

struct State {
    /// The compiles in flight: their start number and guess.
    running: Vec<(u64, u64)>,
    /// chiacraft (first-compile, 12-04): the compiles held, by start number (the order they asked
    /// in, which is the warm's: slowest first) and guess. A later one starts only beside the room
    /// the ones ahead of it wait for, so the biggest compile, the one the whole set waits on, is
    /// never starved by smaller ones slipping past it (the 3060 laptop held fs_translucent from
    /// 27 s to 152 s of a first start while 40 smaller ones went by).
    waiting: Vec<(u64, u64)>,
    next: u64,
    /// The fragments (`enter`'s `key`) whose compile has started: the driver compiles a fragment
    /// once and a second pipeline with it waits for that or finds it cached, so it commits
    /// next to nothing; the first to start, whichever it is, carries the guess.
    started: Vec<u64>,
    /// Set when the first compile of a busy spell starts: the commit then (nothing compiling)
    /// and the ceiling from it.
    idle_commit: u64,
    ceiling: u64,
    /// The free memory under which nothing more starts (an eighth of what was free when the spell
    /// started, 1.5 GB at least).
    floor: u64,
    /// Starts held at least once, the highest commit seen and the guesses in flight then, since
    /// the last `take_stats`.
    held: u32,
    peak: u64,
    peak_guessed: u64,
}

static STATE: Mutex<State> = Mutex::new(State {
    running: Vec::new(),
    waiting: Vec::new(),
    next: 0,
    started: Vec::new(),
    idle_commit: 0,
    ceiling: 0,
    floor: 0,
    held: 0,
    peak: 0,
    peak_guessed: 0,
});
static DONE: Condvar = Condvar::new();

/// A compile let through; dropping it says the compile is over.
pub(crate) struct Ticket(u64);

impl Drop for Ticket {
    fn drop(&mut self) {
        let mut s = STATE.lock().unwrap();
        if let Some(i) = s.running.iter().position(|e| e.0 == self.0) {
            s.running.swap_remove(i);
        }
        DONE.notify_all();
    }
}

/// chiacraft (android-shaders, 12-04): the places in line, `LATER` apart: what a world opens on,
/// then the GPU terrain's computes (a world opens without them: first-compile-5), then the rest (a
/// pack's, the traced sets). With the computes in the world set's place, a 2.8 GB phone (one compile
/// at a time under the floor) compiled them first, ~980 s, and its world set waited behind them
/// (59.5 s of its own compiling, the world at 1102 s; Infinix X6725).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Lane {
    World = 0,
    Compute = 1,
    Rest = 2,
}

/// Waits until a compile guessed to take `guess` bytes fits (see the module), then lets it
/// through. `key` names its fragment (0: none to share): a fragment already started commits next
/// to nothing. Its `lane` (`Lane`) puts it before the lanes after it.
/// Compiles start in that order, then the order they asked in (the warm's: slowest first): a later
/// one only beside the room the ones ahead of it wait for (`State::waiting`). None if `stop` was
/// set while it waited (a cancelled warm).
pub(crate) fn enter(guess: u64, key: u64, lane: Lane, label: &str, stop: Option<&std::sync::atomic::AtomicBool>) -> Option<Ticket> {
    let mut s = STATE.lock().unwrap();
    let guess = BASE_BYTES + if key != 0 && s.started.contains(&key) { 0 } else { guess };
    // The place in line: by lane (`LATER` apart), then by asking.
    let me = s.next + lane as u64 * LATER;
    s.next += 1;
    let mut said = false;
    let mut said_world = false;
    // While held, a line every 30 s (held, not stuck: the warm's own per-pipeline lines start only
    // once a compile is let through).
    let held_since = std::time::Instant::now();
    let mut next_note = 30;
    let leave = |s: &mut State| {
        if let Some(i) = s.waiting.iter().position(|w| w.0 == me) {
            s.waiting.remove(i);
        }
    };
    loop {
        if stop.is_some_and(|f| f.load(std::sync::atomic::Ordering::Relaxed)) {
            leave(&mut s);
            DONE.notify_all();
            return None;
        }
        // chiacraft (android-shaders, 12-04): under 4 GB the GPU terrain's computes wait for a
        // world to be open (the terrain is made on the CPU until they are in), out of the line so
        // nothing waits behind them. On a Galaxy A22 (3.7 GB) they compiled beside the world set
        // and the join's own pipelines, the join's particles taking 24.7 s for it (12-04).
        if small_memory() && lane == Lane::Compute && !weft_render::crumb::world_open() {
            if !said_world {
                said_world = true;
                log::info!("compile of {label} waits for the world to open (under 4 GB)");
            }
            s = DONE.wait_timeout(s, Duration::from_millis(250)).unwrap().0;
            continue;
        }
        let Some((commit, free)) = memory() else { break };
        // The room the compiles ahead of this one wait for.
        let ahead: u64 = s.waiting.iter().filter(|w| w.0 < me).map(|w| w.1).sum();
        let head = !s.waiting.iter().any(|w| w.0 < me);
        if s.running.is_empty() {
            // One compile always goes: the first in line. The budget for the busy spell it
            // starts: half of what the machine has free now.
            if head {
                s.idle_commit = commit;
                s.ceiling = commit + budget().unwrap_or(free / 2);
                s.floor = (free / 8).max(FLOOR);
                break;
            }
        } else {
            if commit > s.peak {
                s.peak = commit;
                s.peak_guessed = s.running.iter().map(|r| r.1).sum();
            }
            // chiacraft (first-compile, 12-04): planned by the guesses alone (they were set from a
            // compile's own commit), against the budget the spell started with: the commit counted
            // the game's own loading too (a first start's 0.6 GB growing to 3.8 GB while its
            // compiles ran), which held the laptop to 3 or 4 at once. What the machine really has
            // left is the hard guard: nothing more starts while its free memory is under the floor.
            let in_flight: u64 = s.running.iter().map(|r| r.1).sum();
            if s.idle_commit + in_flight + ahead + guess <= s.ceiling && free >= s.floor {
                break;
            }
            // chiacraft (android-shaders, 12-04): under 4 GB, the head of the engine's own set
            // beside a pack's compile, never beside another of its own (see the module).
            if small_memory() && lane == Lane::World && head && !s.running.iter().any(|r| r.0 < LATER) {
                break;
            }
            if !said {
                said = true;
                s.held += 1;
                log::info!(
                    "compile of {label} waits for memory: {:.1} GB guessed in flight, {:.1} GB for the ones ahead, its ~{:.1} GB, a {:.1} GB budget; {:.1} GB free ({:.1} GB floor, {} compiling)",
                    gb(in_flight),
                    gb(ahead),
                    gb(guess),
                    gb(s.ceiling - s.idle_commit),
                    gb(free),
                    gb(s.floor),
                    s.running.len()
                );
            }
        }
        if !s.waiting.iter().any(|w| w.0 == me) {
            s.waiting.push((me, guess));
        }
        let waited = held_since.elapsed().as_secs();
        if waited >= next_note {
            next_note += 30;
            log::info!("compile held for memory: {label}, {waited} s ({} compiling)", s.running.len());
        }
        s = DONE.wait_timeout(s, Duration::from_millis(250)).unwrap().0;
    }
    leave(&mut s);
    if key != 0 && !s.started.contains(&key) {
        s.started.push(key);
    }
    s.running.push((me, guess));
    // The next in line may fit beside this one.
    DONE.notify_all();
    Some(Ticket(me))
}

/// The gap between two lanes' places in line (`Lane`).
const LATER: u64 = 1 << 40;
/// The least free memory more compiles start with: the machine's own, apart from ours.
const FLOOR: u64 = 3 << 29;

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

/// The starts held, the highest commit seen and the guesses in flight then, since the last call
/// (for the warm's log line), and the ceiling and the commit its spell started from.
pub(crate) fn take_stats() -> Stats {
    let mut s = STATE.lock().unwrap();
    let out = Stats { held: s.held, peak: s.peak, peak_guessed: s.peak_guessed, ceiling: s.ceiling, idle: s.idle_commit };
    s.held = 0;
    s.peak = 0;
    s.peak_guessed = 0;
    out
}

pub(crate) struct Stats {
    pub held: u32,
    pub peak: u64,
    pub peak_guessed: u64,
    pub ceiling: u64,
    pub idle: u64,
}

pub(crate) fn gb(bytes: u64) -> f64 {
    bytes as f64 / (1u64 << 30) as f64
}

/// The size of `entry` with every function it calls inlined, in naga expressions (each callee's
/// own, once per call): what a driver that inlines everything compiles. An `if` on a constant
/// bool (a prelude flag such as `METAL` or `BAKED`) counts only the branch it takes: drivers
/// prune the other, and counting both held compiles that fit (chiacraft, gate-const-if).
pub(crate) fn inlined_size(module: &naga::Module, entry: &str) -> u64 {
    /// The value of a condition known before the compile: a bool literal or a bool `const`.
    fn known(f: &naga::Function, module: &naga::Module, e: naga::Handle<naga::Expression>) -> Option<bool> {
        let lit = |x: &naga::Expression| match x {
            naga::Expression::Literal(naga::Literal::Bool(b)) => Some(*b),
            _ => None,
        };
        match &f.expressions[e] {
            naga::Expression::Constant(c) => lit(&module.global_expressions[module.constants[*c].init]),
            x => lit(x),
        }
    }
    fn calls(block: &naga::Block, f: &naga::Function, module: &naga::Module, out: &mut Vec<naga::Handle<naga::Function>>) {
        for s in block.iter() {
            match s {
                naga::Statement::Call { function, .. } => out.push(*function),
                naga::Statement::Block(b) => calls(b, f, module, out),
                naga::Statement::If { condition, accept, reject } => match known(f, module, *condition) {
                    Some(true) => calls(accept, f, module, out),
                    Some(false) => calls(reject, f, module, out),
                    None => {
                        calls(accept, f, module, out);
                        calls(reject, f, module, out);
                    }
                },
                naga::Statement::Loop { body, continuing, .. } => {
                    calls(body, f, module, out);
                    calls(continuing, f, module, out);
                }
                naga::Statement::Switch { cases, .. } => cases.iter().for_each(|c| calls(&c.body, f, module, out)),
                _ => {}
            }
        }
    }
    fn size(f: &naga::Function, module: &naga::Module, memo: &mut std::collections::HashMap<naga::Handle<naga::Function>, u64>) -> u64 {
        let mut out = Vec::new();
        calls(&f.body, f, module, &mut out);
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
            .and_then(|t| {
                t.lines()
                    .find_map(|l| l.strip_prefix("MemTotal:"))
                    .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
            })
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
