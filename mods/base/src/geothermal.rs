//! Geothermal basins in the game (`notes/LAND_WONDERS.md`, step 2): the vents' own blocks and
//! their steam. The basins and the rings of colour round the vents are the land's
//! (`base_api::land::geothermal`, the rules in `land.rs`).
//!
//! The decoration builds each vent on its ground: a geyser's low sinter cone with a water-filled
//! throat, a hot pool's water over its bed, a fumarole's yellow crust round a dry hole, a mud
//! pot's mud with a puddle. The client steams them: pools and fumaroles all the time, geysers in
//! eruptions timed from their site (`GEYSER_EVERY`, `GEYSER_LASTS`, `GEYSER_HIGH`), so every
//! client sees the same geyser go at the same world time. None in the Minecraft look.

use std::sync::Mutex;
use std::time::Instant;

use base_api::blocks::WATER;
use base_api::land as l;
use base_api::land::geothermal::{self as geo, Vent};
use weft_sdk::terrain::Column;
use weft_sdk::*;

static SINTER: Block = Block::named("calcite");
static SULFUR: Block = Block::named("yellow_terracotta");
static MUD: Block = Block::named("mud");

/// How much the vents steam (0 off, 1 a little, 2 full).
pub static FX_GEYSERS: Config<i32> = Config::named("fx_geysers");
/// For shots and checks (a developer row): every geyser erupts this hard (0 to 1) instead of by
/// its timer; under 0, by its timer.
pub static FX_GEYSER_ERUPT: Config<f32> = Config::named("fx_geyser_erupt");

/// Steam: white puffs rising off the water and out of the holes.
pub static STEAM: Particle = Particle::named("vent_steam");
/// A geyser's water: drops thrown up its column and falling back.
pub static SPRAY: Particle = Particle::named("geyser_spray");

/// The client's look only: vents steam for their player this far (blocks), at most this many
/// at once (the nearest); geysers erupt this far; puffs a second from a pool, a fumarole and an
/// erupting geyser, drops a second from a geyser at full.
pub const STEAM_REACH: i32 = 160;
pub const STEAM_MOST: usize = 24;
pub const GEYSER_REACH: i32 = 600;
pub const POOL_PUFFS: f32 = 0.6;
pub const FUMAROLE_PUFFS: f32 = 2.0;
pub const GEYSER_PUFFS: f32 = 10.0;
pub const DROPS: f32 = 120.0;

pub fn register(r: &mut Registry) {
    crate::developer::video(r.config(&FX_GEYSERS).int(2, 0, 2));
    crate::developer::page(r.config(&FX_GEYSER_ERUPT).float(-1.0, -1.0, 1.0));
    r.particle(&STEAM)
        .textures(&crate::cooking::CAMPFIRE_SMOKE_FRAMES)
        .life(3.0, 6.0)
        .size(1.5, 4.0)
        .gravity(-0.6)
        .drag(0.97)
        .color(0xf4f6f8c0, 0xffffff00)
        .translucent();
    r.particle(&SPRAY)
        .life(1.5, 3.5)
        .size(0.3, 0.7)
        .gravity(14.0)
        .drag(0.99)
        .color(0xe8f2ffe0, 0xffffff60)
        .on_land(When::any(), Then::die())
        .on_enter_liquid(When::any(), Then::die())
        .on_expire(When::any(), Then::die());
    r.decoration(vents)
        .dimension(&crate::OVERWORLD)
        .touches(vents_touch);
    r.client_frame(frame);
}

/// The vents whose blocks may reach into the columns of the cube at (`ox`, `oz`): the ones within
/// their radius and a block of it.
fn vents_by(seed: u64, ox: i32, oz: i32) -> Vec<Vent> {
    let f = l::fields(seed);
    let reach = (l::VENT_RADIUS * 1.5 * 1.42) as i32 + 2;
    geo::vents_in(&f, ox - reach, oz - reach, ox + 15 + reach, oz + 15 + reach)
}

/// finish pool S5b: only cubes holding a vent's ground (its middle column's top or the block over
/// it), when the columns say; else any cube by a vent.
fn vents_touch(seed: u64, _: u32, [ox, oy, oz]: [i32; 3], cols: Option<&[Column; 256]>) -> bool {
    let vents = vents_by(seed, ox, oz);
    let Some(cols) = cols else { return !vents.is_empty() };
    vents.iter().any(|v| {
        let (x, z) = ((v.x - ox).clamp(0, 15), (v.z - oz).clamp(0, 15));
        let h = cols[(z * 16 + x) as usize].height;
        (oy - 2..oy + 17).contains(&h)
    })
}

