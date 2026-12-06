//! Minecraft's building set: full cubes an imported Minecraft world builds with that the game had no
//! block for (Ronald, 11-26: "we can add missing blocks no problem"; the list and its batches:
//! `notes/crew/plans/rtx-parity-blocks.md`, batch 1). Each block keeps Minecraft's name, so the import
//! takes it as itself (`mcimport::map::block`: our block of the same name first). Textures are
//! placeholders until the block-textures pipeline paints ours (Minecraft's own only in the local
//! test pack). No recipes or worldgen yet: they come in imported worlds and the creative tabs.

use weft_sdk::*;

/// The sixteen dye colours, in Minecraft's order.
pub const DYES: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

/// A cube of the set: its name, sound group, hardness and how it draws.
#[derive(Clone, Copy)]
pub struct Cube {
    pub name: &'static str,
    pub sound: &'static str,
    pub hardness: f32,
    pub look: Look,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Solid,
    /// Holes (copper grates).
    Cutout,
    /// Gives light, 0-15.
    Light(u8),
    /// Falls like sand (concrete powder).
    Falling,
}

const fn c(name: &'static str, sound: &'static str, hardness: f32, look: Look) -> Cube {
    Cube { name, sound, hardness, look }
}

use Look::*;

/// The set's single blocks (the dye colours' sets are in `dyed`).
pub const CUBES: &[Cube] = &[
    // tuff
    c("tuff", "stone", 1.5, Solid),
    c("polished_tuff", "stone", 1.5, Solid),
    c("chiseled_tuff", "stone", 1.5, Solid),
    c("tuff_bricks", "stone", 1.5, Solid),
    c("chiseled_tuff_bricks", "stone", 1.5, Solid),
    // deepslate
    c("deepslate", "stone", 3.0, Solid),
    c("polished_deepslate", "stone", 3.5, Solid),
    c("chiseled_deepslate", "stone", 3.5, Solid),
    c("deepslate_bricks", "stone", 3.5, Solid),
    c("cracked_deepslate_bricks", "stone", 3.5, Solid),
    c("deepslate_tiles", "stone", 3.5, Solid),
    c("cracked_deepslate_tiles", "stone", 3.5, Solid),
    c("reinforced_deepslate", "stone", 55.0, Solid),
    // stone and bricks
    c("chiseled_stone_bricks", "stone", 1.5, Solid),
    // The comparison set (`COMPARISON_SET`), may be removed later: the RTX demo's views had them as
    // stone, dirt or our glacier ice (d37's import without the test package).
    c("andesite", "stone", 1.5, Solid),
    c("diorite", "stone", 1.5, Solid),
    c("polished_diorite", "stone", 1.5, Solid),
    c("calcite", "stone", 0.75, Solid),
    c("smooth_basalt", "stone", 1.25, Solid),
    c("dripstone_block", "stone", 1.5, Solid),
    c("rooted_dirt", "gravel", 0.5, Solid),
    c("mud", "gravel", 0.5, Solid),
    c("packed_ice", "glass", 0.5, Solid),
    c("blue_ice", "glass", 2.8, Solid),
    // Third (d124's import, same content proven, 11-28): plain terracotta (6,423,481 blocks of the demo
    // world, our banded clay) and polished andesite (4,017, stone); `map::block` takes both as their own.
    c("terracotta", "stone", 1.25, Solid),
    c("polished_andesite", "stone", 1.5, Solid),
    // Fourth (the same import, 11-28): blocks `map::block` took as a near one of ours.
    c("polished_granite", "stone", 1.5, Solid),
    c("netherrack", "stone", 0.4, Solid),
    c("magma_block", "stone", 0.5, Light(3)),
    c("crying_obsidian", "stone", 50.0, Light(10)),
    c("raw_iron_block", "stone", 5.0, Solid),
    c("packed_mud", "gravel", 1.0, Solid),
    c("deepslate_coal_ore", "stone", 4.5, Solid),
    c("deepslate_iron_ore", "stone", 4.5, Solid),
    c("deepslate_copper_ore", "stone", 4.5, Solid),
    c("deepslate_gold_ore", "stone", 4.5, Solid),
    c("deepslate_diamond_ore", "stone", 4.5, Solid),
    c("deepslate_redstone_ore", "stone", 4.5, Solid),
    // Batch 4's working blocks, as plain blocks for imported worlds (they do nothing yet).
    c("sculk_catalyst", "stone", 3.0, Light(6)),
    c("barrel", "wood", 2.5, Solid),
    c("spawner", "metal", 5.0, Cutout),
    c("vault", "metal", 50.0, Cutout),
    c("trial_spawner", "metal", 50.0, Cutout),
    // Batch 3's materials: what Minecraft's stairs, slabs and walls are made of that we lacked.
    c("mossy_stone_bricks", "stone", 1.5, Solid),
    c("cracked_stone_bricks", "stone", 1.5, Solid),
    c("smooth_stone", "stone", 2.0, Solid),
    c("cobbled_deepslate", "stone", 3.5, Solid),
    c("smooth_sandstone", "stone", 2.0, Solid),
    c("quartz_block", "stone", 0.8, Solid),
    c("mud_bricks", "stone", 1.5, Solid),
    c("end_stone", "stone", 3.0, Solid),
    c("bone_block", "stone", 2.0, Solid),
    c("polished_basalt", "stone", 1.25, Solid),
    c("blackstone", "stone", 1.5, Solid),
    c("polished_blackstone", "stone", 2.0, Solid),
    c("polished_blackstone_bricks", "stone", 1.5, Solid),
    c("gilded_blackstone", "stone", 1.5, Solid),
    // quartz
    c("smooth_quartz", "stone", 2.0, Solid),
    c("quartz_bricks", "stone", 0.8, Solid),
    c("chiseled_quartz_block", "stone", 0.8, Solid),
    // prismarine
    c("prismarine", "stone", 1.5, Solid),
    c("prismarine_bricks", "stone", 1.5, Solid),
    c("dark_prismarine", "stone", 1.5, Solid),
    c("sea_lantern", "glass", 0.3, Light(15)),
    // sculk and amethyst
    c("sculk", "mud", 0.2, Solid),
    c("amethyst_block", "glass", 1.5, Solid),
    c("budding_amethyst", "glass", 1.5, Solid),
    // ores and stores
    c("lapis_ore", "stone", 3.0, Solid),
    c("deepslate_lapis_ore", "stone", 4.5, Solid),
    c("emerald_ore", "stone", 3.0, Solid),
    c("deepslate_emerald_ore", "stone", 4.5, Solid),
    c("lapis_block", "stone", 3.0, Solid),
    c("emerald_block", "metal", 5.0, Solid),
    c("raw_copper_block", "stone", 5.0, Solid),
    c("raw_gold_block", "stone", 5.0, Solid),
    c("netherite_block", "metal", 50.0, Solid),
    // copper by age (wax is only Minecraft's: its waxed blocks import as these)
    c("cut_copper", "metal", 3.0, Solid),
    c("chiseled_copper", "metal", 3.0, Solid),
    c("copper_grate", "metal", 3.0, Cutout),
    c("exposed_copper", "metal", 3.0, Solid),
    c("exposed_cut_copper", "metal", 3.0, Solid),
    c("exposed_chiseled_copper", "metal", 3.0, Solid),
    c("exposed_copper_grate", "metal", 3.0, Cutout),
    c("weathered_copper", "metal", 3.0, Solid),
    c("weathered_cut_copper", "metal", 3.0, Solid),
    c("weathered_chiseled_copper", "metal", 3.0, Solid),
    c("weathered_copper_grate", "metal", 3.0, Cutout),
    c("oxidized_copper", "metal", 3.0, Solid),
    c("oxidized_cut_copper", "metal", 3.0, Solid),
    c("oxidized_chiseled_copper", "metal", 3.0, Solid),
    c("oxidized_copper_grate", "metal", 3.0, Cutout),
    // living and soft
    c("shroomlight", "wood", 1.0, Light(15)),
    c("ochre_froglight", "wood", 0.3, Light(15)),
    c("verdant_froglight", "wood", 0.3, Light(15)),
    c("pearlescent_froglight", "wood", 0.3, Light(15)),
    c("bamboo_block", "wood", 2.0, Solid),
    c("soul_sand", "sand", 0.5, Solid),
    c("sponge", "grass", 0.6, Solid),
    c("red_mushroom_block", "wood", 0.2, Solid),
    c("brown_mushroom_block", "wood", 0.2, Solid),
    c("mushroom_stem", "wood", 0.2, Solid),
    c("wet_sponge", "grass", 0.6, Solid),
    // Batch 7's plain ones: a note block, mangrove roots (open between), tables, nether bricks.
    c("note_block", "wood", 0.8, Solid),
    c("mangrove_roots", "wood", 0.7, Cutout),
    c("cartography_table", "wood", 2.5, Solid),
    c("smithing_table", "wood", 2.5, Solid),
    c("nether_bricks", "stone", 2.0, Solid),
    // Batch 8: Minecraft's coral blocks base lacked (brain's is base's own), dead ones, and more.
    c("tube_coral_block", "stone", 1.5, Solid),
    c("bubble_coral_block", "stone", 1.5, Solid),
    c("fire_coral_block", "stone", 1.5, Solid),
    c("horn_coral_block", "stone", 1.5, Solid),
    c("dead_tube_coral_block", "stone", 1.5, Solid),
    c("dead_brain_coral_block", "stone", 1.5, Solid),
    c("dead_bubble_coral_block", "stone", 1.5, Solid),
    c("dead_fire_coral_block", "stone", 1.5, Solid),
    c("dead_horn_coral_block", "stone", 1.5, Solid),
    c("chiseled_sandstone", "stone", 0.8, Solid),
    c("beehive", "wood", 0.6, Solid),
    // Batch 9: what still came in as stone (Bliss parity's list, 11-26).
    c("command_block", "metal", 50.0, Solid),
    c("repeating_command_block", "metal", 50.0, Solid),
    c("chain_command_block", "metal", 50.0, Solid),
    c("target", "grass", 0.5, Solid),
    // Batch 10.
    c("bee_nest", "wood", 0.3, Solid),
    c("lodestone", "stone", 3.5, Solid),
];

/// The dye colours' sets: `<colour>_<kind>` for each kind. Red, green and blue stained glass are
/// base's own already (`blocks.rs`, with their light filters).
pub const DYED: &[Cube] = &[
    c("wool", "cloth", 0.8, Solid),
    c("concrete", "stone", 1.8, Solid),
    c("concrete_powder", "sand", 0.5, Falling),
    c("terracotta", "stone", 1.25, Solid),
    c("glazed_terracotta", "stone", 1.4, Solid),
    c("stained_glass", "glass", 0.3, Solid),
];

/// Every block name of the set, the dyed ones included.
pub fn names() -> Vec<String> {
    let mut out: Vec<String> = CUBES.iter().map(|c| c.name.to_string()).collect();
    for kind in DYED {
        for dye in DYES {
            if kind.name == "stained_glass" && matches!(dye, "red" | "green" | "blue") {
                continue;
            }
            out.push(format!("{dye}_{}", kind.name));
        }
    }
    out
}

fn add(r: &mut Registry, name: String, cube: &Cube) {
    let glass = cube.name == "stained_glass";
    let b = r
        .block(Block::generated(name))
        .sound_group(cube.sound)
        .hardness(cube.hardness);
    let b = if cube.sound == "cloth" { b } else { b.mined_by("pickaxe", 0) };
    let b = match cube.look {
        Solid if glass => b.signal_blocker().translucent().cull_same().drops_nothing(),
        Solid => b,
        Cutout => b.cutout(),
        Light(l) => b.light(l),
        Falling => b.falling(),
    };
    b.tab(if glass || cube.sound == "cloth" { &crate::tabs::COLORED } else { &crate::tabs::BUILDING });
}

/// Minecraft's woods the game lacked (Ronald, 11-26: "Yes, own blocks"): a log and its stripped
/// twin, planks (in stairs, slabs and the other shapes, `#has_shapes`, and fences and gates,
/// `fences::WOODS`) and leaves, as base's own woods are made (`blocks.rs`), their leaves dropping
/// the plain sapling. No tree of them grows in our worlds yet: imported worlds and the creative
/// tabs only. Placeholder textures until our art is approved.
pub const WOODS: [&str; 3] = ["jungle", "dark_oak", "mangrove"];
/// Azalea's leaves only (Minecraft's azalea tree has an oak trunk), drawn in their own colours.
pub const AZALEA_LEAVES: [&str; 2] = ["azalea", "flowering_azalea"];
/// Minecraft's cherry leaves (the comparison set, `COMPARISON_SET`, may be removed later): pink all
/// year and untinted, as Minecraft's are. Ours (`base:cherry_leaves`) bloom only in spring, so the RTX
/// demo's cherry crown came out green in our summer scripts (d38). Drawn in `cherry_leaves`, our
/// blossom's art (Minecraft's in the comparison's local pack); it never grows anywhere.
pub const MC_CHERRY_LEAVES: &str = "mc_cherry_leaves";

