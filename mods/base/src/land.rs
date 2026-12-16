//! The overworld's land (`reports/world-looks.md`, change 5): its shape, where each biome stands,
//! snow on the heights, and bare rock on steep faces. The numbers and the shapes are in
//! `base_api::land`; other mods edit the terrain by the names here (`base:desert`,
//! `base:mountains`, `base:snow`, the features `mountains`, `mesas`, `rivers`).

use base_api::land as l;
use weft_sdk::terrain::*;
use weft_sdk::*;

use crate::blocks::*;
use crate::worldgen::SEA;

/// The overworld's terrain.
pub fn terrain(r: &mut Registry) {
    let t = land(r.terrain(&crate::OVERWORLD), l::features());
    let t = coasts(t);
    let mut t = heights(t);
    // Giant sequoia groves, on the mountains' front slopes (`base_api::land::SEQUOIA_AREA`).
    t = t.rule(
        BiomeRule::new("sequoia_grove")
            .height(SEA + l::SEQUOIA_RISE.0..=SEA + l::SEQUOIA_RISE.1)
            .field(l::SEQUOIA_FIELD, l::SEQUOIA_GROVE..),
    );
    for (biome, bed) in l::RIVER_BEDS {
        let mut rule = BiomeRule::new(biome).deep_top(bed, SEA);
        // Swamps only on low land, where water stands.
        if biome == "swamp" {
            rule = rule.height(..=SEA + l::SWAMP_TOP).continent(0.1..);
        }
        // Cypress swamps on the same low land, in their patches of the cooler wet climate
        // (`base_api::land::CYPRESS_AREA`; the climate is the biome's `cooled` and `humidity`).
        if biome == "zz_cypress_swamp" {
            rule = rule
                .height(..=SEA + l::SWAMP_TOP)
                .continent(0.1..)
                .field(l::CYPRESS_FIELD, l::CYPRESS_FROM..);
        }
        // Old growth in its patches of the temperate wet land, up to its height
        // (`base_api::land::OLD_GROWTH_AREA`).
        // Coast redwoods in their patches of the wet coast, up to their height
        // (`base_api::land::REDWOODS_AREA`).
        if biome == "western_redwoods" {
            rule = rule
                .height(..=SEA + l::REDWOODS_TOP)
                .field(l::REDWOODS_FIELD, l::REDWOODS_FROM..);
        }
        // Heather moor in its patches of the cool damp uplands (`base_api::land::MOOR_AREA`).
        if biome == "yorkshire_moor" {
            rule = rule
                .height(SEA + l::MOOR_RISE..)
                .field(l::MOOR_FIELD, l::MOOR_FROM..);
        }
        if biome == "old_growth_forest" {
            rule = rule
                .height(..=SEA + l::OLD_GROWTH_TOP)
                .field(l::OLD_GROWTH_FIELD, l::OLD_GROWTH_FROM..);
        }
        t = t.rule(rule);
    }
    finish(t);

    crate::developer::page(r.config(&MOUTH_LAP).bool(false));
    crate::developer::page(r.config(&DECO_LAP).bool(false));
    crate::developer::page(r.config(&DECO_CUTS).bool(true));
    // chiacraft (cave-mouth-fast): cave mouths ask a column only when their search reaches it (on since nc93).
    crate::developer::page(r.config(&MOUTH_LAZY).bool(true));
    // chiacraft (finish pool F2): rock faces' falls and tarn water's tarns per cube column; on by
    // default since landmarks-column (12-06).
    crate::developer::page(r.config(&COLUMN_SKIPS).bool(true));
    // chiacraft (tarn-touch): tarn water says it touches a cube only where a column's water reaches
    // over that column's ground in it; on by default since tree-point-on (off: every cube under the
    // highest tarn near).
    crate::developer::page(r.config(&TARN_TOUCH).bool(true));
    // finish pool S5b: what each says of the trees (distant trees read as points where nothing
    // after them may write). Rock faces, cave mouths, glaciers, the fray and sea sand write only
    // at or under their column's ground (`spares_trees`); tarns, coral, landmarks and tropical
    // water write water, rock or coral over it whatever is there, so they say where they may
    // (`touches`: their own early returns, which leave a cube untouched).
    r.decoration(rock_faces)
        .dimension(&crate::OVERWORLD)
        .spares_trees();
    r.decoration(rock_faces)
        .dimension(&crate::MC_FOREST)
        .spares_trees();
    r.decoration(cave_mouths)
        .dimension(&crate::OVERWORLD)
        .spares_trees();
    r.decoration(cave_mouths)
        .dimension(&crate::MC_FOREST)
        .spares_trees();
    r.decoration(glaciers)
        .dimension(&crate::OVERWORLD)
        .spares_trees();
    r.decoration(glaciers)
        .dimension(&crate::MC_FOREST)
        .spares_trees();
    r.decoration(tarn_water)
        .dimension(&crate::OVERWORLD)
        .touches(tarn_touches);
    r.decoration(tarn_water)
        .dimension(&crate::MC_FOREST)
        .touches(tarn_touches);
    // Not in the test world: its biomes are the mix's, not the overworld's climate, and the fray
    // put the overworld's taiga and snowy plains ground (snowy grass, podzol) in its old growth.
    r.decoration(fray_borders)
        .dimension(&crate::OVERWORLD)
        .spares_trees();
    r.decoration(sea_sand)
        .dimension(&crate::OVERWORLD)
        .spares_trees();
    r.decoration(sea_sand)
        .dimension(&crate::MC_FOREST)
        .spares_trees();
    r.decoration(coral)
        .dimension(&crate::OVERWORLD)
        .touches(coral_touches);
    r.decoration(landmarks)
        .dimension(&crate::OVERWORLD)
        .touches(landmarks_touch);
    r.decoration(tropical_water)
        .dimension(&crate::OVERWORLD)
        .touches(tropical_touches);
}

/// finish pool S5b: whether `landmarks` may write into the cube at `[ox, oy, oz]`: its own early
/// returns (a cube under every column's ground, no landmark near), `landmarks_near` whether or not
/// `COLUMN_SKIPS` is on (it is the sites near, which `landmarks` then places).
fn landmarks_touch(seed: u64, dimension: u32, [ox, oy, oz]: [i32; 3], cols: Option<&[Column; 256]>) -> bool {
    if let Some(cols) = cols
        && oy + 15 < cols.iter().map(|c| c.height).min().unwrap_or(i32::MIN) - l::CRATER_METEORITE_DEPTH.1.max(2)
    {
        return false;
    }
    landmarks_near(&l::fields(seed), seed, dimension, ox, oz)
}

/// finish pool S5b: whether `tarn_water` may write into the cube: its own early returns.
///
/// chiacraft (tarn-touch, 12-02): only its water over a column's ground can take a tree's block (the
/// stone it lays goes at or under the ground, into air), so it touches only where a column's water
/// level reaches over that column's ground inside the cube: the levels `tarn_water` reads, kept for
/// it (upstream S5b: every cube under the highest tarn near, 3,210 of popQ's 3,664 cubes not spared).
fn tarn_touches(seed: u64, dimension: u32, [ox, oy, oz]: [i32; 3], cols: Option<&[Column; 256]>) -> bool {
    let Some(cols) = cols else { return false };
    let lowest = cols.iter().map(|c| c.height).min().unwrap_or(0);
    if oy + 15 < lowest - 1 || oy + 15 <= SEA {
        return false;
    }
    let shared = COLUMN_SKIPS
        .get()
        .then(|| tarn_shared(seed, dimension, ox, oz));
    let top = match &shared {
        Some(t) => t.top,
        None => tarn_column(seed, ox, oz, |c| c.top),
    };
    if top.is_none_or(|top| oy > top) {
        return false;
    }
    if !TARN_TOUCH.get() {
        return true;
    }
    let f = l::fields(seed);
    cols.iter().enumerate().any(|(i, c)| {
        let over = oy.max(c.height + 1);
        over <= oy + 15 && tarn_level_kept(&shared, seed, ox, oz, i, &f).is_some_and(|level| level >= over)
    })
}

/// finish pool S5b: whether `tropical_water` may write into the cube: its own early returns (its
/// biome in the cube, the cube about the sea's level).
fn tropical_touches(_: u64, _: u32, [_, oy, _]: [i32; 3], cols: Option<&[Column; 256]>) -> bool {
    let Some(cols) = cols else { return false };
    let tropical = crate::worldgen::TROPICAL_FOREST.id();
    cols.iter().any(|c| c.biome == tropical) && oy <= SEA + l::IGAPO_RISE.max(l::IGARAPE_RISE) && oy + 15 >= SEA - 1
}

/// finish pool S5b: whether `coral` may write into the cube: its own early returns.
fn coral_touches(_: u64, _: u32, [_, oy, _]: [i32; 3], cols: Option<&[Column; 256]>) -> bool {
    let Some(cols) = cols else { return false };
    let (reef, lagoon) = (crate::worldgen::CORAL_REEF.id(), crate::worldgen::LAGOON.id());
    oy <= SEA && oy + 15 >= SEA - 8 && cols.iter().any(|c| c.biome == reef || c.biome == lagoon)
}

