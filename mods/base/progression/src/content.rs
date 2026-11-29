//! Every thing in the game, tagged (`notes/PROGRESSION.md`, rule 1: "every thing has a tier and a
//! path"): each named item and block of the mods (the universe is their `en_us.lang` names) matched
//! by one rule that gives its age, path, kind and how it's had; each crafting material of the tool
//! parts with its age. A new item with no rule fails the checks, so nothing joins the game
//! untagged.
//!
//! These tag what exists (11-07) as it is: an iron-made thing is the Iron Age's even where the
//! plan would have it earlier (the cooking pot's stew), so the sheet shows where today's recipes
//! and the ages disagree.

use vitals::curve::Path;

/// What kind of thing it is, for the sheet's counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Ground,
    Wood,
    Plant,
    Crop,
    Food,
    Material,
    Tool,
    Armour,
    Clothing,
    Station,
    Building,
    Light,
    Machine,
    Part,
    Beast,
    Sky,
    Technical,
}

impl Kind {
    pub const fn name(self) -> &'static str {
        match self {
            Kind::Ground => "ground",
            Kind::Wood => "wood",
            Kind::Plant => "plant",
            Kind::Crop => "crop",
            Kind::Food => "food",
            Kind::Material => "material",
            Kind::Tool => "tool",
            Kind::Armour => "armour",
            Kind::Clothing => "clothing",
            Kind::Station => "station",
            Kind::Building => "building",
            Kind::Light => "light",
            Kind::Machine => "machine",
            Kind::Part => "part",
            Kind::Beast => "beast",
            Kind::Sky => "sky",
            Kind::Technical => "technical",
        }
    }
}

/// What breaking or gathering needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Needs {
    Hand,
    /// A tool of a kind (`TOOLS`) that harvests at least this level (`abi::tool_tier`: wood 0,
    /// stone 100, iron 200, diamond 300).
    Tool(&'static str, u32),
}

/// How a thing is had.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Get {
    /// Gathered in the world with `Needs`, at this many effort minutes a piece (finding it
    /// included).
    World(Needs, f32),
    /// Dropped by creatures, effort minutes a piece (the hunt included): boss loot and found
    /// things, priced by hand.
    Drop(f32),
    /// Dropped by wild animals' and mobs' kills: what its cheapest kill makes it (`crate::loot`,
    /// its weight in `vitals::loot::KILL_DROPS`).
    Kill,
    /// Made: a recipe in `graph::RECIPES` must make it.
    Made,
    /// Not had as an item: a block that breaks into something else, a liquid, a growing stage, a
    /// world's own (a portal), or one with no way in yet.
    Not,
}

/// A tag rule: the ids it matches (`*` matches any run of letters), and what they are.
#[derive(Clone, Copy, Debug)]
pub struct Rule {
    pub pats: &'static [&'static str],
    pub tier: u8,
    pub path: Path,
    pub kind: Kind,
    pub get: Get,
    /// Why, where it isn't plain.
    pub note: &'static str,
}

use Get::{Drop, Kill, Made, Not, World};
use Kind::*;
use Needs::Hand;
use Path::{Beasts, Magic, Shared, Tech};

pub const AXE: Needs = Needs::Tool("axe", 0);
pub const PICK: Needs = Needs::Tool("pickaxe", 0);
pub const PICK_STONE: Needs = Needs::Tool("pickaxe", 100);
/// Iron ore's: a bronze pickaxe or better (`vitals::gear::IRON_ORE_HARVEST`).
/// A copper pickaxe: the Bronze vaults' sealed stone (`vitals::ruins::WARD_BRONZE`).
pub const PICK_COPPER: Needs = Needs::Tool("pickaxe", vitals::ruins::WARD_BRONZE);
pub const PICK_BRONZE: Needs = Needs::Tool("pickaxe", vitals::gear::IRON_ORE_HARVEST);
pub const PICK_IRON: Needs = Needs::Tool("pickaxe", 200);
pub const PICK_STEEL: Needs = Needs::Tool("pickaxe", 300);
pub const PICK_DIAMOND: Needs = Needs::Tool("pickaxe", 300);
pub const CUTTER: Needs = Needs::Tool("cutter", 0);

const fn r(pats: &'static [&'static str], tier: u8, path: Path, kind: Kind, get: Get) -> Rule {
    Rule { pats, tier, path, kind, get, note: "" }
}

const fn n(pats: &'static [&'static str], tier: u8, path: Path, kind: Kind, get: Get, note: &'static str) -> Rule {
    Rule { pats, tier, path, kind, get, note }
}

