//! Hoodoos (`notes/LAND_WONDERS.md`, step 11): fields of thin rock spires in the dry badlands, as
//! Bryce Canyon's and Cappadocia's: one may stand in each `HOODOO_CELL` square (kept at
//! `HOODOO_CHANCE`), `HOODOO_RADIUS` blocks to its shaft, a talus skirt a block wider and a third
//! as high, the shaft `HOODOO_LOW` to `HOODOO_HIGH` over the ground under it, lower toward the
//! field's edges (its area at the middle). Its middle never crosses its cell, so a column asks its
//! own cell, by its hash: no table. Their faces the striped strata rock (the steep faces). Integers
//! only: the WGSL twin (`gpu.wgsl`, `bl_hoodoo`) gives the same heights.

use weft_sdk::noise::fixed::{self, Fields, div_floor, q12};

use super::{HOODOO_AREA, HOODOO_CELL, HOODOO_CHANCE, HOODOO_HIGH, HOODOO_LOW, HOODOO_RADIUS, Here, salt};

/// Whether the land has the hoodoos (as `glaciers::GLACIERS`).
pub static HOODOOS: weft_sdk::Config<bool> = weft_sdk::Config::named("base:hoodoos");

std::thread_local! {
    static ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

static IN_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The mod registered `HOODOOS`: threads that never pinned it read the world's setting.
pub fn in_game() {
    IN_GAME.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether this thread's land has the hoodoos (on off the game: the checks and maps).
pub fn on() -> bool {
    ON.with(|o| o.get())
        .unwrap_or_else(|| !IN_GAME.load(std::sync::atomic::Ordering::Relaxed) || HOODOOS.get())
}

/// Pins the hoodoos on or off for this thread's land.
pub fn set_on(on: bool) {
    ON.with(|o| o.set(Some(on)));
}

/// Pins this thread to the world's setting (the land's callbacks).
pub fn refresh() {
    set_on(HOODOOS.get());
}

/// A hoodoo: its middle (blocks), its shaft's radius and its height over the ground (blocks,
/// before its area's share).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hoodoo {
    pub x: i32,
    pub z: i32,
    pub radius: i32,
    pub high: i32,
}

/// Cell (`cx`, `cz`)'s hoodoo, if its hash keeps one (where it stands is its area at the middle).
pub fn hoodoo(f: &Fields, cx: i32, cz: i32) -> Option<Hoodoo> {
    let h = fixed::hash(fixed::seed32(f.seed, salt::HOODOOS), cx, 0, cz);
    if (h & 4095) >= q12(HOODOO_CHANCE) as u32 {
        return None;
    }
    let g = fixed::fmix(h);
    let margin = HOODOO_RADIUS.1 + 2;
    let span = (HOODOO_CELL - 2 * margin) as u32;
    let x = cx * HOODOO_CELL + margin + ((h >> 12) % span) as i32;
    let z = cz * HOODOO_CELL + margin + (g % span) as i32;
    let radius = HOODOO_RADIUS.0 + ((g >> 12) % (HOODOO_RADIUS.1 - HOODOO_RADIUS.0 + 1) as u32) as i32;
    let high = HOODOO_LOW + ((g >> 20) % (HOODOO_HIGH - HOODOO_LOW + 1) as u32) as i32;
    Some(Hoodoo { x, z, radius, high })
}

/// What the hoodoos add (Q4, 0 or more) at column `h`: its cell's spire's shaft or skirt.
pub fn add(h: &Here) -> i32 {
    if !on() {
        return 0;
    }
    let (bx, bz) = (h.x >> 4, h.z >> 4);
    let (cx, cz) = (div_floor(bx, HOODOO_CELL).0, div_floor(bz, HOODOO_CELL).0);
    let Some(s) = hoodoo(h.f, cx, cz) else { return 0 };
    let d2 = (bx - s.x) * (bx - s.x) + (bz - s.z) * (bz - s.z);
    let skirt = s.radius + 1;
    if d2 > skirt * skirt {
        return 0;
    }
    let a = HOODOO_AREA.value(h.f, s.x * 16, s.z * 16);
    if a < q12(0.25) {
        return 0;
    }
    let high = if d2 <= s.radius * s.radius { s.high } else { s.high / 3 };
    ((high * 16) * a) >> 12
}
