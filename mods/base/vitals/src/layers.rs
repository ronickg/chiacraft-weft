//! The layers of a biome's vegetation under and between its trees (`notes/VEGETATION.md`): the
//! floor the ground shows, ferns, shrubs, and young trees, each biome's from the real place its
//! climate comes from (`notes/ECOLOGY.md`, "Each biome's real place"). Base sets them on its
//! biomes as components (`mods/base/src/worldgen/mod.rs`), so another mod sets its own the same way.
//! The canopy is `TREES` and `STAND_TREES`; the grass is `forage::GRASS_COVER`; the wild plants
//! and flowers are `wild`.

#[derive(Clone, Copy, Debug)]
pub struct Layers {
    pub biome: &'static str,
    /// Floor blocks swapped in for the top block in patches, by weight (a forest's leaf litter,
    /// its bare dirt): `"base:podzol:3 base:dirt:1"`. Empty for none.
    pub floor: &'static str,
    /// The share of the plant soil the floor patches cover; under the crowns they're twice as
    /// thick, in the open half.
    pub floor_cover: f32,
    /// Ferns, the share of the plant soil left bare by grass and flowers; round trunks three times
    /// as thick.
    pub ferns: f32,
    /// Which fern (`base:fern`, bracken, where empty; the grove's sword fern).
    pub fern: &'static str,
    /// Shrub clumps, the chance of one per 4 x 4 cell (in thickets: patches some 24 blocks across
    /// hold them, the rest of the ground none).
    pub shrubs: f32,
    /// The leaves the shrubs are made of, by weight.
    pub shrub_kinds: &'static str,
    /// Young trees of the biome's kinds, the chance of one per 5 x 5 cell, in clearings and at
    /// the stands' edges where light comes in (none deep in a stand).
    pub young: f32,
    /// The young trees' kinds, by weight (the biome's own `TREE_KINDS` where empty).
    pub young_kinds: &'static str,
    /// The share of the tall grass that grows two blocks tall (the prairie's big bluestem, the
    /// llanos' grasses).
    pub tall_grass: f32,
    /// The grass a tuft is, by weight, in patches of one kind some 5 blocks across (`base:tall_grass`
    /// where empty), and the two-tall grass (`base:tall_grass_double` where empty): upstream's short
    /// grass and bluegrass, and its tall tallgrass for the prairie's big bluestem (variety B1, 12-03).
    pub grasses: &'static str,
    pub tall_grasses: &'static str,
    /// Herbs two cells tall among the grass, by weight, and the share of the grass's tufts they
    /// take (mullein and inula at the forests' edges and on the prairie).
    pub herbs: &'static str,
    pub herb_share: f32,
    /// Mushrooms at the foot of trunks, by weight, and the share of the bare soil beside a trunk
    /// they take (before the ferns).
    pub mushrooms: &'static str,
    pub mushroom_cover: f32,
    /// The share of the biome's trees with lianas hanging from their crowns (the tropical
    /// forest's climbers: a quarter to a half of its canopy trees carry them).
    pub lianas: f32,
    /// The share of the biome's trees with Spanish moss hanging from their crowns, a few strands
    /// one to three blocks long (the cypress swamp's; variety C7).
    pub hanging_moss: f32,
    /// The share of its swamp cypresses with knees standing round their feet, two to five each
    /// (variety C7).
    pub knees: f32,
    /// Big-leaved plants two blocks tall (wild bananas, philodendrons), the share of the bare soil
    /// they take after the ferns, and which, by weight.
    pub big_leaves: f32,
    pub big_leaf_kinds: &'static str,
    /// Treefall gaps (Lighting, 11-05: where the morning beams come in): the chance a 48-block cell
    /// holds one, a round opening 8 to 20 blocks across with no canopy, a fallen trunk or young
    /// growth where its trees stood (0.3: some 2% of the forest open, as central Amazon studies
    /// find 1-3% in fresh gaps).
    pub gaps: f32,
}

const fn l(
    biome: &'static str,
    floor: &'static str,
    floor_cover: f32,
    ferns: f32,
    shrubs: f32,
    shrub_kinds: &'static str,
    young: f32,
) -> Layers {
    Layers {
        biome,
        floor,
        floor_cover,
        ferns,
        fern: "",
        shrubs,
        shrub_kinds,
        young,
        young_kinds: "",
        tall_grass: 0.0,
        grasses: "",
        tall_grasses: "",
        herbs: "",
        herb_share: 0.0,
        mushrooms: "",
        mushroom_cover: 0.0,
        lianas: 0.0,
        hanging_moss: 0.0,
        knees: 0.0,
        big_leaves: 0.0,
        big_leaf_kinds: "",
        gaps: 0.0,
    }
}

