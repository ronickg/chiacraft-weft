//! Atolls (`notes/LAND_WONDERS.md`, step 12): rings of low coral islands round a shallow lagoon,
//! far out in the warm deep sea, as the Maldives' and the Tuamotus': one may stand in each
//! `ATOLL_CELL` square (kept at `ATOLL_CHANCE`), `ATOLL_RADIUS` blocks to the ring's outer edge,
//! the ring `ATOLL_RING` wide a block over the sea, cut by channels where a noise is high, the
//! lagoon's floor `ATOLL_LAGOON` under the sea (the reefs' lagoon rule colours it), the reef's
//! slope falling `ATOLL_SLOPE` blocks out to the deep floor. Its whole reach stays in its cell,
//! so a column asks its own cell, by its hash: no table. Distances are compared squared (no
//! square roots), so integers only: the WGSL twin (`gpu.wgsl`, `bl_atoll`) gives the same heights.

use weft_sdk::noise::fixed::{self, Fields, ONE, div_floor, q4, q12};

use super::{
    ATOLL_AREA, ATOLL_CELL, ATOLL_CHANCE, ATOLL_CHANNEL, ATOLL_CHANNEL_SIZE, ATOLL_CHANNELS, ATOLL_LAGOON, ATOLL_RADIUS, ATOLL_RING,
    ATOLL_SLOPE, Here, salt,
};
use crate::SEA;

/// Whether the land has the atolls (as `glaciers::GLACIERS`).
pub static ATOLLS: weft_sdk::Config<bool> = weft_sdk::Config::named("base:atolls");

std::thread_local! {
    static ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

static IN_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The mod registered `ATOLLS`: threads that never pinned it read the world's setting.
pub fn in_game() {
    IN_GAME.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether this thread's land has the atolls (on off the game: the checks and maps).
pub fn on() -> bool {
    ON.with(|o| o.get())
        .unwrap_or_else(|| !IN_GAME.load(std::sync::atomic::Ordering::Relaxed) || ATOLLS.get())
}

/// Pins the atolls on or off for this thread's land.
pub fn set_on(on: bool) {
    ON.with(|o| o.set(Some(on)));
}

/// Pins this thread to the world's setting (the land's callbacks).
pub fn refresh() {
    set_on(ATOLLS.get());
}

/// An atoll: its middle (blocks) and the radius of its ring's outer edge (blocks).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Atoll {
    pub x: i32,
    pub z: i32,
    pub radius: i32,
}

/// Cell (`cx`, `cz`)'s atoll, if its hash keeps one (where it stands is `stands`).
pub fn atoll(f: &Fields, cx: i32, cz: i32) -> Option<Atoll> {
    let h = fixed::hash(fixed::seed32(f.seed, salt::ATOLLS), cx, 0, cz);
    if (h & 4095) >= q12(ATOLL_CHANCE) as u32 {
        return None;
    }
    let g = fixed::fmix(h);
    let margin = ATOLL_RADIUS.1 + ATOLL_SLOPE + 2;
    let span = (ATOLL_CELL - 2 * margin) as u32;
    let x = cx * ATOLL_CELL + margin + ((h >> 12) % span) as i32;
    let z = cz * ATOLL_CELL + margin + (g % span) as i32;
    let radius = ATOLL_RADIUS.0 + ((g >> 12) % (ATOLL_RADIUS.1 - ATOLL_RADIUS.0 + 1) as u32) as i32;
    Some(Atoll { x, z, radius })
}

/// Whether atoll `a` stands where atolls do (`ATOLL_AREA` at its middle at least half).
pub fn stands(f: &Fields, a: &Atoll) -> bool {
    ATOLL_AREA.value(f, a.x * 16, a.z * 16) >= q12(0.5)
}

/// What the atolls change (Q4) at column `h` whose ground is `ground` (Q4): its cell's atoll's
/// lagoon floor, ring or reef slope, as the ground's difference to it.
pub fn add(h: &Here, ground: impl FnOnce() -> i32) -> i32 {
    if !on() {
        return 0;
    }
    let (bx, bz) = (h.x >> 4, h.z >> 4);
    let (cx, cz) = (div_floor(bx, ATOLL_CELL).0, div_floor(bz, ATOLL_CELL).0);
    let Some(a) = atoll(h.f, cx, cz) else { return 0 };
    let d2 = (bx - a.x) * (bx - a.x) + (bz - a.z) * (bz - a.z);
    let (inner, outer, foot) = (a.radius - ATOLL_RING, a.radius, a.radius + ATOLL_SLOPE);
    if d2 > foot * foot || !stands(h.f, &a) {
        return 0;
    }
    let ground = ground();
    if d2 <= inner * inner {
        return q4((SEA - ATOLL_LAGOON) as f64) - ground;
    }
    if d2 <= outer * outer {
        let n =
            h.f.fbm(salt::ATOLL_CHANNELS, h.x, h.z, q4(ATOLL_CHANNEL_SIZE), 1);
        let top = if n > q12(ATOLL_CHANNELS) { SEA - ATOLL_CHANNEL } else { SEA + 1 };
        return top * 16 - ground;
    }
    // The reef's slope: from 2 under the sea at the ring down to the floor at its foot, by the
    // squared distance's share of the way.
    let t = (d2 - outer * outer) * ONE / (foot * foot - outer * outer);
    let rim = q4((SEA - 2) as f64);
    ((rim - ground) * (ONE - t)) >> 12
}
