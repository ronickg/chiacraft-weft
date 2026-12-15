//! Test only (Ronald, 11-06: "let's load that same Minecraft world ... it makes testing even
//! easier"): loads a Minecraft world into a new world block for block, so our look can be shot
//! from the camera of the Bliss + Distant Horizons comparison in the identical scene.
//!
//! `weft --world <name> --import-mc <folder>` (folder: the Minecraft world's `region` files, or a
//! save with `dimensions/minecraft/overworld/region`, and optionally `dh0.bin`, Distant Horizons'
//! far data exported by `tools/mcimport/dh_export.py`). Before the world opens the first time,
//! every fully generated chunk is written as saved cubes of `--import-mc-dim` (the overworld by
//! default), so they load instead of being generated, and the far data becomes the dimension's
//! `far.bin`, which distant tiles show instead of the terrain formula (`client::lod`). Without
//! `dh0.bin` the far grid is sampled from the chunks themselves (`far_square`). Done once
//! per world (`mc_import.txt` in its folder says what was made and every block that stood in for
//! one we lack). Ronald's world is local only: never commit it or build it in.
//!
//! `--import-mc-full-shapes 1` (test only, off by default) brings stairs, slabs, walls and fences in
//! as their material's full block (`map::full_shape`), so builds made of them keep their outline
//! (slabs a block thick); without it they are left out like other small things.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use chiacraft_mcimport::{anvil, far, map, swamp};
use glam::{IVec2, IVec3};

use crate::content::{AIR, Content};
use crate::saves::{Storage, WorldMeta};
use crate::world::{Cube, cube};

/// Minecraft properties an `mc:` block may go without: water is placed apart (`in_their_liquid`),
/// and the rest change nothing in how it looks.
const IGNORED_PROPS: [&str; 4] = ["waterlogged", "distance", "persistent", "snowy"];

/// Minecraft names to ours, each worked out once.
struct Resolver<'c> {
    c: &'c Content,
    states: Mutex<HashMap<String, u32>>,
    biomes: Mutex<HashMap<String, (u16, String)>>,
    /// Minecraft states that took a stand-in, with what they became and how often.
    /// Every state not taken as the block of its own name: ours instead, how many, and whether the
    /// mapping chose it on purpose (a near block of ours, `exact`) or fell back.
    stand_ins: Mutex<HashMap<String, (String, u64, bool)>>,
    /// Minecraft states taken as our block of the same name without some of what they say: what our
    /// block became, what was lost (`prop=value` our block has no such value for, or a state the
    /// mapping named that our block lacks), how many. The report's unmapped states.
    unmapped: Mutex<HashMap<String, (String, String, u64)>>,
    /// Test only (`--import-mc-full-shapes 1`): stairs, slabs, walls and fences as their material's
    /// full block (`map::full_shape`) instead of air.
    full_shapes: bool,
}

impl<'c> Resolver<'c> {
    fn new(c: &'c Content) -> Self {
        let full_shapes = crate::app::api::launch_options().contains_key("import-mc-full-shapes");
        Resolver {
            c,
            states: Mutex::default(),
            biomes: Mutex::default(),
            stand_ins: Mutex::default(),
            unmapped: Mutex::default(),
            full_shapes,
        }
    }

    fn state(&self, mc: &str) -> u32 {
        if let Some(&s) = self.states.lock().unwrap().get(mc) {
            return s;
        }
        let full = self.full_shapes.then(|| map::full_shape(mc)).flatten();
        let (mut candidates, mut exact) = match &full {
            // Compared against vanilla 1.21.1 (`--mc-121`, or `--mc-121-blocks` for the import
            // alone): a block it doesn't know yet is air there.
            _ if crate::app::api::mc_121_blocks() && map::after_1_21_1(mc) => (vec!["core:air".to_string()], true),
            Some(m) => (map::block(&format!("minecraft:{m}")).0, false),
            None => map::block(mc),
        };
        // A data package with the id `mc` may define Minecraft's own blocks by their names (a test
        // environment: the RTX showcase world with its own textures and material maps,
        // `notes/RTX_SHOWCASE.md`); such a block comes before our nearest one. Without that
        // package nothing changes. A mod's block goes by its name alone (`rtx-remix-renderer:
        // copper_beacon`, the showcase lighthouse's lamp, is `mc:copper_beacon`).
        let parsed = map::State::parse(mc);
        let name = parsed.name;
        let own = format!("mc:{}", name.rsplit(':').next().unwrap_or(name));
        // Its state's own block first, where the package has one (`mc:vine__north_up`: a vine's
        // faces, flat on the walls it names).
        let own = parsed
            .true_props_name()
            .map(|n| format!("mc:{}", n.rsplit(':').next().unwrap_or(&n)))
            .filter(|n| self.c.state_by_name(n).is_some())
            .unwrap_or(own);
        if self.c.state_by_name(&own).is_some() {
            candidates.insert(0, own);
            exact = true;
        } else if let Some(m) = full
            .as_ref()
            .map(|m| format!("mc:{m}"))
            .filter(|m| self.c.state_by_name(m).is_some())
        {
            candidates.insert(0, m);
        }
        let short = |n: &str| {
            n.split('[')
                .next()
                .unwrap_or(n)
                .rsplit(':')
                .next()
                .unwrap_or(n)
                .to_string()
        };
        let mut chosen = None;
        let mut lost = Vec::new();
        for (i, name) in candidates.iter().enumerate() {
            if let Some(mut s) = self.c.state_by_name(name) {
                // Our block of Minecraft's own name, named bare: it keeps every property of
                // Minecraft's state it has too (a log's axis, a chest's or door's facing, a lamp's
                // `lit`). What it can't keep goes in the report's unmapped states (lod-ab, 11-28: by its
                // name alone every sideways log stood upright).
                if !name.contains('[') && short(name) == short(mc).trim_start_matches("waxed_") {
                    for &(k, v) in &parsed.props {
                        match self.c.state_with(s, k, v) {
                            Some(t) => s = t,
                            None if !IGNORED_PROPS.contains(&k) => lost.push(format!("{k}={v}")),
                            None => {}
                        }
                    }
                }
                // A state of this same block the mapping asked for first, and ours lacks.
                lost.extend(
                    candidates[..i]
                        .iter()
                        .filter(|n| n.contains('[') && short(n) == short(name))
                        .cloned(),
                );
                chosen = Some((s, i == 0 && exact));
                break;
            }
        }
        let (s, exact) = chosen.unwrap_or((AIR, false));
        let name = self.c.state_name(s);
        // Counted too when only the `mc` test package has it, or when the mapping takes a near block
        // of ours on purpose (tuff as stone): the report lists every block the game lacks.
        if !exact || name.starts_with("mc:") || short(&name) != short(mc) {
            log::debug!("mc import: {mc} stands in as {name} (exact {exact})");
            self.stand_ins
                .lock()
                .unwrap()
                .insert(mc.to_string(), (name.clone(), 0, exact));
        }
        if !lost.is_empty() {
            self.unmapped
                .lock()
                .unwrap()
                .insert(mc.to_string(), (name, lost.join(" "), 0));
        }
        self.states.lock().unwrap().insert(mc.to_string(), s);
        s
    }

