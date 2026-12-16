//! base's land on the GPU (gpu-land, 12-01): `customs` as WGSL (`gpu.wgsl`), spliced into the
//! engine's terrain shader (`Landform::gpu`), so a near cube column's land heights are made with
//! its blocks instead of on the finish pool. The per-point maths is the same integers; the sites
//! near a job (karst towers and sinkholes, reef shores, lakes, river stretches, craters, tarns,
//! their streams, waystones) are worked out here as `customs` works them out and handed over as
//! a table of words. The constants and areas are written from the Rust ones (`source`), so they
//! never drift. With `core:terrain_check` the engine compares every column with `customs` and
//! keeps the CPU's on any difference.

use std::fmt::Write;

use weft_sdk::noise::fixed::{self, Fields, div_floor, q4, q12};

use super::{
    Area, CANYON_AREA, CANYON_DEPTH, CANYON_DRY, CANYON_FULL, CANYON_SCALE, CANYON_TIER, CANYON_WARP, CANYON_WIDTH, CRATER_CELL,
    CRATER_RIM_OUT, HILLS_AREA, HILLS_INLAND, Here, KARST_AREA, KARST_CELL, LAKE_AXES, LAKE_BEACH, LAKE_CELL, LAKE_ISLAND_HEIGHT,
    LAKE_ISLAND_SHORE, LAKE_ISLAND_SIZE, LAKE_ISLANDS, LAKE_RADIUS, LAKE_SHELF, LAKE_SHELF_DEPTH, LAKE_SHORE, LAKE_SHORE_PER_BLOCK,
    LAKE_SHORE_RISE, LAKE_WOBBLE, LAKE_WOBBLE_SIZE, Lake, MESA_AREA, MESA_CLIFF, MESA_FROM, MESA_HEIGHT, MESA_SIZE, MESA_TIERS, MESA_TO,
    MOUNTAINS_AREA, MOUNTAINS_RISE, REEF_LAGOON, REEF_OUT, REEF_PATCH_SIZE, REEF_PATCHES, REEF_SHORE, REEF_STEP, REEF_WARM, RIVER_BANKS,
    RIVER_DEPTH, RIVER_FLOODPLAIN, RIVER_FLOW, RIVER_HALF_WIDTH, RIVER_LINE_DEPTH, RIVER_LINE_FLOODPLAIN, RIVER_LINE_HALF_WIDTH,
    RIVER_LINE_SCALE, RIVER_LINE_SLOPE, RIVER_LINE_WAYSTONE, RIVER_LINE_WIDTH_SIZE, RIVER_MOUNTAINS, RIVER_NODE, RIVER_TERRACE,
    RIVER_TERRACE_FLOW, RIVER_TERRACE_RISER, RIVER_VALLEY_PER_BLOCK, RIVER_VALLEY_RISE, RIVER_WARP, RIVER_WARP_SCALE, Ramp, SINK_CELL,
    SINK_FLOOR, TARN_CELL, before_tarns, craters, karst, lake_middle, lake_shore_most, lake_site, net, reefs, salt, tarns, with_tarns,
};
use crate::SEA;

/// The entry `source` defines (`abi::GpuLandform::entry`).
pub const ENTRY: &str = "bl_land";

/// The noises the WGSL asks for, each one's seed in the table's header (`BLS_<name>`): the
/// climate fields, the custom features' own, and the areas' (`area_salts`).
const SALTS: [(&str, u64); 49] = [
    ("CONTINENT", fixed::salt::CONTINENT),
    ("TEMPERATURE", fixed::salt::TEMPERATURE),
    ("HUMIDITY", fixed::salt::HUMIDITY),
    ("MESAS", salt::MESAS),
    ("CANYON_WARP", salt::CANYON_WARP),
    ("CANYON_WARP_1", salt::CANYON_WARP + 1),
    ("CANYONS", salt::CANYONS),
    ("KARST_WOBBLE", salt::KARST_WOBBLE),
    ("REEFS", salt::REEFS),
    ("LAKE_SHORE", salt::LAKE_SHORE),
    ("LAKE_ISLANDS", salt::LAKE_ISLANDS),
    ("RIVER_WARP_X", salt::RIVER_WARP_X),
    ("RIVER_WARP_Z", salt::RIVER_WARP_Z),
    ("RIVER_LINES", salt::RIVER_LINES),
    ("RIVER_LINES_1", salt::RIVER_LINES ^ 1),
    // terrain-wins: the erosion's (`erosion.wgsl` reads `BLS_EROSION_0 + octave`).
    ("HILLS", fixed::salt::HILLS),
    ("MOUNTAINS", fixed::salt::MOUNTAINS),
    ("EROSION_0", super::erosion::SALT),
    ("EROSION_1", super::erosion::SALT ^ 1),
    ("EROSION_2", super::erosion::SALT ^ 2),
    ("CREVASSES", salt::CREVASSES),
    ("FJORDS", salt::FJORDS),
    ("TEPUI_AREA", salt::TEPUI_AREA),
    ("TEPUIS", salt::TEPUIS),
    ("TEPUI_TALL", salt::TEPUI_TALL),
    ("TEPUI_TOP", salt::TEPUI_TOP),
    ("SALT_AREA", salt::SALT_AREA),
    ("SALT_CRACKS", salt::SALT_CRACKS),
    ("SALT_CRACKS_2", salt::SALT_CRACKS_2),
    ("BASALT_COLUMNS", salt::BASALT_COLUMNS),
    ("SEA_STACKS", salt::SEA_STACKS),
    ("HOODOO_AREA", salt::HOODOO_AREA),
    ("HOODOOS", salt::HOODOOS),
    ("ATOLLS", salt::ATOLLS),
    ("ATOLL_CHANNELS", salt::ATOLL_CHANNELS),
    ("INSELBERGS", salt::INSELBERGS),
    ("INSEL_GULLIES", salt::INSEL_GULLIES),
    ("DRUMLIN_AREA", salt::DRUMLIN_AREA),
    ("DRUMLINS", salt::DRUMLINS),
    ("DRUMLIN_FLOW", salt::DRUMLIN_FLOW),
    ("ESKERS", salt::ESKERS),
    ("ESCARP_AREA", salt::ESCARP_AREA),
    ("ESCARPMENTS", salt::ESCARPMENTS),
    ("ESCARP_TALL", salt::ESCARP_TALL),
    ("RIFT_AREA", salt::RIFT_AREA),
    ("RIFTS", salt::RIFTS),
    ("RIFT_FLOOR", salt::RIFT_FLOOR),
    ("STAR_AREA", salt::STAR_AREA),
    ("STAR_DUNES", salt::STAR_DUNES),
];

