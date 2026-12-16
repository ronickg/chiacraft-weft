//! Everything the engine's shaders and its Rust code must agree on, written once here: bit
//! layouts and mode numbers (`<GROUP>_<NAME>` constants), the structs of GPU buffers and each
//! shader's bindings. `prelude(shader)` puts them in front of the shader, so an engine shader, a
//! shader pack's replacement and a snippet only write functions.

macro_rules! shared {
    ($($(#[$doc:meta])* $group:ident { $($(#[$cdoc:meta])* $name:ident = $v:expr),* $(,)? })*) => {
        $($(#[$doc])* pub mod $group { $($(#[$cdoc])* pub const $name: u32 = $v;)* })*

        /// The constants as WGSL.
        pub fn wgsl() -> String {
            let mut s = String::new();
            $($(s.push_str(&format!("const {}_{}: u32 = {}u;\n", stringify!($group).to_uppercase(), stringify!($name), $group::$name));)*)*
            s
        }
    };
}

shared! {
    /// chiacraft (fartops): a GPU-made far tile's buffer as `vs_lod_far` reads it (`terrain::far_lod`):
    /// its sloped tops take their corners' heights from the samples after the faces.
    far_tile {
        CELLS = super::terrain::far_lod::CELLS,
        SIDE = super::terrain::far_lod::SIDE,
        WORDS = super::terrain::far_lod::WORDS,
        SCRATCH = super::terrain::far_lod::SCRATCH,
        TREES_AT = super::terrain::far_lod::TREES_AT,
        /// chiacraft (far-water-corners, 12-11): the first water top's record (`world.wgsl` `far_vertex`).
        SOLID_MAX = super::terrain::far_lod::SOLID_MAX,
    }
    atmosphere_flags {
        RAIN_MEDIA = 1,
        DENSE_CLOUD_CELLS = 2,
    }
    rain_cover {
        CELL = 4,
        CUBES = 16,
    }
    model_shadow {
        SKIP = 1 << 31,
    }
    sun_shadow {
        NEAR_SIZE = 1024,
        FAR_SIZE = 512,
        NEAR_HALF = 32,
        FAR_HALF = 256,
        NEAR_DEPTH = 136,
        FAR_DEPTH = 900,
    }
    /// Block face record, four words. Word 0: x, y, z in the cube (4 bits each), direction,
    /// corner AO (2 bits per corner), tint kind. Word 1: texture, biome. Words 2 and 3: corner
    /// light, 16 bits per corner.
    face {
        POS_MASK = 15,
        Y_SHIFT = 4,
        Z_SHIFT = 8,
        DIR_SHIFT = 12,
        DIR_MASK = 7,
        AO_SHIFT = 16,
        AO_MASK = 3,
        TINT_SHIFT = 24,
        /// Quarter turns of the picture.
        TURN_SHIFT = 28,
        TURN_MASK = 3,
        /// Word 0: a see-through face with another of the same block behind it (its own back
        /// face not drawn, `CULL_SAME`): what shows through its holes is that block's leaves, not
        /// what lies past the crown, so packs and the built-in shader fill them (Minecraft's fancy
        /// leaves draw those faces).
        BACKED = 0x8000,
        /// Word 0, chiacraft test switch `core:mc_leaves`: the face looks into a leaf block (a face
        /// between leaves), which shades every corner as Minecraft's smooth light does: its AO
        /// reads the cell in front too, 0.2 for a full block, so such a face is at most 0.8.
        INNER = 0x4000_0000,
        /// Word 0, chiacraft (`core:mc_leaves`): an `INNER` face into the same leaf block, drawn only
        /// for Minecraft's fancy leaves; the shaders leave it out past `MC_LEAVES_NEAR` blocks, where
        /// the faces behind fill their holes (`BACKED`) instead (Ronald 12-04: near only).
        SAME_LEAF = 0x8000_0000,
        TEX_MASK = 0xFFFF,
        BIOME_SHIFT = 16,
        /// Corner light: a channel per 4 bits, a corner per 16.
        LIGHT_MASK = 15,
        CORNER_SHIFT = 16,
    }
    /// Free-form quad record, eight words: four corners (10 bits per axis, 1/32 block from -2),
    /// texture and biome (like a face's word 1), uv (5 bits each, 1/16) and tint kind with
    /// `FLAT`, corner light (like a face's). Twelve free bits hold 1/8ths of those uv units, for
    /// an unwrap on a big texture: 8 of each word's top, the rest beside the tint. A shader
    /// pack's older copy goes by the whole units and is none the worse for it.
    quad {
        POS_MASK = 1023,
        POS_BITS = 10,
        /// Number of position units in one block.
        POS_SCALE = 32,
        /// Bias to allow coordinates down to two blocks outside the cube.
        POS_OFFSET = 64,
        UV_MASK = 31,
        UV_BITS = 5,
        UV_FINE_BITS = 3,
        UV_FINE_LOW_SHIFT = 30,
        UV_FINE_HIGH_SHIFT = 20,
        TINT_SHIFT = 24,
        /// Tint flag: no directional shading (plants).
        FLAT = 16,
        LIQUID = 32,
        /// A clipped model face has uniform light in word 6 and its six clipping planes in word 7.
        CLIP = 64,
        /// chiacraft: with `FLAT`, a plant's box on more of the same plant (a double plant's
        /// upper half): a pack sways it whole with the top of the one below, not from its foot.
        STACKED = 128,
    }
    /// Distant terrain record (`client::lod`), four words in the faces' pages: x, z in the tile
    /// (10 bits each), direction, tint kind, sky light; texture and biome like a face's; y
    /// (signed 16 bits) and the box's height; its width and depth less one (up to a whole tile
    /// each), corner AO in the top byte.
    lod_face {
        POS_MASK = 1023,
        /// Extra space on each side of a fine tile for structures spanning its border.
        DETAIL_PAD = 480,
        Z_SHIFT = 10,
        DIR_SHIFT = 20,
        TINT_SHIFT = 23,
        /// Sky light in 3 bits like a block light channel (`LIGHT_RG_SHIFT`), 7 being full.
        SKY_SHIFT = 27,
        /// A part of a block (`lod_box`): word 3 holds its x and z edges (1/16, 4 bits each: the
        /// low edge and the high one less one) and from `BOX_RUN_SHIFT` the cells more it runs
        /// along its row (`BOX_RUN_MASK`; walls facing x along z, the others along x; chiacraft,
        /// farcost C1), word 2 its y edges, or with `EXTRUDE` it goes up the whole height. A far
        /// plant (`lod_plant_box`) keeps 5-bit x and z pairs, its plane's two ends.
        EXTRUDE_SHIFT = 30,
        PARTIAL_SHIFT = 31,
        HALF_SHIFT = 16,
        HALF_MASK = 0xFFFF,
        /// A face's width and depth less one; its height has 10 bits.
        SIZE_BITS = 10,
        DEPTH_SHIFT = 10,
        HEIGHT_MASK = 1023,
        EDGE_MASK = 31,
        BOX_EDGE_MASK = 15,
        BOX_RUN_SHIFT = 16,
        BOX_RUN_MASK = 15,
        /// Block light, 3 bits a channel (half its level), where neither a face's size nor a box's
        /// edges go: red and green at the top of word 2, blue under word 3's AO.
        LIGHT_RG_SHIFT = 26,
        LIGHT_B_SHIFT = 20,
        /// Word 3 flag: word 1 holds an RGB565 texture gain. For a partial box it
        /// also selects alpha testing. For a plain terrain wall there is a pattern.
        COVER_SHIFT = 23,
        COVER_GAIN = 2,
        /// Cutout box modes, stored in the unused tint kind when COVER is set.
        FILLED_LEAVES = 1,
        PLANT = 2,
        /// chiacraft (lod-ab step 2b): `FILLED_LEAVES` whose word-1 slot is its biome and tint
        /// kind (`lod_leaf_table`), tinted from the live biome table, not a baked colour.
        TABLE_LEAVES = 3,
        /// chiacraft (forest-floor, 12-07, `core:far_forest_floor`): a far top face with floor
        /// patches (leaf litter, moss, dirt) over part of its ground (`lod_set_floor`): the tint
        /// field from `FLOOR` up is the floor's share in `FLOOR_LEVELS` steps (`FLOOR` + level - 1),
        /// word 1's slot the floor's RGB565 gain, and the block light bits (lost, as on a grass
        /// wall) the biome (8 bits) and whether the ground takes grass's tint (kind 1): the shader
        /// tints the ground from the live table (the seasons) and mixes the floor in after.
        FLOOR = 4,
        FLOOR_LEVELS = 12,
        /// On a covered wall, the pattern texture uses the AO byte and block light bits.
        PATTERN_LOW_SHIFT = 24,
        PATTERN_MID_MASK = 63,
        PATTERN_HIGH_MASK = 3,
    }
    /// A forest atlas has one row per elevation and one column per azimuth.
    /// chiacraft (lod-ab, 11-28): 7 elevations (30° apart), not 5 (45°): seen from 30-35° above, the
    /// far trees blended the side view's trunks in and stood as tall trunks with small crowns over
    /// the floor, where near trees at the same angle close their canopy (pk9).
    forest {
        VIEWS = 8,
        ELEVATIONS = 7,
        FRAME = 32,
    }
    /// Per-draw distant terrain metadata, sharing the origin's fourth word.
    lod_draw {
        SCALE_SHIFT = 16,
        SCALE_MASK = 31,
        COVERED_SHIFT = 21,
        /// chiacraft (worldpass, 12-05, `core:lod_cells_l1`): a level-1 tile, so the pack shades its
        /// merged leaf cells as the leaf blocks' boxes they stand in for (`vs_lod` w 4).
        FINE_SHIFT = 22,
        FADE_MASK = 65535,
        /// chiacraft (lod-morph, `core:lod_morph`): a fine tile fading in or out over its parent: its
        /// height grid's slot + 1 (0 none) among those after the frame's draws in `origins`, from
        /// `g.ids.x` (`LOD_MORPH`). A grid is a header (cell size and level 0's pad in record units)
        /// and its cells -1..=32 a side, `MORPH_SIDE` of them: each its ground's top (low 16 bits)
        /// and how far its parent's lies from it (high 16; -32768: past the parent, no morph).
        MORPH_SHIFT = 23,
        MORPH_MASK = 255,
        MORPH_SIDE = 34,
        MORPH_VEC4S = 290,
        /// chiacraft (masked parent, `core:lod_masked_parent`): a parent drawn over part of its area only
        /// (`client::lod` `cover`): MASKED set, the quadrants it draws (bit x + 2 z, children's order) and its
        /// level, where a fading tile's MORPH slot would be (a masked parent never morphs). The fragment leaves
        /// out the other quadrants (`lod_quad_cut`).
        MASKED_SHIFT = 31,
        QUADS_SHIFT = 23,
        QUADS_MASK = 15,
        MASK_LEVEL_SHIFT = 27,
        MASK_LEVEL_MASK = 15,
        /// Largest tile stored in block units before horizontal scaling is needed.
        PACKED_LEVEL = 5,
    }
    /// Tint kinds of faces and quads (0 none); mods' kinds follow the engine's.
    tint {
        MASK = 15,
    }
    /// Entity box modes (`entity.wgsl`).
    box_mode {
        SKIN = 0,
        FACES = 1,
        SOLID = 2,
        FLAMES = 3,
        TEXEL = 4,
        FILLED = 5,
        QUAD = 6,
        GIZMO_TRIANGLE = 7,
        SIGN_GLYPH = 8,
        SIGN_IMAGE = 9,
    }
    /// `Quad::layer` of a texture animated as a strip: the frame, the next and how many there are.
    ui_strip {
        BITS = 11,
        MASK = 2047,
        COUNT_SHIFT = 22,
    }
    /// UI quad modes (`ui.wgsl`).
    ui_mode {
        SOLID = 0,
        TEXTURE = 1,
        ICON = 2,
        FONT = 3,
        GUI = 4,
        PREMULTIPLIED = 5,
    }
    /// Particle data word y: texture index and shader slot.
    particle {
        TEX_MASK = 0xFFFF,
        SLOT_SHIFT = 24,
    }
    /// What each entry of the sky list draws (`sky.wgsl`).
    sky {
        BODY = 0,
        STARS = 1,
        DOME = 2,
        GRADIENT = 3,
        GLOW = 4,
        OVERLAY = 5,
        CLOUDS = 6,
        LIGHTNING = 7,
    }
}

/// Terrain on the GPU (`terrain.wgsl`, `client::terrain_gpu`): the layout of the description,
/// the noise seeds, record sizes and what comes back, for both sides.
pub mod terrain {
    use weft_noise::fixed::salt;

    shared! {
        /// Header words of the description (`terrain_gpu::describe`).
        d {
            STONE = 0, BASE = 1, HAS_SEA = 2, SEA = 3, WATER = 4, HAS_CAVES = 5, LAVA = 6,
            LAVA_FROM = 7, LAVA_TO = 8, FIELDS = 9, FEATURES = 10, RULES = 11, CAVE_BIOMES = 12,
            /// The noise seeds, in `SEEDS` order.
            SEEDS = 13,
            FIELD_OFF = 21, FEAT_OFF = 22, RULE_OFF = 23, CAVE_OFF = 24,
            /// Distant terrain's scattered things (`describe_lod`).
            SCATTER_OFF = 25,
            /// Distant terrain: from what fall (`lod::fall`) the ground is a bare face, where no
            /// scattered things stand (`Terrain::faces`; `i32::MAX`: none).
            FACE_FALL = 26,
            /// The continent noise's scale (Q4, `Terrain::continent_scale`).
            CONT_SCALE = 27,
            /// chiacraft (G2, GPU ores): the ore veins the GPU puts after the blocks
            /// (`features::gpu_ores`), how many and where their records (`ORE`) start.
            ORES = 28, ORE_OFF = 29,
            /// The header's length.
            LEN = 30,
        }
        /// Words per record of the description and per cube made. A rule is: biome, lowest and
        /// highest surface height, the word where its conditions start and how many there
        /// are, top block, filler block, depth, under block and layers, deep top block
        /// and the height below which it applies, ice block, a flag for bare stone and the
        /// height above which that is.
        words {
            /// An expression step: kind, the noise seed (made from its salt), then `a`, `b`, `c`.
            STEP = 5,
            /// A field: where its steps start (a word index in the description) and how many.
            FIELD = 2,
            /// A feature: start and count of its height's steps, and of its mask's (count 0: none),
            /// then its place among the features made on the CPU (`Feature::custom`), whose heights
            /// come with each job (`CUSTOM`, or a tile's `lod::SAMPLES`) instead of its steps
            /// (-1: none).
            /// chiacraft (gpu-land): last, 0 for the landform made on the GPU (`gpu_landform`, its
            /// tables' start in the job's word after the CPU-made heights), else -1.
            FEATURE = 6,
            RULE = 15,
            /// A condition of a rule: the field, from, to; chiacraft (terrain-wins): then its
            /// cooling by height (`Cond::per_block`, Q20 field units a block) and the height it
            /// counts from.
            COND = 5,
            CAVE = 5,
            /// Per far-tree feature (a grid feature's plan, `terrain_gpu::describe_lod`): spacing,
            /// reach, hash seed (two words), biomes, its thinning mask's steps (where they start
            /// and how many, `STEP` each) and keep. After it the mask's steps, a `SCATTER_BIOME`
            /// per biome, then the ground it stands on (`features::Fit::ground`) as state ranges:
            /// how many, then first and count each (none: any).
            SCATTER = 8,
            /// Per far-tree feature and biome: threshold (two words), thinned, then `lod::SHAPES`
            /// crowns its plan made there, two words each (`crown`).
            SCATTER_BIOME = 3 + 2 * 8,
            /// Per CPU-made feature (`Feature::custom`) and cube: heights at the 256 columns and
            /// the 25 corners caves measure from, after the job's own words.
            CUSTOM = 281,
            OUT = 2560,
            /// chiacraft: a cube column's columns, worked out once for all its cubes in a batch
            /// (`terrain.wgsl` `columns`): 256 heights, 256 biome | rule << 16, 256 cavern roofs,
            /// 25 corner heights, the highest column.
            COLUMN = 256 * 3 + 25 + 1,
            /// chiacraft (G2): an ore vein the GPU puts (`features::gpu_ores`): starts tried per
            /// cube, lowest and highest start y, the cube heights it can reach (lowest, highest),
            /// reach, walk length, hash seed (two words, low first), the share left out beside air
            /// (a 53-bit threshold, two words), block, where the bits of the states it replaces
            /// start, where its keep thresholds by start y start (two words a height; -1: kept).
            ORE = 14,
        }
        /// Sizes of the shader's own arrays: the values of the fields at one column, and what an
        /// expression keeps on its stack.
        limit {
            FIELDS = 32,
            DEPTH = 16,
        }
        /// Where things are in a cube made (`words::OUT`): blocks two per word from 0, then biomes
        /// (cave biomes included) two per word, column heights, column biomes two per word.
        out {
            BIOMES = 2048,
            HEIGHTS = 2176,
            COLUMN_BIOMES = 2432,
        }
        /// Distant terrain tiles (`client::lod`): 32 cells and their sampling border.
        /// Words per sample: ground height and top block; biome
        /// and the block under the top; what stands over the ground up to a height (a sea: its
        /// surface and block), or the depth of a cave cut if there is no surface block; and
        /// the floor and roof depths of an opening (bytes), then the surface soil depth.
        lod {
            BORDER = 2,
            SIDE = 32 + 2 * 2,
            SAMPLES = 36 * 36,
            WORDS = 4,
            GROUP_SIDE = 8,
            /// Full signed floor height and interpolated cave ground between dispatches.
            SCRATCH_WORDS = 2,
            CAVE_REACH = 48,
            CAVE_DEPTH_MASK = 127,
            CAVE_OPEN_FLOOR = 128,
            CAVE_ROOF_SHIFT = 8,
            SOIL_DEPTH_SHIFT = 16,
            /// chiacraft: CPU-made heights at a tile's cave corners (`terrain.wgsl` `lod`): a grid
            /// every 4 blocks, this many a side, from its first sample's. Level 2's last workgroup
            /// reads corners 0..=40 (its span's +2), so 41: with 40 its last row read past the
            /// corners into the next words and its last column wrapped (gl7chk, 1926 lod tiles).
            CUSTOM_CORNERS = 41,
        }
        /// GPU-only distant terrain: one shared corner grid, and two indirect draws
        /// followed by compact ground/wall and water records.
        far_lod {
            CELLS = 32,
            SIDE = 35,
            SAMPLES = 35 * 35,
            HEADER = 8,
            SOLID_MAX = 32 * 32 * 3 + 64,
            WATER_MAX = 32 * 32,
            /// A face: x 0-4, z 5-9, dir 10-12 (readers mask it, `& 7u`), chiacraft (terrain-wins):
            /// biome + 1 at 13-17 for the pack's snow, 0 unknown or 31 and up; then y, then rgba.
            WORDS = 3,
            /// chiacraft (terrain-wins): a scratch sample's first word is y in its low 16 bits and
            /// the biome in its high 16; read it through `terrain.wgsl`'s `far_sample`/`far_y`.
            SCRATCH = HEADER + (SOLID_MAX + WATER_MAX) * WORDS,
            /// chiacraft (far-tree-cover #9, 12-07): after the samples, the tree layer: an indirect
            /// draw (4 words), then up to `TREES` groves, 4 words each as the finer tiles' forest
            /// records (`terrain.wgsl` `far_trees`, `world.wgsl` `vs_forest_far`), x/z in steps.
            TREES_AT = SCRATCH + SAMPLES * 3,
            /// 512 (Far land, 12-07): CPU-made groves (`lod::Forest::far_records`) are one a patch of
            /// two cells or more per scatter, 256 a scatter at most, and a biome may have two.
            TREES = 512,
            /// The tile's words: what its buffer holds and the far land's budget counts.
            TILE = SCRATCH + SAMPLES * 3 + 4 + TREES * 4,
        }
        /// A sampled crown (`terrain_gpu::describe_lod`), first word: radius, top above the site,
        /// its lowest leaves, the widest layer (fifteenths of the way from the lowest to the top),
        /// how round its top is (its width halfway from the widest layer to the top, fifteenths
        /// of the radius), the trunk's width. Second word: its leaves, its trunk's block. A first
        /// word of 0: nothing there.
        crown {
            RADIUS_MASK = 63,
            TOP_SHIFT = 6,
            TOP_MASK = 255,
            BOTTOM_SHIFT = 14,
            BOTTOM_MASK = 127,
            WIDEST_SHIFT = 21,
            ROUND_SHIFT = 25,
            FIFTEENTHS = 15,
            TRUNK_SHIFT = 29,
            TRUNK_MASK = 7,
            BLOCK_MASK = 0xFFFF,
            TRUNK_BLOCK_SHIFT = 16,
        }
        /// A sample's crown, words 2 and 3 of it: the crown's top block (signed 16 bits) and its
        /// leaves (none: no crown); how many blocks it reaches down under its top, the trunk
        /// standing in its cell (its place in the cell, two bits each, and width; 0: none) and
        /// the trunk's block.
        lod_out {
            HALF_SHIFT = 16,
            HALF_MASK = 0xFFFF,
            DEPTH_MASK = 255,
            TRUNK_DZ_SHIFT = 8,
            TRUNK_DX_SHIFT = 10,
            TRUNK_W_SHIFT = 12,
            PLACE_MASK = 3,
            TRUNK_W_MASK = 15,
        }
        /// Expression step kinds.
        expr {
            CONST = weft_abi::expr::CONST,
            X = weft_abi::expr::X,
            Z = weft_abi::expr::Z,
            FIELD = weft_abi::expr::FIELD,
            ADD = weft_abi::expr::ADD,
            SUB = weft_abi::expr::SUB,
            MUL = weft_abi::expr::MUL,
            DIV = weft_abi::expr::DIV,
            REM = weft_abi::expr::REM,
            MIN = weft_abi::expr::MIN,
            MAX = weft_abi::expr::MAX,
            ABS = weft_abi::expr::ABS,
            RAMP = weft_abi::expr::RAMP,
            NOISE = weft_abi::expr::NOISE,
            SITE = weft_abi::expr::SITE,
            ERODE = weft_abi::expr::ERODE,
        }
    }

    /// The noise seeds the description carries from `d::SEEDS` on, the shader's `S_<name>`:
    /// made from the salts the CPU uses.
    /// The last three are the standard fields' own noise, which distant terrain's thinning masks
    /// read (`continent()`, `temperature()`, `humidity()`) where the terrain's fields may be pruned.
    pub const SEEDS: [(&str, u64); 8] = [
        ("C1", salt::CAVE_A),
        ("C2", salt::CAVE_B),
        ("C3", salt::CAVERN),
        ("C4", salt::CAVERN_ROOF),
        ("LAKE", salt::LAVA),
        ("CONT", salt::CONTINENT),
        ("TEMP", salt::TEMPERATURE),
        ("HUM", salt::HUMIDITY),
    ];

    /// What goes in front of `terrain.wgsl`: the constants, the seeds' indices, the bindings
    /// and the push constants.
    pub fn prelude() -> String {
        let mut s = wgsl();
        s.push_str(&format!(
            "const ONE: i32 = {};
",
            weft_noise::fixed::ONE
        ));
        for (i, (name, _)) in SEEDS.iter().enumerate() {
            s.push_str(&format!(
                "const S_{name}: u32 = {i}u;
"
            ));
        }
        s.push_str(concat!(
            "// The description (`terrain_gpu::describe`).
",
            "@group(1) @binding(0) var<storage, read> desc: array<i32>;
",
            "// Per cube: x, y, z, unused.
",
            "@group(1) @binding(1) var<storage, read> jobs: array<i32>;
",
            "// Per cube `WORDS_OUT` words (`OUT_*`); per distant terrain tile its samples.
",
            "@group(1) @binding(2) var<storage, read_write> outp: array<u32>;
",
            "// chiacraft (far-slab): per far tile made this frame its height range (`lod_far`).
",
            "@group(1) @binding(3) var<storage, read_write> far_range: array<i32>;
",
            "struct Params {
    cubes: u32,
    custom: u32,
    land: u32,
}
",
            "var<immediate> params: Params;
",
        ));
        s
    }

    /// The bindings `prelude` declares, in order.
    pub mod binding {
        pub const DESC: u32 = 0;
        pub const JOBS: u32 = 1;
        pub const OUT: u32 = 2;
        /// chiacraft (far-slab, 12-07): the far tiles' height ranges, read back (`far_lod`).
        pub const RANGE: u32 = 3;
    }
}

/// A unit cube's faces (-X +X -Y +Y -Z +Z), four corners each counter-clockwise seen from
/// outside: bottom-left, bottom-right, top-right, top-left in texture space. The shaders get it
/// as `CORNERS`.
pub const CORNERS: [[[i32; 3]; 4]; 6] = weft_abi::FACE_CORNERS;

/// A block face record (`face`): (x, y, z) in the cube, `ao` 2 bits per corner, `light` per
/// corner (`corner_light`).
#[inline]
pub fn face_record(pos: [i32; 3], dir: u32, ao: u32, tint: u32, turn: u32, tex: u32, biome: u32, light: [u32; 4]) -> [u32; 4] {
    let w0 = pos[0] as u32
        | (pos[1] as u32) << face::Y_SHIFT
        | (pos[2] as u32) << face::Z_SHIFT
        | dir << face::DIR_SHIFT
        | ao << face::AO_SHIFT
        | tint << face::TINT_SHIFT
        | (turn & face::TURN_MASK) << face::TURN_SHIFT;
    [w0, tex | biome << face::BIOME_SHIFT, light[0] | light[1] << face::CORNER_SHIFT, light[2] | light[3] << face::CORNER_SHIFT]
}

/// The direction of a face record.
#[inline]
pub fn face_dir(f: &[u32; 4]) -> usize {
    ((f[0] >> face::DIR_SHIFT) & face::DIR_MASK) as usize
}

/// Corner light of a face or quad from a cell's light (8 bits per channel), 0..15 each.
#[inline]
pub fn corner_light(channels: [u32; 4]) -> u32 {
    channels
        .iter()
        .enumerate()
        .fold(0, |w, (i, &c)| w | c.min(face::LIGHT_MASK) << (i * 4))
}

/// A quad corner (`quad`), in blocks from the cube's corner.
#[inline]
pub fn quad_pos(p: [f32; 3]) -> u32 {
    let e = |v: f32| ((v * quad::POS_SCALE as f32).round() as i32 + quad::POS_OFFSET as i32).clamp(0, quad::POS_MASK as i32) as u32;
    e(p[0]) | e(p[1]) << quad::POS_BITS | e(p[2]) << (2 * quad::POS_BITS)
}

/// Where the middle of a quad is, in half position units from the cube's corner, whatever else is on its
/// corners' words.
pub fn quad_middle(q: &[u32; 8]) -> [i32; 3] {
    let at = |w: u32, axis: u32| ((w >> (axis * quad::POS_BITS)) & quad::POS_MASK) as i32 - quad::POS_OFFSET as i32;
    std::array::from_fn(|a| at(q[0], a as u32) + at(q[2], a as u32))
}

/// A quad's uv word, and what goes on top of each of its corners' words: `uv` (u0, v0, u1, v1, 16
/// across a texture), tint kind and flags.
#[inline]
pub fn ui_strip_record(frame: u32, next: u32, count: u32) -> u32 {
    frame.min(ui_strip::MASK) | next.min(ui_strip::MASK) << ui_strip::BITS | count << ui_strip::COUNT_SHIFT
}

pub fn quad_uv(uv: [f32; 4], tint: u32) -> (u32, [u32; 4]) {
    let e = uv.map(|v| ((v * 8.0).round() as i32).clamp(0, (quad::UV_MASK as i32 + 1) * 8 - 1) as u32);
    let [whole, fine] = [e.map(|v| v >> quad::UV_FINE_BITS), e.map(|v| v & ((1 << quad::UV_FINE_BITS) - 1))];
    let fine = fine[0] | fine[1] << quad::UV_FINE_BITS | fine[2] << (2 * quad::UV_FINE_BITS) | fine[3] << (3 * quad::UV_FINE_BITS);
    let word = whole[0]
        | whole[1] << quad::UV_BITS
        | whole[2] << (2 * quad::UV_BITS)
        | whole[3] << (3 * quad::UV_BITS)
        | (fine >> 8) << quad::UV_FINE_HIGH_SHIFT
        | tint << quad::TINT_SHIFT;
    (word, std::array::from_fn(|i| ((fine >> (2 * i)) & 3) << quad::UV_FINE_LOW_SHIFT))
}

/// A distant terrain record (`lod_face`): the `dir` face of a box at `pos` in the tile, `size`
/// blocks (1 to a whole tile across), lit by sky light `sky` and block light `light` (0..15 a
/// channel).
#[inline]
#[allow(clippy::too_many_arguments)]
pub fn lod_record(dir: u32, pos: [i32; 3], size: [i32; 3], tex: u32, tint: u32, biome: u32, sky: u8, light: [u8; 3]) -> [u32; 4] {
    use lod_face as l;
    let (h, wide) = (l::HALF_SHIFT, (1 << l::SIZE_BITS) - 1);
    let [r, g, b] = light.map(|c| c.min(15) as u32 / 2);
    let across = |v: i32| (v.max(1) as u32 - 1).min(wide);
    [
        (pos[0] as u32 & lod_face::POS_MASK)
            | (pos[2] as u32 & lod_face::POS_MASK) << l::Z_SHIFT
            | dir << l::DIR_SHIFT
            | tint << l::TINT_SHIFT
            | (sky.min(15) as u32 / 2) << l::SKY_SHIFT,
        tex | biome << face::BIOME_SHIFT,
        (pos[1] as u32 & l::HALF_MASK) | (size[1].max(0) as u32).min(l::HEIGHT_MASK) << h | (r | g << 3) << l::LIGHT_RG_SHIFT,
        across(size[0]) | across(size[2]) << l::DEPTH_SHIFT | b << l::LIGHT_B_SHIFT,
    ]
}

/// Fade (-1..1, or 2 for solid) and the horizontal scale exponent of a LOD draw.
pub fn lod_draw_data(level: u32, fade: f32) -> i32 {
    let fade = (((fade.clamp(-1.0, 2.0) + 1.0) / 3.0) * lod_draw::FADE_MASK as f32).round() as u32;
    ((level.saturating_sub(lod_draw::PACKED_LEVEL) << lod_draw::SCALE_SHIFT) | ((level == 1) as u32) << lod_draw::FINE_SHIFT | fade) as i32
}

/// chiacraft (masked parent): `lod_draw_data` of a parent drawing only quadrants `quads` (bit x + 2 z) of itself.
pub fn lod_masked_data(level: u32, fade: f32, quads: u8) -> i32 {
    let base = lod_draw_data(level, fade) as u32;
    (base
        | 1 << lod_draw::MASKED_SHIFT
        | (u32::from(quads) & lod_draw::QUADS_MASK) << lod_draw::QUADS_SHIFT
        | (level & lod_draw::MASK_LEVEL_MASK) << lod_draw::MASK_LEVEL_SHIFT) as i32
}

pub fn lod_set_cover_pattern(r: &mut [u32; 4], tex: u16) {
    use lod_face as l;
    let tex = u32::from(tex);
    r[2] = (r[2] & !(l::PATTERN_MID_MASK << l::LIGHT_RG_SHIFT)) | (((tex >> 8) & l::PATTERN_MID_MASK) << l::LIGHT_RG_SHIFT);
    r[3] = (r[3] & !((0xff << l::PATTERN_LOW_SHIFT) | (7 << l::LIGHT_B_SHIFT)))
        | ((tex & 255) << l::PATTERN_LOW_SHIFT)
        | ((tex >> 14) << l::LIGHT_B_SHIFT);
}

pub fn lod_cover_pattern(r: &[u32; 4]) -> Option<u32> {
    use lod_face as l;
    // chiacraft: not a merged cell of leaves (world.wgsl `cell_leaves`).
    let leaves = matches!((r[0] >> l::TINT_SHIFT) & tint::MASK, l::FILLED_LEAVES | l::TABLE_LEAVES);
    (r[3] & (1 << l::COVER_SHIFT) != 0 && r[0] & (1 << l::PARTIAL_SHIFT) == 0 && face_dir_lod(r[0]) != 3 && !leaves).then(|| {
        (r[3] >> l::PATTERN_LOW_SHIFT)
            | (((r[2] >> l::LIGHT_RG_SHIFT) & l::PATTERN_MID_MASK) << 8)
            | (((r[3] >> l::LIGHT_B_SHIFT) & l::PATTERN_HIGH_MASK) << 14)
    })
}

pub fn lod_color_gain(gain: [f32; 3]) -> u16 {
    let pack = |x: f32, max: f32| ((x / lod_face::COVER_GAIN as f32).clamp(0.0, 1.0) * max).round() as u16;
    pack(gain[0], 31.0) << 11 | pack(gain[1], 63.0) << 5 | pack(gain[2], 31.0)
}

/// chiacraft (lod-ab step 2b, `core:lod_leaf_table`): a far leaf box's (`lod_face::FILLED_LEAVES`)
/// word-1 slot as its biome and tint kind, not a colour: the shader tints it from the live biome
/// table as the cubes are (`mc_leaf_colours`, the seasons), where a baked colour was the content's
/// own muted one. Kind 0: untinted. Ten bits of biome (1023), six of kind (63; the game has 6).
pub fn lod_leaf_table(biome: u16, kind: u8) -> u16 {
    debug_assert!(biome < 1024 && kind < 64, "far leaf table: biome {biome} or tint kind {kind} too large");
    biome.min(1023) | u16::from(kind.min(63)) << 10
}

/// chiacraft (far-water-match, 12-08, `core:far_water_blend`): a far sea top's other biome (7 bits)
/// and its corners' shares (`corners`, 2 bits a corner, x + 2 z): the biome and corner bits 6-7 in
/// its block light bits (as a floor face keeps its biome there, `lod_set_floor`), corner bits 3-5
/// in its sky light bits (a sea top is under the open sky: `vs_lod` reads it as full); bits 0-2 are
/// in the AO byte (0x80 | bits << 4 | depth, `lod.rs`). `vs_lod` mixes the two biomes' water tints
/// by k/3 at each corner.
pub fn lod_set_water_blend(r: &mut [u32; 4], other: u32, corners: u32) {
    use lod_face as l;
    r[0] = (r[0] & !(7 << l::SKY_SHIFT)) | (((corners >> 3) & 7) << l::SKY_SHIFT);
    r[2] = (r[2] & !(63 << l::LIGHT_RG_SHIFT)) | ((other & 63) << l::LIGHT_RG_SHIFT);
    r[3] = (r[3] & !(7 << l::LIGHT_B_SHIFT)) | ((((other >> 6) & 1) | ((corners >> 6) & 3) << 1) << l::LIGHT_B_SHIFT);
}

pub fn lod_set_gain(r: &mut [u32; 4], gain: u16) {
    r[0] &= !(tint::MASK << lod_face::TINT_SHIFT);
    r[1] = (r[1] & face::TEX_MASK) | (u32::from(gain) << face::BIOME_SHIFT);
    r[3] |= 1 << lod_face::COVER_SHIFT;
}

/// chiacraft (forest-floor, 12-07): `r`, a far top face, with floor patches (`lod_face::FLOOR`):
/// `gain` the floor's colour over the ground texture's (RGB565, `lod_color_gain`), `level` its
/// share in 1..=`FLOOR_LEVELS`, `biome` (under 256) and `grass` (the ground tinted as kind 1).
pub fn lod_set_floor(r: &mut [u32; 4], gain: u16, level: u32, biome: u32, grass: bool) {
    use lod_face as l;
    debug_assert!(biome < 256 && (1..=l::FLOOR_LEVELS).contains(&level));
    lod_set_gain(r, gain);
    r[0] |= (l::FLOOR + level - 1) << l::TINT_SHIFT;
    let bits = (biome & 255) | (grass as u32) << 8;
    r[2] = (r[2] & !(63 << l::LIGHT_RG_SHIFT)) | (bits & 63) << l::LIGHT_RG_SHIFT;
    r[3] = (r[3] & !(7 << l::LIGHT_B_SHIFT)) | (bits >> 6) << l::LIGHT_B_SHIFT;
}

fn face_dir_lod(word: u32) -> u32 {
    (word >> lod_face::DIR_SHIFT) & face::DIR_MASK
}

/// `r` (a one-block record) as the part of its block from `min` to `max` in 1/16; `extrude`: up
/// the whole height it was given.
#[inline]
pub fn lod_box(mut r: [u32; 4], min: [u32; 3], max: [u32; 3], extrude: bool) -> [u32; 4] {
    use lod_face as l;
    r[0] = r[0] & !(1 << l::EXTRUDE_SHIFT) | 1 << l::PARTIAL_SHIFT | (extrude as u32) << l::EXTRUDE_SHIFT;
    if !extrude {
        r[2] = r[2] & !(l::HEIGHT_MASK << l::HALF_SHIFT) | (min[1] | max[1] << 5) << l::HALF_SHIFT;
    }
    let keep = r[3] & (7 << l::LIGHT_B_SHIFT | 0xFF << 24);
    let lo = |v: u32| v.min(15);
    let hi = |v: u32, low: u32| v.clamp(low + 1, 16) - 1;
    debug_assert!(min[0] < max[0] && min[2] < max[2] && max[0] <= 16 && max[2] <= 16, "box edges {min:?} {max:?}");
    r[3] = keep | lo(min[0]) | hi(max[0], lo(min[0])) << 4 | lo(min[2]) << 8 | hi(max[2], lo(min[2])) << 12;
    r
}

/// A far plant's record (`r` one block): its box from `min` to `max` in 1/16, its x and z pairs
/// the ends of its plane (5 bits each, in any order), not a box's edges as `lod_box` packs them.
#[inline]
pub fn lod_plant_box(r: [u32; 4], min: [u32; 3], max: [u32; 3]) -> [u32; 4] {
    use lod_face as l;
    let mut r = lod_box(r, [0; 3], [16; 3], false);
    r[2] = r[2] & !(l::HEIGHT_MASK << l::HALF_SHIFT) | (min[1] | max[1] << 5) << l::HALF_SHIFT;
    let keep = r[3] & (7 << l::LIGHT_B_SHIFT | 0xFF << 24);
    r[3] = keep | min[0] | max[0] << 5 | min[2] << 10 | max[2] << 15;
    r
}

/// The cells `r` (a `lod_box` record) runs on along its row past its own, and that axis (0 x, 2 z).
#[inline]
pub fn lod_box_run(r: &[u32; 4]) -> (u32, usize) {
    use lod_face as l;
    ((r[3] >> l::BOX_RUN_SHIFT) & l::BOX_RUN_MASK, if face_dir_lod(r[0]) <= 1 { 2 } else { 0 })
}

/// The WGSL side of the records above: `CORNERS` and their decoders.
fn records() -> String {
    let corners: Vec<String> = CORNERS
        .iter()
        .flatten()
        .map(|c| format!("vec3({:.1}, {:.1}, {:.1})", c[0] as f32, c[1] as f32, c[2] as f32))
        .collect();
    let mut s = format!("var<private> CORNERS: array<vec3<f32>, 24> = array<vec3<f32>, 24>({});\n", corners.join(", "));
    let dirs: Vec<String> = weft_abi::FACE_DIRS
        .iter()
        .map(|d| format!("vec3({:.1}, {:.1}, {:.1})", d[0] as f32, d[1] as f32, d[2] as f32))
        .collect();
    s.push_str(&format!("var<private> FACE_DIRS: array<vec3<f32>, 6> = array<vec3<f32>, 6>({});\n", dirs.join(", ")));
    s.push_str(concat!(
        "fn face_pos(w0: u32) -> vec3<f32> {\n",
        "    return vec3<f32>(f32(w0 & FACE_POS_MASK), f32((w0 >> FACE_Y_SHIFT) & FACE_POS_MASK), f32((w0 >> FACE_Z_SHIFT) & FACE_POS_MASK));\n",
        "}\n",
        "fn face_dir(w0: u32) -> u32 {\n    return (w0 >> FACE_DIR_SHIFT) & FACE_DIR_MASK;\n}\n",
        "// AO per corner, 0 darkest to 3 none.\n",
        "fn face_ao(w0: u32) -> vec4<u32> {\n",
        "    let ao = w0 >> FACE_AO_SHIFT;\n",
        "    return vec4<u32>(ao & FACE_AO_MASK, (ao >> 2u) & FACE_AO_MASK, (ao >> 4u) & FACE_AO_MASK, (ao >> 6u) & FACE_AO_MASK);\n",
        "}\n",
        "// Corner `c`'s light from a record's two light words, the channels 0..1.\n",
        "fn corner_light(lo: u32, hi: u32, c: u32) -> vec4<f32> {\n",
        "    let l = (select(lo, hi, c >= 2u) >> ((c & 1u) * FACE_CORNER_SHIFT)) & 65535u;\n",
        "    return vec4<f32>(f32(l & FACE_LIGHT_MASK), f32((l >> 4u) & FACE_LIGHT_MASK), f32((l >> 8u) & FACE_LIGHT_MASK), f32((l >> 12u) & FACE_LIGHT_MASK)) / 15.0;\n",
        "}\n",
        "fn quad_pos(w: u32) -> vec3<f32> {\n",
        "    let p = vec3<u32>(w, w >> QUAD_POS_BITS, w >> (2u * QUAD_POS_BITS)) & vec3(QUAD_POS_MASK);\n",
        "    return (vec3<f32>(p) - f32(QUAD_POS_OFFSET)) / f32(QUAD_POS_SCALE);\n",
        "}\n",
        "// u0, v0, u1, v1, in whole 1/16ths of a texture.\n",
        "fn quad_uv(w: u32) -> vec4<f32> {\n",
        "    let b = QUAD_UV_BITS;\n",
        "    return vec4<f32>(vec4<u32>(w, w >> b, w >> (2u * b), w >> (3u * b)) & vec4(QUAD_UV_MASK)) / 16.0;\n",
        "}\n",
        "// The same to the 1/8th, from the uv word and the four corners' words.\n",
        "fn quad_uv_fine(w: u32, c0: u32, c1: u32, c2: u32, c3: u32) -> vec4<f32> {\n",
        "    let s = QUAD_UV_FINE_LOW_SHIFT;\n",
        "    let f = (c0 >> s) | (c1 >> s) << 2u | (c2 >> s) << 4u | (c3 >> s) << 6u | ((w >> QUAD_UV_FINE_HIGH_SHIFT) & 15u) << 8u;\n",
        "    let b = QUAD_UV_FINE_BITS;\n",
        "    let fine = vec4<u32>(f, f >> b, f >> (2u * b), f >> (3u * b)) & vec4(7u);\n",
        "    return quad_uv(w) + vec4<f32>(fine) / (8.0 * 16.0);\n",
        "}\n",
        "fn lod_pos(w0: u32, w2: u32) -> vec3<f32> {\n",
        "    return vec3<f32>(f32(w0 & LOD_FACE_POS_MASK), f32(bitcast<i32>(w2 << LOD_FACE_HALF_SHIFT) >> LOD_FACE_HALF_SHIFT), f32((w0 >> LOD_FACE_Z_SHIFT) & LOD_FACE_POS_MASK));\n",
        "}\n",
        "fn lod_corner(w0: u32, w2: u32, w3: u32, corner: vec3<f32>) -> vec3<f32> {\n",
        "    let height = f32((w2 >> LOD_FACE_HALF_SHIFT) & LOD_FACE_HEIGHT_MASK);\n",
        "    if (w0 >> LOD_FACE_PARTIAL_SHIFT) == 0u {\n",
        "        let s = (1u << LOD_FACE_SIZE_BITS) - 1u;\n",
        "        return corner * vec3<f32>(f32((w3 & s) + 1u), height, f32(((w3 >> LOD_FACE_DEPTH_SHIFT) & s) + 1u));\n",
        "    }\n",
        "    var e = vec4<f32>((vec4<u32>(w3, w3 >> 4u, w3 >> 8u, w3 >> 12u) & vec4(LOD_FACE_BOX_EDGE_MASK)) + vec4(0u, 1u, 0u, 1u)) / 16.0;\n",
        "    let run = f32((w3 >> LOD_FACE_BOX_RUN_SHIFT) & LOD_FACE_BOX_RUN_MASK);\n",
        "    if lod_dir(w0) <= 1u {\n        e.w += run;\n    } else {\n        e.y += run;\n    }\n",
        "    var y = vec2<f32>(vec2<u32>(w2 >> LOD_FACE_HALF_SHIFT, w2 >> (LOD_FACE_HALF_SHIFT + 5u)) & vec2(LOD_FACE_EDGE_MASK)) / 16.0;\n",
        "    if ((w0 >> LOD_FACE_EXTRUDE_SHIFT) & 1u) != 0u {\n",
        "        y = vec2<f32>(0.0, height);\n",
        "    }\n",
        "    let mn = vec3<f32>(e.x, y.x, e.z);\n",
        "    return mn + corner * (vec3<f32>(e.y, y.y, e.w) - mn);\n",
        "}\n",
        "// Sky and block light, 0..1.\n",
        "fn lod_light(w0: u32, w2: u32, w3: u32) -> vec4<f32> {\n",
        "    let rg = w2 >> LOD_FACE_LIGHT_RG_SHIFT;\n",
        "    let b = (w3 >> LOD_FACE_LIGHT_B_SHIFT) & 7u;\n",
        "    let sky = (w0 >> LOD_FACE_SKY_SHIFT) & 7u;\n",
        "    return vec4<f32>(select(f32(sky) * 2.0 / 15.0, 1.0, sky == 7u), vec3<f32>(f32(rg & 7u), f32((rg >> 3u) & 7u), f32(b)) * 2.0 / 15.0);\n",
        "}\n",
        "fn lod_ao(w3: u32) -> vec4<u32> {\n",
        "    let a = w3 >> 24u;\n",
        "    return vec4<u32>(a & 3u, (a >> 2u) & 3u, (a >> 4u) & 3u, (a >> 6u) & 3u);\n",
        "}\n",
        "fn lod_dir(w0: u32) -> u32 {\n    return (w0 >> LOD_FACE_DIR_SHIFT) & FACE_DIR_MASK;\n}\n",
        "fn lod_tint(w0: u32) -> u32 {\n    return (w0 >> LOD_FACE_TINT_SHIFT) & TINT_MASK;\n}\n",
    ));
    s
}

/// A host-visible buffer per frame in flight (`slots`), holding at least `needed` elements of
/// `stride` bytes; a slot too small is replaced by one grown to the next power of two.
pub fn frame_buffer(
    gpu: &mut dyn weft_render::Backend,
    slots: &mut Vec<(weft_render::BufferId, u32)>,
    slot: usize,
    needed: u32,
    stride: u64,
    usage: u32,
    label: &str,
) -> weft_render::BufferId {
    use weft_render::usage::HOST;
    while slots.len() < gpu.frames_in_flight() {
        slots.push((gpu.create_buffer(stride * 1024, usage | HOST, label), 1024));
    }
    if slots[slot].1 < needed {
        gpu.destroy_buffer(slots[slot].0);
        let cap = needed.next_power_of_two();
        slots[slot] = (gpu.create_buffer(stride * cap as u64, usage | HOST, label), cap);
    }
    slots[slot].0
}

/// WGSL spelling of a field type.
pub trait Wgsl {
    const TY: &'static str;
    /// Alignment and size in a WGSL storage buffer.
    const LAYOUT: (usize, usize);
}

macro_rules! wgsl_types {
    ($($t:ty => $s:literal, $a:literal, $n:expr),* $(,)?) => { $(impl Wgsl for $t { const TY: &'static str = $s; const LAYOUT: (usize, usize) = ($a, $n); })* };
}
wgsl_types! {
    f32 => "f32", 4, 4, u32 => "u32", 4, 4, i32 => "i32", 4, 4,
    [f32; 2] => "vec2<f32>", 8, 8, [f32; 3] => "vec3<f32>", 16, 12, [f32; 4] => "vec4<f32>", 16, 16,
    [u32; 4] => "vec4<u32>", 16, 16, [i32; 4] => "vec4<i32>", 16, 16,
    [[f32; 4]; 3] => "array<vec4<f32>, 3>", 16, 48, [[f32; 4]; 4] => "mat4x4<f32>", 16, 64, [[f32; 4]; 6] => "array<vec4<f32>, 6>", 16, 96, [[f32; 4]; 8] => "array<vec4<f32>, 8>", 16, 128, [[f32; 4]; 12] => "array<vec4<f32>, 12>", 16, 192, [[f32; 4]; 16] => "array<vec4<f32>, 16>", 16, 256, [[f32; 4]; 20] => "array<vec4<f32>, 20>", 16, 320, [[f32; 4]; 24] => "array<vec4<f32>, 24>", 16, 384, [[f32; 4]; 32] => "array<vec4<f32>, 32>", 16, 512, [[f32; 4]; 48] => "array<vec4<f32>, 48>", 16, 768,
    GpuSky => "Sky", 16, core::mem::size_of::<GpuSky>(),
}

/// The pack's option values, four to a row (`Scene::options`): its own type, as `Default` stops at
/// arrays of 32.
#[repr(transparent)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct PackOptions(pub [[f32; 4]; crate::packs::MAX_OPTIONS / 4]);

impl Default for PackOptions {
    fn default() -> Self {
        Self([[0.0; 4]; crate::packs::MAX_OPTIONS / 4])
    }
}

impl Wgsl for PackOptions {
    const TY: &'static str = <[[f32; 4]; crate::packs::MAX_OPTIONS / 4] as Wgsl>::TY;
    const LAYOUT: (usize, usize) = <[[f32; 4]; crate::packs::MAX_OPTIONS / 4] as Wgsl>::LAYOUT;
}

/// Declares a GPU buffer struct: the Rust type and, from the same fields, its WGSL text
/// (`wgsl()`), under the WGSL name given after `as`.
macro_rules! gpu_struct {
    ($(#[$m:meta])* pub struct $name:ident as $wgsl:literal { $($(#[$fm:meta])* pub $f:ident: $t:ty),* $(,)? }) => {
        $(#[$m])*
        #[repr(C)]
        #[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
        pub struct $name { $($(#[$fm])* pub $f: $t),* }

        // The shader reads every field where Rust puts it, and arrays of it by the same stride.
        const _: () = {
            let (mut off, mut align) = (0usize, 4usize);
            $(
                let (a, n) = <$t as Wgsl>::LAYOUT;
                off = off.div_ceil(a) * a;
                assert!(off == core::mem::offset_of!($name, $f), concat!(stringify!($name), ".", stringify!($f), " sits elsewhere in WGSL"));
                off += n;
                if a > align {
                    align = a;
                }
            )*
            assert!(off.div_ceil(align) * align == core::mem::size_of::<$name>(), concat!(stringify!($name), " has another size in WGSL: pad it"));
        };

        impl $name {
            pub fn wgsl() -> String {
                let mut s = format!("struct {} {{\n", $wgsl);
                $(s.push_str(&format!("    {}: {},\n", stringify!($f), <$t as Wgsl>::TY));)*
                s.push_str("}\n");
                s
            }
        }
    };
}

gpu_struct! {
    /// What every world pass sees of the frame: camera, fog, light, time. One buffer a frame
    /// for the world, entities, models and particles; the hand and the inventory figure have
    /// their own camera.
    pub struct Scene as "Scene" {
        pub view_proj: [[f32; 4]; 4],
        /// Its inverse: from the screen back to camera-relative positions (screen effects).
        pub inv_view_proj: [[f32; 4]; 4],
        /// Camera right and up in world space (particle billboards).
        pub right: [f32; 4],
        pub up: [f32; 4],
        /// Linear rgb; w how hard it rains, 0..1 (shader packs).
        pub fog_color: [f32; 4],
        /// x fog start, y fog end, z daylight 0..1, w seconds (shader effects).
        pub params: [f32; 4],
        /// x resolved linear ambient light, y the Brightness setting 0 (moody) .. 1
        /// (bright), z game ticks with the fraction of the current one (animated textures;
        /// wraps every 2^20), w how much the player sees as if all were lit (night vision).
        pub light: [f32; 4],
        /// xyz toward the sun (unit), w how far it is above the horizon (0 under it or in a
        /// dimension without sky light). For shader packs' shadows; follows the day, whatever
        /// bodies mods put in the sky.
        pub sun: [f32; 4],
        /// x and y the wind where the player is along the world's x and z (m/s, the way it
        /// blows), z how foggy it is there (0..1), w how hard it thunders (0..1); from a mod's
        /// weather (`set_air`), still and clear without one. For shader packs.
        pub weather: [f32; 4],
        /// The camera in the world: x and z wrapped every 8192 blocks (enough for noise to tile
        /// unseen), y as it is; w the moon's light by its phase (1 full, 0 new: vanilla's eight,
        /// the phase the sky's moon shows). For shader packs.
        pub eye: [f32; 4],
        /// Where the player is: x snow lying on the ground (0..1), y how much of what falls is
        /// snow, z how much dust blows (0..1), w how strong an aurora is on clear nights (0..1);
        /// from a mod's weather (`set_air`). For shader packs.
        pub ground: [f32; 4],
        /// From camera-relative positions to the shadow map's clip space (`sun_shadows` packs):
        /// x and y -1..1 across the map (texel row 0 at y -1), z reverse depth along the light.
        pub shadow_view_proj: [[f32; 4]; 4],
        /// x the shadow map's bindless index, y its size in texels, z 1 while it holds this
        /// frame's shadows (0: none, fall back), w the blocks a texel covers.
        pub shadow: [f32; 4],
        /// The near cascade's tint maps (Bliss's coloured translucent shadows): x the light the
        /// nearest see-through block lets through (rgb, white where none)'s bindless index + 1 (0:
        /// none), y that block's depth map's index (reverse depth, as `shadow`), z their size.
        pub shadow_tint: [f32; 4],
        /// The world as it was before what is seen through it was drawn (`water_behind` packs):
        /// x its color's bindless index, y its depth's, z 1 while they hold this frame's (0: none),
        /// w (chiacraft) bits: 1 vanilla 1.21.1's terrain fog (`Client::vanilla_fog`), 2 the plain look
        /// with no shader pack (`api::plain`: no rain veil), 4 Minecraft 1.21.1's lightmap (`--mc-121`,
        /// `common.wgsl` `lightmap_121`).
        /// Only what is drawn after (water, glass) may read them.
        pub behind: [f32; 4],
        /// The far shadow cascade, as `shadow_view_proj` and `shadow` for the near one: coarser,
        /// 400 blocks to each side, where the near one ends.
        pub shadow_far_view_proj: [[f32; 4]; 4],
        pub shadow_far: [f32; 4],
        /// The sky's cloud layer, for packs' cloud shadows: x its picture's bindless index + 1 (0:
        /// no clouds), y the blocks a picture cell covers, z its underside's height over the camera
        /// (blocks), w how much of the picture's gaps the weather fills (0..1, a hash per cell
        /// decides which).
        pub clouds: [f32; 4],
        /// Where the camera is under it: x and z (in `xy`) its place in its cell, 0..1, and the
        /// cell in the picture (`zw`), as the sky's cloud pass reads them.
        pub cloud_cells: [f32; 4],
        /// xyz toward the moon where the sky draws it (it lags the day by its phase: up all night
        /// when full, only by day when new), w the light it gives: its phase times how high it
        /// stands, 0 below the horizon. For packs' night light and moon shadows.
        pub moon: [f32; 4],
        /// The values of the settings the pack names in its `pack.cfg` (`options = a, b, ...`),
        /// `packs::MAX_OPTIONS` (192) at most (96 until its material maps and RTX parity, 16 before chiacraft's fantasy settings, 32 until its leaf light, 48 until its
        /// Bliss-match settings, 64 until its shadow reach, 80 until its screen-space shade), four to a row in that order (`packs::pack_options`); 0 for one
        /// not found.
        pub options: PackOptions,
        /// The light the player holds (a torch, a lantern), for packs' dynamic light: xyz where it
        /// is (camera relative, by the hand), w unused.
        pub hand: [f32; 4],
        /// Its light per channel (r, g, b) as block light levels 0..1 (a torch 14/15); zeros
        /// when what is held gives none. It falls off like block light, a level a block.
        pub hand_light: [f32; 4],
        /// Where the player is: x how closed a forest's canopy is (0 open sky to 1 a rainforest's;
        /// a mod's air, `air_flags::CANOPY_SHIFT`), for packs' light under the leaves; y how wet
        /// the ground is, 0..1: it follows what falls up and dries over minutes after (a mod's air
        /// says how fast, `air_flags::DRYING_SHIFT`); z how far puddles have grown, 0..1: over
        /// about ten minutes of rain, drying three times slower than the ground after; w where rain
        /// turns to snow up a mountain, blocks above the sea (a mod's air,
        /// `air_flags::SNOWLINE_SHIFT`; 400 for none).
        pub canopy: [f32; 4],
        /// Soft clouds (always on, with a pack whose sky has `fs_cloud_trace` and
        /// `fs_cloud_resolve`; chiacraft): x the bindless index + 1 of this frame's clouds, traced
        /// at a quarter of the pixels each way and blended over frames, which `fs_clouds` draws
        /// from (0: off, the blocky clouds); y the index + 1 of last frame's, the history
        /// `fs_cloud_resolve` blends into; z the bindless index of the noise volume
        /// (`soft_clouds::noise_atlas`: 64 slices of 64², eight to a row, each in a 66² cell with
        /// a wrapped border, so a linear sample within a cell tiles); w how many frames the history
        /// holds (0: none yet, take this frame's alone).
        pub soft_clouds: [f32; 4],
        /// Last frame's `view_proj` (camera relative then), for reprojecting the clouds.
        pub prev_view_proj: [[f32; 4]; 4],
        /// xyz: where last frame's camera stands from this one's, less how far the wind carried
        /// the clouds since (blocks): a cloud at camera-relative `p` now stood at `p + xyz` from
        /// last frame's camera. w: the frame's number (for the trace's jitter).
        pub cloud_moved: [f32; 4],
        /// What happens in the sky (chiacraft, a mod's `set_sky_event`): x the kind
        /// (`weft_abi::sky_event`: 0 none, 1 blood moon, 2 meteors, 3 fireball, 4 aurora storm),
        /// y how strongly (0..1), z seconds since it began; w the world's ticks within its last
        /// 100 days (time of day + (day mod 100) x 24000, with the fraction): Bliss's cloud clock,
        /// which the shaders' tick count (`light.z`, mod 2^20) cannot give.
        pub sky_event: [f32; 4],
        /// What falls from the sky (a mod's `sky_landing`): xyz where it lands (camera relative),
        /// w seconds until it does (negative after; -1e6 when nothing falls).
        pub sky_landing: [f32; 4],
        /// What the pack's look works out once a frame (`client::frame_look`, a pack whose sky
        /// has `fs_frame_look`; chiacraft): x the bindless index + 1 of its row of texels (0:
        /// none this frame, each shader works them out itself); y the sky light where the eye is,
        /// 0..1, eased over a couple of seconds (for packs' light from the open sky in caves, as
        /// Iris's `eyeBrightnessSmooth`); z 1 when its pass was drawn with the soft clouds' sky
        /// entry (their `instance_index`), else 0; w the bindless index + 1 of the HDR world's
        /// exposure texel the last frame wrote (`post::Post::exposure_last`; g the view's mean), 0
        /// without.
        pub frame_look: [f32; 4],
        /// The last lightning flash where the player is (a weather with `lightning`, chiacraft):
        /// x seconds since it began (1e4 when none yet; real time, not the shaders' clock, which
        /// tests pin), y a random number 0..1 of its own (for where it strikes), z how hard it
        /// thunders now (as `weather.w`), w where the camera faced as it began (radians,
        /// clockwise from -z, as `atan2(forward.x, -forward.z)`), so a pack can aim strikes into
        /// view and keep them put while the player turns. The engine's own flash only brightens the
        /// daylight for 0.15 s; packs draw the bolt and the flicker from this.
        pub lightning: [f32; 4],
        /// How this frame is drawn: x 1 when into the HDR world (`post::hdr`: linear light past 1,
        /// the picture finished in the effects' last pass, so a pack's surfaces leave its tone
        /// curve to that pass); 0 into the screen or a preview. y 1 when the last frame drew the
        /// HDR world's bloom pyramid (`post::bloom`), which the last pass adds, so a pack's own
        /// bloom effect leaves its glow out. z the pixels a mist volume cell covers each way
        /// (`client::froxels`: 8, or 4 at ultra), for a pack that spends more on finer cells. w,
        /// chiacraft: the frame's number, 0 to 63 and round again, for dithers that change each
        /// frame (a temporal blend's history averages them out; without one they shimmer finely).
        pub frame: [f32; 4],
        /// The soft clouds' shadow on the land (`client::cloud_shadow`, with the HDR world; a pack
        /// whose sky has `fs_cloud_shadow`): x the map's bindless index + 1 (0: none this frame), y
        /// its texels each way, z how much the eye is in a cave, 0..1 (no sky light at the eye for
        /// ten seconds, eased; chiacraft, for Bliss's cave fog), w the bindless index + 1 of Bliss's
        /// noise texture in comparison runs (`--bliss-noise <png>`, test only; 0 none).
        pub cloud_shadow: [f32; 4],
        /// The mist's volume (`client::froxels`, `core:froxels`, with a pack whose sky has
        /// `fs_froxel_light` and `fs_froxel_sum`; chiacraft): x the bindless index + 1 of the sums
        /// from the eye (0: none this frame), y the index of each cell's own, zw the cells across
        /// the view; 32 slices deep, eight to a row of the image.
        pub froxels: [f32; 4],
        /// How a world drawn smaller than the screen is scaled up: x `core:upscaler` (0 bilinear, 1
        /// FSR 1's EASU, 2 Snapdragon GSR 1; `world_upscaled` in common.wgsl); y (chiacraft) the bindless
        /// index + 1 of the soft clouds' cover map (`client::cloud_cover`, a pack with `fs_cloud_cover`;
        /// 0 none); z the optional local cloud light volume in the same encoding, w unused.
        pub upscale: [f32; 4],
        /// Ray-traced sun and moon shadows (`core:rt_shadows`, a GPU with ray queries): x 1 when
        /// the world's shader traces them this frame (its prelude then has `rt_sun`; the near shadow
        /// map then holds the models alone, the far one the terrain as before; chiacraft: 2 also path
        /// traced, 3 path traced with `core:pt_plain`, the rest of the frame drawn plain), y a frame count
        /// (to 2^24, for noise that moves every frame), z 1 for soft edges from more rays a pixel
        /// (`core:rt_shadows` 2: `rt_sun_soft`'s `fine`), w 1 when it traces reflections
        /// (`core:rt_reflections`: `rt_hit`; the screen's reflections then step aside).
        pub rt: [f32; 4],
        /// Temporal anti-aliasing (`post::Temporal`, `core:aa`): xy this frame's jitter in NDC
        /// (`view_proj` has it, `taa_prev` not; a clip position's `xy / w - taa.xy` is where it
        /// would be without), z 1 when `taa_prev` holds last frame's camera (0: start anew), w
        /// the shaders' clock (`params.w`) last frame, for what moves by time (the wind).
        pub taa: [f32; 4],
        /// Last frame's `view_proj` without its jitter, taking this frame's camera-relative
        /// positions: where a still point stood on last frame's screen. A shader writing motion
        /// (`@location(1)`, `weft_render::MOTION_FORMAT`) puts a point's position last frame
        /// through it.
        pub taa_prev: [[f32; 4]; 4],
        /// The inverse of `taa_prev` with last frame's jitter in it: a point on last frame's screen
        /// (its clip position and depth as the world drew them, jittered) back to this frame's
        /// camera-relative position. For packs reading last
        /// frame's world (`behind`) while this one's is drawn (chiacraft's screen-space shade).
        pub taa_prev_inv: [[f32; 4]; 4],
        /// A pack's screen-space shade worked out before the world (`client::screen_shade`,
        /// chiacraft's SSAO): x its filtered half-size image's bindless index + 1 (0: none), y the
        /// unfiltered one's index, zw their size. Laid out in last frame's view (`taa_prev`).
        pub screen_shade: [f32; 4],
        /// A pack's sky and clouds over every direction (`client::sky_map`, chiacraft's Bliss
        /// path): x the panorama's bindless index + 1 (0: none), y the bindless index + 1 of the
        /// frame look's parts (`client::frame_look`, a pack with `fs_frame_look_parts`; 0 none),
        /// zw the panorama's size. Longitude across
        /// (atan2(z, x)), the zenith at the top row and the nadir at the bottom.
        pub sky_map: [f32; 4],
        /// What temporal anti-aliasing writes this frame, for the screen effects after it: x the
        /// bindless index + 1 of its count image (r the frames gathered in each pixel, g how far
        /// the pixel moved this frame in pixels: a gathered picture is softer where it moves, and
        /// a pack may sharpen it more there); 0 without. y 1 when the world's pass has the motion
        /// image (`core:aa` 1): shaders skip their motion's work without it. z the motion image's
        /// bindless index + 1 (`post::Post::motion_index`; its w the weather's cover), for the
        /// screen effects after the world; 0 without. w unused.
        pub taa_frame: [f32; 4],
        /// Under the backend's upscaler (DLSS, `post::set_upscaling`): x the texture mip bias, in
        /// levels (NVIDIA's log2(render / output) - 1; 0 without), which a pack's world shader adds
        /// to its block textures' level; y chiacraft: the bindless index + 1 of the path tracer's
        /// diffuse light image as last frame left it (each traced pixel's light / albedo; 0 when
        /// it did not trace), for models, which it does not trace; z unused; w chiacraft's
        /// `core:pass_colour` (`pass_tint`).
        pub dlss: [f32; 4],
        // Upstream Weft's, after chiacraft's (whose shader pack reads the fields above).
        /// x solar sky-light multiplier, yz cloud fog start/end in blocks, w local rain mist.
        pub environment: [f32; 4],
        /// The cloud layer visible this frame, with zero opacity when absent.
        pub cloud: GpuSky,
        /// Width and height of the current depth copy. Zero if using the texture cloud path.
        pub atmosphere_extent: [u32; 4],
        /// xy start and end of the fade from voxel clouds to their projected footprint.
        /// zw world XZ origin of the wrapped eye, for non-periodic atmospheric noise.
        pub cloud_lod: [f32; 4],
        /// Current and previous origins of the world-space cloud cache, in voxel columns.
        pub cloud_cache: [i32; 4],
        /// Cloud cache side, rain cache row width, and whether the depth pyramid is available.
        pub atmosphere_cache: [u32; 4],
        /// Camera position relative to the cover map's horizontal origin, then an enabled flag.
        pub rain_cover: [f32; 4],
        /// Lightning origins relative to the camera, with flash strength in w.
        pub lightning_start: [[f32; 4]; 3],
        /// Channel ends relative to the camera, with w set for ground strikes.
        pub lightning_end: [[f32; 4]; 3],
        // chiacraft's, after upstream's.
        /// The ground's height about the camera (`client::ground_map`, `core:ground_map`): x its
        /// picture's bindless index + 1 (0: none), y the blocks a texel covers, zw the picture's
        /// corner x and z from the camera (blocks). Each texel: rg the top of the ground under the
        /// open sky (leaves left out) + 2048 as 16 bits, high byte first; b 1 over a liquid; a 1
        /// where known.
        pub ground_map: [f32; 4],
        /// Mods' data textures (`client::data_textures`, `Host::reg_data_texture`): per slot its
        /// bindless index + 1, 0 until built (single-channel, R8).
        pub pack_data: [f32; 4],
        /// chiacraft (`core:shadow_mid`, `chiacraft::shadow_mid`): the mid shadow cascade between
        /// the near map and the far one, as `shadow_far_view_proj` and `shadow_far`: 400 blocks to
        /// each side, kept between frames; `shadow_mid` all zeros while off.
        pub shadow_mid_view_proj: [[f32; 4]; 4],
        pub shadow_mid: [f32; 4],
        /// x flickering count at the start, y steady count at the end.
        /// Bit i of z marks a steady source in the nearest five by distance.
        /// w holds four six-bit rain mist occlusion values in distance order.
        /// Zero preserves the original clear path for older packs and engines.
        pub flame_info: [f32; 4],
        /// The flames nearest the camera (blocks whose light is a flame's, `abi::comp::FLAME`, and
        /// warm lights in hand or on bodies), nearest first: xyz the middle of its cell, camera
        /// relative; w its light level (its brightest channel, 1..15) plus, in the fraction, a
        /// number of its own (0..0.96, by its cell), so each flickers on its own.
        pub flames: [[f32; 4]; crate::client::flames::FLAMES],
        /// Local diffuse probes. x is the atlas index + 1 (zero off), yzw the camera-relative
        /// corner of the volume in blocks. See client::radiance and the pack's world shader.
        pub radiance_cascades: [f32; 4],
        /// Local weather texture + 1 (zero when clear), width in blocks (negative for dust or mist only)
        /// and the map corner relative to the eye.
        pub storm_map: [f32; 4],
        /// Min xz, max xz of thunderheads relative to the storm map corner, in blocks.
        pub storm_bounds: [f32; 4],
        /// Integrated wind displacement in x,z, local precipitation, lingering liquid spray.
        pub weather_flow: [f32; 4],
    }
}

gpu_struct! {
    /// One thing drawn in the sky. The first entry is always the gradient, and its `axes` turn a
    /// screen position into a direction for everything that fills the screen.
    pub struct GpuSky as "Sky" {
        /// Columns: its own frame in the world, x toward it (`sky.wgsl`).
        pub axes: [[f32; 4]; 3],
        /// Picture rectangle: u0, v0, u1, v1. Dome: x 1 for a box layout. Glow: x how far along
        /// the sunset it is, 0..1. Stars: x half their size, y the seed.
        pub uv: [f32; 4],
        /// Linear rgb and opacity.
        pub color: [f32; 4],
        /// x bindless picture (`u32::MAX` none), y `sky` kind, z shader slot, w 1 if additive.
        pub ids: [u32; 4],
        /// x half size across (a body's tangent). Overlay: x tiles across, y 1 for the screen's
        /// lower part only, z where its frame starts in the picture. Weather clouds: tile size,
        /// height, base relative to the eye, and forced weather class (clear/rain/thunder).
        pub extra: [f32; 4],
        /// Direct solar light for procedural clouds, linear RGB with a precomputed path scale in w.
        pub cloud_sun: [f32; 4],
    }
}

gpu_struct! {
    /// What only the world shader needs.
    pub struct Globals as "Globals" {
        /// Camera position inside its cube (0..16) in xyz.
        pub cam_frac: [f32; 4],
        /// z biome count, w blended color tiles.
        pub ids: [u32; 4],
        /// Origins are relative to this cube.
        pub cam_cube: [i32; 4],
        /// x unused (upstream's overlay table went with overlays becoming face layers), y how far across from the camera the cubes end, fading into distant terrain before it
        /// (`WorldRenderer::lod_fade`, 0: no fade), z tint kinds, w half the width of `lod_mask` in the
        /// low 24 bits and `core:far_look` in the top 8 (chiacraft).
        pub extra: [u32; 4],
    }
}

gpu_struct! {
    /// A box of an entity or a held item (`entity.wgsl`): its unit cube's placement and how it
    /// is textured (`box_mode`).
    pub struct GpuBox as "Box" {
        /// Unit cube -> camera-relative world, rows of a 3x4 matrix.
        pub rows: [[f32; 4]; 3],
        /// Box size in texels (w, h, d) for the classic unwrap; `QUAD`: x its shade.
        pub dims: [f32; 4],
        /// Texel origin and texture size; `QUAD`: the part of its picture, 0..1.
        pub uvo: [f32; 4],
        /// Tint (rgb) and hurt flash (a).
        pub color: [f32; 4],
        /// Skin texture, `box_mode`, face textures packed 16 bit.
        pub ids: [u32; 4],
        /// x last face textures, y light as the world stores it (all ones: full light); block
        /// faces: z the faces tinted by w (0xRRGGBB).
        pub ids2: [u32; 4],
    }
}

gpu_struct! {
    /// One model drawn (`model.wgsl`).
    pub struct Instance as "Instance" {
        /// First bone matrix, first box and box count, first mesh corner of its kind (filled in
        /// when queued).
        pub bones: u32,
        pub cuboids: u32,
        pub cuboid_count: u32,
        pub vertices: u32,
        /// Tint (rgb), and the strength of `effect`.
        pub color: [f32; 3],
        pub strength: f32,
        pub tex: u32,
        /// Extra model pixels on every side (worn layers).
        pub inflate: f32,
        pub tex_size: [f32; 2],
        /// Bit per part role this layer draws, and bit per bone (the first 32) it draws too.
        pub roles: u32,
        pub bone_mask: u32,
        /// Entity shader slot (`shaders/entity/<name>.wgsl`, 0 none) and glow mask texture (all
        /// ones: none).
        pub shader: u32,
        pub glow: u32,
        /// Light as the world stores it, all ones: full light.
        pub light: u32,
        /// Entity effect slot (`shaders/entity_effect/<name>.wgsl`, 0 none).
        pub effect: u32,
        /// 1: something worn, drawn on the kind's worn geometry instead of its skin's (read when
        /// queued).
        pub worn: u32,
        /// Additional roles hidden from the first-person camera, or MODEL_SHADOW_SKIP.
        pub shadow_roles: u32,
    }
}

gpu_struct! {
    pub struct GpuDryVolume as "DryVolume" {
        pub origin: [f32; 4],
        pub inverse: [f32; 4],
        pub lo: [f32; 4],
        pub hi: [f32; 4],
    }
}

gpu_struct! {
    pub struct GpuCuboid as "Cuboid" {
        /// Corner in model pixels and the bone moving it.
        pub origin: [f32; 3],
        pub bone: u32,
        pub size: [f32; 3],
        pub inflate: f32,
        pub faces: [[f32; 4]; 6],
        pub role: u32,
        /// The bone whose covering draws it: its own, or the one it is worn on.
        pub cover: u32,
        // Whole 16 bytes: WGSL rounds the array stride up to them.
        pub pad1: u32,
        pub pad2: u32,
    }
}

gpu_struct! {
    pub struct GpuCorner as "Corner" {
        pub pos: [f32; 3],
        pub bone: u32,
        pub uv: [f32; 2],
        pub role: u32,
        /// As `GpuCuboid::cover`.
        pub cover: u32,
    }
}

gpu_struct! {
    /// A bone's transform, three rows.
    pub struct GpuBone as "Bone" {
        pub rows: [[f32; 4]; 3],
    }
}

gpu_struct! {
    /// A particle as `particle_sim.wgsl` keeps it.
    pub struct GpuSimParticle as "SimParticle" {
        /// Position from the simulation's origin, and edge length in blocks.
        pub pos_size: [f32; 4],
        /// Velocity in blocks a second, and seconds it has lived.
        pub vel_age: [f32; 4],
        /// x how long it lives.
        pub life: [f32; 4],
        /// x kind (16 bits) and flags (`particle_sim.wgsl`), y tint 0xRRGGBB, z bindless texture
        /// of block dust, w its uv rectangle as `GpuParticle`.
        pub data: [u32; 4],
    }
}

gpu_struct! {
    /// What `particle_sim.wgsl` needs of a kind, for this frame's step.
    pub struct GpuParticleKind as "ParticleKind" {
        /// x gravity, y speed kept this step, z speed kept on the ground this step, w the seconds
        /// of its motion it is drawn stretched over (0: a square).
        pub motion: [f32; 4],
        /// x color, y color at the end, z `crate::tag_bits::particle`, w shader slot.
        pub data: [u32; 4],
        /// x first in `frames`, y how many, none for block dust; z first in `rules`, w how many.
        pub frames: [u32; 4],
        /// What one turning into it starts with: life and size, each from and to.
        pub start: [f32; 4],
        /// How the wind carries it (`registry::ParticleDef`): x the rate it takes the air's speed
        /// (0: not carried), y its sink through still air, z its flutter, w the wind that lifts it
        /// once landed.
        pub air: [f32; 4],
    }
}

gpu_struct! {
    /// A kind's `registry::ParticleRule`.
    pub struct GpuParticleRule as "ParticleRule" {
        /// x event | place << 4 | tag << 8 | action << 16, y the share a bounce keeps (f32
        /// bits), z the kind it turns into.
        pub data: [u32; 4],
    }
}

/// `occlusion.wgsl`'s push constants.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct OcclusionArgs {
    /// Building a level: the size of the one it is made from, where that starts and where it goes.
    pub size: [u32; 2],
    pub src: u32,
    pub dst: u32,
    /// Testing: how many records there are.
    pub count: u32,
    pub pad: u32,
}

/// What `occlusion.wgsl` goes by this frame.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct OcclusionView {
    /// The last frame's camera: what it saw is what is known.
    pub prev: [[f32; 4]; 4],
    /// This frame's sides of the view.
    pub planes: [[f32; 4]; 4],
    /// From this frame's camera to that one's (xyz), and how much bigger cubes are for it (w).
    pub moved: [f32; 4],
    pub cam_frac: [f32; 4],
    pub cam_cube: [i32; 4],
    /// The depth's size.
    pub size: [u32; 2],
    /// Records made by the CPU that are distant terrain's tiles, tested by the boxes that follow
    /// the draws' origins.
    pub skip: [u32; 2],
    pub levels: u32,
    /// Whether there is a last frame to go by.
    pub hiz: u32,
    /// chiacraft: x `OCCLUSION_TIGHT` and `OCCLUSION_FINER` (`core:tight_cull`, `core:hiz_finer`); y (lod-ab,
    /// 11-29) where the cubes end, blocks across from the camera, in its low 16 bits and the band before
    /// it they fade over from bit 16 (`occlusion.wgsl` `cull`; 0: no fade).
    pub pad: [u32; 2],
}

/// chiacraft, `OcclusionView::pad[0]`: cubes are tested by the box their faces take
/// (`CubeEntry::lo`/`hi`, the translucent draws' boxes after the tiles'), not the whole cube.
pub const OCCLUSION_TIGHT: u32 = 1;
/// chiacraft, `OcclusionView::pad[0]`: the depth pyramid read one level finer (a box spans up to
/// 4 texels a side there, not 2): fewer boxes pass for the far texel of a near one.
pub const OCCLUSION_FINER: u32 = 2;

/// chiacraft: a `mesher::Bounds` corner as `CubeEntry::lo`/`hi` keep it, a byte an axis plus 128.
pub fn pack_corner(b: &[i8]) -> u32 {
    (b[0] as i32 + 128) as u32 | ((b[1] as i32 + 128) as u32) << 8 | ((b[2] as i32 + 128) as u32) << 16
}

/// A place in `occlusion.wgsl`'s table: a cube's draws of one layer of one kind on one page.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct CubeEntry {
    pub cube: [i32; 3],
    /// `page * 16 + kind * 4 + layer` (chiacraft: + 8 for its fading twin, `world_render::FADING`) (`mesher::LAYERS`, not 2: translucent ones aren't here),
    /// `u32::MAX` for a free place.
    pub bucket: u32,
    pub start: u32,
    /// Faces by direction rank, 16 bits each; quads: how many, in the first.
    pub counts: [u32; 3],
    /// chiacraft: the box its records take in the cube (`mesher::Mesh::bounds`, `pack_corner`).
    pub lo: u32,
    pub hi: u32,
    pub pad: [u32; 2],
}

/// chiacraft (far-gpu-table, 12-08): a settled far tile in `far_cull.wgsl`'s table: what of its draw
/// records doesn't change with the camera (`client::world_render::far_table`).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct FarEntry {
    /// Its lowest block corner x and z, and its heights y0 and y1.
    pub org: [i32; 4],
    /// Its size in blocks, its spill, its level and its page.
    pub size: i32,
    pub spill: i32,
    pub level: u32,
    pub page: u32,
    /// Its first quad on the page, `FAR_ENTRY_*` flags, its cover's margin and its records' `origin.w`
    /// (`lod_draw_data(level, 2.0)`).
    pub offset: u32,
    pub flags: u32,
    pub margin: i32,
    pub data: i32,
    /// Its cover's first and last mask column (x, z each), when `FAR_ENTRY_COVER`.
    pub cover: [i32; 4],
    /// `lod::Counts`: quads by part (always, beside cubes, surface, plants, forest) and direction rank.
    pub counts: [[u32; 6]; 5],
    pub cluster_stride: u32,
    pub pad: u32,
    /// Up to sixteen contiguous slices. Each axis packs its low and high block coordinates.
    pub clusters: [[u32; 3]; 16],
    /// Billboard bounds in the same packed format. The fourth word marks validity.
    pub forest_bounds: [u32; 4],
}

/// `FarEntry::flags`: behind nearer far land (the horizon cull's set).
pub const FAR_ENTRY_BEHIND: u32 = 1;
/// `FarEntry::flags`: its cover scan found every column it reaches covered and settled.
pub const FAR_ENTRY_COVER: u32 = 2;
/// `FarEntry::flags`: a free place.
pub const FAR_ENTRY_FREE: u32 = 4;

/// chiacraft (far-gpu-table): what `far_cull.wgsl` goes by this frame beside `occlusion.wgsl`'s `View`:
/// the far loop's inputs (`WorldRenderer::draw`).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct FarParams {
    /// The camera's cube column (x, z), the mask's half size (`lod_half + 1`), the cover window's half.
    pub cam_col: [i32; 2],
    pub mask_half: i32,
    pub window: i32,
    /// The cubes' box across, from the camera's cube in blocks (`masked`).
    pub masked: [i32; 2],
    /// Where the cubes end and their fade begins, blocks from the camera (-1: none); where far land's
    /// end fade begins.
    pub cubes_end: f32,
    pub fade_from: f32,
    pub end_from: f32,
    /// `FAR_*` flags.
    pub flags: u32,
    /// `core:lod_skip_kinds`; places in `active`; pages (buckets are `page * FAR_BUCKETS + slot`).
    pub skip_kinds: u32,
    pub count: u32,
    pub pages: u32,
    pub pad: [u32; 3],
}

/// `FarParams::flags`: the open and the end pipelines exist (kinds 6 and 7).
pub const FAR_OPEN: u32 = 1;
pub const FAR_END: u32 = 2;
/// `core:lod_cull_covered`.
pub const FAR_CULL_COVERED: u32 = 4;
/// The CPU's mask copy is there and centred on the camera's column: covers may hold.
pub const FAR_MASK_OK: u32 = 8;
/// The distant forest is drawn (`lod_extra`).
pub const FAR_FOREST: u32 = 16;
/// `core:lod_horizon` 1: tiles behind nearer far land leave out all but their forest.
pub const FAR_HORIZON_DROP: u32 = 32;
/// `core:far_gpu_table_check`: no depth test, so the records match the CPU's.
pub const FAR_CHECK: u32 = 64;
/// Refine partially overlapped Hi-Z cells on settled terrain.
pub const FAR_REFINE: u32 = 256;
/// Permit sub-tile culling of dense, settled open ground.
pub const FAR_CLUSTERS: u32 = 512;
/// Count quads after all table culls by level on diagnostic flights only.
pub const FAR_PROBE_LEVELS: u32 = 1024;
/// `fade_from` holds (the cubes fade out from there); without it every cover's distance passes.
pub const FAR_FADE_FROM: u32 = 128;
/// Buckets a page has: ground kinds 3, 6 and 7, then forest (layer 1) and see-through (layer 2), kind 3.
pub const FAR_BUCKETS: u32 = 5;
/// `far_cull.wgsl`'s `sums` words: drawn quads by level (8), by ground kind (3), behind nearer far land
/// (1), cluster candidates and rejections (2), submitted by level (8, probes only), forest candidates and rejects (2),
/// mesh groups and quads (2), then per bucket records and quads.
pub const FAR_SUMS_BUCKETS: u32 = 26;

/// `particle_sim.wgsl`'s push constants.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ParticleSimArgs {
    pub first: u32,
    pub count: u32,
    pub dt: f32,
    pub pad: f32,
    /// Added to positions when the origin moved.
    pub shift: [f32; 4],
    /// From the origin to where drawing wants it: minus the camera.
    pub rel: [f32; 4],
    pub origin: [i32; 4],
    /// The cube in the middle of `cells`.
    pub center: [i32; 4],
    /// The wind where the player is (m/s along x and z, the way it blows; `Scene::weather`), z
    /// how hard it rains (0..1), w the shaders' seconds (`Scene::params.w`) the gusts move by.
    pub wind: [f32; 4],
}

gpu_struct! {
    /// A quad of redstone wire: a piece of it, or an arm of one.
    pub struct GpuWireQuad as "WireQuad" {
        /// The cell, and w its face (3 bits) and which part of it (`wire.wgsl`).
        pub pos: [i32; 4],
        /// x texture index, y light (as `GpuParticle`), z its piece's number among the levels.
        pub data: [u32; 4],
        pub offset: [f32; 4],
    }
}

gpu_struct! {
    pub struct GpuWake as "WakeStrip" {
        pub left_from: [f32; 4],
        pub right_from: [f32; 4],
        pub left_to: [f32; 4],
        pub right_to: [f32; 4],
        /// Wake distance and age at each end, or splash camera XZ (mod 256) and profile range.
        pub course: [f32; 4],
        /// x is one for a splash sheet, y is its normalized age as f32 bits.
        pub style: [u32; 4],
    }
}

gpu_struct! {
    pub struct GpuWeather as "WeatherColumn" {
        /// The column's middle relative to the camera in x and z, its strip's bottom and top in y.
        /// As x, bottom, z, top.
        pub place: [f32; 4],
        /// x its left in the picture, y its top, z how much of the picture high, w alpha.
        pub uv: [f32; 4],
        /// Wind slope in x/z, unscrolled height phase at the strip's top, and a flag: 1 the grey
        /// leaning rain, -1 vanilla's (the whole picture across the strip), 0 neither.
        pub wind: [f32; 4],
        /// x texture index, y light of the column (as `GpuParticle`), z a number of its own, w how
        /// much of the picture shows (0..255).
        pub data: [u32; 4],
        /// Light 4, 8 and 16 blocks up, then the base kind. 0 means clipped in air,
        /// 1 an exposed full cube for impacts and 2 any other actual surface.
        pub air: [u32; 4],
    }
}

gpu_struct! {
    pub struct GpuParticle as "Particle" {
        /// Center relative to the camera, and edge length in blocks.
        pub pos_size: [f32; 4],
        /// x color 0xRRGGBBAA, y texture (16 bits) | shader slot << 24, z uv rectangle as four
        /// bytes (u0 v0 u1 v1, /255), w light: sky, red, green, blue bytes (0..15), all ones =
        /// unlit.
        pub data: [u32; 4],
        /// x life fraction 0..1; y 1 for a card that turns in 3D (a fluttering kind,
        /// `ParticleDef::flutter`), 0 one facing the camera, 2 + its length (blocks) for a streak
        /// along its motion (`ParticleDef::streak`); z the card's heading and w how far it is
        /// tipped about it (radians; 0 lying flat), or for a streak the motion's heading and
        /// climb.
        pub extra: [f32; 4],
    }
}

gpu_struct! {
    /// A UI quad (`ui.wgsl`).
    pub struct Quad as "Quad" {
        /// Corner, and the two edge vectors, in physical pixels.
        pub p0: [f32; 2],
        pub u: [f32; 2],
        pub v: [f32; 2],
        /// Text effect slot (top bit set on shadows) or GUI fill slot.
        pub fx: u32,
        /// Glyph number in its text, or how far an animated texture has blended into its next frame.
        pub index: f32,
        pub uv: [f32; 4],
        pub color: u32,
        pub tex: u32,
        /// A texture animated as a strip of frames: `ui_strip_record` (0: still). For text
        /// (`FONT`): 1 if the font is smooth, sampled linearly.
        pub layer: u32,
        pub mode: u32,
        /// Visible rectangle in physical pixels; empty (all zero) means unclipped.
        pub clip: [f32; 4],
    }
}

gpu_struct! {
    pub struct Screen as "Screen" {
        /// Pixels, seconds since start, GUI scale.
        pub size: [f32; 4],
    }
}

gpu_struct! {
    /// One screen effect pass (`post.wgsl`).
    pub struct Pass as "Pass" {
        /// Bindless index of the image to read, the effect's slot, its strength and the time.
        pub scene: u32,
        pub slot: u32,
        pub strength: f32,
        pub time: f32,
        pub size: [f32; 2],
        /// Bindless index of the world's depth (reverse Z: 0 is the far plane, the sky).
        pub depth: u32,
        pub pad: u32,
        /// Bindless index + 1 of this effect's own image at half the size each way, which its
        /// `shaders/post_low/<name>.wgsl` drew before the effects (0: none; chiacraft).
        pub low: u32,
        pub spare: u32,
        /// With the HDR world (chiacraft): bindless index + 1 of its bloom, the widest level of the
        /// pyramid the pack's `fs_bloom_down`/`fs_bloom_up` drew from the world this frame, and of
        /// this frame's exposure texel (`fs_exposure`); 0 without. In the pyramid's own passes `low`
        /// is the second image they read and `strength` the seconds since the last frame.
        /// (chiacraft) `spare`: bit 0 the last pass (a pack's tone curve), bits 1 up the second bloom
        /// pyramid's widest level + 1 (`core:bloom_remix`, 0 none); in a down pass of that pyramid
        /// `low` is 1.
        pub bloom: u32,
        pub exposure: u32,
        /// (chiacraft) 1 on the last effect, which writes the picture opaque; the ones before it
        /// pass the world image's alpha (a pack's mask) on. Its own word, as `spare`'s bits are taken.
        pub last: u32,
        /// Unused: WGSL rounds the struct to 8 bytes (`size`).
        pub unused: u32,
    }
}

gpu_struct! {
    /// One pass of the path tracer's denoiser (`denoise.wgsl`, `denoise::Denoiser`): bindless
    /// indices of what it reads (their meaning by pass is in the shader's header), + 1 where 0 means
    /// none.
    pub struct DenoisePass as "DenoisePass" {
        pub diffuse: u32,
        pub specular: u32,
        pub albedo: u32,
        pub normal: u32,
        /// The G-buffer's F0.
        pub spec: u32,
        pub depth: u32,
        /// The motion image + 1.
        pub motion: u32,
        pub prev_diffuse: u32,
        pub prev_specular: u32,
        pub prev_moments: u32,
        /// Last frame's guide + 1 (0: no last frame, start anew).
        pub prev_guide: u32,
        pub moments: u32,
        /// The à-trous step's tap spacing, in texels.
        pub step: u32,
        /// 1: nothing of last frame is used (a teleport, a new world).
        pub reset: u32,
        /// Last frame's gathered light, whose alpha is the frames gathered (`prev_diffuse` and
        /// `prev_specular` are then its first à-trous step: SVGF's history).
        pub prev_len_diffuse: u32,
        pub prev_len_specular: u32,
        pub size: [f32; 2],
        /// The least share of a new frame, and the most frames gathered.
        pub alpha: f32,
        pub max_len: f32,
        /// The à-trous light test (standard deviations) and normal test (power).
        pub phi_color: f32,
        pub phi_normal: f32,
        /// The composite's debug view (`core:pt_dn_debug`, 0 none) and, for it, this frame's
        /// gathered light (temporal) + 1 and the path tracer's raw light + 1.
        pub debug: u32,
        pub gathered: u32,
        pub raw: u32,
        pub pad: u32,
    }
}

/// Group 1 of each engine shader, in order: a constant per binding (`bind::world::RECORDS`),
/// the WGSL name and type the prelude declares.
macro_rules! bindings {
    ($($module:ident $file:literal { $($konst:ident $name:literal: $ty:literal),* $(,)? })*) => {
        /// Binding numbers of each engine shader's group 1, by name.
        pub mod bind {
            $(pub mod $module { bindings!(@number 0u32; $($konst)*); })*
        }

        fn bindings(shader: &str) -> &'static [(&'static str, &'static str)] {
            match shader {
                $($file => &[$(($name, $ty)),*],)*
                _ => &[],
            }
        }
    };
    (@number $n:expr; $first:ident $($rest:ident)*) => {
        pub const $first: u32 = $n;
        bindings!(@number $n + 1; $($rest)*);
    };
    (@number $n:expr;) => {};
}

bindings! {
    world "world.wgsl" {
        G "g": "Globals",
        ORIGINS "origins": "array<vec4<i32>>",
        RECORDS "records": "array<u32>",
        // Per biome a color per tint kind (`g.extra.z` kinds), 0xRRGGBB. Then the blended
        // colors of loaded block columns, 0xFFRRGGBB, in 16x16 tiles addressed by column
        // position modulo g.ids.w.
        BIOMES "biomes": "array<u32>",
        // Two words per texture, see `GameTextures::world_tables`.
        TEX_INFO "tex_info": "array<u32>",
        // Animated frames: texture | ticks << 16.
        FRAMES "frames": "array<u32>",
        // Camera-relative positions of moving structures drawn this frame (0: none, the
        // world's cubes): a cube's `origin.w` picks one, its `origin.xyz` is then the cube in
        // the structure. Its w is the world's light where the structure is, as bits.
        OFFSETS "offsets": "array<vec4<f32>>",
        // Glow mask texture per bindless texture index, all ones: none.
        GLOW_MAP "glow_map": "array<u32>",
        // Block shader slot (`shaders/block/<name>.wgsl`) per texture id, 0 none.
        TEX_SHADER "tex_shader": "array<u32>",
        SCENE "scene": "Scene",
        // A bit per cube column around the camera's, addressed modulo 2 * g.extra.w + 1:
        // its cubes show its ground, distant terrain is not drawn there (`client::lod`).
        LOD_MASK "lod_mask": "array<u32>",
        // Which blocks around the camera cast shadows, for shader packs that call `solid_at`
        // (`client::world_render::Solid`); a single word otherwise.
        SOLID "solid": "array<u32>",
        // Material maps per bindless color index (chiacraft): three words each, its LabPBR
        // specular map's index, its normal map's (bit 31 set: its height has depth, for
        // parallax) and RTX Remix's `_sss` colour map's, all ones: none. `mat_at`, `mat_relief`
        // and `mat_sss_at` read them.
        MAT_MAP "mat_map": "array<u32>",
        BODY_ROTATIONS "body_rotations": "array<vec4<f32>>",
        DRY_VOLUMES "dry_volumes": "array<DryVolume>",
        CLOUD_CELLS "cloud_cells": "array<u32>",
        RAIN_DEPTH "rain_depth": "array<vec2<u32>>",
        RAIN_COVER "rain_cover": "array<i32>",
        SUN_DEPTH "sun_depth": "array<f32>",
    }
    // `item_boxes`: item models in their own space, kept between frames
    // (`EntityRenderer::item_model`); an item instance is a box in `boxes` whose rows place
    // the model, `ids.z` its first box, `color.a` the hurt flash and `ids2.y` the light.
    entity "entity.wgsl" {
        BOXES "boxes": "array<Box>",
        SCENE "scene": "Scene",
        GLOW_MAP "glow_map": "array<u32>",
        ITEM_BOXES "item_boxes": "array<Box>",
        // As the world's (chiacraft): items drawn from block textures read their maps (`mat_at`).
        MAT_MAP "mat_map": "array<u32>",
    }
    model "model.wgsl" {
        INSTANCES "instances": "array<Instance>",
        SCENE "scene": "Scene",
        CUBOIDS "cuboids": "array<Cuboid>",
        CORNERS "corners": "array<Corner>",
        BONES "bones": "array<Bone>",
        // The same bones last frame, at the same indices, taking this frame's camera-relative
        // positions (this frame's where an entity is new), for the motion image.
        PREV_BONES "prev_bones": "array<Bone>",
        // As the world's (chiacraft): skins with LabPBR maps beside them read them (`mat_at`).
        MAT_MAP "mat_map": "array<u32>",
    }
    particle "particle.wgsl" {
        PARTICLES "particles": "array<Particle>",
        SCENE "scene": "Scene",
    }
    occlusion "occlusion.wgsl" {
        DEPTHS "depths": "array<f32>",
        ORIGINS "origins": "array<vec4<i32>>",
        DRAWS "draws": "array<u32>",
        VIEW "view": "View",
        TABLE "table": "array<Entry>",
        BUCKETS "buckets": "array<Bucket>",
        OUT_DRAWS "out_draws": "array<u32>",
        OUT_ORIGINS "out_origins": "array<vec4<i32>>",
        FACES_DRAWN "faces_drawn": "Counter",
    }
    // chiacraft (far-gpu-table, 12-08): settled far tiles' draws, made on the GPU (`far_table`).
    far_cull "far_cull.wgsl" {
        DEPTHS "depths": "array<f32>",
        VIEW "view": "View",
        FAR "far": "FarParams",
        TABLE "table": "array<FarEntry>",
        PLACES "places": "array<u32>",
        BUCKETS "buckets": "array<Bucket>",
        OUT_DRAWS "out_draws": "array<u32>",
        OUT_ORIGINS "out_origins": "array<vec4<i32>>",
        SUMS "sums": "array<atomic<u32>>",
    }
    particle_sim "particle_sim.wgsl" {
        SIM "sim": "array<SimParticle>",
        DST "dst": "array<Particle>",
        KINDS "kinds": "array<ParticleKind>",
        RULES "rules": "array<ParticleRule>",
        FRAMES "frames": "array<u32>",
        CELLS "cells": "array<u32>",
    }
    wire "wire.wgsl" {
        QUADS "quads": "array<WireQuad>",
        LEVELS "levels": "array<u32>",
        SCENE "scene": "Scene",
    }
    weather "weather.wgsl" {
        COLUMNS "columns": "array<WeatherColumn>",
        SCENE "scene": "Scene",
    }
    wake "wake.wgsl" {
        STRIPS "strips": "array<WakeStrip>",
        SCENE "scene": "Scene",
    }
    sky "sky.wgsl" {
        OBJECTS "sky": "array<Sky>",
        SCENE "scene": "Scene",
        WORLD_DEPTH "world_depth": "array<f32>",
        CLOUD_CELLS "cloud_cells": "array<u32>",
        CLOUD_CELLS_OUT "cloud_cells_out": "array<u32>",
        RAIN_DEPTH "rain_depth": "array<vec2<u32>>",
        RAIN_DEPTH_OUT "rain_depth_out": "array<vec2<u32>>",
        RAIN_COVER "rain_cover": "array<i32>",
    }
    ui "ui.wgsl" {
        QUADS "quads": "array<Quad>",
        SCREEN "screen": "Screen",
    }
    post "post.wgsl" {
        PASSES "passes": "array<Pass>",
        // The frame the world was drawn with (all zero without one): where the sun is on the
        // screen, the weather, for effects such as light shafts.
        SCENE "scene": "Scene",
    }
    // Temporal anti-aliasing (`post::Post`): the same as the screen effects', so their pass
    // entries serve.
    taa "taa.wgsl" {
        PASSES "passes": "array<Pass>",
        SCENE "scene": "Scene",
    }
    upscale_guides "upscale_guides.wgsl" {
        PASSES "passes": "array<Pass>",
        SCENE "scene": "Scene",
    }
    // The path tracer's denoiser (`denoise::Denoiser`).
    denoise "denoise.wgsl" {
        PASSES "dn": "array<DenoisePass>",
        SCENE "scene": "Scene",
    }
}

/// Whether the block at `p` (block coordinates) casts a shadow, as far as the client has it
/// within about 112 blocks of the camera; false beyond, for unloaded cubes and while no shader
/// pack asks (`client::world_render::Solid`).
const SOLID_AT: &str = "
// Zero marks an absent cube. The bitsets start after all 4096 tags.
// Keep the tag check separate so a ray can reuse it within a cube.
fn solid_cube_base(c: vec3<i32>) -> u32 {
    if arrayLength(&solid) < 4096u * 132u {
        return 0u;
    }
    let s = u32(c.y & 15) * 256u + u32(c.z & 15) * 16u + u32(c.x & 15);
    let tag = s * 4u;
    let coords = vec3(solid[tag], solid[tag + 1u], solid[tag + 2u]);
    let valid = all(coords == bitcast<vec3<u32>>(c)) & (solid[tag + 3u] != 0u);
    return select(0u, 4096u * 4u + s * 128u, valid);
}

fn solid_at_base(p: vec3<i32>, base: u32) -> bool {
    if base == 0u {
        return false;
    }
    let l = p & vec3(15);
    let i = u32((l.y * 16 + l.z) * 16 + l.x);
    return ((solid[base + i / 32u] >> (i % 32u)) & 1u) != 0u;
}

fn solid_at(p: vec3<i32>) -> bool {
    return solid_at_base(p, solid_cube_base(p >> vec3(4u)));
}
";

/// `mat_at(layer, uv, albedo)`: the material of a block texel (chiacraft), decoded from its
/// texture's LabPBR 1.3 maps (`mat_map`, `assets::MatMaps`); a texture without maps is rough
/// stone (F0 0.04, a flat normal), so a pack calling it changes nothing for those. `mat_at_lod`
/// reads the maps' mips, `mat_relief` and `mat_height` serve parallax occlusion. `mat_normal`
/// tilts a face's normal by the map, from the screen's derivatives (fragment shaders only).
const MAT_AT: &str = "
struct Mat {
    // LabPBR's perceptual smoothness, and roughness = (1 - smoothness)^2.
    smoothness: f32,
    rough: f32,
    // Reflectance at normal incidence, rgb (a metal's colour, or 0.04 for most stone and glass).
    f0: vec3<f32>,
    // 1 for a metal (no diffuse light of its own), 0 otherwise.
    metal: f32,
    // 0-1: how much water darkens and glosses it in rain; and its subsurface share.
    porosity: f32,
    sss: f32,
    // The normal in the texture's frame: x along u, y along v (down the picture), z out.
    n: vec3<f32>,
    ao: f32,
    height: f32,
    // Whether the texture has maps at all.
    has: bool,
}

fn mat_none() -> Mat {
    return Mat(0.0, 1.0, vec3(0.04), 0.0, 0.0, 0.0, vec3(0.0, 0.0, 1.0), 1.0, 1.0, false);
}

// LabPBR's metals 230-237 as F0: iron, gold, aluminium, chrome, copper, lead, platinum, silver.
fn mat_metal_f0(id: u32, albedo: vec3<f32>) -> vec3<f32> {
    switch id {
        case 230u: { return vec3(0.56, 0.57, 0.58); }
        case 231u: { return vec3(1.00, 0.71, 0.29); }
        case 232u: { return vec3(0.91, 0.92, 0.92); }
        case 233u: { return vec3(0.55, 0.56, 0.55); }
        case 234u: { return vec3(0.95, 0.64, 0.54); }
        case 235u: { return vec3(0.63, 0.63, 0.63); }
        case 236u: { return vec3(0.67, 0.64, 0.58); }
        case 237u: { return vec3(0.95, 0.93, 0.88); }
        default: { return albedo; }
    }
}

// The high nibble holds relief, stepped height and the grain axis.
const MAT_NORMAL_INDEX: u32 = 0x0fffffffu;

// 0 for isotropic materials, 1 along u (boards), 2 along v (bark).
fn mat_grain(layer: u32) -> u32 {
    if layer * 3u + 2u >= arrayLength(&mat_map) {
        return 0u;
    }
    let word = mat_map[layer * 3u + 1u];
    return select((word >> 28u) & 3u, 0u, word == 0xffffffffu);
}

fn mat_at(layer: u32, uv: vec2<f32>, albedo: vec3<f32>) -> Mat {
    return mat_at_lod(layer, uv, 0.0, albedo);
}

// `mat_at` at mip `lod` (the albedo's: `mat_lod`): the maps have their own mips, the normals'
// spread folded into the roughness (`assets::mat_mips`), so far bumpy texels turn rough instead
// of sparkling. The specular map is read at the nearest level (its ids are not amounts), the
// normal map filtered (`uv` a pixel-art caller's sharpened coordinate).
fn mat_at_lod(layer: u32, uv: vec2<f32>, lod: f32, albedo: vec3<f32>) -> Mat {
    var m = mat_none();
    if layer * 3u + 2u >= arrayLength(&mat_map) {
        return m;
    }
    let si = mat_map[layer * 3u];
    let ni = mat_map[layer * 3u + 1u] & MAT_NORMAL_INDEX;
    if si == 0xffffffffu {
        return m;
    }
    m.has = true;
    let sp = textureSampleLevel(textures[si], nearest_mipped, uv, lod);
    m.smoothness = sp.r;
    m.rough = (1.0 - sp.r) * (1.0 - sp.r);
    let g = u32(round(sp.g * 255.0));
    if g >= 230u {
        m.metal = 1.0;
        m.f0 = mat_metal_f0(g, albedo);
    } else {
        m.f0 = vec3(sp.g);
    }
    let b = sp.b * 255.0;
    m.porosity = select(0.0, b / 64.0, b <= 64.5);
    m.sss = select(0.0, (b - 65.0) / 190.0, b > 64.5);
    if ni != MAT_NORMAL_INDEX {
        let nt = textureSampleLevel(textures[ni], linear_mipped, uv, lod);
        let xy = nt.rg * 2.0 - 1.0;
        m.n = vec3(xy, sqrt(max(1.0 - dot(xy, xy), 0.0)));
        m.ao = nt.b;
        m.height = nt.a;
    }
    return m;
}

// The mip level a texture of `size` texels is read at for uv derivatives `du`, `dv`.
fn mat_lod(size: f32, du: vec2<f32>, dv: vec2<f32>) -> f32 {
    return max(log2(max(max(length(du * size), length(dv * size)), 1e-6)), 0.0);
}

// The normal map of `layer` when its height has depth (LabPBR `_n` alpha under 250 somewhere),
// for parallax occlusion; all ones otherwise.
fn mat_relief(layer: u32) -> u32 {
    if layer * 3u + 2u >= arrayLength(&mat_map) {
        return 0xffffffffu;
    }
    let ni = mat_map[layer * 3u + 1u];
    return select(0xffffffffu, ni & MAT_NORMAL_INDEX, ni != 0xffffffffu && (ni & 0x80000000u) != 0u);
}

// Whether `layer`'s height is drawn in steps (pixel-art pits and cracks, not smooth bevels): bit 30
// of its normal word (`MatMips::stepped`).
fn mat_stepped(layer: u32) -> bool {
    if layer * 3u + 2u >= arrayLength(&mat_map) {
        return false;
    }
    let ni = mat_map[layer * 3u + 1u];
    return ni != 0xffffffffu && (ni & 0x40000000u) != 0u;
}

// RTX Remix's subsurface colour of `layer` at `uv`, `lod` (its `<name>_sss.png`, the material map's
// third word): rgb linear 0-1, a 1; all 0 where the texture has none.
fn mat_sss_at(layer: u32, uv: vec2<f32>, lod: f32) -> vec4<f32> {
    if layer * 3u + 2u >= arrayLength(&mat_map) {
        return vec4(0.0);
    }
    let i = mat_map[layer * 3u + 2u];
    if i == 0xffffffffu {
        return vec4(0.0);
    }
    return vec4(textureSampleLevel(textures[i], linear_mipped, uv, lod).rgb, 1.0);
}

// The height (1 the surface, 0 a quarter block under it: LabPBR) of normal map `ni` at `uv`, `lod`.
fn mat_height(ni: u32, uv: vec2<f32>, lod: f32) -> f32 {
    return textureSampleLevel(textures[ni], linear_mipped, uv, lod).a;
}

// The face's normal `n` tilted by the material's, at camera-relative `rel` and texture `uv`
// (the frame from the screen's derivatives: fragment shaders only).
fn mat_normal(m: Mat, n: vec3<f32>, rel: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {
    let dp1 = dpdx(rel);
    let dp2 = dpdy(rel);
    let du1 = dpdx(uv);
    let du2 = dpdy(uv);
    if m.n.z > 0.9999 {
        return n;
    }
    let p2 = cross(dp2, n);
    let p1 = cross(n, dp1);
    let t = p2 * du1.x + p1 * du2.x;
    let b = p2 * du1.y + p1 * du2.y;
    let k = inverseSqrt(max(max(dot(t, t), dot(b, b)), 1e-12));
    return normalize(t * k * m.n.x + b * k * m.n.y + n * m.n.z);
}
";

/// Every GPU struct as WGSL.
fn structs() -> String {
    [
        Scene::wgsl(),
        Globals::wgsl(),
        GpuBox::wgsl(),
        Instance::wgsl(),
        GpuCuboid::wgsl(),
        GpuDryVolume::wgsl(),
        GpuCorner::wgsl(),
        GpuBone::wgsl(),
        GpuParticle::wgsl(),
        GpuSimParticle::wgsl(),
        GpuParticleKind::wgsl(),
        GpuParticleRule::wgsl(),
        GpuWireQuad::wgsl(),
        GpuWake::wgsl(),
        GpuWeather::wgsl(),
        GpuSky::wgsl(),
        Quad::wgsl(),
        Screen::wgsl(),
        Pass::wgsl(),
        DenoisePass::wgsl(),
    ]
    .concat()
}

/// What goes in front of an engine shader (or a pack's replacement of it): the constants, every
/// GPU struct, the shader's bindings, then `common` (lighting, fog, samplers and the structs
/// snippets get).
pub fn prelude(shader: &str, common: &str) -> String {
    prelude_with_slots(shader, common, &crate::packs::bake_slots())
}

pub fn prelude_with_slots(shader: &str, common: &str, slots: &[usize]) -> String {
    let mut s = wgsl();
    s.push_str(&records());
    s.push_str(&structs());
    for (i, (name, ty)) in bindings(shader).iter().enumerate() {
        let access = if matches!(*name, "atmosphere_out" | "cloud_cells_out" | "rain_depth_out" | "atmosphere_history_out") {
            "read_write"
        } else {
            "read"
        };
        s.push_str(&format!("@group(1) @binding({i}) var<storage, {access}> {name}: {ty};\n"));
    }
    if shader == "world.wgsl" {
        s.push_str(FAR_SLOPE);
        s.push_str(LOD_MORPH);
        s.push_str(SOLID_AT);
        s.push_str(MAT_AT);
        s.push_str(if RT_PRELUDE.load(std::sync::atomic::Ordering::Relaxed) { RT_SUN } else { RT_SUN_OFF });
    }
    // Items from block textures read the same maps (chiacraft, `entity.wgsl`).
    if shader == "entity.wgsl" || shader == "model.wgsl" {
        s.push_str(MAT_AT);
    }
    // The ground map (`core:ground_map`) in the world shader only while it is on, so a pack can
    // leave out what reads it (chiacraft's mist banks); the other shaders always have it.
    let ground = shader != "world.wgsl" || GROUND_PRELUDE.load(std::sync::atomic::Ordering::Relaxed);
    s.push_str(if ground { GROUND_MAP_ON } else { GROUND_MAP_OFF });
    s.push_str(CALM_OFF);
    s.push_str(DRY_OFF);
    s.push_str(if METAL_PRELUDE.load(std::sync::atomic::Ordering::Relaxed) { METAL_ON } else { METAL_OFF });
    s.push_str(&bake_consts(shader, slots));
    s.push_str(common);
    s.push('\n');
    let has_cloud_cache = matches!(shader, "sky.wgsl" | "world.wgsl");
    s.push_str(&format!("const HAS_CLOUD_CACHE: bool = {has_cloud_cache};\n"));
    if has_cloud_cache {
        s.push_str(include_str!("../assets/shaders/atmosphere-cache.wgsl"));
    } else {
        s.push_str(
            "fn cloud_packed_cell(view: Scene, cell: vec2<i32>, band: i32) -> u32 { return 0xffffffffu; }
             fn cloud_cache_value(view: Scene, cell: vec2<i32>, band: i32) -> u32 { return 0xffffffffu; }
             fn rain_exposed(view: Scene, rel: vec3<f32>) -> bool { return true; }\n",
        );
    }
    s
}

/// chiacraft: the look switches the world shader is composed with as constants (`packs::bake_wanted`,
/// a pack's `bake` line): `BAKED`, `BAKE_HDR`, `BAKE_FRAME_LOOK` and `BAKE_OPT_<slot>` for each baked
/// option, so a pack's code a switch leaves out is not in the world's pipelines at all. Every other
/// shader has the same names, `BAKED` false and the rest 0 (its source the same whatever the
/// values), and reads the uniforms as before; those are held at the values the world's pipelines in
/// use were baked with (`bake_in_use`) until the new ones are in, so every pass switches together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bake {
    pub hdr: bool,
    pub frame_look: bool,
    /// (slot in `Scene::options`, value).
    pub opts: Vec<(usize, f32)>,
}

static BAKE_PRELUDE: std::sync::RwLock<Option<Bake>> = std::sync::RwLock::new(None);
static BAKE_IN_USE: std::sync::RwLock<Option<Bake>> = std::sync::RwLock::new(None);

/// What the world shader composed next bakes (`Bake`).
pub fn set_bake_prelude(bake: Bake) {
    *BAKE_PRELUDE.write().unwrap() = Some(bake);
}

/// What the world's pipelines in use were baked with: `Scene::options` holds these slots at these
/// values (`Client::scene`) until pipelines baked otherwise are in.
pub fn set_bake_in_use(bake: Bake) {
    *BAKE_IN_USE.write().unwrap() = Some(bake);
}

pub fn bake_in_use() -> Option<Bake> {
    BAKE_IN_USE.read().unwrap().clone()
}

/// chiacraft (post-spill): what the screen effects' shader (`post.wgsl`) is composed with next
/// (`post::Post::reload`): the bake the world's pipelines in use have (`bake_in_use`), or none
/// before any (then it reads the uniforms, `BAKED` false), and whether the effects' half-size
/// parts are on (`core:post_low`), so an effect's full-size march they stand in for is not in it
/// (`POST_LOW_ONLY`). Uniform branches as they were, a Mali-G52 spilled 3424 bytes of stack in
/// `fs`; baked, 1376 (malioc, 12-05).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PostBake {
    pub bake: Option<Bake>,
    pub low_only: bool,
}

static POST_BAKE: std::sync::RwLock<Option<PostBake>> = std::sync::RwLock::new(None);

pub fn set_post_bake(bake: PostBake) {
    *POST_BAKE.write().unwrap() = Some(bake);
}

fn bake_consts(shader: &str, slots: &[usize]) -> String {
    let post = (shader == "post.wgsl").then(|| POST_BAKE.read().unwrap().clone().unwrap_or_default());
    let (baked, bake) = match &post {
        Some(PostBake { bake: Some(b), .. }) => (true, b.clone()),
        Some(_) => (false, Bake::default()),
        None if shader == "world.wgsl" => (true, BAKE_PRELUDE.read().unwrap().clone().unwrap_or_default()),
        None => (false, Bake::default()),
    };
    let low_only = post.is_some_and(|p| p.low_only);
    let mut s = format!(
        "const BAKED: bool = {baked};\nconst BAKE_HDR: bool = {};\nconst BAKE_FRAME_LOOK: bool = {};\nconst POST_LOW_ONLY: bool = {low_only};\n",
        bake.hdr, bake.frame_look
    );
    // The names from the pack's list itself, so a shader composed before any world (the sky at
    // the title) has them too.
    for &slot in slots {
        let v = bake.opts.iter().find(|o| o.0 == slot).map_or(0.0, |o| o.1);
        s.push_str(&format!("const BAKE_OPT_{slot}: f32 = {v:?};\n"));
    }
    s
}

/// chiacraft (fartops): a GPU-made far tile's ground tops (`dir` 3, its first `FAR_TILE_CELLS`^2
/// records, one a cell in order) are drawn sloped through their four corners' tops, which
/// `vs_lod_far` reads from the tile's samples after its faces (`terrain.wgsl` `lod_far`). Flat at
/// the corners' mean, 32-64 block cells stood in steps that made a checkerboard of strips on gentle
/// far slopes (gland ft2 still_shore, lod-ab fsp-fsw).
/// chiacraft (lod-morph, 12-07, LOD study #5b, CDLOD's geomorph by the fade): how far a far tile's
/// ground vertex rises or sinks while the tile fades in over its parent (or out to it): its parent's
/// ground there less its own, times what is left of the fade (`detail` 0 at the parent's, 1 its
/// own), so a level change slides the steps instead of swapping them. A vertex takes the mean of the
/// cells round its corner whose top lies at its height (the grid in `origins`, `lod_draw` MORPH):
/// every vertex at one place and height moves alike, so tops, walls and their neighbours stay
/// closed; at the parent's edge (beside tiles not fading) nothing moves. Whole faces only.
const LOD_MORPH: &str = "
fn lod_morph(data: u32, w0: u32, w2: u32, shape: vec3<f32>) -> f32 {
    let slot = (data >> LOD_DRAW_MORPH_SHIFT) & LOD_DRAW_MORPH_MASK;
    let detail = f32(data & LOD_DRAW_FADE_MASK) / f32(LOD_DRAW_FADE_MASK) * 3.0 - 1.0;
    if (data >> LOD_DRAW_MASKED_SHIFT) != 0u || slot == 0u || g.ids.x == 0u || detail <= 0.0 || detail >= 1.0 || (w0 >> LOD_FACE_PARTIAL_SHIFT) != 0u {
        return 0.0;
    }
    let base = g.ids.x + (slot - 1u) * LOD_DRAW_MORPH_VEC4S;
    let head = origins[base];
    let p = vec3<i32>(round(lod_pos(w0, w2) + shape));
    let at = p.xz - vec2(head.y);
    if any(at % vec2(head.x) != vec2(0)) {
        return 0.0;
    }
    let cell = at / vec2(head.x);
    let side = i32(LOD_DRAW_MORPH_SIDE);
    if any(cell < vec2(0)) || any(cell > vec2(side - 2)) {
        return 0.0;
    }
    var sum = 0;
    var n = 0;
    for (var k = 0; k < 4; k++) {
        let c = cell + vec2(k & 1, k >> 1);
        let i = c.y * side + c.x;
        let w = origins[base + 1u + u32(i / 4)][i % 4];
        let lift = w >> 16u;
        if lift == -32768 {
            return 0.0;
        }
        if ((w << 16u) >> 16u) == p.y {
            sum += lift;
            n += 1;
        }
    }
    if n == 0 {
        return 0.0;
    }
    return f32(sum) / f32(n) * (1.0 - detail);
}
";

const FAR_SLOPE: &str = "
fn far_sloped(index: u32, dir: u32) -> bool {
    return dir == 3u && index < FAR_TILE_CELLS * FAR_TILE_CELLS;
}

// The top of the sample at a far top's corner (`corner` 0 or 1 each way, as `CORNERS`).
// chiacraft (far-slab, 12-07): `base`, the tile's first word in `records` (its slot in the slab).
fn far_corner_top(base: u32, face: u32, corner: vec3<f32>) -> f32 {
    let x = (face & 31u) + u32(corner.x);
    let z = ((face >> 5u) & 31u) + u32(corner.z);
    let i = (z + 1u) * FAR_TILE_SIDE + x + 1u;
    return f32(bitcast<i32>(records[base + FAR_TILE_SCRATCH + i * 3u] << 16u) >> 16u) + 1.0;
}

// chiacraft (far-water-corners, 12-11, `core:far_water_corners`): the water word of the sample at a far
// water top's corner (`terrain.wgsl` `far_corner`'s `surface`: rgba, alpha 0 on dry land).
fn far_corner_water(base: u32, face: u32, corner: vec3<f32>) -> u32 {
    let x = (face & 31u) + u32(corner.x);
    let z = ((face >> 5u) & 31u) + u32(corner.z);
    let i = (z + 1u) * FAR_TILE_SIDE + x + 1u;
    return records[base + FAR_TILE_SCRATCH + i * 3u + 2u];
}

// The ground's normal at a far top's corner (cells `step` wide), from the samples either side of it
// each way (a tile keeps a sample past its edge all round), so the light runs smoothly over the
// slopes: lit by each triangle's own normal, the far hills showed their facets (lod-ab fsb_slope).
fn far_corner_normal(base: u32, face: u32, corner: vec3<f32>, step: f32) -> vec3<f32> {
    let x = (face & 31u) + u32(corner.x);
    let z = ((face >> 5u) & 31u) + u32(corner.z);
    let i = (z + 1u) * FAR_TILE_SIDE + x + 1u;
    let s = base + FAR_TILE_SCRATCH;
    let east = f32(bitcast<i32>(records[s + (i + 1u) * 3u] << 16u) >> 16u);
    let west = f32(bitcast<i32>(records[s + (i - 1u) * 3u] << 16u) >> 16u);
    let south = f32(bitcast<i32>(records[s + (i + FAR_TILE_SIDE) * 3u] << 16u) >> 16u);
    let north = f32(bitcast<i32>(records[s + (i - FAR_TILE_SIDE) * 3u] << 16u) >> 16u);
    return normalize(vec3(west - east, 2.0 * step, north - south));
}
";

static RT_PRELUDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// chiacraft (pack-lod-metal, 12-05): whether the shaders composed next go to Apple's GPU compiler
/// (MoltenVK on macOS and iOS): `METAL` in every prelude, so a pack can keep a shape that compiler
/// takes where the one others compile fastest makes it abort (chiacraft's far land light, inlined
/// once, ended Apple's MTLCompilerService in LLVM's `MCObjectStreamer::emitInstruction`). A
/// constant, so the side not taken is not in the pipelines.
static METAL_PRELUDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(cfg!(any(target_os = "macos", target_os = "ios")));

/// chiacraft: `METAL` for the shaders composed next (`METAL_PRELUDE`; tools that check the other
/// platforms' source on a Mac).
pub fn set_metal_prelude(on: bool) {
    METAL_PRELUDE.store(on, std::sync::atomic::Ordering::Relaxed);
}
pub const METAL_ON: &str = "const METAL: bool = true;\n";
pub const METAL_OFF: &str = "const METAL: bool = false;\n";
static GROUND_PRELUDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Whether the world shader composed next has the ground map (`core:ground_map`): `GROUND_MAP_ON`
/// true, or false so a pack's code behind it is left out of the world's pipelines. Code a uniform
/// branch skips still weighs on the shader: chiacraft's mist banks, off, cost the world pass about
/// 0.14 ms at Max on the PC (lst_am_nobanks, 11-24).
pub fn set_ground_prelude(on: bool) {
    GROUND_PRELUDE.store(on, std::sync::atomic::Ordering::Relaxed);
}
pub const GROUND_MAP_ON: &str = "const GROUND_MAP_ON: bool = true;\n";
pub const GROUND_MAP_OFF: &str = "const GROUND_MAP_ON: bool = false;\n";

/// Whether the world shader composed next traces its sun shadows (`core:rt_shadows` on a GPU
/// with ray queries): its prelude then has the scene's bindings and `rt_sun` traces; without, the
/// same function says the light is open, and nothing in the shader needs ray queries.
pub fn set_rt_prelude(on: bool) {
    RT_PRELUDE.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// chiacraft: whether the world shader composed next is traced (`set_rt_prelude`).
pub fn rt_prelude() -> bool {
    RT_PRELUDE.load(std::sync::atomic::Ordering::Relaxed)
}

/// The world shader's group 1 bindings of ray tracing's scene (`client::world_render::rt`): the
/// TLAS, the frame's instance table, the see-through records' copies.
/// Kept well past the world's own (`bindings!`, numbered in order), so new ones there never meet
/// them.
pub mod rt_bind {
    pub const TLAS: u32 = 30;
    pub const INSTANCES: u32 = 31;
    pub const RECORDS: u32 = 32;
}

const RT_SUN_OFF: &str = "
// What a ray met (`rt_hit`): `hit` false for nothing (the sky), else how far, where (camera
// relative and in the world), the surface's facing, its texel (linear, before any tint), its light
// as the world stores it (x the sky's, yzw the blocks' rgb, 0..1; distant terrain open sky), its
// tint kind and biome, and whether it is distant terrain.
struct RtHit {
    hit: bool,
    t: f32,
    rel: vec3<f32>,
    world: vec3<f32>,
    n: vec3<f32>,
    albedo: vec4<f32>,
    light: vec4<f32>,
    tint: u32,
    biome: u32,
    lod: bool,
    // A translucent record (water, glass).
    clear: bool,
    // A free quad (a plant's blade, a torch), not a cube's face.
    quad: bool,
    // Its texture's bindless index (`mat_at`'s `layer`; 0xFFFFFFFF none), the texel's uv, and the
    // world's way along u and along v there (a normal map's frame, chiacraft's material maps).
    layer: u32,
    uv: vec2<f32>,
    tu: vec3<f32>,
    tv: vec3<f32>,
}

// chiacraft: set by a pack (base's `look_pt_glass_remix`) before it traces: a translucent record that
// isn't tinted (stained glass, ice; not water) stops no ray and lets the sun and the moon through
// whole, as RTX Remix's thick translucent glass (its shadow rays pass thick media at 1,
// `visibility.slangh`). False as made: the pane's frame is hit and it colours the light.
var<private> RT_GLASS_CLEAR: bool = false;
var<private> RT_ALPHA_EXACT: bool = false;
var<private> RT_CUTOUT_AT: f32 = 0.0;
fn rt_miss() -> RtHit {
    return RtHit(false, 0.0, vec3(0.0), vec3(0.0), vec3(0.0, 1.0, 0.0), vec4(0.0), vec4(0.0), 0u, 0u, false, false, false, 0xFFFFFFFFu, vec2(0.0), vec3(1.0, 0.0, 0.0), vec3(0.0, 1.0, 0.0));
}
fn rt_hit(rel: vec3<f32>, dir: vec3<f32>, t_max: f32, blur: f32) -> RtHit {
    return rt_miss();
}
fn rt_hit_mask(rel: vec3<f32>, dir: vec3<f32>, t_max: f32, blur: f32, mask: u32) -> RtHit {
    return rt_miss();
}
fn rt_seen_through(rel: vec3<f32>, dir: vec3<f32>, t_max: f32, mask: u32) -> bool {
    return false;
}
fn rt_sun(rel: vec3<f32>, n: vec3<f32>, l: vec3<f32>, plant: bool) -> vec3<f32> {
    return vec3(1.0);
}
fn rt_through(rel: vec3<f32>, dir: vec3<f32>, t_max: f32) -> vec3<f32> {
    return vec3(1.0);
}
fn rt_cone(l: vec3<f32>, radius: f32, px: vec2<f32>) -> vec3<f32> {
    return l;
}
fn rt_sun_soft(rel: vec3<f32>, n: vec3<f32>, l: vec3<f32>, plant: bool, radius: f32, px: vec2<f32>, fine: bool) -> vec3<f32> {
    return vec3(1.0);
}
";

/// `rt_sun(rel, n, l, plant)`: how much of the light coming along `l` (unit, toward the sun or
/// the moon) reaches the surface at `rel` (camera relative) facing `n`, rgb, 0 blocked to 1 open:
/// one ray through the scene's cubes and distant terrain. A leaf's or a plant's see-through texels
/// let it by, a stained pane colours it, and water (and any tinted see-through block) lets it
/// through whole, as the shadow maps did. From a plant (`plant`) the free quads (other plants)
/// don't shade it, or a meadow would shade itself in specks.
const RT_SUN: &str = "
enable wgpu_ray_query;
const RT_ALPHA_MIP: f32 = 2.0;
// chiacraft: set by a pack (base's `look_pt_glass_remix`) before it traces: a translucent record that
// isn't tinted (stained glass, ice; not water) stops no ray and lets the sun and the moon through
// whole, as RTX Remix's thick translucent glass (its shadow rays pass thick media at 1,
// `visibility.slangh`). False as made: the pane's frame is hit and it colours the light.
var<private> RT_GLASS_CLEAR: bool = false;
// chiacraft (rtx-parity 12-03): set by a pack (base's `look_rt_alpha_exact`) before it traces: a
// see-through texture's alpha is read texel by texel (the hit texel's own, as the raster's alpha
// test) and cut at 0.5, in place of the coverage of the few texels round it (`RT_ALPHA_MIP`). A
// solid leaf or vine texel then stops the ray whole and a hole lets it by whole; the penumbra comes
// from the light's disc (`rt_sun_soft`), not from a blurred alpha. With the coverage a vine's solid
// texels passed about half the sun (vine.png is 0 or 255, half and half) and the walls behind the
// nave's vines came out sunlit where they lie in shade (d149b). And under `RT_GLASS_CLEAR` a pane's
// frame (glass.png 255, stained glass 128-249; the panes under 128) is hit; only the pane passes.
// False as made: the coverage, as before.
var<private> RT_ALPHA_EXACT: bool = false;
// chiacraft (rtx-parity 12-03): set by a pack before a primary test of a surface the world drew, to
// that surface's distance from the eye (0 off, as made): a cutout (leaves, plants, vines) is then
// decided by where the raster drew, not by the ray's own texel. Nearer than the surface (within
// 2 % + 0.15, the path tracer's own depth test) the raster saw a gap there, so `rt_hit_mask` passes
// it; at the surface the raster drew it, so the ray stops there whatever its texel; past it, as
// before. `rt_seen_through` passes cutouts outright (only panes and water count). The raster's
// alpha test and the ray's texel disagree at the leaves' texel edges, and the disagreement moves
// with the jitter: 6 % of the nave's leaf pixels flickered out of the trace each frame, drawn by
// the world's undenoised leaf light, a white speckle (RT parity d158).
var<private> RT_CUTOUT_AT: f32 = 0.0;
@group(1) @binding(30) var rt_scene: acceleration_structure;
@group(1) @binding(31) var<storage, read> rt_inst: array<vec4<u32>>;
@group(1) @binding(32) var<storage, read> rt_records: array<u32>;

// Whether real cubes stand in the column of the distant terrain's hit at `rel` (`Lod::mask`):
// then the tile isn't there. chiacraft (pt-resume): upstream's mask, its columns and then the
// layers of 16 each column has as cubes (`world.wgsl`'s `shown_by_cubes`, part 0), so a ray sees
// the tile where its column's cubes end as the raster does. Callers ask a little past the hit,
// inside the box it struck: a wall lies on the line between two columns, and is its box's.
fn rt_lod_hidden(rel: vec3<f32>) -> bool {
    let half = i32(g.extra.w & 0x7FFFFFu);
    let pos = rel + g.cam_frac.xyz;
    let d = vec2<i32>(floor(pos.xz / 16.0));
    if abs(d.x) > half || abs(d.y) > half {
        return false;
    }
    let col = d + g.cam_cube.xz;
    let w = 2 * half + 1;
    let i = u32(((col.y % w) + w) % w * w + ((col.x % w) + w) % w);
    if ((lod_mask[i / 32u] >> (i % 32u)) & 1u) == 0u {
        return false;
    }
    let words = (u32(w * w) + 31u) / 32u;
    let header = 2u * words;
    let layer = i32(floor(pos.y / 16.0)) + g.cam_cube.y - bitcast<i32>(lod_mask[header]);
    let stride = lod_mask[header + 1u];
    if layer < 0 || u32(layer) / 32u >= stride {
        return false;
    }
    let bit = u32(layer);
    return ((lod_mask[header + 2u + i * stride + bit / 32u] >> (bit % 32u)) & 1u) != 0u;
}

// A direction toward a point of the light's disc round `l` (unit), `radius` radians across from its
// middle, for the pixel at `px` (`@builtin(position)`): a different point each frame of temporal
// anti-aliasing's jitter (`scene.taa.xy`), so its history averages one ray a pixel into the
// penumbra a light of that size casts (soft shadows from one ray). `l` itself without the jitter.
fn rt_cone(l: vec3<f32>, radius: f32, px: vec2<f32>) -> vec3<f32> {
    return rt_cone_at(l, radius, px, 0.0);
}

// The same, turned by `turn` (0..1 of a circle) and its distance from the middle mirrored for odd
// halves, for further rays of one pixel spread over the disc (`rt_sun_soft`).
fn rt_cone_at(l: vec3<f32>, radius: f32, px: vec2<f32>, turn: f32) -> vec3<f32> {
    let j = scene.taa.xy;
    if j.x == 0.0 && j.y == 0.0 {
        return l;
    }
    // Interleaved gradient noise, moved on every frame (`scene.rt.y`, a frame count: TAA's jitter
    // has only a few phases, and a pattern repeating every 8 frames left a grain its history kept).
    let k = f32(u32(scene.rt.y) % 64u);
    let p = px + vec2(5.588238 * k);
    var u1 = fract(52.9829189 * fract(dot(p, vec2(0.06711056, 0.00583715))));
    if fract(turn * 2.0) >= 0.5 {
        u1 = 1.0 - u1;
    }
    let u2 = fract(52.9829189 * fract(dot(p.yx + vec2(17.0, 31.0), vec2(0.06711056, 0.00583715))) + turn);
    let r = radius * sqrt(u1);
    let a = 6.2831853 * u2;
    let t = normalize(cross(l, select(vec3(0.0, 1.0, 0.0), vec3(1.0, 0.0, 0.0), abs(l.y) > 0.9)));
    let b = cross(l, t);
    return normalize(l + (t * cos(a) + b * sin(a)) * r);
}

// `rt_sun` toward a light of disc `radius` (radians), soft-edged: with temporal anti-aliasing's
// jitter on, one ray to a point of the disc that moves every frame, the history averaging them into
// the penumbra. `fine`: two rays to opposite sides of the disc, and where they disagree (a penumbra)
// two more across it, smooth within the frame but about three times the cost (PC, 11-06: +0.7-2.5
// ms at 1440p against +0.2-0.7). Without the jitter one ray to the middle.
fn rt_sun_soft(rel: vec3<f32>, n: vec3<f32>, l: vec3<f32>, plant: bool, radius: f32, px: vec2<f32>, fine: bool) -> vec3<f32> {
    let j = scene.taa.xy;
    if j.x == 0.0 && j.y == 0.0 {
        return rt_sun(rel, n, l, plant);
    }
    let a = rt_sun(rel, n, rt_cone_at(l, radius, px, 0.0), plant);
    if !fine {
        return a;
    }
    let b = rt_sun(rel, n, rt_cone_at(l, radius, px, 0.5), plant);
    if all(abs(a - b) < vec3(0.05)) {
        return (a + b) * 0.5;
    }
    let c = rt_sun(rel, n, rt_cone_at(l, radius, px, 0.25), plant);
    let d = rt_sun(rel, n, rt_cone_at(l, radius, px, 0.75), plant);
    return (a + b + c + d) * 0.25;
}

struct RtTexel {
    c: vec4<f32>,
    // The block's texture is tinted (water, a leaf's biome colour).
    tinted: bool,
}

// chiacraft (rtx-parity 12-03): the image texture `tex` shows now. An animated texture's first
// word is where its frames start in `frames`, not an image (`texture_frame` in the world shaders);
// read as one, a ray's hit on fire, a campfire's flame, lava or a lantern sampled another
// texture's colour and alpha (the RTX demo's flames drew as round orange domes, d137). Its frame
// by the same clock as the raster's, without the blend.
fn rt_tex_layer(tex: u32) -> u32 {
    let base = tex_info[tex * 4u];
    let info = tex_info[tex * 4u + 1u];
    if info == 0u {
        return base;
    }
    let count = info & 65535u;
    let total = max(f32((info >> 16u) & 32767u), 1.0);
    let t = scene.light.z - floor(scene.light.z / total) * total;
    var acc = 0.0;
    for (var i = 0u; i < count; i++) {
        let e = frames[base + i];
        acc += f32(e >> 16u);
        if t < acc || i + 1u == count {
            return e & 65535u;
        }
    }
    return frames[base] & 65535u;
}

// The texel a see-through record shows where a ray met it: record `rec` of the copy at word
// `base`, kind 0 a face, 1 a free quad, its triangle `tri` (0: corners 0 1 2, 1: 0 2 3) at
// barycentrics `b`. Its alpha from a smaller mip (a few texels wide): a leaf's single-texel holes,
// lined up through a crown's faces, let the light by in pixel-wide specks; the coverage round the
// point gives the soft dapple a filtered shadow map shows.
fn rt_texel(base: u32, kind: u32, rec: u32, tri: u32, b: vec2<f32>) -> RtTexel {
    return rt_texel_at(base, kind, rec, tri, b, 0.0);
}

// The same with its colour from mip `lod` (a reflection's far hit: the full texture there
// shimmered into a mosaic).
fn rt_texel_at(base: u32, kind: u32, rec: u32, tri: u32, b: vec2<f32>, lod: f32) -> RtTexel {
    var uv: array<vec2<f32>, 4>;
    var tex: u32;
    var tinted: bool;
    if kind == 0u {
        let w0 = rt_records[base + rec * 4u];
        tex = rt_records[base + rec * 4u + 1u] & FACE_TEX_MASK;
        tinted = ((w0 >> FACE_TINT_SHIFT) & TINT_MASK) != 0u;
        let turn = (w0 >> FACE_TURN_SHIFT) & FACE_TURN_MASK;
        for (var k = 0u; k < 4u; k++) {
            uv[k] = UVS[(k + turn) % 4u];
        }
    } else {
        let at = base + rec * 8u;
        tex = rt_records[at + 4u] & FACE_TEX_MASK;
        let w5 = rt_records[at + 5u];
        tinted = ((w5 >> QUAD_TINT_SHIFT) & TINT_MASK) != 0u;
        let q = quad_uv_fine(w5, rt_records[at], rt_records[at + 1u], rt_records[at + 2u], rt_records[at + 3u]);
        uv = array<vec2<f32>, 4>(vec2(q.x, q.w), vec2(q.z, q.w), vec2(q.z, q.y), vec2(q.x, q.y));
    }
    let k1 = select(1u, 2u, tri == 1u);
    let k2 = select(2u, 3u, tri == 1u);
    let at = uv[0] * (1.0 - b.x - b.y) + uv[k1] * b.x + uv[k2] * b.y;
    let t = textures[rt_tex_layer(tex)];
    let c = textureSampleLevel(t, nearest_mipped, at, lod);
    // (`RT_ALPHA_EXACT`: the texel's own alpha, as sampled for its colour.)
    let a = select(textureSampleLevel(t, linear_mipped, at, RT_ALPHA_MIP).a, c.a, RT_ALPHA_EXACT);
    return RtTexel(vec4(c.rgb, a), tinted);
}

// Where on its texture a ray met record `rec` (as `rt_texel_at` reads it) and the face's frame
// there: the texture's bindless index, the uv, and the world's way per unit of u and of v (from
// the triangle's corners, as `rt_expand.wgsl` places them), for its material maps (chiacraft).
struct RtSurf {
    layer: u32,
    uv: vec2<f32>,
    tu: vec3<f32>,
    tv: vec3<f32>,
}
fn rt_surf(base: u32, kind: u32, rec: u32, tri: u32, b: vec2<f32>) -> RtSurf {
    var uv: array<vec2<f32>, 4>;
    var p: array<vec3<f32>, 4>;
    var tex: u32;
    if kind == 0u {
        let w0 = rt_records[base + rec * 4u];
        tex = rt_records[base + rec * 4u + 1u] & FACE_TEX_MASK;
        let turn = (w0 >> FACE_TURN_SHIFT) & FACE_TURN_MASK;
        let d = face_dir(w0) * 4u;
        for (var k = 0u; k < 4u; k++) {
            uv[k] = UVS[(k + turn) % 4u];
            p[k] = CORNERS[d + k];
        }
    } else {
        let at = base + rec * 8u;
        tex = rt_records[at + 4u] & FACE_TEX_MASK;
        let q = quad_uv_fine(rt_records[at + 5u], rt_records[at], rt_records[at + 1u], rt_records[at + 2u], rt_records[at + 3u]);
        uv = array<vec2<f32>, 4>(vec2(q.x, q.w), vec2(q.z, q.w), vec2(q.z, q.y), vec2(q.x, q.y));
        for (var k = 0u; k < 4u; k++) {
            p[k] = quad_pos(rt_records[at + k]);
        }
    }
    let k1 = select(1u, 2u, tri == 1u);
    let k2 = select(2u, 3u, tri == 1u);
    var out: RtSurf;
    out.layer = rt_tex_layer(tex);
    out.uv = uv[0] * (1.0 - b.x - b.y) + uv[k1] * b.x + uv[k2] * b.y;
    let e1 = p[k1] - p[0];
    let e2 = p[k2] - p[0];
    let d1 = uv[k1] - uv[0];
    let d2 = uv[k2] - uv[0];
    let r = 1.0 / select(d1.x * d2.y - d2.x * d1.y, 1e-8, abs(d1.x * d2.y - d2.x * d1.y) < 1e-12);
    out.tu = (e1 * d2.y - e2 * d1.y) * r;
    out.tv = (e2 * d1.x - e1 * d2.x) * r;
    return out;
}

// What a ray met (`rt_hit`): `hit` false for nothing (the sky), else how far, where (camera
// relative and in the world), the surface's facing, its texel (linear, before any tint), its light
// as the world stores it (x the sky's, yzw the blocks' rgb, 0..1; distant terrain open sky), its
// tint kind and biome, and whether it is distant terrain.
struct RtHit {
    hit: bool,
    t: f32,
    rel: vec3<f32>,
    world: vec3<f32>,
    n: vec3<f32>,
    albedo: vec4<f32>,
    light: vec4<f32>,
    tint: u32,
    biome: u32,
    lod: bool,
    // A translucent record (water, glass).
    clear: bool,
    // A free quad (a plant's blade, a torch), not a cube's face.
    quad: bool,
    // Its texture's bindless index (`mat_at`'s `layer`; 0xFFFFFFFF none), the texel's uv, and the
    // world's way along u and along v there (a normal map's frame, chiacraft's material maps).
    layer: u32,
    uv: vec2<f32>,
    tu: vec3<f32>,
    tv: vec3<f32>,
}

// A distant-terrain face's normal from its direction (`FACE_DIRS`' order), for the traced hit: the
// LOD code that held it went back to upstream's (1d6aa7c0e), and the traced prelude lost it.
fn lod_box_normal(dir: u32) -> vec3<f32> {
    switch dir {
        case 0u: { return vec3(-1.0, 0.0, 0.0); }
        case 1u: { return vec3(1.0, 0.0, 0.0); }
        case 2u: { return vec3(0.0, -1.0, 0.0); }
        case 3u: { return vec3(0.0, 1.0, 0.0); }
        case 4u: { return vec3(0.0, 0.0, -1.0); }
        default: { return vec3(0.0, 0.0, 1.0); }
    }
}
fn rt_miss() -> RtHit {
    return RtHit(false, 0.0, vec3(0.0), vec3(0.0), vec3(0.0, 1.0, 0.0), vec4(0.0), vec4(0.0), 0u, 0u, false, false, false, 0xFFFFFFFFu, vec2(0.0), vec3(1.0, 0.0, 0.0), vec3(0.0, 1.0, 0.0));
}

// The first surface along `dir` (unit) from `rel` (camera relative), out to `t_max` blocks: through
// the leaves' and plants' holes, as `rt_sun`, but water and glass are surfaces here. For a
// reflection: the pack shades what comes back as it shades the world.
// `blur`: mips more for the hit's colour (a rippled or rough mirror softens what it shows).
fn rt_hit(rel: vec3<f32>, dir: vec3<f32>, t_max: f32, blur: f32) -> RtHit {
    return rt_hit_mask(rel, dir, t_max, blur, 0xFFu);
}

// `rt_hit` through the instances of `mask` alone (`world_render::rt`'s MASK_*: 1 the cubes' faces,
// 2 their free quads, 4 distant terrain): a path tracer's test of the surface the world drew skips
// the distant tiles, whose hidden columns under the cubes each ask the shader.
// Whether a ray along `dir` from `rel`, out to `t_max`, meets anything see-through that `rt_hit`
// would stop at: a pane, water, or a cutout's solid texel (leaves, plants). The opaque faces are
// culled (`RAY_FLAG_CULL_OPAQUE`), so the walk asks the shader only of the see-through records and
// never decodes a hit: the world's shader asks it to learn, cheaply, whether the path tracer's
// test of a face it drew will pass (`world.wgsl`'s `pt_takes`).
fn rt_seen_through(rel: vec3<f32>, dir: vec3<f32>, t_max: f32, mask: u32) -> bool {
    var rq: ray_query;
    rayQueryInitialize(&rq, rt_scene, RayDesc(RAY_FLAG_CULL_OPAQUE | RAY_FLAG_TERMINATE_ON_FIRST_HIT, mask, 0.0, t_max, rel + g.cam_frac.xyz, dir));
    while rayQueryProceed(&rq) {
        let h = rayQueryGetCandidateIntersection(&rq);
        let row = rt_inst[h.instance_custom_data];
        if row.z == 2u {
            if !rt_lod_hidden(rel + dir * (h.t + 0.05)) {
                rayQueryConfirmIntersection(&rq);
            }
            continue;
        }
        if row.x == 0xFFFFFFFFu {
            rayQueryConfirmIntersection(&rq);
            continue;
        }
        let rec = row.w + h.primitive_index / 2u;
        if RT_CUTOUT_AT > 0.0 && rec < row.y {
            continue;
        }
        let texel = rt_texel(row.x, row.z, rec, h.primitive_index % 2u, h.barycentrics);
        if !(RT_GLASS_CLEAR && rec >= row.y && !texel.tinted && !(RT_ALPHA_EXACT && texel.c.a >= 0.5)) && (texel.c.a >= 0.5 || (rec >= row.y && texel.tinted)) {
            rayQueryConfirmIntersection(&rq);
        }
    }
    return rayQueryGetCommittedIntersection(&rq).kind != RAY_QUERY_INTERSECTION_NONE;
}

fn rt_hit_mask(rel: vec3<f32>, dir: vec3<f32>, t_max: f32, blur: f32, mask: u32) -> RtHit {
    var rq: ray_query;
    rayQueryInitialize(&rq, rt_scene, RayDesc(RAY_FLAG_NONE, mask, 0.0, t_max, rel + g.cam_frac.xyz, dir));
    while rayQueryProceed(&rq) {
        let h = rayQueryGetCandidateIntersection(&rq);
        let row = rt_inst[h.instance_custom_data];
        if row.z == 2u {
            if !rt_lod_hidden(rel + dir * (h.t + 0.05)) {
                rayQueryConfirmIntersection(&rq);
            }
            continue;
        }
        if row.x == 0xFFFFFFFFu {
            rayQueryConfirmIntersection(&rq);
            continue;
        }
        let rec = row.w + h.primitive_index / 2u;
        if RT_CUTOUT_AT > 0.0 && rec < row.y {
            let e = length(rel + dir * h.t);
            let tol = 0.02 * RT_CUTOUT_AT + 0.15;
            if e < RT_CUTOUT_AT - tol {
                continue;
            }
            if e <= RT_CUTOUT_AT + tol {
                rayQueryConfirmIntersection(&rq);
                continue;
            }
        }
        let texel = rt_texel(row.x, row.z, rec, h.primitive_index % 2u, h.barycentrics);
        // A clear pane is seen through (a skylight shows the sky), its frame and water are hit.
        if !(RT_GLASS_CLEAR && rec >= row.y && !texel.tinted && !(RT_ALPHA_EXACT && texel.c.a >= 0.5)) && (texel.c.a >= 0.5 || (rec >= row.y && texel.tinted)) {
            rayQueryConfirmIntersection(&rq);
        }
    }
    let c = rayQueryGetCommittedIntersection(&rq);
    if c.kind == RAY_QUERY_INTERSECTION_NONE {
        return rt_miss();
    }
    let row = rt_inst[c.instance_custom_data];
    var out: RtHit;
    out.hit = true;
    out.t = c.t;
    out.rel = rel + dir * c.t;
    out.world = out.rel + vec3<f32>(g.cam_cube.xyz * 16) + g.cam_frac.xyz;
    out.lod = row.z == 2u;
    out.quad = row.z == 1u;
    out.albedo = vec4(0.5, 0.5, 0.5, 1.0);
    out.light = vec4(1.0, 0.0, 0.0, 0.0);
    out.n = -dir;
    out.layer = 0xFFFFFFFFu;
    out.tu = vec3(1.0, 0.0, 0.0);
    out.tv = vec3(0.0, 1.0, 0.0);
    if row.x == 0xFFFFFFFFu {
        return out;
    }
    let clear = row.w == 0u || c.geometry_index == 1u;
    let rec = select(0u, row.w, clear) + c.primitive_index / 2u;
    out.clear = row.z != 2u && rec >= row.y;
    let tri = c.primitive_index % 2u;
    let b = c.barycentrics;
    // A 32-texel block's mip by how far the reflected way runs (a pixel about 1/700 across).
    let lod = clamp(log2(max((length(rel) + c.t) * 0.045, 1.0)) + blur, 0.0, 5.0);
    let w = vec3(1.0 - b.x - b.y, b.x, b.y);
    let k1 = select(1u, 2u, tri == 1u);
    let k2 = select(2u, 3u, tri == 1u);
    if row.z == 0u {
        let at = row.x + rec * 4u;
        let w0 = rt_records[at];
        out.n = FACE_DIRS[face_dir(w0)];
        out.tint = (w0 >> FACE_TINT_SHIFT) & TINT_MASK;
        out.biome = rt_records[at + 1u] >> FACE_BIOME_SHIFT;
        let lo = rt_records[at + 2u];
        let hi = rt_records[at + 3u];
        out.light = corner_light(lo, hi, 0u) * w.x + corner_light(lo, hi, k1) * w.y + corner_light(lo, hi, k2) * w.z;
        out.albedo = rt_texel_at(row.x, 0u, rec, tri, b, lod).c;
        let sf = rt_surf(row.x, 0u, rec, tri, b);
        out.layer = sf.layer;
        out.uv = sf.uv;
        out.tu = sf.tu;
        out.tv = sf.tv;
    } else if row.z == 1u {
        let at = row.x + rec * 8u;
        let p0 = quad_pos(rt_records[at]);
        let p1 = quad_pos(rt_records[at + 1u]);
        let p2 = quad_pos(rt_records[at + 2u]);
        out.n = normalize(cross(p1 - p0, p2 - p1));
        if dot(out.n, dir) > 0.0 {
            out.n = -out.n;
        }
        out.tint = (rt_records[at + 5u] >> QUAD_TINT_SHIFT) & TINT_MASK;
        out.biome = rt_records[at + 4u] >> FACE_BIOME_SHIFT;
        let lo = rt_records[at + 6u];
        let hi = rt_records[at + 7u];
        out.light = corner_light(lo, hi, 0u) * w.x + corner_light(lo, hi, k1) * w.y + corner_light(lo, hi, k2) * w.z;
        out.albedo = rt_texel_at(row.x, 1u, rec, tri, b, lod).c;
        let sf = rt_surf(row.x, 1u, rec, tri, b);
        out.layer = sf.layer;
        out.uv = sf.uv;
        out.tu = sf.tu;
        out.tv = sf.tv;
    } else if row.z == 3u {
        // chiacraft (pt-resume): a posed mob's box face (`models::RtBoxes`): its normal, its skin's
        // texel where the ray met it (the face's corners in `UVS`' order, as `model.wgsl` maps
        // them), its light as the model was lit.
        let at = row.x + rec * 4u;
        let e = unpack2x16snorm(rt_records[at]);
        var n = vec3(e, 1.0 - abs(e.x) - abs(e.y));
        if n.z < 0.0 {
            n = vec3((1.0 - abs(n.yx)) * select(vec2(-1.0), vec2(1.0), n.xy >= vec2(0.0)), n.z);
        }
        out.n = normalize(n);
        let w1 = rt_records[at + 1u];
        let l = w1 >> 16u;
        out.light = vec4<f32>(f32(l & 15u), f32((l >> 4u) & 15u), f32((l >> 8u) & 15u), f32((l >> 12u) & 15u)) / 15.0;
        let corner = unpack2x16unorm(rt_records[at + 2u]);
        let span = unpack2x16snorm(rt_records[at + 3u]);
        let uv = corner + (UVS[0] * w.x + UVS[k1] * w.y + UVS[k2] * w.z) * span;
        out.albedo = vec4(textureSampleLevel(textures[w1 & 0xffffu], nearest_mipped, uv, 0.0).rgb, 1.0);
    } else {
        let at = row.x + rec * 4u;
        let w0 = rt_records[at];
        let w1 = rt_records[at + 1u];
        out.n = lod_box_normal(lod_dir(w0));
        out.tint = lod_tint(w0);
        out.biome = w1 >> FACE_BIOME_SHIFT;
        // Its texture a block to a tile, across the face's own two axes.
        let p = out.world;
        let a = abs(out.n);
        let uv = fract(select(select(p.xy, p.xz, a.y > 0.5), p.zy, a.x > 0.5));
        let tex = w1 & FACE_TEX_MASK;
        out.albedo = textureSampleLevel(textures[rt_tex_layer(tex)], nearest_mipped, vec2(uv.x, 1.0 - uv.y), max(lod, 2.0));
    }
    return out;
}

fn rt_sun(rel: vec3<f32>, n: vec3<f32>, l: vec3<f32>, plant: bool) -> vec3<f32> {
    // Off the surface so it never meets itself: out along its normal (not a plant's blade, which
    // faces either way and isn't in the plants' rays), then a hair toward the light.
    let lift = select(n * 0.004, vec3(0.0), plant) + l * 0.002;
    let mask = select(0xFFu, 0xFFu & ~2u, plant);
    var rq: ray_query;
    // The TLAS is in the space of the camera's cube (`world_render::rt`), the camera at `g.cam_frac`.
    // 768 blocks: packs trace from within a few hundred of the eye, and a lit pixel's ray walks its
    // whole length through the distant tiles (a view of 32's far land cost the most).
    rayQueryInitialize(&rq, rt_scene, RayDesc(RAY_FLAG_TERMINATE_ON_FIRST_HIT, mask, 0.0, 768.0, rel + lift + g.cam_frac.xyz, l));
    var through = vec3(1.0);
    while rayQueryProceed(&rq) {
        let h = rayQueryGetCandidateIntersection(&rq);
        let row = rt_inst[h.instance_custom_data];
        if row.z == 2u {
            if !rt_lod_hidden(rel + lift + l * (h.t + 0.05)) {
                rayQueryConfirmIntersection(&rq);
            }
            continue;
        }
        let rec = row.w + h.primitive_index / 2u;
        let texel = rt_texel(row.x, row.z, rec, h.primitive_index % 2u, h.barycentrics);
        if rec >= row.y {
            // Translucent: water and tinted panes let it through; stained glass colours it. Under
            // `RT_GLASS_CLEAR` with `RT_ALPHA_EXACT` the pane passes it whole and the frame stops it.
            if !texel.tinted && RT_GLASS_CLEAR && RT_ALPHA_EXACT && texel.c.a >= 0.5 {
                rayQueryConfirmIntersection(&rq);
            } else if !texel.tinted && !RT_GLASS_CLEAR {
                through *= mix(vec3(1.0), texel.c.rgb, texel.c.a);
                if max(through.r, max(through.g, through.b)) < 0.02 {
                    rayQueryConfirmIntersection(&rq);
                }
            }
        } else {
            // Cutout: as much gets by as the texture's coverage there leaves open; texel by texel
            // (`RT_ALPHA_EXACT`), a solid texel stops it and a hole lets it by.
            if RT_ALPHA_EXACT {
                if texel.c.a >= 0.5 {
                    rayQueryConfirmIntersection(&rq);
                }
            } else {
                through *= clamp(1.0 - texel.c.a, 0.0, 1.0);
                if max(through.r, max(through.g, through.b)) < 0.02 {
                    rayQueryConfirmIntersection(&rq);
                }
            }
        }
    }
    if rayQueryGetCommittedIntersection(&rq).kind != RAY_QUERY_INTERSECTION_NONE {
        return vec3(0.0);
    }
    return through;
}

// chiacraft (pt-resume): how much of a light gets from `rel` along `dir` (unit) to `t_max` blocks
// off, a colour: a lamp's shadow ray. As `rt_hit` judged it for the lamps (a solid face or a
// cutout's solid texel stops it, water lets it through), but stained glass colours it as it
// colours the sun (`rt_sun`), where the hit's `clear` let it by white: a lantern behind a red
// window lit the room white (remix-gap: lamp light through glass). The caller lifts `rel` off its
// surface.
fn rt_through(rel: vec3<f32>, dir: vec3<f32>, t_max: f32) -> vec3<f32> {
    var rq: ray_query;
    rayQueryInitialize(&rq, rt_scene, RayDesc(RAY_FLAG_TERMINATE_ON_FIRST_HIT, 0xFFu, 0.0, t_max, rel + g.cam_frac.xyz, dir));
    var through = vec3(1.0);
    while rayQueryProceed(&rq) {
        let h = rayQueryGetCandidateIntersection(&rq);
        let row = rt_inst[h.instance_custom_data];
        if row.z == 2u {
            if !rt_lod_hidden(rel + dir * (h.t + 0.05)) {
                rayQueryConfirmIntersection(&rq);
            }
            continue;
        }
        if row.x == 0xFFFFFFFFu {
            rayQueryConfirmIntersection(&rq);
            continue;
        }
        let rec = row.w + h.primitive_index / 2u;
        let texel = rt_texel(row.x, row.z, rec, h.primitive_index % 2u, h.barycentrics);
        if rec >= row.y {
            if !texel.tinted && RT_GLASS_CLEAR && RT_ALPHA_EXACT && texel.c.a >= 0.5 {
                rayQueryConfirmIntersection(&rq);
            } else if !texel.tinted && !RT_GLASS_CLEAR {
                through *= mix(vec3(1.0), texel.c.rgb, texel.c.a);
                if max(through.r, max(through.g, through.b)) < 0.02 {
                    rayQueryConfirmIntersection(&rq);
                }
            }
        } else if texel.c.a >= 0.5 {
            rayQueryConfirmIntersection(&rq);
        }
    }
    if rayQueryGetCommittedIntersection(&rq).kind != RAY_QUERY_INTERSECTION_NONE {
        return vec3(0.0);
    }
    return through;
}
";

/// The path tracer's own declarations (`pathtrace.wgsl`, composed after the world shader's prelude):
/// its push constants and the per-pixel output it writes (`pt_out`) and its composite reads (`pt_in`).
pub const PT_DECLS: &str = "
struct PtArgs {
    size: vec2<u32>,
    depth: u32,
    debug: u32,
    albedo: u32,
    normal: u32,
    spec: u32,
    mode: u32,
    light: u32,
    plain: u32,
    emissive: f32,
    flags: u32,
}
var<immediate> pt: PtArgs;
@group(1) @binding(34) var<storage, read_write> pt_out: array<vec4<f32>>;
@group(1) @binding(35) var<storage, read> pt_in: array<vec4<f32>>;
const PT_CACHE: u32 = 1048576u;
@group(1) @binding(36) var<storage, read_write> pt_cache: array<atomic<u32>>;
@group(1) @binding(37) var<storage, read> pt_lights: array<u32>;
@group(1) @binding(38) var<storage, read_write> pt_res: array<vec4<u32>>;
@group(1) @binding(39) var<storage, read> pt_res_prev: array<vec4<u32>>;
";

/// The radiance cache's cells (`PT_CACHE` in `PT_DECLS`: change both), ten words each.
pub const PT_CACHE: u32 = 1 << 20;
pub const PT_CACHE_BYTES: u64 = PT_CACHE as u64 * 40;

/// `pathtrace.wgsl`'s bindings: what it writes, what the composite reads.
pub mod pt_bind {
    pub const OUT: u32 = 34;
    pub const IN: u32 = 35;
    pub const CACHE: u32 = 36;
    pub const LIGHTS: u32 = 37;
    /// chiacraft: the lamps' reservoirs, this frame's and last frame's (`core:pt_restir`).
    pub const RES: u32 = 38;
    pub const RES_PREV: u32 = 39;
}

/// The path tracer's push constants (`PT_DECLS`).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct PtArgs {
    pub size: [u32; 2],
    pub depth: u32,
    pub debug: u32,
    /// The G-buffer's images (`texture_index`): albedo, normal and roughness, spec.
    pub albedo: u32,
    pub normal: u32,
    pub spec: u32,
    /// 0: the composite writes the traced light itself; 1: a denoiser makes it (the composite
    /// leaves the traced pixels to `pt_finish`).
    pub mode: u32,
    /// The denoised light (`texture_index`), for the finish.
    pub light: u32,
    /// chiacraft: 1 lights with vanilla's math (`core:pt_plain`, the pack's `pathtrace.wgsl`).
    pub plain: u32,
    /// chiacraft: the traced block lights' strength (`core:pt_emissive`; 0 the lightmap's block
    /// light, shadowed, as before stage 2).
    pub emissive: f32,
    /// chiacraft: stage 2's parts, by bit: 0 the lamps light the bounce's surface too
    /// (`core:pt_bounce_lights`), 1 their draws reused over frames and neighbours (`core:pt_restir`).
    pub flags: u32,
}

/// What goes in front of `rt_expand.wgsl` (ray tracing's scene, `world_render::rt`): the
/// constants and record decoders, the job, what it reads and writes.
pub fn rt_expand_prelude() -> String {
    let mut s = wgsl();
    s.push_str(&records());
    s.push_str(concat!(
        "struct RtJob {\n    src: u32,\n    count: u32,\n    dst: u32,\n    kind: u32,\n    copy: u32,\n    copy_from: u32,\n    scale: u32,\n    pad: u32,\n}\n",
        "var<immediate> job: RtJob;\n",
        "@group(1) @binding(0) var<storage, read> records: array<u32>;\n",
        "@group(1) @binding(1) var<storage, read_write> positions: array<f32>;\n",
        "@group(1) @binding(2) var<storage, read_write> rt_records: array<u32>;\n",
    ));
    s
}
/// `CALM` in every shader: false, but true in the world's calm pipelines (`WorldRenderer::set_calm`),
/// used while the scene has no fog in the air (`scene.weather.z` 0), no thunder (`scene.lightning.z`
/// under 0.05), no held light (`scene.hand_light` 0) and the eye is in no liquid. A pack leaves
/// out what does nothing then behind `if !CALM`: a smaller shader for the same picture (Android
/// port: on the Pixel 10 the rare paths' size alone cost the vista a fifth of its world pass).
pub const CALM_OFF: &str = "const CALM: bool = false;\n";
pub const CALM_ON: &str = "const CALM: bool = true;\n";
/// `DRY` in every shader: false, but true in the world's calm-and-dry pipelines (level 2 of
/// `WorldRenderer::set_calm`), used while the scene is calm and also has no rain
/// (`scene.fog_color.w` 0), dry ground (`scene.canopy.y` 0), no puddles (`scene.canopy.z` 0) and no
/// snow lying where the player is (`scene.ground.x` 0). A pack leaves out what those draw behind
/// `if !DRY` (Android port: 1.8 ms of the Pixel 10's vista).
pub const DRY_OFF: &str = "const DRY: bool = false;\n";
pub const DRY_ON: &str = "const DRY: bool = true;\n";

/// `occlusion.wgsl`'s `View` (`OcclusionView`), and `far_cull.wgsl`'s.
const OCCLUSION_VIEW: &str = "struct View {\n    prev: mat4x4<f32>,\n    planes: array<vec4<f32>, 4>,\n    moved: vec4<f32>,\n    cam_frac: vec4<f32>,\n    cam_cube: vec4<i32>,\n    size: vec2<u32>,\n    skip: vec2<u32>,\n    levels: u32,\n    hiz: u32,\n    pad: vec2<u32>,\n}\n";

/// chiacraft (far-gpu-table, 12-08): what goes in front of `far_cull.wgsl`: `occlusion.wgsl`'s view and
/// depth test (`hiz.wgsl`), the far table's structs, bindings and constants.
pub fn far_cull_prelude() -> String {
    let mut s = String::from(OCCLUSION_VIEW);
    s.push_str(
        "struct FarEntry {\n    org: vec4<i32>,\n    size: i32,\n    spill: i32,\n    level: u32,\n    page: u32,\n    offset: u32,\n    flags: u32,\n    margin: i32,\n    data: i32,\n    cover: vec4<i32>,\n    counts: array<array<u32, 6>, 5>,\n    cluster_stride: u32,\n    pad: u32,\n    clusters: array<array<u32, 3>, 16>,\n    forest_bounds: vec4<u32>,\n}\nstruct FarParams {\n    cam_col: vec2<i32>,\n    mask_half: i32,\n    window: i32,\n    masked: vec2<i32>,\n    cubes_end: f32,\n    fade_from: f32,\n    end_from: f32,\n    flags: u32,\n    skip_kinds: u32,\n    count: u32,\n    pages: u32,\n    pad0: u32,\n    pad1: u32,\n    pad2: u32,\n}\nstruct Bucket {\n    count: atomic<u32>,\n    base: u32,\n}\n",
    );
    for (i, (name, ty)) in bindings("far_cull.wgsl").iter().enumerate() {
        let access = if matches!(*name, "view" | "far" | "table" | "places") { "read" } else { "read_write" };
        s.push_str(&format!("@group(1) @binding({i}) var<storage, {access}> {name}: {ty};\n"));
    }
    for (name, v) in [
        ("OCCLUSION_TIGHT", OCCLUSION_TIGHT),
        ("OCCLUSION_FINER", OCCLUSION_FINER),
        ("FAR_ENTRY_BEHIND", FAR_ENTRY_BEHIND),
        ("FAR_ENTRY_COVER", FAR_ENTRY_COVER),
        ("FAR_ENTRY_FREE", FAR_ENTRY_FREE),
        ("FAR_OPEN", FAR_OPEN),
        ("FAR_END", FAR_END),
        ("FAR_CULL_COVERED", FAR_CULL_COVERED),
        ("FAR_MASK_OK", FAR_MASK_OK),
        ("FAR_FOREST", FAR_FOREST),
        ("FAR_HORIZON_DROP", FAR_HORIZON_DROP),
        ("FAR_CHECK", FAR_CHECK),
        ("FAR_REFINE", FAR_REFINE),
        ("FAR_CLUSTERS", FAR_CLUSTERS),
        ("FAR_PROBE_LEVELS", FAR_PROBE_LEVELS),
        ("FAR_FADE_FROM", FAR_FADE_FROM),
        ("FAR_BUCKETS", FAR_BUCKETS),
        ("FAR_SUMS_BUCKETS", FAR_SUMS_BUCKETS),
        ("FAR_CELLS", crate::client::lod::CELLS as u32),
        ("FAR_DETAIL_PAD", lod_face::DETAIL_PAD / 16),
    ] {
        s.push_str(&format!("const {name}: u32 = {v}u;\n"));
    }
    s.push_str(include_str!("../assets/shaders/hiz.wgsl"));
    s
}

/// What goes in front of `occlusion.wgsl`.
pub fn occlusion_prelude() -> String {
    let mut s = String::from(OCCLUSION_VIEW);
    s.push_str(
        "struct Entry {\n    cube: vec3<i32>,\n    bucket: u32,\n    start: u32,\n    counts: array<u32, 3>,\n    lo: u32,\n    hi: u32,\n    pad: vec2<u32>,\n}\nstruct Bucket {\n    count: atomic<u32>,\n    base: u32,\n}\nstruct Counter {\n    count: atomic<u32>,\n}\nstruct Args {\n    size: vec2<u32>,\n    src: u32,\n    dst: u32,\n    count: u32,\n    pad: u32,\n}\nvar<immediate> args: Args;\n",
    );
    for (i, (name, ty)) in bindings("occlusion.wgsl").iter().enumerate() {
        let access = if matches!(*name, "origins" | "view" | "table") { "read" } else { "read_write" };
        s.push_str(&format!("@group(1) @binding({i}) var<storage, {access}> {name}: {ty};\n"));
    }
    s.push_str(&format!("const OCCLUSION_TIGHT: u32 = {OCCLUSION_TIGHT}u;\nconst OCCLUSION_FINER: u32 = {OCCLUSION_FINER}u;\n"));
    // chiacraft (far-gpu-table, 12-08): the depth pyramid's test, shared with `far_cull.wgsl`.
    s.push_str(include_str!("../assets/shaders/hiz.wgsl"));
    s
}

/// What goes in front of `particle_sim.wgsl`: the constants, the structs, what it reads and writes.
pub fn particle_sim_prelude(window_reach: i32) -> String {
    let mut s = wgsl();
    s.push_str(&structs());
    for (i, (name, ty)) in bindings("particle_sim.wgsl").iter().enumerate() {
        let access = if matches!(*name, "sim" | "dst") { "read_write" } else { "read" };
        s.push_str(&format!("@group(1) @binding({i}) var<storage, {access}> {name}: {ty};\n"));
    }
    use crate::tag_bits::particle as pf;
    use weft_abi::{particle_event as pe, particle_then as pt, particle_when as pw};
    s.push_str(&format!(
        "struct SimArgs {{\n    first: u32,\n    count: u32,\n    dt: f32,\n    pad: f32,\n    shift: vec4<f32>,\n    rel: vec4<f32>,\n    origin: vec4<i32>,\n    center: vec4<i32>,\n    wind: vec4<f32>,\n}}\nvar<immediate> args: SimArgs;\nconst WINDOW_REACH: i32 = {window_reach};\nconst PARTICLE_FLAG_COLLIDE: u32 = {}u;\nconst PARTICLE_FLAG_FULLBRIGHT: u32 = {}u;\nconst PARTICLE_FLAG_SHRINK: u32 = {}u;\nconst PARTICLE_FLAG_FLOATS: u32 = {}u;\n",
        pf::COLLIDE, pf::FULLBRIGHT, pf::SHRINK, pf::FLOATS
    ));
    let consts = [
        ("EVENT_LAND", pe::LAND),
        ("EVENT_WALL", pe::WALL),
        ("EVENT_CEILING", pe::CEILING),
        ("EVENT_ENTER_LIQUID", pe::ENTER_LIQUID),
        ("EVENT_LEAVE_LIQUID", pe::LEAVE_LIQUID),
        ("EVENT_EXPIRE", pe::EXPIRE),
        ("WHEN_ANY", pw::ANY),
        ("WHEN_LIQUID", pw::LIQUID),
        ("WHEN_TAG", pw::TAG),
        ("THEN_DIE", pt::DIE),
        ("THEN_STOP", pt::STOP),
        ("THEN_SLIDE", pt::SLIDE),
        ("THEN_BOUNCE", pt::BOUNCE),
        ("THEN_BECOME", pt::BECOME),
        ("THEN_BECOME_STILL", pt::BECOME_STILL),
    ];
    for (name, v) in consts {
        s.push_str(&format!("const {name}: u32 = {v}u;\n"));
    }
    s
}

#[cfg(test)]
mod quad_uv_tests {
    use super::*;

    #[test]
    fn quad_uv_keeps_a_fine_unwrap() {
        let (w, on) = quad_uv([0.25, 16.0, 1.25, 31.875], quad::FLAT);
        let m = quad::UV_MASK;
        // Whole units where they always were, for what reads only those.
        assert_eq!([w & m, (w >> 5) & m, (w >> 10) & m, (w >> 15) & m], [0, 16, 1, 31]);
        assert_eq!((w >> quad::TINT_SHIFT) & 31, quad::FLAT);
        let fine = on[0] >> 30 | (on[1] >> 30) << 2 | (on[2] >> 30) << 4 | (on[3] >> 30) << 6 | ((w >> 20) & 15) << 8;
        assert_eq!([fine & 7, (fine >> 3) & 7, (fine >> 6) & 7, (fine >> 9) & 7], [2, 0, 2, 7]);
    }

    #[test]
    fn quad_middle_ignores_the_uv_on_the_corners() {
        let word = |p: [f32; 3]| quad_pos(p) | 3 << quad::UV_FINE_LOW_SHIFT;
        let (a, c) = (word([1.0, 2.0, -1.0]), word([2.0, 2.0, 0.0]));
        assert_eq!(quad_middle(&[a, 0, c, 0, 0, 0, 0, 0]), [96, 128, -32]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records pack into the fields the constants say, and the prelude's decoders of them
    /// compile against the same constants (the pictures of the visual tests check the rest).
    #[test]
    fn records_round_trip() {
        let f = face_record([3, 14, 9], 5, 0b10_01_11_00, 7, 2, 1234, 42, [0x1234, 0xFFFF, 0, 0xABCD]);
        assert_eq!(face_dir(&f), 5);
        assert_eq!(f[0] & face::POS_MASK, 3);
        assert_eq!((f[0] >> face::Y_SHIFT) & face::POS_MASK, 14);
        assert_eq!((f[0] >> face::Z_SHIFT) & face::POS_MASK, 9);
        assert_eq!((f[0] >> face::TINT_SHIFT) & tint::MASK, 7);
        assert_eq!(f[1] & face::TEX_MASK, 1234);
        assert_eq!(corner_light([200, 3, 15, 16]), 15 | 3 << 4 | 15 << 8 | 15 << 12);
        let q = quad_pos([-2.0, 0.5 / 16.0, 29.96875]);
        assert_eq!([q & quad::POS_MASK, (q >> quad::POS_BITS) & quad::POS_MASK, q >> (2 * quad::POS_BITS)], [0, 65, 1023]);
        let l = lod_record(4, [1023, -300, 5], [1024, 7, 1], 9, 5, 2, 9, [15, 4, 13]);
        assert_eq!(lod_cover_pattern(&l), None);
        let mut cover = l;
        cover[3] |= 1 << lod_face::COVER_SHIFT;
        lod_set_cover_pattern(&mut cover, 0xb5e1);
        assert_eq!(lod_cover_pattern(&cover), Some(0xb5e1));
        assert_eq!(cover[2] & ((1 << lod_face::LIGHT_RG_SHIFT) - 1), l[2] & ((1 << lod_face::LIGHT_RG_SHIFT) - 1));
        assert_eq!(l[0] & lod_face::POS_MASK, 1023);
        assert_eq!((l[0] >> lod_face::Z_SHIFT) & lod_face::POS_MASK, 5);
        assert_eq!((l[0] >> lod_face::DIR_SHIFT) & face::DIR_MASK, 4);
        assert_eq!((l[0] >> lod_face::TINT_SHIFT) & tint::MASK, 5);
        assert_eq!((l[0] >> lod_face::SKY_SHIFT) & 7, 4);
        assert_eq!(((l[2] << 16) as i32) >> 16, -300);
        let wide = (1 << lod_face::SIZE_BITS) - 1;
        assert_eq!([l[3] & wide, (l[2] >> 16) & lod_face::HEIGHT_MASK, (l[3] >> lod_face::DEPTH_SHIFT) & wide], [1023, 7, 0]);
        // A box keeps the light and AO, and its position.
        let b = lod_box([l[0], l[1], l[2], l[3] | 0xAB << 24], [1, 2, 3], [15, 14, 13], false);
        assert_eq!([b[0] & !(0b11 << lod_face::EXTRUDE_SHIFT), b[2] >> lod_face::LIGHT_RG_SHIFT, b[3] >> 24], [l[0], 7 | 2 << 3, 0xAB]);
        assert_eq!((b[3] >> lod_face::LIGHT_B_SHIFT) & 7, 6);
        let src = format!(
            "{}{}const F0: u32 = {}u;\nconst Q: u32 = {}u;\nconst L0: u32 = {}u;\nconst L2: u32 = {}u;\nconst L3: u32 = {}u;\n\
             @compute @workgroup_size(1) fn main() {{ _ = face_pos(F0); _ = face_dir(F0); _ = face_ao(F0); _ = quad_pos(Q); _ = lod_pos(L0, L2); _ = lod_corner(L0, L2, L3, vec3(1.0)); _ = lod_light(L0, L2, L3); _ = corner_light(1u, 2u, 3u); _ = quad_uv(Q); _ = quad_uv_fine(Q, Q, Q, Q, Q); _ = lod_dir(L0); _ = lod_tint(L0); }}\n",
            wgsl(),
            records(),
            f[0],
            q,
            l[0],
            l[2],
            l[3]
        );
        let module = naga::front::wgsl::parse_str(&src).expect("records parse");
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
            .validate(&module)
            .expect("records validate");
    }

    /// The terrain shader with its prelude validates, and the header has room for every seed.
    #[test]
    fn terrain_prelude() {
        use terrain::*;
        assert_eq!(d::SEEDS as usize + SEEDS.len(), d::FIELD_OFF as usize);
        assert!(d::SCATTER_OFF < d::LEN);
        // chiacraft (gpu-land): the shader calls `gpu_landform`, spliced in after the prelude
        // (the stub the shader falls back to when no landform's WGSL compiles).
        // chiacraft (Weft perf): with and without its ERODE case.
        for erode in [true, false] {
            let src = prelude()
                + &crate::client::terrain_gpu::erode_wgsl(erode)
                + &crate::client::terrain_gpu::land_wgsl_stub()
                + include_str!("../assets/shaders/terrain.wgsl");
            let module = naga::front::wgsl::parse_str(&src).expect("terrain shader parses");
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
                .validate(&module)
                .expect("terrain shader validates");
        }
    }

    /// naga's layout of every generated struct matches the Rust one, so a field the WGSL rules
    /// align differently (a lone vec3) can't slip in.
    #[test]
    fn layouts_match_rust() {
        let src = format!("{}{}{}", wgsl(), records(), structs());
        let module = naga::front::wgsl::parse_str(&src).expect("structs parse");
        let mut layouter = naga::proc::Layouter::default();
        layouter.update(module.to_ctx()).unwrap();
        let sizes = [
            ("Scene", size_of::<Scene>()),
            ("Globals", size_of::<Globals>()),
            ("Box", size_of::<GpuBox>()),
            ("Instance", size_of::<Instance>()),
            ("Cuboid", size_of::<GpuCuboid>()),
            ("Corner", size_of::<GpuCorner>()),
            ("Bone", size_of::<GpuBone>()),
            ("Particle", size_of::<GpuParticle>()),
            ("Sky", size_of::<GpuSky>()),
            ("Quad", size_of::<Quad>()),
            ("Screen", size_of::<Screen>()),
            ("Pass", size_of::<Pass>()),
        ];
        for (name, rust) in sizes {
            let (h, _) = module
                .types
                .iter()
                .find(|(_, t)| t.name.as_deref() == Some(name))
                .expect(name);
            assert_eq!(layouter[h].size as usize, rust, "{name}");
        }
    }
}

/// A transform as the three rows the shaders read.
pub fn rows(m: glam::Mat4) -> [[f32; 4]; 3] {
    [m.row(0).to_array(), m.row(1).to_array(), m.row(2).to_array()]
}