/// The rules, first match wins.
pub const RULES: &[Rule] = &[
    // Upstream Weft's content (11-22 sync): kept until Ronald's call
    // (`notes/crew/weft-sync-1122/mods.md`, "For Ronald"). First here so its bush stem and berry
    // leaves aren't taken for our growing stages and trees. Its plants and fungi are tagged like
    // ours but had `Not`: upstream's worldgen that grows them wasn't taken, so today they come
    // only from creative or commands.
    n(
        &[
            "base:short_grass",
            "base:tall_tallgrass",
            "base:bluegrass",
            "base:tulip_*",
            "base:inula",
            "base:verbascum",
            "base:lavender",
            "base:moss",
            "base:bush_stem",
            "base:raspberry_leaves",
            "base:snowberry_leaves",
            "base:porcini_mushroom",
            "base:chanterelle_mushroom",
            "base:toadstool_mushroom",
            "base:dryads_saddle_mushroom",
        ],
        0,
        Shared,
        Plant,
        Not,
        "upstream's grasses, flowers, moss, berry bushes and forest mushrooms: no worldgen of ours grows them yet",
    ),
    n(
        &["base:raspberry", "base:snowberry", "base:toadstool", "base:dryads_saddle", "base:cooked_dryads_saddle"],
        0,
        Shared,
        Food,
        Not,
        "upstream's berries and mushrooms (food rows in `vitals::food`): from its bushes and fungi, which don't grow yet; the dryad's saddle cooks over a fire",
    ),
    n(
        &["base:clay_ball"],
        0,
        Shared,
        Material,
        Not,
        "upstream's clay ball: our clay drops clay, so none comes in yet (4 make a clay block)",
    ),
    r(&["base:oak_wood", "base:birch_wood", "base:spruce_wood"], 0, Shared, Wood, Made),
    r(&["base:oak_log_hollow", "base:birch_log_hollow", "base:spruce_log_hollow"], 0, Shared, Wood, Made),
    r(&["base:oak_door"], 0, Shared, Building, Made),
    // Minecraft's, for imported worlds (`mc_set.rs`): no nether bricks to make it from.
    n(&["base:nether_brick_fence"], 0, Shared, Building, Not, "Minecraft's, for imported worlds; no nether bricks to make it from"),
    // fences.rs: keeping animals off a field (crop raids)
    r(&["base:*_fence", "base:*_fence_gate"], 0, Shared, Building, Made),
    r(&["base:scarecrow"], 0, Shared, Building, Made),
    n(
        &["base:shield"],
        2,
        Tech,
        Armour,
        Made,
        "upstream's shield: planks round an iron boss, so the Iron Age's (whole, not built from parts)",
    ),
    n(&["base:woodcutter"], 2, Tech, Station, Made, "upstream's woodcutter: an iron blade on planks; cuts beams and eighths"),
    n(&["base:music_player"], 2, Tech, Building, Made, "upstream's music player: planks round an iron works"),
    n(
        &["base:thruster", "base:helm", "base:assembler", "base:rotor", "base:linear_guide", "base:guide_rail", "base:assembly_tool"],
        3,
        Tech,
        Machine,
        Made,
        "upstream's ships and vehicles: redstone, pistons and iron, the Age of Steam's like our machines",
    ),
    n(
        &["base:wheel_small", "base:wheel", "base:wheel_large", "base:grab_tool"],
        3,
        Tech,
        Machine,
        Not,
        "upstream's wheels take dyed wool (`#wool/*`), which our game doesn't make; the grab tool has no recipe",
    ),
    n(
        &["base:potion_*", "base:glass_bottle"],
        2,
        Magic,
        Food,
        Not,
        "upstream's potions and their bottle: no brewing yet, only creative or commands",
    ),
    // ---- not items: what breaks into something else, liquids, stages, the world's own
    n(&["base:water", "base:lava"], 0, Shared, Technical, Not, "liquids, carried in buckets"),
    n(
        &["base:farmland", "base:grazed_grass", "base:*_top", "base:*_stem", "base:paddy_rice", "base:tombstone"],
        0,
        Shared,
        Technical,
        Not,
        "growing stages, tilled or grazed ground, the grave a death leaves",
    ),
    n(&["base:campfire"], 0, Shared, Technical, Not, "a laid campfire, lit"),
    n(
        &["base:loose_rock", "base:loose_flint", "base:loose_tektite", "base:fallen_branch", "base:loose_bone", "base:shed_antler"],
        0,
        Shared,
        Ground,
        Not,
        "picked up as a rock, flint, tektite, sticks, a bone or an antler (the deer lands', `vitals::first::ANTLER_LANDS`)",
    ),
    n(&["base:coal_ore", "base:banded_clay_coal_ore"], 0, Shared, Ground, Not, "breaks into coal"),
    n(
        &["base:loose_copper"],
        0,
        Tech,
        Ground,
        Not,
        "picked up as native copper, loose in the cold and dry lands (`vitals::first::COPPER_LANDS`)",
    ),
    n(
        &["base:copper_ore", "base:malachite_ore", "base:tin_ore"],
        1,
        Tech,
        Ground,
        Not,
        "breaks into raw copper, malachite or raw tin (a stone pickaxe): copper ore in cold land and deep, malachite in dry and beach land, tin on beaches and in mountains (`metals.rs`)",
    ),
    n(
        &["base:iron_ore", "base:granite_iron_ore", "base:red_sandstone_iron_ore"],
        2,
        Tech,
        Ground,
        Not,
        "breaks into raw iron (a bronze pickaxe: `vitals::gear::IRON_ORE_HARVEST`, Ronald 11-23)",
    ),
    n(
        &["base:meteorite", "base:gold_ore", "base:granite_gold_ore"],
        1,
        Tech,
        Ground,
        Not,
        "breaks into meteoric iron or raw gold (a stone pickaxe)",
    ),
    n(&["base:redstone_ore", "base:star_steel_ore"], 2, Tech, Ground, Not, "breaks into its ore (an iron pickaxe)"),
    n(&["base:diamond_ore"], 3, Tech, Ground, Not, "breaks into a diamond (a steel pickaxe: harvest 300)"),
    n(&["animals:amber_ore"], 0, Beasts, Ground, Not, "breaks into amber"),
    n(
        &["animals:gateway", "animals:termite_mound_upper"],
        0,
        Beasts,
        Technical,
        Not,
        "the Cretaceous gateway is built of amber blocks; a mound's top",
    ),
    n(&["portals:portal", "packages:unknown"], 0, Shared, Technical, Not, "a linked world's door; a missing package's stand-in"),
    n(&["base:copper_lamp"], 3, Tech, Machine, Made, "the golden lamp's twin in copper; a redstone machine (the Age of Steam's)"),
    // ---- the ground
    r(
        &[
            "base:dirt",
            "base:grass",
            "base:snowy_grass",
            "base:sand",
            "base:gravel",
            "base:clay",
            "base:podzol",
            "base:coarse_dirt",
            "base:moss_block",
            "base:snow",
            "base:snow_layer",
            "base:dried_mud",
            "base:leaf_litter",
            "base:deep_leaf_litter",
            "animals:red_sand",
            "base:impact_glass",
        ],
        0,
        Shared,
        Ground,
        World(Hand, 0.1),
    ),
    // Minecraft's coral blocks (`mc_set.rs` batch 8), before the rule for ours: none grows here yet.
    n(
        &["base:tube_coral_block", "base:bubble_coral_block", "base:fire_coral_block", "base:horn_coral_block", "base:dead_*_coral_block"],
        0,
        Shared,
        Ground,
        Not,
        "Minecraft's, for imported worlds",
    ),
    r(
        &[
            "base:cobblestone",
            "base:mossy_cobblestone",
            "base:granite",
            "base:slate",
            "base:limestone",
            "base:weathered_limestone",
            "base:sandstone",
            "base:red_sandstone",
            "base:ochre_sandstone",
            "base:cream_sandstone",
            "base:banded_clay",
            "base:suevite",
            "animals:red_sandstone",
            "base:ice",
            "base:lake_ice",
            "base:glacier_ice",
            "base:*coral_block",
            "base:coral_rubble",
        ],
        0,
        Shared,
        Ground,
        World(PICK, 0.15),
    ),
    n(&["base:obsidian"], 3, Shared, Ground, World(PICK_DIAMOND, 1.0), "a steel pickaxe or better (harvest 300)"),
    n(&["base:pallasite"], 1, Magic, Sky, World(PICK_STONE, 20.0), "a stony-iron meteorite's olivine, found where one fell"),
    n(&["base:eclipse_ash"], 0, Magic, Sky, World(Hand, 40.0), "falls in an eclipse"),
    // ---- wood
    // Minecraft's woods (`mc_set.rs`, Ronald 11-26: "Yes, own blocks"): no tree of them grows here yet;
    // their planks, shapes and fences are made from these logs like any wood's.
    n(
        &[
            "base:jungle_log",
            "base:stripped_jungle_log",
            "base:jungle_leaves",
            "base:dark_oak_log",
            "base:stripped_dark_oak_log",
            "base:dark_oak_leaves",
            "base:mangrove_log",
            "base:stripped_mangrove_log",
            "base:mangrove_leaves",
            "base:azalea_leaves",
            "base:flowering_azalea_leaves",
            "base:mc_cherry_leaves",
        ],
        0,
        Shared,
        Wood,
        Not,
        "Minecraft's woods: in imported worlds and the creative tabs, no tree grows them yet",
    ),
    r(&["base:*_log", "animals:*_log", "base:brazil_nut_buttress"], 0, Shared, Wood, World(AXE, 0.3)),
    r(&["base:*_branch"], 0, Shared, Wood, World(AXE, 0.2)),
    r(&["base:*_planks"], 0, Shared, Wood, Made),
    r(&["base:*_leaves", "animals:*_leaves", "base:*_sapling", "animals:*_sapling", "base:sapling"], 0, Shared, Wood, World(Hand, 0.1)),
    r(&["base:oak_bark"], 0, Shared, Material, Made),
    // ---- the first tools and fire (vitals::first)
    r(
        &[
            "base:rock",
            "base:flint",
            "base:tektite",
            "base:stick",
            "base:plant_fibre",
            "base:sharp_flake",
            "base:bone_splinter",
            "base:bone_needle",
        ],
        0,
        Shared,
        Material,
        Made,
    ),
    r(&["base:bow_drill", "base:hand_drill", "base:fire_bed", "base:campfire_laid"], 0, Shared, Station, Made),
    // the ley lines (ley.rs, `vitals::ley`): the magic path's first step, and the ancients' stone
    n(&["base:dowsing_rod"], 0, Magic, Tool, Made, "senses the ley lines: the Stone Age's magic route"),
    n(&["base:ley_stone"], 0, Magic, Building, World(PICK, 3.0), "the ancients' carved stone round the waystones, some 600 blocks apart"),
    n(&["base:waystone"], 0, Magic, Technical, Not, "a sleeping waystone on a great ley crossing: not carried off, woken later"),
    // ---- the ancients' ruins and their blueprints (vitals::ruins, ruins.rs): the knowledge gate.
    // A blueprint is found, priced at its ruin's finding and way in (`Kind::find_em`); the vaults'
    // shells take the age's pickaxe
    n(
        &["base:blueprint_crucible"],
        0,
        Shared,
        Part,
        Drop(vitals::ruins::KINDS[0].find_em),
        "a Stone ruin's blueprint (an open ring on a ley line, one within 300 blocks of spawn): teaches the crucible, the Stone Age key's knowledge",
    ),
    n(
        &["base:blueprint_ironwork"],
        1,
        Shared,
        Part,
        Drop(vitals::ruins::KINDS[1].find_em),
        "a Bronze vault's blueprint (sealed stone, a copper pickaxe): teaches smelting raw iron, the Bronze Age key's knowledge",
    ),
    n(
        &["base:blueprint_forge"],
        2,
        Shared,
        Part,
        Drop(vitals::ruins::KINDS[2].find_em),
        "a deep Iron vault's blueprint (warded stone, a bronze pickaxe): teaches the forge, the Iron Age key's knowledge",
    ),
    n(
        &["base:sealed_stone"],
        1,
        Shared,
        Building,
        World(PICK_COPPER, 0.5),
        "the Bronze vaults' shell: a copper pickaxe breaks it (vitals::ruins::WARD_BRONZE)",
    ),
    n(
        &["base:warded_stone"],
        2,
        Shared,
        Building,
        World(PICK_BRONZE, 0.5),
        "the Iron vaults' shell: a bronze pickaxe breaks it (vitals::ruins::WARD_IRON)",
    ),
    n(&["base:ruin_pedestal"], 0, Shared, Technical, Not, "a ruin's pedestal: gives each player its blueprint once, not carried off"),
    // glider.rs: leather on a frame of sticks (`vitals::glide::HIDE`).
    r(&["base:glider"], 0, Tech, Tool, Made),
    // ---- tools, weapons and armour: all built from parts (Ronald, 11-05)
    n(
        &["base:axe", "base:pickaxe", "base:shovel", "base:hoe", "base:knife", "base:spear", "base:sword", "base:bow"],
        0,
        Tech,
        Tool,
        Made,
        "built from parts: its parts' materials set its real age (`MATERIALS`)",
    ),
    n(
        &["base:helmet", "base:chestplate", "base:leggings", "base:boots"],
        0,
        Tech,
        Armour,
        Made,
        "built from a shell, fastening and lining: its shell sets its real age; a leather-look shell (leather, rawhide, bone)",
    ),
    // grapple.rs: wrought-iron flukes on a string cord (`vitals::grapple::IRON`).
    r(&["base:grappling_hook"], 2, Tech, Tool, Made),
    n(
        &["base:helmet_mail", "base:chestplate_mail", "base:leggings_mail", "base:boots_mail"],
        2,
        Tech,
        Armour,
        Made,
        "the same armour with an iron or steel shell, an item of its own only for its worn look (`parts::ARMOUR_LOOKS`)",
    ),
    n(
        &["base:helmet_scale", "base:chestplate_scale", "base:leggings_scale", "base:boots_scale"],
        1,
        Tech,
        Armour,
        Not,
        "a bronze or copper shell's worn look: no copper or bronze in the game yet (only `/gear`)",
    ),
    n(
        &["base:helmet_gem", "base:chestplate_gem", "base:leggings_gem", "base:boots_gem"],
        3,
        Tech,
        Armour,
        Made,
        "a diamond-scale shell's worn look",
    ),
    n(&["base:part_*"], 0, Tech, Part, Made, "a part's material sets its real age (`MATERIALS`)"),
    // Gems for gear sockets (`crafting::gems`), cut from their found stones, of their stone's age.
    n(&["base:gem_tektite", "base:gem_amber"], 0, Tech, Material, Made, "cut gems: a boost in a tool's, weapon's or armour's socket"),
    r(&["base:gem_peridot"], 2, Tech, Material, Made),
    r(&["base:gem_diamond"], 3, Tech, Material, Made),
    n(
        &["base:arrow"],
        0,
        Tech,
        Tool,
        Kill,
        "dropped by skeletons, or fletched from an arrowhead part, a stick and a feather (its head's material its age)",
    ),
    // ---- metals and gems
    r(&["base:coal", "base:coal_block"], 0, Shared, Material, Made),
    // Copper, tin and bronze (`metals.rs`): the Bronze Age's; steel the Iron Age's.
    r(&["base:raw_copper", "base:copper_ingot", "base:raw_tin", "base:tin_ingot", "base:bronze_ingot"], 1, Tech, Material, Made),
    // a shed antler (`vitals::first::ANTLER_LANDS`): the antler part material, and the flaker
    n(&["base:antler"], 0, Shared, Material, Made, "a shed antler off the ground: the antler material, and in the bag a pressure flaker"),
    // native copper, the copper tier's first step (vitals::first::COPPER_LANDS): a Stone Age find,
    // picked up by hand (the Old Copper Complex hammered it before any smelting); what's hammered
    // from it is copper, the Bronze Age's (its parts by `MATERIALS`)
    n(&["base:native_copper"], 0, Tech, Material, Made, "a find on the ground, hammered cold with a rock into copper heads"),
    // copper's smelt and casting (`vitals::smelt`): malachite, bellows, moulds
    r(&["base:malachite"], 1, Tech, Material, Made),
    r(&["base:unfired_mould_*"], 1, Tech, Material, Made),
    r(&["base:bellows", "base:mould_*"], 1, Tech, Station, Made),
    r(&["base:crucible"], 1, Tech, Station, Made),
    r(&["base:steel_ingot"], 2, Tech, Material, Made),
    r(&["base:forge"], 2, Tech, Station, Made),
    n(&["base:meteoric_iron"], 1, Tech, Material, Made, "hammered cold, iron-grade before a player can smelt (Research round 17)"),
    r(
        &["base:raw_iron", "base:iron_ingot", "base:iron_block", "base:bucket", "base:water_bucket", "base:lava_bucket"],
        2,
        Tech,
        Material,
        Made,
    ),
    n(
        &["base:raw_gold", "base:gold_ingot", "base:gold_block"],
        1,
        Tech,
        Material,
        Made,
        "cast and soft: the Bronze Age's (Ronald, 11-07: \"move them to fit\")",
    ),
    r(&["base:star_steel_lump", "base:star_steel_ingot"], 2, Tech, Material, Made),
    r(&["base:starheart", "base:peridot"], 2, Magic, Sky, Made),
    n(&["base:star_lantern"], 2, Magic, Light, Made, "a starheart in iron"),
    n(&["base:unlearning_stone"], 2, Magic, Material, Made, "a peridot ground with tektites: gives back perk web nodes (vitals::perks)"),
    n(
        &["base:maunduk", "base:aruduk", "base:remaru", "base:emakaun"],
        2,
        Magic,
        Material,
        Drop(60.0),
        "stones for the web's sockets (vitals::sockets), found, never made: in pallasite today; bosses, ley nodes, ruins and rare animals add theirs (an earlier tier then)",
    ),
    r(&["base:diamond", "base:diamond_block"], 3, Tech, Material, Made),
    // ---- smelting's things (the furnace: the Stone Age's last build, the Bronze Age's first station)
    n(&["base:furnace"], 0, Tech, Station, Made, "the Stone Age key's infrastructure: what it makes is the Bronze Age's"),
    r(
        &[
            "base:glass",
            "base:red_stained_glass",
            "base:green_stained_glass",
            "base:blue_stained_glass",
            "base:bricks",
            "base:stone",
            "base:stone_bricks",
        ],
        1,
        Tech,
        Building,
        Made,
    ),
    r(&["base:glowstone", "base:red_lamp", "base:green_lamp", "base:blue_lamp"], 1, Tech, Light, Made),
    // The RTX showcase blocks (`showcase.rs`): of their materials' ages.
    r(
        &[
            "base:frosted_glass",
            "base:smoked_glass",
            "base:leaded_glass",
            "base:polished_limestone",
            "base:limestone_tiles",
            "base:checker_tiles",
            "base:*_glazed_tiles",
            "base:copper_block",
            "base:bronze_plate",
        ],
        1,
        Tech,
        Building,
        Made,
    ),
    r(&["base:slate_tiles"], 0, Tech, Building, Made),
    r(&["base:steel_plate"], 2, Tech, Building, Made),
    r(&["base:polished_obsidian"], 3, Tech, Building, Made),
    r(&["base:bronze_lantern"], 1, Tech, Light, Made),
    n(
        &["base:verdigris_copper"],
        1,
        Tech,
        Building,
        Not,
        "a copper block weathered in the open air (`vitals::weathering`); breaks into the copper block",
    ),
    // ---- machines (redstone: the Age of Steam's first machines)
    n(
        &[
            "base:redstone",
            "base:redstone_block",
            "base:redstone_torch",
            "base:repeater",
            "base:comparator",
            "base:lever",
            "base:stone_button",
            "base:redstone_lamp",
            "base:piston",
            "base:sticky_piston",
            "base:slime_block",
            "base:observer",
            "base:dispenser",
            "base:floater",
            "base:anchor",
            "base:golden_lamp",
        ],
        3,
        Tech,
        Machine,
        Made,
        "redstone ore needs an iron pickaxe; machines are the Age of Steam's",
    ),
    // ---- building and stations of the Stone Age
    r(
        &["base:crafting_table", "base:chest", "base:ladder", "base:bed", "base:bookshelf", "base:hay_bale", "base:wool"],
        0,
        Shared,
        Building,
        Made,
    ),
    r(&["base:torch"], 0, Shared, Light, Made),
    r(&["base:tanning_frame", "base:tanning_pit", "base:charcoal_clamp", "base:drying_rack", "base:compost_bin"], 0, Shared, Station, Made),
    n(&["base:cooking_pot", "base:stew"], 0, Shared, Station, Made, "a clay pot (Ronald, 11-07: \"move them to fit\")"),
    n(&["base:salt", "base:salted_meat"], 2, Shared, Food, Made, "salt is boiled from a water bucket (iron)"),
    // ---- materials of hunting, farming and sewing
    r(
        &["base:hide", "base:fur", "base:bone", "base:feather", "base:gunpowder", "base:spider_eye", "base:rotten_flesh"],
        0,
        Shared,
        Material,
        Kill,
    ),
    r(&["base:egg", "base:dung"], 0, Shared, Material, Drop(2.0)),
    r(
        &[
            "base:string",
            "base:cloth",
            "base:leather",
            "base:sole_leather",
            "base:paper",
            "base:book",
            "base:sugar",
            "base:bowl",
            "base:compost",
            "base:bandage",
        ],
        0,
        Shared,
        Material,
        Made,
    ),
    r(&["base:fur_*", "base:hide_*", "base:wool_*", "base:linen_*", "base:rain_cape"], 0, Shared, Clothing, Made),
    // ---- food
    r(&["base:beef", "base:porkchop", "base:chicken", "base:mutton"], 0, Shared, Food, Drop(3.0)),
    r(&["animals:venison", "animals:hare", "animals:trout", "animals:pacu"], 0, Shared, Food, Kill),
    r(
        &[
            "base:cooked_*",
            "animals:cooked_*",
            "base:baked_potato",
            "base:roasted_corn",
            "base:roasted_cacao",
            "base:bread",
            "base:apple_pie",
            "base:dried_*",
            "base:smoked_meat",
            "base:cacao_beans",
            "base:pumpkin_seeds",
            "base:melon_seeds",
            "base:pumpkin_slice",
            "base:melon_slice",
        ],
        0,
        Shared,
        Food,
        Made,
    ),
    // ---- crops (sown, grown, picked; seeds from grass)
    r(
        &[
            "base:wheat",
            "base:wheat_seeds",
            "base:barley",
            "base:barley_seeds",
            "base:rye",
            "base:rye_seeds",
            "base:maize",
            "base:maize_seeds",
            "base:corn",
            "base:rice",
            "base:rice_seeds",
            "base:beans",
            "base:bean_seeds",
            "base:sorghum",
            "base:sorghum_seeds",
            "base:millet",
            "base:millet_seeds",
            "base:carrot",
            "base:carrots",
            "base:potato",
            "base:potatoes",
            "base:beetroot",
            "base:beetroots",
            "base:cassava",
            "base:pumpkin",
            "base:melon",
            "base:sugar_cane",
            "base:cactus",
            "base:tepary_beans",
            "base:chia",
            "base:chia_seeds",
            "base:wild_rice",
        ],
        0,
        Shared,
        Crop,
        World(Hand, 0.2),
    ),
    // ---- wild fruit, nuts and fungi
    r(
        &[
            "base:apple",
            "base:cherry",
            "base:berries",
            "base:lingonberries",
            "base:cloudberries",
            "base:crowberries",
            "base:raspberries",
            "base:huckleberries",
            "base:beach_plums",
            "base:prickly_pear_fruit",
            "base:rose_hip",
            "base:hazelnut",
            "base:pine_nut",
            "base:sunflower_seeds",
            "base:acorn",
            "base:sequoia_cone",
            "base:mesquite_pod",
            "base:brazil_nut",
            "base:cacao_pod",
            "base:bananas",
            "base:andiroba_seed",
            "base:matamata_fruit",
            "base:ipe_seed",
            "base:acuri_nut",
            "base:moriche_fruit",
            "base:cattail_root",
            "base:kelp",
            "base:mushroom_brown",
            "base:mushroom_red",
            "animals:araucaria_cone",
            "animals:cycad_seed",
            "animals:ginkgo_seed",
        ],
        0,
        Shared,
        Food,
        World(Hand, 0.2),
    ),
    // ---- the animals mod: taming, riding, eggs, the gateway
    r(&["animals:*_egg"], 0, Beasts, Beast, Drop(4.0)),
    r(&["animals:carcass"], 0, Beasts, Beast, Kill),
    n(
        &["animals:claw", "animals:scute"],
        0,
        Beasts,
        Material,
        Kill,
        "a large animal's stagger breaks (animals_core::parts): a fight with a Utahraptor or an ankylosaur",
    ),
    r(
        &[
            "animals:club",
            "animals:sedative",
            "animals:tranquilizer_dart",
            "animals:nest",
            "animals:utahraptor_saddle",
            "animals:amber",
            "animals:amber_block",
        ],
        0,
        Beasts,
        Beast,
        Made,
    ),
    // ---- the biome bosses (animals_core::bosses, drenkaun.rs): the altar and its offering made,
    // the boss's parts from the fight (a fight about 5 minutes, the offering's gathering and the
    // altar's, over the kills its bad-luck help needs)
    n(&["animals:drenkaun_altar"], 0, Shared, Station, Made, "a biome boss's altar: the player picks when to fight (round 6)"),
    n(&["animals:forest_offering"], 0, Shared, Material, Made, "the old forest's offering: calls Drenkaun, tames its calf"),
    n(
        &["animals:warden_heartseed"],
        0,
        Shared,
        Part,
        Drop(45.0),
        "Drenkaun's loot, certain by the third kill: the Stone Age key's boss part",
    ),
    n(&["animals:warden_antler", "animals:warden_bark"], 0, Shared, Material, Drop(15.0), "Drenkaun's part breaks and loot"),
    // Borkon (borkon.rs): the Bronze Age's boss, its altar of granite, stone bricks and gold, its
    // offering with the dwarves' gold; a Bronze fight about 4 minutes
    n(&["animals:borkon_altar"], 1, Shared, Station, Made, "the Height-Keeper's altar: stone bricks and gold (the Bronze Age's)"),
    n(&["animals:mountain_offering"], 1, Shared, Material, Made, "the heights' offering, with a gold ingot: calls Borkon, tames its kid"),
    n(&["animals:summit_stone"], 1, Shared, Part, Drop(60.0), "Borkon's loot, certain by the third kill: the Bronze Age key's boss part"),
    n(&["animals:borkon_horn", "animals:height_fleece"], 1, Shared, Material, Drop(20.0), "Borkon's part breaks and loot"),
    // Their Iron forms (11-23): called by the first offering bound with iron and the boss's own
    // part; an Iron fight about 4 minutes, so the key part priced over Borkon's
    n(
        &["animals:heartwood_offering", "animals:peak_offering"],
        2,
        Shared,
        Material,
        Made,
        "an Iron form's offering: the boss's first offering, an iron ingot and its own bark or fleece",
    ),
    n(
        &["animals:warden_heartwood", "animals:summit_lodestone"],
        2,
        Shared,
        Part,
        Drop(80.0),
        "an Iron form's loot, certain by the third kill: the Iron Age key's boss part (either boss's, `#iron_boss_part`)",
    ),
    n(&["animals:kibble"], 0, Beasts, Beast, Made, "an egg, food, grain and fibre (no iron bucket; Ronald, 11-07: \"move them to fit\")"),
    n(&["animals:wyvern_saddle"], 2, Beasts, Beast, Made, "a dragon-sized saddle has an iron frame"),
    r(&["animals:spyglass"], 2, Shared, Tool, Made),
    r(&["animals:rotten_log", "animals:termite_mound"], 0, Beasts, Ground, World(AXE, 0.3)),
    // ---- wild plants: picked by hand, grass cut for fibre with a flake
    r(
        &[
            "base:dead_bush",
            "base:fern",
            "base:tall_grass",
            "base:tall_grass_double",
            "base:dune_grass",
            "base:sedge",
            "base:cottongrass",
            "base:reindeer_lichen",
            "base:clover",
            "base:honey_fungus",
            "base:chanterelle",
            "base:porcini",
            "base:bracket_fungus",
            "base:foxfire",
            "base:glow_mycena",
            "base:goblins_gold",
            "base:*_bush",
            "base:dwarf_birch",
            "base:prickly_pear",
            "base:wild_sunflower",
            "base:water_hyacinth",
            "base:cattail",
            "base:reed",
            "base:lily_pad",
            "base:seagrass",
            "base:kelp",
            "base:staghorn_coral",
            "base:elkhorn_coral",
            "base:sea_fan",
            "base:finger_coral",
            "base:sea_rod",
            "base:turtle_grass",
            "base:tepary_beans",
            "base:bromeliad",
            "base:banana",
            "base:philodendron",
            "base:heliconia",
            "base:liana",
            "base:sword_fern",
            "base:lupine",
            "base:dandelion",
            "base:rose",
            "base:purple_coneflower",
            "base:black_eyed_susan",
            "base:butterfly_milkweed",
            "base:leadplant",
            "base:blazing_star",
            "base:wood_anemone",
            "base:lesser_celandine",
            "base:lungwort",
            "base:sweet_woodruff",
            "base:foxglove",
            "base:lily_of_the_valley",
            "base:wood_cranesbill",
            "base:may_lily",
            "base:bellflower",
            "base:fireweed",
            "base:twinflower",
            "base:bunchberry",
            "base:prickly_rose",
            "base:labrador_tea",
            "base:arctic_poppy",
            "base:lousewort",
            "base:saxifrage",
            "base:arctic_coltsfoot",
            "base:pygmy_buttercup",
            "base:brittlebush",
            "base:globemallow",
            "base:gold_poppy",
            "base:desert_marigold",
            "base:ocotillo",
            "base:sensitive_plant",
            "base:senna",
            "base:pencil_flower",
            "base:morning_glory",
            "base:water_primrose",
            "base:alligator_flag",
            "base:alpenrose",
            "base:gentian",
            "base:edelweiss",
            "base:globeflower",
            "base:alpine_aster",
            "base:sea_daffodil",
            "base:sea_holly",
            "base:horned_poppy",
            "base:sea_rocket",
            "base:hottentot_fig",
            "base:dung_pat",
            "animals:cycad",
            "animals:fern",
            "animals:flowering_shrub",
            "animals:horsetail",
            "animals:water_lily",
        ],
        0,
        Shared,
        Plant,
        World(Hand, 0.1),
    ),
    // Minecraft's building set (`mc_set.rs`): blocks of imported Minecraft worlds, no recipe or
    // worldgen yet (RTX parity, 11-26; `notes/crew/plans/rtx-parity-blocks.md`).
    n(
        &[
            "base:tuff",
            "base:polished_tuff",
            "base:chiseled_tuff",
            "base:tuff_bricks",
            "base:chiseled_tuff_bricks",
            "base:deepslate",
            "base:polished_deepslate",
            "base:chiseled_deepslate",
            "base:deepslate_bricks",
            "base:cracked_deepslate_bricks",
            "base:deepslate_tiles",
            "base:cracked_deepslate_tiles",
            "base:reinforced_deepslate",
            "base:chiseled_stone_bricks",
            "base:mud_bricks",
            "base:end_stone",
            "base:bone_block",
            "base:polished_basalt",
            "base:blackstone",
            "base:polished_blackstone",
            "base:polished_blackstone_bricks",
            "base:gilded_blackstone",
            "base:smooth_quartz",
            "base:quartz_bricks",
            "base:chiseled_quartz_block",
            "base:prismarine",
            "base:prismarine_bricks",
            "base:dark_prismarine",
            "base:sea_lantern",
            "base:sculk",
            "base:amethyst_block",
            "base:budding_amethyst",
            "base:lapis_ore",
            "base:deepslate_lapis_ore",
            "base:emerald_ore",
            "base:deepslate_emerald_ore",
            "base:lapis_block",
            "base:emerald_block",
            "base:raw_copper_block",
            "base:raw_gold_block",
            "base:netherite_block",
            "base:cut_copper",
            "base:chiseled_copper",
            "base:copper_grate",
            "base:exposed_copper",
            "base:exposed_cut_copper",
            "base:exposed_chiseled_copper",
            "base:exposed_copper_grate",
            "base:weathered_copper",
            "base:weathered_cut_copper",
            "base:weathered_chiseled_copper",
            "base:weathered_copper_grate",
            "base:oxidized_copper",
            "base:oxidized_cut_copper",
            "base:oxidized_chiseled_copper",
            "base:oxidized_copper_grate",
            "base:shroomlight",
            "base:ochre_froglight",
            "base:verdant_froglight",
            "base:pearlescent_froglight",
            "base:bamboo_block",
            "base:soul_sand",
            "base:sponge",
            "base:wet_sponge",
            "base:white_wool",
            "base:orange_wool",
            "base:magenta_wool",
            "base:light_blue_wool",
            "base:yellow_wool",
            "base:lime_wool",
            "base:pink_wool",
            "base:gray_wool",
            "base:light_gray_wool",
            "base:cyan_wool",
            "base:purple_wool",
            "base:blue_wool",
            "base:brown_wool",
            "base:green_wool",
            "base:red_wool",
            "base:black_wool",
            "base:white_concrete",
            "base:orange_concrete",
            "base:magenta_concrete",
            "base:light_blue_concrete",
            "base:yellow_concrete",
            "base:lime_concrete",
            "base:pink_concrete",
            "base:gray_concrete",
            "base:light_gray_concrete",
            "base:cyan_concrete",
            "base:purple_concrete",
            "base:blue_concrete",
            "base:brown_concrete",
            "base:green_concrete",
            "base:red_concrete",
            "base:black_concrete",
            "base:white_concrete_powder",
            "base:orange_concrete_powder",
            "base:magenta_concrete_powder",
            "base:light_blue_concrete_powder",
            "base:yellow_concrete_powder",
            "base:lime_concrete_powder",
            "base:pink_concrete_powder",
            "base:gray_concrete_powder",
            "base:light_gray_concrete_powder",
            "base:cyan_concrete_powder",
            "base:purple_concrete_powder",
            "base:blue_concrete_powder",
            "base:brown_concrete_powder",
            "base:green_concrete_powder",
            "base:red_concrete_powder",
            "base:black_concrete_powder",
            "base:white_terracotta",
            "base:orange_terracotta",
            "base:magenta_terracotta",
            "base:light_blue_terracotta",
            "base:yellow_terracotta",
            "base:lime_terracotta",
            "base:pink_terracotta",
            "base:gray_terracotta",
            "base:light_gray_terracotta",
            "base:cyan_terracotta",
            "base:purple_terracotta",
            "base:blue_terracotta",
            "base:brown_terracotta",
            "base:green_terracotta",
            "base:red_terracotta",
            "base:black_terracotta",
            "base:white_glazed_terracotta",
            "base:orange_glazed_terracotta",
            "base:magenta_glazed_terracotta",
            "base:light_blue_glazed_terracotta",
            "base:yellow_glazed_terracotta",
            "base:lime_glazed_terracotta",
            "base:pink_glazed_terracotta",
            "base:gray_glazed_terracotta",
            "base:light_gray_glazed_terracotta",
            "base:cyan_glazed_terracotta",
            "base:purple_glazed_terracotta",
            "base:blue_glazed_terracotta",
            "base:brown_glazed_terracotta",
            "base:green_glazed_terracotta",
            "base:red_glazed_terracotta",
            "base:black_glazed_terracotta",
            "base:white_stained_glass",
            "base:orange_stained_glass",
            "base:magenta_stained_glass",
            "base:light_blue_stained_glass",
            "base:yellow_stained_glass",
            "base:lime_stained_glass",
            "base:pink_stained_glass",
            "base:gray_stained_glass",
            "base:light_gray_stained_glass",
            "base:cyan_stained_glass",
            "base:purple_stained_glass",
            "base:brown_stained_glass",
            "base:black_stained_glass",
            "base:mossy_stone_bricks",
            "base:cracked_stone_bricks",
            "base:smooth_stone",
            "base:cobbled_deepslate",
            "base:smooth_sandstone",
            "base:quartz_block",
            "base:fallen_leaves",
            "base:copper_bulb",
            "base:exposed_copper_bulb",
            "base:weathered_copper_bulb",
            "base:oxidized_copper_bulb",
            "base:sculk_catalyst",
            "base:barrel",
            "base:spawner",
            "base:vault",
            "base:trial_spawner",
            "base:sculk_sensor",
            "base:sculk_shrieker",
            "base:decorated_pot",
            "base:flower_pot",
            "base:oak_trapdoor",
            "base:spruce_trapdoor",
            "base:birch_trapdoor",
            "base:jungle_trapdoor",
            "base:acacia_trapdoor",
            "base:dark_oak_trapdoor",
            "base:mangrove_trapdoor",
            "base:copper_trapdoor",
            "base:exposed_copper_trapdoor",
            "base:weathered_copper_trapdoor",
            "base:oxidized_copper_trapdoor",
            "base:rail",
            "base:tube_coral",
            "base:tube_coral_fan",
            "base:tube_coral_wall_fan",
            "base:brain_coral",
            "base:brain_coral_fan",
            "base:brain_coral_wall_fan",
            "base:bubble_coral",
            "base:bubble_coral_fan",
            "base:bubble_coral_wall_fan",
            "base:fire_coral",
            "base:fire_coral_fan",
            "base:fire_coral_wall_fan",
            "base:horn_coral",
            "base:horn_coral_fan",
            "base:horn_coral_wall_fan",
            "base:sea_pickle",
            "base:big_dripleaf",
            "base:big_dripleaf_stem",
            "base:small_dripleaf",
            "base:cocoa",
            "base:note_block",
            "base:mangrove_roots",
            "base:cartography_table",
            "base:smithing_table",
            "base:nether_bricks",
            "base:*_sign",
            "base:*_banner",
            "base:hopper",
            "base:hanging_roots",
            "base:skeleton_skull",
            "base:skeleton_wall_skull",
            "base:cauldron",
            "base:water_cauldron",
            "base:composter",
            "base:*_door",
            "base:chiseled_sandstone",
            "base:beehive",
            "base:bamboo",
            "base:cave_vines",
            "base:cave_vines_plant",
            "base:azalea",
            "base:flowering_azalea",
            "base:pink_petals",
            "base:spore_blossom",
            "base:soul_fire",
            "base:command_block",
            "base:repeating_command_block",
            "base:chain_command_block",
            "base:target",
            "base:bee_nest",
            "base:lodestone",
            "base:*_pressure_plate",
            "base:sunflower",
            "base:lilac",
            "base:rose_bush",
            "base:peony",
            "base:poppy",
            "base:allium",
            "base:azure_bluet",
            "base:blue_orchid",
            "base:cornflower",
            "base:oxeye_daisy",
            "base:red_tulip",
            "base:orange_tulip",
            "base:pink_tulip",
            "base:white_tulip",
            "base:calibrated_sculk_sensor",
            "base:red_mushroom_block",
            "base:brown_mushroom_block",
            "base:mushroom_stem",
            "base:glass_pane",
            "base:iron_bars",
            "base:vine",
            "base:glow_lichen",
            "base:sculk_vein",
            "base:cobweb",
            "base:moss_carpet",
            "base:pointed_dripstone",
            "base:lantern",
            "base:soul_lantern",
            "base:chain",
            "base:end_rod",
            "base:candle",
            "base:amethyst_cluster",
            "base:large_amethyst_bud",
            "base:medium_amethyst_bud",
            "base:small_amethyst_bud",
            "base:dirt_path",
            // The comparison set (`mc_set::COMPARISON_SET`), may be removed later.
            "base:brewing_stand",
            "base:dragon_egg",
            "base:soul_torch",
            "base:andesite",
            "base:diorite",
            "base:polished_diorite",
            "base:calcite",
            "base:smooth_basalt",
            "base:dripstone_block",
            "base:rooted_dirt",
            "base:mud",
            "base:packed_ice",
            "base:blue_ice",
            "base:mycelium",
            "base:muddy_mangrove_roots",
            "base:powder_snow",
            "base:mc_campfire",
            "base:mc_fire",
            "base:terracotta",
            "base:polished_andesite",
            "base:polished_granite",
            "base:netherrack",
            "base:magma_block",
            "base:crying_obsidian",
            "base:raw_iron_block",
            "base:packed_mud",
            "base:deepslate_coal_ore",
            "base:deepslate_iron_ore",
            "base:deepslate_copper_ore",
            "base:deepslate_gold_ore",
            "base:deepslate_diamond_ore",
            "base:deepslate_redstone_ore",
            "base:cut_sandstone",
            "base:large_fern",
            "base:tall_seagrass",
            "base:kelp_plant",
            "base:bell",
            "base:tripwire",
            "base:tripwire_hook",
            "base:torchflower",
            "base:mangrove_propagule",
            "base:bamboo_fence",
            "base:lightning_rod",
            "base:turtle_egg",
            "base:bamboo_trapdoor",
            "base:iron_trapdoor",
            "base:sweet_berry_bush",
            "base:oak_button",
            "base:spruce_button",
            "base:birch_button",
            "base:jungle_button",
            "base:acacia_button",
            "base:dark_oak_button",
            "base:mangrove_button",
            "base:cherry_button",
            "base:white_stained_glass_pane",
            "base:orange_stained_glass_pane",
            "base:magenta_stained_glass_pane",
            "base:light_blue_stained_glass_pane",
            "base:yellow_stained_glass_pane",
            "base:lime_stained_glass_pane",
            "base:pink_stained_glass_pane",
            "base:gray_stained_glass_pane",
            "base:light_gray_stained_glass_pane",
            "base:cyan_stained_glass_pane",
            "base:purple_stained_glass_pane",
            "base:blue_stained_glass_pane",
            "base:brown_stained_glass_pane",
            "base:green_stained_glass_pane",
            "base:red_stained_glass_pane",
            "base:black_stained_glass_pane",
            "base:white_carpet",
            "base:orange_carpet",
            "base:magenta_carpet",
            "base:light_blue_carpet",
            "base:yellow_carpet",
            "base:lime_carpet",
            "base:pink_carpet",
            "base:gray_carpet",
            "base:light_gray_carpet",
            "base:cyan_carpet",
            "base:purple_carpet",
            "base:blue_carpet",
            "base:brown_carpet",
            "base:green_carpet",
            "base:red_carpet",
            "base:black_carpet",
            "base:white_candle",
            "base:orange_candle",
            "base:magenta_candle",
            "base:light_blue_candle",
            "base:yellow_candle",
            "base:lime_candle",
            "base:pink_candle",
            "base:gray_candle",
            "base:light_gray_candle",
            "base:cyan_candle",
            "base:purple_candle",
            "base:blue_candle",
            "base:brown_candle",
            "base:green_candle",
            "base:red_candle",
            "base:black_candle",
        ],
        0,
        Shared,
        Building,
        Not,
        "Minecraft's building set: in imported worlds and the creative tabs, no way in yet",
    ),
];