/// The areas the WGSL asks for (`bl_area_<name>`).
const AREAS: [(&str, Area); 19] = [
    ("mesa", MESA_AREA),
    ("canyon", CANYON_AREA),
    ("karst", KARST_AREA),
    ("mountains", MOUNTAINS_AREA),
    // terrain-wins: the erosion's.
    ("rise", MOUNTAINS_RISE),
    ("hills", HILLS_AREA),
    ("hills_inland", HILLS_INLAND),
    ("fjord", super::FJORD_AREA),
    ("tepui", super::TEPUI_AREA),
    ("salt_flat", super::SALT_AREA),
    ("basalt", super::BASALT_AREA),
    ("sea_stack", super::STACK_AREA),
    ("hoodoo", super::HOODOO_AREA),
    ("atoll", super::ATOLL_AREA),
    ("inselberg", super::INSEL_AREA),
    ("drumlin", super::DRUMLIN_AREA),
    ("escarpment", super::ESCARP_AREA),
    ("rift", super::RIFT_AREA),
    ("star_dune", super::STAR_AREA),
];

/// The table's sections, each a word in the header (after its first, which holds where its seeds
/// start, from the table's first word: a tile's tables share one seed block) holding its start
/// (from the table's first word): `BLT_<name>`.
const SECTIONS: [&str; 10] = ["TOWERS", "SINKS", "REEF", "LAKES", "RIVERS", "CRATERS", "TARNS", "STREAMS", "WAYSTONES", "VOLCANOES"];

/// Words per record (`BLT_<name>`).
const TOWER: usize = 6;
const SINK: usize = 5;
const LAKE: usize = 8;
const SEG: usize = 7;
const CRATER: usize = 8;
const TARN: usize = 7;
const VOLCANO: usize = 15;

/// Every salt the header carries: `SALTS`, then the areas' noises not among them, in order.
fn salts() -> Vec<u64> {
    let mut v: Vec<u64> = SALTS.iter().map(|s| s.1).collect();
    for (_, a) in AREAS {
        for r in a.all {
            if let Ramp::Noise { salt, .. } = *r
                && !v.contains(&salt)
            {
                v.push(salt);
            }
        }
    }
    v
}

