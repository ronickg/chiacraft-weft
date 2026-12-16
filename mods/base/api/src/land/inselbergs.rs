//! Inselbergs (`notes/LAND_WONDERS.md`, step 13): lone domes of bare rock standing over the flat,
//! dry interior plains, as Uluru and Kata Tjuta: one may stand in each `INSEL_CELL` square (kept at
//! `INSEL_CHANCE`), an oval `INSEL_LONG` blocks to its long end and `INSEL_NARROW` of that across,
//! lying along x, z or a diagonal; `INSEL_HIGH` blocks high, its top rounded and its sides steep
//! (the height falls with the sixth power of the oval's distance), the sides fluted by gullies.
//! Its reach stays in its cell, so a column asks its own cell, by its hash: no table. Integers
//! only: the WGSL twin (`gpu.wgsl`, `bl_inselberg`) gives the same heights.

use weft_sdk::noise::fixed::{self, Fields, ONE, div_floor, q4, q12, ramp};

use super::{
    Here, INSEL_AREA, INSEL_CELL, INSEL_CHANCE, INSEL_GULLY, INSEL_GULLY_DEPTH, INSEL_GULLY_SIZE, INSEL_HIGH, INSEL_LONG, INSEL_NARROW,
    salt,
};

/// Whether the land has the inselbergs (as `glaciers::GLACIERS`).
pub static INSELBERGS: weft_sdk::Config<bool> = weft_sdk::Config::named("base:inselbergs");

std::thread_local! {
    static ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

static IN_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The mod registered `INSELBERGS`: threads that never pinned it read the world's setting.
pub fn in_game() {
    IN_GAME.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether this thread's land has the inselbergs (on off the game: the checks and maps).
pub fn on() -> bool {
    ON.with(|o| o.get())
        .unwrap_or_else(|| !IN_GAME.load(std::sync::atomic::Ordering::Relaxed) || INSELBERGS.get())
}

/// Pins the inselbergs on or off for this thread's land.
pub fn set_on(on: bool) {
    ON.with(|o| o.set(Some(on)));
}

/// Pins this thread to the world's setting (the land's callbacks).
pub fn refresh() {
    set_on(INSELBERGS.get());
}

/// An inselberg: its middle (blocks), its oval's half axes along its lie (blocks: on a diagonal
/// the axes of `dx + dz` and `dx - dz`, so 1.41 times longer), how it lies (0 along x, 1 along z,
/// 2 and 3 the diagonals) and its height (Q4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inselberg {
    pub x: i32,
    pub z: i32,
    pub long: i32,
    pub narrow: i32,
    pub lie: u32,
    pub high: i32,
}

/// The farthest a cell's inselberg reaches from its middle along x or z (blocks).
pub const fn reach() -> i32 {
    INSEL_LONG.1 + 2
}

/// Cell (`cx`, `cz`)'s inselberg, if its hash keeps one (where it stands is `stands`).
pub fn inselberg(f: &Fields, cx: i32, cz: i32) -> Option<Inselberg> {
    let h = fixed::hash(fixed::seed32(f.seed, salt::INSELBERGS), cx, 0, cz);
    if (h & 4095) >= q12(INSEL_CHANCE) as u32 {
        return None;
    }
    let g = fixed::fmix(h);
    let k = fixed::fmix(g);
    let margin = reach();
    let span = (INSEL_CELL - 2 * margin) as u32;
    let x = cx * INSEL_CELL + margin + ((h >> 12) % span) as i32;
    let z = cz * INSEL_CELL + margin + (g % span) as i32;
    let mut long = INSEL_LONG.0 + ((g >> 12) % (INSEL_LONG.1 - INSEL_LONG.0 + 1) as u32) as i32;
    let share = q12(INSEL_NARROW.0) + (((k % 4096) as i32 * (q12(INSEL_NARROW.1) - q12(INSEL_NARROW.0))) >> 12);
    let mut narrow = (long * share) >> 12;
    let lie = (k >> 12) & 3;
    if lie >= 2 {
        // On a diagonal `dx + dz` runs 1.41 times the distance: the axes too (and the reach in x
        // and z stays the long half axis).
        long = (long * 181) >> 7;
        narrow = (narrow * 181) >> 7;
    }
    let high = q4(INSEL_HIGH.0 as f64) + ((((k >> 16) % 4096) as i32 * q4((INSEL_HIGH.1 - INSEL_HIGH.0) as f64)) >> 12);
    Some(Inselberg { x, z, long, narrow, lie, high })
}

/// Whether inselberg `i` stands where inselbergs do (`INSEL_AREA` at its middle at least half).
pub fn stands(f: &Fields, i: &Inselberg) -> bool {
    INSEL_AREA.value(f, i.x * 16, i.z * 16) >= q12(0.5)
}

/// Where column (`bx`, `bz`) (blocks) lies in inselberg `i`'s oval: its squared distance (Q12,
/// `ONE` at the oval's edge), or `None` well outside.
pub fn oval(i: &Inselberg, bx: i32, bz: i32) -> Option<i32> {
    let (dx, dz) = (bx - i.x, bz - i.z);
    if dx.abs() > reach() || dz.abs() > reach() {
        return None;
    }
    let (u, v) = match i.lie {
        0 => (dx, dz),
        1 => (dz, dx),
        2 => (dx + dz, dx - dz),
        _ => (dx - dz, dx + dz),
    };
    if u.abs() >= i.long || v.abs() >= i.narrow {
        return None;
    }
    let s = u * u * ONE / (i.long * i.long) + v * v * ONE / (i.narrow * i.narrow);
    (s < ONE).then_some(s)
}

/// What the inselbergs add (Q4, 0 or more) at column `h`.
pub fn add(h: &Here) -> i32 {
    if !on() {
        return 0;
    }
    let (bx, bz) = (h.x >> 4, h.z >> 4);
    let (cx, cz) = (div_floor(bx, INSEL_CELL).0, div_floor(bz, INSEL_CELL).0);
    let Some(i) = inselberg(h.f, cx, cz) else { return 0 };
    let Some(s) = oval(&i, bx, bz) else { return 0 };
    if !stands(h.f, &i) {
        return 0;
    }
    let s3 = (((s * s) >> 12) * s) >> 12;
    let mut up = (i.high * (ONE - s3)) >> 12;
    // Gullies down the sides: along a noise's zero lines, deepest where the side is steepest.
    if s > q12(0.3) {
        let n =
            h.f.fbm(salt::INSEL_GULLIES, h.x, h.z, q4(INSEL_GULLY_SIZE), 1)
                .abs();
        let cut = ramp(n, q12(INSEL_GULLY), 0);
        up -= (((cut * q4(INSEL_GULLY_DEPTH)) >> 12) * s) >> 12;
    }
    up.max(0)
}