/// Whether `id` matches `pat`, where `*` matches any run (also an empty one).
pub fn matches(pat: &str, id: &str) -> bool {
    let parts: Vec<&str> = pat.split('*').collect();
    if parts.len() == 1 {
        return pat == id;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !id.starts_with(first) || !id[first.len()..].ends_with(last) || id.len() < first.len() + last.len() {
        return false;
    }
    let mut rest = &id[first.len()..id.len() - last.len()];
    for mid in &parts[1..parts.len() - 1] {
        match rest.find(mid) {
            Some(i) => rest = &rest[i + mid.len()..],
            None => return false,
        }
    }
    true
}

/// The rule that tags `id`.
pub fn rule(id: &str) -> Option<&'static Rule> {
    RULES.iter().find(|r| r.pats.iter().any(|p| matches(p, id)))
}

// ------------------------------------------------------------------ the universe

/// The mods' language files: every item and block with a name is in one.
const LANG: [(&str, &str); 4] = [
    ("base", include_str!("../../assets/lang/en_us.lang")),
    ("animals", include_str!("../../../animals/assets/lang/en_us.lang")),
    ("portals", include_str!("../../../portals/assets/lang/en_us.lang")),
    ("packages", include_str!("../../../packages/assets/lang/en_us.lang")),
];

