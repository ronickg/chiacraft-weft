//! Snow lying as blocks (`notes/SYSTEMS.md`, "Snow lying"): the weather's snow cover per biome and
//! height (`vitals::air::SnowProfile`, kept by `weather::snow_profile`) lies as `base:snow_layer`, an
//! eighth of a block a layer, on open ground near players, and melts back. Cheaply: no column
//! is scanned every tick. Each tick a few columns at random near each player move a layer toward
//! the cover (`air::SNOW_SAMPLES`, `air::SNOW_REACH`), and each layer block steps down on its own
//! while there is less snow than it and the air is above freezing (`air::SNOW_MELT_SECS`, `air::melt_chance`: a growth step, so land away from
//! players melts too and catches up when it loads). Far land shows the cover in the shader
//! pack's dusting (`snow_on`), by the same profile per biome (`seasons.rs`, `base:snow_line`). Still water freezes the same way (`air::freeze_chance`): its open top
//! turns to ice in the cold, and ice on water thaws in the warmth. A pond's rim dries in its dry
//! season on the same visits (`waterholes`). The cover is blended over the biomes round a column (`cover_at`).

use vitals::air;
use weft_sdk::*;

use crate::blocks::{ICE, LAKE_ICE, WATER};
use crate::weather;

pub static SNOW_LAYER: Block = Block::named("snow_layer");

/// A column the sampler meets for the first time gets its whole cover at once, and a player's
/// reach is filled in one pass when they arrive (join-stall, 12-07: built a layer a visit, a fresh
/// join's cover came as ~1500 single edits over ~30 s, each meshing a cube near the player again).
/// Later changes (snowfall, melt, ice) still go a layer a visit.
pub static AT_ONCE: Config<bool> = Config::named("snow_at_once");
/// Whether the weather's and seasons' snow lies at all (Ronald 12-08, "for testing": look and LOD
/// comparisons run with it off). Off: no layers are laid and those lying go at the next visit, and
/// far land has no dusting (`weather::send` tells every biome no snow). Snowy biomes' own blocks stay.
pub static COVER: Config<bool> = Config::named("snow_cover");
static LEAVES: Tag = Tag::named("leaves");

pub fn register(r: &mut Registry) {
    r.block(&SNOW_LAYER)
        .prop("layers", 1..=8)
        .states(|p, s| {
            let n: f32 = p.get("layers").parse().unwrap_or(1.0);
            let s = s.model_box([0.0, 0.0, 0.0], [16.0, 2.0 * n, 16.0]);
            // As in vanilla: one layer is walked through and built over, more hold a foot an
            // eighth lower than they look (outlined as they look).
            if n <= 1.0 {
                s.not_solid().replaceable()
            } else {
                s.hitbox([0.0, 0.0, 0.0], [16.0, 2.0 * (n - 1.0), 16.0])
                    .outline([0.0, 0.0, 0.0], [16.0, 2.0 * n, 16.0])
            }
        })
        .texture("snow")
        .sound_group("snow")
        .hardness(0.1)
        .mined_by("shovel", weft_sdk::abi::tool_tier::HAND)
        .drops_nothing()
        .no_item()
        .grows(air::SNOW_MELT_SECS, 0)
        .on_grow(|e| {
            let w = e.world();
            let pos = e.pos().to_array();
            let Some(snow) = cover_at(&w, pos) else { return };
            let have = layers(e.state());
            if !COVER.get() {
                w.set_block(pos, 0);
                return;
            }
            let want = air::snow_layers(snow);
            if want < have && melts(&w, pos) {
                w.set_block(pos, with_layers(have - 1));
            }
        });
    crate::developer::page(r.config(&AT_ONCE).bool(true));
    crate::developer::page(r.config(&COVER).bool(true));
    r.world_tick(tick);
}

/// Whether a visit freezes the open water at `pos`: by the cold of the air there (`air::freeze_chance`).
fn freezes(w: &World, pos: [i32; 3]) -> bool {
    let here = base_api::air_at(w, [pos[0] as f64 + 0.5, pos[1] as f64, pos[2] as f64 + 0.5], 0.2, false, 0, |_| {});
    (w.random_below(1 << 16) as f32) < air::freeze_chance(here.celsius) * (1 << 16) as f32
}

/// A growth step of water's skin of ice (`LAKE_ICE`, `air::ICE_THAW_SECS`): it thaws in the
/// warmth, also away from players. Over water or over the ground of a shallow edge alike (the first
/// look's last skins, over a river's one-deep edges, never thawed while it asked for water under).
pub fn ice_step(e: &mut BlockEvent) {
    let w = e.world();
    let pos = e.pos().to_array();
    if melts(&w, pos) {
        w.set_block(pos, WATER.id());
    }
}