/// Each biome's layers. Floors: Białowieża's leaf litter and moss, Fairbanks' moss carpet,
/// Konza's, the llanos' and Sonora's bare stony ground. Shrubs: Białowieża's hazel and hornbeam
/// under the oaks; Moscow's rowan and hazel under birches; Fairbanks' willow, alder at the edges
/// and juniper; Konza's sumac and dogwood thickets (oak leaves stand in for the dogwood); the
/// llanos' and the Pantanal's scattered shrubs; Davos' juniper mats; the tundra's dwarf willow and
/// dwarf birch; Sonora's creosote bush (variety B2-B6: the rowan's, hazel's, hornbeam's and dwarf
/// shrubs' art stands in from the birch's and oak's until their own comes).
pub const LAYERS: [Layers; 17] = [
    // Konza's tallgrass: big bluestem two metres high among the shorter grasses, Kentucky
    // bluegrass in patches, mullein on the disturbed ground (naturalised across the prairie).
    Layers {
        tall_grass: 0.4,
        grasses: "base:tall_grass:3 base:bluegrass:2 base:short_grass:1",
        tall_grasses: "base:tall_tallgrass:3 base:tall_grass_double:2",
        herbs: "base:verbascum",
        herb_share: 0.015,
        // Konza's thickets: smooth sumac (scarlet in autumn, variety B4) and roughleaf dogwood (oak
        // leaves stand in).
        ..l("base:plains", "base:coarse_dirt", 0.03, 0.0, 0.06, "base:sumac_leaves:2 base:oak_leaves:1", 0.0)
    },
    // Mushrooms round trunks: Białowieża's honey fungus on the oaks' roots and ceps; Moscow's
    // chanterelles under birches; the taiga's chanterelles and ceps under spruce.
    Layers {
        mushrooms: "base:honey_fungus:3 base:porcini:2 base:mushroom_brown:1 base:puffball:1",
        mushroom_cover: 0.12,
        // Hessian woods' clearings and edges: shorter grass, ploughman's spikenard (Inula conyzae)
        // and dark mullein.
        grasses: "base:tall_grass:2 base:short_grass:2",
        herbs: "base:inula:1 base:verbascum:1",
        herb_share: 0.03,
        ..l(
            "base:forest",
            "base:leaf_litter:3 base:moss_block:1",
            0.25,
            0.05,
            0.2,
            "base:hazel_leaves:2 base:hornbeam_leaves:1 base:oak_leaves:1",
            0.15,
        )
    },
    // The North York Moors (variety C5): heather in great patches with bilberry and moor grass
    // between, bare peat (podzol) and stony ground, bracken on the slopes, gorse thickets, a few
    // birch and pine seedlings. The floor is mostly heather turf (variety C5b, Ronald 12-03 "Merge
    // + try heather"): at a 0.3 cover of peat and stones the moor still read as pale tan grass at
    // noon, so the patches now cover all they can (the patch noise holds the rest: 31 % of the open
    // ground heather turf in the 5090 census), heather turf six in eight. Its darkening doesn't
    // show at noon: the tinted grass is as dark, and the look's exposure lifts both alike.
    Layers {
        grasses: "base:heather:5 base:short_grass:2 base:tall_grass:1",
        young_kinds: "base:birch_log:2 base:spruce_log:1",
        ..l("base:yorkshire_moor", "base:heather_turf:6 base:podzol:1 base:coarse_dirt:1", 1.0, 0.12, 0.08, "base:gorse_leaves", 0.03)
    },
    // Hubbard Brook's northern hardwoods (variety C2): a deep leaf litter, hobblebush and striped
    // maple under the canopy (dogwood and the maple's own young stand in), ferns and fungi, young
    // maples and birches in the gaps.
    Layers {
        mushrooms: "base:honey_fungus:2 base:chanterelle:1 base:mushroom_brown:1",
        mushroom_cover: 0.1,
        grasses: "base:tall_grass:1 base:short_grass:2",
        young_kinds: "base:maple_log:3 base:birch_log:1",
        gaps: 0.05,
        ..l(
            "base:woodland_hardwoods",
            "base:leaf_litter:4 base:moss_block:1",
            0.35,
            0.08,
            0.14,
            "base:dogwood_leaves:1 base:maple_leaves:1",
            0.2,
        )
    },
    // Białowieża's strict reserve: deep litter and moss on a dark floor, more ferns and fungi on the
    // dead wood than the managed forest, hazel and hornbeam under the oaks, young oaks and
    // blossoming dogwoods (white in spring, standing in for the reserve's wild cherry and rowan)
    // in the clearings, and treefall gaps where old trees came down.
    Layers {
        mushrooms: "base:honey_fungus:3 base:porcini:2 base:mushroom_brown:1 base:puffball:1",
        mushroom_cover: 0.16,
        grasses: "base:tall_grass:2 base:short_grass:2",
        young_kinds: "base:dogwood_log:3 base:oak_log:2 base:birch_log:1",
        gaps: 0.1,
        ..l(
            "base:old_growth_forest",
            "base:leaf_litter:3 base:moss_block:2 base:podzol:1",
            0.4,
            0.1,
            0.16,
            "base:hornbeam_leaves:2 base:hazel_leaves:2 base:rowan_leaves:1",
            0.3,
        )
    },
    Layers {
        // Fly agaric in drifts under the birches, its partner tree (variety B8).
        mushrooms: "base:mushroom_red:3 base:chanterelle:3 base:honey_fungus:1",
        mushroom_cover: 0.12,
        // Moscow's birch meadows: meadow grass and British yellowhead (Inula britannica).
        grasses: "base:tall_grass:2 base:bluegrass:1 base:short_grass:1",
        herbs: "base:inula",
        herb_share: 0.02,
        ..l("base:birch_forest", "base:leaf_litter", 0.15, 0.06, 0.18, "base:rowan_leaves:2 base:hazel_leaves:1 base:birch_leaves:1", 0.25)
    },
    Layers {
        mushrooms: "base:chanterelle:2 base:porcini:2 base:mushroom_red:2",
        mushroom_cover: 0.1,
        grasses: "base:tall_grass:2 base:bluegrass:1",
        ..l(
            "base:taiga",
            "base:moss_block:3 base:podzol:1",
            0.2,
            0.03,
            0.16,
            "base:willow_leaves:2 base:juniper_leaves:1 base:alder_leaves:1",
            0.25,
        )
    },
    // The tundra's dwarf birch and dwarf willow mats, knee-high (variety B5).
    l("base:snowy_plains", "", 0.0, 0.0, 0.1, "base:dwarf_willow_leaves:2 base:dwarf_birch_leaves:1", 0.0),
    // Edmonton's parkland: rough fescue and bluegrass between the groves, snowberry and willow
    // thickets at their edges, aspen suckers spreading the groves (variety C3).
    Layers {
        grasses: "base:tall_grass:2 base:bluegrass:2 base:short_grass:1",
        young_kinds: "base:aspen_log",
        ..l("base:wooded_parkland", "base:leaf_litter", 0.06, 0.02, 0.12, "base:snowberry_leaves:1 base:willow_leaves:1", 0.2)
    },
    // The llanos' bunch grasses, the tallest over a man's head in the wet season.
    Layers {
        tall_grass: 0.5,
        grasses: "base:tall_grass:3 base:short_grass:1",
        tall_grasses: "base:tall_tallgrass:2 base:tall_grass_double:1",
        ..l("base:savanna", "base:coarse_dirt", 0.04, 0.0, 0.05, "base:acacia_leaves", 0.0)
    },
    l("base:swamp", "base:moss_block", 0.08, 0.02, 0.12, "base:oak_leaves", 0.0),
    // The Okefenokee (variety C7): peat and moss under the cypresses, ferns on the hummocks (royal
    // and cinnamon fern; bracken stands in), fetterbush and titi thickets (the oak's leaves stand
    // in), young cypresses where light comes in; Spanish moss on most of the crowns, knees round
    // the trunks in the shallows.
    Layers {
        grasses: "base:tall_grass:2 base:short_grass:1",
        young_kinds: "animals:swamp_cypress_log",
        hanging_moss: 0.7,
        knees: 0.8,
        ..l("base:zz_cypress_swamp", "base:moss_block:2 base:podzol:1", 0.25, 0.08, 0.1, "base:oak_leaves", 0.12)
    },
    // Davos' alpine turf: short, dense grass (alpine meadow-grass) more than tall.
    Layers {
        grasses: "base:short_grass:3 base:bluegrass:1 base:tall_grass:1",
        ..l("base:mountains", "base:moss_block:1 base:gravel:1", 0.06, 0.02, 0.14, "base:juniper_leaves", 0.1)
    },
    l("base:desert", "base:gravel:1 base:coarse_dirt:1", 0.03, 0.0, 0.08, "base:creosote_leaves", 0.0),
    // Giant Forest: needle and bark litter under the giants, sword fern on the moist floor, the
    // Pacific dogwood the commonest small tree under them with young firs and sequoias in the
    // gaps, few shrubs (`blocks.rs`, `grove`).
    Layers {
        fern: "base:sword_fern",
        mushrooms: "base:honey_fungus",
        mushroom_cover: 0.06,
        young_kinds: "base:dogwood_log:3 base:spruce_log:1 base:sequoia_log:1",
        ..l("base:sequoia_grove", "base:podzol:2 base:leaf_litter:1", 0.2, 0.1, 0.06, "base:dogwood_leaves", 0.2)
    },
    // Prairie Creek's old-growth redwoods (variety D): a deep duff of needles and bark, moss on the
    // dead wood, sword fern and redwood sorrel carpeting the floor (B7), salal and Pacific
    // rhododendron thickets in the gaps, young redwoods, Douglas firs (spruce) and tanoaks (oak)
    // where light comes in, treefall gaps where a giant came down.
    Layers {
        fern: "base:sword_fern:2 base:redwood_sorrel:3",
        mushrooms: "base:honey_fungus:1 base:mushroom_brown:1",
        mushroom_cover: 0.06,
        young_kinds: "base:redwood_log:2 base:spruce_log:2 base:oak_log:1",
        gaps: 0.1,
        ..l(
            "base:western_redwoods",
            "base:podzol:2 base:leaf_litter:2 base:moss_block:1",
            0.3,
            0.16,
            0.12,
            "base:salal_leaves:3 base:rhododendron_leaves:2",
            0.15,
        )
    },
    // The central Amazon's terra firme (Manaus): a deep litter of leaves on a dark floor, ferns in
    // the shade, cacao and young trees in the understorey (the canopy shades out grass: little of
    // it), fungi on the litter, and lianas on some four trees in ten.
    Layers {
        mushrooms: "base:mushroom_brown",
        mushroom_cover: 0.06,
        young_kinds: "base:cacao_log:3 base:brazil_nut_log:1 base:acuri_palm_log:1",
        lianas: 0.4,
        // Ronald, 11-04: "A + C's giants + some B": a few of B's big-leaved plants on A's floor.
        big_leaves: 0.03,
        big_leaf_kinds: "base:philodendron:2 base:banana:1",
        gaps: 0.3,
        // The floor is litter, not grass: nearly all of it (the playtest's first look still read
        // grass at 0.6).
        ..l("base:tropical_forest", "base:deep_leaf_litter:3 base:leaf_litter:1 base:podzol:1", 0.95, 0.1, 0.25, "base:cacao_leaves", 0.3)
    },
];

