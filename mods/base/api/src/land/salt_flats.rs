//! Salt flats (`notes/LAND_WONDERS.md`, step 7): dry lake beds in the hot inland deserts, as
//! Uyuni and the Bonneville flats: the land drawn down (or filled up) to one dead flat level, a
//! white crust over it crossed by low ridges in a net of polygons (two noises' zero lines). The
//! shore a long gentle ramp, the area's own. Pointwise and integers only: the WGSL twin
//! (`gpu.wgsl`, `bl_salt_flat`) gives the same heights.

use weft_sdk::noise::fixed::{ONE, q4, q12};

use super::{Here, SALT_AREA, SALT_CRACK, SALT_CRACK_SIZE, SALT_LEVEL, salt};
use crate::SEA;

/// Whether the land has the salt flats (as `glaciers::GLACIERS`).
pub static SALT_FLATS: weft_sdk::Config<bool> = weft_sdk::Config::named("base:salt_flats");

std::thread_local! {
    static ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

static IN_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The mod registered `SALT_FLATS`: threads that never pinned it read the world's setting.
pub fn in_game() {
    IN_GAME.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether this thread's land has the salt flats (on off the game: the checks and maps).
pub fn on() -> bool {
    ON.with(|o| o.get())
        .unwrap_or_else(|| !IN_GAME.load(std::sync::atomic::Ordering::Relaxed) || SALT_FLATS.get())
}

/// Pins the salt flats on or off for this thread's land.
pub fn set_on(on: bool) {
    ON.with(|o| o.set(Some(on)));
}

/// Pins this thread to the world's setting (the land's callbacks).
pub fn refresh() {
    set_on(SALT_FLATS.get());
}

/// The flats' level (Q4): their crust's top, the ridges one over it.
pub fn level() -> i32 {
    q4((SEA + SALT_LEVEL) as f64)
}

/// What the salt flats change (Q4) at column `h` whose ground is `ground` (Q4): toward their level
/// by the area's smoothed weight, and the crust's ridges where it is whole.
pub fn flatten(h: &Here, ground: impl FnOnce() -> i32) -> i32 {
    if !on() {
        return 0;
    }
    let a = SALT_AREA.at(h);
    if a == 0 {
        return 0;
    }
    let w = (((a * a) >> 12) * (3 * ONE - 2 * a)) >> 12;
    let to = level() - ground();
    let mut d = ((to as i64 * w as i64) >> 12) as i32;
    if a == ONE {
        let crack = q12(SALT_CRACK);
        let n1 =
            h.f.fbm(salt::SALT_CRACKS, h.x, h.z, q4(SALT_CRACK_SIZE), 1)
                .abs();
        let n2 =
            h.f.fbm(salt::SALT_CRACKS_2, h.x, h.z, q4(SALT_CRACK_SIZE), 1)
                .abs();
        if n1 < crack || n2 < crack {
            d += 16;
        }
    }
    d
}
