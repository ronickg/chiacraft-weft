//! chiacraft (rf2, 12-11): the saved far land's big frees (`lod let go`), timed, and with
//! `core:lod_let_go_paced` taken a little at a time on one long-lived thread.
//!
//! tfallCAPn1 / CAPo1 (5090, alone): 1.1 s after the first `keep_near` let-go (9 index regions, about
//! 2.4 million far columns, and 9 run regions, freed on a thread spawned for it) came three frames of
//! 31-37 ms with the frame thread off the CPU (thread cpu 0.0, once kernel 15.6), in whatever it was
//! doing (submit, `world/far table`, no part at all), the scene idle. On the 20x leg too: a let-go of 8
//! regions, then a 69 ms frame 1.08 s later. Likely the free's memory going back to Windows in a burst
//! (mimalloc's purge, and its heap's cleanup as the thread ends) holding the process's address space
//! while the frame thread or the driver asks it for a page. Off: as before, a thread each, now with a
//! line each. On: one thread for them all that drops `STEP` items, gives its heap's free pages back
//! (`mi_collect(false)`) and rests `PAUSE` before the next: the same memory freed, never in a burst.
//!
//! WD1 (12-11, `core:purge_paced`, implies the above): pacing alone left the burst, since mimalloc v3
//! purges a whole second's frees in one pass (`diag::purge_now`). With it on, each step ends at ~32 MB
//! freed and forces a purge, the region pool's gives run here too (`on_paced`), and for 1.5 s after the
//! last job a purge every 25 ms takes what other threads hand back late.

use std::sync::OnceLock;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// Items (far columns, run lists) dropped between two rests.
const STEP: usize = 16 * 1024;
/// The rest between two steps.
const PAUSE: Duration = Duration::from_millis(2);
/// `core:purge_paced`: a step ends once the thread's allocation shard has dropped this much...
const STEP_BYTES: i64 = 32 << 20;
/// ...read every this many items.
const BATCH: usize = 64;
/// `core:purge_paced`: after the last job, a forced purge every `PUMP` for `TAIL`, for the pages other
/// threads hand back to mimalloc's arenas late (a page freed across threads goes back when its owner
/// collects), so they too go back in small slices.
const PUMP: Duration = Duration::from_millis(25);
const TAIL: Duration = Duration::from_millis(1500);

fn key_on(name: &str) -> bool {
    crate::config::try_by_name(name).is_some_and(|id| crate::config::get(id) != 0.0)
}

/// `core:lod_let_go_paced`, read when a let-go starts.
fn paced() -> bool {
    key_on("core:lod_let_go_paced") || purge_paced()
}

/// `core:purge_paced` (WD1), read when a let-go or a pool give starts and at each job.
pub(crate) fn purge_paced() -> bool {
    key_on("core:purge_paced")
}

/// One let-go: drops up to `n` items, false once none are left.
type Part = Box<dyn FnMut(usize) -> bool + Send>;
/// Work run once on the paced thread (`on_paced`); given false (its thread does not end there).
pub(crate) type Once = Box<dyn FnOnce(bool) + Send>;

enum Work {
    Part(Part),
    Once(Once),
    /// JH1: no work, only a tail this long (`pump_for`).
    Pump(Duration),
}

struct Job {
    what: &'static str,
    items: usize,
    work: Work,
    asked: Instant,
}

/// Runs a let-go's part. Off (`core:purge_paced` 0): `STEP` items, its heap collected, a rest. On: steps
/// of `STEP_BYTES` (or `STEP` items), each followed by a forced purge, then the rest. (steps, purges)
fn run_part(part: &mut Part, slices: bool) -> (u32, u32) {
    let (mut steps, mut purges) = (0u32, 0u32);
    loop {
        steps += 1;
        let more = if slices {
            let (start, mut taken, mut more) = (crate::diag::own_shard_live(), 0usize, true);
            while more && taken < STEP && start - crate::diag::own_shard_live() < STEP_BYTES {
                more = part(BATCH);
                taken += BATCH;
            }
            crate::diag::purge_now();
            purges += 1;
            more
        } else {
            let more = part(STEP);
            crate::diag::collect_own_heap();
            more
        };
        if !more {
            return (steps, purges);
        }
        std::thread::sleep(PAUSE);
    }
}

fn worker() -> Option<&'static Sender<Job>> {
    static TX: OnceLock<Option<Sender<Job>>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        std::thread::Builder::new()
            .name("lod let go (paced)".into())
            .spawn(move || {
                // `core:purge_paced`'s tail: until when to pump, and how many pumps so far.
                let (mut pump_until, mut pumps): (Option<Instant>, u32) = (None, 0);
                loop {
                    let job = match pump_until {
                        Some(until) => match rx.recv_timeout(PUMP) {
                            Ok(job) => job,
                            Err(RecvTimeoutError::Timeout) => {
                                if Instant::now() >= until {
                                    log::debug!(target: "load", "lod let go: purge tail done, {pumps} purges");
                                    (pump_until, pumps) = (None, 0);
                                } else {
                                    crate::diag::purge_now();
                                    pumps += 1;
                                }
                                continue;
                            }
                            Err(RecvTimeoutError::Disconnected) => break,
                        },
                        None => match rx.recv() {
                            Ok(job) => job,
                            Err(_) => break,
                        },
                    };
                    let slices = purge_paced();
                    let (t, before, waited) = (Instant::now(), crate::diag::commit_now(), job.asked.elapsed());
                    let mut tail = TAIL;
                    match job.work {
                        Work::Part(mut part) => {
                            let (steps, purges) = run_part(&mut part, slices);
                            drop(part);
                            if slices {
                                crate::diag::purge_now();
                            } else {
                                crate::diag::collect_own_heap();
                            }
                            let how = if slices {
                                format!("paced, {steps} steps, {} purges, waited {} ms", purges + 1, waited.as_millis())
                            } else {
                                format!("paced, {steps} steps, waited {} ms", waited.as_millis())
                            };
                            log_done(job.what, job.items, t, before, &how);
                            crate::diag::note_freed(job.what, job.items, t, false);
                        }
                        Work::Once(f) => {
                            f(false);
                            if slices {
                                crate::diag::purge_now();
                            }
                        }
                        Work::Pump(d) => {
                            log::info!(target: "load", "lod let go: {}: a purge every {} ms for {} s", job.what, PUMP.as_millis(), d.as_secs());
                            tail = d;
                        }
                    }
                    if slices {
                        let until = Instant::now() + tail;
                        pump_until = Some(pump_until.map_or(until, |u| u.max(until)));
                    }
                }
            })
            .map_err(|e| log::warn!("lod let go: no paced thread ({e}); a thread each"))
            .ok()?;
        Some(tx)
    })
    .as_ref()
}

