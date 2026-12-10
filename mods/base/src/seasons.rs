//! Grass and leaves follow the calendar: every biome's grass and foliage tints by the time of
//! year and how strongly the place's year swings (`vitals::foliage`), told to the engine
//! (`set_biome_tints`) four times a day, in dimensions with four seasons. Leaves turn by kind
//! (`base_api::trees::leaf_tint`): birches gold, oaks russet, evergreens not at all.

use std::sync::{Mutex, OnceLock};

use base_api::{CLIMATE, Climate, SEASONS, calendars};
use vitals::wild::Turn;
use vitals::{calendar, foliage};
use weft_sdk::*;

/// The colors change a quarter of a day at a time (the client blends every column again on a
/// change).
const EVERY: u64 = calendar::DAY_TICKS / 4;

/// Test only, for comparing with Minecraft + Bliss + Distant Horizons (Ronald, 11-05: "lets make
/// sure our tree colors match the bliss/dh ... As i want the trees also to match ideally for
/// testing"): leaves tinted as Minecraft's (`/rule base:mc_leaf_colours 1`): each base biome's
/// broadleaf leaves its Minecraft biome's foliage colour and its grass that biome's grass colour (the
/// colormaps at its temperature and downfall, read off Ronald's own client jar; not muted), evergreen
/// leaves as `mc_evergreen`, birch-like its fixed birch colour, and no seasonal turn (Bliss's seasons are off).
/// Water too, Minecraft's own colour (`mc_water`): base's is muted toward the sky it mirrors, for
/// the shader pack, so with no pack it stood grey-blue and flat beside vanilla's saturated blue
/// (Planner's plain-look sheet in Bliss's world, 11-06).
pub static MC_LEAF_COLOURS: Config<u32> = Config::named("mc_leaf_colours");

/// Minecraft's fixed leaf colours (`FoliageColor`): spruce's, birch's and the mangrove's.
const MC_SPRUCE: u32 = 0x619961;
const MC_BIRCH: u32 = 0x80a755;
const MC_MANGROVE: u32 = 0x92c648;

/// Minecraft's colour for base's evergreen leaves (`base_api::trees::EVERGREEN`) in a biome whose
/// foliage colour is `foliage`. Minecraft fixes it per block (spruce's, the mangrove's) and tints the
/// rest (jungle leaves) by the biome; base's evergreens share one tint kind per biome, so each biome
/// takes the colour of the evergreen it has: spruce's in the conifer biomes, the mangrove's in the
/// mangrove swamps, else the biome's foliage. All spruce-coloured, an imported jungle's leaves stood
/// grey-green beside vanilla's bright jungle green (mc1202 r1, `3-forest_oak` and `9-dawn_cathedral`).
fn mc_evergreen(id: u32, foliage: u32) -> u32 {
    use crate::worldgen::*;
    if [&TAIGA, &SNOWY, &SEQUOIA_GROVE, &WESTERN_REDWOODS, &MOUNTAINS]
        .iter()
        .any(|b| b.id() == id)
    {
        MC_SPRUCE
    } else if [&MC_MANGROVE_SWAMP, &MC_MANGROVE_SWAMP_DARK]
        .iter()
        .any(|b| b.id() == id)
    {
        MC_MANGROVE
    } else {
        foliage
    }
}

/// Minecraft's water colours (its biomes' `water_color`): most biomes', the swamp's, a warm and a
/// lukewarm ocean's.
const MC_WATER: u32 = 0x3f76e4;
const MC_SWAMP_WATER: u32 = 0x617b64;
const MC_WARM_WATER: u32 = 0x43d5ee;
const MC_LUKEWARM_WATER: u32 = 0x45adf2;
const MC_MANGROVE_WATER: u32 = 0x3a7a6a;
const MC_CHERRY_WATER: u32 = 0x5db7ef;
/// Minecraft's swamp grass where its noise is low (`GrassColorModifier.SWAMP`, `mcimport::swamp`).
const MC_SWAMP_DARK_GRASS: u32 = 0x4c763c;

/// Each base biome's Minecraft water colour (its nearest Minecraft biome's).
fn mc_water(id: u32) -> u32 {
    use crate::worldgen::*;
    if id == SWAMP.id() || id == MC_SWAMP_DARK.id() {
        MC_SWAMP_WATER
    } else if id == MC_MANGROVE_SWAMP.id() || id == MC_MANGROVE_SWAMP_DARK.id() {
        MC_MANGROVE_WATER
    } else if id == MC_CHERRY_GROVE.id() {
        MC_CHERRY_WATER
    } else if id == CORAL_REEF.id() {
        MC_WARM_WATER
    } else if id == LAGOON.id() {
        MC_LUKEWARM_WATER
    } else {
        MC_WATER
    }
}

