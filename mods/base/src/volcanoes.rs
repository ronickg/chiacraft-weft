//! Volcanoes in the game (`notes/LAND_WONDERS.md`, step 1): the lava lake on each crater's floor
//! and the eruptions. The cones and their surfaces are the land's (`base_api::land::volcanoes`,
//! the rules in `land.rs`).
//!
//! The eruptions are the client's own: it finds the volcanoes round its player from the world's
//! seed (`ley::seed_here`), as the land does, and keeps each one's fountain alive as particles:
//! glowing lava bombs thrown up and falling back (pieces of magma, fullbright; near the ground
//! they bounce and die into smoke) in episodes, and a plume of smoke rising from its crater all
//! the time, thicker while it erupts. Each volcano's episodes come from its site, so every client
//! sees the same one erupt at the same world time. None in the Minecraft look.

use std::sync::Mutex;
use std::time::Instant;

use base_api::land as l;
use weft_sdk::terrain::Column;
use weft_sdk::*;

use base_api::blocks::{LAVA, WATER};

/// Magma, Minecraft's name (`mc_set`): the crater's floor and the bombs' glow.
static MAGMA: Block = Block::named("magma_block");

/// How much the volcanoes erupt (0 off, 1 calm: the plume and a few bombs, 2 full).
pub static FX_VOLCANO: Config<i32> = Config::named("fx_volcano");
/// For shots and checks (a developer row): every volcano erupts this hard (0 to 1) instead of by
/// its episodes; under 0, by its episodes.
pub static FX_VOLCANO_ERUPT: Config<f32> = Config::named("fx_volcano_erupt");

/// A lava bomb: a glowing piece of magma (block dust of `magma_block`), flying, falling.
pub static LAVA_BOMB: Particle = Particle::named("lava_bomb");
/// A bomb's smoke where it lands.
pub static BOMB_SMOKE: Particle = Particle::named("lava_bomb_smoke");
/// The plume: big puffs of smoke over the crater, rising and spreading.
pub static PLUME: Particle = Particle::named("volcano_plume");

/// The fountain's numbers (`VOLCANO_FX_*` would sit in the land, but these are the client's
/// look only): how far a volcano erupts for its player (blocks), at most this many at once, an
/// episode's length and the quiet between (seconds of world time), bombs and puffs a second
/// (full), the bombs' speed up and sideways (blocks a second) and the plume's puffs' rise.
pub const REACH: i32 = 1500;
pub const MOST: usize = 3;
pub const EPISODE: (f32, f32) = (120.0, 240.0);
pub const QUIET: (f32, f32) = (240.0, 480.0);
pub const BOMBS: f32 = 150.0;
pub const PUFFS: f32 = 4.0;
pub const BOMB_UP: (f32, f32) = (24.0, 44.0);
pub const BOMB_OUT: f32 = 9.0;
pub const PUFF_RISE: (f32, f32) = (3.0, 6.0);

pub fn register(r: &mut Registry) {
    crate::developer::video(r.config(&FX_VOLCANO).int(2, 0, 2));
    crate::developer::page(r.config(&FX_VOLCANO_ERUPT).float(-1.0, -1.0, 1.0));
    r.particle(&LAVA_BOMB)
        .life(2.5, 4.5)
        .size(0.5, 1.4)
        .gravity(16.0)
        .drag(0.995)
        .fullbright()
        .on_enter_liquid(When::any(), Then::die())
        .on_land(When::any(), Then::turn_into(&BOMB_SMOKE))
        .on_expire(When::any(), Then::die());
    r.particle(&BOMB_SMOKE)
        .life(1.0, 2.0)
        .size(0.6, 1.2)
        .color(0x2a2624ff, 0x2a262400)
        .gravity(-1.0)
        .drag(0.9)
        .shrinking();
    r.particle(&PLUME)
        .textures(&crate::cooking::CAMPFIRE_SMOKE_FRAMES)
        .life(18.0, 30.0)
        .size(10.0, 22.0)
        .gravity(-0.4)
        .drag(0.995)
        .color(0x4a4744e0, 0x8a888400)
        .translucent();
    r.decoration(lava_lakes)
        .dimension(&crate::OVERWORLD)
        .touches(lava_touches);
    r.decoration(caldera_lakes)
        .dimension(&crate::OVERWORLD)
        .touches(caldera_touches);
    r.decoration(lava_tubes)
        .dimension(&crate::OVERWORLD)
        .touches(tube_touches);
    r.client_frame(frame);
}