/// Whether a melt step takes a layer of the snow at `pos`: by the warmth of the air there
/// (`base_api::air_at`: the hour, sun or shade, the season, the height), `air::melt_chance`.
fn melts(w: &World, pos: [i32; 3]) -> bool {
    let here = base_api::air_at(w, [pos[0] as f64 + 0.5, pos[1] as f64, pos[2] as f64 + 0.5], 0.2, false, 0, |_| {});
    (w.random_below(1 << 16) as f32) < air::melt_chance(here.celsius) * (1 << 16) as f32
}

/// The snow cover at `pos` at its height (`vitals::air::SnowProfile`: deeper up a mountain, the air
/// `air::LAPSE` a block colder), blended over the biomes round it (`vitals::air::AIR_BLEND`), so
/// the layers thin out across a border instead of stopping at it; `None` before the weather's
/// first look.
fn cover_at(w: &World, pos: [i32; 3]) -> Option<f32> {
    let up = (pos[1] - base_api::SEA) as f32;
    let at = |id: u32| weather::snow_profile(id).map(|p| p.cover(up));
    let mid = at(w.biome(pos))?;
    let ring = air::ring(pos[0], pos[2], air::AIR_BLEND / 2);
    Some(air::blend(ring.map(|(x, z)| at(w.biome([x, pos[1], z])).unwrap_or(mid))))
}

/// How many layers `state` (a snow layer's) has.
fn layers(state: u32) -> u8 {
    state_prop(state, "layers")
        .and_then(|v| v.parse().ok())
        .unwrap_or(1)
}

/// A snow layer block of `n` layers, air at none.
fn with_layers(n: u8) -> u32 {
    if n == 0 { 0 } else { SNOW_LAYER.with(&[("layers", &n.min(8).to_string())]) }
}

/// The layers a visit leaves on a column holding `have` under a cover of `want` (more): the whole
/// cover on a first look (`AT_ONCE`), else one layer more.
fn step_up(have: u8, want: u8, first: bool) -> u8 {
    if first { want } else { (have + 1).min(want) }
}

/// The columns the sampler has seen (dimension, x, z), and the players whose reach was filled.
#[derive(Default)]
struct Seen {
    /// The world's seed (another world opened in the same game starts again).
    seed: u64,
    columns: std::collections::HashSet<(u32, i32, i32)>,
    /// Per player, passes over their reach so far; `PASSES` (or nothing left): done.
    filled: std::collections::HashMap<u64, u32>,
}

/// Passes over a newly arrived player's reach at most (a column with no top in the scan never
/// counts as seen).
const PASSES: u32 = 10;

static SEEN: std::sync::Mutex<Option<Seen>> = std::sync::Mutex::new(None);

/// Over this many columns the set starts again (a long journey): a column seen again only meets
/// its cover at once, as land loaded does anyway.
const SEEN_MAX: usize = 4_000_000;

fn tick(w: &World) {
    if !crate::land::overworld_land(w.dimension()) {
        return;
    }
    let at_once = AT_ONCE.get();
    let dim = w.dimension();
    for player in w.players() {
        let Some(st) = w.entity(player) else { continue };
        let [px, py, pz] = st.pos.block().to_array();
        if at_once {
            let mut guard = SEEN.lock().unwrap();
            let seen = guard.get_or_insert_with(Seen::default);
            if seen.seed != w.seed() || seen.columns.len() > SEEN_MAX {
                *seen = Seen { seed: w.seed(), ..Seen::default() };
            }
            // Arrived (or the weather's first look only now gives a cover): the whole reach in one
            // tick, so each cube near them is meshed again once, not once a layer. Land still
            // loading: again every second for what was left, until all of it was seen.
            let passes = seen.filled.get(&player).copied().unwrap_or(0);
            if passes < PASSES && w.game_time().is_multiple_of(20) && cover_at(w, [px, py, pz]).is_some() {
                let started = std::time::Instant::now();
                let (mut done, mut left) = (0, 0);
                for x in px - air::SNOW_REACH..=px + air::SNOW_REACH {
                    for z in pz - air::SNOW_REACH..=pz + air::SNOW_REACH {
                        if seen.columns.contains(&(dim, x, z)) {
                            continue;
                        }
                        if column(w, x, py, z, true) {
                            seen.columns.insert((dim, x, z));
                            done += 1;
                        } else {
                            left += 1;
                        }
                    }
                }
                seen.filled
                    .insert(player, if left == 0 { PASSES } else { passes + 1 });
                if done > 0 {
                    weft_sdk::info!(
                        "snow: a player's reach covered at once (pass {}): {done} columns in {:.1} ms, {left} not seen yet",
                        passes + 1,
                        started.elapsed().as_secs_f64() * 1000.0
                    );
                }
            }
        }
        let side = 2 * air::SNOW_REACH as u32 + 1;
        for _ in 0..air::SNOW_SAMPLES {
            let x = px - air::SNOW_REACH + w.random_below(side) as i32;
            let z = pz - air::SNOW_REACH + w.random_below(side) as i32;
            if !at_once {
                column(w, x, py, z, false);
                continue;
            }
            let mut guard = SEEN.lock().unwrap();
            let seen = guard.get_or_insert_with(Seen::default);
            let first = !seen.columns.contains(&(dim, x, z));
            if column(w, x, py, z, first) && first {
                seen.columns.insert((dim, x, z));
            }
        }
    }
}