/// Each base biome's nearest Minecraft biome's foliage and grass colours (its colormaps at that
/// biome's temperature and downfall; the swamp's fixed, the dark forest's grass darkened as
/// `DarkForestGrassColor`).
fn mc_foliage() -> Vec<(u32, u32, u32)> {
    use crate::worldgen::*;
    [
        (&PLAINS, 0x77ab2f, 0x91bd59),                   // plains
        (&FOREST, 0x59ae30, 0x79c05a),                   // forest
        (&BIRCH_FOREST, 0x6ba941, 0x88bb67),             // birch forest
        (&TAIGA, 0x68a464, 0x86b783),                    // taiga
        (&SNOWY, 0x60a17b, 0x80b497),                    // snowy plains
        (&DESERT, 0xaea42a, 0xbfb755),                   // desert
        (&SAVANNA, 0xaea42a, 0xbfb755),                  // savanna
        (&SWAMP, 0x6a7039, 0x6a7039),                    // swamp (fixed; its grass noise's light side)
        (&MC_SWAMP_DARK, 0x6a7039, MC_SWAMP_DARK_GRASS), // swamp, the noise's dark side
        (&MC_MANGROVE_SWAMP, 0x8db127, 0x6a7039),        // mangrove swamp (fixed foliage, swamp grass)
        (&MC_MANGROVE_SWAMP_DARK, 0x8db127, MC_SWAMP_DARK_GRASS),
        (&MC_CHERRY_GROVE, 0xb6db61, 0xb6db61),    // cherry grove (fixed)
        (&TROPICAL_FOREST, 0x30bb0b, 0x59c93c),    // jungle
        (&MOUNTAINS, 0x6da36b, 0x8ab689),          // windswept hills
        (&SEQUOIA_GROVE, 0x68a464, 0x86b87f),      // old growth spruce taiga
        (&WESTERN_REDWOODS, 0x68a464, 0x86b87f),   // old growth spruce taiga
        (&WOODED_PARKLAND, 0x6ba941, 0x88bb67),    // birch forest
        (&WOODLAND_HARDWOODS, 0x59ae30, 0x79c05a), // forest
        (&YORKSHIRE_MOOR, 0x6ba941, 0x88bb67),     // birch forest
        (&ZZ_CYPRESS_SWAMP, 0x6a7039, 0x6a7039),   // swamp (fixed)
        (&OLD_GROWTH_FOREST, 0x59ae30, 0x507a32),  // dark forest
        (&OCEAN, 0x71a74d, 0x8eb971),              // ocean
        (&LAGOON, 0x71a74d, 0x8eb971),             // lukewarm ocean (Minecraft's oceans share one)
        (&CORAL_REEF, 0x71a74d, 0x8eb971),         // warm ocean
        (&BEACH, 0x77ab2f, 0x91bd59),              // beach
    ]
    .into_iter()
    .map(|(b, f, g)| (b.id(), f, g))
    .chain(
        MC_OTHER_MODS
            .iter()
            .filter_map(|&(name, f, g)| Biome::lookup(name).map(|id| (id, f, g))),
    )
    .collect()
}

/// Other mods' biomes that Minecraft's import gives Minecraft's (`mcimport::map::biome`), with that
/// biome's fixed colours (its `effects` in 1.21.1's `worldgen/biome/*.json`): badlands, wooded and
/// eroded badlands are `animals:red_dunes`, their grass 0x90814d and foliage 0x9e814d, not the
/// colormaps (lod-ab 11-28: vd3b's wooded badlands hill dark olive-brown, ours green). Left out
/// when the mod isn't there.
const MC_OTHER_MODS: [(&str, u32, u32); 1] = [("animals:red_dunes", 0x9e814d, 0x90814d)];

/// The snow lying by height in each biome (`vitals::air::SnowProfile::pack`) as a tint kind no
/// block takes: the shader pack reads it per surface (`snow_profile` in `look.wgsl`), so a far
/// desert is no longer dusted with the snow where the player stands and winter lowers the snow on
/// far hills (terrain-wins, 12-02). Its default: no snow at any height.
pub static SNOW_LINE: TintKind = TintKind::named("base:snow_line");
/// The leaf litter's look by the season (`vitals::foliage::litter_tint`, variety B10): fresh in
/// autumn, weathered the rest of the year. Its default: the litter's own colours.
pub static LITTER: TintKind = TintKind::named("base:litter");
const NO_SNOW: u32 = 0x00_FF_FF;

/// The snow's tints are told again once they change, at most this often (ticks): a new tint list
/// makes the client blend its columns again.
const SNOW_RETELL: u64 = 600;

pub fn register(r: &mut Registry) {
    r.config(&MC_LEAF_COLOURS).choice(0, &["off", "on"]).world();
    r.tint_kind(&SNOW_LINE, NO_SNOW);
    r.world_tick(tick);
}

/// Every biome with a climate (any mod's), by id, found once.
fn biomes() -> &'static [(u32, Climate)] {
    static ALL: OnceLock<Vec<(u32, Climate)>> = OnceLock::new();
    ALL.get_or_init(|| {
        (0..4096)
            .filter_map(|id| CLIMATE.on_biome(id).map(|c| (id, c)))
            .collect()
    })
}