/// The overworld's land, for it and for the test world on the same seed (`MC_FOREST`): its stone,
/// sea and continents, the fields the rules ask for (the mountains, the sequoia groves, the snow's
/// drifts), then the features. Biomes shape the land through their climate, not their borders, so
/// nothing seams: the cold flattens hills into tundra, deserts get dunes and mesas, rivers run
/// where it's wet enough.
fn land(t: TerrainBuilder<'_>, features: Vec<Landform>) -> TerrainBuilder<'_> {
    let mut t = t
        .stone("stone")
        .base_height(SEA as f64)
        .continent_scale(l::CONTINENT_SCALE)
        .sea(SEA, "water");
    for (name, field) in l::rule_fields() {
        t = t.field(name, field);
    }
    for f in features {
        t = t.landform(f);
    }
    t
}

/// The coasts' rules: the warm seas' reefs and lagoons, the ocean, the cold coast's snow and the
/// beach.
fn coasts(t: TerrainBuilder<'_>) -> TerrainBuilder<'_> {
    // Biomes bring their climate and surface; rules only add where else they must hold. The sea
    // is the ocean's out to the coast; water inland (rivers, lakes) belongs to the land around it
    // and lies on its own bed (`RIVER_BEDS`).
    // Warm shallow seas first (`base_api::land::reef_part`): the reef's top 2 under the surface,
    // the lagoon's floor 3-5 under, in warm water near the coasts.
    // A fjord's floor is the sea's, however far inland it reaches (`base_api::land::fjords`).
    t.rule(
        BiomeRule::new("ocean")
            .named("fjord")
            .height(..=SEA - 2)
            .field(l::FJORD_FIELD, 0.3..),
    )
    .rule(
        BiomeRule::new("coral_reef")
            .height(SEA - 2..=SEA - 2)
            .temperature(l::REEF_WARM_RULE..)
            .continent(..l::REEF_COAST),
    )
    .rule(
        BiomeRule::new("lagoon")
            .height(SEA - l::REEF_LAGOON.1..=SEA - l::REEF_LAGOON.0)
            .temperature(l::REEF_WARM_RULE..)
            .continent(..l::REEF_COAST),
    )
    // The volcanic coasts (`base_api::land::basalt_coast`, `BLACK_SAND_AREA`), before the
    // sea's floor and the beaches: the basalt columns' tops black over the shore and the
    // causeway's steps out of the sea (the cliff's faces are the steep faces' basalt), only low
    // by the sea, so with the basalt coasts off the beach keeps its sand; then black sand on the
    // shallows and the beaches, cold coasts too (Iceland's).
    .rule(
        BiomeRule::new("beach")
            .named("basalt_causeway")
            .height(SEA - l::BASALT_SHELF..=SEA + l::BASALT_STEPS)
            .field(l::BLACK_SAND_FIELD, l::BASALT_FROM..)
            .surface("polished_basalt", "smooth_basalt", 3),
    )
    .rule(
        BiomeRule::new("ocean")
            .named("black_sand_shallows")
            .height(SEA - 8..=SEA - 2)
            .continent(..l::OCEAN_CONTINENT)
            .field(l::BLACK_SAND_FIELD, 0.5..)
            .surface("black_sand", "black_sand", 3),
    )
    .rule(
        BiomeRule::new("ocean")
            .height(..=SEA - 2)
            .continent(..l::OCEAN_CONTINENT),
    )
    .rule(
        BiomeRule::new("beach")
            .named("black_sand_beach")
            .height(..=SEA + 1)
            .continent(..l::BEACH_CONTINENT)
            .field(l::BLACK_SAND_FIELD, 0.5..)
            .surface("black_sand", "black_sand", 3),
    )
    .rule(
        BiomeRule::new("snowy_plains")
            .named("snowy_coast")
            .height(..=SEA + 1)
            .continent(..l::BEACH_CONTINENT),
    )
    .rule(
        BiomeRule::new("beach")
            .height(..=SEA + 1)
            .continent(..l::BEACH_CONTINENT),
    )
}

/// The heights' rules: snow over its line, then bare rock, then alpine ground to the treeline (the
/// mountains' biome over it; under it the climate's biomes, cooled by the height).
fn heights(mut t: TerrainBuilder<'_>) -> TerrainBuilder<'_> {
    // Snow on the heights (`base_api::land::snowy`): where the climate cooled by the height and the
    // slope's aspect is cold enough (one smooth line, terrain-wins 12-02), `SNOW_DRIFT` blocks lower
    // in drifts, never on the steepest ridges. The ground is the mountains' (their climate), only
    // its surface is snow.
    let snow = |name: &str, cold: f64| {
        BiomeRule::new("mountains")
            .named(name)
            .height(l::snow_line_lowest()..)
            .cooled(l::SNOW_COLD_FIELD, ..cold, l::SNOW_COOLING, SEA)
            .field(l::SNOW_STEEP_FIELD, ..0.5)
            .surface("snow", "snow", l::SNOW_DEPTH - 1)
            .bare_above(i32::MAX)
    };
    // Volcanoes (`base_api::land::volcanoes`, `notes/LAND_WONDERS.md`): on the field of the same
    // sites as their cones, from the top: the crater's magma under its lava lake and the glowing
    // flows near the top over the snow, then (under the snow) the ash, the cooled flows and the
    // basalt, the land's own biome round the foot. The mountains' biome (its climate and
    // animals), with these surfaces; never bare.
    let volcano = |name: &str, from: f64, top: &str, filler: &str, depth: i32| {
        BiomeRule::new("mountains")
            .named(name)
            .height(SEA + 1..)
            .field(l::VOLCANO_FIELD, from..)
            .surface(top, filler, depth)
            .bare_above(i32::MAX)
    };
    let flows = |name: &str, from: f64, to: f64, top: &str, filler: &str| {
        volcano(name, from, top, filler, 3)
            .field(l::VOLCANO_FIELD, from..to)
            .field(l::VOLCANO_FLOW_FIELD, l::VOLCANO_FLOW_LINE..)
    };
    // Calderas and cinder cones (the same module, sites of their own): over the snow, as the
    // crater's magma. A caldera's cinder island, the clay bed under its lake, its walls; the land's
    // own outside. A cinder cone's red scoria round its crater, black cinders down its flanks.
    let site = |name: &str, field: &'static str, from: f64, top: &str, filler: &str| {
        BiomeRule::new("mountains")
            .named(name)
            .height(SEA + 1..)
            .field(field, from..)
            .surface(top, filler, 3)
            .bare_above(i32::MAX)
    };
    let ring = |share: f64| 1.0 - share * share;
    let caldera_floor = l::CALDERA_CRATER * l::VOLCANO_FLOOR;
    t = t
        .rule(site("caldera_island", l::CALDERA_FIELD, ring(l::CALDERA_CRATER * l::CALDERA_ISLAND), "blackstone", "tuff"))
        .rule(site("caldera_bed", l::CALDERA_FIELD, ring(caldera_floor), "clay", "gravel"))
        .rule(site("caldera_wall", l::CALDERA_FIELD, ring(l::CALDERA_CRATER), "tuff", "smooth_basalt"))
        // The cinder cones on the same field, under 0 (`base_api::land::cone_sites`).
        .rule(
            site("cinder_crater", l::CINDER_FIELD, ring(l::CINDER_CRATER), "red_terracotta", "blackstone")
                .field(l::CINDER_FIELD, ..=-ring(l::CINDER_CRATER)),
        )
        .rule(site("cinder_cone", l::CINDER_FIELD, 0.1, "blackstone", "tuff").field(l::CINDER_FIELD, ..=-0.1));
    t = t
        .rule(volcano("volcano_crater", l::VOLCANO_MAGMA_FROM, "magma_block", "blackstone", 3).height(SEA + l::VOLCANO_CRATER_RISE..))
        .rule(flows("volcano_hot_flow", l::VOLCANO_FLOW_HOT, l::VOLCANO_MAGMA_FROM, "magma_block", "blackstone"));
    // Flowing glaciers (`base_api::land::glaciers`, ice as height): over the snow line the snow
    // lies on them; crevasses show blue through it. Under the snow line (after the snow) the bare
    // tongue's glacier ice down to its snout, gravel moraines along its sides and across the
    // valley under the snout. On the same fields as the ice's shape; the cold from the field cooled
    // by the column's height (the ice's top), as the snow's.
    let tongue = l::SNOW_COLD + l::GLACIER_TONGUE * l::SNOW_COOLING;
    let moraine_end = l::SNOW_COLD + (l::GLACIER_TONGUE + l::GLACIER_MORAINE_OUT) * l::SNOW_COOLING;
    let glacier = |name: &str, from: f64, top: &str| {
        BiomeRule::new("mountains")
            .named(name)
            .height(SEA + 1..)
            .field(l::GLACIER_FIELD, from..)
            .cooled(l::GLACIER_COLD_FIELD, ..tongue, l::SNOW_COOLING, SEA)
            .surface(top, top, 4)
            .bare_above(i32::MAX)
    };
    t = t.rule(glacier("glacier_crevasse", 0.5, "blue_ice").field(l::CREVASSE_FIELD, ..l::GLACIER_CREVASSE_WIDTH));
    t = t
        .rule(snow("snow", l::SNOW_COLD))
        .rule(snow("snow_drift", l::SNOW_COLD + l::SNOW_DRIFT as f64 * l::SNOW_COOLING).field(l::SNOW_DRIFT_FIELD, l::SNOW_DRIFT_FROM..));
    t = t
        .rule(flows("volcano_flow", l::VOLCANO_BASALT_FROM, l::VOLCANO_FLOW_HOT, "blackstone", "smooth_basalt"))
        .rule(volcano("volcano_ash", l::VOLCANO_ASH_FROM, "tuff", "smooth_basalt", 4))
        .rule(volcano("volcano_basalt", l::VOLCANO_BASALT_FROM, "smooth_basalt", "smooth_basalt", 4));
    // Lava fields (`base_api::land::LAVA_FIELD_AREA`): black rough `aa` where their roughness is up,
    // grey smooth pahoehoe where it is down; the volcanoes' own surfaces win on their cones.
    let lava = |name: &str, top: &str| {
        BiomeRule::new("mountains")
            .named(name)
            .height(SEA + 1..)
            .field(l::LAVA_FIELD_FIELD, 0.5..)
            .surface(top, "smooth_basalt", 4)
            .bare_above(i32::MAX)
    };
    t = t
        .rule(lava("lava_field_aa", "blackstone").field(l::LAVA_FIELD_FIELD, l::LAVA_AA_FROM..))
        .rule(lava("lava_field_pahoehoe", "smooth_basalt"));
    // A salt flat's crust (`base_api::land::salt_flats`): white over sand, only at its level, so
    // with the salt flats off the desert keeps its sand.
    t = t.rule(
        BiomeRule::new("desert")
            .named("salt_flat")
            .height(..=SEA + l::SALT_LEVEL + 1)
            .field(l::SALT_FIELD, 0.85..)
            .surface("calcite", "sand", 2),
    );
    // A tepui's top (`base_api::land::tepuis`): bog and shrubs on the rock, a savanna's sparse
    // growth; its walls the steep faces' striped rock. Only high over the lowland, so with the
    // tepuis off their patches keep the forest's ground.
    t = t.rule(
        BiomeRule::new("savanna")
            .named("tepui_top")
            .height(SEA + l::TEPUI_LOW as i32..)
            .field(l::TEPUI_FIELD, 0.9..)
            .surface("podzol", "dirt", 2),
    );
    t = t
        .rule(
            BiomeRule::new("mountains")
                .named("glacier_side_moraine")
                .height(SEA + 1..)
                .field(l::MORAINE_FIELD, 0.3..)
                .cooled(l::GLACIER_COLD_FIELD, ..tongue, l::SNOW_COOLING, SEA)
                .surface("gravel", "gravel", 3)
                .bare_above(i32::MAX),
        )
        .rule(glacier("glacier", 0.1, "glacier_ice"))
        .rule(
            BiomeRule::new("mountains")
                .named("glacier_end_moraine")
                .height(SEA + 1..)
                .field(l::GLACIER_FIELD, 0.1..)
                .cooled(l::GLACIER_COLD_FIELD, tongue..moraine_end, l::SNOW_COOLING, SEA)
                .surface("gravel", "gravel", 3)
                .bare_above(i32::MAX),
        );
    // Geothermal basins (`base_api::land::geothermal`): round each vent (`VENT_FIELD`) its pool's
    // bed, then the orange and the yellow mats, Grand Prismatic's rings; the basin's white sinter
    // flat (`GEO_FIELD`) round them; the land's own biome past it. The decoration
    // (`crate::volcanoes`) digs the pools and builds the cones and mud pots on the same vents.
    let geo = |name: &str, field: &'static str, from: f64, top: &str, filler: &str| {
        BiomeRule::new("mountains")
            .named(name)
            .height(SEA + 1..)
            .field(field, from..)
            .field(l::GEO_FIELD, l::GEO_KEEP..)
            .surface(top, filler, 2)
            .bare_above(i32::MAX)
    };
    t = t
        .rule(geo("vent_pool", l::VENT_FIELD, l::VENT_POOL_FROM, "cyan_terracotta", "calcite"))
        .rule(geo("vent_orange_mat", l::VENT_FIELD, l::VENT_ORANGE_FROM, "orange_terracotta", "calcite"))
        .rule(geo("vent_yellow_mat", l::VENT_FIELD, l::VENT_YELLOW_FROM, "yellow_terracotta", "calcite"))
        .rule(geo("geothermal_sinter", l::GEO_FIELD, l::GEO_SINTER_FROM, "calcite", "calcite"));
    // The mountains' bands on the same cooled field as the snow (terrain-wins step 2): bare rock
    // `ROCK_BELOW` under the snow line, alpine ground from the treeline `TREELINE_BELOW` under it
    // (its trees taken away by the scatters' `thin_by_height`); under the treeline, the climate's
    // own biomes (`BIOME_COOLING`: taiga up a temperate range's flank).
    // Both on the ragged band (`ALPINE_COLD_FIELD`: the snow's field moved up and down by noise,
    // `ALPINE_WANDER`, `ALPINE_PATCHES`), so neither begins on a contour.
    let band = |name: &str, cold: f64, below: f64| {
        BiomeRule::new("mountains")
            .named(name)
            .height(l::snow_line_lowest() - below as i32 - l::ALPINE_REACH..)
            .cooled(l::ALPINE_COLD_FIELD, ..cold, l::SNOW_COOLING, SEA)
    };
    t.rule(band("mountain_rock", l::ROCK_COLD, l::ROCK_BELOW).bare_above(i32::MIN))
        .rule(band("alpine", l::TREE_COLD, l::TREELINE_BELOW).deep_top("gravel", SEA))
        // A creek in the mountains lies on gravel.
        .rule(
            BiomeRule::new("mountains")
                .height(..=SEA)
                .field(l::MOUNTAINS_FIELD, l::MOUNTAIN_BIOME..)
                .deep_top("gravel", SEA),
        )
}

/// What every terrain on the overworld's land ends with: the deep caves, lava, the far crowns'
/// leaves and the steep faces' bare rock.
fn finish(t: TerrainBuilder<'_>) {
    t.cave_biome("deep_caves", 24, 96.0, 0.25)
        .caves(Caves::new("lava", i32::MIN, 11))
        // Distant terrain runs no decorations: it asks this what its steep faces show.
        // Far crowns' leaves by the season (a bloom over out of its months).
        .far_leaves(crate::blocks::far_leaves)
        // chiacraft (far-inland-water): the water decorations put over the land above the sea
        // (tarns, calderas' lakes), for the far view.
        .far_water(|seed, x, z, _ground| l::far_water(&l::fields(seed), x, z))
        .faces(l::SNOW_FALL, |f| {
            let [x, _, z] = f.pos();
            // A steep cell is asked once for its top and once per wall band down, the same column
            // each time: its rocks (the climate, the areas, the surface) are worked out once.
            let key = (f.seed(), x, z, f.height());
            let rocks = FACE_ROCKS.with(|c| match c.get() {
                Some((k, rocks)) if k == key => rocks,
                _ => {
                    let rocks = l::rock_set(&l::fields(f.seed()), x * 16, z * 16, f.height(), SAND.is(f.surface_block()));
                    c.set(Some((key, rocks)));
                    rocks
                }
            });
            if let Some(rock) = bare(f.seed(), f.pos(), f.block(), f.fall(), f.biome(), rocks) {
                f.set(rock);
            }
        });
}

/// The Minecraft forest test world's terrain (`base_api::land::MC_MIX`): the overworld's land, its
/// coasts and heights, and the rest shared out among Minecraft's temperate forest biomes by the mix
/// field, each with its river bed (`RIVER_BEDS`).
pub fn mc_forest_terrain(r: &mut Registry) {
    let t = land(r.terrain(&crate::MC_FOREST), l::features()).field(l::MC_MIX_FIELD, l::mc_mix_field());
    let mut t = heights(coasts(t));
    let cuts = l::mc_mix_cuts();
    let mut low = f64::NEG_INFINITY;
    for (i, &(biome, _)) in l::MC_MIX.iter().enumerate() {
        let bed = l::RIVER_BEDS
            .iter()
            .find(|e| e.0 == biome)
            .map_or("sand", |e| e.1);
        let rule = BiomeRule::new(biome)
            .named(&format!("mc_{biome}"))
            .deep_top(bed, SEA);
        t = t.rule(if i + 1 < l::MC_MIX.len() { rule.field(l::MC_MIX_FIELD, low..cuts[i]) } else { rule });
        low = cuts[i];
    }
    finish(t);
}

/// A steep column (seed, x, z, height) and its rocks.
type FaceRocks = Option<((u64, i32, i32, i32), l::RockSet)>;

thread_local! {
    /// The last steep column's rocks (`faces`).
    static FACE_ROCKS: std::cell::Cell<FaceRocks> = const { std::cell::Cell::new(None) };
}

static WET: Tag = Tag::named("wet");
static WOODS: Tag = Tag::named("forest");

/// Whether ground that falls `fall` blocks to its lowest neighbour is a bare rock face (no soil:
/// no plants, trees or boulders stand there).
pub fn rock_face(fall: i32) -> bool {
    fall >= l::ROCK_FALL
}

/// Whether a dimension stands on the overworld's land (the overworld, and the test world on its
/// seed, `MC_FOREST`): its columns' heights are the overworld's (`OVERWORLD.column`).
pub fn overworld_land(dimension: u32) -> bool {
    dimension == crate::OVERWORLD.id() || dimension == crate::MC_FOREST.id()
}

/// The dimension whose columns a site in `dimension` stands on (its own: the test world's land is
/// the overworld's, its biomes are not).
fn land_of(dimension: u32) -> &'static Dimension {
    if dimension == crate::MC_FOREST.id() { &crate::MC_FOREST } else { &crate::OVERWORLD }
}

