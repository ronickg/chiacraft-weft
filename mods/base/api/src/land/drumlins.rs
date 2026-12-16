//! Drumlins and eskers (`notes/LAND_WONDERS.md`, step 14): what the old ice sheets left on the cold
//! lowlands, as in Ireland's drumlin belt and Finland's eskers. Drumlins: smooth oval hills in
//! swarms, all lying the way the ice flowed (one way over each `DRUMLIN_FLOW` square), blunt at
//! the end it came from and tapering where it went; one may stand in each `DRUMLIN_CELL` square
//! (kept at `DRUMLIN_CHANCE`). Eskers: long winding ridges of gravel `ESKER_HIGH` high along a
//! noise's zero lines, rounded across. Drumlins by hash with their reach in their cell (no table);
//! integers only: the WGSL twin (`gpu.wgsl`, `bl_drumlins`) gives the same heights.

use weft_sdk::noise::fixed::{self, Fields, ONE, div_floor, q4, q12, ramp};

use super::{
    DRUMLIN_AREA, DRUMLIN_CELL, DRUMLIN_CHANCE, DRUMLIN_FLOW, DRUMLIN_HIGH, DRUMLIN_LONG, DRUMLIN_NARROW, DRUMLIN_TAIL, ESKER_HIGH,
    ESKER_SIZE, ESKER_WIDTH, Here, salt,
};

/// Whether the land has the drumlins and eskers (as `glaciers::GLACIERS`).
pub static DRUMLINS: weft_sdk::Config<bool> = weft_sdk::Config::named("base:drumlins");

std::thread_local! {
    static ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

static IN_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The mod registered `DRUMLINS`: threads that never pinned it read the world's setting.
pub fn in_game() {
    IN_GAME.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether this thread's land has the drumlins and eskers (on off the game: the checks and maps).
pub fn on() -> bool {
    ON.with(|o| o.get())
        .unwrap_or_else(|| !IN_GAME.load(std::sync::atomic::Ordering::Relaxed) || DRUMLINS.get())
}

/// Pins the drumlins and eskers on or off for this thread's land.
pub fn set_on(on: bool) {
    ON.with(|o| o.set(Some(on)));
}

/// Pins this thread to the world's setting (the land's callbacks).
pub fn refresh() {
    set_on(DRUMLINS.get());
}

/// A drumlin: its middle (blocks), its half axes (blocks: the blunt end's; the tail runs
/// `DRUMLIN_TAIL` times as far; on a diagonal the axes of `dx + dz` and `dx - dz`), how it lies
/// (0 to 3: along +x, +z, and the diagonals; the tail on the positive side) and its height (Q4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Drumlin {
    pub x: i32,
    pub z: i32,
    pub long: i32,
    pub narrow: i32,
    pub lie: u32,
    pub high: i32,
}

/// The farthest a drumlin reaches from its middle along x or z (blocks).
pub const fn reach() -> i32 {
    DRUMLIN_LONG.1 * DRUMLIN_TAIL + 2
}

/// The way the ice flowed over (`x`, `z`) (blocks): one of four, the same over each
/// `DRUMLIN_FLOW` square.
pub fn flow(f: &Fields, x: i32, z: i32) -> u32 {
    let h = fixed::hash(fixed::seed32(f.seed, salt::DRUMLIN_FLOW), div_floor(x, DRUMLIN_FLOW).0, 0, div_floor(z, DRUMLIN_FLOW).0);
    (h >> 8) & 3
}

/// Cell (`cx`, `cz`)'s drumlin, if its hash keeps one (where it stands is `stands`).
pub fn drumlin(f: &Fields, cx: i32, cz: i32) -> Option<Drumlin> {
    let h = fixed::hash(fixed::seed32(f.seed, salt::DRUMLINS), cx, 0, cz);
    if (h & 4095) >= q12(DRUMLIN_CHANCE) as u32 {
        return None;
    }
    let g = fixed::fmix(h);
    let k = fixed::fmix(g);
    let margin = reach();
    let span = (DRUMLIN_CELL - 2 * margin) as u32;
    let x = cx * DRUMLIN_CELL + margin + ((h >> 12) % span) as i32;
    let z = cz * DRUMLIN_CELL + margin + (g % span) as i32;
    let mut long = DRUMLIN_LONG.0 + ((g >> 12) % (DRUMLIN_LONG.1 - DRUMLIN_LONG.0 + 1) as u32) as i32;
    let share = q12(DRUMLIN_NARROW.0) + ((((k % 4096) as i32) * (q12(DRUMLIN_NARROW.1) - q12(DRUMLIN_NARROW.0))) >> 12);
    let mut narrow = ((long * share) >> 12).max(2);
    let lie = flow(f, x, z);
    if lie >= 2 {
        long = (long * 181) >> 7;
        narrow = (narrow * 181) >> 7;
    }
    let high = q4(DRUMLIN_HIGH.0 as f64) + (((((k >> 16) % 4096) as i32) * q4((DRUMLIN_HIGH.1 - DRUMLIN_HIGH.0) as f64)) >> 12);
    Some(Drumlin { x, z, long, narrow, lie, high })
}

/// Whether drumlin `d` stands where drumlins do (`DRUMLIN_AREA` at its middle at least half).
pub fn stands(f: &Fields, d: &Drumlin) -> bool {
    DRUMLIN_AREA.value(f, d.x * 16, d.z * 16) >= q12(0.5)
}

/// What drumlin `d` adds (Q4) at column (`bx`, `bz`) (blocks): `(1 - s)^2` of its height, `s`
/// the squared distance in its oval (the tail's half stretched).
pub fn height(d: &Drumlin, bx: i32, bz: i32) -> i32 {
    let (dx, dz) = (bx - d.x, bz - d.z);
    if dx.abs() > reach() || dz.abs() > reach() {
        return 0;
    }
    let (u, v) = match d.lie {
        0 => (dx, dz),
        1 => (dz, dx),
        2 => (dx + dz, dx - dz),
        _ => (dx - dz, dx + dz),
    };
    let long = if u > 0 { d.long * DRUMLIN_TAIL } else { d.long };
    if u.abs() >= long || v.abs() >= d.narrow {
        return 0;
    }
    let s = u * u * ONE / (long * long) + v * v * ONE / (d.narrow * d.narrow);
    if s >= ONE {
        return 0;
    }
    let w = ONE - s;
    (d.high * ((w * w) >> 12)) >> 12
}

/// What the drumlins and eskers add (Q4, 0 or more) at column `h`.
pub fn add(h: &Here) -> i32 {
    if !on() {
        return 0;
    }
    let area = DRUMLIN_AREA.at(h);
    if area == 0 {
        return 0;
    }
    let (bx, bz) = (h.x >> 4, h.z >> 4);
    let (cx, cz) = (div_floor(bx, DRUMLIN_CELL).0, div_floor(bz, DRUMLIN_CELL).0);
    let hill = match drumlin(h.f, cx, cz) {
        Some(d) if stands(h.f, &d) => height(&d, bx, bz),
        _ => 0,
    };
    let n = h.f.fbm(salt::ESKERS, h.x, h.z, q4(ESKER_SIZE), 2).abs();
    let esker = if n >= q12(ESKER_WIDTH) {
        0
    } else {
        let t = ramp(n, q12(ESKER_WIDTH), 0);
        let s = (((t * t) >> 12) * (3 * ONE - 2 * t)) >> 12;
        (((s * q4(ESKER_HIGH)) >> 12) * area) >> 12
    };
    hill.max(esker)
}