/// Every named item and block, `mod:name`, sorted.
pub fn universe() -> Vec<String> {
    let mut ids = Vec::new();
    for (ns, text) in LANG {
        for line in text.lines() {
            let Some((key, _)) = line.split_once('=') else { continue };
            let key = key.trim();
            for kind in ["item.", "block."] {
                if let Some(rest) = key
                    .strip_prefix(kind)
                    .and_then(|k| k.strip_prefix(ns))
                    .and_then(|k| k.strip_prefix('.'))
                    && !rest.is_empty()
                    && rest
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                {
                    ids.push(format!("{ns}:{rest}"));
                }
            }
        }
    }
    ids.sort();
    ids.dedup();
    ids
}

/// An id's tier and path, if tagged.
pub fn tier(id: &str) -> Option<u8> {
    rule(id).map(|r| r.tier)
}

// ------------------------------------------------------------------ tool parts' materials

/// A crafting material's path and the item a part of it is made from (`parts.rs`'s `SOURCES`;
/// `""` where there is none in the game yet). Its age is `vitals::gear::MATERIALS`'.
#[derive(Clone, Copy, Debug)]
pub struct MaterialTag {
    pub id: &'static str,
    pub path: Path,
    pub from: &'static str,
}

impl MaterialTag {
    /// Its tier, from `vitals::gear` (none: no age there).
    pub fn tier(&self) -> Option<u8> {
        vitals::gear::material(self.id).map(|m| m.tier)
    }
}