/// The WGSL for `Landform::gpu`: the constants and areas from the Rust ones, then `gpu.wgsl`.
pub fn source() -> String {
    let mut s = String::from("// base's land (`land::gpu::source`): written from the Rust constants.\n");
    let all = salts();
    for (i, (name, _)) in SALTS.iter().enumerate() {
        let _ = writeln!(s, "const BLS_{name}: u32 = {i}u;");
    }
    // terrain-wins: the world's erosion setting, the word after the seeds (`seeds`).
    let _ = writeln!(s, "const BLS_EROSION_ON: u32 = {}u;", all.len());
    // The world's glaciers setting, the word after it (`seeds`).
    let _ = writeln!(s, "const BLS_GLACIERS_ON: u32 = {}u;", all.len() + 1);
    let _ = writeln!(s, "const BLS_FJORDS_ON: u32 = {}u;", all.len() + 2);
    let _ = writeln!(s, "const BLS_TEPUIS_ON: u32 = {}u;", all.len() + 3);
    let _ = writeln!(s, "const BLS_SALT_FLATS_ON: u32 = {}u;", all.len() + 4);
    let _ = writeln!(s, "const BLS_BASALT_ON: u32 = {}u;", all.len() + 5);
    let _ = writeln!(s, "const BLS_SEA_STACKS_ON: u32 = {}u;", all.len() + 6);
    let _ = writeln!(s, "const BLS_HOODOOS_ON: u32 = {}u;", all.len() + 7);
    let _ = writeln!(s, "const BLS_ATOLLS_ON: u32 = {}u;", all.len() + 8);
    let _ = writeln!(s, "const BLS_INSELBERGS_ON: u32 = {}u;", all.len() + 9);
    let _ = writeln!(s, "const BLS_DRUMLINS_ON: u32 = {}u;", all.len() + 10);
    let _ = writeln!(s, "const BLS_ESCARPMENTS_ON: u32 = {}u;", all.len() + 11);
    let _ = writeln!(s, "const BLS_RIFTS_ON: u32 = {}u;", all.len() + 12);
    let _ = writeln!(s, "const BLS_STAR_DUNES_ON: u32 = {}u;", all.len() + 13);
    for (i, name) in SECTIONS.iter().enumerate() {
        let _ = writeln!(s, "const BLT_{name}: u32 = {}u;", 1 + i);
    }
    for (name, n) in
        [("TOWER", TOWER), ("SINK", SINK), ("LAKE", LAKE), ("SEG", SEG), ("CRATER", CRATER), ("TARN", TARN), ("VOLCANO", VOLCANO)]
    {
        let _ = writeln!(s, "const BLT_{name}: u32 = {n}u;");
    }
    let g = super::glaciers::shape();
    let lake_reach = LAKE_RADIUS.1 + ((LAKE_RADIUS.1 * q12(LAKE_WOBBLE)) >> 12) + lake_shore_most();
    let consts: &[(&str, i32)] = &[
        ("SEA", q4(SEA as f64)),
        ("SEA_BLOCKS", SEA),
        ("Q12_05", q12(0.5)),
        ("Q12_03", q12(0.3)),
        ("Q12_075", q12(0.75)),
        ("Q12_012", q12(0.12)),
        ("MESA_SIZE", q4(MESA_SIZE)),
        ("MESA_FROM", q12(MESA_FROM)),
        ("MESA_TO", q12(MESA_TO)),
        ("MESA_HEIGHT", q4(MESA_HEIGHT)),
        ("MESA_TIERS", MESA_TIERS),
        ("MESA_CLIFF", q12(MESA_CLIFF)),
        ("CANYON_WARP", q4(CANYON_WARP.0)),
        ("CANYON_WARP_SCALE", q4(CANYON_WARP.1)),
        ("CANYON_SCALE", q4(CANYON_SCALE)),
        ("CANYON_WIDTH", q12(CANYON_WIDTH)),
        ("CANYON_DEPTH", q4(CANYON_DEPTH as f64)),
        ("CANYON_FULL", q12(CANYON_FULL)),
        ("CANYON_TIER", q4(CANYON_TIER as f64)),
        ("CANYON_FLOOR", q4((SEA + CANYON_DRY) as f64)),
        ("KARST_DEEPEST", q4(karst::KARST_DEEPEST as f64)),
        ("KARST_CELL", KARST_CELL),
        ("SINK_CELL", SINK_CELL),
        ("SINK_BOTTOM", q4((SEA - SINK_FLOOR) as f64)),
        ("REEF_WARM_FROM", q12(REEF_WARM.0)),
        ("REEF_WARM_TO", q12(REEF_WARM.1)),
        ("REEF_STEP", REEF_STEP),
        ("REEF_SHORE", REEF_SHORE),
        ("REEF_OUT_0", REEF_OUT.0),
        ("REEF_OUT_1", REEF_OUT.1),
        ("REEF_LAGOON_0", REEF_LAGOON.0),
        ("REEF_LAGOON_1", REEF_LAGOON.1),
        ("REEF_PATCH_SIZE", q4(REEF_PATCH_SIZE)),
        ("REEF_PATCHES", q12(REEF_PATCHES)),
        ("LAKE_SHORE_MOST", q4(lake_shore_most() as f64)),
        ("LAKE_WOBBLE", q12(LAKE_WOBBLE)),
        ("LAKE_EDGE", q12(1.0 - LAKE_SHELF)),
        ("LAKE_SHALLOW", q4(LAKE_SHELF_DEPTH.0 as f64)),
        ("LAKE_SHELF", q4(LAKE_SHELF_DEPTH.1 as f64)),
        ("LAKE_ISLAND_INNER", q12(1.0 - LAKE_ISLAND_SHORE)),
        ("LAKE_ISLAND_SIZE", q4(LAKE_ISLAND_SIZE)),
        ("LAKE_ISLANDS_FROM", q12(LAKE_ISLANDS)),
        ("LAKE_ISLANDS_TO", q12(LAKE_ISLANDS + 0.2)),
        ("LAKE_ISLAND_TOP", q4((LAKE_ISLAND_HEIGHT + 1) as f64)),
        ("LAKE_SHORE_RISE", LAKE_SHORE_RISE),
        ("LAKE_BEACH", q4(LAKE_BEACH as f64)),
        ("LAKE_SHORE_BLOCKS", LAKE_SHORE),
        ("LAKE_SHORE_PER_BLOCK", LAKE_SHORE_PER_BLOCK),
        ("LAKE_CELL", LAKE_CELL),
        ("LAKE_REACH", lake_reach),
        ("RIVER_NODE", RIVER_NODE),
        ("RIVER_MOUNTAINS_FROM", q12(RIVER_MOUNTAINS.0)),
        ("RIVER_MOUNTAINS_TO", q12(RIVER_MOUNTAINS.1)),
        ("RIVER_FLOW_0", q12(RIVER_FLOW.0)),
        ("RIVER_FLOW_1", q12(RIVER_FLOW.1)),
        ("RIVER_FLOW_2", q12(RIVER_FLOW.2)),
        ("RIVER_HALF_0", q4(RIVER_HALF_WIDTH.0 as f64)),
        ("RIVER_HALF_1", q4(RIVER_HALF_WIDTH.1 as f64)),
        ("RIVER_DEPTH_0", q4(RIVER_DEPTH.0 as f64)),
        ("RIVER_DEPTH_1", q4(RIVER_DEPTH.1 as f64)),
        ("RIVER_FLOOD_0", q4(RIVER_FLOODPLAIN.0 as f64)),
        ("RIVER_FLOOD_1", q4(RIVER_FLOODPLAIN.1 as f64)),
        ("RIVER_TERRACE", q4(RIVER_TERRACE as f64)),
        ("RIVER_TERRACE_RISER", q12(RIVER_TERRACE_RISER)),
        ("RIVER_WARP", q4(RIVER_WARP)),
        ("RIVER_WARP_SCALE", q4(RIVER_WARP_SCALE)),
        ("RIVER_BANKS", q4(RIVER_BANKS as f64)),
        ("RIVER_VALLEY_PER_BLOCK", RIVER_VALLEY_PER_BLOCK),
        ("RIVER_VALLEY_RISE", RIVER_VALLEY_RISE),
        ("RIVER_TERRACE_FLOW_0", q12(RIVER_TERRACE_FLOW.0)),
        ("RIVER_TERRACE_FLOW_1", q12(RIVER_TERRACE_FLOW.1)),
        ("RIVER_LINE_SCALE", q4(RIVER_LINE_SCALE)),
        ("RIVER_LINE_SLOPE", RIVER_LINE_SLOPE),
        ("RIVER_LINE_WIDTH_SIZE", q4(RIVER_LINE_WIDTH_SIZE)),
        ("RIVER_LINE_HALF_0", q4(RIVER_LINE_HALF_WIDTH.0 as f64)),
        ("RIVER_LINE_HALF_1", q4(RIVER_LINE_HALF_WIDTH.1 as f64)),
        ("RIVER_LINE_FLOODPLAIN", q4(RIVER_LINE_FLOODPLAIN as f64)),
        ("RIVER_LINE_DEPTH", q4(RIVER_LINE_DEPTH as f64)),
        ("RIVER_LINE_WAYSTONE_1", RIVER_LINE_WAYSTONE.1 as i32),
        ("RIVER_LINE_WAYSTONE_Q_0", q12(RIVER_LINE_WAYSTONE.0 / 1000.0)),
        ("RIVER_LINE_WAYSTONE_Q_1", q12(RIVER_LINE_WAYSTONE.1 / 1000.0)),
        ("CRATER_CELL", CRATER_CELL),
        ("CRATER_REACH", craters::reach()),
        ("CRATER_RIM_OUT", q12(CRATER_RIM_OUT)),
        ("TARN_CELL", TARN_CELL),
        ("VOLCANO_FLOOR", q12(super::VOLCANO_FLOOR)),
        ("VOLCANO_RIBS", q12(super::VOLCANO_RIBS)),
        ("CALDERA_ISLAND", q12(super::CALDERA_ISLAND)),
        ("CALDERA_ISLAND_RISE", q4(super::CALDERA_ISLAND_RISE)),
        (
            "SNOW_K",
            (super::SNOW_COOLING * (1 << 20) as f64)
                .round()
                .clamp(-65536.0, 65536.0) as i32,
        ),
        ("GLACIER_FILL", g.fill),
        ("GLACIER_SIDE", g.side),
        ("GLACIER_THICK", g.thick),
        ("GLACIER_THIN", g.thin),
        ("GLACIER_HEIGHT", g.height),
        ("GLACIER_WIDTH", g.width),
        ("GLACIER_HILLS", g.hills),
        ("GLACIER_WHOLE", g.whole),
        ("GLACIER_SNOUT", g.snout),
        ("GLACIER_MORAINE_END", g.moraine_end),
        ("GLACIER_MORAINE", g.moraine),
        ("GLACIER_CREVASSE_SCALE", g.crevasse_scale),
        ("GLACIER_CREVASSE_WIDTH", g.crevasse_width),
        ("GLACIER_CREVASSE_THICK", g.crevasse_thick),
        ("GLACIER_CREVASSE_DEPTH", g.crevasse_depth),
        ("FJORD_SCALE", q4(super::FJORD_SCALE)),
        ("FJORD_CORE", q12(super::FJORD_CORE)),
        ("FJORD_WALL", q12(super::FJORD_WALL)),
        ("FJORD_FLOOR", q4((SEA - super::FJORD_DEPTH) as f64)),
        ("FJORD_RISE", q4((super::FJORD_DEPTH + super::FJORD_HEAD) as f64)),
        ("FJORD_INLAND_FROM", q12(super::FJORD_INLAND.0)),
        ("FJORD_INLAND_TO", q12(super::FJORD_INLAND.1)),
        ("TEPUI_SIZE", q4(super::TEPUI_SIZE)),
        ("TEPUI_FROM", q12(super::TEPUI_FROM)),
        ("TEPUI_TOP_FROM", q12(super::TEPUI_FROM + super::TEPUI_CLIFF)),
        ("TEPUI_TALUS_FROM", q12(super::TEPUI_FROM - super::TEPUI_TALUS)),
        ("TEPUI_SHARE", q12(super::TEPUI_TALUS_SHARE)),
        ("TEPUI_LOW", q4(super::TEPUI_LOW)),
        ("TEPUI_SPAN", q4(super::TEPUI_HIGH - super::TEPUI_LOW)),
        ("TEPUI_TALL_SIZE", q4(super::TEPUI_TALL_SIZE)),
        ("TEPUI_ROUGH", q4(super::TEPUI_ROUGH)),
        ("TEPUI_ROUGH_SIZE", q4(super::TEPUI_ROUGH_SIZE)),
        ("SALT_LEVEL", super::salt_flats::level()),
        ("SALT_CRACK", q12(super::SALT_CRACK)),
        ("SALT_CRACK_SIZE", q4(super::SALT_CRACK_SIZE)),
        ("BASALT_CLIFF_TO", q12(0.0025)),
        ("BASALT_CLIFF", q4(super::BASALT_CLIFF as f64)),
        ("BASALT_SHELF", q4((SEA - super::BASALT_SHELF) as f64)),
        ("BASALT_STEPS", super::BASALT_STEPS),
        ("STACK_CELL", super::STACK_CELL),
        ("STACK_CHANCE", q12(super::STACK_CHANCE)),
        ("STACK_R_MIN", super::STACK_RADIUS.0),
        ("STACK_R_MAX", super::STACK_RADIUS.1),
        ("STACK_TOP_MIN", SEA + super::STACK_LOW),
        ("STACK_TOP_SPAN", super::STACK_HIGH - super::STACK_LOW + 1),
        ("STACK_CAP", super::STACK_CAP),
        ("HOODOO_CELL", super::HOODOO_CELL),
        ("HOODOO_CHANCE", q12(super::HOODOO_CHANCE)),
        ("HOODOO_R_MIN", super::HOODOO_RADIUS.0),
        ("HOODOO_R_MAX", super::HOODOO_RADIUS.1),
        ("HOODOO_LOW", super::HOODOO_LOW),
        ("HOODOO_SPAN", super::HOODOO_HIGH - super::HOODOO_LOW + 1),
        ("ATOLL_CELL", super::ATOLL_CELL),
        ("ATOLL_CHANCE", q12(super::ATOLL_CHANCE)),
        ("ATOLL_R_MIN", super::ATOLL_RADIUS.0),
        ("ATOLL_R_MAX", super::ATOLL_RADIUS.1),
        ("ATOLL_RING", super::ATOLL_RING),
        ("ATOLL_SLOPE", super::ATOLL_SLOPE),
        ("ATOLL_LAGOON", q4((SEA - super::ATOLL_LAGOON) as f64)),
        ("ATOLL_CHANNEL", (SEA - super::ATOLL_CHANNEL) * 16),
        ("ATOLL_ISLE", (SEA + 1) * 16),
        ("ATOLL_RIM", q4((SEA - 2) as f64)),
        ("ATOLL_CHANNEL_SIZE", q4(super::ATOLL_CHANNEL_SIZE)),
        ("ATOLL_CHANNELS", q12(super::ATOLL_CHANNELS)),
        ("INSEL_CELL", super::INSEL_CELL),
        ("INSEL_CHANCE", q12(super::INSEL_CHANCE)),
        ("INSEL_REACH", super::inselbergs::reach()),
        ("INSEL_LONG_MIN", super::INSEL_LONG.0),
        ("INSEL_LONG_SPAN", super::INSEL_LONG.1 - super::INSEL_LONG.0 + 1),
        ("INSEL_NARROW_MIN", q12(super::INSEL_NARROW.0)),
        ("INSEL_NARROW_SPAN", q12(super::INSEL_NARROW.1) - q12(super::INSEL_NARROW.0)),
        ("INSEL_HIGH_MIN", q4(super::INSEL_HIGH.0 as f64)),
        ("INSEL_HIGH_SPAN", q4((super::INSEL_HIGH.1 - super::INSEL_HIGH.0) as f64)),
        ("INSEL_SIDE", q12(0.3)),
        ("INSEL_GULLY", q12(super::INSEL_GULLY)),
        ("INSEL_GULLY_SIZE", q4(super::INSEL_GULLY_SIZE)),
        ("INSEL_GULLY_DEPTH", q4(super::INSEL_GULLY_DEPTH)),
        ("DRUMLIN_CELL", super::DRUMLIN_CELL),
        ("DRUMLIN_CHANCE", q12(super::DRUMLIN_CHANCE)),
        ("DRUMLIN_REACH", super::drumlins::reach()),
        ("DRUMLIN_LONG_MIN", super::DRUMLIN_LONG.0),
        ("DRUMLIN_LONG_SPAN", super::DRUMLIN_LONG.1 - super::DRUMLIN_LONG.0 + 1),
        ("DRUMLIN_NARROW_MIN", q12(super::DRUMLIN_NARROW.0)),
        ("DRUMLIN_NARROW_SPAN", q12(super::DRUMLIN_NARROW.1) - q12(super::DRUMLIN_NARROW.0)),
        ("DRUMLIN_TAIL", super::DRUMLIN_TAIL),
        ("DRUMLIN_HIGH_MIN", q4(super::DRUMLIN_HIGH.0 as f64)),
        ("DRUMLIN_HIGH_SPAN", q4((super::DRUMLIN_HIGH.1 - super::DRUMLIN_HIGH.0) as f64)),
        ("DRUMLIN_FLOW", super::DRUMLIN_FLOW),
        ("ESKER_SIZE", q4(super::ESKER_SIZE)),
        ("ESKER_WIDTH", q12(super::ESKER_WIDTH)),
        ("ESKER_HIGH", q4(super::ESKER_HIGH)),
        ("ESCARP_SIZE", q4(super::ESCARP_SIZE)),
        ("ESCARP_WALL", q12(super::ESCARP_WALL)),
        ("ESCARP_HIGH_MIN", q4(super::ESCARP_HIGH.0 as f64)),
        ("ESCARP_HIGH_SPAN", q4((super::ESCARP_HIGH.1 - super::ESCARP_HIGH.0) as f64)),
        ("ESCARP_TALL_SIZE", q4(super::ESCARP_TALL_SIZE)),
        ("RIFT_SIZE", q4(super::RIFT_SIZE)),
        ("RIFT_FLOOR", q12(super::RIFT_FLOOR)),
        ("RIFT_WALL", q12(super::RIFT_WALL)),
        ("RIFT_SHOULDER", q12(super::RIFT_SHOULDER)),
        ("RIFT_LIFT", q4(super::RIFT_LIFT as f64)),
        ("RIFT_BOTTOM", q4((SEA - super::RIFT_DEPTH) as f64)),
        ("RIFT_FLOOR_RISE", q4(super::RIFT_FLOOR_RISE as f64)),
        ("RIFT_FLOOR_SIZE", q4(super::RIFT_FLOOR_SIZE)),
        ("RIFT_FLOOR_SPREAD", q12(0.4)),
        ("STAR_CELL", super::STAR_CELL),
        ("STAR_CHANCE", q12(super::STAR_CHANCE)),
        ("STAR_REACH", super::star_dunes::reach()),
        ("STAR_RADIUS_MIN", super::STAR_RADIUS.0),
        ("STAR_RADIUS_SPAN", super::STAR_RADIUS.1 - super::STAR_RADIUS.0 + 1),
        ("STAR_HIGH_MIN", super::STAR_HIGH.0),
        ("STAR_HIGH_SPAN", super::STAR_HIGH.1 - super::STAR_HIGH.0),
        ("STAR_ARM_MIN", super::STAR_ARM.0),
        ("STAR_ARM_SPAN", super::STAR_ARM.1 - super::STAR_ARM.0),
    ];
    for (name, v) in consts {
        let _ = writeln!(s, "const BL_{name}: i32 = {v};");
    }
    // The areas, folded as `Area::at` folds them: one loop with one `bl_fbm` call, each term's
    // noise picked by a switch (NVIDIA inlines every call site, so one site per area keeps the
    // terrain shaders' compile short). A term is `ramp(((fbm * mul) >> 12) + add, from, to)`;
    // the loop stops at a zero, as the fold skips the rest.
    for (name, area) in AREAS {
        let _ = writeln!(s, "fn bl_area_{name}(t: u32, x: i32, z: i32) -> i32 {{\n    var v = ONE;");
        let _ = writeln!(s, "    for (var i = 0u; i < {}u; i++) {{", area.all.len());
        s.push_str("        var k = 0u;\n        var scale = 0;\n        var octaves = 3u;\n        var mul = ONE;\n        var add = 0;\n        var lo = 0;\n        var hi = 0;\n        switch i {\n");
        for (i, r) in area.all.iter().enumerate() {
            let (k, scale, octaves, mul, add, a, b) = match *r {
                Ramp::Noise { salt, scale, from, to } => {
                    let k = all
                        .iter()
                        .position(|&s| s == salt)
                        .expect("every area salt is in the header");
                    (format!("{k}u"), q4(scale).to_string(), 3, 4096, 0, from, to)
                }
                Ramp::Continent(a, b) => ("BLS_CONTINENT".into(), "desc[D_CONT_SCALE]".into(), 4, 6554, 614, a, b),
                Ramp::Temperature(a, b) => ("BLS_TEMPERATURE".into(), (1100 * 16).to_string(), 3, 5734, 0, a, b),
                Ramp::Humidity(a, b) => ("BLS_HUMIDITY".into(), (800 * 16).to_string(), 3, 5734, 0, a, b),
            };
            let case = if i + 1 == area.all.len() { "default".to_string() } else { format!("case {i}u") };
            let _ = writeln!(
                s,
                "            {case}: {{ k = {k}; scale = {scale}; octaves = {octaves}u; mul = {mul}; add = {add}; lo = {}; hi = {}; }}",
                q12(a),
                q12(b)
            );
        }
        s.push_str("        }\n        v = (v * ramp(((bl_fbm(t, k, x, z, scale, octaves) * mul) >> 12u) + add, lo, hi)) >> 12u;\n        if (v == 0) {\n            break;\n        }\n    }\n");
        let _ = writeln!(s, "    return {};\n}}", if area.not { "ONE - v" } else { "v" });
    }
    // `LAKE_AXES[a]` (a switch: a constant array indexed at run time is not every backend's).
    s.push_str("fn bl_axis(a: u32) -> vec2<i32> {\n    switch a {\n");
    for (i, (ux, uz)) in LAKE_AXES.iter().enumerate() {
        let case = if i + 1 == LAKE_AXES.len() { "default".to_string() } else { format!("case {i}u") };
        let _ = writeln!(s, "        {case}: {{ return vec2<i32>({ux}, {uz}); }}");
    }
    s.push_str("    }\n}\n");
    // terrain-wins: the erosion's twin, its constants from the Rust ones (`erosion::wgsl`).
    s.push_str(&super::erosion::wgsl());
    s.push_str(include_str!("gpu.wgsl"));
    s
}