    fn count_stand_in(&self, mc: &str, n: u64) {
        if let Some(e) = self.stand_ins.lock().unwrap().get_mut(mc) {
            e.1 += n;
        }
        if let Some(e) = self.unmapped.lock().unwrap().get_mut(mc) {
            e.2 += n;
        }
    }

    fn biome(&self, mc: &str) -> (u16, String) {
        if let Some(b) = self.biomes.lock().unwrap().get(mc) {
            return b.clone();
        }
        let candidates = map::biome(mc);
        let found = candidates
            .iter()
            .find_map(|n| {
                self.c
                    .game
                    .catalog
                    .ids(weft_abi::entry_kind::BIOME)
                    .get(*n)
                    .map(|&b| (b as u16, n.to_string()))
            })
            .unwrap_or((
                0,
                candidates
                    .last()
                    .copied()
                    .unwrap_or("base:plains")
                    .to_string(),
            ));
        if candidates.first() != Some(&found.1.as_str()) {
            log::info!("mc import: biome {mc} stands in as {}", found.1);
        }
        self.biomes
            .lock()
            .unwrap()
            .insert(mc.to_string(), found.clone());
        found
    }

    /// A Minecraft biome's id at block column (x, z): a swamp's dark-grass columns (Minecraft's
    /// swamp grass noise, `swamp::dark_grass`) take the dark variant of ours.
    fn biome_at(&self, mc: &str, x: i32, z: i32) -> u16 {
        let (id, ours) = self.biome(mc);
        match map::dark_swamp(&ours) {
            Some(dark) if swamp::dark_grass(x, z) => self
                .c
                .game
                .catalog
                .ids(weft_abi::entry_kind::BIOME)
                .get(dark)
                .map_or(id, |&b| b as u16),
            _ => id,
        }
    }
}

/// Whether a state is a column's top from afar: solid and opaque, a liquid, or leaves.
fn shows(c: &Content, s: u32) -> far::Shows {
    use weft_abi::block_flags as bf;
    let st = &c.states[s as usize];
    let solid = st.flags & bf::SOLID != 0 && st.flags & bf::OPAQUE != 0;
    if s != AIR && (solid || st.liquid.is_some() || c.state_name(s).contains("leaves")) { far::Shows::Top } else { far::Shows::Through }
}

/// Each column's biome at its surface: the 4x4x4 cell of its highest block that isn't air (the
/// top section's for an empty column).
fn surface_biomes(r: &Resolver, chunk: &anvil::Chunk) -> [u16; 256] {
    let air = |name: &str| matches!(name, "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air");
    let (bx, bz) = (chunk.x * 16, chunk.z * 16);
    let mut out = [u16::MAX; 256];
    for sec in chunk.sections.iter().rev() {
        let cell = |x: usize, y: usize, z: usize| {
            sec.biome_palette
                .get(sec.biomes[(y / 4 * 4 + z / 4) * 4 + x / 4] as usize)
                .map_or(0, |b| r.biome_at(b, bx + x as i32, bz + z as i32))
        };
        for z in 0..16 {
            for x in 0..16 {
                let o = &mut out[z * 16 + x];
                if *o != u16::MAX {
                    continue;
                }
                if let Some(y) = (0..16)
                    .rev()
                    .find(|&y| !air(&sec.palette[sec.index(x, y, z)]))
                {
                    *o = cell(x, y, z);
                }
            }
        }
    }
    let top = chunk.sections.last();
    for (i, o) in out.iter_mut().enumerate().filter(|(_, o)| **o == u16::MAX) {
        *o = top.map_or(0, |sec| {
            let id = sec.biomes[(3 * 4 + i / 16 / 4) * 4 + i % 16 / 4] as usize;
            sec.biome_palette
                .get(id)
                .map_or(0, |b| r.biome_at(b, bx + (i % 16) as i32, bz + (i / 16) as i32))
        });
    }
    out
}

