//! Star dunes (`notes/LAND_WONDERS.md`, step 17): the great pyramid dunes of the sand seas, as the
//! Sahara's ergs and Namib's: in patches of the hot, dry land's dunes (`STAR_AREA`), one may stand
//! in each `STAR_CELL` square (kept at `STAR_CHANCE`): a peak `STAR_HIGH` of its foot's radius
//! high (128ths), its slopes concave (`(1 - r/R)^2`), and four sharp-crested arms running out
//! from it along x and z or the diagonals, each `STAR_ARM` (128ths) of the foot's radius long,
//! narrowing to their tips. Distances by the octagon (`max + 0.414 min`): no square root. The
//! slopes stay under sand's angle (`STAR_HIGH` 0.28 at most: under 0.62 rise over run), so they
//! keep their sand. By hash with their reach in their cell (no table), integers only: the WGSL
//! twin (`gpu.wgsl`, `bl_star_dune`) gives the same heights.

use weft_sdk::noise::fixed::{self, ONE, div_floor, q4, q12};

use super::{Here, STAR_AREA, STAR_ARM, STAR_CELL, STAR_CHANCE, STAR_HIGH, STAR_RADIUS, salt};

/// Whether the land has the star dunes (as `glaciers::GLACIERS`).
pub static STAR_DUNES: weft_sdk::Config<bool> = weft_sdk::Config::named("base:star_dunes");

std::thread_local! {
    static ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

static IN_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The mod registered `STAR_DUNES`: threads that never pinned it read the world's setting.
pub fn in_game() {
    IN_GAME.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether this thread's land has the star dunes (on off the game: the checks and maps).
pub fn on() -> bool {
    ON.with(|o| o.get())
        .unwrap_or_else(|| !IN_GAME.load(std::sync::atomic::Ordering::Relaxed) || STAR_DUNES.get())
}

/// Pins the star dunes on or off for this thread's land.
pub fn set_on(on: bool) {
    ON.with(|o| o.set(Some(on)));
}

/// Pins this thread to the world's setting (the land's callbacks).
pub fn refresh() {
    set_on(STAR_DUNES.get());
}

/// A star dune: its peak (blocks), its foot's radius (blocks; on a diagonal in `dx + dz` units),
/// whether it lies on the diagonals, its four arms' lengths (blocks, the same units: +u, -u, +v,
/// -v) and its height (Q4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StarDune {
    pub x: i32,
    pub z: i32,
    pub radius: i32,
    pub diagonal: bool,
    pub arms: [i32; 4],
    pub high: i32,
}

/// The farthest a star dune reaches from its peak along x or z (blocks).
pub const fn reach() -> i32 {
    STAR_RADIUS.1 * STAR_ARM.1 / 128 + 2
}

/// Cell (`cx`, `cz`)'s star dune, if its hash keeps one (where it stands is `stands`).
pub fn star_dune(f: &weft_sdk::noise::fixed::Fields, cx: i32, cz: i32) -> Option<StarDune> {
    let h = fixed::hash(fixed::seed32(f.seed, salt::STAR_DUNES), cx, 0, cz);
    if (h & 4095) >= q12(STAR_CHANCE) as u32 {
        return None;
    }
    let g = fixed::fmix(h);
    let k = fixed::fmix(g);
    let margin = reach();
    let span = (STAR_CELL - 2 * margin) as u32;
    let x = cx * STAR_CELL + margin + ((h >> 12) % span) as i32;
    let z = cz * STAR_CELL + margin + (g % span) as i32;
    let mut radius = STAR_RADIUS.0 + ((g >> 12) % (STAR_RADIUS.1 - STAR_RADIUS.0 + 1) as u32) as i32;
    let high =
        q4(radius as f64) * STAR_HIGH.0 / 128 + ((((k % 4096) as i32) * (q4(radius as f64) * (STAR_HIGH.1 - STAR_HIGH.0) / 128)) >> 12);
    let diagonal = (k >> 12) & 1 == 1;
    if diagonal {
        radius = (radius * 181) >> 7;
    }
    let mut arms = [0; 4];
    for (i, arm) in arms.iter_mut().enumerate() {
        let share = STAR_ARM.0 + ((k >> (13 + 4 * i)) & 15) as i32 * (STAR_ARM.1 - STAR_ARM.0) / 15;
        *arm = radius * share / 128;
    }
    Some(StarDune { x, z, radius, diagonal, arms, high })
}

/// Whether star dune `d` stands in a sand sea (`STAR_AREA` at its peak at least half).
pub fn stands(f: &weft_sdk::noise::fixed::Fields, d: &StarDune) -> bool {
    STAR_AREA.value(f, d.x * 16, d.z * 16) >= q12(0.5)
}

/// What star dune `d` adds (Q4) at column (`bx`, `bz`) (blocks): the higher of its peak's cone and
/// the arm nearest.
pub fn height(d: &StarDune, bx: i32, bz: i32) -> i32 {
    let (dx, dz) = (bx - d.x, bz - d.z);
    if dx.abs() > reach() || dz.abs() > reach() {
        return 0;
    }
    let (u, v) = if d.diagonal { (dx + dz, dx - dz) } else { (dx, dz) };
    let (a, b) = (u.abs(), v.abs());
    let r = a.max(b) + ((a.min(b) * 53) >> 7);
    let mut out = 0;
    if r < d.radius {
        let c = ONE - r * ONE / d.radius;
        out = (d.high * ((c * c) >> 12)) >> 12;
    }
    // The arm nearest: along the axis the column lies most toward, `across` from its crest.
    let (along, across, arm) = if a >= b { (a, b, d.arms[(u < 0) as usize]) } else { (b, a, d.arms[2 + (v < 0) as usize]) };
    if along < arm {
        let t = ONE - along * ONE / arm;
        let width = ((d.radius * 58) >> 7) * t / ONE + 4;
        if across < width {
            let s = ONE - across * ONE / width;
            let crest = (d.high * ((t * t) >> 12)) >> 12;
            out = out.max((crest * s) >> 12);
        }
    }
    out
}

/// What the star dunes add (Q4, 0 or more) at column `h`.
pub fn add(h: &Here) -> i32 {
    if !on() {
        return 0;
    }
    let (bx, bz) = (h.x >> 4, h.z >> 4);
    let (cx, cz) = (div_floor(bx, STAR_CELL).0, div_floor(bz, STAR_CELL).0);
    match star_dune(h.f, cx, cz) {
        Some(d) if stands(h.f, &d) => height(&d, bx, bz),
        _ => 0,
    }
}
