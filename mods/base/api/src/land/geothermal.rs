//! Geothermal basins (`notes/LAND_WONDERS.md`, step 2): round the volcanic province's edge, flats
//! of white sinter with vents in them: geysers on sinter cones, hot pools ringed by orange and
//! yellow mats (Grand Prismatic from the air), fumaroles and mud pots.
//!
//! Like the volcanoes, the basins and vents are the engine's own `fixed::site` points, so the
//! surface fields (`GEO_FIELD`, `VENT_FIELD`, read by the biome rules) colour the very spots the
//! decoration (`mods/base/src/volcanoes.rs`) builds its cones and pools on and the client steams
//! from. They change no height: a vent's cone or pool is a few blocks, nothing from the air, so the
//! far view needs only their colours, which are rule surface.

use std::cell::RefCell;

use rustc_hash::FxHashMap as HashMap;
use weft_sdk::noise::fixed::{self, ONE, div_floor, q4, q12};

use super::{GEO_AREA, GEO_CHANCE, GEO_KEEP, GEO_RADIUS, GEO_SPACING, VENT_CHANCE, VENT_KINDS, VENT_RADIUS, VENT_SPACING, salt};

/// Whether this thread's land has the basins (as `volcanoes::on`).
pub static GEOTHERMAL: weft_sdk::Config<bool> = weft_sdk::Config::named("base:geothermal");

static IN_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

std::thread_local! {
    static ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    static BASINS: RefCell<HashMap<(u64, i32, i32), Option<Basin>>> = RefCell::new(HashMap::default());
}

/// The mod registered `GEOTHERMAL`: threads that never pinned it read the world's setting.
pub fn in_game() {
    IN_GAME.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether this thread's land has the basins (on off the game: the checks and maps).
pub fn on() -> bool {
    ON.with(|o| o.get())
        .unwrap_or_else(|| !IN_GAME.load(std::sync::atomic::Ordering::Relaxed) || GEOTHERMAL.get())
}

/// Pins the basins on or off for this thread.
pub fn set_on(on: bool) {
    ON.with(|o| o.set(Some(on)));
}

/// A vent's kinds (`VENT_KINDS` their shares, in this order).
pub const GEYSER: i32 = 0;
pub const POOL: i32 = 1;
pub const FUMAROLE: i32 = 2;
pub const MUD_POT: i32 = 3;

/// A basin: its middle and foot (blocks).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Basin {
    pub x: i32,
    pub z: i32,
    pub foot: i32,
}

/// A vent: its middle, radius (blocks; the field's foot), kind, and its hash (the client's
/// eruption timing).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Vent {
    pub x: i32,
    pub z: i32,
    pub radius: i32,
    pub kind: i32,
    pub hash: u32,
}

/// The site of cell (`cx`, `cz`) on a grid of `spacing` blocks as `fixed::site` places it (with
/// `chance` and `radius`): its middle and radius (blocks) and its second hash.
pub(super) fn point(seed: u32, cx: i32, cz: i32, spacing: f64, chance: f64, radius: f64) -> Option<(i32, i32, i32, u32)> {
    let sp = q4(spacing).clamp(16, 512 * 16);
    let h = fixed::hash(seed, cx, 0, cz);
    let h2 = fixed::fmix(h);
    if (h & 4095) as i32 > q12(chance) {
        return None;
    }
    let r = ((q4(radius).clamp(16, 512 * 16) * (2048 + ((h >> 12) & 4095) as i32)) >> 12) >> 4;
    let px = (cx * sp + (((h2 & 4095) as i32 * sp) >> 12)) >> 4;
    let pz = (cz * sp + ((((h2 >> 12) & 4095) as i32 * sp) >> 12)) >> 4;
    Some((px, pz, r, h2))
}

