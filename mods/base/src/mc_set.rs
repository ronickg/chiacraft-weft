//! Minecraft's building set: full cubes an imported Minecraft world builds with that the game had no
//! block for (Ronald, 11-26: "we can add missing blocks no problem"; the list and its batches:
//! `notes/crew/plans/rtx-parity-blocks.md`, batch 1). Each block keeps Minecraft's name, so the import
//! takes it as itself (`mcimport::map::block`: our block of the same name first). Textures are
//! placeholders until the block-textures pipeline paints ours (Minecraft's own only in the local
//! test pack). No recipes or worldgen yet: they come in imported worlds and the creative tabs.

use weft_sdk::*;

/// The sixteen dye colours, in Minecraft's order.
pub const DYES: [&str; 16] = [
    "white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray", "light_gray", "cyan", "purple",
    "blue", "brown", "green", "red", "black",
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
    c("wet_sponge", "grass", 0.6, Solid),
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
    let b = r.block(Block::generated(name)).sound_group(cube.sound).hardness(cube.hardness);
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

pub fn register(r: &mut Registry) {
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
    }
}
