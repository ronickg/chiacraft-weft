//! Minecraft block states and biomes to ours. Each gives candidates in order: the engine takes
//! the first that exists in the loaded content, so a block we have under the Minecraft name
//! (`base:cherry_leaves`) wins and the rest are the nearest matches we surely have. The texture
//! test mode (`references/mc-pack`) paints base's terrain blocks with Minecraft's own textures,
//! so terrain goes to those blocks: grass, dirt, stone, sand, gravel, clay, the logs and leaves.

/// A state split into its name (without `minecraft:`) and properties.
pub struct State<'a> {
    pub name: &'a str,
    pub props: Vec<(&'a str, &'a str)>,
}

impl<'a> State<'a> {
    pub fn parse(s: &'a str) -> State<'a> {
        let s = s.strip_prefix("minecraft:").unwrap_or(s);
        let (name, props) = match s.split_once('[') {
            Some((n, p)) => (n, p.trim_end_matches(']')),
            None => (s, ""),
        };
        let props = props
            .split(',')
            .filter_map(|kv| kv.split_once('='))
            .collect();
        State { name, props }
    }

    pub fn prop(&self, k: &str) -> Option<&'a str> {
        self.props.iter().find(|(n, _)| *n == k).map(|(_, v)| *v)
    }

    /// Its name with the properties that are `true`, sorted (`vine__north_up`), for a data package
    /// that defines each such state of a Minecraft block as its own block (a vine's or a lichen's
    /// faces); `waterlogged` doesn't count (the water is the block around it). `None` when none is.
    pub fn true_props_name(&self) -> Option<String> {
        let mut on: Vec<&str> = self
            .props
            .iter()
            .filter(|(k, v)| *v == "true" && *k != "waterlogged")
            .map(|(k, _)| *k)
            .collect();
        if on.is_empty() {
            return None;
        }
        on.sort_unstable();
        Some(format!("{}__{}", self.name, on.join("_")))
    }
}

const AIR: &str = "core:air";

/// Wood kinds: Minecraft's, then ours in order of likeness.
fn wood(kind: &str) -> &'static [&'static str] {
    match kind {
        "oak" => &["oak"],
        "spruce" => &["spruce"],
        "birch" => &["birch"],
        "acacia" => &["acacia"],
        "cherry" => &["cherry", "dogwood", "oak"],
        "dark_oak" => &["dark_oak", "oak"],
        "pale_oak" => &["pale_oak", "birch"],
        "jungle" => &["jungle", "cacao", "oak"],
        "mangrove" => &["mangrove", "matamata", "oak"],
        // 26.3's poplars (the dappled forest): pale trunks like birch's, autumn-coloured leaves.
        "poplar" | "orange_poplar" | "red_poplar" | "yellow_poplar" => &["poplar", "birch"],
        "azalea" | "flowering_azalea" => &["oak"],
        _ => &["oak"],
    }
}

fn axis(s: &State) -> String {
    format!("[axis={}]", s.prop("axis").unwrap_or("y"))
}

fn names(list: &[String]) -> Vec<String> {
    list.to_vec()
}

/// Test only (`--import-mc-full-shapes 1`): the full block a stair, slab, wall or fence is made of
/// (`stone_brick_stairs` -> `stone_bricks`, `oak_fence` -> `oak_planks`), for importing builds
/// whose outlines are made of shapes we don't have. Slabs come out a block thick. `None` for
/// anything else (fence gates included).
pub fn full_shape(mc: &str) -> Option<String> {
    let n = State::parse(mc).name;
    let m = ["_stairs", "_slab", "_wall", "_fence"]
        .iter()
        .find_map(|sfx| n.strip_suffix(sfx))?;
    let m = m.strip_prefix("waxed_").unwrap_or(m);
    let woods = ["oak", "spruce", "birch", "jungle", "acacia", "dark_oak", "pale_oak", "mangrove", "cherry", "bamboo", "crimson", "warped"];
    Some(if woods.contains(&m) {
        format!("{m}_planks")
    } else if m.ends_with("_brick") || m.ends_with("_tile") || m == "brick" {
        format!("{m}s")
    } else if m == "nether_brick" {
        "nether_bricks".into()
    } else if m == "quartz" || m == "purpur" {
        format!("{m}_block")
    } else if m == "petrified_oak" {
        "oak_planks".into()
    } else {
        m.to_string()
    })
}

/// The side across from a horizontal one, by name.
/// `block` in Minecraft's `rotation` (standing) or `facing` (on a wall), then plain: a near block
/// of another name doesn't get the state copied by the import.
fn turned(s: &State, block: &str) -> (Vec<String>, bool) {
    let state = match (s.prop("rotation"), s.prop("facing")) {
        (Some(r), _) => format!("[rotation={r}]"),
        (None, Some(f)) => format!("[facing={f}]"),
        _ => String::new(),
    };
    (vec![format!("{block}{state}"), block.to_string(), AIR.to_string()], false)
}

fn opposite(d: &str) -> &'static str {
    match d {
        "north" => "south",
        "south" => "north",
        "east" => "west",
        _ => "east",
    }
}

/// Woods whose buttons base has (`mc_set::WOOD_BUTTONS`, the comparison set).
const WOOD_BUTTONS: [&str; 8] = ["oak", "spruce", "birch", "jungle", "acacia", "dark_oak", "mangrove", "cherry"];

/// Whether Minecraft added this block after 1.21.1 (1.21.2 to 1.21.10: the pale garden, resin,
/// leaf litter and the dry grasses, the copper age's blocks), so that 1.21.1, which loads an
/// unknown block as air, shows nothing there. For comparisons against vanilla 1.21.1 (`--mc-121`).
pub fn after_1_21_1(mc: &str) -> bool {
    let n = State::parse(mc).name;
    let n = n.rsplit(':').next().unwrap_or(n);
    let n = n.strip_prefix("waxed_").unwrap_or(n);
    let n = n.strip_prefix("potted_").unwrap_or(n);
    const NEW: &[&str] = &[
        "creaking_heart",
        "open_eyeblossom",
        "closed_eyeblossom",
        "leaf_litter",
        "wildflowers",
        "bush",
        "firefly_bush",
        "cactus_flower",
        "short_dry_grass",
        "tall_dry_grass",
        "test_block",
        "test_instance_block",
        "dried_ghast",
        "copper_chest",
        "copper_golem_statue",
        "copper_torch",
        "copper_wall_torch",
        "copper_lantern",
        "copper_bars",
        "copper_chain",
    ];
    NEW.contains(&n)
        || n.starts_with("pale_")
        || n.starts_with("stripped_pale_")
        || n.contains("resin")
        || n.ends_with("_shelf")
        || n.ends_with("copper_chest")
        || n.ends_with("copper_golem_statue")
        || n.ends_with("copper_lantern")
        || n.ends_with("copper_bars")
        || n.ends_with("copper_chain")
        || (n.ends_with("lightning_rod") && n != "lightning_rod")
}