/// Minecraft's lit campfire (the comparison set, `COMPARISON_SET`, may be removed later): the RTX
/// demo's wall braziers are `minecraft:campfire`, which Remix draws in Minecraft's model (four 4 px
/// logs crossed, a plate of embers, two 16 px fire planes on the diagonals) with Minecraft's
/// `campfire_fire` and the demo pack's `campfire_log_lit`; ours (`cooking::CAMPFIRE`, a 7 px box with
/// our own flame) is other content (remix-gap row 44, Manager 11-28). Its light as ours (light 15,
/// strength 1.25, coloured by the engine fire), so only the drawn content differs. Placeholder
/// pictures in git; Minecraft's and the demo's in the comparison's local pack. Never crafted.
pub const MC_CAMPFIRE: &str = "mc_campfire";
/// Its pictures, by Minecraft's names.
pub const MC_CAMPFIRE_PICTURES: [&str; 3] = ["campfire_log", "campfire_log_lit", "campfire_fire"];
/// Its smoke, as Minecraft's cosy campfire smoke (the Remix demo's braziers send it up 4-5 blocks):
/// shown at any distance it is drawn (`far_particles`), rising 1.4 blocks a second for 4-6.5 s,
/// 0.6-1.2 blocks across. Its frames by Minecraft's names (`big_smoke_0..11`): placeholders cut from
/// our own smoke in git, Minecraft's in the comparison's local pack. They play over its life, where
/// Minecraft's picks one at random (our particles have no such choice).
pub static MC_CAMPFIRE_SMOKE: Particle = Particle::named("mc_campfire_smoke");
/// Minecraft's fire (the comparison set, `COMPARISON_SET`, may be removed later): the RTX demo's nave
/// has an everlasting fire pit in the middle of its path, two `minecraft:fire` on netherrack at
/// (222, 110, 322-323), which Remix draws burning and the import made air (Manager 11-28). Its model is
/// Minecraft 1.21.1's for a fire with nothing burning beside it (`blockstates/fire.json`: the floor
/// model `template_fire_floor`, four planes 22.4 px tall leaning 22.5 degrees, and `template_fire_side`
/// on all four sides), in `fire_0` / `fire_1` by Minecraft's names (placeholders in git, the engine's
/// fire; Minecraft's in the comparison's local pack). Light: Minecraft's 15, coloured as Remix's
/// `WARM` (BlockTextureManager.java:1167; the mod has no light rule for fire, `BlockLightDefaults`,
/// and lights it only by its flame's emission maps `fire_0_s` / `fire_1_s`). Never crafted.
pub const MC_FIRE: &str = "mc_fire";
/// Its pictures, by Minecraft's names.
pub const MC_FIRE_PICTURES: [&str; 2] = ["fire_0", "fire_1"];
pub const MC_SMOKE_PICTURES: [&str; 12] = [
    "big_smoke_0",
    "big_smoke_1",
    "big_smoke_2",
    "big_smoke_3",
    "big_smoke_4",
    "big_smoke_5",
    "big_smoke_6",
    "big_smoke_7",
    "big_smoke_8",
    "big_smoke_9",
    "big_smoke_10",
    "big_smoke_11",
];

/// Every block `woods` makes (the shapes come from `#has_shapes` and `fences.rs`).
pub fn wood_names() -> Vec<String> {
    let mut out = Vec::new();
    for w in WOODS {
        out.extend([format!("{w}_log"), format!("stripped_{w}_log"), format!("{w}_planks"), format!("{w}_leaves")]);
    }
    out.extend(AZALEA_LEAVES.iter().map(|a| format!("{a}_leaves")));
    out.push(MC_CHERRY_LEAVES.into());
    out
}

fn woods(r: &mut Registry) {
    for w in WOODS {
        crate::blocks::log(r, Block::generated(format!("{w}_log")), w, &format!("{w}_leaves"), None);
        crate::blocks::planks(r, Block::generated(format!("{w}_planks")), w);
        crate::blocks::leaves(r, Block::generated(format!("{w}_leaves")), &format!("leaves_{w}"), "sapling", None);
    }
    for a in AZALEA_LEAVES {
        crate::blocks::leaves(r, Block::generated(format!("{a}_leaves")), &format!("leaves_{a}"), "sapling", None);
    }
    crate::blocks::leaves(r, Block::generated(MC_CHERRY_LEAVES.into()), "cherry_leaves", "sapling", None);
}

/// Minecraft's stairs and slabs (batch 3): these come in base's shapes too (`#has_shapes`: stairs,
/// slabs, vertical slabs, beams, eighths), base's own stones and woods already do.
pub const SHAPE_MATERIALS: &[&str] = &[
    "base:acacia_planks",
    "base:tuff",
    "base:polished_tuff",
    "base:tuff_bricks",
    "base:deepslate_bricks",
    "base:deepslate_tiles",
    "base:polished_deepslate",
    "base:cobbled_deepslate",
    "base:cut_copper",
    "base:exposed_cut_copper",
    "base:weathered_cut_copper",
    "base:oxidized_cut_copper",
    "base:mud_bricks",
    "base:blackstone",
    "base:polished_blackstone",
    "base:polished_blackstone_bricks",
    "base:smooth_quartz",
    "base:quartz_block",
    "base:smooth_sandstone",
    "base:smooth_stone",
    "base:mossy_stone_bricks",
    "base:red_sandstone",
    "base:prismarine",
    "base:prismarine_bricks",
    "base:dark_prismarine",
    // The comparison set (`COMPARISON_SET`), may be removed later: the demo world's andesite and diorite
    // stairs and slabs (d124: 1,038 blocks as stone's shapes).
    "base:andesite",
    "base:polished_andesite",
    "base:diorite",
    "base:polished_diorite",
];

/// Minecraft's walls (batch 3), of these: `<material>_wall`, a post and arms to the walls and
/// solid blocks beside it, as base's fences join.
pub const WALL_MATERIALS: &[&str] = &[
    "base:stone",
    "base:cobblestone",
    "base:mossy_cobblestone",
    "base:stone_bricks",
    "base:mossy_stone_bricks",
    "base:bricks",
    "base:sandstone",
    "base:red_sandstone",
    "base:mud_bricks",
    "base:tuff",
    "base:polished_tuff",
    "base:tuff_bricks",
    "base:cobbled_deepslate",
    "base:polished_deepslate",
    "base:deepslate_bricks",
    "base:deepslate_tiles",
    "base:blackstone",
    "base:polished_blackstone",
    "base:polished_blackstone_bricks",
    "base:prismarine",
    // The comparison set (`COMPARISON_SET`), may be removed later.
    "base:andesite",
    "base:diorite",
];

fn walls(r: &mut Registry) {
    r.tag("has_shapes", SHAPE_MATERIALS);
    r.tag("has_walls", WALL_MATERIALS);
    r.shapes_of("wall", "#has_walls", "_wall")
        .tag("walls")
        .tag("wall_joins")
        .shares_cell_with("#water")
        .joins(Facings::HORIZONTAL, "#wall_joins")
        .states(|p, s| {
            let mut s = s.model_box([4.0, 0.0, 4.0], [12.0, 16.0, 12.0]);
            for (side, min, max) in [
                ("north", [5.0, 0.0, 0.0], [11.0, 14.0, 4.0]),
                ("south", [5.0, 0.0, 12.0], [11.0, 14.0, 16.0]),
                ("west", [0.0, 0.0, 5.0], [4.0, 14.0, 11.0]),
                ("east", [12.0, 0.0, 5.0], [16.0, 14.0, 11.0]),
            ] {
                if p.is(side, "true") {
                    s = s.model_box(min, max);
                }
            }
            s
        })
        .tab(&crate::tabs::BUILDING);
}

/// Minecraft's copper bulbs (batch 4), by age: a lamp, `lit` or not, dimmer as it ages (15, 12, 8,
/// 4). Waxed ones import as these.
pub const BULBS: [(&str, u8); 4] = [("", 15), ("exposed_", 12), ("weathered_", 8), ("oxidized_", 4)];

pub fn bulb_names() -> Vec<String> {
    BULBS
        .iter()
        .map(|(age, _)| format!("{age}copper_bulb"))
        .collect()
}

fn bulbs(r: &mut Registry) {
    for (age, light) in BULBS {
        let name = format!("{age}copper_bulb");
        let (off, on): (&'static str, &'static str) = (leak(name.clone()), leak(format!("{name}_lit")));
        r.block(Block::generated(name))
            .sound_group("metal")
            .hardness(3.0)
            .mined_by("pickaxe", 0)
            .prop("lit", ["false", "true"])
            .states(move |p, s| if p.is("lit", "true") { s.texture(on).light(light) } else { s.texture(off) })
            .tab(&crate::tabs::BUILDING);
    }
}

/// Minecraft's trapdoors (batch 4): of the woods, and of copper by age; bamboo's and iron's (the
/// comparison set's fifth batch, 11-29: 8 and 3 in the RTX demo world, imported as air). Each in a
/// picture of its own name (the woods' a copy of their planks, Minecraft's in the comparison's local
/// pack, which had drawn them in the planks before: not the same content).
/// `half` top or bottom, `open` against the side it faces away from, as Minecraft's.
pub const TRAPDOOR_WOODS: [&str; 7] = ["oak", "spruce", "birch", "jungle", "acacia", "dark_oak", "mangrove"];

pub fn trapdoor_names() -> Vec<String> {
    let mut out: Vec<String> = TRAPDOOR_WOODS
        .iter()
        .map(|w| format!("{w}_trapdoor"))
        .collect();
    out.extend(BULBS.iter().map(|(age, _)| format!("{age}copper_trapdoor")));
    out.extend(["bamboo_trapdoor".to_string(), "iron_trapdoor".to_string()]);
    out
}

fn trapdoors(r: &mut Registry) {
    let mut kinds: Vec<(String, String, &str)> = TRAPDOOR_WOODS
        .iter()
        .map(|w| (format!("{w}_trapdoor"), format!("{w}_trapdoor"), "wood"))
        .collect();
    kinds.extend(
        BULBS
            .iter()
            .map(|(age, _)| (format!("{age}copper_trapdoor"), format!("{age}copper_trapdoor"), "metal")),
    );
    kinds.push(("bamboo_trapdoor".into(), "bamboo_trapdoor".into(), "wood"));
    kinds.push(("iron_trapdoor".into(), "iron_trapdoor".into(), "metal"));
    for (name, texture, sound) in kinds {
        r.block(Block::generated(name))
            .sound_group(sound)
            .texture(&texture)
            .hardness(3.0)
            .cutout()
            .not_solid()
            .shares_cell_with("#water")
            .facing(Facings::HORIZONTAL, Toward::Player)
            .prop("half", ["bottom", "top"])
            .prop("open", ["false", "true"])
            .states(|p, s| {
                if p.is("open", "true") {
                    // Up against the side behind it (written facing north, `.facing` turns it).
                    s.model_box([0.0, 0.0, 13.0], [16.0, 16.0, 16.0])
                } else if p.is("half", "top") {
                    s.model_box([0.0, 13.0, 0.0], [16.0, 16.0, 16.0])
                } else {
                    s.model_box([0.0, 0.0, 0.0], [16.0, 3.0, 16.0])
                }
            })
            .tab(&crate::tabs::BUILDING);
    }
}

/// Minecraft's rail (batch 4: 18,699 in the RTX demo world), its `shape` Minecraft's own so an
/// imported rail keeps it: flat straight and curved pieces (`rail`, `rail_corner`), and slopes one
/// block up toward the side named. Detector and activator rails import as it for now (powered ones as
/// `powered_rail`, below). No
/// carts ride it yet: a block to see.
pub const RAIL_SHAPES: [&str; 10] = [
    "north_south",
    "east_west",
    "ascending_east",
    "ascending_west",
    "ascending_north",
    "ascending_south",
    "south_east",
    "south_west",
    "north_west",
    "north_east",
];

