// SPDX-License-Identifier: MPL-2.0
//
// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy
// of the MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.
//
// The method is Rune Skovbo Johansen's "Fast and Gorgeous Erosion Filter" (runevision, 2026,
// MPL-2.0: https://blog.runevision.com/2026/03/fast-and-gorgeous-erosion-filter.html) and its
// Phacelle noise (https://blog.runevision.com/2026/01/phacelle-cheap-directional-noise.html),
// written again here in integers for chiacraft (terrain-wins, 12-02), after Luke Mitchell's C#
// port (github.com/lpmitchell/AdvancedTerrainErosion, MPL-2.0). Our changes: fixed point, with an
// integer sine and a cubic bell for the cells' weights in place of exp, so the GPU twin
// (`erosion.wgsl`) gives the same integers; the cells' pivots from our
// integer hash; no altitude fade target or height offset (the gullies average out, so the snow
// line, treeline and rivers stay where they were), only a fade toward the sea; the base slope
// from the ranges' and hills' first octaves by finite differences, the ridges rounded at the
// crest.

//! An erosion filter per column (`reports/terrain-2026-12-02.md`, quick win 4): gullies run down
//! the hills' and mountains' slopes, each octave's smaller ones down the sides of the last's, so
//! they branch, and fade out where the ground is level (peaks, ridges' crests, valley floors).
//! Integers only: `erode` gives the same on every machine, and a WGSL twin can match it.

use super::*;

/// The first octave's gullies `EROSION_WAVE` blocks apart, each octave's half as far.
pub const EROSION_WAVE: f64 = 48.0;
pub const EROSION_OCTAVES: u32 = 3;
/// How steep a gully's sides are (rise over run), so its depth grows with its width.
pub const EROSION_SLOPE: f64 = 0.6;
/// The base slope (rise over run) where the gullies are whole; under it they fade to none on
/// level ground.
pub const EROSION_FULL_SLOPE: f64 = 0.5;
/// How sharply an octave's gullies fade where the last octave's are level (Runevision's onset).
pub const EROSION_ONSET: f64 = 1.25;
/// The slope the base is taken to have, for the gullies' direction (Runevision's assumed slope).
pub const EROSION_ASSUMED: f64 = 0.7;
/// Stripes weaker than this are left as they are (Runevision's normalization 0.5).
pub const EROSION_NORMALIZATION: f64 = 0.5;
/// The cells are this share of the gullies' spacing (Runevision's cell scale).
pub const EROSION_CELL: f64 = 0.7;
/// The base slope is read `EROSION_REACH` blocks either way.
pub const EROSION_REACH: f64 = 4.0;
/// The heights (blocks) over which the erosion fades in above the sea.
pub const EROSION_SHORE: (f64, f64) = (SEA as f64 + 1.0, SEA as f64 + 8.0);
/// Where the gullies cut (Manager, 12-02: keep the foothills walkable), as the ranges' band
/// (`MOUNTAINS_AREA`'s band, read through `MOUNTAINS_RISE`, which squares it): none up to the
/// first, all from the second, a smoothstep between. The walkable flanks (area 0.1 to 0.45,
/// `foothills_are_walkable`, as many 2-block faces as without erosion) and the plain hills keep
/// their lines; the high slopes and spines take the gullies (a sixth of the area they cut before,
/// all of the spines').
pub const EROSION_RANGES: (f64, f64) = (0.5, 0.75);
/// How round the ranges' crests are for the base slope (Q12 of the ridge noise).
const CREST: i64 = 1229;
/// Octaves of the ranges' and hills' noise the base slope is read from.
pub const EROSION_RELIEF_OCTAVES: u32 = 2;
pub const SALT: u64 = 0xE205;

/// The world's erosion setting (`base:erosion`, a world setting, on by default since 12-03: its GPU
/// twin gives 0 differences under `core:terrain_check`, and two near-loading pairs on the 5090 found
/// no cost past noise). Read through `refresh`
/// by the land's callbacks, since only a mod's own threads can read a setting.
///
/// Named with its mod: the animals mod's Cretaceous runs these land callbacks too, where a bare
/// "erosion" meant `animals:erosion`, which no mod has (14 "no config named" errors a start, and
/// the Cretaceous's land read it as off).
pub static EROSION: weft_sdk::Config<bool> = weft_sdk::Config::named("base:erosion");