/// Candidates for a Minecraft block state (`minecraft:oak_log[axis=y]`), best first. The last is
/// always one we have (stone for solid unknowns, air for small ones), and `exact` says whether
/// the first is meant as the same block rather than a stand-in.
pub fn block(mc: &str) -> (Vec<String>, bool) {
    let s = State::parse(mc);
    // Wax is Minecraft's only: a waxed copper block is the copper block of its age.
    let n = s.name.strip_prefix("waxed_").unwrap_or(s.name);
    let one = |b: &str| (vec![b.to_string()], true);
    let near = |v: &[&str]| (v.iter().map(|b| b.to_string()).collect::<Vec<_>>(), true);
    // Our block of Minecraft's own name first (base's Minecraft set, `mc_set.rs`), then the near one.
    let own_or = |v: &[&str]| {
        (
            std::iter::once(format!("base:{n}"))
                .chain(v.iter().map(|b| b.to_string()))
                .collect::<Vec<_>>(),
            true,
        )
    };
    // Logs, wood, leaves, planks of every kind.
    for (suffix, of) in [("_log", "log"), ("_wood", "log"), ("_leaves", "leaves"), ("_planks", "planks")] {
        if let Some(kind) = n.strip_suffix(suffix) {
            let (stripped, kind) = match kind.strip_prefix("stripped_") {
                Some(k) => ("stripped_", k),
                None => ("", kind),
            };
            if kind.ends_with("crimson") || kind.ends_with("warped") {
                break;
            }
            // Minecraft's wood (bark on every face) as base's log in its `bark` axis: the wood's own
            // `axis` as a log's put its end grain on the beam's ends (imported beams showed rings).
            let props = if suffix == "_wood" {
                "[axis=bark]".to_string()
            } else if of == "log" {
                axis(&s)
            } else {
                String::new()
            };
            let mut v: Vec<String> = Vec::new();
            // Our block of the very same name first (`base:yellow_poplar_leaves`), if we have it.
            // Dark oak's bark: we have no dark oak, so its logs come in as andiroba's, a tropical log
            // this world never has, which the comparison packs (references/mc-pack) paint with
            // Minecraft's own dark oak bark; else spruce's, the nearest of ours.
            let near: &[&str] = if kind == "dark_oak" && of == "log" {
                &["dark_oak", "andiroba", "spruce", "oak"]
            } else if kind == "dark_oak" && of == "planks" {
                &["dark_oak", "spruce", "oak"]
            } else {
                wood(kind)
            };
            let kinds = std::iter::once(kind).chain(near.iter().copied().filter(|k| *k != kind));
            for k in kinds {
                // Leaves as placed: ours decay farther than 4 or so from a log, Minecraft's only
                // past 6, so a poplar's crown fell off and left a bare trunk.
                if of == "leaves" {
                    // Minecraft's cherry is pink all year; ours only in its spring bloom. The comparison
                    // set's untinted, always-pink one first (`mc_set::MC_CHERRY_LEAVES`).
                    if k == "cherry" {
                        v.push("base:mc_cherry_leaves[placed=true]".into());
                        v.push("base:cherry_leaves[bloom=1,placed=true]".into());
                        v.push("base:cherry_leaves[bloom=1]".into());
                    }
                    v.push(format!("base:{k}_leaves[placed=true]"));
                }
                v.push(format!("base:{stripped}{k}_{of}{props}"));
                v.push(format!("base:{stripped}{k}_{of}"));
            }
            if !stripped.is_empty() {
                v.push(format!("base:oak_log{props}"));
            }
            v.push(format!("base:oak_{of}"));
            return (names(&v), true);
        }
    }
    match n {
        "air" | "cave_air" | "void_air" | "structure_void" | "light" | "barrier" => one(AIR),
        "water" | "bubble_column" => {
            let l = s.prop("level").unwrap_or("0");
            (vec![format!("base:water[level={l}]"), "base:water".into()], true)
        }
        "lava" => {
            let l = s.prop("level").unwrap_or("0");
            (vec![format!("base:lava[level={l}]"), "base:lava".into()], true)
        }
        "grass_block" => {
            if s.prop("snowy") == Some("true") {
                near(&["base:snowy_grass", "base:grass"])
            } else {
                one("base:grass")
            }
        }
        "dirt" => one("base:dirt"),
        "packed_mud" => own_or(&["base:dirt"]),
        // Base's own (the comparison set, 11-27), else dirt.
        "rooted_dirt" | "mud" => own_or(&["base:dirt"]),
        "coarse_dirt" => near(&["base:coarse_dirt", "base:dirt"]),
        "podzol" => near(&["base:podzol", "base:dirt"]),
        // Base's own (the comparison set, 11-28), else podzol.
        "mycelium" => own_or(&["base:podzol", "base:dirt"]),
        "dirt_path" => near(&["base:dirt_path", "base:coarse_dirt", "base:dirt"]),
        "farmland" => near(&["base:farmland", "base:dirt"]),
        "moss_block" => near(&["base:moss_block", "base:grass"]),
        "stone" | "infested_stone" => one("base:stone"),
        // Infested blocks look as their block.
        "infested_cobblestone" => near(&["base:cobblestone", "base:stone"]),
        "infested_stone_bricks" => near(&["base:stone_bricks", "base:stone"]),
        "infested_mossy_stone_bricks" => near(&["base:mossy_stone_bricks", "base:stone_bricks", "base:stone"]),
        "infested_cracked_stone_bricks" => near(&["base:cracked_stone_bricks", "base:stone_bricks", "base:stone"]),
        "infested_chiseled_stone_bricks" => near(&["base:chiseled_stone_bricks", "base:stone_bricks", "base:stone"]),
        "smooth_stone" => own_or(&["base:stone"]),
        "infested_deepslate" => near(&["base:deepslate", "base:stone"]),
        "deepslate" | "tuff" | "andesite" | "diorite" | "calcite" | "smooth_basalt" | "dripstone_block" | "polished_andesite"
        | "polished_diorite" => own_or(&["base:stone"]),
        "bedrock" => one("base:stone"),
        "granite" => near(&["base:granite", "base:stone"]),
        "polished_granite" => own_or(&["base:granite", "base:stone"]),
        "cobblestone" => near(&["base:cobblestone", "base:stone"]),
        "cobbled_deepslate" => own_or(&["base:cobblestone", "base:stone"]),
        "mossy_cobblestone" => near(&["base:mossy_cobblestone", "base:cobblestone"]),
        "stone_bricks" => near(&["base:stone_bricks", "base:stone"]),
        "mossy_stone_bricks" | "cracked_stone_bricks" | "deepslate_bricks" => own_or(&["base:stone_bricks", "base:stone"]),
        "bricks" => near(&["base:bricks", "base:stone_bricks"]),
        "sand" | "suspicious_sand" => one("base:sand"),
        "red_sand" => near(&["animals:red_sand", "base:sand"]),
        "smooth_sandstone" => own_or(&["base:sandstone", "base:sand"]),
        "sandstone" => near(&["base:sandstone", "base:sand"]),
        "cut_sandstone" => own_or(&["base:sandstone", "base:sand"]),
        "chiseled_sandstone" => own_or(&["base:sandstone", "base:sand"]),
        "red_sandstone" | "smooth_red_sandstone" | "cut_red_sandstone" => {
            near(&["base:red_sandstone", "animals:red_sandstone", "base:sandstone"])
        }
        "gravel" | "suspicious_gravel" => one("base:gravel"),
        "clay" => one("base:clay"),
        "terracotta"
        | "white_terracotta"
        | "orange_terracotta"
        | "yellow_terracotta"
        | "red_terracotta"
        | "brown_terracotta"
        | "light_gray_terracotta" => own_or(&["base:banded_clay", "base:clay"]),
        "snow_block" => one("base:snow"),
        "powder_snow" => own_or(&["base:snow"]),
        // A lit campfire as Minecraft draws it (the comparison set's `mc_campfire`: its model and
        // pictures, the RTX demo's braziers), then ours; an unlit one is ours.
        "campfire" if s.prop("lit") != Some("false") => near(&["base:mc_campfire", "base:campfire"]),
        "snow" => {
            let l = s.prop("layers").unwrap_or("1");
            (vec![format!("base:snow_layer[layers={l}]"), "base:snow_layer".into(), AIR.into()], true)
        }
        "ice" | "frosted_ice" => one("base:ice"),
        // Base's own (the comparison set, 11-27), else our glacier ice.
        "packed_ice" | "blue_ice" => own_or(&["base:glacier_ice", "base:ice"]),
        "obsidian" => one("base:obsidian"),
        "crying_obsidian" => own_or(&["base:obsidian"]),
        // Ruined portals' red: netherrack and magma as red sandstone.
        "netherrack" | "magma_block" => own_or(&["base:red_sandstone", "animals:red_sandstone", "base:stone"]),
        "coal_ore" => one("base:coal_ore"),
        "iron_ore" => one("base:iron_ore"),
        "copper_ore" => near(&["base:copper_ore", "base:iron_ore"]),
        "gold_ore" => one("base:gold_ore"),
        "diamond_ore" => one("base:diamond_ore"),
        "redstone_ore" => near(&["base:redstone_ore", "base:stone"]),
        // Base's own deepslate ores (the comparison set, 11-28), else the plain ore.
        "deepslate_coal_ore" => own_or(&["base:coal_ore"]),
        "deepslate_iron_ore" => own_or(&["base:iron_ore"]),
        "deepslate_copper_ore" => own_or(&["base:copper_ore", "base:iron_ore"]),
        "deepslate_gold_ore" => own_or(&["base:gold_ore"]),
        "deepslate_diamond_ore" => own_or(&["base:diamond_ore"]),
        "deepslate_redstone_ore" => own_or(&["base:redstone_ore", "base:stone"]),
        "lapis_ore" | "deepslate_lapis_ore" | "emerald_ore" | "deepslate_emerald_ore" => {
            (vec![format!("base:{n}"), "base:stone".into()], true)
        }
        "iron_block" => near(&["base:iron_block", "base:stone"]),
        "raw_iron_block" => own_or(&["base:iron_block", "base:stone"]),
        "glass" => one("base:glass"),
        "hay_block" => near(&["base:hay_bale", "base:dirt"]),
        "pumpkin" | "carved_pumpkin" => one("base:pumpkin"),
        "melon" => one("base:melon"),
        "cactus" => one("base:cactus"),
        "sugar_cane" => one("base:sugar_cane"),
        // Base's of Minecraft's name first (`mc_set.rs` batch 8), then the nearest of ours.
        "bamboo" => own_or(&["base:sugar_cane"]),
        "brain_coral_block" | "bubble_coral_block" => own_or(&["base:brain_coral_block", "base:sand"]),
        "tube_coral_block" | "horn_coral_block" => own_or(&["base:staghorn_coral_block", "base:sand"]),
        "fire_coral_block" => own_or(&["base:porites_coral_block", "base:sand"]),
        n if n.starts_with("dead_") && n.ends_with("_coral_block") => own_or(&["base:coral_rubble", "base:sand"]),
        // Plants.
        "short_grass" | "grass" => one("base:tall_grass"),
        "tall_grass" | "large_fern" => {
            let half = s.prop("half").unwrap_or("lower");
            let mut v =
                vec![format!("base:tall_grass_double[half={half}]"), if half == "lower" { "base:tall_grass".into() } else { AIR.into() }];
            // Base's own large fern (the comparison set, 11-28) first.
            if n == "large_fern" {
                v.insert(0, format!("base:large_fern[half={half}]"));
            }
            (v, true)
        }
        "fern" => near(&["base:fern", "base:sword_fern", "base:tall_grass"]),
        "dead_bush" | "short_dry_grass" | "tall_dry_grass" => near(&["base:dead_bush", AIR]),
        "dandelion" => one("base:dandelion"),
        // Minecraft's small flowers (`mc_set.rs` FLOWERS), else a near flower of ours.
        "poppy" | "red_tulip" => own_or(&["base:rose", "base:dandelion"]),
        "cornflower" | "blue_orchid" => own_or(&["base:lupine", "base:rose"]),
        "lily_of_the_valley" => near(&["base:lily_of_the_valley", "base:wood_anemone", "base:dandelion"]),
        "oxeye_daisy" | "azure_bluet" | "white_tulip" => own_or(&["base:lily_of_the_valley", "base:wood_anemone", "base:dandelion"]),
        "allium" | "pink_tulip" | "orange_tulip" => own_or(&["base:foxglove", "base:rose"]),
        // Minecraft's tall flowers (`mc_set.rs` batch 10), both halves; else a near flower of ours
        // below and nothing above.
        "sunflower" | "lilac" | "rose_bush" | "peony" => {
            let half = s.prop("half").unwrap_or("lower");
            let near = if n == "rose_bush" {
                "base:rose"
            } else if n == "sunflower" {
                "base:dandelion"
            } else {
                "base:foxglove"
            };
            (vec![format!("base:{n}[half={half}]"), if half == "lower" { near.into() } else { AIR.into() }], true)
        }
        // 26.3's wildflowers: flat little clusters on the forest floor. Our dandelion stands up and
        // showed as a meadow of them, so none (the pixel diff against vanilla is closer without).
        "wildflowers" => (vec![AIR.into()], false),
        "pink_petals" => own_or(&["base:clover", AIR]),
        // A thin layer on the floor (base's own leaf litter is a whole block of soil).
        "leaf_litter" => (vec!["base:fallen_leaves".into(), AIR.into()], true),
        "azalea" | "flowering_azalea" => own_or(&["base:hazel_bush", "base:tall_grass"]),
        "bush" | "firefly_bush" => near(&["base:hazel_bush", "base:tall_grass"]),
        // Base's own (the comparison set, 11-28), else a hazel bush.
        "sweet_berry_bush" => own_or(&["base:hazel_bush", "base:tall_grass"]),
        "lily_pad" => one("base:lily_pad"),
        "seagrass" => near(&["base:seagrass", "base:water"]),
        // Base's own tall seagrass and kelp stem (the comparison set, 11-28) first.
        "tall_seagrass" => {
            let half = s.prop("half").unwrap_or("lower");
            (vec![format!("base:tall_seagrass[half={half}]"), "base:seagrass".into(), "base:water".into()], true)
        }
        "kelp" => near(&["base:kelp", "base:water"]),
        "kelp_plant" => own_or(&["base:kelp", "base:water"]),
        "brown_mushroom" => near(&["base:mushroom_brown", AIR]),
        "red_mushroom" => near(&["base:mushroom_red", AIR]),
        // Torches on the face they are on (Minecraft's wall torch `facing` away from its wall, as
        // base's); soul torches as ours (Bliss parity, 11-26: they were air).
        "torch" => near(&["base:torch[facing=up]", "base:torch", AIR]),
        // Soul torches as base's soul torch (the comparison set, 11-27), else as base's torch.
        "soul_torch" => near(&["base:soul_torch[facing=up]", "base:soul_torch", "base:torch[facing=up]", "base:torch", AIR]),
        "wall_torch" | "soul_wall_torch" => {
            let f = s.prop("facing").unwrap_or("north");
            let mut v = vec![format!("base:torch[facing={f}]"), "base:torch".into(), AIR.into()];
            if n == "soul_wall_torch" {
                v.insert(0, format!("base:soul_torch[facing={f}]"));
            }
            (v, true)
        }
        // Base's redstone torch, `attach` the block it stands on or hangs from, `power` its `lit`.
        "redstone_torch" | "redstone_wall_torch" => {
            let attach = match s.prop("facing") {
                Some(f) => opposite(f),
                None => "down",
            };
            let power = if s.prop("lit") == Some("false") { "off" } else { "on" };
            (vec![format!("base:redstone_torch[attach={attach},power={power}]"), "base:redstone_torch".into(), AIR.into()], true)
        }
        // Base's repeater and comparator, laid flat and out of the side Minecraft's `facing` is
        // away from (its `facing` is the input side, toward the player who placed it).
        "repeater" | "comparator" => {
            let front = opposite(s.prop("facing").unwrap_or("north"));
            let on = s.prop("powered") == Some("true");
            let state = if n == "repeater" {
                let delay = s.prop("delay").unwrap_or("1");
                format!("attach=down,delay={delay},front={front},power={}", if on { "on" } else { "off" })
            } else {
                let mode = s.prop("mode").unwrap_or("compare");
                format!("attach=down,front={front},mode={mode},power={}", if on { 15 } else { 0 })
            };
            (vec![format!("base:{n}[{state}]"), format!("base:{n}"), AIR.into()], true)
        }
        // NVIDIA's RTX showcase lighthouse lamp (a mod's block): base's lantern, light 15, where the
        // `mc` package has no `copper_beacon` (it was stone; Bliss parity 11-26).
        "rtx-remix-renderer:copper_beacon" => near(&["base:lantern", "base:glowstone", AIR]),
        // Light blocks keep their light: the sea lantern was air (its name holds `lantern`, a small
        // thing) and the redstone lamp stone (NVIDIA's showcase, w12).
        "sea_lantern" => own_or(&["base:glowstone", "base:stone"]),
        "redstone_lamp" => {
            let lit = if s.prop("lit") == Some("true") { "on" } else { "off" };
            (vec![format!("base:redstone_lamp[power={lit}]"), "base:redstone_lamp".into()], true)
        }
        // Fire as Minecraft draws it (the comparison set's `mc_fire`: the RTX demo's fire pit in the
        // nave's path, 11-28), else air.
        "fire" => near(&["base:mc_fire", AIR]),
        "soul_fire" => own_or(&[AIR]),
        // Vines and cave vines: our liana (a hanging climber, crossed planes) in the vine's own cell
        // rather than flat on the wall; air left the showcase's ruins bare (about 280,000 vines,
        // the cathedral and the nave against NVIDIA's Remix, 11-25).
        // Minecraft's vine: base's flat one on the faces it names (`mc_set.rs`), else the liana.
        "vine" => {
            let faces: Vec<String> = ["east", "north", "south", "up", "west"]
                .iter()
                .map(|k| format!("{k}={}", s.prop(k).unwrap_or("false")))
                .collect();
            (vec![format!("base:vine[{}]", faces.join(",")), "base:liana".into(), AIR.into()], true)
        }
        // Base's bed is one block over both cells, on the foot, its head the way it faces from: the
        // Minecraft-set bed of its colour (the comparison set, 11-29), else base's own.
        n if n.ends_with("_bed") => match s.prop("part") {
            Some("head") => (vec![AIR.into()], true),
            _ => {
                let back = match s.prop("facing").unwrap_or("north") {
                    "north" => "south",
                    "south" => "north",
                    "east" => "west",
                    _ => "east",
                };
                (vec![format!("base:{n}[facing={back}]"), format!("base:bed[facing={back}]"), "base:bed".into(), AIR.into()], true)
            }
        },
        // A potted plant as the pot alone (base's flower pot, `mc_set.rs`); muddy mangrove roots
        // as dirt (Minecraft's mud is dirt here too).
        n if n.starts_with("potted_") => near(&["base:flower_pot", AIR]),
        "muddy_mangrove_roots" => own_or(&["base:dirt"]),
        // Base's redstone dust lies where Minecraft's wire does (it joins its neighbours itself),
        // on the floor: its props are the sides it lies on, none of which Minecraft's state names,
        // and a wire on no side is drawn as a whole red cube.
        "redstone_wire" => near(&["base:redstone[down=true]", AIR]),
        // Tripwire and its hook as base's Minecraft-set blocks of their names (the comparison set's
        // fifth batch, 11-29: 39 and 40 in the RTX demo world, air before), else left out.
        "tripwire" | "tripwire_hook" => own_or(&[AIR]),
        // Minecraft's door is two blocks, base's one block two tall: the upper half is left
        // empty, the lower is base's oak door, which faces the other way (toward the side its
        // leaf sits on), open and hinged as Minecraft's.
        n if n.ends_with("_door") => match s.prop("half") {
            Some("upper") => (vec![AIR.into()], true),
            _ => {
                let facing = opposite(s.prop("facing").unwrap_or("north"));
                let (hinge, open) = (s.prop("hinge").unwrap_or("left"), s.prop("open").unwrap_or("false"));
                let state = format!("[facing={facing},hinge={hinge},open={open}]");
                // Base's door of its own kind (`doors::MC_DOORS`), else the oak door.
                let kind = n.strip_suffix("_door").unwrap_or(n);
                let ours = [
                    "oak",
                    "spruce",
                    "birch",
                    "jungle",
                    "acacia",
                    "dark_oak",
                    "mangrove",
                    "cherry",
                    "copper",
                    "exposed_copper",
                    "weathered_copper",
                    "oxidized_copper",
                ]
                .contains(&kind);
                let mut v = vec![format!("base:oak_door{state}"), "base:oak_door".into(), AIR.into()];
                if ours && kind != "oak" {
                    v.insert(0, format!("base:{n}{state}"));
                }
                (v, ours)
            }
        },
        // Every button as base's stone button, on the face it is on: Minecraft's `facing` is
        // the way a wall button looks out (its wall behind), a floor or ceiling one's turn.
        n if n.ends_with("_button") => {
            let facing = s.prop("facing").unwrap_or("north");
            let (attach, front) = match s.prop("face") {
                Some("floor") => ("down", facing),
                Some("ceiling") => ("up", facing),
                _ => (opposite(facing), "up"),
            };
            let power = if s.prop("powered") == Some("true") { "on" } else { "off" };
            // A wood's own button where base has its planks (the comparison set, 11-28; other woods'
            // as oak's), else the stone one.
            let wood = n
                .strip_suffix("_button")
                .filter(|w| *w != "stone" && *w != "polished_blackstone");
            let own = wood.map(|w| if WOOD_BUTTONS.contains(&w) { w } else { "oak" });
            let mut v = Vec::new();
            if let Some(w) = own {
                v.push(format!("base:{w}_button[attach={attach},front={front},power={power}]"));
            }
            v.extend([format!("base:stone_button[attach={attach},front={front},power={power}]"), "base:stone_button".into(), AIR.into()]);
            (v, n == "stone_button" || own == wood)
        }
        // Signs of a wood base has no planks for (`mc_set.rs` SIGN_WOODS) are oak's; heads and skulls of
        // every kind are a skeleton's; a cauldron of lava or powder snow is an empty one. Each keeps its
        // `rotation` or `facing`. A block of Minecraft's own name (`oak_sign`) is taken by the fallback.
        n if n.ends_with("_sign")
            && !["oak_", "spruce_", "birch_", "jungle_", "acacia_", "dark_oak_", "mangrove_", "cherry_"]
                .iter()
                .any(|w| n.starts_with(w)) =>
        {
            let kind = ["_wall_hanging_sign", "_hanging_sign", "_wall_sign", "_sign"]
                .into_iter()
                .find(|k| n.ends_with(k))
                .unwrap_or("_sign");
            turned(&s, &format!("base:oak{kind}"))
        }
        n if (n.ends_with("_skull") || n.ends_with("_head"))
            && n != "piston_head"
            && n != "skeleton_skull"
            && n != "skeleton_wall_skull" =>
        {
            let wall = n.ends_with("_wall_skull") || n.ends_with("_wall_head");
            turned(&s, if wall { "base:skeleton_wall_skull" } else { "base:skeleton_skull" })
        }
        "lava_cauldron" | "powder_snow_cauldron" => near(&["base:cauldron", AIR]),
        // Base's powered rail (`mc_set.rs`), red and lit while powered, as Bliss draws it.
        "powered_rail" => {
            let shape = s.prop("shape").unwrap_or("north_south");
            let power = if s.prop("powered") == Some("true") { "on" } else { "off" };
            (
                vec![format!("base:powered_rail[shape={shape},power={power}]"), "base:powered_rail".into(), "base:rail".into(), AIR.into()],
                true,
            )
        }
        // Base's rail (`mc_set.rs`) in Minecraft's shape; detector and activator rails are plain
        // ones for now.
        "rail" | "detector_rail" | "activator_rail" => {
            let shape = s.prop("shape").unwrap_or("north_south");
            (vec![format!("base:rail[shape={shape}]"), "base:rail".into(), AIR.into()], n == "rail")
        }
        // Cave vines keep their glowing berries (`berries`, copied by the import).
        "cave_vines" | "cave_vines_plant" => own_or(&["base:liana", AIR]),
        "weeping_vines" | "weeping_vines_plant" | "twisting_vines" | "twisting_vines_plant" => {
            (vec!["base:liana".into(), AIR.into()], false)
        }
        _ => {
            // Waterlogged small things stand in water; other small things are left out; any other
            // unknown full block is the stone it most likely sits in.
            let small = [
                "slab",
                "stairs",
                "wall",
                "fence",
                "door",
                "button",
                "pressure_plate",
                "carpet",
                "sign",
                "banner",
                "torch",
                "rail",
                "pane",
                "bars",
                "sapling",
                "vine",
                "coral",
                "fan",
                "candle",
                "lantern",
                "chain",
                "head",
                "skull",
                "pot",
                "bed",
                "lichen",
                "roots",
                "dripleaf",
                "spore",
                "propagule",
                "pickle",
                "tulip",
                "orchid",
                "flower",
                "petals",
                "berries",
                "plant",
                "grass",
                "bush",
                "mushroom",
                "dripstone",
                "amethyst_bud",
                "cluster",
                "web",
                "ladder",
                "lever",
                "hopper",
                "chest",
                "eyeblossom",
                "moss_carpet",
                "hanging",
                "egg",
                "frogspawn",
                "lily",
                "scaffolding",
                "rod",
                "string",
                "cake",
                "shrub",
                "spike",
                "cocoa",
                "wheat",
                "potatoes",
                "carrots",
                "bell",
                "cauldron",
                "stand",
                "nest",
            ];
            // Our block of Minecraft's own name first, where base has one (the blocks added for
            // imported worlds, RTX parity 11-26, `notes/crew/plans/rtx-parity-blocks.md`): exact.
            // With the sides its state names (a pane's arms, a vine's faces) where ours has them too.
            let sides: Vec<String> = ["down", "east", "north", "south", "up", "west"]
                .iter()
                .filter_map(|k| {
                    s.prop(k)
                        .filter(|v| *v == "true" || *v == "false")
                        .map(|v| format!("{k}={v}"))
                })
                .collect();
            let mut own = vec![format!("base:{n}")];
            // A gate keeps which way it faces and whether it stands open.
            if n.ends_with("_fence_gate") {
                own.insert(
                    0,
                    format!("base:{n}[facing={},open={}]", s.prop("facing").unwrap_or("north"), s.prop("open").unwrap_or("false")),
                );
            }
            if !sides.is_empty() {
                own.insert(0, format!("base:{n}[{}]", sides.join(",")));
            }
            // Stairs and slabs: base's of the same material (`#has_shapes`: `base:oak_planks_stairs`),
            // in the same state; their props are Minecraft's own names and values.
            // Walls too (`mc_set.rs`): a side `low` or `tall` is joined. A material we lack takes
            // the block its own import becomes (`andesite_stairs`: stone's).
            if let Some(m) = full_shape(mc) {
                let p = |k: &str, d: &'static str| s.prop(k).unwrap_or(d).to_string();
                let joined = |k: &str| matches!(s.prop(k), Some("low" | "tall" | "true"));
                let (kind, state) = if n.ends_with("_stairs") {
                    ("stairs", format!("facing={},half={},shape={}", p("facing", "north"), p("half", "bottom"), p("shape", "straight")))
                } else if n.ends_with("_slab") {
                    ("slab", format!("type={}", p("type", "bottom")))
                } else if n.ends_with("_wall") {
                    let sides = ["east", "north", "south", "west"].map(|k| format!("{k}={}", joined(k)));
                    ("wall", sides.join(","))
                } else {
                    ("", String::new())
                };
                if !kind.is_empty() {
                    let materials = std::iter::once(format!("base:{m}"))
                        .chain(block(&format!("minecraft:{m}")).0)
                        .filter(|b| b.starts_with("base:") && !b.contains('['));
                    let mut shaped = Vec::new();
                    for b in materials {
                        for name in [format!("{b}_{kind}[{state}]"), format!("{b}_{kind}")] {
                            if !shaped.contains(&name) {
                                shaped.push(name);
                            }
                        }
                    }
                    own.splice(0..0, shaped);
                }
            }
            if small.iter().any(|k| n.contains(k)) {
                if s.prop("waterlogged") == Some("true") {
                    own.extend(["base:water[level=0]".into(), "base:water".into()]);
                    return (own, true);
                }
                own.push(AIR.into());
                return (own, true);
            }
            own.push("base:stone".into());
            (own, true)
        }
    }
}