fn rails(r: &mut Registry) {
    const NO: (&str, [f32; 4]) = ("", abi::UV_NO_FACE);
    r.block(Block::generated("rail".to_string()))
        .sound_group("metal")
        .hardness(0.7)
        .cutout()
        .not_solid()
        .prop("shape", RAIL_SHAPES)
        .states(|p, s| {
            let shape = p.get("shape");
            // Everything is drawn running north and south (a curve from south to east, as
            // Minecraft's picture is), then turned the way its shape goes.
            let (front, texture) = match shape {
                "north_south" | "ascending_north" | "south_east" => {
                    (Dir::North, if shape == "south_east" { "rail_corner" } else { "rail" })
                }
                "east_west" | "ascending_east" | "south_west" => (Dir::East, if shape == "south_west" { "rail_corner" } else { "rail" }),
                "ascending_south" | "north_west" => (Dir::South, if shape == "north_west" { "rail_corner" } else { "rail" }),
                _ => (Dir::West, if shape == "north_east" { "rail_corner" } else { "rail" }),
            };
            let top = (texture, [0.0, 0.0, 16.0, 16.0]);
            let s = if shape.starts_with("ascending") {
                // A plank of rail 16 * sqrt 2 long through the cell's middle, tipped 45 degrees so
                // its north end is a block up.
                s.model_box_faces([0.0, 7.95, -3.31], [16.0, 8.0, 19.31], [NO, NO, NO, top, NO, NO])
                    .tilted([8.0, 8.0, 8.0], Dir::East, 45.0)
            } else {
                s.model_box_faces([0.0, 0.0, 0.0], [16.0, 1.0, 16.0], [NO, NO, NO, top, NO, NO])
            };
            s.hitbox([0.0, 0.0, 0.0], [16.0, 2.0, 16.0])
                .orientation(Orientation::new(Dir::Down, front))
        })
        .texture("rail")
        .tab(&crate::tabs::BUILDING);

    // Minecraft's powered rail: gold rails and a redstone stripe, straight or sloped only, red and
    // lit (`powered_rail_on_e`, look_glow_core under the Bliss look) while `power` is on, as Bliss
    // draws it (Manager 12-05; the RTX showcase's 34 powered ones read unlit as plain rails). It
    // follows the power around it; it does not yet pass power on to the next rails, and no cart rides it.
    r.block(Block::generated("powered_rail".to_string()))
        .signal_sink()
        .sound_group("metal")
        .hardness(0.7)
        .cutout()
        .not_solid()
        .prop("shape", &RAIL_SHAPES[..6])
        .prop("power", ["off", "on"])
        .states(|p, s| {
            let shape = p.get("shape");
            let texture = if p.is("power", "on") { "powered_rail_on" } else { "powered_rail" };
            let front = match shape {
                "north_south" | "ascending_north" => Dir::North,
                "east_west" | "ascending_east" => Dir::East,
                "ascending_south" => Dir::South,
                _ => Dir::West,
            };
            let top = (texture, [0.0, 0.0, 16.0, 16.0]);
            let s = if shape.starts_with("ascending") {
                s.model_box_faces([0.0, 7.95, -3.31], [16.0, 8.0, 19.31], [NO, NO, NO, top, NO, NO])
                    .tilted([8.0, 8.0, 8.0], Dir::East, 45.0)
            } else {
                s.model_box_faces([0.0, 0.0, 0.0], [16.0, 1.0, 16.0], [NO, NO, NO, top, NO, NO])
            };
            s.hitbox([0.0, 0.0, 0.0], [16.0, 2.0, 16.0])
                .orientation(Orientation::new(Dir::Down, front))
        })
        .texture("powered_rail")
        .tab(&crate::tabs::REDSTONE);
}

/// Batch 5, Minecraft's corals the RTX demo world grows (about 10,000 plants and fans that were
/// water): `<kind>_coral` (a crossed plant), `<kind>_coral_fan` (on the floor) and
/// `<kind>_coral_wall_fan` (on a wall, `facing` away from it), standing in water like kelp
/// (`shares_cell_with`). Dead ones are not here yet.
pub const CORALS: [&str; 5] = ["tube", "brain", "bubble", "fire", "horn"];

pub fn coral_names() -> Vec<String> {
    CORALS
        .iter()
        .flat_map(|k| [format!("{k}_coral"), format!("{k}_coral_fan"), format!("{k}_coral_wall_fan")])
        .collect()
}

/// Batch 5: the sea's and the lush caves' small plants: corals, sea pickles (a light of 6 to 15
/// by how many, as Minecraft's in water), big dripleaf (a leaf to stand on, on its stem), small
/// dripleaf, and cocoa pods on a jungle log (`age`, `facing` toward the log).
fn sea_and_caves(r: &mut Registry) {
    const NO: (&str, [f32; 4]) = ("", abi::UV_NO_FACE);
    for k in CORALS {
        for (name, texture) in [(format!("{k}_coral"), format!("{k}_coral")), (format!("{k}_coral_fan"), format!("{k}_coral_fan"))] {
            r.block(Block::generated(name))
                .plant()
                .texture(&texture)
                .shares_cell_with("#water")
                .sound_group("grass")
                .tab(&crate::tabs::NATURAL);
        }
        // A fan tipped up from the wall behind it (written facing north: the wall is south).
        let fan = leak(format!("{k}_coral_fan"));
        r.block(Block::generated(format!("{k}_coral_wall_fan")))
            .not_solid()
            .cutout()
            .hardness(0.0)
            .texture(fan)
            .shares_cell_with("#water")
            .sound_group("grass")
            .facing(Facings::HORIZONTAL, Toward::Face)
            .states(move |_, s| {
                let face = (fan, [0.0, 0.0, 16.0, 16.0]);
                s.model_box_faces([0.0, 7.95, 0.0], [16.0, 8.0, 16.0], [NO, NO, face, face, NO, NO])
                    .tilted([8.0, 8.0, 16.0], Dir::East, 22.5)
                    .hitbox([2.0, 4.0, 5.0], [14.0, 12.0, 16.0])
            })
            .tab(&crate::tabs::NATURAL);
    }
    r.block(Block::generated("sea_pickle".to_string()))
        .not_solid()
        .cutout()
        .hardness(0.0)
        .shares_cell_with("#water")
        .sound_group("grass")
        .prop("pickles", ["1", "2", "3", "4"])
        .states(|p, s| {
            let spots = [
                ([6.0, 0.0, 6.0], [10.0, 6.0, 10.0]),
                ([2.0, 0.0, 2.0], [6.0, 4.0, 6.0]),
                ([10.0, 0.0, 9.0], [14.0, 6.0, 13.0]),
                ([3.0, 0.0, 10.0], [7.0, 7.0, 14.0]),
            ];
            let n: usize = p.get("pickles").parse().unwrap_or(1);
            let s = spots[..n]
                .iter()
                .fold(s, |s, (min, max)| s.model_box(*min, *max));
            s.light([6, 9, 12, 15][n - 1])
        })
        .tab(&crate::tabs::NATURAL);
    r.block(Block::generated("big_dripleaf".to_string()))
        .sound_group("grass")
        .hardness(0.1)
        .cutout()
        .shares_cell_with("#water")
        .model_box([0.0, 15.0, 0.0], [16.0, 16.0, 16.0])
        .model_box([7.0, 0.0, 7.0], [9.0, 15.0, 9.0])
        .hitbox([0.0, 15.0, 0.0], [16.0, 16.0, 16.0])
        .tab(&crate::tabs::NATURAL);
    for name in ["big_dripleaf_stem", "small_dripleaf"] {
        r.block(Block::generated(name.to_string()))
            .plant()
            .shares_cell_with("#water")
            .sound_group("grass")
            .tab(&crate::tabs::NATURAL);
    }
    // `facing` toward the log it hangs on, as Minecraft's: written facing north, the log north.
    r.block(Block::generated("cocoa".to_string()))
        .not_solid()
        .cutout()
        .hardness(0.2)
        .sound_group("wood")
        .facing(Facings::HORIZONTAL, Toward::Away)
        .prop("age", ["0", "1", "2"])
        .states(|p, s| match p.get("age") {
            "0" => s.model_box([6.0, 7.0, 1.0], [10.0, 12.0, 5.0]),
            "1" => s.model_box([5.0, 5.0, 1.0], [11.0, 12.0, 7.0]),
            _ => s.model_box([4.0, 3.0, 1.0], [12.0, 12.0, 9.0]),
        })
        .tab(&crate::tabs::NATURAL);
}

/// Batch 7, the RTX demo world's last decorations: signs of each wood base has planks for, standing
/// (`rotation`, 16 ways) and on a wall, hanging from a ceiling and from a wall; banners of every
/// dye, standing and on a wall; hoppers (`facing` their spout); skeleton skulls; cauldrons, empty
/// and with water (`level`); composters; hanging roots; a nether brick fence. Text, patterns and
/// what they hold are not drawn, and none of them works yet: imported worlds and the creative tabs.
pub const SIGN_WOODS: [&str; 8] = ["oak", "spruce", "birch", "jungle", "acacia", "dark_oak", "mangrove", "cherry"];

pub fn sign_names() -> Vec<String> {
    SIGN_WOODS
        .iter()
        .flat_map(|w| ["sign", "wall_sign", "hanging_sign", "wall_hanging_sign"].map(|k| format!("{w}_{k}")))
        .collect()
}

pub fn banner_names() -> Vec<String> {
    DYES.iter()
        .flat_map(|d| [format!("{d}_banner"), format!("{d}_wall_banner")])
        .collect()
}

/// Batch 7's blocks drawn in another's picture: (block, texture).
pub const DRAWN_AS: [(&str, &str); 3] =
    [("skeleton_wall_skull", "skeleton_skull"), ("water_cauldron", "cauldron"), ("nether_brick_fence", "nether_bricks")];

/// A standing sign's, banner's or skull's 16 ways round (`rotation`, 22.5 degrees each).
const ROTATIONS: [&str; 16] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15"];

/// The degrees a `rotation` turns a model about the cell's middle.
fn rotation(p: &Props) -> f32 {
    p.get("rotation").parse::<f32>().unwrap_or(0.0) * -22.5
}

/// Every face of a box drawn whole in `texture`.
fn all(texture: &str) -> [(&str, [f32; 4]); 6] {
    [(texture, [0.0, 0.0, 16.0, 16.0]); 6]
}

/// A hollow box: a floor at `floor` and four walls 2/16 thick up to the top (a cauldron, a composter).
fn tub<'s>(s: State<'s>, floor: f32) -> State<'s> {
    s.model_box([0.0, floor, 0.0], [16.0, floor + 1.0, 16.0])
        .model_box([0.0, floor, 0.0], [2.0, 16.0, 16.0])
        .model_box([14.0, floor, 0.0], [16.0, 16.0, 16.0])
        .model_box([2.0, floor, 0.0], [14.0, 16.0, 2.0])
        .model_box([2.0, floor, 14.0], [14.0, 16.0, 16.0])
        .hitbox([0.0, 0.0, 0.0], [16.0, 16.0, 16.0])
}