/// The vents' blocks, on the ground as it lies (each column's own top: a vent on a slope steps
/// down it).
fn vents(g: &mut Gen) {
    let BlockPos { x: ox, y: oy, z: oz } = g.origin();
    let vents = vents_by(g.seed(), ox, oz);
    if vents.is_empty() {
        return;
    }
    let Some(&cols) = g.columns() else { return };
    let height = |x: i32, z: i32| ((0..16).contains(&x) && (0..16).contains(&z)).then(|| cols[(z * 16 + x) as usize].height);
    let (water, sinter, sulfur, mud) = (WATER.id(), SINTER.id(), SULFUR.id(), MUD.id());
    let put = |g: &mut Gen, x: i32, y: i32, z: i32, b: u32| {
        let ly = y - oy;
        if (0..16).contains(&x) && (0..16).contains(&z) && (0..16).contains(&ly) {
            g.set(x as usize, ly as usize, z as usize, b);
        }
    };
    // Water only where the ground round it holds it (no neighbour lower than its top).
    let holds = |x: i32, z: i32, h: i32| {
        [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .iter()
            .all(|&(dx, dz)| height(x + dx, z + dz).is_none_or(|n| n >= h))
    };
    for v in vents {
        let (cx, cz) = (v.x - ox, v.z - oz);
        let r = v.radius;
        for z in (cz - r).max(0)..=(cz + r).min(15) {
            for x in (cx - r).max(0)..=(cx + r).min(15) {
                let d2 = (x - cx) * (x - cx) + (z - cz) * (z - cz);
                if d2 > r * r {
                    continue;
                }
                let Some(h) = height(x, z) else { continue };
                match v.kind {
                    geo::GEYSER => {
                        // The cone: two rings of sinter, the throat full of water.
                        if d2 == 0 {
                            put(g, x, h, z, water);
                            put(g, x, h - 1, z, water);
                        } else if d2 <= 2 {
                            put(g, x, h + 1, z, sinter);
                        } else if d2 <= 5 {
                            put(g, x, h, z, sinter);
                        }
                    }
                    geo::POOL => {
                        // The deep blue middle two blocks down, the shallow rim one.
                        if holds(x, z, h) {
                            put(g, x, h, z, water);
                            if d2 * 4 <= r * r {
                                put(g, x, h - 1, z, water);
                            }
                        }
                    }
                    geo::FUMAROLE => {
                        if d2 == 0 {
                            put(g, x, h, z, 0);
                        } else if d2 <= 4 {
                            put(g, x, h, z, sulfur);
                        }
                    }
                    _ => {
                        // A mud pot: mud, a puddle bubbling in its middle.
                        if d2 <= 4 {
                            put(g, x, h, z, mud);
                            put(g, x, h - 1, z, mud);
                            if d2 <= 1 && holds(x, z, h) {
                                put(g, x, h, z, water);
                            }
                        }
                    }
                }
            }
        }
    }
}

/// How hard geyser `hash` erupts at world time `ticks` (0 quiet, 1 at full): one each
/// `GEYSER_EVERY`, `GEYSER_LASTS` long, both from its hash; it bursts up at once and dies down
/// over its last half.
pub fn erupting(hash: u32, ticks: u64) -> f32 {
    let u = |k: u32| {
        let mut v = hash ^ k.wrapping_mul(0x9E37_79B1);
        v ^= v >> 16;
        v = v.wrapping_mul(0x85EB_CA6B);
        v ^= v >> 13;
        (v & 0xFFFF) as f64 / 65535.0
    };
    let every = l::GEYSER_EVERY.0 + (l::GEYSER_EVERY.1 - l::GEYSER_EVERY.0) * u(1);
    let lasts = l::GEYSER_LASTS.0 + (l::GEYSER_LASTS.1 - l::GEYSER_LASTS.0) * u(2);
    let t = (ticks as f64 / 20.0 + u(3) * every) % every;
    if t >= lasts {
        return 0.0;
    }
    (2.0 * (lasts - t) / lasts).min(1.0) as f32
}

/// A vent the client steams: its top middle, kind, hash and column's height.
type Steamer = ([f64; 3], i32, u32, f64);

/// The client's vents: the ones round it, kept a moment.
struct Steam {
    last: Option<Instant>,
    /// When the list was made, where, and its vents (top middle, kind, hash, high).
    found: Option<(Instant, [i32; 2], Vec<Steamer>)>,
    owed: Vec<(f32, f32)>,
    rng: u64,
}

static STEAMS: Mutex<Steam> = Mutex::new(Steam { last: None, found: None, owed: Vec::new(), rng: 0x9E37_79B9_7F4A_7C15 });

impl Steam {
    fn unit(&mut self) -> f64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn frame(c: &Client) {
    let mut s = STEAMS.lock().unwrap();
    let now = Instant::now();
    let dt = s
        .last
        .map_or(0.0, |l| now.duration_since(l).as_secs_f32())
        .min(0.25);
    s.last = Some(now);
    let level = if crate::mc_look::on() { 0 } else { FX_GEYSERS.get().clamp(0, 2) };
    if level == 0 {
        return;
    }
    let view = c.view();
    let (Some(seed), Some(me)) = (crate::ley::seed_here(&view), view.player_state()) else { return };
    let (px, pz) = (me.pos.x.floor() as i32, me.pos.z.floor() as i32);
    let stale = s
        .found
        .as_ref()
        .is_none_or(|(at, [x, z], _)| now.duration_since(*at).as_secs_f32() > 4.0 || (x - px).abs() > 24 || (z - pz).abs() > 24);
    if stale {
        let f = l::fields(seed);
        let r = GEYSER_REACH;
        let mut near: Vec<_> = geo::vents_in(&f, px - r, pz - r, px + r, pz + r)
            .into_iter()
            .map(|v| (((v.x - px) as f64).hypot((v.z - pz) as f64), v))
            .filter(|(d, v)| *d <= if v.kind == geo::GEYSER { GEYSER_REACH } else { STEAM_REACH } as f64)
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        // The geysers all (a few in a basin), the rest the nearest.
        let mut steady = 0;
        near.retain(|(_, v)| {
            v.kind == geo::GEYSER || {
                steady += 1;
                steady <= STEAM_MOST
            }
        });
        let list: Vec<_> = near
            .into_iter()
            .filter(|(_, v)| v.kind != geo::MUD_POT)
            .map(|(_, v)| {
                let y = (l::land_height(&f, v.x * 16, v.z * 16) >> 4) as f64;
                let u = (v.hash >> 16) as f64 / 65535.0;
                let high = l::GEYSER_HIGH.0 + (l::GEYSER_HIGH.1 - l::GEYSER_HIGH.0) * u;
                ([v.x as f64 + 0.5, y + 1.0, v.z as f64 + 0.5], v.kind, v.hash, high)
            })
            .collect();
        s.owed = vec![(0.0, 0.0); list.len()];
        s.found = Some((now, [px, pz], list));
    }
    let list = s.found.as_ref().map(|f| f.2.clone()).unwrap_or_default();
    let ticks = view.day_time();
    let full = level as f32 / 2.0;
    for (i, (at, kind, hash, high)) in list.into_iter().enumerate() {
        let forced = FX_GEYSER_ERUPT.get();
        let (puffs, drops, up) = match kind {
            geo::GEYSER => {
                let e = if forced >= 0.0 { forced.min(1.0) } else { erupting(hash, ticks) };
                // A wisp from the throat between eruptions.
                (POOL_PUFFS * 0.5 + GEYSER_PUFFS * e, DROPS * e, (2.0 * 14.0 * high * e as f64).sqrt())
            }
            geo::FUMAROLE => (FUMAROLE_PUFFS, 0.0, 0.0),
            _ => (POOL_PUFFS, 0.0, 0.0),
        };
        let (mut owed_puffs, mut owed_drops) = s.owed[i];
        owed_puffs += puffs * full * dt;
        owed_drops += drops * full * dt;
        while owed_puffs >= 1.0 {
            owed_puffs -= 1.0;
            // Steam rides up the column with the water while a geyser erupts.
            let rise = 1.0 + s.unit() * 1.5 + up * 0.35 * s.unit();
            let lift = s.unit() * up * 0.6;
            let v = [(s.unit() - 0.5) * 0.8, rise, (s.unit() - 0.5) * 0.8];
            let p = [at[0] + (s.unit() - 0.5) * 2.0, at[1] + lift, at[2] + (s.unit() - 0.5) * 2.0];
            drop(c.spawn_particles(&STEAM, p).velocity(v));
        }
        while owed_drops >= 1.0 {
            owed_drops -= 1.0;
            let v = [(s.unit() - 0.5) * 2.5, up * (0.75 + 0.25 * s.unit()), (s.unit() - 0.5) * 2.5];
            drop(c.spawn_particles(&SPRAY, at).velocity(v));
        }
        s.owed[i] = (owed_puffs, owed_drops);
    }
}