/// Cell (`cx`, `cz`)'s basin, if it has one: where the band at the province's edge holds whole at
/// its middle and round it.
pub fn basin(f: &fixed::Fields, cx: i32, cz: i32) -> Option<Basin> {
    let key = (f.seed, cx, cz);
    if let Some(hit) = BASINS.with(|c| c.borrow().get(&key).copied()) {
        return hit;
    }
    let seed = fixed::seed32(f.seed, salt::GEOTHERMAL);
    let site = point(seed, cx, cz, GEO_SPACING, GEO_CHANCE, GEO_RADIUS).and_then(|(x, z, r, _)| {
        let foot = r * 5793 / 4096;
        let reach = foot * 7 / 10;
        [(0, 0), (reach, 0), (-reach, 0), (0, reach), (0, -reach)]
            .iter()
            .all(|&(dx, dz)| GEO_AREA.value(f, (x + dx) * 16, (z + dz) * 16) >= ONE)
            .then_some(Basin { x, z, foot })
    });
    BASINS.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 4096 {
            c.clear();
        }
        c.insert(key, site);
    });
    site
}

/// The basins whose middles are within `r` blocks of (`x`, `z`) (blocks).
pub fn basins_near(f: &fixed::Fields, x: i32, z: i32, r: i32) -> Vec<Basin> {
    if !on() {
        return Vec::new();
    }
    let sp = GEO_SPACING as i32;
    let mut out = Vec::new();
    for cz in div_floor(z - r, sp).0..=div_floor(z + r, sp).0 {
        for cx in div_floor(x - r, sp).0..=div_floor(x + r, sp).0 {
            if let Some(b) = basin(f, cx, cz)
                && (b.x - x).abs() <= r
                && (b.z - z).abs() <= r
            {
                out.push(b);
            }
        }
    }
    out
}

/// `GEO_FIELD` at a basin's own (unmasked) 1 - s^2 at (`x`, `z`) (blocks), Q12.
fn strength(b: &Basin, x: i32, z: i32) -> i32 {
    let (dx, dz) = ((x - b.x) as i64, (z - b.z) as i64);
    let f2 = (b.foot as i64 * b.foot as i64).max(1);
    (ONE as i64 - (dx * dx + dz * dz) * ONE as i64 / f2).max(0) as i32
}

/// The vents in the square from (`x0`, `z0`) to (`x1`, `z1`) (blocks, inclusive): the vent sites
/// inside a basin where its field is `GEO_KEEP` or more (the rules' vent bands start there).
pub fn vents_in(f: &fixed::Fields, x0: i32, z0: i32, x1: i32, z1: i32) -> Vec<Vent> {
    let mut out = Vec::new();
    if !on() {
        return out;
    }
    let (mx, mz) = ((x0 + x1) / 2, (z0 + z1) / 2);
    let half = (x1 - x0).max(z1 - z0) / 2;
    let basins = basins_near(f, mx, mz, half + GEO_RADIUS as i32 * 2 + 8);
    if basins.is_empty() {
        return out;
    }
    let seed = fixed::seed32(f.seed, salt::VENTS);
    let sp = VENT_SPACING as i32;
    for cz in div_floor(z0, sp).0 - 1..=div_floor(z1, sp).0 + 1 {
        for cx in div_floor(x0, sp).0 - 1..=div_floor(x1, sp).0 + 1 {
            let Some((x, z, r, h2)) = point(seed, cx, cz, VENT_SPACING, VENT_CHANCE, VENT_RADIUS) else { continue };
            if x < x0 || x > x1 || z < z0 || z > z1 {
                continue;
            }
            if !basins.iter().any(|b| strength(b, x, z) >= q12(GEO_KEEP)) {
                continue;
            }
            let roll = (fixed::fmix(h2 ^ 0x6E57) & 4095) as i32;
            let mut kind = 0;
            let mut acc = 0;
            for (k, share) in VENT_KINDS.iter().enumerate() {
                acc += q12(*share);
                if roll < acc {
                    kind = k as i32;
                    break;
                }
                kind = k as i32;
            }
            out.push(Vent { x, z, radius: (r * 5793 / 4096).max(1), kind, hash: h2 });
        }
    }
    out
}
