//! Flowing glaciers (`notes/LAND_WONDERS.md`, step 3): ice as height, so it shows far. In the
//! ranges' valleys where it is cold, ice fills the valley to a smooth, domed top (higher in the
//! middle than at its sides, as a valley glacier's surface), over the snow line and down a tongue
//! under it, thinning to its snout. Crevasses cut it where it is thick, lateral moraines (gravel
//! ridges) line its sides and a terminal moraine crosses the valley under its snout; the rivers
//! that run on down the valley are its meltwater.
//!
//! Pointwise and integers only, from the ranges' own noises (the ridge `r` the mountains rise by
//! and their hills): the WGSL twin (`gpu.wgsl`, `bl_glacier`) gives the same heights.
//!
//! The ice's top in a valley: the mountains' ridge part `H r^2` plus a thickness
//! `T(r) = A (1 - r^2 / F^2)`, `A = (1 + GLACIER_DOME) H F^2` with `F = GLACIER_FILL`: at the
//! valley's middle (r 0) `A` thick, meeting the slope at `r = F`, domed by `GLACIER_DOME`. The
//! hills and the erosion's gullies under it are filled: the top is smooth.

use weft_sdk::noise::fixed::{self, q4, q12, ramp};

use super::{
    GLACIER_CREVASSE_DEPTH, GLACIER_CREVASSE_SCALE, GLACIER_CREVASSE_THICK, GLACIER_CREVASSE_WIDTH, GLACIER_DOME, GLACIER_FILL,
    GLACIER_MORAINE, GLACIER_MORAINE_OUT, GLACIER_MORAINE_SIDE, GLACIER_TAPER, GLACIER_TONGUE, Here, MOUNTAINS, SNOW_COLD, SNOW_COOLING,
    cooled, salt,
};

/// Whether the land has the flowing glaciers (as `volcanoes::VOLCANOES`).
pub static GLACIERS: weft_sdk::Config<bool> = weft_sdk::Config::named("base:glaciers");

std::thread_local! {
    static ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

static IN_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The mod registered `GLACIERS`: threads that never pinned it read the world's setting.
pub fn in_game() {
    IN_GAME.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether this thread's land has the glaciers (on off the game: the checks and maps).
pub fn on() -> bool {
    ON.with(|o| o.get())
        .unwrap_or_else(|| !IN_GAME.load(std::sync::atomic::Ordering::Relaxed) || GLACIERS.get())
}

/// Pins the glaciers on or off for this thread's land.
pub fn set_on(on: bool) {
    ON.with(|o| o.set(Some(on)));
}

/// Pins this thread to the world's setting (the land's callbacks, as `erosion::refresh`).
pub fn refresh() {
    set_on(GLACIERS.get());
}

/// The numbers the shape is made of, worked out once (also written into the WGSL, `gpu::source`).
pub struct Shape {
    /// The ridge value the ice fills to (Q12), and the lateral moraine's outer edge.
    pub fill: i32,
    pub side: i32,
    /// The ice's thickness at the valley's middle (Q4) and how fast it thins by `r^2` (Q4 a unit).
    pub thick: i32,
    pub thin: i32,
    /// The ranges' height (Q4), ridge spacing (Q4), and their hills' size (Q4).
    pub height: i32,
    pub width: i32,
    pub hills: i32,
    /// The cooled temperature (Q12) under which the ice is whole, the one it ends at (its snout),
    /// and the one the terminal moraine ends at, down the valley.
    pub whole: i32,
    pub snout: i32,
    pub moraine_end: i32,
    /// The moraines' height (Q4).
    pub moraine: i32,
    /// The crevasses: their noise's size (Q4), half width (Q12), the ice they need (Q4), their
    /// depth (Q4).
    pub crevasse_scale: i32,
    pub crevasse_width: i32,
    pub crevasse_thick: i32,
    pub crevasse_depth: i32,
}

pub fn shape() -> Shape {
    let f2 = GLACIER_FILL * GLACIER_FILL;
    let cold = |blocks: f64| q12(SNOW_COLD + blocks * SNOW_COOLING);
    Shape {
        fill: q12(GLACIER_FILL),
        side: q12(GLACIER_FILL * GLACIER_MORAINE_SIDE),
        thick: q4((1.0 + GLACIER_DOME) * MOUNTAINS.0 * f2),
        thin: q4((1.0 + GLACIER_DOME) * MOUNTAINS.0),
        height: q4(MOUNTAINS.0),
        width: q4(MOUNTAINS.1),
        hills: 60 * 16,
        snout: cold(GLACIER_TONGUE),
        whole: cold(GLACIER_TONGUE - GLACIER_TAPER),
        moraine_end: cold(GLACIER_TONGUE + GLACIER_MORAINE_OUT),
        moraine: q4(GLACIER_MORAINE),
        crevasse_scale: q4(GLACIER_CREVASSE_SCALE),
        crevasse_width: q12(GLACIER_CREVASSE_WIDTH),
        crevasse_thick: q4(GLACIER_CREVASSE_THICK),
        crevasse_depth: q4(GLACIER_CREVASSE_DEPTH),
    }
}

/// 1 at the middle of `a..b` (Q12 either way round), 0 at its ends and past them.
fn tent(v: i32, a: i32, b: i32) -> i32 {
    let mid = (a + b) / 2;
    ramp(v, a, mid).min(ramp(v, b, mid))
}

/// What the glaciers add (Q4) at column `h`: the ice over the ground `under + erosion` (`under`
/// the ground before the erosion, Q4) and the moraines.
pub fn add(h: &Here, under: impl FnOnce() -> i32, erosion: i32) -> i32 {
    if !on() {
        return 0;
    }
    let rise = h.rise();
    if rise == 0 {
        return 0;
    }
    let s = shape();
    let under = under();
    // How cold the valley is at its own ground (no aspect): too warm even for the moraine, none.
    let t = cooled(h.temperature(), SNOW_COOLING, under >> 4);
    if t >= s.moraine_end {
        return 0;
    }
    let (f, x, z) = (h.f, h.x, h.z);
    let r = f.ridge(fixed::salt::MOUNTAINS, x, z, s.width);
    if r >= s.side {
        return 0;
    }
    // How whole the ice is: 0 at the snout, 1 `GLACIER_TAPER` blocks up.
    let ice = ramp(t, s.snout, s.whole);
    let r2 = (r * r) >> 12;
    let mut thick = 0;
    if ice > 0 && r < s.fill {
        let hills = ((f.fbm(fixed::salt::HILLS, x, z, s.hills, 4) * s.height) >> 12) / 7;
        let top = s.thick - ((r2 * s.thin) >> 12);
        let fill = (((rise as i64) * (top - hills) as i64) >> 12) as i32 - erosion;
        thick = ((ice as i64 * fill.max(0) as i64) >> 12) as i32;
        if thick > s.crevasse_thick && f.fbm(salt::CREVASSES, x, z, s.crevasse_scale, 2).abs() < s.crevasse_width {
            thick -= s.crevasse_depth;
        }
    }
    // The moraines: along its sides where there is ice, and across the valley under its snout.
    let side = (tent(r, s.fill, s.side) * ice) >> 12;
    let end = (tent(t, s.snout, s.moraine_end) * ramp(r, s.fill, (s.fill * 3) / 4)) >> 12;
    let moraine = (((s.moraine * side.max(end)) >> 12) * rise) >> 12;
    thick + moraine
}