/// Candidates for a Minecraft biome (`minecraft:cherry_grove`), best first; the last is one we
/// have. Leaf and grass tints follow the biome (`base:mc_leaf_colours` gives each of ours its
/// Minecraft counterpart's foliage colour).
pub fn biome(mc: &str) -> Vec<&'static str> {
    let n = mc.strip_prefix("minecraft:").unwrap_or(mc);
    match n {
        "plains" | "sunflower_plains" | "meadow" => vec!["base:plains"],
        "forest" | "flower_forest" => vec!["base:forest"],
        "dappled_forest" => vec!["base:dappled_forest", "base:birch_forest", "base:forest"],
        "cherry_grove" => vec!["base:vanilla_cherry_grove", "base:forest"],
        "birch_forest" | "old_growth_birch_forest" => vec!["base:birch_forest", "base:forest"],
        "dark_forest" | "pale_garden" => vec!["base:old_growth_forest", "base:forest"],
        "taiga" | "old_growth_pine_taiga" | "old_growth_spruce_taiga" => vec!["base:taiga"],
        "snowy_taiga" | "grove" => vec!["base:taiga", "base:snowy_plains"],
        "snowy_plains" | "ice_spikes" | "snowy_slopes" | "frozen_peaks" | "jagged_peaks" | "snowy_beach" => {
            vec!["base:snowy_plains"]
        }
        "stony_peaks" | "windswept_hills" | "windswept_gravelly_hills" | "windswept_forest" | "stony_shore" => {
            vec!["base:mountains"]
        }
        "windswept_savanna" | "savanna" | "savanna_plateau" => vec!["base:savanna"],
        "desert" => vec!["base:desert"],
        "badlands" | "wooded_badlands" | "eroded_badlands" => vec!["animals:red_dunes", "base:desert"],
        "jungle" | "sparse_jungle" | "bamboo_jungle" => vec!["base:tropical_forest", "base:forest"],
        "swamp" => vec!["base:swamp"],
        "mangrove_swamp" => vec!["base:vanilla_mangrove_swamp", "base:swamp"],
        "beach" => vec!["base:beach"],
        "river" | "frozen_river" => vec!["base:river", "base:ocean"],
        // Minecraft's warm and lukewarm seas keep their teal and light-blue water (DH's coasts,
        // lod-ab 11-27): ours with those colours under base:mc_leaf_colours (seasons.rs `mc_water`),
        // their leaves and grass the ocean's (`mc_foliage`), so the tropical tint's teal no longer
        // bleeds into the shores' trees as it did when they first mapped here.
        "warm_ocean" => vec!["base:coral_reef", "base:ocean"],
        "lukewarm_ocean" | "deep_lukewarm_ocean" => vec!["base:lagoon", "base:ocean"],
        n if n.contains("ocean") => vec!["base:ocean"],
        "dripstone_caves" | "lush_caves" | "deep_dark" | "sulfur_caves" => vec!["base:deep_caves", "base:plains"],
        _ => vec!["base:plains"],
    }
}