/// The chunk's cubes from `lo` to `hi` (cube heights; missing sections are air, so generation
/// never fills them), lit as generation lights them.
/// `lit` counts the cubes by where their sky light came from: Minecraft's `SkyLight`, our column
/// join over a section Minecraft keeps none for, and our column join over a section it left out.
fn chunk_cubes(c: &Content, r: &Resolver, dim: usize, chunk: &anvil::Chunk, lo: i32, hi: i32, lit: &[AtomicU64; 3]) -> Vec<(IVec3, Cube)> {
    let sky = c.dims[dim].sky_light;
    let surface = surface_biomes(r, chunk);
    let mut out = Vec::with_capacity((hi - lo + 1).max(0) as usize);
    for y in lo..=hi {
        let pos = IVec3::new(chunk.x, y, chunk.z);
        let Some(sec) = chunk.sections.iter().find(|s| s.y == y) else {
            // A section Minecraft left out: air, with the column's biomes like the rest.
            let mut cube = Cube::uniform(AIR, 0);
            cube.biomes = Some(crate::world::cube::share_biomes(&surface));
            crate::world::light::prelight(c, &mut cube, sky);
            out.push((pos, cube));
            continue;
        };
        let ids: Vec<u32> = sec.palette.iter().map(|p| r.state(p)).collect();
        let mut counts = vec![0u64; ids.len()];
        let mut states = Box::new([AIR; cube::VOLUME]);
        for ly in 0..16 {
            for lz in 0..16 {
                for lx in 0..16 {
                    let k = sec.index(lx, ly, lz);
                    counts[k] += 1;
                    states[cube::index(lx, ly, lz)] = ids[k];
                }
            }
        }
        for (p, n) in sec.palette.iter().zip(counts) {
            if n > 0 {
                r.count_stand_in(p, n);
            }
        }
        // Minecraft's kelp and seagrass stand in water (waterlogged); ours share the cell with it.
        let wet = crate::server::dim::in_their_liquid(c, &mut states[..], &Default::default());
        let mut cube = Cube::from_states(&states);
        for (i, plant) in wet {
            cube.set_layout(i, crate::world::placement::CellLayout { extras: vec![plant], ..crate::world::placement::CellLayout::EMPTY });
        }
        // Our biomes are per column (the client tints a column by the first of its cubes to
        // arrive): every cube takes the biome at its column's surface, not Minecraft's 3D one,
        // whose caves turned an island's grass and leaves teal.
        cube.biomes = Some(crate::world::cube::share_biomes(&surface));
        crate::world::light::prelight(c, &mut cube, sky);
        out.push((pos, cube));
    }
    join_column(c, dim, &mut out);
    if sky {
        for (pos, cube) in &mut out {
            let sec = chunk.sections.iter().find(|s| s.y == pos.y);
            let from = match sec {
                Some(sec) if sec.sky.is_some() => {
                    stored_sky(sec, cube);
                    0
                }
                Some(_) => 1,
                None => 2,
            };
            lit[from].fetch_add(1, Ordering::Relaxed);
        }
    }
    out
}

/// Takes the sky light Minecraft stored for a section over ours. Ours is the cube's own and its
/// column's (`join_column`): light from the chunks beside comes only when a server loads the
/// cube and lights it afresh (`dim::prepare`), and a cube a far view gets straight from storage
/// (`load::send_far`) never is: a giant tree's crown and trunk there stayed darker than
/// Minecraft's in a fifth of their cells however long one waited. Minecraft's is the light of
/// the whole world as it was saved, which a cube our server saves has too.
fn stored_sky(sec: &anvil::Section, cube: &mut Cube) {
    let mut light = Box::new([0u32; cube::VOLUME]);
    for ly in 0..16 {
        for lz in 0..16 {
            for lx in 0..16 {
                let i = cube::index(lx, ly, lz);
                let s = sec.sky_at(lx, ly, lz).unwrap_or(0) as u32;
                light[i] = (cube.light(i) & !0xFF) | s;
            }
        }
    }
    cube.set_light_all(light);
}