/// Whether a scatter's site (`Site::pos`, the block above the ground) in the overworld stands on a
/// bare rock face, for trees and boulders to skip: a site can't see the cube, so this asks the
/// terrain for the neighbouring columns.
pub fn site_on_rock(seed: u64, dimension: u32, [x, _, z]: [i32; 3]) -> bool {
    if !overworld_land(dimension) {
        return false;
    }
    let dim = land_of(dimension);
    let h = dim.column(seed, x, z).height;
    let fall = [(1, 0), (-1, 0), (0, 1), (0, -1)]
        .iter()
        .map(|&(dx, dz)| h - dim.column(seed, x + dx, z + dz).height)
        .max()
        .unwrap_or(0);
    rock_face(fall)
}

/// Whether a scatter's site in the overworld stands at the foot of a wall: ground `WALL_RISE` or
/// more blocks higher within `WALL_REACH` (a karst tower, a cliff, a rock face), where a tree's
/// crown would press against the rock; trees and shrubs skip it, boulders (fallen rock) don't.
/// It looks along the eight directions at 2 and 4 blocks, and beside the site: a crown reaches
/// three to five blocks (the first rule, 2 blocks, left the towers' crowns as they were).
pub fn site_under_wall(seed: u64, dimension: u32, [x, _, z]: [i32; 3]) -> bool {
    if !overworld_land(dimension) {
        return false;
    }
    let dim = land_of(dimension);
    let h = dim.column(seed, x, z).height;
    let high = |dx: i32, dz: i32| dim.column(seed, x + dx, z + dz).height - h >= WALL_RISE;
    const DIRS: [(i32, i32); 8] = [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)];
    DIRS[..4].iter().any(|&(dx, dz)| high(dx, dz))
        || [WALL_REACH / 2, WALL_REACH]
            .iter()
            .any(|&d| DIRS.iter().any(|&(dx, dz)| high(dx * d, dz * d)))
}

/// A wall this many blocks over a site's ground, this near, keeps trees off it (`site_under_wall`).
pub const WALL_RISE: i32 = 4;
pub const WALL_REACH: i32 = 4;

/// How far the ground of column (`wx`, `wz`), `height` high, falls to its lowest neighbour.
pub fn fall(g: &Gen, wx: i32, wz: i32, height: i32) -> i32 {
    [(1, 0), (-1, 0), (0, 1), (0, -1)]
        .iter()
        .map(|&(dx, dz)| height - g.column(wx + dx, wz + dz).height)
        .max()
        .unwrap_or(0)
}

/// What a rock face makes of `block` at `pos` in `biome`, if it's soil or stone that goes bare
/// there (`fall` blocks to the lowest neighbour); `None` keeps it. The face shows its column's
/// rocks (`rocks`, `base_api::land::rock_set`): strata, slate, granite or limestone in patches.
fn bare(seed: u64, pos: [i32; 3], block: u32, fall: i32, biome: u32, rocks: l::RockSet) -> Option<u32> {
    let face = |pos| rock(rocks.block(seed, pos, WET.on_biome(biome) || WOODS.on_biome(biome)));
    if fall >= l::SNOW_FALL && SNOW.is(block) && fall < rocks.bare_from() {
        return Some(face(pos));
    }
    if fall < rocks.bare_from() {
        return None;
    }
    let soil = [GRASS.id(), SNOWY_GRASS.id(), DIRT.id(), PODZOL.id(), SNOW.id(), GRAVEL.id(), SAND.id(), SANDSTONE.id(), STONE.id()];
    soil.contains(&block).then(|| face(pos))
}

/// A rock's block by its name in `base_api::land`.
fn rock(name: &str) -> u32 {
    match name {
        "granite" => GRANITE.id(),
        "slate" => SLATE.id(),
        "limestone" => LIMESTONE.id(),
        "sandstone" => SANDSTONE.id(),
        "ochre_sandstone" => OCHRE_SANDSTONE.id(),
        "red_sandstone" => RED_SANDSTONE.id(),
        "cream_sandstone" => CREAM_SANDSTONE.id(),
        "banded_clay" => BANDED_CLAY.id(),
        "weathered_limestone" => WEATHERED_LIMESTONE.id(),
        "cobblestone" => COBBLESTONE.id(),
        "mossy_cobblestone" => MOSSY_COBBLESTONE.id(),
        "banded_clay_coal_ore" => BANDED_CLAY_COAL_ORE.id(),
        "red_sandstone_iron_ore" => RED_SANDSTONE_IRON_ORE.id(),
        "granite_gold_ore" => GRANITE_GOLD_ORE.id(),
        "granite_iron_ore" => GRANITE_IRON_ORE.id(),
        // The ground the borders fray into (`fray_borders`).
        "sand" => SAND.id(),
        "dirt" => DIRT.id(),
        "grass" => GRASS.id(),
        "podzol" => PODZOL.id(),
        "snowy_grass" => SNOWY_GRASS.id(),
        // The basalt coasts' columns (`RockSet::Basalt`): the Minecraft set's basalts.
        "polished_basalt" | "smooth_basalt" => {
            static POLISHED_BASALT: Block = Block::named("polished_basalt");
            static SMOOTH_BASALT: Block = Block::named("smooth_basalt");
            let id = if name == "polished_basalt" { POLISHED_BASALT.id() } else { SMOOTH_BASALT.id() };
            if id == u32::MAX { STONE.id() } else { id }
        }
        _ => STONE.id(),
    }
}

/// The rocks of column (`wx`, `wz`)'s face, its top being `top`.
fn rocks(g: &Gen, wx: i32, wz: i32, height: i32, top: u32) -> l::RockSet {
    l::rock_set(&l::fields(g.seed()), wx * 16, wz * 16, height, SAND.is(top))
}

