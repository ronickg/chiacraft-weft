//! Rift valleys (`notes/LAND_WONDERS.md`, step 16): long sunken valleys between two fault walls,
//! as East Africa's: along a big noise's zero lines inland (`RIFT_AREA`), the land within
//! `RIFT_WALL` of the line drawn down to a floor `RIFT_DEPTH` under the sea's level, rising and
//! falling along the valley by `RIFT_FLOOR_RISE` (a slow noise), so its low stretches hold long
//! lakes (any ground under the sea's level holds water) and its high ones lie dry; the walls a
//! smooth steep step from `RIFT_WALL` to `RIFT_FLOOR`; the shoulders out to `RIFT_SHOULDER`
//! raised `RIFT_LIFT` blocks, highest at the walls' tops. Pointwise, integers only: the WGSL twin
//! (`gpu.wgsl`, `bl_rift`) gives the same heights.

use weft_sdk::noise::fixed::{ONE, q4, q12, ramp};

use super::{
    Here, RIFT_AREA, RIFT_DEPTH, RIFT_FLOOR, RIFT_FLOOR_RISE, RIFT_FLOOR_SIZE, RIFT_LIFT, RIFT_SHOULDER, RIFT_SIZE, RIFT_WALL, salt,
};
use crate::SEA;

/// Whether the land has the rift valleys (as `glaciers::GLACIERS`).
pub static RIFTS: weft_sdk::Config<bool> = weft_sdk::Config::named("base:rifts");

std::thread_local! {
    static ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

static IN_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The mod registered `RIFTS`: threads that never pinned it read the world's setting.
pub fn in_game() {
    IN_GAME.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether this thread's land has the rift valleys (on off the game: the checks and maps).
pub fn on() -> bool {
    ON.with(|o| o.get())
        .unwrap_or_else(|| !IN_GAME.load(std::sync::atomic::Ordering::Relaxed) || RIFTS.get())
}

/// Pins the rift valleys on or off for this thread's land.
pub fn set_on(on: bool) {
    ON.with(|o| o.set(Some(on)));
}

/// Pins this thread to the world's setting (the land's callbacks).
pub fn refresh() {
    set_on(RIFTS.get());
}

fn smooth(t: i32) -> i32 {
    (((t * t) >> 12) * (3 * ONE - 2 * t)) >> 12
}

/// The rift's floor (Q4) at column `h`: `RIFT_DEPTH` under the sea's level, up to
/// `RIFT_FLOOR_RISE` over that by a slow noise.
pub fn floor(h: &Here) -> i32 {
    let rise = ramp(h.f.fbm(salt::RIFT_FLOOR, h.x, h.z, q4(RIFT_FLOOR_SIZE), 1), -q12(0.4), q12(0.4));
    q4((SEA - RIFT_DEPTH) as f64) + ((rise * q4(RIFT_FLOOR_RISE as f64)) >> 12)
}

/// What the rift valleys change (Q4) at column `h` whose ground is `ground` (Q4): the shoulders'
/// lift, and inside the walls down toward the floor.
pub fn cut(h: &Here, ground: impl FnOnce() -> i32) -> i32 {
    if !on() {
        return 0;
    }
    let area = RIFT_AREA.at(h);
    if area == 0 {
        return 0;
    }
    let n = h.f.fbm(salt::RIFTS, h.x, h.z, q4(RIFT_SIZE), 2).abs();
    if n >= q12(RIFT_SHOULDER) {
        return 0;
    }
    let lift = (smooth(ramp(n, q12(RIFT_SHOULDER), q12(RIFT_WALL))) * q4(RIFT_LIFT as f64)) >> 12;
    let mut d = lift;
    if n < q12(RIFT_WALL) {
        let wall = smooth(ramp(n, q12(RIFT_WALL), q12(RIFT_FLOOR)));
        let drop = (floor(h) - (ground() + lift)).min(0);
        d += (wall * drop) >> 12;
    }
    (d * area) >> 12
}