fn decorations(r: &mut Registry) {
    for wood in SIGN_WOODS {
        let planks = leak(format!("planks_{wood}"));
        // Standing: a board on a post, turned by `rotation`.
        r.block(Block::generated(format!("{wood}_sign")))
            .not_solid()
            .cutout()
            .hardness(1.0)
            .sound_group("wood")
            .texture(planks)
            .prop("rotation", ROTATIONS)
            .states(|p, s| {
                let deg = rotation(p);
                s.model_box([0.0, 9.33, 7.33], [16.0, 17.33, 8.67])
                    .tilted([8.0, 8.0, 8.0], Dir::Up, deg)
                    .model_box([7.33, 0.0, 7.33], [8.67, 9.33, 8.67])
                    .tilted([8.0, 8.0, 8.0], Dir::Up, deg)
                    .hitbox([4.0, 0.0, 4.0], [12.0, 16.0, 12.0])
            })
            .tab(&crate::tabs::BUILDING);
        // On a wall: the board flat on the wall behind (written facing north, the wall south).
        r.block(Block::generated(format!("{wood}_wall_sign")))
            .not_solid()
            .cutout()
            .hardness(1.0)
            .sound_group("wood")
            .texture(planks)
            .facing(Facings::HORIZONTAL, Toward::Face)
            .states(|_, s| s.model_box([0.0, 4.33, 14.67], [16.0, 12.33, 16.0]))
            .tab(&crate::tabs::BUILDING);
        // Hanging under a ceiling, turned by `rotation`: on two chains, or `attached` (hung under
        // something narrower than a block, or placed so) on one hook, Minecraft's "V chains": its
        // sign texture's chain links from the board's two top corners up to one point (the RTX
        // demo's spruce sign at 230 113 321, a dark arch over it in Remix's 8-nave_day, rtx-parity
        // 12-03). Drawn as a one-texel staircase of chain, as the links are pixels on that plane.
        r.block(Block::generated(format!("{wood}_hanging_sign")))
            .not_solid()
            .cutout()
            .hardness(1.0)
            .sound_group("wood")
            .texture(planks)
            .prop("rotation", ROTATIONS)
            .prop("attached", ["false", "true"])
            .states(move |p, s| {
                let deg = rotation(p);
                let mut s = s
                    .model_box_faces([1.0, 0.0, 7.0], [15.0, 10.0, 9.0], all(planks))
                    .tilted([8.0, 8.0, 8.0], Dir::Up, deg);
                if p.is("attached", "true") {
                    // A fully opaque texel of the chain picture (its links' dark iron).
                    let link = [("chain", [1.0, 1.0, 2.0, 2.0]); 6];
                    for i in 0..6 {
                        let (i, y) = (i as f32, 10.0 + i as f32);
                        s = s
                            .model_box_faces([2.0 + i, y, 7.5], [3.0 + i, y + 1.0, 8.5], link)
                            .tilted([8.0, 8.0, 8.0], Dir::Up, deg)
                            .model_box_faces([13.0 - i, y, 7.5], [14.0 - i, y + 1.0, 8.5], link)
                            .tilted([8.0, 8.0, 8.0], Dir::Up, deg);
                    }
                } else {
                    s = s
                        .model_box_faces([2.0, 10.0, 7.5], [3.0, 16.0, 8.5], all("chain"))
                        .tilted([8.0, 8.0, 8.0], Dir::Up, deg)
                        .model_box_faces([13.0, 10.0, 7.5], [14.0, 16.0, 8.5], all("chain"))
                        .tilted([8.0, 8.0, 8.0], Dir::Up, deg);
                }
                s.hitbox([1.0, 0.0, 4.0], [15.0, 16.0, 12.0])
            })
            .tab(&crate::tabs::BUILDING);
        // From a wall: a bar out of it, the board hanging under on chains (written facing north).
        r.block(Block::generated(format!("{wood}_wall_hanging_sign")))
            .not_solid()
            .cutout()
            .hardness(1.0)
            .sound_group("wood")
            .texture(planks)
            .facing(Facings::HORIZONTAL, Toward::Face)
            .states(move |_, s| {
                s.model_box_faces([0.0, 14.0, 6.0], [16.0, 16.0, 10.0], all(planks))
                    .model_box_faces([1.0, 0.0, 7.0], [15.0, 10.0, 9.0], all(planks))
                    .model_box_faces([2.0, 10.0, 7.5], [3.0, 14.0, 8.5], all("chain"))
                    .model_box_faces([13.0, 10.0, 7.5], [14.0, 14.0, 8.5], all("chain"))
            })
            .tab(&crate::tabs::BUILDING);
    }
    for dye in DYES {
        let wool = leak(format!("{dye}_wool"));
        // Standing: a pole, a bar across its top and the cloth hanging from it, two blocks tall.
        r.block(Block::generated(format!("{dye}_banner")))
            .not_solid()
            .cutout()
            .hardness(1.0)
            .sound_group("cloth")
            .texture(wool)
            .prop("rotation", ROTATIONS)
            .states(move |p, s| {
                let deg = rotation(p);
                s.model_box_faces([7.33, 0.0, 7.33], [8.67, 28.0, 8.67], all("planks_oak"))
                    .tilted([8.0, 8.0, 8.0], Dir::Up, deg)
                    .model_box_faces([1.33, 28.0, 7.33], [14.67, 29.33, 8.67], all("planks_oak"))
                    .tilted([8.0, 8.0, 8.0], Dir::Up, deg)
                    .model_box_faces([1.33, 2.67, 8.67], [14.67, 28.0, 9.33], all(wool))
                    .tilted([8.0, 8.0, 8.0], Dir::Up, deg)
                    .hitbox([4.0, 0.0, 4.0], [12.0, 16.0, 12.0])
            })
            .tab(&crate::tabs::COLORED);
        // On a wall: the bar against it and the cloth hanging down into the block below
        // (written facing north, the wall south).
        r.block(Block::generated(format!("{dye}_wall_banner")))
            .not_solid()
            .cutout()
            .hardness(1.0)
            .sound_group("cloth")
            .texture(wool)
            .facing(Facings::HORIZONTAL, Toward::Face)
            .states(move |_, s| {
                s.model_box_faces([1.33, 14.67, 14.0], [14.67, 16.0, 15.33], all("planks_oak"))
                    .model_box_faces([1.33, -10.67, 13.33], [14.67, 14.67, 14.0], all(wool))
                    .hitbox([1.33, 0.0, 13.0], [14.67, 16.0, 16.0])
            })
            .tab(&crate::tabs::COLORED);
    }
    // A hopper: a bowl, its neck and the spout `facing` down or out of a side.
    r.block(Block::generated("hopper".to_string()))
        .cutout()
        .hardness(3.0)
        .sound_group("metal")
        .mined_by("pickaxe", 0)
        .prop("facing", ["down", "north", "south", "west", "east"])
        .states(|p, s| {
            let s = s
                .model_box([0.0, 10.0, 0.0], [16.0, 11.0, 16.0])
                .model_box([0.0, 11.0, 0.0], [2.0, 16.0, 16.0])
                .model_box([14.0, 11.0, 0.0], [16.0, 16.0, 16.0])
                .model_box([2.0, 11.0, 0.0], [14.0, 16.0, 2.0])
                .model_box([2.0, 11.0, 14.0], [14.0, 16.0, 16.0])
                .model_box([4.0, 4.0, 4.0], [12.0, 10.0, 12.0])
                .hitbox([0.0, 10.0, 0.0], [16.0, 16.0, 16.0])
                .hitbox([4.0, 4.0, 4.0], [12.0, 10.0, 12.0]);
            let (min, max) = match p.get("facing") {
                "north" => ([6.0, 4.0, 0.0], [10.0, 8.0, 4.0]),
                "south" => ([6.0, 4.0, 12.0], [10.0, 8.0, 16.0]),
                "west" => ([0.0, 4.0, 6.0], [4.0, 8.0, 10.0]),
                "east" => ([12.0, 4.0, 6.0], [16.0, 8.0, 10.0]),
                _ => ([6.0, 0.0, 6.0], [10.0, 4.0, 10.0]),
            };
            s.model_box(min, max)
        })
        .tab(&crate::tabs::FUNCTIONAL);
    r.block(Block::generated("hanging_roots".to_string()))
        .plant()
        .shares_cell_with("#water")
        .sound_group("grass")
        .tab(&crate::tabs::NATURAL);
    // A skeleton's skull: on the floor turned by `rotation`, or on a wall (written facing north).
    r.block(Block::generated("skeleton_skull".to_string()))
        .not_solid()
        .cutout()
        .hardness(1.0)
        .sound_group("stone")
        .prop("rotation", ROTATIONS)
        .states(|p, s| {
            s.model_box([4.0, 0.0, 4.0], [12.0, 8.0, 12.0])
                .tilted([8.0, 8.0, 8.0], Dir::Up, rotation(p))
                .hitbox([4.0, 0.0, 4.0], [12.0, 8.0, 12.0])
        })
        .tab(&crate::tabs::BUILDING);
    r.block(Block::generated("skeleton_wall_skull".to_string()))
        .not_solid()
        .cutout()
        .hardness(1.0)
        .sound_group("stone")
        .texture("skeleton_skull")
        .facing(Facings::HORIZONTAL, Toward::Face)
        .states(|_, s| s.model_box([4.0, 4.0, 8.0], [12.0, 12.0, 16.0]))
        .tab(&crate::tabs::BUILDING);
    // A cauldron on four short feet, and with water to its `level` (1-3).
    r.block(Block::generated("cauldron".to_string()))
        .cutout()
        .hardness(2.0)
        .sound_group("metal")
        .mined_by("pickaxe", 0)
        .states(|_, s| cauldron(s))
        .tab(&crate::tabs::FUNCTIONAL);
    r.block(Block::generated("water_cauldron".to_string()))
        .cutout()
        .hardness(2.0)
        .sound_group("metal")
        .mined_by("pickaxe", 0)
        .texture("cauldron")
        .prop("level", ["1", "2", "3"])
        .states(|p, s| {
            let top = 6.0 + 3.0 * p.get("level").parse::<f32>().unwrap_or(3.0);
            cauldron(s).model_box_faces([2.0, 4.0, 2.0], [14.0, top, 14.0], all("water_still"))
        })
        .tab(&crate::tabs::FUNCTIONAL);
    r.block(Block::generated("composter".to_string()))
        .cutout()
        .hardness(0.6)
        .sound_group("wood")
        .states(|_, s| tub(s, 0.0))
        .tab(&crate::tabs::FUNCTIONAL);
    crate::fences::fence_of(r, "nether_brick_fence", "nether_bricks", "stone", "pickaxe");
}

/// Batch 8, plants the RTX demo world has many of: bamboo (`age` its girth, `leaves`), cave vines
/// and their stems (`berries` glow 14, as Minecraft's: 6,752 lit in the demo world), azalea bushes,
/// pink petals, spore blossoms and soul fire (light 10). Placeholder pictures, named as Minecraft's.
pub const PLANTS: [&str; 8] =
    ["bamboo", "cave_vines", "cave_vines_plant", "azalea", "flowering_azalea", "pink_petals", "spore_blossom", "soul_fire"];
/// The pictures they are drawn in.
pub const PLANT_PICTURES: [&str; 15] = [
    "bamboo_stalk",
    "bamboo_small_leaves",
    "bamboo_large_leaves",
    "cave_vines",
    "cave_vines_lit",
    "cave_vines_plant",
    "cave_vines_plant_lit",
    "azalea_top",
    "azalea_side",
    "azalea_plant",
    "flowering_azalea_top",
    "flowering_azalea_side",
    "pink_petals",
    "spore_blossom",
    "soul_fire",
];

/// Two upright planes crossed through the cell's middle, drawn in `texture` (a plant's cross).
fn cross<'s>(s: State<'s>, texture: &'static str, height: f32) -> State<'s> {
    const NO: (&str, [f32; 4]) = ("", abi::UV_NO_FACE);
    let face = (texture, [0.0, 16.0 - height, 16.0, 16.0]);
    let plane = [NO, NO, NO, NO, face, face];
    s.model_box_faces([0.0, 0.0, 7.99], [16.0, height, 8.01], plane)
        .tilted([8.0, 8.0, 8.0], Dir::Up, 45.0)
        .model_box_faces([0.0, 0.0, 7.99], [16.0, height, 8.01], plane)
        .tilted([8.0, 8.0, 8.0], Dir::Up, -45.0)
}

fn plants(r: &mut Registry) {
    const NO: (&str, [f32; 4]) = ("", abi::UV_NO_FACE);
    r.block(Block::generated("bamboo".to_string()))
        .not_solid()
        .cutout()
        .hardness(1.0)
        .sound_group("wood")
        .texture("bamboo_stalk")
        .prop("age", ["0", "1"])
        .prop("leaves", ["none", "small", "large"])
        .states(|p, s| {
            let s = if p.is("age", "1") {
                s.model_box([6.5, 0.0, 6.5], [9.5, 16.0, 9.5])
            } else {
                s.model_box([7.0, 0.0, 7.0], [9.0, 16.0, 9.0])
            };
            let s = s.hitbox([6.5, 0.0, 6.5], [9.5, 16.0, 9.5]);
            match p.get("leaves") {
                "small" => cross(s, "bamboo_small_leaves", 16.0),
                "large" => cross(s, "bamboo_large_leaves", 16.0),
                _ => s,
            }
        })
        .tab(&crate::tabs::NATURAL);
    for name in ["cave_vines", "cave_vines_plant"] {
        let lit = leak(format!("{name}_lit"));
        r.block(Block::generated(name.to_string()))
            .plant()
            .climbable()
            .sound_group("grass")
            .prop("berries", ["false", "true"])
            .states(move |p, s| if p.is("berries", "true") { s.texture(lit).light(14) } else { s })
            .tab(&crate::tabs::NATURAL);
    }
    // A leafy top half on a crossed stem.
    for name in ["azalea", "flowering_azalea"] {
        let (top, side) = (leak(format!("{name}_top")), leak(format!("{name}_side")));
        r.block(Block::generated(name.to_string()))
            .cutout()
            .hardness(0.0)
            .sound_group("grass")
            .texture(top)
            .states(move |_, s| {
                let side = (side, [0.0, 0.0, 16.0, 8.0]);
                let top = (top, [0.0, 0.0, 16.0, 16.0]);
                let s = s.model_box_faces([0.0, 8.0, 0.0], [16.0, 16.0, 16.0], [side, side, top, top, side, side]);
                cross(s, "azalea_plant", 8.0)
            })
            .tab(&crate::tabs::NATURAL);
    }
    // Petals flat a little over the ground (every `flower_amount` drawn whole).
    r.block(Block::generated("pink_petals".to_string()))
        .not_solid()
        .cutout()
        .hardness(0.0)
        .sound_group("grass")
        .texture("pink_petals")
        .states(|_, s| {
            let face = ("pink_petals", [0.0, 0.0, 16.0, 16.0]);
            s.model_box_faces([0.0, 2.95, 0.0], [16.0, 3.0, 16.0], [NO, NO, face, face, NO, NO])
                .hitbox([0.0, 0.0, 0.0], [16.0, 3.0, 16.0])
        })
        .tab(&crate::tabs::NATURAL);
    // A flower flat under a ceiling.
    r.block(Block::generated("spore_blossom".to_string()))
        .not_solid()
        .cutout()
        .hardness(0.0)
        .sound_group("grass")
        .texture("spore_blossom")
        .states(|_, s| {
            let face = ("spore_blossom", [0.0, 0.0, 16.0, 16.0]);
            s.model_box_faces([1.0, 15.95, 1.0], [15.0, 16.0, 15.0], [NO, NO, face, face, NO, NO])
                .hitbox([2.0, 13.0, 2.0], [14.0, 16.0, 14.0])
        })
        .tab(&crate::tabs::NATURAL);
    r.block(Block::generated("soul_fire".to_string()))
        .plant()
        .light(10)
        .drops_nothing()
        .tab(&crate::tabs::NATURAL);
}