/// The block at the top of column (`wx`, `wz`) once its face went bare: what a decoration in the
/// cube above reads instead of the terrain's (`Gen::surface_block`).
pub fn surface_block(g: &Gen, wx: i32, wz: i32) -> u32 {
    let top = g.surface_block(wx, wz);
    if !overworld_land(g.dimension()) {
        return top;
    }
    let c = g.column(wx, wz);
    let fall = fall(g, wx, wz, c.height);
    if fall >= l::SNOW_FALL
        && let Some(face) = bare(g.seed(), [wx, c.height, wz], top, fall, c.biome, rocks(g, wx, wz, c.height, top))
    {
        return face;
    }
    // Then the border's fray (`fray_borders`), on soil (the overworld's: the test world has none).
    if g.dimension() == crate::OVERWORLD.id()
        && SOIL.contains(&top)
        && let Some((frayed, _)) = l::fray(&l::fields(g.seed()), wx * 16, wz * 16, c.height)
    {
        return rock(frayed);
    }
    top
}

/// The ground a border's fray may change (`fray_borders`).
static SOIL: std::sync::LazyLock<[u32; 5]> = std::sync::LazyLock::new(|| [GRASS.id(), SNOWY_GRASS.id(), PODZOL.id(), SAND.id(), DIRT.id()]);

/// Steep faces go bare: where the ground falls `ROCK_FALL` blocks or more to a neighbour, its soil
/// and stone are rock as far down as the face shows, the column's own (`rock_set`): the mesas'
/// strata, slate in the cold, granite high up, limestone on the low cliffs, each in patches with
/// stone or cobbles; snow slides off from `SNOW_FALL`. Before the plants (`worldgen::decorate`), which then find no soil there.
fn rock_faces(g: &mut Gen) {
    static LAP: deco_lap::Stats = deco_lap::Stats::new("rock faces", &["start", "falls", "rocks", "bare"]);
    let mut lap = deco_lap::Lap::new(DECO_LAP.get(), &LAP);
    let Some(&cols) = g.columns() else { return };
    let seed = g.seed();
    let [ox, oy, oz] = g.origin().to_array();
    let max_h = cols.iter().map(|c| c.height).max().unwrap_or(0);
    let min_h = cols.iter().map(|c| c.height).min().unwrap_or(0);
    if oy > max_h || oy + 15 < min_h - l::ROCK_MAX_DEPTH {
        return;
    }
    lap.add(deco_lap::PASSED, 1);
    lap.enter(1);
    let falls = COLUMN_SKIPS.get().then(|| column_falls(g, &cols, ox, oz));
    lap.enter(0);
    let mut wrote = false;
    for z in 0..16usize {
        for x in 0..16usize {
            let col = cols[z * 16 + x];
            let (wx, wz) = (ox + x as i32, oz + z as i32);
            let h = col.height;
            if h < SEA || h < oy || h - l::ROCK_MAX_DEPTH > oy + 15 {
                continue;
            }
            let fall = match &falls {
                Some(f) => f[z * 16 + x],
                None => fall(g, wx, wz, h),
            };
            if fall < l::SNOW_FALL {
                continue;
            }
            // gpu-surface (G5, 12-06): the face's own depth reaches this cube, before its rocks
            // are worked out (most columns that pass the `ROCK_MAX_DEPTH` test above go only
            // `ROCK_DEPTH` down, over this cube; their rocks were 78 % of rock faces' time, sl1).
            let depth = fall.clamp(l::ROCK_DEPTH, l::ROCK_MAX_DEPTH);
            let (lo, hi) = ((h - depth).max(oy), h.min(oy + 15));
            if lo > hi && DECO_CUTS.get() {
                continue;
            }
            lap.add(deco_lap::COLUMNS, 1);
            lap.enter(2);
            let set = rocks(g, wx, wz, h, g.surface_block(wx, wz));
            lap.enter(3);
            for wy in lo..=hi {
                let y = (wy - oy) as usize;
                if let Some(rock) = bare(seed, [wx, wy, wz], g.get(x, y, z), fall, col.biome, set) {
                    g.set(x, y, z, rock);
                    wrote = true;
                }
            }
            lap.enter(0);
        }
    }
    lap.add(deco_lap::WROTE, wrote as u64);
}

/// Biome borders fray (`base_api::land::fray`): near a border that changes the ground, the
/// neighbour's top and under block in patches, on soil only (rock faces, water and what stands
/// on the ground stay). After the rock faces, before the plants, which then grow on what it left.
fn fray_borders(g: &mut Gen) {
    static LAP: deco_lap::Stats = deco_lap::Stats::new("fray", &["start", "fray", "write"]);
    let mut lap = deco_lap::Lap::new(DECO_LAP.get(), &LAP);
    let Some(&cols) = g.columns() else { return };
    let [ox, oy, oz] = g.origin().to_array();
    let f = l::fields(g.seed());
    let reached = |h: i32| h >= SEA && h >= oy && h - 2 <= oy + 15;
    // gpu-surface (G5, 12-06): with `DECO_CUTS`, the cube column's frays worked out once for all
    // its columns, in a grid scope (`fixed::with_grid`: the climate noises read whole grids), and
    // kept for its other cubes (`fray_column`): a column's fray depends on its column only.
    let kept = (DECO_CUTS.get() && cols.iter().any(|c| reached(c.height))).then(|| {
        lap.enter(1);
        let k = fray_column(g.seed(), g.dimension(), &f, &cols, ox, oz);
        lap.enter(0);
        k
    });
    for z in 0..16usize {
        for x in 0..16usize {
            let h = cols[z * 16 + x].height;
            if !reached(h) {
                continue;
            }
            let (wx, wz) = (ox + x as i32, oz + z as i32);
            lap.add(deco_lap::COLUMNS, 1);
            lap.enter(1);
            let frayed = match &kept {
                Some(k) => k[z * 16 + x],
                None => l::fray(&f, wx * 16, wz * 16, h),
            };
            lap.enter(0);
            let Some((top, under)) = frayed else { continue };
            lap.add(deco_lap::WROTE, 1);
            lap.enter(2);
            for wy in (h - 2).max(oy)..=h.min(oy + 15) {
                let y = (wy - oy) as usize;
                if SOIL.contains(&g.get(x, y, z)) {
                    g.set(x, y, z, rock(if wy == h { top } else { under }));
                }
            }
            lap.enter(0);
        }
    }
}

/// What the fray (`base_api::land::fray`) makes of each column of cube column (`ox`, `oz`), at or
/// over the sea, worked out once in a grid scope over its 256 columns and kept for every worker
/// (`kept`). The same as asking each column.
type Frays = std::sync::Arc<[Option<(&'static str, &'static str)>; 256]>;
fn fray_column(seed: u64, dimension: u32, f: &weft_sdk::noise::fixed::Fields, cols: &[Column; 256], ox: i32, oz: i32) -> Frays {
    static FRAYS: ColumnKept<Frays> = column_kept();
    kept(&FRAYS, (seed, dimension, ox, oz), || {
        let (xs, zs): (Vec<i32>, Vec<i32>) = (0..256)
            .map(|i| ((ox + i % 16) * 16, (oz + i / 16) * 16))
            .unzip();
        weft_sdk::noise::fixed::with_grid(&xs, &zs, || {
            std::sync::Arc::new(std::array::from_fn(|i| {
                let h = cols[i].height;
                (h >= SEA).then(|| l::fray(f, xs[i], zs[i], h)).flatten()
            }))
        })
    })
}

/// Sand on the low coast by the sea that the beach rule no longer reaches
/// (`base_api::land::sea_sand`, `BEACH_CONTINENT`): its grass and dirt, `SEA_SAND_DEEP` blocks,
/// become sand. After the borders' fray, before the plants (which then find sand).
fn sea_sand(g: &mut Gen) {
    let Some(&cols) = g.columns() else { return };
    let [ox, oy, oz] = g.origin().to_array();
    if oy > SEA + 1 || oy + 15 < SEA - 1 - l::SEA_SAND_DEEP {
        return;
    }
    let heights: [i32; 256] = std::array::from_fn(|i| cols[i].height);
    let sand = l::sea_sand(&l::fields(g.seed()), ox, oz, &heights);
    for (i, _) in sand.iter().enumerate().filter(|s| *s.1) {
        let (x, z, h) = (i % 16, i / 16, heights[i]);
        for wy in (h - l::SEA_SAND_DEEP + 1).max(oy)..=h.min(oy + 15) {
            let y = (wy - oy) as usize;
            if SOIL.contains(&g.get(x, y, z)) {
                g.set(x, y, z, SAND.id());
            }
        }
    }
}

/// Cave mouths that read from the surface (`base_api::land::MOUTH_MIN`, `MOUTH_LIP`): where the
/// engine's caves open the ground (a tunnel grazing it leaves a slit a block or two wide in the
/// grass), the walls of the opening and a lip round it are the column's rock, and right beside it
/// the slit widens a block where nothing stands on the ground. After the rock faces, before the
/// borders' fray and the plants. Every block is decided by its column and the columns round it
/// (the caves' copy in `base_api::land::caves`), and a widened block only where the block over
/// it is in the same cube, so neighbouring cubes agree.
fn cave_mouths(g: &mut Gen) {
    let mut lap = mouth_lap::Lap::new(MOUTH_LAP.get());
    let Some(&cols) = g.columns() else { return };
    let [ox, oy, oz] = g.origin().to_array();
    let max_h = cols.iter().map(|c| c.height).max().unwrap_or(0);
    let min_h = cols.iter().map(|c| c.height).min().unwrap_or(0);
    // The surface and the few blocks under it.
    if oy > max_h || oy + 15 < min_h - 4 || max_h <= SEA {
        return;
    }
    lap.count(mouth_lap::PASSED);
    let seed = g.seed();
    // mouth-speed (12-06): each cube works out only its own columns, those whose rock or widened
    // slit could be in it (rock from `h - 3` to `h`, the slit at `h`: see the writes below). The
    // cube column's 256 kept for every worker (finish pool F1's `mouth_column`, gone) had the 2-4
    // cubes of a hillside wait for the one working them out (m2_lap: 54-59 % of cave mouths' time);
    // m4 (5090, 12-07/08, AB+BA): cave mouths 1.8-1.9 s of a join -> 0.9 (kept grid 1.7), the
    // same picture. The other columns write nothing in the cube either way: the same blocks.
    let nears = if MOUTH_LAZY.get() {
        let want: [bool; 256] = std::array::from_fn(|i| (oy..=oy + 18).contains(&cols[i].height));
        mouth_lazy(g, seed, ox, oz, min_h, max_h, &want, &mut lap)
    } else {
        mouth_nears(g, seed, ox, oz, min_h, max_h, &mut lap)
    };
    let Some(nears) = nears else { return };
    lap.count(mouth_lap::NEAR);
    lap.enter(mouth_lap::WRITE);
    let soil = [GRASS.id(), SNOWY_GRASS.id(), PODZOL.id(), SAND.id(), DIRT.id(), GRAVEL.id(), STONE.id()];
    for z in 0..16i32 {
        for x in 0..16i32 {
            let near = nears[(z * 16 + x) as usize];
            if near == NO_MOUTH {
                continue;
            }
            let near = near as i32;
            let (wx, wz) = (ox + x, oz + z);
            let h = g.column(wx, wz).height;
            let col = cols[(z * 16 + x) as usize];
            // The rock: in the mouth its walls four deep, beside it three, at the lip's edge the top.
            let deep = match near {
                0 => 4,
                1 => 3,
                _ => 1,
            };
            // mouth-speed (12-06): the column's rocks only once a block of its soil is in this cube
            // (the other cubes of a mouth's column asked the surface block and the rock set for
            // nothing). Its first soil block comes before any write of this column, so the surface
            // block read is the same.
            let mut rocks_here: Option<(l::RockSet, bool)> = None;
            for wy in (h - deep + 1).max(oy)..=h.min(oy + 15) {
                let y = (wy - oy) as usize;
                if soil.contains(&g.get(x as usize, y, z as usize)) {
                    let (set, mossy) = rocks_here.get_or_insert_with(|| {
                        (rocks(g, wx, wz, h, g.surface_block(wx, wz)), WET.on_biome(col.biome) || WOODS.on_biome(col.biome))
                    });
                    let block = rock(set.block(seed, [wx, wy, wz], *mossy));
                    g.set(x as usize, y, z as usize, block);
                }
            }
            // Right beside a mouth the slit widens a block, where nothing stands on the ground.
            if near == 1 && h > oy && h < oy + 15 {
                let y = (h - oy) as usize;
                if g.get(x as usize, y + 1, z as usize) == 0 {
                    g.set(x as usize, y, z as usize, 0);
                }
            }
        }
    }
}