fn tick(w: &World) {
    // A second at a time, and only on a new quarter day (or a time set by hand), or when the
    // Minecraft colours were turned on or off (the setting, the Minecraft look, or no shader pack).
    // The Minecraft look (`mc_look.rs`, a client setting: in a game this process hosts, the host's
    // look; a dedicated server's is off) takes Minecraft's colours too.
    let mc = MC_LEAF_COLOURS.get() == 1 || crate::mc_look::on();
    // With no shader pack the game is to look like Minecraft (Ronald, 11-28): its biome colours
    // too, while the weather's snow stays ours.
    let colours = mc || weft_sdk::settings::SHADER_PACK.get().is_empty();
    if w.game_time() % 20 != 0 || (!colours && SEASONS.on_dimension(w.dimension()).unwrap_or(0) != calendars::FOUR) {
        return;
    }
    let time = w.day_time();
    let quarter = (time / EVERY) * 2 + colours as u64;
    // The day's time jumped (`/season`, `/time set`, a night slept): moved by other than the game's
    // own ticks since the last look. The weather's snow is then worked out again before it is
    // passed on, and told at once whatever `SNOW_RETELL` says.
    static SEEN: Mutex<Vec<(u32, u64, u64)>> = Mutex::new(Vec::new());
    let jumped = {
        let mut seen = SEEN.lock().unwrap();
        let game = w.game_time();
        let jumped = seen
            .iter()
            .find(|s| s.0 == w.dimension())
            .is_some_and(|s| time != s.1 && time.wrapping_sub(s.1) != game.wrapping_sub(s.2));
        seen.retain(|s| s.0 != w.dimension());
        seen.push((w.dimension(), time, game));
        jumped
    };
    if jumped && !mc {
        crate::weather::refresh(w);
    }
    // The snow lying by height (`weather::snow_profiles`): told with the colours, and again on its
    // own once it changes, at most every `SNOW_RETELL` ticks (at once after a jump).
    let snow = if mc { Vec::new() } else { crate::weather::snow_profiles() };
    type Told = (u32, u64, Vec<(u32, u32)>, u64);
    static TOLD: Mutex<Vec<Told>> = Mutex::new(Vec::new());
    {
        let mut told = TOLD.lock().unwrap();
        let now = w.game_time();
        match told.iter_mut().find(|t| t.0 == w.dimension()) {
            Some(t) if t.1 == quarter && (t.2 == snow || (now < t.3 + SNOW_RETELL && !jumped)) => return,
            Some(t) => *t = (t.0, quarter, snow.clone(), now),
            None => told.push((w.dimension(), quarter, snow.clone(), now)),
        }
    }
    let leaf_kinds = [&tints::FOLIAGE, &base_api::trees::EVERGREEN, &base_api::trees::YELLOW_LEAVES];
    if colours {
        let mut tints = Vec::new();
        for (id, colour, grass) in mc_foliage() {
            tints.push((id, &tints::FOLIAGE, colour));
            tints.push((id, &tints::GRASS, grass));
            tints.push((id, &base_api::trees::EVERGREEN, mc_evergreen(id, colour)));
            tints.push((id, &base_api::trees::YELLOW_LEAVES, MC_BIRCH));
        }
        for &(id, _) in biomes() {
            tints.push((id, &tints::WATER, mc_water(id)));
        }
        tints.extend(snow.iter().map(|&(id, packed)| (id, &SNOW_LINE, packed)));
        w.set_biome_tints(&tints);
        return;
    }
    let day = (time / EVERY) as f32 / 4.0 % calendar::YEAR_DAYS as f32;
    // Leaves, water and grass as base has them first (after the Minecraft colours were on, they stayed).
    let mut tints: Vec<(u32, &TintKind, u32)> = Vec::new();
    for &(id, _) in biomes() {
        for kind in leaf_kinds.into_iter().chain([&tints::WATER, &tints::GRASS]) {
            tints.push((id, kind, w.content_tint(id, kind)));
        }
    }
    for &(id, c) in biomes() {
        // Where the rain makes the year (the llanos, the Pantanal), the grass follows it.
        let rainy = foliage::rain_strength(c.seasons, c.rain);
        if rainy > 0.0 {
            let base = w.content_tint(id, &tints::GRASS);
            let now = foliage::rain_tint(base, day, c.rain, rainy);
            if now != base {
                tints.push((id, &tints::GRASS, now));
            }
        }
        if let Some(&(_, packed)) = snow.iter().find(|s| s.0 == id) {
            tints.push((id, &SNOW_LINE, packed));
        }
        let strength = foliage::strength(c.seasons);
        if strength <= 0.0 {
            continue;
        }
        tints.push((id, &LITTER, foliage::litter_tint(day, strength)));
        // Grass, and the leaves that turn (evergreens keep the biome's color).
        let turning = [Turn::Yellow, Turn::Orange, Turn::Red]
            .into_iter()
            .filter_map(|t| {
                t.autumn()
                    .map(|a| (base_api::trees::leaf_tint(t), foliage::Part::Leaves { autumn: a }))
            });
        for (kind, part) in std::iter::once((&tints::GRASS, foliage::Part::Grass)).chain(turning) {
            let base = w.content_tint(id, kind);
            let now = foliage::tint(base, part, day, strength);
            if now != base {
                tints.push((id, kind, now));
            }
        }
    }
    w.set_biome_tints(&tints);
}
