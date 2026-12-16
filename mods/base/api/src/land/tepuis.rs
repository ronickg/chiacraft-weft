//! Tepuis (`notes/LAND_WONDERS.md`, step 6): table mountains standing alone over the tropical
//! lowlands, as Roraima and Auyán over the Gran Sabana: a flat, rough top on sheer walls a
//! noise's patches outline (ragged, with spurs and gaps between), a skirt of talus at their foot.
//! Each a height of its own from a slow noise. Waterfalls spill off their rims
//! (`landmarks::waterfalls_near`). Pointwise and integers only: the WGSL twin (`gpu.wgsl`,
//! `bl_tepui`) gives the same heights.

use weft_sdk::noise::fixed::{ONE, q4, q12, ramp};

use super::{
    Here, TEPUI_AREA, TEPUI_CLIFF, TEPUI_FROM, TEPUI_HIGH, TEPUI_LOW, TEPUI_ROUGH, TEPUI_ROUGH_SIZE, TEPUI_SIZE, TEPUI_TALL_SIZE,
    TEPUI_TALUS, TEPUI_TALUS_SHARE, salt,
};

/// Whether the land has the tepuis (as `glaciers::GLACIERS`).
pub static TEPUIS: weft_sdk::Config<bool> = weft_sdk::Config::named("base:tepuis");

std::thread_local! {
    static ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

static IN_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The mod registered `TEPUIS`: threads that never pinned it read the world's setting.
pub fn in_game() {
    IN_GAME.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether this thread's land has the tepuis (on off the game: the checks and maps).
pub fn on() -> bool {
    ON.with(|o| o.get())
        .unwrap_or_else(|| !IN_GAME.load(std::sync::atomic::Ordering::Relaxed) || TEPUIS.get())
}

/// Pins the tepuis on or off for this thread's land.
pub fn set_on(on: bool) {
    ON.with(|o| o.set(Some(on)));
}

/// Pins this thread to the world's setting (the land's callbacks).
pub fn refresh() {
    set_on(TEPUIS.get());
}

/// How much of a wall stands at the tepuis' noise `n` (Q12): none under `TEPUI_FROM`, all past
/// `TEPUI_FROM + TEPUI_CLIFF` (the top).
pub fn wall(n: i32) -> i32 {
    ramp(n, q12(TEPUI_FROM), q12(TEPUI_FROM + TEPUI_CLIFF))
}

/// The tepuis' noise at (`x`, `z`) (Q4): over `TEPUI_FROM + TEPUI_CLIFF` on a top.
pub fn noise(f: &weft_sdk::noise::fixed::Fields, x: i32, z: i32) -> i32 {
    f.fbm(salt::TEPUIS, x, z, q4(TEPUI_SIZE), 3)
}

/// What the tepuis add (Q4, 0 or more) at column `h`.
pub fn add(h: &Here) -> i32 {
    if !on() {
        return 0;
    }
    let area = TEPUI_AREA.at(h);
    if area == 0 {
        return 0;
    }
    let n = noise(h.f, h.x, h.z);
    if n <= q12(TEPUI_FROM - TEPUI_TALUS) {
        return 0;
    }
    let wall = wall(n);
    let talus = ramp(n, q12(TEPUI_FROM - TEPUI_TALUS), q12(TEPUI_FROM));
    let share = q12(TEPUI_TALUS_SHARE);
    let shape = (wall * (ONE - share) + talus * share) >> 12;
    let tall = ramp(h.f.fbm(salt::TEPUI_TALL, h.x, h.z, q4(TEPUI_TALL_SIZE), 1), -q12(0.5), q12(0.5));
    let high = q4(TEPUI_LOW) + ((tall * q4(TEPUI_HIGH - TEPUI_LOW)) >> 12);
    let rough = if wall == 0 {
        0
    } else {
        let r = (h.f.fbm(salt::TEPUI_TOP, h.x, h.z, q4(TEPUI_ROUGH_SIZE), 2) * q4(TEPUI_ROUGH)) >> 12;
        (r * wall) >> 12
    };
    ((((shape * high) >> 12) + rough) * area) >> 12
}
