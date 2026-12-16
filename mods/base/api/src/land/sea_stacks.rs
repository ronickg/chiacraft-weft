//! Sea stacks (`notes/LAND_WONDERS.md`, step 10): rock pillars standing alone in the shallows off
//! the cliffy coasts, as the Twelve Apostles, the Old Man of Hoy and Reynisdrangar: sheer sides
//! from the sea floor, a rounded top `STACK_LOW` to `STACK_HIGH` blocks over the sea (grass on it,
//! the land's own rules). One may stand in each `STACK_CELL` square, kept at `STACK_CHANCE`, its
//! middle far enough in that it never crosses its cell, so a column asks its own cell only, by its
//! hash: no table. Integers only: the WGSL twin (`gpu.wgsl`, `bl_sea_stack`) gives the same heights.

use weft_sdk::noise::fixed::{self, Fields, div_floor, q12};

use super::{Here, STACK_AREA, STACK_CAP, STACK_CELL, STACK_CHANCE, STACK_HIGH, STACK_LOW, STACK_RADIUS, salt};
use crate::SEA;

/// Whether the land has the sea stacks (as `glaciers::GLACIERS`).
pub static SEA_STACKS: weft_sdk::Config<bool> = weft_sdk::Config::named("base:sea_stacks");

std::thread_local! {
    static ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

static IN_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The mod registered `SEA_STACKS`: threads that never pinned it read the world's setting.
pub fn in_game() {
    IN_GAME.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether this thread's land has the sea stacks (on off the game: the checks and maps).
pub fn on() -> bool {
    ON.with(|o| o.get())
        .unwrap_or_else(|| !IN_GAME.load(std::sync::atomic::Ordering::Relaxed) || SEA_STACKS.get())
}

/// Pins the sea stacks on or off for this thread's land.
pub fn set_on(on: bool) {
    ON.with(|o| o.set(Some(on)));
}

/// Pins this thread to the world's setting (the land's callbacks).
pub fn refresh() {
    set_on(SEA_STACKS.get());
}

/// A sea stack: its middle (blocks), radius (blocks) and top (y of its highest block).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stack {
    pub x: i32,
    pub z: i32,
    pub radius: i32,
    pub top: i32,
}

/// Cell (`cx`, `cz`)'s stack, if its hash keeps one (where it stands is `stands`).
pub fn stack(f: &Fields, cx: i32, cz: i32) -> Option<Stack> {
    let h = fixed::hash(fixed::seed32(f.seed, salt::SEA_STACKS), cx, 0, cz);
    if (h & 4095) >= q12(STACK_CHANCE) as u32 {
        return None;
    }
    let g = fixed::fmix(h);
    let margin = STACK_RADIUS.1 + 1;
    let span = (STACK_CELL - 2 * margin) as u32;
    let x = cx * STACK_CELL + margin + ((h >> 12) % span) as i32;
    let z = cz * STACK_CELL + margin + (g % span) as i32;
    let radius = STACK_RADIUS.0 + ((g >> 12) % (STACK_RADIUS.1 - STACK_RADIUS.0 + 1) as u32) as i32;
    let top = SEA + STACK_LOW + ((g >> 20) % (STACK_HIGH - STACK_LOW + 1) as u32) as i32;
    Some(Stack { x, z, radius, top })
}

/// Whether stack `s` stands where stacks do (`STACK_AREA` at its middle at least half).
pub fn stands(f: &Fields, s: &Stack) -> bool {
    STACK_AREA.value(f, s.x * 16, s.z * 16) >= q12(0.5)
}

/// What the sea stacks add (Q4, 0 or more) at column `h` whose ground is `ground` (Q4).
pub fn add(h: &Here, ground: impl FnOnce() -> i32) -> i32 {
    if !on() {
        return 0;
    }
    let (bx, bz) = (h.x >> 4, h.z >> 4);
    let (cx, cz) = (div_floor(bx, STACK_CELL).0, div_floor(bz, STACK_CELL).0);
    // Most columns are in a cell with none (its hash), or outside its radius.
    let Some(s) = stack(h.f, cx, cz) else { return 0 };
    let d2 = (bx - s.x) * (bx - s.x) + (bz - s.z) * (bz - s.z);
    if d2 > s.radius * s.radius || !stands(h.f, &s) {
        return 0;
    }
    let cap = d2 * STACK_CAP / (s.radius * s.radius);
    ((s.top - cap) * 16 - ground()).max(0)
}

/// The sea stacks whose middles are within `r` blocks of (`x`, `z`) (blocks).
pub fn near(f: &Fields, x: i32, z: i32, r: i32) -> Vec<Stack> {
    let mut out = Vec::new();
    for cz in div_floor(z - r, STACK_CELL).0..=div_floor(z + r, STACK_CELL).0 {
        for cx in div_floor(x - r, STACK_CELL).0..=div_floor(x + r, STACK_CELL).0 {
            if let Some(s) = stack(f, cx, cz)
                && stands(f, &s)
                && (s.x - x).abs() <= r
                && (s.z - z).abs() <= r
            {
                out.push(s);
            }
        }
    }
    out
}