/// A lake's words (`BLT_LAKE`): middle, radius and depth (Q4), axis, stretch, its shore noise's
/// size and its widest (Q4), as `lake_reach` works them out.
fn lake_words(out: &mut Vec<i32>, l: Lake) {
    let r = q4(l.radius as f64);
    let widest = r + ((r * q12(LAKE_WOBBLE)) >> 12);
    out.extend_from_slice(&[l.x, l.z, r, q4(l.depth as f64), l.axis as i32, l.stretch, q4(l.radius as f64 * LAKE_WOBBLE_SIZE), widest]);
}

/// The cells of size `cell` holding the blocks `a..=b`.
fn cells(a: i32, b: i32, cell: i32) -> std::ops::RangeInclusive<i32> {
    div_floor(a, cell).0..=div_floor(b, cell).0
}

/// The table for the points of the area `[x0, z0, x1, z1]` (blocks, inclusive; a near cube
/// column's): its header, its seeds, then each section (`SECTIONS`), as `gpu.wgsl` reads them.
pub fn tables(f: &Fields, [x0, z0, x1, z1]: [i32; 4], out: &mut Vec<i32>) {
    let points: Vec<(i32, i32)> = (z0..=z1)
        .flat_map(|z| (x0..=x1).map(move |x| (x, z)))
        .collect();
    let start = out.len();
    out.push(1 + SECTIONS.len() as i32);
    out.extend(std::iter::repeat_n(0, SECTIONS.len()));
    seeds(f, out);
    sections(f, &points, start, out);
}