/// chiacraft (cave-mouth-fast, 12-03): whether cave mouths time their parts in one cube in 16 and
/// log them (`cave mouths lap`) every 256 timed cubes (4096 before mouth-speed, 12-06: a join
/// times some 1800); `base:mouth_lap`, on the Developer page, off. Only a measure: the same blocks
/// either way.
pub static MOUTH_LAP: Config<bool> = Config::named("mouth_lap");

/// Cave mouths' time by part (`MOUTH_LAP`): each `enter` closes the part before it; `count` and
/// `add` add to the tallies (cubes past the early return, with a mouth near, columns tested, open).
mod mouth_lap {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::time::Instant;
    pub const START: usize = 0;
    pub const HEIGHTS: usize = 1;
    pub const OVER: usize = 2;
    pub const TESTS: usize = 3;
    pub const NEARS: usize = 4;
    pub const WRITE: usize = 5;
    const N: usize = 6;
    const NAMES: [&str; N] = ["start+filter", "heights", "caves over", "mouth tests", "nears", "write"];
    pub const PASSED: usize = 0;
    pub const NEAR: usize = 1;
    pub const OPEN_COLUMNS: usize = 2;
    pub const TESTED: usize = 3;
    const T: usize = 4;
    const TALLIES: [&str; T] = ["past the filter", "with a mouth near", "open columns", "columns tested"];
    static NS: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
    static TALLY: [AtomicU64; T] = [const { AtomicU64::new(0) }; T];
    static SEEN: AtomicU64 = AtomicU64::new(0);
    static TIMED: AtomicU64 = AtomicU64::new(0);
    pub struct Lap {
        at: Option<Instant>,
        cur: usize,
        ns: [u64; N],
        tally: [u64; T],
    }
    impl Lap {
        pub fn new(on: bool) -> Self {
            let at = (on && SEEN.fetch_add(1, Relaxed).is_multiple_of(16)).then(Instant::now);
            Lap { at, cur: START, ns: [0; N], tally: [0; T] }
        }
        #[inline]
        pub fn enter(&mut self, part: usize) {
            if let Some(t) = self.at {
                let now = Instant::now();
                self.ns[self.cur] += (now - t).as_nanos() as u64;
                self.cur = part;
                self.at = Some(now);
            }
        }
        #[inline]
        pub fn count(&mut self, what: usize) {
            self.add(what, 1);
        }
        #[inline]
        pub fn add(&mut self, what: usize, n: u64) {
            if self.at.is_some() {
                self.tally[what] += n;
            }
        }
    }
    impl Drop for Lap {
        fn drop(&mut self) {
            if self.at.is_none() {
                return;
            }
            self.enter(START);
            for (total, ns) in NS.iter().zip(self.ns) {
                total.fetch_add(ns, Relaxed);
            }
            for (total, n) in TALLY.iter().zip(self.tally) {
                total.fetch_add(n, Relaxed);
            }
            let n = TIMED.fetch_add(1, Relaxed) + 1;
            if n.is_multiple_of(256) {
                let total: u64 = NS.iter().map(|a| a.load(Relaxed)).sum();
                let parts: Vec<String> = (0..N)
                    .map(|i| {
                        let ns = NS[i].load(Relaxed);
                        format!("{} {:.1} us ({:.0} %)", NAMES[i], ns as f64 / n as f64 / 1000.0, 100.0 * ns as f64 / total.max(1) as f64)
                    })
                    .collect();
                let tallies: Vec<String> = (0..TALLIES.len())
                    .map(|i| format!("{} {}", TALLIES[i], TALLY[i].load(Relaxed)))
                    .collect();
                weft_sdk::info!(
                    "cave mouths lap: {n} timed cubes, {:.1} us a cube: {}; {}",
                    total as f64 / n as f64 / 1000.0,
                    parts.join(", "),
                    tallies.join(", ")
                );
            }
        }
    }
}

/// gpu-surface (G5, 12-06): rock faces', the fray's and tarn water's time by part (`DECO_LAP`),
/// logged (`decoration lap`) every 1024 timed calls of each; `base:deco_lap`, on the Developer
/// page, off. Only a measure: the same blocks either way. It says which parts are worth moving to
/// the GPU.
pub static DECO_LAP: Config<bool> = Config::named("deco_lap");

/// gpu-surface (G5, 12-06): the decorations' exact cuts (rock faces skip faces that end over the
/// cube) on, or off as before, for A/B pairs and `/tk hash` same-blocks proofs; `base:deco_cuts`,
/// on the Developer page, on. The same blocks either way.
pub static DECO_CUTS: Config<bool> = Config::named("deco_cuts");

mod deco_lap {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    /// The timer's clock: on Windows the thread's own CPU cycles (`QueryThreadCycleTime`; Manager
    /// 12-06: other games on the 5090 made wall time 3x apart between runs of one arm), shown in
    /// thousands of cycles; elsewhere wall time in nanoseconds, shown in microseconds.
    #[cfg(windows)]
    fn tick() -> u64 {
        unsafe extern "system" {
            fn GetCurrentThread() -> isize;
            fn QueryThreadCycleTime(thread: isize, cycles: *mut u64) -> i32;
        }
        let mut c = 0u64;
        unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut c) };
        c
    }
    #[cfg(windows)]
    const UNIT: &str = "kcyc";
    #[cfg(not(windows))]
    fn tick() -> u64 {
        static START: std::sync::LazyLock<std::time::Instant> = std::sync::LazyLock::new(std::time::Instant::now);
        START.elapsed().as_nanos() as u64
    }
    #[cfg(not(windows))]
    const UNIT: &str = "us";
    /// One decoration's totals: its parts' names (part 0 is the start and early returns) and time.
    pub struct Stats {
        pub name: &'static str,
        pub parts: &'static [&'static str],
        ns: [AtomicU64; 8],
        /// Calls past the early return, calls that wrote, columns looked at.
        tally: [AtomicU64; 3],
        seen: AtomicU64,
        timed: AtomicU64,
    }
    impl Stats {
        pub const fn new(name: &'static str, parts: &'static [&'static str]) -> Self {
            Stats {
                name,
                parts,
                ns: [const { AtomicU64::new(0) }; 8],
                tally: [const { AtomicU64::new(0) }; 3],
                seen: AtomicU64::new(0),
                timed: AtomicU64::new(0),
            }
        }
    }
    pub const PASSED: usize = 0;
    pub const WROTE: usize = 1;
    pub const COLUMNS: usize = 2;
    pub struct Lap {
        stats: &'static Stats,
        at: Option<u64>,
        cur: usize,
        ns: [u64; 8],
        tally: [u64; 3],
    }
    impl Lap {
        /// Times one call in 16 while `on`.
        pub fn new(on: bool, stats: &'static Stats) -> Self {
            let at = (on && stats.seen.fetch_add(1, Relaxed).is_multiple_of(16)).then(tick);
            Lap { stats, at, cur: 0, ns: [0; 8], tally: [0; 3] }
        }
        /// Times every call while `on` (for rare ones, like a cube column's landmarks made).
        pub fn all(on: bool, stats: &'static Stats) -> Self {
            Lap { stats, at: on.then(tick), cur: 0, ns: [0; 8], tally: [0; 3] }
        }
        #[inline]
        pub fn enter(&mut self, part: usize) {
            if let Some(t) = self.at {
                let now = tick();
                self.ns[self.cur] += now.saturating_sub(t);
                self.cur = part;
                self.at = Some(now);
            }
        }
        #[inline]
        pub fn add(&mut self, what: usize, n: u64) {
            if self.at.is_some() {
                self.tally[what] += n;
            }
        }
    }
    impl Drop for Lap {
        fn drop(&mut self) {
            if self.at.is_none() {
                return;
            }
            self.enter(0);
            let s = self.stats;
            for (total, ns) in s.ns.iter().zip(self.ns) {
                total.fetch_add(ns, Relaxed);
            }
            for (total, n) in s.tally.iter().zip(self.tally) {
                total.fetch_add(n, Relaxed);
            }
            let n = s.timed.fetch_add(1, Relaxed) + 1;
            if n.is_multiple_of(1024) {
                let total: u64 = s.ns.iter().map(|a| a.load(Relaxed)).sum();
                let parts: Vec<String> = (0..s.parts.len())
                    .map(|i| {
                        let ns = s.ns[i].load(Relaxed);
                        format!(
                            "{} {:.2} {UNIT} ({:.0} %)",
                            s.parts[i],
                            ns as f64 / n as f64 / 1000.0,
                            100.0 * ns as f64 / total.max(1) as f64
                        )
                    })
                    .collect();
                let t = |i: usize| s.tally[i].load(Relaxed);
                weft_sdk::info!(
                    "decoration lap {}: {n} timed calls, {:.2} {UNIT} a call: {}; past the early return {}, wrote {}, columns {}",
                    s.name,
                    total as f64 / n as f64 / 1000.0,
                    parts.join(", "),
                    t(PASSED),
                    t(WROTE),
                    t(COLUMNS)
                );
            }
        }
    }
}

/// chiacraft (finish pool F2, 12-02): whether rock faces take each column's fall from their cube
/// column's, worked out once (`column_falls`), landmarks pass over a cube column with none near
/// (`landmarks_near`) and tarn water keeps its cube column's tarns for every worker
/// (`tarn_shared`); `base:column_skips`, on the Developer page, on by default since
/// landmarks-column (12-06; landmarks now keep their sites per cube column either way). The same
/// blocks.
pub static COLUMN_SKIPS: Config<bool> = Config::named("column_skips");

/// chiacraft (tarn-touch, 12-02): whether `tarn_touches` asks each column's water level
/// (`tarn_level_kept`) instead of saying yes under the highest tarn near; `base:tarn_touch`, on the
/// Developer page, on by default (12-02, tree-point-on). The same blocks either way (it only says which cubes
/// `core:tree_point` may read trees in as points).
pub static TARN_TOUCH: Config<bool> = Config::named("tarn_touch");