/// The biome of ours a swamp's column takes where Minecraft's swamp grass noise is dark
/// (`swamp::dark_grass`), for one `biome` gave; `None` for biomes without the noise.
pub fn dark_swamp(ours: &str) -> Option<&'static str> {
    match ours {
        "base:swamp" => Some("base:vanilla_swamp_dark"),
        "base:vanilla_mangrove_swamp" => Some("base:vanilla_mangrove_swamp_dark"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logs_keep_their_axis_and_kind() {
        let (v, exact) = block("minecraft:spruce_log[axis=x]");
        assert!(exact);
        assert_eq!(v[0], "base:spruce_log[axis=x]");
        let (v, _) = block("minecraft:cherry_leaves[distance=1,persistent=false,waterlogged=false]");
        assert_eq!(v[0], "base:mc_cherry_leaves[placed=true]");
        assert_eq!(v[1], "base:cherry_leaves[bloom=1,placed=true]");
        assert_eq!(block("minecraft:oak_leaves[distance=6]").0[0], "base:oak_leaves[placed=true]");
        assert!(v.contains(&"base:oak_leaves".to_string()));
        let (v, _) = block("minecraft:stripped_birch_log[axis=y]");
        assert_eq!(v[0], "base:stripped_birch_log[axis=y]");
    }

    #[test]
    fn unknowns_fall_to_stone_or_air() {
        assert_eq!(block("minecraft:amethyst_block"), (vec!["base:amethyst_block".to_string(), "base:stone".into()], true));
        assert_eq!(
            block("minecraft:oak_fence[east=true]").0,
            vec!["base:oak_fence[east=true]".to_string(), "base:oak_fence".into(), AIR.into()]
        );
        assert_eq!(
            block("minecraft:glass_pane[east=true,north=false,south=false,waterlogged=false,west=true]").0[0],
            "base:glass_pane[east=true,north=false,south=false,west=true]"
        );
        // Base's Minecraft set by its own name; wax dropped.
        assert_eq!(block("minecraft:tuff_bricks").0[0], "base:tuff_bricks");
        assert_eq!(block("minecraft:waxed_oxidized_cut_copper").0[0], "base:oxidized_cut_copper");
        assert_eq!(block("minecraft:deepslate").0, vec!["base:deepslate".to_string(), "base:stone".into()]);
        assert_eq!(block("minecraft:red_terracotta").0[0], "base:red_terracotta");
        assert_eq!(block("minecraft:grass_block[snowy=false]").0, vec!["base:grass"]);
        assert_eq!(biome("minecraft:deep_cold_ocean"), vec!["base:ocean"]);
        assert_eq!(biome("minecraft:deep_lukewarm_ocean"), vec!["base:lagoon", "base:ocean"]);
        assert_eq!(biome("minecraft:warm_ocean"), vec!["base:coral_reef", "base:ocean"]);
    }

    #[test]
    fn stairs_and_slabs_take_bases_shapes() {
        let (v, exact) = block("minecraft:oak_stairs[facing=east,half=top,shape=inner_left,waterlogged=false]");
        assert_eq!(v[0], "base:oak_planks_stairs[facing=east,half=top,shape=inner_left]");
        assert!(exact);
        assert_eq!(block("minecraft:stone_brick_slab[type=top]").0[0], "base:stone_bricks_slab[type=top]");
        assert_eq!(block("minecraft:brick_stairs").0[1], "base:bricks_stairs");
        assert_eq!(block("minecraft:jungle_slab[type=double]").0[0], "base:jungle_planks_slab[type=double]");
        assert_eq!(
            block("minecraft:rail[shape=north_east,waterlogged=false]"),
            (vec!["base:rail[shape=north_east]".into(), "base:rail".into(), AIR.into()], true)
        );
        assert_eq!(
            block("minecraft:powered_rail[powered=true,shape=ascending_west]").0[0],
            "base:powered_rail[shape=ascending_west,power=on]"
        );
        assert_eq!(block("minecraft:powered_rail[powered=false,shape=east_west]").0[0], "base:powered_rail[shape=east_west,power=off]");
        assert_eq!(block("minecraft:detector_rail[powered=true,shape=north_south]").0[0], "base:rail[shape=north_south]");
        assert_eq!(block("minecraft:tube_coral_wall_fan[facing=east,waterlogged=true]").0[0], "base:tube_coral_wall_fan");
        assert_eq!(block("minecraft:sea_pickle[pickles=3,waterlogged=true]").0[0], "base:sea_pickle");
        assert_eq!(block("minecraft:redstone_wire[east=side,north=none,power=0,south=none,west=side]").0[0], "base:redstone[down=true]");
        assert_eq!(block("minecraft:potted_dead_bush").0[0], "base:flower_pot");
        assert_eq!(block("minecraft:sunflower[half=upper]").0[0], "base:sunflower[half=upper]");
        assert_eq!(block("minecraft:allium").0[0], "base:allium");
        assert_eq!(block("minecraft:lily_of_the_valley").0[0], "base:lily_of_the_valley");
        assert_eq!(block("minecraft:oak_pressure_plate[powered=false]").0[0], "base:oak_pressure_plate");
        assert_eq!(block("minecraft:redstone_wall_torch[facing=east,lit=true]").0[0], "base:redstone_torch[attach=west,power=on]");
        assert_eq!(block("minecraft:soul_wall_torch[facing=south]").0[0], "base:torch[facing=south]");
        assert_eq!(block("rtx-remix-renderer:copper_beacon").0[0], "base:lantern");
        assert_eq!(block("minecraft:red_candle[candles=2,lit=true,waterlogged=false]").0[0], "base:red_candle");
        assert_eq!(
            block("minecraft:repeater[delay=2,facing=north,locked=false,powered=false]").0[0],
            "base:repeater[attach=down,delay=2,front=south,power=off]"
        );
        assert_eq!(block("minecraft:cave_vines_plant[berries=true]").0[0], "base:cave_vines_plant");
        assert_eq!(block("minecraft:dead_horn_coral_block").0[0], "base:dead_horn_coral_block");
        assert_eq!(block("minecraft:bamboo[age=1,leaves=large,stage=0]").0[0], "base:bamboo");
        assert_eq!(block("minecraft:jungle_wall_sign[facing=east]").0[0], "base:jungle_wall_sign");
        assert_eq!(block("minecraft:bamboo_wall_sign[facing=east]").0[0], "base:oak_wall_sign[facing=east]");
        assert_eq!(block("minecraft:zombie_head[rotation=4]").0[0], "base:skeleton_skull[rotation=4]");
        assert_eq!(block("minecraft:creeper_wall_head[facing=west]").0[0], "base:skeleton_wall_skull[facing=west]");
        assert_eq!(block("minecraft:piston_head[facing=up]").0[0], "base:piston_head");
        assert_eq!(block("minecraft:brown_wall_banner[facing=north]").0[0], "base:brown_wall_banner");
        assert_eq!(block("minecraft:tripwire_hook[attached=false,facing=north,powered=false]").0, vec![AIR.to_string()]);
        assert_eq!(
            block("minecraft:spruce_door[facing=east,half=lower,hinge=right,open=true,powered=false]").0[0],
            "base:spruce_door[facing=west,hinge=right,open=true]"
        );
        assert_eq!(
            block("minecraft:waxed_oxidized_copper_door[facing=east,half=lower,hinge=right,open=false,powered=false]").0[0],
            "base:oxidized_copper_door[facing=west,hinge=right,open=false]"
        );
        assert_eq!(
            block("minecraft:bamboo_door[facing=east,half=lower,hinge=right,open=true,powered=false]").0[0],
            "base:oak_door[facing=west,hinge=right,open=true]"
        );
        assert_eq!(block("minecraft:oak_door[facing=east,half=upper,hinge=right,open=true,powered=false]").0, vec![AIR.to_string()]);
        assert_eq!(block("minecraft:red_bed[facing=west,occupied=false,part=foot]").0[0], "base:red_bed[facing=east]");
        assert_eq!(block("minecraft:red_bed[facing=west,occupied=false,part=head]").0, vec![AIR.to_string()]);
        assert_eq!(
            block("minecraft:oak_button[face=wall,facing=north,powered=false]").0[0],
            "base:oak_button[attach=south,front=up,power=off]"
        );
        assert_eq!(
            block("minecraft:bamboo_button[face=floor,facing=east,powered=true]").0[0],
            "base:oak_button[attach=down,front=east,power=on]"
        );
        assert_eq!(
            block("minecraft:stone_button[face=wall,facing=north,powered=false]").0[0],
            "base:stone_button[attach=south,front=up,power=off]"
        );
        assert_eq!(block("minecraft:infested_stone_bricks").0[0], "base:stone_bricks");
        assert_eq!(block("minecraft:mycelium[snowy=false]").0[0], "base:mycelium");
        assert_eq!(block("minecraft:powder_snow").0, ["base:powder_snow", "base:snow"]);
        assert_eq!(block("minecraft:campfire[facing=north,lit=true,signal_fire=false,waterlogged=false]").0[0], "base:mc_campfire");
        assert!(block("minecraft:campfire[facing=north,lit=false,signal_fire=false,waterlogged=false]").0[0].starts_with("base:campfire"));
        assert_eq!(block("minecraft:fire[age=15,east=false,north=false,south=false,up=false,west=false]").0[0], "base:mc_fire");
        assert!(after_1_21_1("minecraft:leaf_litter[facing=east,segment_amount=2]"));
        assert!(after_1_21_1("minecraft:pale_oak_log[axis=y]") && after_1_21_1("minecraft:waxed_oxidized_copper_chest"));
        assert!(
            !after_1_21_1("minecraft:oak_log[axis=y]")
                && !after_1_21_1("minecraft:lightning_rod")
                && !after_1_21_1("minecraft:copper_bulb")
        );
        // A material we lack: the shape of what it imports as.
        let v = block("minecraft:andesite_stairs[facing=west,half=bottom,shape=straight]").0;
        assert_eq!(v[0], "base:andesite_stairs[facing=west,half=bottom,shape=straight]");
        assert!(v.contains(&"base:stone_stairs[facing=west,half=bottom,shape=straight]".to_string()));
        // Walls: low and tall sides are joined.
        let v = block("minecraft:stone_brick_wall[east=low,north=none,south=tall,up=true,west=none]").0;
        assert_eq!(v[0], "base:stone_bricks_wall[east=true,north=false,south=true,west=false]");
        // Minecraft's woods are base's own now.
        assert_eq!(block("minecraft:mangrove_log[axis=z]").0[0], "base:mangrove_log[axis=z]");
        assert_eq!(block("minecraft:flowering_azalea_leaves[distance=2]").0[0], "base:flowering_azalea_leaves[placed=true]");
    }

    #[test]
    fn full_shapes_take_their_material() {
        assert_eq!(full_shape("minecraft:stone_brick_stairs[facing=east]").as_deref(), Some("stone_bricks"));
        assert_eq!(full_shape("minecraft:oak_fence[east=true]").as_deref(), Some("oak_planks"));
        assert_eq!(full_shape("minecraft:waxed_oxidized_cut_copper_slab").as_deref(), Some("oxidized_cut_copper"));
        assert_eq!(full_shape("minecraft:deepslate_tile_wall").as_deref(), Some("deepslate_tiles"));
        assert_eq!(full_shape("minecraft:cobblestone_slab").as_deref(), Some("cobblestone"));
        assert_eq!(full_shape("minecraft:oak_fence_gate"), None);
        assert_eq!(full_shape("minecraft:vine"), None);
        assert_eq!(block("minecraft:vine[north=true,up=false]").0[0], "base:vine[east=false,north=true,south=false,up=false,west=false]");
        let vine = State::parse("minecraft:vine[west=true,east=false,up=true,north=true]");
        assert_eq!(vine.true_props_name().as_deref(), Some("vine__north_up_west"));
        assert_eq!(State::parse("minecraft:vine[up=false]").true_props_name(), None);
        let lichen = State::parse("minecraft:glow_lichen[down=true,waterlogged=true,west=false]");
        assert_eq!(lichen.true_props_name().as_deref(), Some("glow_lichen__down"));
        assert_eq!(block("minecraft:cave_vines_plant[berries=false]").0[1], "base:liana");
    }
}