/// Biomes with layers here that the world doesn't register yet (a biome on another branch): their
/// rows wait; take a biome out once it's registered.
pub const PENDING: &[&str] = &[];

/// A biome's layers, if it has any.
pub fn of(biome: &str) -> Option<&'static Layers> {
    LAYERS.iter().find(|l| l.biome == biome)
}

/// How tall a shrub clump grows in `biome`: the tundra's and the mountains' hug the ground (one
/// block), the rest reach two.
pub fn shrub_height(biome: &str) -> i32 {
    match biome {
        "base:snowy_plains" | "base:mountains" | "base:desert" | "base:yorkshire_moor" => 1,
        _ => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_leave_room() {
        for l in &LAYERS {
            // Floor patches are twice their cover under crowns, where a closed forest's litter may
            // take all the soil (the tropical forest's nearly all), and half in the open, where
            // they leave the grass most of it.
            assert!((0.0..=1.0).contains(&l.floor_cover), "{}: floor cover {}", l.biome, l.floor_cover);
            assert!(l.floor_cover * 0.5 < 0.5, "{}: floor patches too thick in the open", l.biome);
            // Ferns round trunks are three times as thick; still under half the bare soil.
            assert!(l.ferns * 3.0 < 0.5, "{}: ferns too thick", l.biome);
            assert!((0.0..=0.5).contains(&l.shrubs), "{}: shrubs", l.biome);
            assert!(l.shrubs == 0.0 || !l.shrub_kinds.is_empty(), "{}: shrubs with no kinds", l.biome);
            assert!(l.floor_cover == 0.0 || !l.floor.is_empty(), "{}: a floor cover with no blocks", l.biome);
            assert!((0.0..=0.5).contains(&l.young), "{}: young trees", l.biome);
            assert!((0.0..=1.0).contains(&l.tall_grass), "{}: tall grass share", l.biome);
            // Mushrooms and ferns round a trunk share its bare soil.
            assert!(l.mushroom_cover + l.ferns * 3.0 < 0.6, "{}: mushrooms and ferns crowd the trunks", l.biome);
            assert!(l.mushroom_cover == 0.0 || !l.mushrooms.is_empty(), "{}: mushrooms with no kinds", l.biome);
            assert!(crate::climate::of(l.biome).is_some(), "{}: no climate", l.biome);
            assert!((0.0..=1.0).contains(&l.lianas), "{}: lianas {}", l.biome, l.lianas);
            assert!((0.0..=1.0).contains(&l.hanging_moss), "{}: hanging moss {}", l.biome, l.hanging_moss);
            assert!((0.0..=1.0).contains(&l.knees), "{}: knees {}", l.biome, l.knees);
            assert!((0.0..=1.0).contains(&l.gaps), "{}: gaps {}", l.biome, l.gaps);
        }
        // A biome waiting to be registered has its row here, or it isn't waiting for anything.
        for b in PENDING {
            assert!(of(b).is_some(), "{b}: pending with no layers");
        }
    }
}
