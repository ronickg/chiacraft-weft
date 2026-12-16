//! Columnar basalt coasts (`notes/LAND_WONDERS.md`, step 8): where the volcanic province meets
//! the sea, as at the Giant's Causeway, Staffa and Reynisfjara: a black cliff standing up at the
//! shore, the shallows before it filled to a shelf just under the water, and over both the tops
//! of the columns, each two blocks across in rows set off by one (a honeycomb's look), each its own
//! height of up to `BASALT_STEPS` blocks: steps out of the sea and a broken skyline on the cliff.
//! Pointwise and integers only: the WGSL twin (`gpu.wgsl`, `bl_basalt`) gives the same heights.

use weft_sdk::noise::fixed::{self, q4, q12, ramp};

use super::{BASALT_AREA, BASALT_CLIFF, BASALT_SHELF, BASALT_STEPS, Here, salt};
use crate::SEA;

/// Whether the land has the basalt coasts (as `glaciers::GLACIERS`).
pub static BASALT_COASTS: weft_sdk::Config<bool> = weft_sdk::Config::named("base:basalt_coasts");

std::thread_local! {
    static ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

static IN_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The mod registered `BASALT_COASTS`: threads that never pinned it read the world's setting.
pub fn in_game() {
    IN_GAME.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether this thread's land has the basalt coasts (on off the game: the checks and maps).
pub fn on() -> bool {
    ON.with(|o| o.get())
        .unwrap_or_else(|| !IN_GAME.load(std::sync::atomic::Ordering::Relaxed) || BASALT_COASTS.get())
}

/// Pins the basalt coasts on or off for this thread's land.
pub fn set_on(on: bool) {
    ON.with(|o| o.set(Some(on)));
}

/// Pins this thread to the world's setting (the land's callbacks).
pub fn refresh() {
    set_on(BASALT_COASTS.get());
}

/// The column (blocks: a two-block cell, odd rows set off by one) block (`x`, `z`) is part of,
/// and its step (blocks, 0 to `BASALT_STEPS - 1`).
pub fn column(seed: u64, x: i32, z: i32) -> ([i32; 2], i32) {
    let cz = z >> 1;
    let cx = (x + (cz & 1)) >> 1;
    let h = fixed::hash(fixed::seed32(seed, salt::BASALT_COLUMNS), cx, 0, cz);
    ([cx, cz], ((h >> 16) % BASALT_STEPS as u32) as i32)
}

/// What the basalt coast adds (Q4, 0 or more) at column `h` whose ground is `ground` (Q4).
pub fn add(h: &Here, ground: impl FnOnce() -> i32) -> i32 {
    if !on() {
        return 0;
    }
    let a = BASALT_AREA.at(h);
    if a == 0 {
        return 0;
    }
    // The cliff stands up where the land begins (the coast cliffs' step, `COAST_CLIFF_AREA`).
    let k = ramp(h.continent(), 0, q12(0.0025));
    let cliff = (k * q4(BASALT_CLIFF as f64)) >> 12;
    // Before it, the shallows filled to the shelf.
    let fill = (q4((SEA - BASALT_SHELF) as f64) - ground()).max(0);
    let (_, step) = column(h.f.seed, h.x >> 4, h.z >> 4);
    (((cliff + fill + step * 16) as i64 * a as i64) >> 12) as i32
}