std::thread_local! {
    /// This thread's pinned answer (`set_on`, `refresh`), or `None`: follow the world's setting.
    static ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Set once the mod registers the setting (`in_game`): settings can be read from then on.
static IN_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The mod registered `EROSION` (in the game, not a check): a thread that never pinned the
/// erosion (a command, an event, ruins and waystones placing themselves on `land::height`) reads
/// the world's setting, so it finds the same ground the chunks have.
pub fn in_game() {
    IN_GAME.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether this thread's land has the erosion: its pinned answer (`refresh` in the land's
/// callbacks, or `set_on` off the game: the checks, sheets and maps), else the world's setting in
/// the game, else none.
pub fn on() -> bool {
    ON.with(|o| o.get())
        .unwrap_or_else(|| IN_GAME.load(std::sync::atomic::Ordering::Relaxed) && EROSION.get())
}

/// Pins the erosion on or off for this thread's land.
pub fn set_on(on: bool) {
    ON.with(|o| o.set(Some(on)));
}

/// This thread's erosion from the world's setting: the land's callbacks call it first.
pub fn refresh() {
    set_on(EROSION.get());
}

fn isqrt(v: i64) -> i64 {
    if v <= 0 {
        return 0;
    }
    let mut r = (v as f64).sqrt() as i64;
    while r * r > v {
        r -= 1;
    }
    while (r + 1) * (r + 1) <= v {
        r += 1;
    }
    r
}

/// 1 - (1 - t)^2, `t` held to 0..1 (Q12).
fn ease_out(t: i64) -> i64 {
    let v = ONE as i64 - t.clamp(0, ONE as i64);
    ONE as i64 - ((v * v) >> 12)
}

/// 1 - (1 - t)^1.5 (Q12).
fn pow_inv(t: i64) -> i64 {
    let u = ONE as i64 - t.clamp(0, ONE as i64);
    ONE as i64 - ((u * isqrt(u << 12)) >> 12)
}

/// A unit vector along (`x`, `z`) (Q12), along +x for none.
fn unit(x: i64, z: i64) -> (i64, i64) {
    let l = isqrt(x * x + z * z);
    if l == 0 { (ONE as i64, 0) } else { (x * ONE as i64 / l, z * ONE as i64 / l) }
}

/// sin of `p` turns (Q12), a whole turn 4096: the parabola 4x(1 - |x|) and one refinement
/// (within 0.001 of sine), in integers a 32-bit twin repeats.
fn sin_turns(p: i64) -> i64 {
    // To -half..half a turn.
    let p = (p + ONE as i64 / 2).rem_euclid(ONE as i64) - ONE as i64 / 2;
    let y = p * (ONE as i64 / 2 - p.abs()) / 256;
    y + ((922 * (((y * y.abs()) >> 12) - y)) >> 12)
}

/// A cell's weight at `d2` (cell widths squared, Q12) from its pivot: (1 - d2 / 2.25)^3, a bell
/// close to Runevision's exp(-2 d^2) that ends at 1.5 cells.
fn bell(d2: i64) -> i64 {
    let t = ONE as i64 - d2 * ONE as i64 / REACH;
    if t <= 0 {
        return 0;
    }
    (((t * t) >> 12) * t) >> 12
}

/// A cell's reach (cell widths squared, Q12).
const REACH: i64 = 9216;

/// Per octave: its seed, its cell (`ix`, `iz`) and the 4 x 4 cells' hashes from there.
type Cells = [(u32, i64, i64, [u32; 16]); EROSION_OCTAVES as usize];

std::thread_local! {
    /// The last 4 x 4 cells' hashes per octave (`cell_hashes`): neighbouring columns share
    /// their cells (the first octave's are 34 blocks across), so a batch hashes each once.
    static CELLS: std::cell::RefCell<Cells> =
        const { std::cell::RefCell::new([(0, i64::MIN, 0, [0; 16]); EROSION_OCTAVES as usize]) };
}

/// The hashes of the 4 x 4 cells from (`ix - 1`, `iz - 1`) for `seed`, as `phacelle` reads them
/// (row by row), kept for octave `o` while its seed and cell stay the same.
fn cell_hashes(o: u32, seed: u32, ix: i64, iz: i64) -> [u32; 16] {
    CELLS.with(|c| {
        let mut c = c.borrow_mut();
        let e = &mut c[o as usize];
        if e.0 != seed || e.1 != ix || e.2 != iz {
            let mut h = [0u32; 16];
            for j in -1..=2i64 {
                for i in -1..=2i64 {
                    h[((j + 1) * 4 + i + 1) as usize] = fixed::hash(seed, (ix + i) as i32, 0, (iz + j) as i32);
                }
            }
            *e = (seed, ix, iz, h);
        }
        e.3
    })
}

/// Phacelle noise of octave `o` at (`x`, `z`) (Q4): stripes along `dir` (unit, Q12) `wave` (Q4)
/// apart, from 4 x 4 cells (`cell`, Q4) each with its pivot somewhere in it, their (cos, sin)
/// blended by nearness and partly normalized. (cos, sin), Q12.
fn phacelle(o: u32, seed: u32, x: i32, z: i32, cell: i64, dir: (i64, i64)) -> (i64, i64) {
    // The cell and the place in it (Q12), in steps a 32-bit twin can take.
    let (ix, iz) = ((x as i64).div_euclid(cell), (z as i64).div_euclid(cell));
    let (fx, fz) = ((x as i64 - ix * cell) * ONE as i64 / cell, (z as i64 - iz * cell) * ONE as i64 / cell);
    let perp = (-dir.1, dir.0);
    // Stripes `1 / EROSION_CELL` cells apart: turns per cell.
    let turns = (EROSION_CELL * ONE as f64).round() as i64;
    let hashes = cell_hashes(o, seed, ix, iz);
    let (mut c, mut s, mut w_sum) = (0i64, 0i64, 0i64);
    for j in -1..=2i64 {
        for i in -1..=2i64 {
            let h = hashes[((j + 1) * 4 + i + 1) as usize];
            let (rx, rz) = ((h & 0xFFF) as i64 - 2048, ((h >> 12) & 0xFFF) as i64 - 2048);
            let (vx, vz) = (fx - i * ONE as i64 - rx, fz - j * ONE as i64 - rz);
            let w = bell((vx * vx + vz * vz) >> 12);
            if w == 0 {
                continue;
            }
            // A quarter turn on: the stripe's crest (cos 1) is not at the pivot.
            let phase = (((vx * perp.0 + vz * perp.1) >> 12) * turns) >> 12;
            c += sin_turns(phase + ONE as i64 / 2) * w;
            s += sin_turns(phase + ONE as i64 / 4) * w;
            w_sum += w;
        }
    }
    if w_sum == 0 {
        return (0, 0);
    }
    let (c, s) = (c / w_sum, s / w_sum);
    let floor = ONE as i64 - (EROSION_NORMALIZATION * ONE as f64) as i64;
    let m = isqrt(c * c + s * s).max(floor);
    (c * ONE as i64 / m, s * ONE as i64 / m)
}

/// The first octave's depth (Q4): the gully's slope times its width over a turn.
fn depth0() -> i32 {
    q4(EROSION_SLOPE * EROSION_WAVE / std::f64::consts::TAU)
}

/// The big slopes the gullies run down (Q4) at (`x`, `z`) (Q4): the ranges' ridges at the middle's
/// rise `rise` and the hills at `hills` (Q4, both masks), as `base_ground` adds them but with only
/// their first `EROSION_RELIEF_OCTAVES` octaves and without the ranges' rough detail: the gullies
/// follow the land's lie, not its bumps (and it is a third of the noise).
fn relief(f: &Fields, x: i32, z: i32, rise: i32, hills: i32) -> i32 {
    let o = EROSION_RELIEF_OCTAVES;
    let mut v = 0;
    if rise > 0 {
        // The ridge's |n| made smooth at the crest (sqrt(n^2 + e^2)): its slope passes through
        // nothing there, so the gullies fade on the crest instead of turning round on its edge.
        let n = f.fbm(fixed::salt::MOUNTAINS, x, z, q4(MOUNTAINS.1), o) * 2;
        let r = ONE - (isqrt(n as i64 * n as i64 + CREST * CREST) as i32).min(ONE);
        v += (((r * r) >> 12) * ((q4(MOUNTAINS.0) * rise) >> 12)) >> 12;
    }
    if hills > 0 {
        v += (f.fbm(fixed::salt::HILLS, x, z, q4(HILLS.1), o) * hills) >> 12;
    }
    v
}

/// The height (Q4) the erosion adds at column `h` (Q4 position) over ground `under` (Q4, the
/// ground before it: `base_ground` less the erosion, asked only where it may cut): gullies on the
/// hills' and the ranges' slopes, none on level ground or where neither stands, faded out toward
/// the sea (`EROSION_SHORE`), so coasts and sea floors keep their lines.
pub fn erode(h: &Here, under: impl FnOnce() -> i32) -> i32 {
    if !on() {
        return 0;
    }
    let rise = h.rise();
    let ranges = ranges_fade(rise);
    if ranges == 0 {
        return 0;
    }
    let hills = ((h.hills_area() as i64 * q4(HILLS.0 * COAST_CALM) as i64
        + h.hills_inland() as i64 * q4(HILLS.0 * (1.0 - COAST_CALM)) as i64)
        >> 12) as i32;
    if rise == 0 && hills == 0 {
        return 0;
    }
    let (f, x, z) = (h.f, h.x, h.z);
    let d = q4(EROSION_REACH);
    let r = |dx: i32, dz: i32| relief(f, x + dx, z + dz, rise, hills);
    // Rise over run, Q12, held to 4 (so its square fits 32 bits in the twin).
    let most = 4 * ONE as i64;
    let gx = ((r(d, 0) - r(-d, 0)) as i64 * ONE as i64 / (2 * d as i64)).clamp(-most, most);
    let gz = ((r(0, d) - r(0, -d)) as i64 * ONE as i64 / (2 * d as i64)).clamp(-most, most);
    let slope = isqrt(gx * gx + gz * gz);
    let shore = ramp(under(), q4(EROSION_SHORE.0), q4(EROSION_SHORE.1)) as i64;
    let mut mask = (((ease_out(slope * ONE as i64 / q12(EROSION_FULL_SLOPE) as i64) * shore) >> 12) * ranges) >> 12;
    if mask == 0 {
        return 0;
    }
    let assumed = q12(EROSION_ASSUMED) as i64;
    let (ux, uz) = unit(gx, gz);
    let (mut sx, mut sz) = ((ux * assumed) >> 12, (uz * assumed) >> 12);
    let gully = q12(EROSION_SLOPE) as i64;
    let onset = q12(EROSION_ONSET) as i64;
    let (mut fade, mut out) = (0i64, 0i64);
    for o in 0..EROSION_OCTAVES {
        let cell = (q4(EROSION_WAVE * EROSION_CELL) >> o) as i64;
        let dir = unit(sx, sz);
        let (c, s) = phacelle(o, fixed::seed32(f.seed, SALT ^ o as u64), x, z, cell, dir);
        // The gully's slope is -sin times the stripes' across-vector; its sign alone, so branches
        // leave a gully straight (Runevision's straight gullies), carried to the next octave.
        let sign = s.signum();
        sx += (dir.1 * sign * gully) >> 12;
        sz -= (dir.0 * sign * gully) >> 12;
        let faded = fade + (((c - fade) * mask) >> 12);
        // Its depth: the gully's slope over its width.
        let depth = (depth0() >> o) as i64;
        out += (faded * depth) >> 12;
        fade = faded;
        mask = (pow_inv(mask) * ease_out((s.abs() * onset) >> 12)) >> 12;
    }
    out as i32
}

/// The ranges' fade (Q12) at their rise `rise` (Q12, `MOUNTAINS_RISE`): a smoothstep from
/// `EROSION_RANGES.0` to `.1` of the area.
fn ranges_fade(rise: i32) -> i64 {
    let (from, to) = ranges_rise();
    let t = ramp(rise, from, to) as i64;
    (((t * t) >> 12) * (3 * ONE as i64 - 2 * t)) >> 12
}

/// `EROSION_RANGES` as rises (squared, Q12).
fn ranges_rise() -> (i32, i32) {
    (q12(EROSION_RANGES.0 * EROSION_RANGES.0), q12(EROSION_RANGES.1 * EROSION_RANGES.1))
}

/// The GPU twin (`erosion.wgsl`) with its constants (`BLE_*`) in front, for `land::gpu::source`.
pub fn wgsl() -> String {
    let consts: &[(&str, i32)] = &[
        ("REACH", REACH as i32),
        ("CREST", CREST as i32),
        ("SHORE_FROM", q4(EROSION_SHORE.0)),
        ("SHORE_TO", q4(EROSION_SHORE.1)),
        ("TURNS", (EROSION_CELL * ONE as f64).round() as i32),
        ("FLOOR", ONE - (EROSION_NORMALIZATION * ONE as f64) as i32),
        ("RANGE_HEIGHT", q4(MOUNTAINS.0)),
        ("RANGE_WIDTH", q4(MOUNTAINS.1)),
        ("HILLS_SIZE", q4(HILLS.1)),
        ("HILLS_COAST", q4(HILLS.0 * COAST_CALM)),
        ("HILLS_INLAND", q4(HILLS.0 * (1.0 - COAST_CALM))),
        ("STEP", q4(EROSION_REACH)),
        ("FULL_SLOPE", q12(EROSION_FULL_SLOPE)),
        ("ASSUMED", q12(EROSION_ASSUMED)),
        ("GULLY", q12(EROSION_SLOPE)),
        ("ONSET", q12(EROSION_ONSET)),
        ("CELL", q4(EROSION_WAVE * EROSION_CELL)),
        ("DEPTH", depth0()),
        ("RANGES_FROM", ranges_rise().0),
        ("RANGES_TO", ranges_rise().1),
    ];
    let mut s = String::new();
    for (name, v) in consts {
        s += &format!("const BLE_{name}: i32 = {v};\n");
    }
    s += &format!("const BLE_OCTAVES: u32 = {EROSION_OCTAVES}u;\nconst BLE_RELIEF_OCTAVES: u32 = {EROSION_RELIEF_OCTAVES}u;\n");
    s + include_str!("erosion.wgsl")
}