/// Kept for every worker (a cube column's cubes are finished on any of them), keyed by (seed,
/// dimension, x, z), in 16 shards of up to 1024 cube columns each.
type ColumnKey = (u64, u32, i32, i32);
type ColumnKept<T> = std::sync::LazyLock<[std::sync::Mutex<std::collections::HashMap<ColumnKey, ColumnSlot<T>>>; 16]>;
type ColumnSlot<T> = std::sync::Arc<std::sync::OnceLock<T>>;

const fn column_kept<T>() -> ColumnKept<T> {
    std::sync::LazyLock::new(|| std::array::from_fn(|_| Default::default()))
}

/// The value kept for `key`, made with `make` the first time.
///
/// chiacraft (landmarks-column, 12-06): made once: a worker asking while another makes it waits
/// for that one's (a cube column's cubes are generated on several workers at once, which all
/// missed and all made it).
fn kept<T: Clone>(m: &ColumnKept<T>, key: ColumnKey, make: impl FnOnce() -> T) -> T {
    // By the cube column's index, not its block coordinates: those are multiples of 16, which put
    // every key in shard 0 (nc62: all 14 workers on one lock, wiped every 1024 cube columns).
    let shard = &m[((key.2 >> 4).wrapping_mul(31).wrapping_add(key.3 >> 4) & 15) as usize];
    let slot = {
        let mut map = shard.lock().unwrap();
        if let Some(s) = map.get(&key) {
            s.clone()
        } else {
            if map.len() >= 1024 {
                map.clear();
            }
            map.entry(key).or_default().clone()
        }
    };
    slot.get_or_init(make).clone()
}

/// gpu-surface (G5, 12-06): each cube column's 256 heights as its cubes were given them, kept for
/// its neighbours' falls (`ring_falls`): a column at a cube column's edge asked the host for its
/// neighbour's (the terrain's whole column, height and biome, some 10 us), 78 % of rock faces'
/// time once their rocks were cut (sl2).
static HEIGHTS: ColumnKept<std::sync::Arc<[i32; 256]>> = column_kept();

/// The heights kept for cube column `key` (`HEIGHTS`), if its own were kept: never made here.
fn heights_kept(key: ColumnKey) -> Option<std::sync::Arc<[i32; 256]>> {
    let shard = &HEIGHTS[((key.2 >> 4).wrapping_mul(31).wrapping_add(key.3 >> 4) & 15) as usize];
    let slot = shard.lock().unwrap().get(&key).cloned()?;
    slot.get().cloned()
}

/// `column_falls` with `DECO_CUTS`: each column's `fall` from its four neighbours' heights, those
/// outside cube column (`ox`, `oz`) from its neighbour's kept heights (`HEIGHTS`) where they are,
/// else from the host as before. The same heights (`Gen::column` gives a cube's own from the same
/// columns), so the same falls.
fn ring_falls(g: &Gen, cols: &[Column; 256], ox: i32, oz: i32) -> [i32; 256] {
    let (seed, dim) = (g.seed(), g.dimension());
    let own: [i32; 256] = std::array::from_fn(|i| cols[i].height);
    kept(&HEIGHTS, (seed, dim, ox, oz), || std::sync::Arc::new(own));
    // The four neighbours' heights, asked once each: west, east, north, south.
    let near = [(-16, 0), (16, 0), (0, -16), (0, 16)].map(|(dx, dz)| heights_kept((seed, dim, ox + dx, oz + dz)));
    let height = |x: i32, z: i32| -> i32 {
        let (lx, lz) = (x - ox, z - oz);
        let side = match (lx, lz) {
            (0..=15, 0..=15) => return own[(lz * 16 + lx) as usize],
            (-1, _) => 0,
            (16, _) => 1,
            (_, -1) => 2,
            _ => 3,
        };
        match &near[side] {
            Some(h) => h[(lz.rem_euclid(16) * 16 + lx.rem_euclid(16)) as usize],
            None => g.column(x, z).height,
        }
    };
    std::array::from_fn(|i| {
        let (x, z) = (ox + (i % 16) as i32, oz + (i / 16) as i32);
        let h = own[i];
        if h < SEA {
            return 0;
        }
        [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .iter()
            .map(|&(dx, dz)| h - height(x + dx, z + dz))
            .max()
            .unwrap_or(0)
    })
}

/// Each column's `fall` in cube column (`ox`, `oz`), from its height in `cols`: it depends on the
/// cube column only, so the 2-4 cubes of a steep column's face share it.
fn column_falls(g: &Gen, cols: &[Column; 256], ox: i32, oz: i32) -> std::sync::Arc<[i32; 256]> {
    static FALLS: ColumnKept<std::sync::Arc<[i32; 256]>> = column_kept();
    kept(&FALLS, (g.seed(), g.dimension(), ox, oz), || {
        if DECO_CUTS.get() {
            return std::sync::Arc::new(ring_falls(g, cols, ox, oz));
        }
        // Not under the sea: rock faces pass those columns over (`rock_faces`).
        std::sync::Arc::new(std::array::from_fn(|i| {
            if cols[i].height < SEA { 0 } else { fall(g, ox + (i % 16) as i32, oz + (i / 16) as i32, cols[i].height) }
        }))
    })
}

/// Whether any arch, buried meteorite or waterfall that `landmarks` looks up lies near cube
/// column (`ox`, `oz`): with none, it writes nothing in any of its cubes.
fn landmarks_near(f: &weft_sdk::noise::fixed::Fields, seed: u64, dimension: u32, ox: i32, oz: i32) -> bool {
    landmarks_column(f, seed, dimension, ox, oz).any()
}

/// The landmarks near cube column (`ox`, `oz`) (blocks): its arches, crater meteorites and
/// waterfalls, as `landmarks` places them.
#[derive(Default)]
struct LandmarksNear {
    arches: Vec<l::landmarks::Arch>,
    meteorites: Vec<[i32; 3]>,
    falls: Vec<l::landmarks::Waterfall>,
}

impl LandmarksNear {
    fn any(&self) -> bool {
        !self.arches.is_empty() || !self.meteorites.is_empty() || !self.falls.is_empty()
    }
}

/// noise-speed (12-05): `LandmarksNear` worked out once a cube column and kept for every worker
/// (`kept`): every cube of the column asked the same three lists again, each from the sites and
/// the land around (the 5090's join jc_h5: 651 us a call, 4.4 s of its features, nothing written).
/// The same blocks.
fn landmarks_column(f: &weft_sdk::noise::fixed::Fields, seed: u64, dimension: u32, ox: i32, oz: i32) -> std::sync::Arc<LandmarksNear> {
    static NEAR: ColumnKept<std::sync::Arc<LandmarksNear>> = column_kept();
    kept(&NEAR, (seed, dimension, ox, oz), || {
        static LAP: deco_lap::Stats = deco_lap::Stats::new("landmarks made", &["start", "arches", "meteorites", "falls"]);
        let mut lap = deco_lap::Lap::all(DECO_LAP.get(), &LAP);
        lap.enter(1);
        let arches = l::landmarks::arches_near(f, ox + 8, oz + 8, 9);
        lap.enter(2);
        let meteorites = l::crater_meteorites(f, ox + 8, oz + 8, 8 + (l::CRATER_RADIUS.1 as f64 * l::CRATER_METEORITE_SPREAD) as i32 + 1);
        lap.enter(3);
        let falls = l::landmarks::waterfalls_near(f, ox + 8, oz + 8, 9);
        lap.enter(0);
        std::sync::Arc::new(LandmarksNear { arches, meteorites, falls })
    })
}

/// No mouth near the column (or a lip's column outside its patches), in `mouth_nears`' array.
const NO_MOUTH: u8 = u8::MAX;

/// For cube column (`ox`, `oz`), how near a cave mouth each of its columns is (Chebyshev blocks, 0
/// in one; `NO_MOUTH` none, or a lip's column left out of the lip's patches), `None` with no mouth
/// in reach: every column's height and caves asked up front (`base:mouth_lazy` off).
fn mouth_nears(g: &Gen, seed: u64, ox: i32, oz: i32, min_h: i32, max_h: i32, lap: &mut mouth_lap::Lap) -> Option<[u8; 256]> {
    lap.enter(mouth_lap::HEIGHTS);
    // The columns round the cube (as far as a mouth's reach and its five by five) and their
    // cells' corners.
    const M: i32 = l::MOUTH_LIP + 2;
    const N: i32 = 16 + 2 * M;
    // Kept on a grid over the window and its cells' corners (a hash map was a good part of it).
    const W: i32 = N + 10;
    let (lx, lz) = (ox - M - 5, oz - M - 5);
    let mut heights = vec![i32::MIN; (W * W) as usize];
    let mut height = |g: &Gen, x: i32, z: i32| {
        let (i, j) = (x - lx, z - lz);
        if !(0..W).contains(&i) || !(0..W).contains(&j) {
            return g.column(x, z).height;
        }
        let h = &mut heights[(j * W + i) as usize];
        if *h == i32::MIN {
            *h = g.column(x, z).height;
        }
        *h
    };
    // The heights first (the same values the tests read), so the timer tells them apart.
    let mut asked = vec![(i32::MIN, [0; 4]); (N * N) as usize];
    for j in 0..N {
        for i in 0..N {
            let (x, z) = (ox - M + i, oz - M + j);
            let h = height(g, x, z);
            if h <= SEA {
                continue;
            }
            let (gx, gz) = (x.div_euclid(4) * 4, z.div_euclid(4) * 4);
            asked[(j * N + i) as usize] = (h, [height(g, gx, gz), height(g, gx + 4, gz), height(g, gx, gz + 4), height(g, gx + 4, gz + 4)]);
        }
    }
    lap.enter(mouth_lap::OVER);
    let mut caves = l::caves::Caves::over(seed, (ox - M, ox + 16 + M), (oz - M, oz + 16 + M), (min_h.max(SEA) - 8, max_h + 8));
    lap.enter(mouth_lap::TESTS);
    let mut open = vec![false; (N * N) as usize];
    for j in 0..N {
        for i in 0..N {
            let (h, corners) = asked[(j * N + i) as usize];
            if h == i32::MIN {
                continue;
            }
            lap.count(mouth_lap::TESTED);
            open[(j * N + i) as usize] = caves.mouth(ox - M + i, oz - M + j, h, corners);
        }
    }
    lap.add(mouth_lap::OPEN_COLUMNS, open.iter().filter(|&&o| o).count() as u64);
    lap.enter(mouth_lap::NEARS);
    if !open.iter().any(|&o| o) {
        return None;
    }
    let at = |i: i32, j: i32| (0..N).contains(&i) && (0..N).contains(&j) && open[(j * N + i) as usize];
    // A mouth: enough open columns in its five by five.
    let mouth = |i: i32, j: i32| {
        at(i, j)
            && (-2..=2)
                .flat_map(|b| (-2..=2).map(move |a| (a, b)))
                .filter(|&(a, b)| at(i + a, j + b))
                .count()
                >= l::MOUTH_MIN
    };
    let mut nears = [NO_MOUTH; 256];
    for z in 0..16i32 {
        for x in 0..16i32 {
            let (i, j) = (x + M, z + M);
            // How near a mouth (Chebyshev, blocks): 0 in one.
            let Some(near) =
                (0..=l::MOUTH_LIP).find(|&d| (-d..=d).any(|b| (-d..=d).any(|a| (a.abs() == d || b.abs() == d) && mouth(i + a, j + b))))
            else {
                continue;
            };
            let (wx, wz) = (ox + x, oz + z);
            if near == l::MOUTH_LIP
                && (noise::fixed::hash(noise::fixed::seed32(seed, 0x30C7), wx, 0, wz) & 4095) >= (l::MOUTH_LIP_PATCHES * 4096.0) as u32
            {
                continue;
            }
            nears[(z * 16 + x) as usize] = near as u8;
        }
    }
    Some(nears)
}

/// chiacraft (cave-mouth-fast, 12-03): whether cave mouths ask a column's height and caves only
/// when their search reaches it (`mouth_lazy`; `base:mouth_lazy`, on the Developer page, on since
/// nc93: cave mouths 96.8 -> 84.8 us a call at Ultra 20x popQ, 0 of 2 near checks differing): the
/// same blocks either way.
pub static MOUTH_LAZY: Config<bool> = Config::named("mouth_lazy");

/// `mouth_nears` asking each column only when the search reaches it (`MOUTH_LAZY`). nc92 (Ultra
/// 20x popQ): 85 % of cave mouths' time was the window's heights, a terrain column worked out on
/// the CPU for each one outside the cube (some 20 us) where its cube column wasn't made yet, against
/// 6 % for the caves' tests. The search only looks at mouths within `MOUTH_LIP` of the cube, and a
/// mouth's five by five only past its own open middle, so most of the window's outer four rings is
/// never asked. Some(nears) only with a mouth near (an empty grid writes nothing either way).
///
/// mouth-speed (12-06): only for the columns `want` says (the rest `NO_MOUTH`), so a cube asks
/// only the search round its own columns.
fn mouth_lazy(
    g: &Gen,
    seed: u64,
    ox: i32,
    oz: i32,
    min_h: i32,
    max_h: i32,
    want: &[bool; 256],
    lap: &mut mouth_lap::Lap,
) -> Option<[u8; 256]> {
    const M: i32 = l::MOUTH_LIP + 2;
    const N: i32 = 16 + 2 * M;
    // Heights kept on a grid over the window and its cells' corners, as in `mouth_nears`.
    const W: i32 = N + 10;
    lap.enter(mouth_lap::OVER);
    let caves = l::caves::Caves::over(seed, (ox - M, ox + 16 + M), (oz - M, oz + 16 + M), (min_h.max(SEA) - 8, max_h + 8));
    lap.enter(mouth_lap::NEARS);
    struct Window<'a, 'l> {
        g: &'a Gen,
        lap: &'l mut mouth_lap::Lap,
        caves: l::caves::Caves,
        /// The window's lowest column (`ox - M`, `oz - M`) and the height grid's.
        at: (i32, i32),
        low: (i32, i32),
        heights: Vec<i32>,
        /// Per window column: 0 not asked yet, 1 closed, 2 open; per middle: 0, 1 no mouth, 2 a mouth.
        open: Vec<u8>,
        mouths: Vec<u8>,
    }
    impl Window<'_, '_> {
        fn height(&mut self, x: i32, z: i32) -> i32 {
            let (i, j) = (x - self.low.0, z - self.low.1);
            if !(0..W).contains(&i) || !(0..W).contains(&j) {
                return self.g.column(x, z).height;
            }
            let h = &mut self.heights[(j * W + i) as usize];
            if *h == i32::MIN {
                *h = self.g.column(x, z).height;
            }
            *h
        }
        /// Whether the caves took window column (`i`, `j`)'s surface (`at` in `mouth_nears`).
        fn open(&mut self, i: i32, j: i32) -> bool {
            if !(0..N).contains(&i) || !(0..N).contains(&j) {
                return false;
            }
            let k = (j * N + i) as usize;
            if self.open[k] == 0 {
                let (x, z) = (self.at.0 + i, self.at.1 + j);
                self.lap.enter(mouth_lap::HEIGHTS);
                let h = self.height(x, z);
                let open = h > SEA && {
                    let (gx, gz) = (x.div_euclid(4) * 4, z.div_euclid(4) * 4);
                    let corners = [self.height(gx, gz), self.height(gx + 4, gz), self.height(gx, gz + 4), self.height(gx + 4, gz + 4)];
                    self.lap.enter(mouth_lap::TESTS);
                    self.lap.count(mouth_lap::TESTED);
                    self.caves.mouth(x, z, h, corners)
                };
                self.lap.enter(mouth_lap::NEARS);
                if open {
                    self.lap.count(mouth_lap::OPEN_COLUMNS);
                }
                self.open[k] = 1 + open as u8;
            }
            self.open[k] == 2
        }
        /// A mouth: enough open columns in its five by five (`mouth` in `mouth_nears`).
        fn mouth(&mut self, i: i32, j: i32) -> bool {
            if !(0..N).contains(&i) || !(0..N).contains(&j) {
                return false;
            }
            let k = (j * N + i) as usize;
            if self.mouths[k] == 0 {
                let mut yes = false;
                if self.open(i, j) {
                    let mut n = 0;
                    'count: for b in -2..=2 {
                        for a in -2..=2 {
                            if self.open(i + a, j + b) {
                                n += 1;
                                if n >= l::MOUTH_MIN {
                                    yes = true;
                                    break 'count;
                                }
                            }
                        }
                    }
                }
                self.mouths[k] = 1 + yes as u8;
            }
            self.mouths[k] == 2
        }
    }
    let mut w = Window {
        g,
        lap,
        caves,
        at: (ox - M, oz - M),
        low: (ox - M - 5, oz - M - 5),
        heights: vec![i32::MIN; (W * W) as usize],
        open: vec![0; (N * N) as usize],
        mouths: vec![0; (N * N) as usize],
    };
    let mut nears = [NO_MOUTH; 256];
    let mut any = false;
    for z in 0..16i32 {
        for x in 0..16i32 {
            if !want[(z * 16 + x) as usize] {
                continue;
            }
            let (i, j) = (x + M, z + M);
            // How near a mouth (Chebyshev, blocks): 0 in one.
            let mut near = None;
            'near: for d in 0..=l::MOUTH_LIP {
                for b in -d..=d {
                    for a in -d..=d {
                        if (a.abs() == d || b.abs() == d) && w.mouth(i + a, j + b) {
                            near = Some(d);
                            break 'near;
                        }
                    }
                }
            }
            let Some(near) = near else { continue };
            let (wx, wz) = (ox + x, oz + z);
            if near == l::MOUTH_LIP
                && (noise::fixed::hash(noise::fixed::seed32(seed, 0x30C7), wx, 0, wz) & 4095) >= (l::MOUTH_LIP_PATCHES * 4096.0) as u32
            {
                continue;
            }
            nears[(z * 16 + x) as usize] = near as u8;
            any = true;
        }
    }
    any.then_some(nears)
}