/// The volcanoes whose crater floor the cube at `[ox, oy, oz]` holds the lake's level in.
fn craters_in(seed: u64, [ox, oy, oz]: [i32; 3]) -> Vec<l::volcanoes::Volcano> {
    let f = l::fields(seed);
    l::volcanoes_near(&f, ox + 8, oz + 8, 8 + (l::VOLCANO_RADIUS * 1.5 * 0.2) as i32)
        .into_iter()
        .filter(|v| v.erupts() && (oy..oy + 16).contains(&(v.floor_y() + 1)))
        .collect()
}

/// finish pool S5b: the lakes write lava over their floor's ground, only in a cube a crater's
/// lake level is in.
fn lava_touches(seed: u64, _: u32, origin: [i32; 3], _: Option<&[Column; 256]>) -> bool {
    !craters_in(seed, origin).is_empty()
}

/// The lava lake: still lava one block deep over the flat floor of each crater (the columns at
/// the floor's height inside its flat middle; the wall round it holds it).
fn lava_lakes(g: &mut Gen) {
    let BlockPos { x: ox, y: oy, z: oz } = g.origin();
    let craters = craters_in(g.seed(), [ox, oy, oz]);
    if craters.is_empty() {
        return;
    }
    let Some(&cols) = g.columns() else { return };
    let lava = LAVA.id();
    for v in craters {
        let flat = ((v.crater as f64 * l::VOLCANO_FLOOR) as i32 >> 4) - 1;
        let y = v.floor_y() + 1 - oy;
        for z in 0..16 {
            for x in 0..16 {
                let (dx, dz) = (ox + x - v.x, oz + z - v.z);
                if dx * dx + dz * dz > flat * flat {
                    continue;
                }
                let c = cols[(z * 16 + x) as usize];
                if c.height == v.floor_y() && g.get(x as usize, y as usize, z as usize) == 0 {
                    g.set(x as usize, y as usize, z as usize, lava);
                }
            }
        }
    }
}

/// A volcano the client erupts: its lake's middle, crater radius and site.
type Fountain = ([f64; 3], f64, u32);

/// The calderas whose lake (from over its floor to its top) the cube at `[ox, oy, oz]` holds
/// some of.
fn lakes_in(seed: u64, [ox, oy, oz]: [i32; 3]) -> Vec<l::volcanoes::Volcano> {
    let f = l::fields(seed);
    l::calderas_near(&f, ox + 8, oz + 8, 8)
        .into_iter()
        .filter(|v| v.lake != 0 && v.floor_y() < oy + 16 && v.lake >= oy)
        .collect()
}

/// finish pool S5b: only cubes a caldera's lake reaches into.
fn caldera_touches(seed: u64, _: u32, origin: [i32; 3], _: Option<&[Column; 256]>) -> bool {
    !lakes_in(seed, origin).is_empty()
}

/// A caldera's lake: still water up to its top over every column inside the crater's rim
/// lower than that (the wall round it holds it; the island stands out of it).
fn caldera_lakes(g: &mut Gen) {
    let BlockPos { x: ox, y: oy, z: oz } = g.origin();
    let lakes = lakes_in(g.seed(), [ox, oy, oz]);
    if lakes.is_empty() {
        return;
    }
    let Some(&cols) = g.columns() else { return };
    let water = WATER.id();
    for v in lakes {
        let rim = (v.crater >> 4) - 1;
        for z in 0..16 {
            for x in 0..16 {
                let (dx, dz) = (ox + x - v.x, oz + z - v.z);
                if dx * dx + dz * dz > rim * rim {
                    continue;
                }
                let c = cols[(z * 16 + x) as usize];
                for y in (c.height + 1).max(oy)..=v.lake.min(oy + 15) {
                    let ly = (y - oy) as usize;
                    if g.get(x as usize, ly, z as usize) == 0 {
                        g.set(x as usize, ly, z as usize, water);
                    }
                }
            }
        }
    }
}