/// Moves the snow in column `x, z` (looked down from above `y`) a layer toward the cover there;
/// `first` (`AT_ONCE`, a column not seen before): all the way up to it at once. Whether the column
/// was looked at with a cover known (else it is still to be seen).
fn column(w: &World, x: i32, y: i32, z: i32, first: bool) -> bool {
    // The column's top: the first block down from above the player (unloaded land: none).
    let mut top = None;
    for dy in (-air::SNOW_SCAN..=air::SNOW_SCAN / 2).rev() {
        let pos = [x, y + dy, z];
        match w.block_loaded(pos) {
            None => return false,
            Some(0) => continue,
            Some(state) => {
                top = Some((pos, state));
                break;
            }
        }
    }
    let Some((pos, state)) = top else { return false };
    let above = [x, pos[1] + 1, z];
    // Open still water freezes in the cold; a skin of ice on water thaws in the warmth.
    if state == WATER.id() {
        if w.sky_light(above) >= 15 && freezes(w, pos) {
            w.set_block(pos, LAKE_ICE.id());
        } else {
            // A pond's rim dries in its dry season (`waterholes`).
            crate::waterholes::visit_water(w, pos);
        }
        return cover_at(w, above).is_some();
    }
    if crate::waterholes::CRUST.is(state) {
        crate::waterholes::visit_crust(w, pos);
        return cover_at(w, above).is_some();
    }
    if LAKE_ICE.is(state) && melts(w, pos) {
        w.set_block(pos, WATER.id());
        return cover_at(w, above).is_some();
    }
    let Some(snow) = cover_at(w, above) else { return false };
    let want = air::snow_layers(snow);
    if SNOW_LAYER.is(state) {
        if !COVER.get() {
            w.set_block(pos, 0);
            return true;
        }
        let have = layers(state);
        if want > have {
            w.set_block(pos, with_layers(step_up(have, want, first)));
        } else if want < have && melts(w, pos) {
            w.set_block(pos, with_layers(have - 1));
        }
        return true;
    }
    if want == 0 {
        return true;
    }
    let start = step_up(0, want, first);
    let flags = state_flags(state);
    // Snow lies on the ground, on leaves and on ice.
    let ground =
        |state: u32| state_flags(state) & abi::block_flags::OPAQUE != 0 || LEAVES.on_block(state) || ICE.is(state) || LAKE_ICE.is(state);
    if ground(state) {
        // Open sky over it: snow falls there.
        if w.sky_light(above) >= 15 {
            w.set_block(above, with_layers(start));
        }
    } else if want >= air::SNOW_BURIES
        && flags & abi::block_flags::REPLACEABLE != 0
        && flags & abi::block_flags::LIQUID == 0
        && w.sky_light(pos) >= 15
        && w.block_loaded([x, pos[1] - 1, z]).is_some_and(ground)
    {
        // Grass and small plants under a deep enough cover are buried.
        w.set_block(pos, with_layers(start));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::step_up;

    /// join-stall (12-07): a column seen for the first time gets its whole cover in one visit, and
    /// later visits still add a layer each (snowfall over a season stays gradual).
    #[test]
    fn first_look_lays_the_whole_cover_later_ones_a_layer() {
        for want in 1..=8 {
            assert_eq!(step_up(0, want, true), want, "bare ground, first look, cover {want}");
            assert_eq!(step_up(0, want, false), 1, "bare ground, later look, cover {want}");
            for have in 1..want {
                assert_eq!(step_up(have, want, true), want, "{have} of {want}, first look");
                assert_eq!(step_up(have, want, false), have + 1, "{have} of {want}, later look");
            }
        }
    }
}