/// chiacraft (wd1, 12-11): with `core:purge_paced` on, `f` runs on the paced thread (after the let-gos
/// asked before it) instead of a thread of its own, so no thread ends holding the pages it freed, and
/// the tail's purges follow it. Off, or with no paced thread: `f` handed back to run as before.
pub(crate) fn on_paced(what: &'static str, items: usize, f: Once) -> Result<(), Once> {
    if !purge_paced() {
        return Err(f);
    }
    let Some(tx) = worker() else { return Err(f) };
    tx.send(Job { what, items, work: Work::Once(f), asked: Instant::now() }).map_err(|e| match e.0.work {
        Work::Once(f) => f,
        _ => unreachable!("sent a Once"),
    })
}

/// How long after a world opens `pump_for` purges (JH1).
pub(crate) const JOIN_PUMP: Duration = Duration::from_secs(25);

/// chiacraft (jh1, 12-11): with `core:purge_paced` on, a forced purge every `PUMP` for `d` from now
/// (`what` for the line), whatever frees in that time: a world's opening frees ~1.2 GB at ~14 s
/// (RF10b2) that mimalloc otherwise hands back in one pass a second later (two frames of 60 and 89 ms).
pub(crate) fn pump_for(what: &'static str, d: Duration) {
    // WD1a (12-11): over a world's opening the pump also purged the saved-LOD rebuild's working memory
    // (19 GB freed and made again a 10 s), 926 forced purges, and 4.3 GB went back in one 0.84 s window
    // at 34 s; so it has its own key now, `core:join_pump` (off), and `core:purge_paced` no longer starts it.
    if purge_paced()
        && key_on("core:join_pump")
        && let Some(tx) = worker()
    {
        let _ = tx.send(Job { what, items: 0, work: Work::Pump(d), asked: Instant::now() });
    }
}

fn log_done(what: &str, items: usize, t: Instant, before: u64, how: &str) {
    let gb = |b: u64| b as f64 / (1u64 << 30) as f64;
    log::info!(
        target: "load",
        "lod let go: {what}, {items} items freed in {:.1} ms ({how}); commit {:.2} -> {:.2} GB",
        t.elapsed().as_secs_f64() * 1000.0,
        gb(before),
        gb(crate::diag::commit_now())
    );
}

/// Frees `what` (`items` of them, for the line) off the calling thread: by `iter`, `STEP` items at a time
/// on the paced thread with the key on; else all at once on a thread of its own, as before.
pub(crate) fn let_go<I>(what: &'static str, items: usize, iter: I)
where
    I: Iterator + Send + 'static,
{
    let mut iter = iter;
    if paced()
        && let Some(tx) = worker()
    {
        let part: Part = Box::new(move |n| iter.by_ref().take(n).count() == n);
        if let Err(e) = tx.send(Job { what, items, work: Work::Part(part), asked: Instant::now() }) {
            // The paced thread is gone: freed here, at once.
            if let Work::Part(mut part) = e.0.work {
                while part(usize::MAX) {}
            }
        }
        return;
    }
    let spawned = std::thread::Builder::new().name("lod let go".into()).spawn(move || {
        let (t, before) = (Instant::now(), crate::diag::commit_now());
        iter.for_each(drop);
        log_done(what, items, t, before, "at once");
        log::debug!(target: "load", "lod let go: {what}: its thread ends now");
        crate::diag::note_freed(what, items, t, true);
    });
    if let Err(e) = spawned {
        log::warn!("lod let go: {what}: no thread ({e})");
    }
}

/// chiacraft (wd1b, 12-11, `core:purge_paced`): `items` dropped here, on the thread that holds them, a
/// piece at a time: each step ends once this thread's allocation shard has fallen `STEP_BYTES` (or the
/// pieces run out) and forces a purge, then rests `PAUSE`. For a background thread's big end-of-job
/// frees (the saved-LOD rebuild's columns), which otherwise go back to Windows in one pass a second
/// later. Off: dropped at once.
pub(crate) fn free_here<T>(what: &str, items: Vec<T>) {
    if !purge_paced() {
        drop(items);
        return;
    }
    let (t, n, before) = (Instant::now(), items.len(), crate::diag::commit_now());
    let mut it = items.into_iter();
    let (mut steps, mut more) = (0u32, true);
    while more {
        steps += 1;
        let start = crate::diag::own_shard_live();
        while start - crate::diag::own_shard_live() < STEP_BYTES {
            match it.next() {
                Some(x) => drop(x),
                None => {
                    more = false;
                    break;
                }
            }
        }
        crate::diag::purge_now();
        if more {
            std::thread::sleep(PAUSE);
        }
    }
    log_done(what, n, t, before, &format!("here, {steps} steps, {steps} purges"));
}