/// Joins a chunk's light down its column as a server joins loaded cubes (`Dim::insert`): each
/// cube was lit as if open sky were above it; under a cube that lets no sky through it keeps no
/// sky light, under one that lets some through it is lit again from it. A server lights a cube it
/// loads afresh anyway (`dim::prepare`), but a cube a far view gets straight from storage
/// (`load::send_far`) keeps the light stored, and open-sky light there lit a covered ice cave's
/// floor at 15 (Minecraft's stored light: 0 to 3). Light from beside the column comes as the
/// server joins the cubes; without it a far cube is at worst a little darker, never brighter.
fn join_column(c: &Content, dim: usize, cubes: &mut [(IVec3, Cube)]) {
    use crate::world::light::{CubeMap, Lighter, SkyBelow, sky_below};
    /// One cube to light under the one above it, which is read only.
    struct Under<'a> {
        at: IVec3,
        cube: &'a mut Cube,
        above: &'a Cube,
    }
    impl CubeMap for Under<'_> {
        fn cube(&self, p: IVec3) -> Option<&Cube> {
            if p == self.at {
                Some(&*self.cube)
            } else if p == self.at + IVec3::Y {
                Some(self.above)
            } else {
                None
            }
        }
        fn cube_mut(&mut self, p: IVec3) -> Option<&mut Cube> {
            if p == self.at { Some(&mut *self.cube) } else { None }
        }
        fn writable(&self, p: IVec3) -> bool {
            p == self.at
        }
    }
    if !c.dims[dim].sky_light {
        return;
    }
    // The column's top keeps its open sky; each cube under it follows the one above, done first.
    for i in (0..cubes.len().saturating_sub(1)).rev() {
        let (below, above) = cubes.split_at_mut(i + 1);
        let (at, cube) = &mut below[i];
        let above = &above[0].1;
        let clear = cube
            .palette()
            .iter()
            .all(|&s| c.tight[s as usize].opacity == 0);
        // As `Dim::insert`: clear cubes and ones with layouts are always lit again.
        let plain = cube.layouts().next().is_none() && !clear;
        match (plain, sky_below(Some(above), false)) {
            (true, SkyBelow::Full) => {}
            (true, SkyBelow::Dark) => cube.mask_light(!0xFF),
            _ => {
                let mut map = Under { at: *at, cube, above };
                Lighter::new(&mut map, c, true).light_new(*at, false);
            }
        }
    }
}

/// A chunk's far-view cells (`far::Square`, 4 across) from its imported cubes, for a world with no
/// Distant Horizons data: each sampled column's highest block that shows from afar, the block
/// under it, its biome and, for water, its depth to the bed, as `far::from_dh` reads them.
fn far_square(c: &Content, chunk: &anvil::Chunk, cubes: &[(IVec3, Cube)], names: &Mutex<(far::Names, far::Names)>) -> far::Square {
    // `chunk_cubes` gives one cube per height, bottom up.
    let first = cubes.first().map_or(0, |p| p.0.y);
    let at = |x: usize, y: i32, z: usize| -> u32 {
        cubes
            .get((y.div_euclid(16) - first) as usize)
            .map_or(AIR, |(_, cube)| cube.get(cube::index(x, y.rem_euclid(16) as usize, z)))
    };
    let wet = |s: u32| c.states[s as usize].liquid.is_some();
    let (Some(lo), Some(hi)) = (cubes.first().map(|p| p.0.y * 16), cubes.last().map(|p| p.0.y * 16 + 15)) else {
        return far::Square {
            x: chunk.x * 16,
            z: chunk.z * 16,
            mid: vec![far::Cell::default(); 16],
            corner: vec![far::Cell::default(); 16],
        };
    };
    let cell = |x: usize, z: usize| -> far::Cell {
        let Some(y) = (lo..=hi)
            .rev()
            .find(|&y| shows(c, at(x, y, z)) == far::Shows::Top)
        else {
            return far::Cell::default();
        };
        let top = at(x, y, z);
        let below = at(x, y - 1, z);
        let under = if y > lo && shows(c, below) == far::Shows::Top { below } else { top };
        let depth = if wet(top) {
            let bed = (lo..y).rev().find(|&b| !wet(at(x, b, z))).unwrap_or(lo);
            (y - bed).clamp(0, u8::MAX as i32) as u8
        } else {
            0
        };
        let biome = cubes
            .first()
            .and_then(|(_, cube)| cube.biomes.as_ref())
            .and_then(|b| {
                c.game
                    .catalog
                    .name(weft_abi::entry_kind::BIOME, b[z * 16 + x] as u32)
            })
            .unwrap_or("base:plains");
        let mut n = names.lock().unwrap();
        far::Cell {
            y: y as i16,
            top: n.0.get(&c.state_name(top)),
            under: n.0.get(&c.state_name(under)),
            biome: n.1.get(biome).min(u8::MAX as u16) as u8,
            depth,
        }
    };
    let (mut mid, mut corner) = (Vec::with_capacity(16), Vec::with_capacity(16));
    for j in 0..4 {
        for i in 0..4 {
            mid.push(cell(4 * i + 2, 4 * j + 2));
            corner.push(cell(4 * i, 4 * j));
        }
    }
    far::Square { x: chunk.x * 16, z: chunk.z * 16, mid, corner }
}

/// Minecraft's overworld in cubes: y -64 to 319.
const MC_LOW: i32 = -4;
const MC_HIGH: i32 = 19;

/// Only these cube layers carry the imported surface biomes. Outside them the server
/// may send generated terrain or air with the generator's biome for the same column.
pub(crate) fn in_import_height(cube_y: i32) -> bool {
    (MC_LOW..=MC_HIGH).contains(&cube_y)
}

/// The column new players start on: the vista of the Bliss + DH shots (x, z).
const SPAWN: [i32; 2] = [165, 168];
/// The file in the world's folder that says where they start: `<dimension> x y z`.
const SPAWN_FILE: &str = "mc_spawn.txt";

/// The highest block of column (x, z) that stands solid, among a chunk's cubes.
fn top_solid(c: &Content, cubes: &[(IVec3, Cube)], x: i32, z: i32) -> Option<i32> {
    use weft_abi::block_flags as bf;
    cubes.iter().rev().find_map(|(pos, cube)| {
        (0..16usize).rev().find_map(|y| {
            let s = cube.get(cube::index(x as usize, y, z as usize));
            (s != AIR && c.states[s as usize].flags & bf::SOLID != 0).then_some(pos.y * 16 + y as i32)
        })
    })
}