/// Whether the lava fields reach the 16 by 16 columns at (`ox`, `oz`) (blocks): their area at its
/// corners and middle (a field is hundreds of blocks across).
fn on_lava_field(f: &weft_sdk::noise::fixed::Fields, ox: i32, oz: i32) -> bool {
    [(0, 0), (15, 0), (0, 15), (15, 15), (8, 8)]
        .iter()
        .any(|&(dx, dz)| l::LAVA_FIELD_AREA.value(f, (ox + dx) * 16, (oz + dz) * 16) > 0)
}

/// The depths (under a column's top) a tube's blocks lie at: its roof's underside to its floor.
fn tube_depths() -> std::ops::RangeInclusive<i32> {
    l::LAVA_TUBE_ROOF..=l::LAVA_TUBE_ROOF + l::LAVA_TUBE_HIGH - 1
}

/// finish pool S5b: only cubes on a lava field holding a tube's depth under some column's top.
fn tube_touches(seed: u64, _: u32, [ox, oy, oz]: [i32; 3], cols: Option<&[Column; 256]>) -> bool {
    let f = l::fields(seed);
    if !on_lava_field(&f, ox, oz) {
        return false;
    }
    let Some(cols) = cols else { return true };
    let d = tube_depths();
    cols.iter()
        .any(|c| c.height - d.end() <= oy + 15 && c.height - d.start() >= oy)
}

/// Lava tubes under the lava fields (`base_api::land::lava_tube`): each column on a tube's line
/// hollowed from its floor up, an arch `LAVA_TUBE_ROOF` under the top; where the roof fell in, the
/// land's own trench opens into it.
fn lava_tubes(g: &mut Gen) {
    let BlockPos { x: ox, y: oy, z: oz } = g.origin();
    let f = l::fields(g.seed());
    if !on_lava_field(&f, ox, oz) {
        return;
    }
    let Some(&cols) = g.columns() else { return };
    let floor_down = l::LAVA_TUBE_ROOF + l::LAVA_TUBE_HIGH - 1;
    for z in 0..16 {
        for x in 0..16 {
            let h = cols[(z * 16 + x) as usize].height;
            if h - floor_down > oy + 15 || h - l::LAVA_TUBE_ROOF < oy {
                continue;
            }
            let Some(high) = l::lava_tube(&f, ox + x, oz + z) else { continue };
            let floor = h - floor_down;
            for y in floor.max(oy)..(floor + high).min(oy + 16) {
                g.set(x as usize, (y - oy) as usize, z as usize, 0);
            }
        }
    }
}

/// The client's fountains: the volcanoes erupting round it, kept a moment.
struct Fountains {
    last: Option<Instant>,
    /// When the list was made, where, and the volcanoes in it (middle, summit, crater radius).
    found: Option<(Instant, [i32; 2], Vec<Fountain>)>,
    owed_bombs: f32,
    owed_puffs: f32,
    rng: u64,
}

static FOUNTAINS: Mutex<Fountains> =
    Mutex::new(Fountains { last: None, found: None, owed_bombs: 0.0, owed_puffs: 0.0, rng: 0x5DEE_CE66_D1CE_4E5B });

