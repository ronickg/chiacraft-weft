//! Escarpments (`notes/LAND_WONDERS.md`, step 15): long cliff lines where the land steps up to a
//! plateau, as the Drakensberg's and the Niagara Escarpment: along a big noise's zero lines (they
//! wind for kilometres, closing round tablelands here and there) the ground on the noise's high
//! side stands `ESCARP_HIGH` blocks higher (a slow noise picks where between), the step a smooth
//! but steep wall `ESCARP_WALL` of the noise wide, its line made ragged by the noise's own fine
//! octaves. In provinces of their own inland (`ESCARP_AREA`). Pointwise, integers only: the WGSL
//! twin (`gpu.wgsl`, `bl_escarpment`) gives the same heights.

use weft_sdk::noise::fixed::{ONE, q4, q12, ramp};

use super::{ESCARP_AREA, ESCARP_HIGH, ESCARP_SIZE, ESCARP_TALL_SIZE, ESCARP_WALL, Here, salt};

/// Whether the land has the escarpments (as `glaciers::GLACIERS`).
pub static ESCARPMENTS: weft_sdk::Config<bool> = weft_sdk::Config::named("base:escarpments");

std::thread_local! {
    static ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

static IN_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The mod registered `ESCARPMENTS`: threads that never pinned it read the world's setting.
pub fn in_game() {
    IN_GAME.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether this thread's land has the escarpments (on off the game: the checks and maps).
pub fn on() -> bool {
    ON.with(|o| o.get())
        .unwrap_or_else(|| !IN_GAME.load(std::sync::atomic::Ordering::Relaxed) || ESCARPMENTS.get())
}

/// Pins the escarpments on or off for this thread's land.
pub fn set_on(on: bool) {
    ON.with(|o| o.set(Some(on)));
}

/// Pins this thread to the world's setting (the land's callbacks).
pub fn refresh() {
    set_on(ESCARPMENTS.get());
}

/// What the escarpments add (Q4, 0 or more) at column `h`: the plateau's height on the noise's
/// high side, a smooth step down to nothing across the wall.
pub fn add(h: &Here) -> i32 {
    if !on() {
        return 0;
    }
    let area = ESCARP_AREA.at(h);
    if area == 0 {
        return 0;
    }
    let n = h.f.fbm(salt::ESCARPMENTS, h.x, h.z, q4(ESCARP_SIZE), 3);
    if n <= -q12(ESCARP_WALL) {
        return 0;
    }
    let t = ramp(n, -q12(ESCARP_WALL), q12(ESCARP_WALL));
    let step = (((t * t) >> 12) * (3 * ONE - 2 * t)) >> 12;
    let tall = ramp(h.f.fbm(salt::ESCARP_TALL, h.x, h.z, q4(ESCARP_TALL_SIZE), 1), -q12(0.5), q12(0.5));
    let high = q4(ESCARP_HIGH.0 as f64) + ((tall * q4((ESCARP_HIGH.1 - ESCARP_HIGH.0) as f64)) >> 12);
    (((step * high) >> 12) * area) >> 12
}