/// Batch 10: pressure plates of every kind Minecraft has, in their material (`(kind, texture)`),
/// the tall flowers (two blocks, `half`, drawn in `<name>_bottom` and `<name>_top`) and the
/// calibrated sculk sensor (half a block, as the plain one).
pub const PLATES: [(&str, &str); 12] = [
    ("stone", "stone"),
    ("polished_blackstone", "polished_blackstone"),
    ("oak", "planks_oak"),
    ("spruce", "planks_spruce"),
    ("birch", "planks_birch"),
    ("jungle", "planks_jungle"),
    ("acacia", "planks_acacia"),
    ("dark_oak", "planks_dark_oak"),
    ("mangrove", "planks_mangrove"),
    ("cherry", "planks_cherry"),
    ("light_weighted", "gold_block"),
    ("heavy_weighted", "iron_block"),
];
pub const TALL_FLOWERS: [&str; 4] = ["sunflower", "lilac", "rose_bush", "peony"];
/// Minecraft's small flowers base has no flower of its own for (base has dandelion and lily of the valley),
/// crossed planes in Minecraft's picture of the same name.
pub const FLOWERS: [&str; 10] = [
    "poppy",
    "allium",
    "azure_bluet",
    "blue_orchid",
    "cornflower",
    "oxeye_daisy",
    "red_tulip",
    "orange_tulip",
    "pink_tulip",
    "white_tulip",
];

fn batch10(r: &mut Registry) {
    for (kind, texture) in PLATES {
        let wood = texture.starts_with("planks_");
        let b = r
            .block(Block::generated(format!("{kind}_pressure_plate")))
            .not_solid()
            .cutout()
            .hardness(0.5)
            .sound_group(if wood { "wood" } else { "stone" })
            .texture(texture)
            .model_box([1.0, 0.0, 1.0], [15.0, 1.0, 15.0]);
        let b = if wood { b } else { b.mined_by("pickaxe", 0) };
        b.tab(&crate::tabs::REDSTONE);
    }
    for name in TALL_FLOWERS {
        let (bottom, top) = (leak(format!("{name}_bottom")), leak(format!("{name}_top")));
        r.block(Block::generated(name.to_string()))
            .plant()
            .sound_group("grass")
            .prop("half", ["lower", "upper"])
            .states(move |p, s| s.texture(if p.is("half", "upper") { top } else { bottom }))
            .tab(&crate::tabs::NATURAL);
    }
    for name in FLOWERS {
        r.block(Block::generated(name.to_string()))
            .plant()
            .sound_group("grass")
            .texture(name)
            .tab(&crate::tabs::NATURAL);
    }
    small(r, "calibrated_sculk_sensor", &[([0.0, 0.0, 0.0], [16.0, 8.0, 16.0])], 1, "stone", None);
}

/// The comparison set's third batch (may be removed later; lod-ab's import audit, 11-28): blocks the
/// demo world has that came in as another. Mycelium (was podzol) and muddy mangrove roots (was dirt) as
/// cubes with their own tops, sweet berry bushes (were a hazel bush) crossed, wood buttons (were stone
/// ones) in their planks. Placeholder pictures, named as Minecraft's (Minecraft's in the comparison's
/// local pack). Not the wildflowers and dry grasses: newer than 1.21.1, which both references (vanilla
/// and the RTX demo) run, so they load there as air (`mcimport::map::after_1_21_1`).
pub const COMPARISON_EXTRAS: [&str; 4] = ["mycelium", "muddy_mangrove_roots", "sweet_berry_bush", "powder_snow"];
/// Its pictures beyond the blocks' own names.
pub const COMPARISON_PICTURES: [&str; 5] =
    ["mycelium_top", "mycelium_side", "muddy_mangrove_roots_top", "muddy_mangrove_roots_side", "sweet_berry_bush_stage3"];
/// The comparison set's fourth batch beyond its cubes (may be removed later; d124's import, same content
/// proven, 11-28): cut sandstone (was sandstone) with sandstone's top, the large fern (was tall grass) two
/// blocks tall and tinted as grass, tall seagrass (was seagrass) and kelp's stem (was kelp's tip), both in
/// water. Placeholder pictures, named as Minecraft's (Minecraft's in the comparison's local pack).
pub const COMPARISON_FOURTH: [&str; 4] = ["cut_sandstone", "large_fern", "tall_seagrass", "kelp_plant"];
/// Its pictures.
pub const COMPARISON_FOURTH_PICTURES: [&str; 6] =
    ["cut_sandstone", "large_fern_bottom", "large_fern_top", "tall_seagrass_bottom", "tall_seagrass_top", "kelp_plant"];
/// The comparison set's fifth batch (may be removed later; 11-29): Minecraft 1.21.1 blocks the RTX demo
/// world's import had left as air (d125's mc_import report, Manager's same-content check): the bell
/// (6, a plain box of its body; the frame and posts are left out), tripwire (39) and its hook (40),
/// torchflower (40), mangrove propagule (15), bamboo fence (6), lightning rod (3, upright only) and
/// turtle egg (2, one egg whatever the count). Placeholder pictures, named as Minecraft's
/// (Minecraft's in the comparison's local pack; the bell's is its body cut from its entity picture).
pub const COMPARISON_FIFTH: [&str; 8] =
    ["bell", "tripwire", "tripwire_hook", "torchflower", "mangrove_propagule", "bamboo_fence", "lightning_rod", "turtle_egg"];
/// Its pictures.
pub const COMPARISON_FIFTH_PICTURES: [&str; 8] = COMPARISON_FIFTH;
/// The comparison set's beds (11-29): Minecraft's sixteen, each `<colour>_bed` in base's bed shape (one
/// block over both cells, no sleeping) and Minecraft's pictures of its colour in the comparison's pack.
pub const COMPARISON_BEDS: [&str; 16] = [
    "white_bed",
    "orange_bed",
    "magenta_bed",
    "light_blue_bed",
    "yellow_bed",
    "lime_bed",
    "pink_bed",
    "gray_bed",
    "light_gray_bed",
    "cyan_bed",
    "purple_bed",
    "blue_bed",
    "brown_bed",
    "green_bed",
    "red_bed",
    "black_bed",
];
/// The pictures of each, by base's bed's names (`beds::shape`): `<colour>_bed_top_head_0` and so on.
pub const COMPARISON_BED_PICTURES: [&str; 8] = [
    "bed_top_head_0",
    "bed_top_foot",
    "bed_head_west",
    "bed_head_east",
    "bed_head_north",
    "bed_foot_west",
    "bed_foot_east",
    "bed_foot_south",
];
/// The woods whose buttons are their own (base's woods with planks; others' come in as oak's).
pub const WOOD_BUTTONS: [&str; 8] = SIGN_WOODS;

fn comparison_extras(r: &mut Registry) {
    r.block(Block::generated("mycelium".to_string()))
        .sound_group("grass")
        .texture("mycelium_side")
        .top("mycelium_top")
        .bottom("dirt")
        .hardness(0.6)
        .mined_by("shovel", tool_tier::HAND)
        .tab(&crate::tabs::NATURAL);
    r.block(Block::generated("muddy_mangrove_roots".to_string()))
        .sound_group("gravel")
        .texture("muddy_mangrove_roots_side")
        .top("muddy_mangrove_roots_top")
        .bottom("muddy_mangrove_roots_top")
        .hardness(0.7)
        .mined_by("shovel", tool_tier::HAND)
        .tab(&crate::tabs::NATURAL);
    r.block(Block::generated("sweet_berry_bush".to_string()))
        .plant()
        .sound_group("grass")
        .texture("sweet_berry_bush_stage3")
        .tab(&crate::tabs::NATURAL);
    mc_campfire(r);
    mc_fire(r);
    // Powder snow: drawn as a cube of its own picture (Minecraft's sinking into it is not ours).
    r.block(Block::generated("powder_snow".to_string()))
        .sound_group("snow")
        .texture("powder_snow")
        .hardness(0.25)
        .mined_by("shovel", tool_tier::HAND)
        .tab(&crate::tabs::NATURAL);
    for w in WOOD_BUTTONS {
        let planks = leak(format!("planks_{w}"));
        crate::redstone::button(r, Block::generated(format!("{w}_button")), planks, planks, "wood");
    }
    // The fourth batch (`COMPARISON_FOURTH`).
    r.block(Block::generated("cut_sandstone".to_string()))
        .sound_group("stone")
        .texture("cut_sandstone")
        .top("sandstone_top")
        .bottom("sandstone_bottom")
        .hardness(0.8)
        .mined_by("pickaxe", 0)
        .tab(&crate::tabs::BUILDING);
    r.block(Block::generated("large_fern".to_string()))
        .plant()
        .sound_group("grass")
        .prop("half", ["lower", "upper"])
        .states(|p, s| {
            s.texture(if p.is("half", "upper") { "large_fern_top" } else { "large_fern_bottom" })
                .tint_kind(&tints::GRASS)
        })
        .tab(&crate::tabs::NATURAL);
    r.block(Block::generated("tall_seagrass".to_string()))
        .plant()
        .shares_cell_with("#water")
        .sound_group("grass")
        .prop("half", ["lower", "upper"])
        .states(|p, s| s.texture(if p.is("half", "upper") { "tall_seagrass_top" } else { "tall_seagrass_bottom" }))
        .tab(&crate::tabs::NATURAL);
    r.block(Block::generated("kelp_plant".to_string()))
        .plant()
        .shares_cell_with("#water")
        .sound_group("grass")
        .texture("kelp_plant")
        .tab(&crate::tabs::NATURAL);
    // The fifth batch (`COMPARISON_FIFTH`): simple shapes, Minecraft's pictures in the comparison's pack.
    // The bell's body (Minecraft's 6 x 7 x 6), hung from above or standing; its frame left out.
    r.block(Block::generated("bell".to_string()))
        .sound_group("metal")
        .texture("bell")
        .hardness(5.0)
        .mined_by("pickaxe", 0)
        .not_solid()
        .cutout()
        .prop("attachment", ["floor", "ceiling", "single_wall", "double_wall"])
        // Each face the whole picture (the body's side, cut from Minecraft's entity picture).
        .model_box_faces([5.0, 4.0, 5.0], [11.0, 11.0, 11.0], [("", [0.0, 0.0, 16.0, 16.0]); 6])
        .tab(&crate::tabs::BUILDING);
    // Tripwire: the string a pixel and a half above the ground across the block.
    r.block(Block::generated("tripwire".to_string()))
        .sound_group("cloth")
        .texture("tripwire")
        .not_solid()
        .cutout()
        .model_box([0.0, 1.0, 0.0], [16.0, 1.5, 16.0])
        .tab(&crate::tabs::BUILDING);
    // Its hook: a peg on the wall behind (written facing north, as the trapdoors).
    r.block(Block::generated("tripwire_hook".to_string()))
        .sound_group("wood")
        .texture("tripwire_hook")
        .not_solid()
        .cutout()
        .facing(Facings::HORIZONTAL, Toward::Player)
        .model_box([6.0, 1.0, 14.0], [10.0, 9.0, 16.0])
        .tab(&crate::tabs::BUILDING);
    for name in ["torchflower", "mangrove_propagule"] {
        r.block(Block::generated(name.to_string()))
            .plant()
            .sound_group("grass")
            .texture(name)
            .tab(&crate::tabs::NATURAL);
    }
    crate::fences::fence_of(r, "bamboo_fence", "bamboo_fence", "wood", "axe");
    r.block(Block::generated("lightning_rod".to_string()))
        .sound_group("metal")
        .texture("lightning_rod")
        .hardness(3.0)
        .mined_by("pickaxe", 0)
        .not_solid()
        .cutout()
        .model_box([6.0, 0.0, 6.0], [10.0, 16.0, 10.0])
        .tab(&crate::tabs::BUILDING);
    r.block(Block::generated("turtle_egg".to_string()))
        .sound_group("stone")
        .texture("turtle_egg")
        .hardness(0.5)
        .not_solid()
        .cutout()
        .model_box([5.0, 0.0, 4.0], [9.0, 7.0, 8.0])
        .tab(&crate::tabs::NATURAL);
    // The beds (`COMPARISON_BEDS`): base's bed shape, legs included, in pictures of the colour's own;
    // Minecraft's two cells import as one (`mcimport` map.rs, as base's bed).
    for name in COMPARISON_BEDS {
        let b = r
            .block(Block::generated(name.to_string()))
            .sound_group("wood")
            .texture(&format!("{name}_foot_south"))
            .facing(Facings::HORIZONTAL, Toward::Player);
        let colour = name.strip_suffix("_bed").unwrap_or(name);
        crate::beds::shape(b, move |n| format!("{colour}_{n}"))
            .hardness(0.2)
            .mined_by("axe", tool_tier::HAND)
            .tab(&crate::tabs::FUNCTIONAL);
    }
}