impl Fountains {
    fn unit(&mut self) -> f64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// How hard volcano `site` erupts at world time `ticks` (0 quiet to 1 at its height): episodes
/// `EPISODE` long, `QUIET` apart, each length and gap from the site's hash.
pub fn erupting(site: u32, ticks: u64) -> f32 {
    let h = |k: u32| {
        let mut v = site.wrapping_mul(0x9E37_79B1) ^ k.wrapping_mul(0x85EB_CA6B);
        v ^= v >> 15;
        v = v.wrapping_mul(0x2C1B_3C6D);
        v ^= v >> 12;
        (v & 0xFFFF) as f32 / 65535.0
    };
    let on = EPISODE.0 + (EPISODE.1 - EPISODE.0) * h(1);
    let off = QUIET.0 + (QUIET.1 - QUIET.0) * h(2);
    let cycle = on + off;
    let t = ((ticks as f64 / 20.0 + (h(3) * cycle) as f64) % cycle as f64) as f32;
    if t >= on {
        return 0.0;
    }
    // Swells in over a tenth of the episode and dies out over a fifth.
    (t / (0.1 * on)).min(1.0).min((on - t) / (0.2 * on))
}

fn frame(c: &Client) {
    let mut s = FOUNTAINS.lock().unwrap();
    let now = Instant::now();
    let dt = s
        .last
        .map_or(0.0, |l| now.duration_since(l).as_secs_f32())
        .min(0.25);
    s.last = Some(now);
    let level = if crate::mc_look::on() { 0 } else { FX_VOLCANO.get().clamp(0, 2) };
    let view = c.view();
    let (Some(seed), Some(me)) = (crate::ley::seed_here(&view), view.player_state()) else { return };
    if level == 0 {
        return;
    }
    let (px, pz) = (me.pos.x.floor() as i32, me.pos.z.floor() as i32);
    // The volcanoes round, worked out again every few seconds or 128 blocks.
    let stale = s
        .found
        .as_ref()
        .is_none_or(|(at, [x, z], _)| now.duration_since(*at).as_secs_f32() > 5.0 || (x - px).abs() > 128 || (z - pz).abs() > 128);
    if stale {
        let f = l::fields(seed);
        let mut near: Vec<_> = l::volcanoes_near(&f, px, pz, REACH)
            .into_iter()
            .filter(|v| v.erupts())
            .map(|v| {
                let d = ((v.x - px) as f64).hypot((v.z - pz) as f64);
                let site = (v.x as u32).wrapping_mul(73_856_093) ^ (v.z as u32).wrapping_mul(19_349_663);
                (d, [v.x as f64 + 0.5, v.floor_y() as f64 + 1.5, v.z as f64 + 0.5], (v.crater >> 4) as f64, site)
            })
            .filter(|n| n.0 <= REACH as f64)
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        near.truncate(MOST);
        s.found = Some((
            now,
            [px, pz],
            near.into_iter()
                .map(|(_, p, r, site)| (p, r, site))
                .collect(),
        ));
    }
    let list = s.found.as_ref().map(|f| f.2.clone()).unwrap_or_default();
    if list.is_empty() {
        return;
    }
    let ticks = view.day_time();
    let full = level as f32 / 2.0;
    let magma = MAGMA.id();
    for (at, crater, site) in list {
        let forced = FX_VOLCANO_ERUPT.get();
        let e = if forced >= 0.0 { forced.min(1.0) } else { erupting(site, ticks) };
        // The plume: always, thicker in an episode.
        s.owed_puffs += PUFFS * (0.35 + 0.65 * e) * dt;
        while s.owed_puffs >= 1.0 {
            s.owed_puffs -= 1.0;
            let (ox, oz) = ((s.unit() - 0.5) * crater, (s.unit() - 0.5) * crater);
            let rise = PUFF_RISE.0 + (PUFF_RISE.1 - PUFF_RISE.0) * s.unit() as f32;
            let v = [(s.unit() - 0.5) * 1.5, rise as f64, (s.unit() - 0.5) * 1.5];
            drop(
                c.spawn_particles(&PLUME, [at[0] + ox, at[1] + 4.0, at[2] + oz])
                    .velocity(v),
            );
        }
        if e <= 0.0 {
            continue;
        }
        // The fountain: bombs from the lake's middle, a cone of them up and out.
        s.owed_bombs += BOMBS * full * e * dt;
        let n = s.owed_bombs.floor() as u32;
        s.owed_bombs -= n as f32;
        for _ in 0..n {
            let up = BOMB_UP.0 + (BOMB_UP.1 - BOMB_UP.0) * (s.unit() as f32) * (0.6 + 0.4 * e);
            let a = s.unit() * std::f64::consts::TAU;
            let out = BOMB_OUT as f64 * s.unit().sqrt();
            let v = [a.cos() * out, up as f64, a.sin() * out];
            let spot = [at[0] + (s.unit() - 0.5) * crater * 0.4, at[1], at[2] + (s.unit() - 0.5) * crater * 0.4];
            drop(c.spawn_particles(&LAVA_BOMB, spot).velocity(v).block(magma));
        }
    }
}