const fn mt(id: &'static str, from: &'static str) -> MaterialTag {
    MaterialTag { id, path: Tech, from }
}

/// Every row of `crafting::MATERIALS` (a check fails on one without a tag).
pub const MATERIALS: &[MaterialTag] = &[
    mt("flint", "base:flint"),
    mt("chert", ""),
    mt("tektite", "base:tektite"),
    mt("obsidian", ""),
    mt("bone", "base:bone"),
    mt("antler", "base:antler"),
    mt("stone", "base:cobblestone"),
    mt("diamond", "base:diamond"),
    mt("copper", "base:copper_ingot"),
    mt("bronze", "base:bronze_ingot"),
    mt("wrought_iron", "base:iron_ingot"),
    mt("meteoric_iron", "base:meteoric_iron"),
    mt("steel", "base:steel_ingot"),
    mt("star_steel", "base:star_steel_ingot"),
    mt("gold", "base:gold_ingot"),
    mt("oak", "base:oak_planks"),
    mt("mesquite", "base:mesquite_planks"),
    mt("birch", "base:birch_planks"),
    mt("yew", ""),
    mt("elm", ""),
    mt("osage_orange", ""),
    mt("spruce", "base:spruce_planks"),
    mt("branch", "base:stick"),
    mt("plant_cordage", "base:string"),
    mt("sinew", ""),
    mt("rawhide", ""),
    mt("birch_tar", ""),
    mt("leather", "base:sole_leather"),
    mt("linen", "base:cloth"),
    mt("wool", "base:wool"),
    mt("fur", "base:fur"),
];

pub fn material(id: &str) -> Option<&'static MaterialTag> {
    MATERIALS.iter().find(|m| m.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns() {
        assert!(matches("base:*_log", "base:oak_log"));
        assert!(!matches("base:*_log", "base:oak_logs"));
        assert!(matches("base:*coral_block", "base:brain_coral_block"));
        assert!(matches("base:part_*", "base:part_haft"));
        assert!(matches("a*b*c", "aXbYc"));
        assert!(!matches("a*b*c", "ac"));
        assert!(universe().iter().any(|i| i == "base:stick"));
    }
}