/// `MC_CAMPFIRE`: Minecraft's `template_campfire` model box by box, its faces in the engine's order
/// (west, east, down, up, north, south) with Minecraft's UVs (a reversed u is a mirrored face).
fn mc_campfire(r: &mut Registry) {
    const NO: (&str, [f32; 4]) = ("", weft_sdk::abi::UV_NO_FACE);
    const L: &str = "campfire_log";
    const LIT: &str = "campfire_log_lit";
    const FIRE: (&str, [f32; 4]) = ("campfire_fire", [0.0, 0.0, 16.0, 16.0]);
    // Minecraft's planes run 0.8-15.2 turned 45 degrees and rescaled to the corners: 21.2 wide.
    const HALF: f32 = 10.6;
    r.particle(&MC_CAMPFIRE_SMOKE)
        .textures(&MC_SMOKE_PICTURES)
        .life(4.0, 6.5)
        .size(0.6, 1.2)
        .gravity(0.0)
        .drag(1.0)
        .color(0xffff_fff2, 0xffff_ff00)
        .translucent();
    r.block(Block::generated(MC_CAMPFIRE.to_string()))
        .sound_group("wood")
        .far_particles(&["mc_campfire_smoke"])
        .texture(L)
        .model_box_faces(
            [1.0, 0.0, 0.0],
            [5.0, 4.0, 16.0],
            [
                (L, [16.0, 0.0, 0.0, 4.0]),
                (LIT, [0.0, 1.0, 16.0, 5.0]),
                (L, [0.0, 0.0, 16.0, 4.0]),
                (L, [0.0, 0.0, 16.0, 4.0]),
                (L, [0.0, 4.0, 4.0, 8.0]),
                (L, [0.0, 4.0, 4.0, 8.0]),
            ],
        )
        .model_box_faces(
            [11.0, 0.0, 0.0],
            [15.0, 4.0, 16.0],
            [
                (LIT, [16.0, 1.0, 0.0, 5.0]),
                (L, [0.0, 0.0, 16.0, 4.0]),
                (L, [0.0, 0.0, 16.0, 4.0]),
                (L, [0.0, 0.0, 16.0, 4.0]),
                (L, [0.0, 4.0, 4.0, 8.0]),
                (L, [0.0, 4.0, 4.0, 8.0]),
            ],
        )
        .model_box_faces(
            [0.0, 3.0, 1.0],
            [16.0, 7.0, 5.0],
            [
                (L, [0.0, 4.0, 4.0, 8.0]),
                (L, [0.0, 4.0, 4.0, 8.0]),
                (LIT, [0.0, 4.0, 16.0, 8.0]),
                (L, [0.0, 0.0, 16.0, 4.0]),
                (LIT, [0.0, 0.0, 16.0, 4.0]),
                (LIT, [16.0, 0.0, 0.0, 4.0]),
            ],
        )
        .model_box_faces(
            [0.0, 3.0, 11.0],
            [16.0, 7.0, 15.0],
            [
                (L, [0.0, 4.0, 4.0, 8.0]),
                (L, [0.0, 4.0, 4.0, 8.0]),
                (LIT, [0.0, 4.0, 16.0, 8.0]),
                (L, [0.0, 0.0, 16.0, 4.0]),
                (LIT, [16.0, 0.0, 0.0, 4.0]),
                (LIT, [0.0, 0.0, 16.0, 4.0]),
            ],
        )
        .model_box_faces(
            [5.0, 0.0, 0.0],
            [11.0, 1.0, 16.0],
            [
                NO,
                NO,
                (L, [0.0, 8.0, 16.0, 14.0]),
                (LIT, [0.0, 8.0, 16.0, 14.0]),
                (L, [0.0, 15.0, 6.0, 16.0]),
                (L, [10.0, 15.0, 16.0, 16.0]),
            ],
        )
        // The light's colour first, as ours (`cooking.rs`): a box of no size in the engine fire.
        .model_box_faces([8.0, 1.0, 8.0], [8.0, 1.0, 8.0], [NO, NO, ("core:fire", [0.0, 0.0, 16.0, 16.0]), NO, NO, NO])
        .unshaded()
        .model_box_faces([8.0 - HALF, 1.0, 8.0], [8.0 + HALF, 17.0, 8.0], [NO, NO, NO, NO, FIRE, FIRE])
        .tilted([8.0, 8.0, 8.0], Dir::Up, 45.0)
        .unshaded()
        .model_box_faces([8.0, 1.0, 8.0 - HALF], [8.0, 17.0, 8.0 + HALF], [FIRE, FIRE, NO, NO, NO, NO])
        .tilted([8.0, 8.0, 8.0], Dir::Up, 45.0)
        .unshaded()
        .hitbox([0.0, 0.0, 0.0], [16.0, 7.0, 16.0])
        .light_rgb(15, 11, 6)
        .set(&LIGHT_STRENGTH, 1.25)
        .hardness(2.0)
        .mined_by("axe", tool_tier::HAND)
        .tab(&crate::tabs::FUNCTIONAL);
}

/// `MC_FIRE`: Minecraft's `template_fire_floor` and `template_fire_side` (x4) box by box. Minecraft's
/// `rescale` (the leaning planes stretched by 1 / cos 22.5 across the turn) is done on the boxes, since
/// the engine's tilt turns without it; the side planes 0.01 in from each face, drawn both ways.
fn mc_fire(r: &mut Registry) {
    const NO: (&str, [f32; 4]) = ("", weft_sdk::abi::UV_NO_FACE);
    const F0: (&str, [f32; 4]) = ("fire_0", [0.0, 0.0, 16.0, 16.0]);
    const F1: (&str, [f32; 4]) = ("fire_1", [0.0, 0.0, 16.0, 16.0]);
    // Rescale about the turn's origin (8): k = 1 / cos(22.5 deg).
    const K: f32 = 1.082_392_2;
    let st = |v: f32| 8.0 + (v - 8.0) * K;
    let (lo, hi) = (st(0.0), st(22.4));
    let o = [8.0, 8.0, 8.0];
    r.block(Block::generated(MC_FIRE.to_string()))
        .not_solid()
        .cutout()
        .drops_nothing()
        .hardness(0.0)
        .texture("fire_0")
        // The light's colour first, as `mc_campfire`: a box of no size in the engine fire.
        .model_box_faces([8.0, 1.0, 8.0], [8.0, 1.0, 8.0], [NO, NO, ("core:fire", [0.0, 0.0, 16.0, 16.0]), NO, NO, NO])
        .unshaded()
        // The floor: two planes across z leaning about x, two across x leaning about z.
        .model_box_faces([0.0, lo, st(8.8)], [16.0, hi, st(8.8)], [NO, NO, NO, NO, NO, F0])
        .tilted(o, Dir::East, -22.5)
        .unshaded()
        .model_box_faces([0.0, lo, st(7.2)], [16.0, hi, st(7.2)], [NO, NO, NO, NO, F0, NO])
        .tilted(o, Dir::East, 22.5)
        .unshaded()
        .model_box_faces([st(8.8), lo, 0.0], [st(8.8), hi, 16.0], [F0, NO, NO, NO, NO, NO])
        .tilted(o, Dir::South, -22.5)
        .unshaded()
        .model_box_faces([st(7.2), lo, 0.0], [st(7.2), hi, 16.0], [NO, F0, NO, NO, NO, NO])
        .tilted(o, Dir::South, 22.5)
        .unshaded()
        // The sides (`fire_side` turned 0, 90, 180, 270 about y), both faces.
        .model_box_faces([0.0, 0.0, 0.01], [16.0, 22.4, 0.01], [NO, NO, NO, NO, F1, F1])
        .unshaded()
        .model_box_faces([15.99, 0.0, 0.0], [15.99, 22.4, 16.0], [F1, F1, NO, NO, NO, NO])
        .unshaded()
        .model_box_faces([0.0, 0.0, 15.99], [16.0, 22.4, 15.99], [NO, NO, NO, NO, F1, F1])
        .unshaded()
        .model_box_faces([0.01, 0.0, 0.0], [0.01, 22.4, 16.0], [F1, F1, NO, NO, NO, NO])
        .unshaded()
        .hitbox([0.0, 0.0, 0.0], [16.0, 1.0, 16.0])
        .light_rgb(15, 9, 5)
        .tab(&crate::tabs::FUNCTIONAL);
}