/// Where new players start in an imported world (`mc_spawn.txt`), if it is one: the dimension and
/// the place.
pub fn spawn(c: &Content, world_dir: &std::path::Path) -> Option<(u32, glam::DVec3)> {
    let text = std::fs::read_to_string(world_dir.join(SPAWN_FILE)).ok()?;
    let mut w = text.split_whitespace();
    let name = w.next()?;
    let dim = c.dims.iter().position(|d| d.name == name)? as u32;
    let mut n = || w.next()?.parse::<f64>().ok();
    Some((dim, glam::DVec3::new(n()?, n()?, n()?)))
}

fn first_dir(list: &[PathBuf]) -> Option<PathBuf> {
    list.iter().find(|p| p.is_dir()).cloned()
}

/// Imports the Minecraft world `--import-mc` names into `meta`'s world, if asked and not done yet.
/// chiacraft (batch-unpack): chunks copied, encoded and saved at once in an import (the sweep's
/// pick; `WEFT_IMPORT_ENCODES` overrides it).
const ENCODES: usize = 4;

pub fn maybe_import(meta: &mut WorldMeta, c: &Content) {
    let opts = crate::app::api::launch_options();
    let Some(src) = opts.get("import-mc") else { return };
    let marker = meta.dir.join("mc_import.txt");
    if marker.exists() {
        log::info!("mc import: '{}' already has the Minecraft world ({})", meta.name, marker.display());
        return;
    }
    let dim_name = opts
        .get("import-mc-dim")
        .map_or("base:overworld", String::as_str);
    let Some(dim) = c.dims.iter().position(|d| d.name == dim_name) else {
        log::error!("mc import: no dimension {dim_name}");
        return;
    };
    let src = PathBuf::from(src);
    let Some(region_dir) = first_dir(&[src.join("region"), src.join("dimensions/minecraft/overworld/region"), src.clone()]) else {
        log::error!("mc import: no region folder in {}", src.display());
        return;
    };
    // A test scene: nothing spawns in it from the first tick (scripts set the rule only after
    // they load, and players spawned into the imported land were killed before that).
    meta.configs.retain(|(name, _)| name != "core:mob_spawning");
    meta.configs.push(("core:mob_spawning".into(), 0.0));
    meta.save();
    let start = Instant::now();
    let def = &c.dims[dim];
    // Minecraft's overworld: y -64 to 319, cubes -4 to 19. (Cubes the client makes beyond them
    // don't set a column's biome: the server's do, `client::world::insert`.)
    let (lo, hi) = (def.min_cube_y.max(MC_LOW), def.max_cube_y.min(MC_HIGH));
    let r = Resolver::new(c);
    let storage = Mutex::new(Storage::open(meta.clone(), c));
    let regions = anvil::regions(&region_dir);
    log::info!("mc import: {} region files from {} into {} cubes {lo} to {hi}", regions.len(), region_dir.display(), dim_name);
    let chunks = std::sync::atomic::AtomicU64::new(0);
    let lit: [AtomicU64; 3] = Default::default();
    // The far view from the chunks themselves, for a world without Distant Horizons' data.
    let dh = [src.join("dh0.bin"), region_dir.join("../dh0.bin")]
        .into_iter()
        .find(|p| p.is_file());
    let far_names = Mutex::new((far::Names::default(), far::Names::default()));
    let squares = Mutex::new(Vec::new());
    // Where new players start: on the ground under the vista (our own spawn search would put
    // them anywhere in the imported land, the sea included).
    let ground = Mutex::new(None);
    let spent: [AtomicU64; 6] = Default::default();
    let unknown = storage.lock().unwrap().unknown_id();
    {
        use rayon::prelude::*;
        // chiacraft (batch-unpack): freed pages back at once while every thread churns cubes.
        let _purge = crate::diag::PurgeAtOnce::new();
        // chiacraft (batch-unpack): how many chunks are copied, encoded and saved at once. With
        // none waiting on the storage lock all 16 threads held their copies and packed cubes
        // together: 3.98 GB committed against dev's 3.49 GB. WEFT_IMPORT_ENCODES overrides it.
        let encodes = std::env::var("WEFT_IMPORT_ENCODES")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or(ENCODES);
        log::info!("mc import: {encodes} chunks encoded at once");
        let slots = (Mutex::new(encodes), std::sync::Condvar::new());
        regions.par_iter().for_each(|(rx, rz, path)| {
            // chiacraft (batch-unpack): thread time by part, nanoseconds (`spent`).
            let add = |i: usize, t: Instant| spent[i].fetch_add(t.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
            let t = Instant::now();
            // A chunk at a time (memory-cuts): a whole region unpacked held about 250 MB a thread.
            let mut chunks_in = anvil::region_chunks(path);
            add(0, t);
            loop {
                let t = Instant::now();
                let Some(chunk) = chunks_in.next() else { break };
                add(0, t);
                let t = Instant::now();
                let cubes = chunk_cubes(c, &r, dim, &chunk, lo, hi, &lit);
                if dh.is_none() {
                    let sq = far_square(c, &chunk, &cubes, &far_names);
                    squares.lock().unwrap().push(sq);
                }
                if (chunk.x, chunk.z) == (SPAWN[0] >> 4, SPAWN[1] >> 4) {
                    *ground.lock().unwrap() = top_solid(c, &cubes, SPAWN[0] & 15, SPAWN[1] & 15);
                }
                // chiacraft (batch-unpack): copied, compacted, encoded and its far runs worked out
                // without the storage lock; under it only the world ids and the writes (all of it
                // under the lock, the threads waited 370 s for 27 s of saving).
                add(1, t);
                let t = Instant::now();
                let mut free = slots.0.lock().unwrap();
                while *free == 0 {
                    free = slots.1.wait(free).unwrap();
                }
                *free -= 1;
                drop(free);
                add(2, t);
                let t = Instant::now();
                let prep = crate::saves::prepare_imported(c, dim as u32, &cubes, unknown);
                // The copy is all that is needed from here: the chunk and its cubes go now.
                drop(cubes);
                drop(chunk);
                add(1, t);
                let t = Instant::now();
                let mut st = storage.lock().unwrap();
                add(2, t);
                let t = Instant::now();
                let ids = st.imported_ids(c, dim as u32, &prep);
                drop(st);
                add(3, t);
                let t = Instant::now();
                let done = prep.encode(ids);
                add(1, t);
                let t = Instant::now();
                let mut st = storage.lock().unwrap();
                add(2, t);
                let t = Instant::now();
                st.save_imported_done(c, dim as u32, done);
                drop(st);
                add(3, t);
                *slots.0.lock().unwrap() += 1;
                slots.1.notify_one();
                chunks.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            // Its far runs written and let go (memory-cuts): one thread a region, so all its cubes are in.
            let t = Instant::now();
            let mut st = storage.lock().unwrap();
            add(2, t);
            let t = Instant::now();
            st.finish_imported_region(c, dim as u32, IVec2::new(*rx, *rz));
            add(5, t);
        });
    }
    // chiacraft (batch-unpack): the threads' free pages back before the far land's rebuild.
    crate::diag::collect_rayon_heaps();
    log::info!(
        "mc import: after the chunks {:.2} GB in memory, {:.2} GB committed",
        crate::diag::memory() as f64 / (1u64 << 30) as f64,
        crate::diag::commit_now() as f64 / (1u64 << 30) as f64
    );
    let secs = |i: usize| spent[i].load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e9;
    log::info!(
        "mc import: thread time unpacking {:.0} s, chunks to cubes and encoding them {:.0} s, waiting for an encode slot or the storage {:.0} s, saving cubes in it {:.0} s, letting chunks go {:.0} s, writing regions in it {:.0} s; {} threads",
        secs(0),
        secs(1),
        secs(2),
        secs(3),
        secs(4),
        secs(5),
        rayon::current_num_threads()
    );
    let chunks = chunks.into_inner();
    let near_secs = start.elapsed().as_secs_f64();
    let mut storage = storage.into_inner().unwrap();
    let mut report = format!("minecraft world: {}\nchunks: {chunks} ({near_secs:.0} s)\n", src.display());
    let [mc, kept, left] = lit.map(AtomicU64::into_inner);
    report += &format!(
        "sky light: {mc} cubes Minecraft's stored, {kept} ours joined down the column (section without SkyLight), {left} ours (section left out, air)\n"
    );
    // The far view: Distant Horizons' columns, else the chunks' own.
    let t = Instant::now();
    let grid = match &dh {
        Some(path) => far::from_dh(
            path,
            -64,
            |mc| {
                let s = r.state(mc);
                (c.state_name(s), shows(c, s))
            },
            |b| r.biome(b).1,
        )
        .map_err(|e| format!("far data {}: {e}", path.display())),
        None => {
            let (states, biomes) = far_names.into_inner().unwrap();
            far::assemble(squares.into_inner().unwrap(), 4, states.list, biomes.list)
                .ok_or_else(|| "no chunks for the far grid".to_string())
        }
    };
    let from = if dh.is_some() { "dh0.bin" } else { "the chunks" };
    match grid {
        Ok(g) => {
            let bytes = g.write();
            let out = storage.dim_dir(dim as u32).join("far.bin");
            let _ = std::fs::create_dir_all(storage.dim_dir(dim as u32));
            match std::fs::write(&out, &bytes) {
                Ok(()) => {
                    report += &format!(
                        "far grid: {} x {} blocks from x {} z {}, {} KB, from {from} ({:.0} s)\n",
                        g.w4 * 4,
                        g.h4 * 4,
                        g.x0,
                        g.z0,
                        bytes.len() / 1024,
                        t.elapsed().as_secs_f64()
                    );
                    storage.far[dim] = Some(std::sync::Arc::new(bytes));
                }
                Err(e) => log::error!("mc import: writing {}: {e}", out.display()),
            }
        }
        Err(e) => {
            log::error!("mc import: {e}");
            report += &format!("far grid: none ({e})\n");
        }
    }
    let near_peak = crate::diag::memory_peak();
    let near_commit = crate::diag::commit_peak();
    storage.flush();
    // chiacraft (memory-cuts): the import's memory, to compare its builds by.
    let gb = |b: u64| b as f64 / (1u64 << 30) as f64;
    report += &format!(
        "memory: peak {:.2} GB by the end of the chunks and far grid, {:.2} GB by the end; {:.2} GB now\n",
        gb(near_peak),
        gb(crate::diag::memory_peak()),
        gb(crate::diag::memory())
    );
    match ground.into_inner().unwrap() {
        Some(y) => {
            let _ = std::fs::write(meta.dir.join(SPAWN_FILE), format!("{dim_name} {}.5 {} {}.5\n", SPAWN[0], y + 1, SPAWN[1]));
            report += &format!("spawn: {} {} {}\n", SPAWN[0], y + 1, SPAWN[1]);
        }
        None => report += "spawn: none (no ground under the vista)\n",
    }
    let mut stand_ins: Vec<(String, (String, u64, bool))> = r.stand_ins.into_inner().unwrap().into_iter().collect();
    stand_ins.sort_by_key(|e| std::cmp::Reverse(e.1.1));
    let package = |e: &(String, (String, u64, bool))| e.1.0.starts_with("mc:");
    for (title, which) in [
        (
            "stand-ins (minecraft state -> ours, blocks)",
            &(|e: &(String, (String, u64, bool))| !package(e) && !e.1.2) as &dyn Fn(&_) -> bool,
        ),
        ("near blocks of ours, mapped on purpose (minecraft state -> ours, blocks)", &|e: &(String, (String, u64, bool))| {
            !package(e) && e.1.2
        }),
        ("only in the mc test package (minecraft state -> package block, blocks)", &package),
    ] {
        report += &format!("{title}:\n");
        for (mc, (ours, n, _)) in stand_ins.iter().filter(|e| which(e)) {
            report += &format!("  {mc} -> {ours} {n}\n");
        }
    }
    let mut unmapped: Vec<(String, (String, String, u64))> = r.unmapped.into_inner().unwrap().into_iter().collect();
    unmapped.sort_by_key(|e| std::cmp::Reverse(e.1.2));
    report += "unmapped states, taken without what our block lacks (minecraft state -> ours: lost, blocks):\n";
    for (mc, (ours, lost, n)) in &unmapped {
        report += &format!("  {mc} -> {ours}: {lost} {n}\n");
    }
    let _ = std::fs::write(&marker, &report);
    log::info!("mc import: memory peak {:.2} GB (chunks and far grid {:.2} GB)", gb(crate::diag::memory_peak()), gb(near_peak));
    // chiacraft (batch-unpack): committed memory, which other programs on the machine do not trim.
    log::info!("mc import: commit peak {:.2} GB (chunks and far grid {:.2} GB)", gb(crate::diag::commit_peak()), gb(near_commit));
    log::info!("mc import: done in {:.0} s: {}", start.elapsed().as_secs_f64(), report.lines().take(3).collect::<Vec<_>>().join("; "));
}

/// An imported world's far terrain on the client: the grid with its names as runtime ids.
pub struct FarTerrain {
    grid: far::FarGrid,
    edge: ImportEdge,
    states: Vec<u32>,
    biomes: Vec<u32>,
    /// Each biome's dark-grass variant for a swamp (`map::dark_swamp`), else itself.
    dark: Vec<u32>,
}

impl FarTerrain {
    pub fn read(c: &Content, bytes: &[u8]) -> Option<FarTerrain> {
        if bytes.is_empty() {
            return None;
        }
        let grid = far::FarGrid::read(bytes)?;
        let states = grid
            .states
            .iter()
            .map(|n| c.state_by_name(n).unwrap_or(AIR))
            .collect();
        let biomes: Vec<u32> = grid
            .biomes
            .iter()
            .map(|n| {
                c.game
                    .catalog
                    .ids(weft_abi::entry_kind::BIOME)
                    .get(n)
                    .copied()
                    .unwrap_or(0)
            })
            .collect();
        let ids = c.game.catalog.ids(weft_abi::entry_kind::BIOME);
        let dark = grid
            .biomes
            .iter()
            .zip(&biomes)
            .map(|(n, &id)| {
                map::dark_swamp(n)
                    .and_then(|d| ids.get(d).copied())
                    .unwrap_or(id)
            })
            .collect();
        log::info!("far terrain of an imported world: {} x {} blocks", grid.w4 * 4, grid.h4 * 4);
        let edge = ImportEdge::new(&grid);
        Some(FarTerrain { grid, edge, states, biomes, dark })
    }

    /// Column (x, z)'s top height, top block, block under it and biome.
    /// Water's depth at column (x, z), in blocks down to the bed (deep water counts its
    /// whole depth); 0 where the top isn't water, `None` outside the grid.
    pub fn depth(&self, x: i32, z: i32) -> Option<u32> {
        Some(self.grid.sample(x, z)?.depth as u32)
    }

    /// Conservative half-open bounds including terrain blended at the edge.
    pub(crate) fn overlaps(&self, lo: IVec2, hi: IVec2) -> bool {
        let pad = (ImportEdge::RINGS as i64 + 2) * 16;
        let origin = IVec2::new(self.grid.x0, self.grid.z0).as_i64vec2();
        let end = origin + glam::I64Vec2::new(self.grid.w4 as i64, self.grid.h4 as i64) * 4;
        hi.as_i64vec2().cmpgt(origin - pad).all() && lo.as_i64vec2().cmplt(end + pad).all()
    }

    /// Only called where the export and saved columns have no sample.
    pub(crate) fn edge_height(&self, at: IVec2) -> Option<(i16, u16)> {
        self.edge.sample(at)
    }

    /// Turn the grid's visible surface into the mesher's ground plus optional liquid.
    /// Older exports can have water itself as the block below the surface.
    pub fn column(&self, c: &Content, at: IVec2, stone: u32) -> Option<crate::server::lod_tops::LodColumn> {
        use crate::server::lod_tops::{BIOME_SHIFT, LodColumn, NO_PLANT, NO_WATER};
        let (y, top, under, biome) = self.cell(at.x, at.y)?;
        if top == AIR {
            return None;
        }
        let wet = c.states[top as usize].liquid.is_some();
        let depth = if wet { self.depth(at.x, at.y)?.max(1) as i32 } else { 0 };
        let solid_under = under != AIR && c.states[under as usize].liquid.is_none();
        let ground = if !wet { top } else if solid_under { under } else { stone };
        Some(LodColumn {
            x: at.x,
            z: at.y,
            y: (y - depth).max(i16::MIN as i32),
            top: ground,
            under: if solid_under { under } else { ground },
            light: if biome < 255 { (biome + 1) << BIOME_SHIFT } else { 0 },
            spans: Vec::new(),
            removed_scatter: Vec::new(),
            plant: NO_PLANT,
            water: if wet { top } else { NO_WATER },
            water_y: y,
        })
    }

    pub fn cell(&self, x: i32, z: i32) -> Option<(i32, u32, u32, u32)> {
        let cell = self.grid.sample(x, z)?;
        let st = |i: u16| self.states.get(i as usize).copied().unwrap_or(AIR);
        let b = cell.biome as usize;
        let biome = if self.dark.get(b) != self.biomes.get(b) && swamp::dark_grass(x, z) { self.dark.get(b) } else { self.biomes.get(b) };
        Some((cell.y as i32, st(cell.top), st(cell.under), biome.copied().unwrap_or(0)))
    }
}

/// A one-chunk lattice extending the imported surface into unmapped areas.
/// Build once on the decode worker. Every LOD samples the same field in
/// world space, even on the far side of a tile border.
#[derive(Default)]
struct ImportEdge {
    origin: IVec2,
    size: IVec2,
    // Premultiplied height and weight, so the last row fades to zero.
    field: Vec<glam::Vec2>,
}

impl ImportEdge {
    const RINGS: usize = 24;

    fn new(grid: &far::FarGrid) -> Self {
        const PAD: usize = ImportEdge::RINGS + 1;
        let w = grid.w4.div_ceil(4) as usize + 2 * PAD;
        let h = grid.h4.div_ceil(4) as usize + 2 * PAD;
        // Keep malformed or extremely thin exports from amplifying allocations.
        if grid.w4 == 0 || grid.h4 == 0 || w.saturating_mul(h) > 2_000_000 {
            return Self::default();
        }
        let mut field = vec![glam::Vec2::ZERO; w * h];
        for z in 0..grid.h4 as usize {
            for x in 0..grid.w4 as usize {
                let y = grid.mid[z * grid.w4 as usize + x].y;
                if y != far::NONE {
                    let a = &mut field[(PAD + z / 4) * w + PAD + x / 4];
                    // Reduce the effect of scattered tree tops at the border.
                    if a.y == 0.0 || (y as f32) < a.x {
                        *a = glam::Vec2::new(y as f32, 1.0);
                    }
                }
            }
        }
        let neighbours = |i: usize| [i - w - 1, i - w, i - w + 1, i - 1, i + 1, i + w - 1, i + w, i + w + 1];
        let mut rim: Vec<_> = (w..field.len() - w)
            .filter(|&i| field[i].y > 0.0 && neighbours(i).iter().any(|&j| field[j].y == 0.0))
            .collect();
        // Gather each ring before publishing its heights to the next ring.
        for r in 1..Self::RINGS {
            let mut next = Vec::new();
            for i in rim {
                for j in neighbours(i) {
                    if field[j].y == 0.0 {
                        field[j].y = -1.0;
                        next.push(j);
                    }
                }
            }
            for &i in &next {
                let mut sum = glam::Vec2::ZERO;
                for j in neighbours(i) {
                    if field[j].y > 0.0 {
                        sum += field[j];
                    }
                }
                field[i].x = sum.x / sum.y;
            }
            let t = r as f32 / Self::RINGS as f32;
            let weight = 1.0 - t * t * (3.0 - 2.0 * t);
            for &i in &next {
                field[i] = glam::Vec2::new(field[i].x * weight, weight);
            }
            rim = next;
        }
        Self {
            origin: IVec2::new(grid.x0, grid.z0),
            size: IVec2::new(w as i32, h as i32),
            field,
        }
    }

    fn sample(&self, at: IVec2) -> Option<(i16, u16)> {
        let delta = IVec2::new(at.x.checked_sub(self.origin.x)?, at.y.checked_sub(self.origin.y)?);
        let p = delta.as_vec2() / 16.0 + (Self::RINGS as f32 + 0.5);
        let cell = p.floor().as_ivec2();
        if cell.min_element() < 0 || cell.cmpge(self.size - 1).any() {
            return None;
        }
        let w = self.size.x as usize;
        let i = cell.y as usize * w + cell.x as usize;
        let f = p - cell.as_vec2();
        let row = |i: usize| self.field[i].lerp(self.field[i + 1], f.x);
        let v = row(i).lerp(row(i + w), f.y);
        let weight = (v.y * 65535.0).round() as u16;
        (weight > 0).then(|| ((v.x / v.y).round() as i16, weight))
    }
}