/// The tables for groups of points (a distant tile's samples, `Landform::gpu`'s groups): a word
/// per group holding where its table starts (from the first word), the seeds they share, then
/// each group's table (a header pointing at those seeds, then its sections).
pub fn tables_groups(f: &Fields, groups: &[&[(i32, i32)]], out: &mut Vec<i32>) {
    let start = out.len();
    out.extend(std::iter::repeat_n(0, groups.len()));
    let shared = out.len();
    seeds(f, out);
    for (g, points) in groups.iter().enumerate() {
        let table = out.len();
        out[start + g] = (table - start) as i32;
        out.push(shared as i32 - table as i32);
        out.extend(std::iter::repeat_n(0, SECTIONS.len()));
        sections(f, points, table, out);
    }
}

/// The header's seeds (`salts`), then whether the erosion is on (`BLS_EROSION_ON`) and the
/// glaciers (`BLS_GLACIERS_ON`).
fn seeds(f: &Fields, out: &mut Vec<i32>) {
    for s in salts() {
        out.push(fixed::seed32(f.seed, s) as i32);
    }
    out.push(super::erosion::on() as i32);
    out.push(super::glaciers::on() as i32);
    out.push(super::fjords::on() as i32);
    out.push(super::tepuis::on() as i32);
    out.push(super::salt_flats::on() as i32);
    out.push(super::basalt_coast::on() as i32);
    out.push(super::sea_stacks::on() as i32);
    out.push(super::hoodoos::on() as i32);
    out.push(super::atolls::on() as i32);
    out.push(super::inselbergs::on() as i32);
    out.push(super::drumlins::on() as i32);
    out.push(super::escarpments::on() as i32);
    out.push(super::rifts::on() as i32);
    out.push(super::star_dunes::on() as i32);
}