/// A cauldron's tub on four feet.
fn cauldron(s: State<'_>) -> State<'_> {
    let s = tub(s, 3.0);
    [
        ([0.0, 0.0, 0.0], [4.0, 3.0, 4.0]),
        ([12.0, 0.0, 0.0], [16.0, 3.0, 4.0]),
        ([0.0, 0.0, 12.0], [4.0, 3.0, 16.0]),
        ([12.0, 0.0, 12.0], [16.0, 3.0, 16.0]),
    ]
    .into_iter()
    .fold(s, |s, (min, max)| s.model_box(min, max))
}

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

pub fn register(r: &mut Registry) {
    woods(r);
    bulbs(r);
    walls(r);
    rails(r);
    sea_and_caves(r);
    decorations(r);
    plants(r);
    batch10(r);
    comparison_extras(r);
    shaped(r);
    for cube in CUBES {
        add(r, cube.name.to_string(), cube);
    }
    for kind in DYED {
        for dye in DYES {
            if kind.name == "stained_glass" && matches!(dye, "red" | "green" | "blue") {
                continue;
            }
            add(r, format!("{dye}_{}", kind.name), kind);
        }
    }
}

/// Batch 2: the set's blocks with a shape of their own (`notes/crew/plans/rtx-parity-blocks.md`).
/// Their Minecraft states come in by name with their sides (`mcimport::map::block`).
pub const SHAPED: &[&str] = &[
    "glass_pane",
    "iron_bars",
    "vine",
    "glow_lichen",
    "sculk_vein",
    "cobweb",
    "moss_carpet",
    "fallen_leaves",
    "sculk_sensor",
    "sculk_shrieker",
    "decorated_pot",
    "flower_pot",
    "pointed_dripstone",
    "lantern",
    "soul_lantern",
    "chain",
    "end_rod",
    "candle",
    "amethyst_cluster",
    "large_amethyst_bud",
    "medium_amethyst_bud",
    "small_amethyst_bud",
    "dirt_path",
    // The comparison set (`COMPARISON_SET`), may be removed later.
    "brewing_stand",
    "dragon_egg",
    "soul_torch",
    "sea_pickle",
    "big_dripleaf",
    "big_dripleaf_stem",
    "small_dripleaf",
    "cocoa",
    "hopper",
    "hanging_roots",
    "skeleton_skull",
    "cauldron",
    "composter",
];

/// The comparison set: blocks in the RTX demo world's compared views (Remix's eight poses) that the game
/// had no block for, so our side showed nothing or another block where Remix drew them (Ronald, 11-27:
/// "If we need extra items, blocks, etc., we can just add them into our game ... we can just flag them
/// to be removed later on if needed"; the list: `notes/crew/plans/rtx-parity.md`, matched scene). The
/// storeroom's brewing stand and dragon egg came in as air, its soul torch as a warm torch. Comparison
/// set, may be removed later. (Its candles' count and `lit` are the set's own candles, not this list.)
/// Second (d37, without the test package): the nave's smooth basalt, the lighthouse's andesite,
/// calcite and diorites, the dripstone block (all stone), rooted dirt and mud (dirt), the ice cave's
/// packed and blue ice (our glacier ice), and andesite's wall (`WALL_MATERIALS`). Minecraft's
/// `*_wood` (bark on every face) is base's log in its `bark` axis, no new block.
pub const COMPARISON_SET: &[&str] = &[
    "brewing_stand",
    "dragon_egg",
    "soul_torch",
    "andesite",
    "diorite",
    "polished_diorite",
    "calcite",
    "smooth_basalt",
    "dripstone_block",
    "rooted_dirt",
    "mud",
    "packed_ice",
    "blue_ice",
    "mc_cherry_leaves",
    "mycelium",
    "muddy_mangrove_roots",
    "sweet_berry_bush",
    "powder_snow",
    "mc_campfire",
    "mc_fire",
    "terracotta",
    "polished_andesite",
    "polished_granite",
    "netherrack",
    "magma_block",
    "crying_obsidian",
    "raw_iron_block",
    "packed_mud",
    "deepslate_coal_ore",
    "deepslate_iron_ore",
    "deepslate_copper_ore",
    "deepslate_gold_ore",
    "deepslate_diamond_ore",
    "deepslate_redstone_ore",
    "cut_sandstone",
    "large_fern",
    "tall_seagrass",
    "kelp_plant",
    "bell",
    "tripwire",
    "tripwire_hook",
    "torchflower",
    "mangrove_propagule",
    "bamboo_fence",
    "lightning_rod",
    "turtle_egg",
    "white_bed",
    "orange_bed",
    "magenta_bed",
    "light_blue_bed",
    "yellow_bed",
    "lime_bed",
    "pink_bed",
    "gray_bed",
    "light_gray_bed",
    "cyan_bed",
    "purple_bed",
    "blue_bed",
    "brown_bed",
    "green_bed",
    "red_bed",
    "black_bed",
];

/// The dyed shaped blocks: `<colour>_stained_glass_pane`, `<colour>_carpet`, `<colour>_candle`.
pub const SHAPED_DYED: [&str; 3] = ["stained_glass_pane", "carpet", "candle"];

/// Every shaped block's name, the dyed ones included.
pub fn shaped_names() -> Vec<String> {
    let mut out: Vec<String> = SHAPED.iter().map(|n| n.to_string()).collect();
    for kind in SHAPED_DYED {
        out.extend(DYES.iter().map(|d| format!("{d}_{kind}")));
    }
    out
}

/// A dye's stained glass texture: base's own three (`glass_red` ..), the set's for the rest.
fn glass_texture(dye: &str) -> String {
    match dye {
        "red" | "green" | "blue" => format!("glass_{dye}"),
        _ => format!("{dye}_stained_glass"),
    }
}

/// A pane or bars: a 2/16 post joining its neighbours like Minecraft's, an arm to each side it joins.
fn pane(r: &mut Registry, name: String, texture: &str, see_through: bool, sound: &str) {
    let b = r
        .block(Block::generated(name))
        .sound_group(sound)
        .texture(texture)
        .tag("pane_joins")
        .joins(Facings::HORIZONTAL, "#pane_joins")
        .states(|p, s| {
            let mut s = s.model_box([7.0, 0.0, 7.0], [9.0, 16.0, 9.0]);
            for (side, min, max) in [
                ("north", [7.0, 0.0, 0.0], [9.0, 16.0, 7.0]),
                ("south", [7.0, 0.0, 9.0], [9.0, 16.0, 16.0]),
                ("west", [0.0, 0.0, 7.0], [7.0, 16.0, 9.0]),
                ("east", [9.0, 0.0, 7.0], [16.0, 16.0, 9.0]),
            ] {
                if p.is(side, "true") {
                    s = s.model_box(min, max);
                }
            }
            s
        })
        .hardness(0.3)
        .tab(&crate::tabs::BUILDING);
    if see_through {
        b.translucent()
    } else {
        b.cutout()
    };
}

/// Flat on the faces its state names, `depth`/16 off them (Minecraft's vine, glow lichen, sculk vein).
fn multiface(r: &mut Registry, name: &str, sides: &'static [&'static str], depth: f32, light: u8) {
    let mut b = r
        .block(Block::generated(name.to_string()))
        .sound_group("grass")
        .not_solid()
        .cutout()
        .hardness(0.2);
    for side in sides {
        b = b.prop(side, ["false", "true"]);
    }
    let tinted = name == "vine";
    let b = b.states(move |p, mut s| {
        for side in sides {
            if !p.is(side, "true") {
                continue;
            }
            let (min, max) = match *side {
                "north" => ([0.0, 0.0, 0.0], [16.0, 16.0, depth]),
                "south" => ([0.0, 0.0, 16.0 - depth], [16.0, 16.0, 16.0]),
                "west" => ([0.0, 0.0, 0.0], [depth, 16.0, 16.0]),
                "east" => ([16.0 - depth, 0.0, 0.0], [16.0, 16.0, 16.0]),
                "up" => ([0.0, 16.0 - depth, 0.0], [16.0, 16.0, 16.0]),
                _ => ([0.0, 0.0, 0.0], [16.0, depth, 16.0]),
            };
            s = s.model_box(min, max).unshaded();
        }
        // A vine is grey and takes the foliage's colour where it grows, as Minecraft's (whose
        // grey picture a resource pack brings): untinted, the RTX demo's vines came out beige
        // where RTX Remix draws them dark green (remix-gap row 42). On the state's own texture,
        // since upstream's `tint_kind` colours only the faces set so far.
        if tinted { s.tint_kind(&tints::FOLIAGE) } else { s }
    });
    let b = if light > 0 { b.light(light) } else { b };
    let b = if name == "vine" { b.climbable() } else { b };
    b.tab(&crate::tabs::NATURAL);
}

/// A small block of boxes, not in the way.
/// A lantern's traced light strength (1 a torch's; quarters, 0.25 at least).
const LANTERN_TRACED: f32 = 0.5;

fn small(r: &mut Registry, name: &str, boxes: &[([f32; 3], [f32; 3])], light: u8, sound: &str, texture: Option<&str>) {
    small_traced(r, name, boxes, light, sound, texture, None);
}

/// A box of `small_laid_out`: its corners and its texel rectangle (u0, v0, u1, v1) per face in -X, +X,
/// -Y, +Y, -Z, +Z order, as Minecraft's model gives it.
type LaidBox = ([f32; 3], [f32; 3], [[f32; 4]; 6]);

/// `small_traced` with Minecraft's texture layout: each face shows the texels its model names, not
/// those where the box stands (the lantern's and end rod's textures are laid out as Minecraft's
/// `template_lantern` and `end_rod` models read them: drawn where they stood, a lantern showed its
/// glass's lit middle over every face, no frame, a bright yellow column; the RTX storeroom, ptr_15).
fn small_laid_out(r: &mut Registry, name: &str, boxes: &[LaidBox], light: u8, sound: &str, strength: Option<f32>) {
    let mut b = r
        .block(Block::generated(name.to_string()))
        .sound_group(sound)
        .not_solid()
        .cutout()
        .hardness(0.3);
    for (min, max, uv) in boxes {
        b = b.model_box_faces(*min, *max, uv.map(|u| ("", u)));
    }
    let b = if light > 0 { b.light(light) } else { b };
    let b = match strength {
        Some(k) => b.set(&weft_sdk::LIGHT_STRENGTH, k),
        None => b,
    };
    b.tab(&crate::tabs::BUILDING);
}

/// `small`, with the path tracer's traced light strength set (`LIGHT_STRENGTH`) when `strength` is.
fn small_traced(
    r: &mut Registry,
    name: &str,
    boxes: &[([f32; 3], [f32; 3])],
    light: u8,
    sound: &str,
    texture: Option<&str>,
    strength: Option<f32>,
) {
    let mut b = r
        .block(Block::generated(name.to_string()))
        .sound_group(sound)
        .not_solid()
        .cutout()
        .hardness(0.3);
    if let Some(t) = texture {
        b = b.texture(t);
    }
    for (min, max) in boxes {
        b = b.model_box(*min, *max);
    }
    let b = if light > 0 { b.light(light) } else { b };
    let b = match strength {
        Some(k) => b.set(&weft_sdk::LIGHT_STRENGTH, k),
        None => b,
    };
    b.tab(&crate::tabs::BUILDING);
}

/// Minecraft's candles: one to four (`candles`) in the block, lit or not (`lit`), 3 light a lit
/// candle and none unlit, as Minecraft's. The RTX demo's storeroom holds fifteen, every one unlit,
/// and the set's candle glowed at 3 regardless.
fn candles(r: &mut Registry, name: &str) {
    r.block(Block::generated(name.to_string()))
        .sound_group("cloth")
        .not_solid()
        .cutout()
        .hardness(0.1)
        .prop("candles", ["1", "2", "3", "4"])
        .prop("lit", ["false", "true"])
        .states(|p, s| {
            let spots = [
                ([7.0, 0.0, 7.0], [9.0, 6.0, 9.0]),
                ([9.0, 0.0, 5.0], [11.0, 5.0, 7.0]),
                ([5.0, 0.0, 9.0], [7.0, 4.0, 11.0]),
                ([9.0, 0.0, 9.0], [11.0, 3.0, 11.0]),
            ];
            let n: usize = p.get("candles").parse().unwrap_or(1);
            // Minecraft's texture layout (`template_candle`): the body's sides from the 2-texel
            // strip at the texture's left (v 8 down by the candle's height), its top at v 6-8, its
            // bottom at 14-16, the wick at (0, 5). Read where each box stands, as `model_box` does,
            // they met the texture's clear texels and the candles drew nothing (the RTX demo's
            // storeroom table, ptr_dg 12-05).
            const NO: (&str, [f32; 4]) = ("", abi::UV_NO_FACE);
            let s = spots[..n].iter().fold(s, |s, (min, max)| {
                let side = ("", [0.0, 8.0, 2.0, 8.0 + (max[1] - min[1])]);
                let wick = ("", [0.0, 5.0, 1.0, 6.0]);
                let (wx, wz) = (min[0] + 0.5, min[2] + 0.5);
                s.model_box_faces(*min, *max, [side, side, ("", [0.0, 14.0, 2.0, 16.0]), ("", [0.0, 6.0, 2.0, 8.0]), side, side])
                    .model_box_faces([wx, max[1], wz], [wx + 1.0, max[1] + 1.0, wz + 1.0], [wick, wick, NO, NO, wick, wick])
            });
            if p.get("lit") == "true" { s.light(3 * n as u8) } else { s }
        })
        .tab(&crate::tabs::BUILDING);
}

