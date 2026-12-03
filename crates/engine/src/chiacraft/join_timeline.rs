//! chiacraft (join-speed, 12-03): one timeline of a world's opening, from the click to the first
//! frame played, each step logged as `[join] +12.345 s (step 0.678 s) <what>` under the target
//! `join` (info). Ronald: "look into why joining the world is slow". Every phase of the join is a
//! line here, so a run's log gives the phase table without reading the rest.

use std::sync::Mutex;
use std::time::Instant;

/// When this opening started and when its last step was marked.
static TIMELINE: Mutex<Option<(Instant, Instant)>> = Mutex::new(None);

/// A world starts opening: the timeline counts from here.
pub fn start(what: &str) {
    let now = Instant::now();
    *TIMELINE.lock().unwrap_or_else(|e| e.into_inner()) = Some((now, now));
    log::info!(target: "join", "+0.000 s {what}");
}

/// A step of the opening is done: logged with the time since the start and since the last step.
/// Nothing while no world is opening.
pub fn mark(what: impl std::fmt::Display) {
    let now = Instant::now();
    let mut t = TIMELINE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((start, last)) = t.as_mut() else { return };
    log::info!(
        target: "join",
        "+{:.3} s (step {:.3} s) {what}",
        (now - *start).as_secs_f64(),
        (now - *last).as_secs_f64()
    );
    *last = now;
}

/// The opening is over (the first frame in the world, or it failed): later marks are dropped.
pub fn end(what: impl std::fmt::Display) {
    mark(what);
    *TIMELINE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// A world is opening now.
pub fn active() -> bool {
    TIMELINE.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}