/// The sections of the table at `start` (its header written, each section's start word 0) for
/// `points` (blocks): the sites any of them reads, as `customs` finds them. A table holding more
/// sites than a point reads gives it the same: `gpu.wgsl` takes each by its cell or reach.
fn sections(f: &Fields, points: &[(i32, i32)], start: usize, out: &mut Vec<i32>) {
    let at = |out: &Vec<i32>| (out.len() - start) as i32;
    let (mut x0, mut z0, mut x1, mut z1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for &(x, z) in points {
        (x0, z0, x1, z1) = (x0.min(x), z0.min(z), x1.max(x), z1.max(z));
    }
    if points.is_empty() {
        (x0, z0, x1, z1) = (0, 0, 0, 0);
    }
    let set: std::collections::HashSet<(i32, i32)> = points.iter().copied().collect();
    let head = start + 1;
    let here = Here::new(f, x0 * 16, z0 * 16);
    let section = |out: &mut Vec<i32>, i: usize| {
        let a = at(out);
        out[head + i] = a;
        out.push(0);
        a as usize + start
    };
    let count = |out: &mut Vec<i32>, c: usize, n: usize| out[c] = n as i32;

    // Karst towers: the cells round each column's (`karst::add`'s 3 by 3).
    let c = section(out, 0);
    let mut n = 0;
    for cz in div_floor(z0, KARST_CELL).0 - 1..=div_floor(z1, KARST_CELL).0 + 1 {
        for cx in div_floor(x0, KARST_CELL).0 - 1..=div_floor(x1, KARST_CELL).0 + 1 {
            if let Some(t) = karst::tower(&here, cx, cz) {
                out.extend_from_slice(&[cx, cz, t.x, t.z, t.radius, t.height]);
                n += 1;
            }
        }
    }
    count(out, c, n);

    // Sinkholes: each column's own cell.
    let c = section(out, 1);
    let mut n = 0;
    for cz in cells(z0, z1, SINK_CELL) {
        for cx in cells(x0, x1, SINK_CELL) {
            if let Some(s) = karst::sink_site(&here, cx, cz) {
                out.extend_from_slice(&[cx, cz, s.x, s.z, s.radius]);
                n += 1;
            }
        }
    }
    count(out, c, n);

    // Reef shores: the distance at the node of each point whose sea could be warm enough
    // (`reefs::add` asks nowhere else), each node once: node, distance; a node with no shore left out.
    let c = section(out, 2);
    let mut n = 0;
    let mut nodes = std::collections::HashSet::new();
    for &(x, z) in points {
        let node = (div_floor(x, REEF_STEP).0, div_floor(z, REEF_STEP).0);
        if nodes.contains(&node) || reefs::warm(&Here::new(f, x * 16, z * 16)) < q12(0.5) {
            continue;
        }
        nodes.insert(node);
        let h = Here::new(f, node.0 * REEF_STEP * 16, node.1 * REEF_STEP * 16);
        if let Some(d) = reefs::shore_distance(&h) {
            out.extend_from_slice(&[node.0, node.1, d]);
            n += 1;
        }
    }
    count(out, c, n);

    // The basins' lakes: the cells round each column's whose middle is within reach.
    let c = section(out, 3);
    let mut n = 0;
    let reach = LAKE_RADIUS.1 + ((LAKE_RADIUS.1 * q12(LAKE_WOBBLE)) >> 12) + lake_shore_most();
    for cz in div_floor(z0, LAKE_CELL).0 - 1..=div_floor(z1, LAKE_CELL).0 + 1 {
        for cx in div_floor(x0, LAKE_CELL).0 - 1..=div_floor(x1, LAKE_CELL).0 + 1 {
            let (_, _, [mx, mz]) = lake_middle(f.seed, cx, cz);
            if mx < x0 - reach || mx > x1 + reach || mz < z0 - reach || mz > z1 + reach {
                continue;
            }
            if let Some(l) = lake_site(f, cx, cz) {
                out.extend_from_slice(&[cx, cz]);
                lake_words(out, l);
                n += 1;
            }
        }
    }
    count(out, c, n);

    // The river cells over the area: the stretches and the lakes at rivers' ends listed for each.
    let c = section(out, 4);
    let mut n = 0;
    for cj in cells(z0, z1, RIVER_NODE) {
        for ci in cells(x0, x1, RIVER_NODE) {
            let (bx, bz) = (ci * RIVER_NODE, cj * RIVER_NODE);
            let region = net::region_at(f, bx, bz);
            let segs: Vec<&net::Seg> = region.near(bx, bz).collect();
            let lakes: Vec<Lake> = region.lakes_near(bx, bz).collect();
            out.extend_from_slice(&[ci, cj, segs.len() as i32, lakes.len() as i32]);
            for s in segs {
                out.extend_from_slice(&[s.a[0], s.a[1], s.b[0], s.b[1], s.flow[0], s.flow[1], s.rise]);
            }
            for l in lakes {
                lake_words(out, l);
            }
            n += 1;
        }
    }
    count(out, c, n);

    // Craters: each column's own cell.
    let c = section(out, 5);
    let mut n = 0;
    for cz in cells(z0, z1, CRATER_CELL) {
        for cx in cells(x0, x1, CRATER_CELL) {
            if let Some(k) = craters::crater(&here, cx, cz) {
                out.extend_from_slice(&[cx, cz, k.x, k.z, k.radius, k.depth, k.rim, k.ground]);
                n += 1;
            }
        }
    }
    count(out, c, n);

    // Tarns: each column's own cell, with the ground `customs` gives them.
    let before = |x: i32, z: i32| before_tarns(f, x * 16, z * 16) >> 4;
    let c = section(out, 6);
    let mut n = 0;
    for cz in cells(z0, z1, TARN_CELL) {
        for cx in cells(x0, x1, TARN_CELL) {
            if let Some(t) = tarns::tarn(f, cx, cz, &before) {
                out.extend_from_slice(&[cx, cz, t.x, t.z, t.radius, t.level, t.depth]);
                n += 1;
            }
        }
    }
    count(out, c, n);

    // The tarns' streams: the points on the streams of the cells round them.
    let ground = |x: i32, z: i32| with_tarns(f, x * 16, z * 16) >> 4;
    let c = section(out, 7);
    let mut n = 0;
    for cz in div_floor(z0, TARN_CELL).0 - 1..=div_floor(z1, TARN_CELL).0 + 1 {
        for cx in div_floor(x0, TARN_CELL).0 - 1..=div_floor(x1, TARN_CELL).0 + 1 {
            for (x, z, bed) in tarns::stream_path(f, cx, cz, &before, &ground) {
                if set.contains(&(x, z)) {
                    out.extend_from_slice(&[x, z, bed]);
                    n += 1;
                }
            }
        }
    }
    count(out, c, n);

    // Waystones within reach of any column (`line_river`'s square).
    let c = section(out, 8);
    let r = RIVER_LINE_WAYSTONE.1 as i32;
    let (mx, mz) = ((x0 + x1) / 2, (z0 + z1) / 2);
    let half = (x1 - x0).max(z1 - z0) / 2 + 1;
    let mut n = 0;
    for w in vitals::ley::waystones_near(f.seed, mx, mz, r + half) {
        if w.x >= x0 - r && w.x <= x1 + r && w.z >= z0 - r && w.z <= z1 + r {
            out.extend_from_slice(&[w.x, w.z]);
            n += 1;
        }
    }
    count(out, c, n);

    // Volcanoes, calderas and cinder cones: every one whose foot reaches a point (`volcanoes::add`).
    let c = section(out, 9);
    let mut n = 0;
    for v in super::volcanoes::all_in(f, x0, z0, x1, z1) {
        out.extend_from_slice(&v.words());
        n += 1;
    }
    count(out, c, n);
}