fn shaped(r: &mut Registry) {
    pane(r, "glass_pane".into(), "glass", false, "glass");
    for dye in DYES {
        pane(r, format!("{dye}_stained_glass_pane"), &glass_texture(dye), true, "glass");
    }
    pane(r, "iron_bars".into(), "iron_bars", false, "metal");
    const FIVE: &[&str] = &["east", "north", "south", "up", "west"];
    const SIX: &[&str] = &["down", "east", "north", "south", "up", "west"];
    multiface(r, "vine", FIVE, 0.8, 0);
    multiface(r, "glow_lichen", SIX, 0.1, 7);
    multiface(r, "sculk_vein", SIX, 0.1, 0);
    r.block(Block::generated("cobweb".to_string()))
        .plant()
        .sound_group("cloth")
        .hardness(4.0)
        .tab(&crate::tabs::NATURAL);
    r.block(Block::generated("pointed_dripstone".to_string()))
        .plant()
        .sound_group("stone")
        .hardness(1.5)
        .tab(&crate::tabs::NATURAL);
    // The traced light's strength (`LIGHT_STRENGTH`, 1 a torch's, 3.75 at most): the RTX demo lights its
    // storeroom with the amethyst (Remix's frames: 70-90 % of its walls purple, its lanterns dim, LabPBR
    // emission 0.08), where ours at 1 left the room the lanterns' warm (d38, 7 % purple; gap row 7).
    for (name, light, strength) in [
        ("amethyst_cluster", 5u8, 3.75f32),
        ("large_amethyst_bud", 4, 3.0),
        ("medium_amethyst_bud", 2, 1.5),
        ("small_amethyst_bud", 1, 0.75),
    ] {
        r.block(Block::generated(name.to_string()))
            .plant()
            .light(light)
            .set(&weft_sdk::LIGHT_STRENGTH, strength)
            .sound_group("glass")
            .hardness(1.5)
            .tab(&crate::tabs::NATURAL);
    }
    let carpet = [([0.0, 0.0, 0.0], [16.0, 1.0, 16.0])];
    small(r, "moss_carpet", &carpet, 0, "grass", Some("moss_block_top"));
    // Minecraft's leaf litter: a thin layer of dry leaves on the forest floor (base's own
    // `leaf_litter` is a whole block of soil, hence the other name).
    small(r, "fallen_leaves", &carpet, 0, "grass", None);
    // Batch 4: the sculk sensor and shrieker, half a block; pots.
    small(r, "sculk_sensor", &[([0.0, 0.0, 0.0], [16.0, 8.0, 16.0])], 1, "stone", None);
    small(r, "sculk_shrieker", &[([0.0, 0.0, 0.0], [16.0, 8.0, 16.0])], 0, "stone", None);
    small(r, "decorated_pot", &[([1.0, 0.0, 1.0], [15.0, 16.0, 15.0])], 0, "stone", None);
    small(r, "flower_pot", &[([5.0, 0.0, 5.0], [11.0, 6.0, 11.0])], 0, "stone", None);
    trapdoors(r);
    for dye in DYES {
        small(r, &format!("{dye}_carpet"), &carpet, 0, "cloth", Some(&format!("{dye}_wool")));
    }
    // Minecraft's `template_lantern`: the body's sides the glass in its frame (0, 2 - 6, 9), its top and
    // bottom (0, 9 - 6, 15); the cap's sides (1, 0 - 5, 2), its top (1, 10 - 5, 14). Its handle is left out.
    let body = [0.0, 2.0, 6.0, 9.0];
    let end = [0.0, 9.0, 6.0, 15.0];
    let cap = [1.0, 0.0, 5.0, 2.0];
    let lantern: [LaidBox; 2] = [
        ([5.0, 0.0, 5.0], [11.0, 7.0, 11.0], [body, body, end, end, body, body]),
        ([6.0, 7.0, 6.0], [10.0, 9.0, 10.0], [cap, cap, abi::UV_NO_FACE, [1.0, 10.0, 5.0, 14.0], cap, cap]),
    ];
    // Traced at half a torch's strength (the lightmap keeps 15 and 10): the RTX demo's lanterns cast
    // no light of their own, only their texture's glow (`BuiltinEmission`'s x 2.5 over LabPBR
    // emission 0.08), and its night storeroom is lit purple by the amethyst; ours at 1 flooded it
    // the lanterns' orange (ptr_4, 12-05).
    small_laid_out(r, "lantern", &lantern, 15, "metal", Some(LANTERN_TRACED));
    small_laid_out(r, "soul_lantern", &lantern, 10, "metal", Some(LANTERN_TRACED));
    small(r, "chain", &[([6.5, 0.0, 6.5], [9.5, 16.0, 9.5])], 0, "metal", None);
    // Minecraft's `end_rod` (standing): the rod's sides (0, 0 - 2, 15), its ends (2, 0 - 4, 2); the
    // base's sides (2, 6 - 6, 7), its top and bottom (2, 2 - 6, 6).
    let (rod, rod_end, base, base_end) = ([0.0, 0.0, 2.0, 15.0], [2.0, 0.0, 4.0, 2.0], [2.0, 6.0, 6.0, 7.0], [2.0, 2.0, 6.0, 6.0]);
    let end_rod: [LaidBox; 2] = [
        ([7.0, 1.0, 7.0], [9.0, 16.0, 9.0], [rod, rod, rod_end, rod_end, rod, rod]),
        ([6.0, 0.0, 6.0], [10.0, 1.0, 10.0], [base, base, base_end, base_end, base, base]),
    ];
    small_laid_out(r, "end_rod", &end_rod, 14, "wood", None);
    candles(r, "candle");
    for dye in DYES {
        candles(r, &format!("{dye}_candle"));
    }
    // The comparison set (`COMPARISON_SET`), may be removed later: Minecraft's light 1 for both.
    let stand = [
        ([7.0, 0.0, 7.0], [9.0, 14.0, 9.0]),
        ([9.0, 0.0, 5.0], [15.0, 2.0, 11.0]),
        ([2.0, 0.0, 1.0], [8.0, 2.0, 7.0]),
        ([2.0, 0.0, 9.0], [8.0, 2.0, 15.0]),
    ];
    small(r, "brewing_stand", &stand, 1, "metal", None);
    let egg = [
        ([3.0, 0.0, 3.0], [13.0, 1.0, 13.0]),
        ([2.0, 1.0, 2.0], [14.0, 3.0, 14.0]),
        ([1.0, 3.0, 1.0], [15.0, 8.0, 15.0]),
        ([2.0, 8.0, 2.0], [14.0, 11.0, 14.0]),
        ([3.0, 11.0, 3.0], [13.0, 13.0, 13.0]),
        ([4.0, 13.0, 4.0], [12.0, 14.0, 12.0]),
        ([5.0, 14.0, 5.0], [11.0, 15.0, 11.0]),
        ([6.0, 15.0, 6.0], [10.0, 16.0, 10.0]),
    ];
    small(r, "dragon_egg", &egg, 1, "stone", None);
    // A soul torch: base's torch in its own picture and a soul fire's blue-green light, 10 at most
    // (Minecraft's); it came in as a warm torch of 14.
    r.block(Block::generated("soul_torch".to_string()))
        .sound_group("wood")
        .facing(crate::blocks::TORCH_FACINGS, Toward::Face)
        .default_facing(Dir::Up)
        // Its flame drawn as base's torch's, in soul fire's colours (12-06: it was a bare stick).
        .ambient_particles(&["core:smoke"])
        .states(|p, s| crate::blocks::torch_flame(p.facing(), crate::blocks::torch_state(p.facing(), s, "soul_torch")))
        .shader(&crate::blocks::SOUL_FLAME_SHADER)
        .item_texture("soul_torch")
        .not_solid()
        .light_rgb(6, 10, 10)
        .hardness(0.0)
        .tab(&crate::tabs::BUILDING);
    // A path is a pixel lower than the ground beside it.
    r.block(Block::generated("dirt_path".to_string()))
        .sound_group("gravel")
        .texture("dirt_path_side")
        .top("dirt_path_top")
        .bottom("dirt")
        .model_box([0.0, 0.0, 0.0], [16.0, 15.0, 16.0])
        .hardness(0.65)
        .mined_by("shovel", tool_tier::HAND)
        .tab(&crate::tabs::NATURAL);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every block of the set has its name in English and Russian and a texture (a placeholder
    /// until ours is painted): the import takes them by Minecraft's name (`mcimport::map::block`).
    #[test]
    fn named_and_textured() {
        let en = include_str!("../assets/lang/en_us.lang");
        let ru = include_str!("../assets/lang/ru_ru.lang");
        let tex = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/textures/block");
        let names = names();
        assert_eq!(names.len(), CUBES.len() + DYED.len() * DYES.len() - 3);
        for n in &names {
            let key = format!("block.base.{n} =");
            assert!(en.contains(&key), "{n}: no English name");
            assert!(ru.contains(&key), "{n}: no Russian name");
            assert!(tex.join(format!("{n}.png")).exists(), "{n}: no texture");
        }
        for n in trapdoor_names() {
            let key = format!("block.base.{n} =");
            assert!(en.contains(&key) && ru.contains(&key), "{n}: no name");
        }
        for n in coral_names() {
            let key = format!("block.base.{n} =");
            assert!(en.contains(&key) && ru.contains(&key), "{n}: no name");
        }
        for k in CORALS {
            for t in [format!("{k}_coral"), format!("{k}_coral_fan")] {
                assert!(tex.join(format!("{t}.png")).exists(), "no texture {t}");
            }
        }
        for t in ["rail", "rail_corner", "powered_rail", "powered_rail_on", "powered_rail_on_e"] {
            assert!(tex.join(format!("{t}.png")).exists(), "no texture {t}");
        }
        for n in ["rail", "powered_rail"] {
            assert!(en.contains(&format!("block.base.{n} =")) && ru.contains(&format!("block.base.{n} =")), "{n}: no name");
        }
        for k in crate::doors::MC_DOORS {
            assert!(en.contains(&format!("block.base.{k}_door =")) && ru.contains(&format!("block.base.{k}_door =")), "{k}_door: no name");
            assert!(tex.join(format!("door_{k}.png")).exists(), "no texture door_{k}");
        }
        for (kind, texture) in PLATES {
            let key = format!("block.base.{kind}_pressure_plate =");
            assert!(en.contains(&key) && ru.contains(&key), "{kind}_pressure_plate: no name");
            assert!(tex.join(format!("{texture}.png")).exists() || tex.join(texture).is_dir(), "no texture {texture}");
        }
        for n in FLOWERS {
            let key = format!("block.base.{n} =");
            assert!(en.contains(&key) && ru.contains(&key), "{n}: no name");
            assert!(tex.join(format!("{n}.png")).exists(), "no texture {n}");
        }
        for n in TALL_FLOWERS
            .iter()
            .map(|n| n.to_string())
            .chain(["calibrated_sculk_sensor".into()])
        {
            let key = format!("block.base.{n} =");
            assert!(en.contains(&key) && ru.contains(&key), "{n}: no name");
        }
        for n in TALL_FLOWERS {
            for t in [format!("{n}_bottom"), format!("{n}_top")] {
                assert!(tex.join(format!("{t}.png")).exists(), "no texture {t}");
            }
        }
        assert!(tex.join("calibrated_sculk_sensor.png").exists(), "no texture calibrated_sculk_sensor");
        for n in PLANTS {
            let key = format!("block.base.{n} =");
            assert!(en.contains(&key) && ru.contains(&key), "{n}: no name");
        }
        for t in PLANT_PICTURES {
            assert!(tex.join(format!("{t}.png")).exists(), "no texture {t}");
        }
        // Batch 7: signs in their planks, banners in their wool, the rest in another's picture.
        for n in sign_names()
            .into_iter()
            .chain(banner_names())
            .chain(DRAWN_AS.iter().map(|(n, _)| n.to_string()))
        {
            let key = format!("block.base.{n} =");
            assert!(en.contains(&key) && ru.contains(&key), "{n}: no name");
        }
        for t in SIGN_WOODS
            .iter()
            .map(|w| format!("planks_{w}"))
            .chain(DRAWN_AS.iter().map(|(_, t)| t.to_string()))
        {
            assert!(tex.join(format!("{t}.png")).exists(), "no texture {t}");
        }
        for n in bulb_names() {
            let key = format!("block.base.{n} =");
            assert!(en.contains(&key) && ru.contains(&key), "{n}: no name");
            for t in [n.clone(), format!("{n}_lit")] {
                assert!(tex.join(format!("{t}.png")).exists(), "no texture {t}");
            }
        }
        // The woods: names, and the textures `blocks.rs` draws them in.
        for n in wood_names() {
            let key = format!("block.base.{n} =");
            assert!(en.contains(&key), "{n}: no English name");
            assert!(ru.contains(&key), "{n}: no Russian name");
        }
        for w in WOODS {
            for t in [
                format!("log_{w}"),
                format!("log_{w}_top"),
                format!("log_{w}_stripped"),
                format!("log_{w}_stripped_top"),
                format!("planks_{w}"),
                format!("leaves_{w}"),
            ] {
                assert!(tex.join(format!("{t}.png")).exists(), "no texture {t}");
            }
        }
        for a in AZALEA_LEAVES {
            assert!(tex.join(format!("leaves_{a}.png")).exists(), "no texture leaves_{a}");
        }
        assert!(tex.join("cherry_leaves.png").exists(), "no texture cherry_leaves");
        // The comparison set's third batch.
        for n in COMPARISON_EXTRAS
            .iter()
            .map(|n| n.to_string())
            .chain([MC_CAMPFIRE.to_string(), MC_FIRE.to_string()])
            .chain(WOOD_BUTTONS.iter().map(|w| format!("{w}_button")))
        {
            let key = format!("block.base.{n} =");
            assert!(en.contains(&key) && ru.contains(&key), "{n}: no name");
        }
        for t in MC_CAMPFIRE_PICTURES.iter().chain(MC_FIRE_PICTURES.iter()) {
            assert!(tex.join(format!("{t}.png")).exists(), "no texture {t}");
        }
        let particles = tex.parent().unwrap().join("particle");
        for t in MC_SMOKE_PICTURES {
            assert!(particles.join(format!("{t}.png")).exists(), "no particle picture {t}");
        }
        for t in COMPARISON_PICTURES {
            assert!(tex.join(format!("{t}.png")).exists(), "no texture {t}");
        }
        // The comparison set's fourth batch.
        for n in COMPARISON_FOURTH {
            let key = format!("block.base.{n} =");
            assert!(en.contains(&key) && ru.contains(&key), "{n}: no name");
        }
        for t in COMPARISON_FOURTH_PICTURES {
            assert!(tex.join(format!("{t}.png")).exists(), "no texture {t}");
        }
        // ... and its fifth.
        for n in COMPARISON_FIFTH {
            let key = format!("block.base.{n} =");
            assert!(en.contains(&key) && ru.contains(&key), "{n}: no name");
        }
        for t in COMPARISON_FIFTH_PICTURES {
            assert!(tex.join(format!("{t}.png")).exists(), "no texture {t}");
        }
        // ... and its beds, each in eight pictures of its own.
        for n in COMPARISON_BEDS {
            let key = format!("block.base.{n} =");
            assert!(en.contains(&key) && ru.contains(&key), "{n}: no name");
            let colour = n.strip_suffix("_bed").unwrap();
            for t in COMPARISON_BED_PICTURES {
                assert!(tex.join(format!("{colour}_{t}.png")).exists(), "no texture {colour}_{t}");
            }
        }
        // The shaped blocks: panes draw in their glass, carpets in their wool, the path in its sides.
        for n in shaped_names() {
            let key = format!("block.base.{n} =");
            assert!(en.contains(&key), "{n}: no English name");
            assert!(ru.contains(&key), "{n}: no Russian name");
            let picture = if let Some(dye) = n.strip_suffix("_stained_glass_pane") {
                glass_texture(dye)
            } else if n == "glass_pane" {
                "glass".into()
            } else if n == "moss_carpet" {
                "moss_block_top".into()
            } else if let Some(dye) = n.strip_suffix("_carpet") {
                format!("{dye}_wool")
            } else if n == "dirt_path" {
                "dirt_path_top".into()
            } else {
                n.clone()
            };
            assert!(tex.join(format!("{picture}.png")).exists(), "{n}: no texture {picture}");
        }
    }
}