/// Landmarks built from blocks (`base_api::land::landmarks`): natural arches of their land's rock
/// and sea-cliff waterfalls, each cube its part. A waterfall is put as the engine's water settles
/// on its own: the spring a source, the block in front of it flowing (amount 7, `drop_off` 1),
/// under that a falling column down to the sea's surface, which doesn't spread over the sea.
fn landmarks(g: &mut Gen) {
    static LAP: deco_lap::Stats = deco_lap::Stats::new("landmarks", &["start", "near", "arches", "rest"]);
    let mut lap = deco_lap::Lap::new(DECO_LAP.get(), &LAP);
    let [ox, oy, oz] = g.origin().to_array();
    // far-g4a (11-30): nothing of theirs in a cube wholly under its ground (most cubes, which all
    // asked for the sites near): an arch only stands over its column's ground, a meteorite lies at
    // most `CRATER_METEORITE_DEPTH` under the floor of a column of this cube, and a waterfall's
    // spring two under its cliff's top (its front over the sea, cut below).
    if let Some(cols) = g.columns()
        && oy + 15 < cols.iter().map(|c| c.height).min().unwrap_or(i32::MIN) - l::CRATER_METEORITE_DEPTH.1.max(2)
    {
        return;
    }
    let seed = g.seed();
    let f = l::fields(seed);
    lap.add(deco_lap::PASSED, 1);
    lap.enter(1);
    let near = landmarks_column(&f, seed, g.dimension(), ox, oz);
    lap.enter(0);
    if !near.any() {
        return;
    }
    lap.add(deco_lap::WROTE, 1);
    lap.enter(2);
    let inside = |x: i32, y: i32, z: i32| (ox..ox + 16).contains(&x) && (oy..oy + 16).contains(&y) && (oz..oz + 16).contains(&z);
    for a in &near.arches {
        let (x0, x1, z0, z1, top) = a.reach();
        if top < oy || a.base - 48 > oy + 15 {
            continue;
        }
        for wz in z0.max(oz)..=z1.min(oz + 15) {
            for wx in x0.max(ox)..=x1.min(ox + 15) {
                let ground = g.column(wx, wz).height;
                for wy in oy..oy + 16 {
                    if a.holds(wx, wy, wz, ground) {
                        g.set((wx - ox) as usize, (wy - oy) as usize, (wz - oz) as usize, rock(a.rocks.block(seed, [wx, wy, wz], false)));
                    }
                }
            }
        }
    }
    lap.enter(3);
    // The meteorites buried under old craters (`base_api::land::crater_meteorites`): First
    // hours' block (with the sky events), none until it is there.
    static METEORITE: Block = Block::named("meteorite");
    let meteorite = METEORITE.id();
    for &[mx, my, mz] in &near.meteorites {
        if meteorite != u32::MAX && inside(mx, my, mz) {
            g.set((mx - ox) as usize, (my - oy) as usize, (mz - oz) as usize, meteorite);
        }
    }
    // A waterfall puts nothing at the sea or under it: its spring stands on a cliff over the sea
    // and its front falls to `SEA + 1` (a tepui's to its foot, over the sea too).
    if oy + 15 <= SEA {
        return;
    }
    let water = WATER.id();
    for w in &near.falls {
        let [sx, sy, sz] = w.spring;
        if inside(sx, sy, sz) {
            g.set((sx - ox) as usize, (sy - oy) as usize, (sz - oz) as usize, water);
        }
        let [fx, fz] = w.front;
        for wy in w.bottom..=sy {
            if inside(fx, wy, fz) {
                // The front: flowing, amount 7; under it falling.
                let state = if wy == sy { water + 1 } else { water + 8 };
                g.set((fx - ox) as usize, (wy - oy) as usize, (fz - oz) as usize, state);
            }
        }
    }
}

/// Glaciers in the mountains' high valleys (`base_api::land::glacier`): the top
/// `GLACIER_THICK` blocks of a valley's floor glacier ice, under the snow. After the rock faces.
fn glaciers(g: &mut Gen) {
    let Some(&cols) = g.columns() else { return };
    let [ox, oy, oz] = g.origin().to_array();
    let max_h = cols.iter().map(|c| c.height).max().unwrap_or(0);
    let min_h = cols.iter().map(|c| c.height).min().unwrap_or(0);
    // High ground only: the lowest snow line less the glaciers' reach under it.
    let lowest = l::snow_line_lowest() - l::GLACIER_BELOW;
    if max_h < lowest || oy > max_h || oy + 15 < min_h - l::GLACIER_THICK {
        return;
    }
    let f = l::fields(g.seed());
    // Which columns are a glacier's floor, from the heights alone; then the ice.
    let mut floors = Vec::new();
    {
        let mut heights = std::collections::HashMap::new();
        let mut ground = |x: i32, z: i32| {
            *heights
                .entry((x, z))
                .or_insert_with(|| g.column(x, z).height)
        };
        for z in 0..16i32 {
            for x in 0..16i32 {
                let h = cols[(z * 16 + x) as usize].height;
                if h < lowest || h < oy || h - l::GLACIER_THICK >= oy + 16 {
                    continue;
                }
                if l::glacier(&f, ox + x, oz + z, h, &mut ground) {
                    floors.push((x as usize, z as usize, h));
                }
            }
        }
    }
    for (x, z, h) in floors {
        for wy in (h - l::GLACIER_THICK + 1).max(oy)..=h.min(oy + 15) {
            let y = (wy - oy) as usize;
            if g.get(x, y, z) != 0 {
                g.set(x, y, z, GLACIER_ICE.id());
            }
        }
    }
}

