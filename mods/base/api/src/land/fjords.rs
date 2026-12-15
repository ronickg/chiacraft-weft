//! Fjords (`notes/LAND_WONDERS.md`, step 4): where the ranges meet a cold coast, long sea inlets
//! cut down into them with steep walls and a flat floor under the sea, along a noise's zero
//! lines (they wind and branch), rising inland to a valley head over the sea. A glacier coming
//! down to one ends at its water. Pointwise and integers only: the WGSL twin (`gpu.wgsl`,
//! `bl_fjord`) gives the same heights.

use weft_sdk::noise::fixed::{ONE, q4, q12, ramp};

use super::{FJORD_AREA, FJORD_CORE, FJORD_DEPTH, FJORD_HEAD, FJORD_INLAND, FJORD_SCALE, FJORD_WALL, Here, salt};
use crate::SEA;

/// Whether the land has the fjords (as `glaciers::GLACIERS`).
pub static FJORDS: weft_sdk::Config<bool> = weft_sdk::Config::named("base:fjords");

std::thread_local! {
    static ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

static IN_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The mod registered `FJORDS`: threads that never pinned it read the world's setting.
pub fn in_game() {
    IN_GAME.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether this thread's land has the fjords (on off the game: the checks and maps).
pub fn on() -> bool {
    ON.with(|o| o.get())
        .unwrap_or_else(|| !IN_GAME.load(std::sync::atomic::Ordering::Relaxed) || FJORDS.get())
}

/// Pins the fjords on or off for this thread's land.
pub fn set_on(on: bool) {
    ON.with(|o| o.set(Some(on)));
}

/// Pins this thread to the world's setting (the land's callbacks).
pub fn refresh() {
    set_on(FJORDS.get());
}

/// The floor's height (Q4) for continent value `c` (Q12): `FJORD_DEPTH` under the sea at the
/// coast, rising inland (`FJORD_INLAND`) to `FJORD_HEAD` over it.
pub fn floor(c: i32) -> i32 {
    let inland = ramp(c, q12(FJORD_INLAND.0), q12(FJORD_INLAND.1));
    q4((SEA - FJORD_DEPTH) as f64) + ((inland * q4((FJORD_DEPTH + FJORD_HEAD) as f64)) >> 12)
}

/// How much of the cut stands at a line value `n` (Q12, the noise's size): all of it inside
/// `FJORD_CORE`, a smooth step down the walls to none at `FJORD_WALL`.
pub fn profile(n: i32) -> i32 {
    let (core, wall) = (q12(FJORD_CORE), q12(FJORD_WALL));
    if n <= core {
        return ONE;
    }
    let t = ramp(n, wall, core);
    (((t * t) >> 12) * (3 * ONE - 2 * t)) >> 12
}

/// What the fjords take (Q4, 0 or less) from column `h` whose ground is `ground` (Q4).
pub fn cut(h: &Here, ground: impl FnOnce() -> i32) -> i32 {
    if !on() {
        return 0;
    }
    let area = FJORD_AREA.at(h);
    if area == 0 {
        return 0;
    }
    let n = h.f.fbm(salt::FJORDS, h.x, h.z, q4(FJORD_SCALE), 2).abs();
    if n >= q12(FJORD_WALL) {
        return 0;
    }
    let drop = floor(h.continent()) - ground();
    if drop >= 0 {
        return 0;
    }
    let s = (profile(n) * area) >> 12;
    ((s as i64 * drop as i64) >> 12) as i32
}