/// The tropical forest's still water (`base_api::land::tropical_water`): flooded forest by the
/// rivers and winding igarapés on the low floor, at the sea's level so it stays put. The ground
/// over that level goes where nothing stands on it (a trunk keeps its ground: the trees stand on
/// mounds in the water; the block over the ground must be in the same cube to be seen); the
/// block at the sea's level and one under it where deep are water whatever stands on them (under
/// kept ground it is a closed pocket). Before the plants.
fn tropical_water(g: &mut Gen) {
    let Some(&cols) = g.columns() else { return };
    let tropical = crate::worldgen::TROPICAL_FOREST.id();
    let [ox, oy, oz] = g.origin().to_array();
    if !cols.iter().any(|c| c.biome == tropical) || oy > SEA + l::IGAPO_RISE.max(l::IGARAPE_RISE) || oy + 15 < SEA - 1 {
        return;
    }
    let f = l::fields(g.seed());
    for z in 0..16i32 {
        for x in 0..16i32 {
            let col = cols[(z * 16 + x) as usize];
            let h = col.height;
            if col.biome != tropical {
                continue;
            }
            let (wx, wz) = (ox + x, oz + z);
            let Some(depth) = l::tropical_water(&f, wx, wz, h) else { continue };
            let (xu, zu) = (x as usize, z as usize);
            // The ground over the sea's level, unless something stands on it.
            if h > SEA && h >= oy && h < oy + 15 && g.get(xu, (h + 1 - oy) as usize, zu) == 0 {
                for wy in (SEA + 1).max(oy)..=h {
                    g.set(xu, (wy - oy) as usize, zu, 0);
                }
            }
            for wy in (SEA - depth + 1)..=SEA {
                if (oy..oy + 16).contains(&wy) {
                    g.set(xu, (wy - oy) as usize, zu, WATER.id());
                }
            }
        }
    }
}

/// The tarns' water (`base_api::land::tarn_level`, `TARN_*`): from the bowl's bed up to its level,
/// still; the ring round it holds it. Their streams (`stream_bed`): a block of still water on the
/// channel's bed, falling where it drops. A cave under the bed is closed with stone so the water can't
/// run out. After the glaciers, before the plants.
fn tarn_water(g: &mut Gen) {
    static LAP: deco_lap::Stats = deco_lap::Stats::new("tarn water", &["start", "top", "levels", "write"]);
    let mut lap = deco_lap::Lap::new(DECO_LAP.get(), &LAP);
    let Some(&cols) = g.columns() else { return };
    let [ox, oy, oz] = g.origin().to_array();
    let lowest = cols.iter().map(|c| c.height).min().unwrap_or(0);
    // Tarns stand high: under the lowest snow line, in the mountains; nothing here under the sea.
    if oy + 15 < lowest - 1 || oy + 15 <= SEA {
        return;
    }
    let seed = g.seed();
    let f = l::fields(seed);
    // Nothing goes over the highest tarn whose water or stream could reach this cube: a stream's
    // bed starts under its tarn's water and never rises (`tarns::trace`), and a column looks for
    // tarns one cell round its own (`stream_bed`), so within two cells and half a cube of the
    // middle. Most cubes have none, or stand over them: the cubes of air over the mountains asked
    // each of their 256 columns (95 s of 640 on workers in lod-ab's fly_load, 11-27).
    // chiacraft (lod-ab round 4): the highest tarn and each column's level kept per worker for the
    // cube column, which every cube over and under it asked again (15.5 s of fly_load's workers).
    // chiacraft (finish pool F2): with `base:column_skips`, kept for every worker (`tarn_shared`):
    // per worker, the cube column's other cubes (finished on any of 14 workers) mostly missed it.
    lap.enter(1);
    let shared = COLUMN_SKIPS
        .get()
        .then(|| tarn_shared(seed, g.dimension(), ox, oz));
    let top = match &shared {
        Some(t) => t.top,
        None => tarn_column(seed, ox, oz, |c| c.top),
    };
    lap.enter(0);
    if top.is_none_or(|top| oy > top) {
        return;
    }
    lap.add(deco_lap::PASSED, 1);
    for z in 0..16i32 {
        for x in 0..16i32 {
            let h = cols[(z * 16 + x) as usize].height;
            if h - 1 > oy + 15 {
                continue;
            }
            // A tarn's stream: a block of still water on its bed.
            let i = (z * 16 + x) as usize;
            lap.add(deco_lap::COLUMNS, 1);
            lap.enter(2);
            let level = tarn_level_kept(&shared, seed, ox, oz, i, &f);
            lap.enter(0);
            let Some(level) = level else { continue };
            lap.add(deco_lap::WROTE, 1);
            let (xu, zu) = (x as usize, z as usize);
            for wy in (h - 1)..=level {
                if !(oy..oy + 16).contains(&wy) {
                    continue;
                }
                let y = (wy - oy) as usize;
                if wy > h {
                    g.set(xu, y, zu, WATER.id());
                } else if g.get(xu, y, zu) == 0 {
                    g.set(xu, y, zu, STONE.id());
                }
            }
        }
    }
}

/// Column `i` of cube column (`ox`, `oz`)'s water level (a tarn's, or a stream's bed plus one), kept
/// in `shared` (`base:column_skips`) or per worker as `tarn_water` and `tarn_touches` ask it.
fn tarn_level_kept(
    shared: &Option<std::sync::Arc<TarnShared>>,
    seed: u64,
    ox: i32,
    oz: i32,
    i: usize,
    f: &weft_sdk::noise::fixed::Fields,
) -> Option<i32> {
    let (x, z) = (i as i32 % 16, i as i32 / 16);
    let level_here = || match l::tarn_level(f, ox + x, oz + z) {
        Some(level) => Some(level),
        None => l::stream_bed(f, ox + x, oz + z).map(|bed| bed + 1),
    };
    match shared {
        Some(t) => {
            let known = t.levels.lock().unwrap()[i];
            known.unwrap_or_else(|| {
                let level = level_here();
                t.levels.lock().unwrap()[i] = Some(level);
                level
            })
        }
        None => tarn_column(seed, ox, oz, |c| *c.levels[i].get_or_insert_with(level_here)),
    }
}

/// A cube column's tarns as `tarn_water` asks them: the highest tarn's water near it and, asked
/// lazily, each column's water level (a tarn's, or a stream's bed plus one).
struct TarnColumn {
    top: Option<i32>,
    levels: [Option<Option<i32>>; 256],
}

/// `f` on cube column (`ox`, `oz`)'s `TarnColumn`, made on first ask and kept per worker (4096 at
/// most).
fn tarn_column<R>(seed: u64, ox: i32, oz: i32, f: impl FnOnce(&mut TarnColumn) -> R) -> R {
    thread_local! {
        static COLS: std::cell::RefCell<std::collections::HashMap<(u64, i32, i32), Box<TarnColumn>>> = Default::default();
    }
    COLS.with_borrow_mut(|m| {
        if m.len() > 4096 && !m.contains_key(&(seed, ox, oz)) {
            m.clear();
        }
        let c = m
            .entry((seed, ox, oz))
            .or_insert_with(|| Box::new(TarnColumn { top: tarn_top(seed, ox, oz), levels: [None; 256] }));
        f(c)
    })
}

/// The highest tarn's water near cube column (`ox`, `oz`), `None` with none.
fn tarn_top(seed: u64, ox: i32, oz: i32) -> Option<i32> {
    let fl = l::fields(seed);
    l::tarns_near(&fl, ox + 8, oz + 8, 8 + 2 * l::TARN_CELL)
        .iter()
        .map(|t| t.3)
        .max()
}

/// chiacraft (finish pool F2, 12-02): `TarnColumn` kept for every worker (`kept`), its levels
/// filled in as asked (two workers asking at once may both work one out: the same level).
struct TarnShared {
    top: Option<i32>,
    levels: std::sync::Mutex<[Option<Option<i32>>; 256]>,
}

fn tarn_shared(seed: u64, dimension: u32, ox: i32, oz: i32) -> std::sync::Arc<TarnShared> {
    static TARNS: ColumnKept<std::sync::Arc<TarnShared>> = column_kept();
    kept(&TARNS, (seed, dimension, ox, oz), || {
        std::sync::Arc::new(TarnShared { top: tarn_top(seed, ox, oz), levels: std::sync::Mutex::new([None; 256]) })
    })
}

/// Coral (`base_api::land::REEF_*`; Art's blocks): the reef's top and the block under it coral, in
/// patches of brain, staghorn and porites coral, where the reef itself stands (`reef_top`; natural
/// shallows at its depth share its biome's name, not its coral); single coral heads on the
/// lagoon's floor; coral rubble in the reef's gaps and on its landward edge.
fn coral(g: &mut Gen) {
    let Some(&cols) = g.columns() else { return };
    let (reef, lagoon) = (crate::worldgen::CORAL_REEF.id(), crate::worldgen::LAGOON.id());
    let [ox, oy, oz] = g.origin().to_array();
    if oy > SEA || oy + 15 < SEA - 8 || !cols.iter().any(|c| c.biome == reef || c.biome == lagoon) {
        return;
    }
    let seed = g.seed();
    let f = l::fields(seed);
    let kinds = [BRAIN_CORAL_BLOCK.id(), STAGHORN_CORAL_BLOCK.id(), PORITES_CORAL_BLOCK.id()];
    for z in 0..16usize {
        for x in 0..16usize {
            let col = cols[z * 16 + x];
            let (wx, wz) = (ox + x as i32, oz + z as i32);
            let pick = noise::fixed::perlin2(noise::fixed::seed32(seed, 0xC07A), wx * 16, wz * 16, 9 * 16);
            let kind = kinds[if pick < -600 {
                0
            } else if pick < 700 {
                1
            } else {
                2
            }];
            let h = col.height;
            let mut put = |wy: i32, block: u32| {
                if (oy..oy + 16).contains(&wy) {
                    g.set(x, (wy - oy) as usize, z, block);
                }
            };
            if col.biome == reef && l::reef_top(&f, wx * 16, wz * 16) {
                put(h, kind);
                put(h - 1, kind);
            } else if (col.biome == reef || col.biome == lagoon || col.biome == crate::worldgen::OCEAN.id())
                && l::reef_rubble(&f, wx * 16, wz * 16)
            {
                put(h, CORAL_RUBBLE.id());
            } else if col.biome == lagoon && noise::fixed::hash(noise::fixed::seed32(seed, 0xC07B), wx, 0, wz) % 1000 < 25 {
                // A head on the sand, in the water.
                put(h + 1, kind);
            }
        }
    }
}
