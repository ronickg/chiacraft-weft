//! Distant terrain beyond the view: made on the GPU straight from the dimension's terrain at a
//! coarser step (`shaders/terrain.wgsl`'s `lod`), so it reaches as far as wanted for a few
//! kilobytes a tile. A tile is 32x32 cells of 2^level blocks; each cell is the column at its
//! middle: its top block, the one under it, its biome, and any water over it. Where saved
//! cubes made a column's top other than the terrain's (a town, a crater), the server says so
//! (`server::lod_tops`) and that column is taken instead. What stands above the ground is drawn
//! as its own spans, so a building keeps its roof and its walls.
//! Tiles split by projected cell size, using the current camera and render resolution; one is
//! shown once made, its parent or children standing in until then. Where a column of real cubes
//! shows its ground the tiles' pixels are dropped (`fs_lod`, `Lod::mask`), so they fill in for
//! cubes not made or meshed yet (flying fast), and nowhere stand through them.

use std::collections::BinaryHeap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use glam::{DVec2, DVec3, IVec2, IVec3, Mat4};
use rustc_hash::{FxHashMap, FxHashSet};
use weft_abi::{BlockModel, FACE_DIRS, entry_kind as ek};

use crate::background;
use crate::chiacraft::mc_import::FarTerrain;
use crate::config;
use crate::content::{Content, StateInfo, content};
use crate::gpu_layout::terrain::lod as lod_gpu;
use crate::gpu_layout::{CORNERS, face, lod_box, lod_face, lod_record};
use crate::server::lod_tops::{LodColumn, Span, shows};

mod cache;
mod cache_pack;
mod cover;
mod intake;
mod detail;
mod forest;
mod merge;
// tile-key: skip (the cover recorder: no tile is shaped here; outside `lod/` so the tile key's file list stays)
#[path = "lod_replay.rs"]
pub mod replay;
// tile-key: end skip

/// Columns that differ from the terrain, as the server said.
type Columns = FxHashMap<IVec2, Arc<LodColumn>>;

/// Decode once on the tile workers. A large world's grid can exceed 100 MB unpacked.
type ImportGrid = std::sync::LazyLock<Option<FarTerrain>, Box<dyn FnOnce() -> Option<FarTerrain> + Send>>;

// A failed warm-cache probe goes back through normal coarse-first generation.
enum BuiltTile {
    Meshed(Arc<LodMesh>),
    /// chiacraft (lod-ab fast flight): no longer wanted when a worker came to it, not made.
    Dropped(TileKey),
    /// chiacraft: with its samples' CPU-made heights; (far-tree-cover, 12-07) whether its groves
    /// come from the CPU (`far_groves`), after it.
    /// A GPU-made tile: its ground's description, whether its groves come from the CPU (`far_groves`), and its
    /// grove job's number (`GROVE_SEQ`; 0: none known).
    Far(TileKey, Vec<i32>, bool, u64),
}

type TileResult = Result<BuiltTile, TileKey>;
/// chiacraft (lod-ab): compact (`server::lod_store`); upstream a `BTreeMap` of `Arc<LodColumn>`.
type SavedColumns = crate::server::lod_store::ColumnStore;

/// Cells a tile side.
pub const CELLS: i32 = 32;
/// Columns a tile is made from: its cells and one around them (for the walls at its edges).
pub const SAMPLES: usize = lod_gpu::SAMPLES as usize;
const SIDE: i32 = lod_gpu::SIDE as i32;
const BORDER: i32 = lod_gpu::BORDER as i32;
/// chiacraft (far-cover, 12-04): the far levels that get plant records (levels 1 and 2 a sampled
/// plant a cell, 2 and 4 blocks across): past level 0 the far hill stood as pale as bare ground
/// beside Bliss + DH (hv1202 r62: lit-grass px 62681 against 44138).
const FAR_PLANT_LEVELS: u32 = 2;

/// chiacraft (far-tree-cover, 12-08): the far levels that get plant records at this
/// `core:lod_detail`: `FAR_PLANT_LEVELS` at 4, and as many more as a lower detail moves the same
/// distance up the levels (`dist_rule`: its unit is `detail / 4` of 4's), so the plants reach as far
/// as at 4 in cells as coarse as the tile's. At detail 2 and 1 a savanna bank 400-1500 blocks off
/// stood bare where 4 had its plants (ftc25own1 hill_v3d4 against v3d2, v3d1).
fn far_plant_levels() -> u32 {
    // Read from `dist_rule`, so a pinned `core:lod_unit` (which no detail moves) adds none.
    let ((at_4, base, _), (here, ..)) = (dist_rule(0.0, 4.0), dist_rule(0.0, lod_detail()));
    let up = (at_4 / here).ln() / base.ln();
    let levels = FAR_PLANT_LEVELS + (up - 1e-6).ceil().max(0.0) as u32;
    // chiacraft (far-tree-cover, 12-09, `core:far_plant_min_px`): no level whose plants stand under
    // that many pixels tall in the middle of its band (`dist_level`: level L from unit * base^L to
    // unit * base^(L+1), its middle base^(L+0.5)): a 1-block record there is drawn for nothing
    // (Ronald 12-09: "if a plant is smaller than a pixel, one shouldn't draw it because it speeds up
    // things"; ftc47: levels past 2 added records and no cover). By the window's height and the
    // `core:fov` setting, not the live fov a sprint widens, which would remake every tile.
    let min_px = config::try_by_name("core:far_plant_min_px").map_or(1.0, config::get);
    let height = PLANT_SCREEN_H.load(std::sync::atomic::Ordering::Relaxed);
    if min_px <= 0.0 || height == 0 {
        return levels;
    }
    let fov = config::try_by_name("core:fov")
        .map_or(70.0, config::get)
        .clamp(10.0, 170.0);
    // Blocks off at which one block stands `min_px` tall.
    let reach = height as f64 / (2.0 * (fov.to_radians() / 2.0).tan()) / min_px;
    // The levels whose middles lie within it: base^(L+0.5) * unit <= reach.
    let shown = ((reach / here).ln() / base.ln() - 0.5).floor();
    if shown < 0.0 { 0 } else { levels.min(shown as u32) }
}

/// chiacraft (far-tree-cover, 12-09): the window's height in pixels, for `far_plant_levels`' cull (0
/// until the first frame: no cull).
static PLANT_SCREEN_H: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const GRID: usize = (CELLS + 2) as usize;
/// Words per sample and per tile coming back from the GPU.
const WORDS: usize = lod_gpu::WORDS as usize;
pub const LOD_WORDS_PER_TILE: usize = SAMPLES * WORDS;
const MAX_LEVEL: u32 = i32::BITS - 2 - CELLS.ilog2();

// tile-key: skip (root layout only, no change to tile contents)
const PANORAMA_ROOT: i32 = 8192;

/// Keep the same independent 8192-block roots from 512 through 2048 cubes.
/// A missing child otherwise holds a whole 32 km quadrant at 1024-block cells.
/// Beyond the menu range, grow roots again so even a manual reach spans
/// at most four root widths per radius. Both pick threads must agree.
fn root_level(reach: i32) -> u32 {
    let width = (reach.max(1) as u32).next_power_of_two();
    let root = width.min(PANORAMA_ROOT as u32).max(width / 4);
    root.ilog2().saturating_sub(CELLS.ilog2()).clamp(1, MAX_LEVEL)
}
// tile-key: end skip

/// chiacraft (saved-guess, 12-07): the cube columns of guesses the terrain thread dropped
/// (`terrain` `In::Saved`), for `Lod::check_dropped_cover`.
pub static DROPPED_GUESSES: std::sync::Mutex<Vec<IVec2>> = std::sync::Mutex::new(Vec::new());
/// At 32 blocks per cell, fine scenery is left to the more detailed levels.
const FAR_LEVEL: u32 = 5;

/// chiacraft (converge, 12-04): how long the view stays put before the tiles are picked as from
/// nothing (`still_pick`): `core:lod_split_keep`'s hold on tiles split on the way in let go, so a
/// stopped camera ends on one set whatever the path that led to it.
const STILL_PICK: Duration = Duration::from_millis(250);
const FAR_TILES_PER_FRAME: usize = 32;
/// Blocks under the land from where distant terrain is left out.
const UNDERGROUND: i32 = 32;
/// Tiles asked for and not back yet, at most.
const IN_FLIGHT: usize = 256;
/// chiacraft (job-backpressure, 12-06, the flight measure): how near the camera a fine tile (L0, L1)
/// counts as near: the cubes' reach at view 32 (504 blocks) and a quarter-tile ring past it.
const FINE_NEAR: f64 = 768.0;
/// Quads a tile may hold. Past this the index buffer does not cover the draw.
const MAX_QUADS: usize = 48_000;
/// More model boxes than this become one box around all of them.
const MAX_MODEL_BOXES: usize = 6;
/// Time taken to dither between a parent tile and its four children (the default of
/// `core:lod_fade_ms`).
const LOD_FADE: Duration = Duration::from_millis(250);

/// chiacraft (lod-ab N3, 11-29): `core:lod_fade_ms`, how long a tile fades between levels and far
/// tiles thin out over a column the cubes just took; 0 switches at once.
/// chiacraft (lod-ab, 12-01): `core:lod_flap_log` (debug, off): a tile shown again within 2 s of leaving
/// the shown set (a level flapping back and forth: the distant mountains' shape flicker) is logged
/// with its level, its distance and how long it was away.
fn flap_log() -> bool {
    config::try_by_name("core:lod_flap_log").is_some_and(|id| config::get(id) != 0.0)
}

/// chiacraft (farwater-depth, 12-06): `core:far_water_depth`, far water's depth over its ground (on by default).
pub(crate) fn water_depth() -> bool {
    config::try_by_name("core:far_water_depth").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (farwater-beds, 12-06): `core:far_water_beds`, imported lakes over their saved bed (on by default).
fn water_beds() -> bool {
    config::try_by_name("core:far_water_beds").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (far-inland-water, 12-15): `core:far_inland_water`, water a mod's decorations put over
/// columns above the sea (tarns, calderas' lakes) on far tiles too (on by default; far tiles made
/// after a change).
fn inland_water() -> bool {
    config::try_by_name("core:far_inland_water").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (far-water-match, 12-08): `core:far_water_blend`, far sea tops by a biome border mixing
/// the two waters' tints (on by default; far tiles made after a change).
pub(crate) fn water_blend() -> bool {
    config::try_by_name("core:far_water_blend").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (far-relief, 12-09): `core:far_span_ao`, a level-0 structure's far faces shaded at their
/// corners by the spans beside them, not the ground grid alone (on by default; in the far cache's key).
pub(crate) fn span_ao() -> bool {
    config::try_by_name("core:far_span_ao").is_none_or(|id| config::get(id) != 0.0) && ho_look()
}

/// chiacraft (lod-redesign stage 2, 12-10): `core:far_glass_see`, a level-0/1 far tile's see-through
/// blocks (glass, stained glass; not liquids) drawn in its `SURFACE` part, blended over what is behind
/// them as the cubes draw them, not as opaque walls (off by default; in the far cache's key).
pub(crate) fn far_glass_see() -> bool {
    config::try_by_name("core:far_glass_see").is_some_and(|id| config::get(id) != 0.0)
}

/// chiacraft (lod-redesign, 12-10): the sample's fourth word's top bit, set by `terrain.wgsl` `lod`
/// where a prefiltered cell's middle column lies under the sea and a corner reaches it or over
/// (`core:lod_prefilter_wet`): the soil depth under it is 15 bits (`SOIL_MASK`).
pub(crate) const WET_RAISED: u32 = 0x8000_0000;
const SOIL_MASK: u32 = 0x7FFF;

/// chiacraft (lod-redesign, 12-10): `core:lod_prefilter_wet`, a prefiltered cell (level 2 up) whose
/// middle column lies under the sea keeps its own ground, not its highest corner's: a shore corner
/// lifted it to dry land over water the finer tiles draw (Horizon gap: the seed-1 bay's far plants
/// on undrawn ground, maybe the laptop's horizon strips). On by default since 12-12 (Ronald); in the far cache's key.
pub(crate) fn prefilter_wet() -> bool {
    config::try_by_name("core:lod_prefilter_wet").is_some_and(|id| config::get(id) != 0.0)
}

/// chiacraft (lod-redesign, 12-10): `core:lod_wet_log`, a debug `load` line for each tile made at
/// level 2 or up with cells `WET_RAISED`: how many, and whether they were kept wet or drawn dry.
fn wet_log() -> bool {
    config::try_by_name("core:lod_wet_log").is_some_and(|id| config::get(id) != 0.0)
}

/// chiacraft (lod-redesign, 12-09): `core:ho_fades`, part F, one fade rule (on).
pub(crate) fn ho_fades() -> bool {
    config::try_by_name("core:ho_fades").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (lod-redesign, 12-09): `core:ho_look`, part L's master switch (`server::lod_tops::ho_look`).
pub(crate) fn ho_look() -> bool {
    crate::server::lod_tops::ho_look()
}

/// chiacraft (lod-redesign, 12-09): far-glass-cut's mix on cut-out cells (`world.wgsl` `lod_face_color`,
/// `scene.behind.w` bit 2048): `core:far_glass_dark` and part L (`core:ho_look`).
pub(crate) fn glass_cut() -> bool {
    glass_dark() && ho_look()
}

/// chiacraft (far-water-corners, 12-11): `core:far_water_corners`, a GPU-made far tile's water tops
/// tinted at each corner by that corner sample's own water and blended across the cell (`world.wgsl`
/// `far_vertex`), not one mean colour a cell: by a biome border the cells stood in hard straight steps
/// of the two waters (flyFresh2 202 s, the river's swamp band). Shared by the engine and the base pack.
/// Live.
pub(crate) fn water_corners() -> bool {
    config::try_by_name("core:far_water_corners").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (far-glass, 12-09): `core:far_glass_dark`, far windows mixed toward the dim room behind
/// them (`world.wgsl` `lod_face_color`; on by default, live).
pub(crate) fn glass_dark() -> bool {
    config::try_by_name("core:far_glass_dark").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (far-water-match, 12-08): the biome other than `own` found most within `r` cells of a cell
/// (`biome_at`, cell offsets; `r` 1 or 2, about the cubes' 4 blocks: `water_blend_r`) and, at each of
/// the cell's corners (x + 2 z, 0/1 each), the share of that biome in the 2r x 2r cells around the
/// corner in thirds (0..3, two bits a corner). `vs_lod` mixes the two waters by it at each corner
/// and interpolates, so the tint fades across the border as the cubes' 9x9 blend does (one colour a
/// cell drew the stepped edge; the far biome is a column's own, stepped as the import's). A tie
/// rounds toward the lower biome id, so both sides of a border give a corner the same mix. None
/// inside one biome, or for a biome past the 7 bits the record has for it (`lod_set_water_blend`).
fn water_blend_of(own: u32, r: i32, biome_at: impl Fn(i32, i32) -> u32) -> Option<(u32, u32)> {
    let mut seen = [(0u32, 0u32); 25];
    let mut kinds = 0;
    for dj in -r..=r {
        for di in -r..=r {
            let b = biome_at(di, dj);
            if b == own {
                continue;
            }
            match seen[..kinds].iter_mut().find(|(id, _)| *id == b) {
                Some((_, n)) => *n += 1,
                None => {
                    seen[kinds] = (b, 1);
                    kinds += 1;
                }
            }
        }
    }
    let &(other, _) = seen[..kinds]
        .iter()
        .max_by_key(|(id, n)| (*n, u32::MAX - *id))?;
    if other >= 128 {
        return None;
    }
    let all = (4 * r * r) as u32;
    let mut corners = 0;
    for c in 0..4 {
        let (cx, cz) = (c & 1, c >> 1);
        let mut n = 0;
        for dj in cz - r..cz + r {
            for di in cx - r..cx + r {
                n += (biome_at(di, dj) == other) as u32;
            }
        }
        // Thirds: 3n / all, a tie (x.5) toward the lower id's side.
        let (q, rem) = ((6 * n) / all, (6 * n) % all);
        let k = if q % 2 == 1 && rem == 0 { (q + u32::from(own > other)) / 2 } else { q.div_ceil(2) };
        corners |= k.min(3) << (2 * c);
    }
    Some((other, corners))
}

/// The cells `water_blend_of` looks across at `level`: about the cubes' 4 blocks, within the tile's
/// 2-cell border.
fn water_blend_r(level: u32) -> i32 {
    if level <= 1 { 2 } else { 1 }
}

/// `core:lod_split_keep`: how far over the split budget a tile split now may stay split (`select`).
/// chiacraft (lod-block-ring, 12-03): `core:lod_block_ring`, blocks past where the cubes end
/// (`view * 16 - 8`, as `lod_fade`) within which tiles are level 0; 0 off. The reach in blocks.
fn block_ring(view: i32) -> i32 {
    let r = config::try_by_name("core:lod_block_ring")
        .map_or(96.0, config::get)
        .max(0.0) as i32;
    if r == 0 || view <= 0 { 0 } else { view * 16 - 8 + r }
}

/// chiacraft (ringbudget, 12-03): `core:lod_ring_share` (0.75): the share of the far-tile
/// budget the selection may fill, in quads, before the block ring's splits stop (`select`). The
/// rest is room for fades, start-up overlap and spares (`ROOM_SHARE` 0.85 is where `make_room` lets
/// spares go).
fn ring_share() -> f64 {
    config::try_by_name("core:lod_ring_share").map_or(0.75, |id| config::get(id).clamp(0.0, 1.0))
}

/// A tile's quads before any of its level is made, by level, a little over the means measured on
/// the import (fcr, fcp2: 7.4-7.8k at level 0, 17.1k at 1, 10-11k above); only until the level's
/// mean is known. A flat 8k (fcp2) let the first selection, picked before any tile was made, ask
/// for 12.58M real quads under a 10M cap: uploads failed at once and the floor rose to 7.
fn guess_quads(level: u32) -> usize {
    match level {
        0 => 8_500,
        1 => 18_500,
        _ => 12_000,
    }
}
/// chiacraft (ringbudget, 12-03): the share of the far-tile memory the wanted set may fill, in quads;
/// the rest is room for fades (old and new tiles both held) and start-up overlap, so no upload fails.
const SELECT_SHARE: f64 = 0.8;

/// chiacraft (view-all, 12-06): `core:lod_all_around` (on): far-tile detail by distance all around the camera,
/// the same in every direction (`LodView::area_faced`): each tile split as if the camera faced it, the frustum
/// only ordering what is asked first (`pick`). Off: split by the screen area each tile covers now, as before:
/// only tiles in the frustum split, so behind and beside the camera only the coarsest roots were wanted, and a
/// turn asked that side's fine tiles (and their trees) from scratch (Turn stutter 12-06: 886 new tiles a turn;
/// Ronald: "flying around in mc and dh and looking around etc is all perfect no popin").
/// chiacraft (lodturn, 12-07): `core:lod_turn_free` (on): with the far tiles picked all around the camera, a turn in
/// place picks nothing again (`LodView::same_place`).
fn turn_free() -> bool {
    config::try_by_name("core:lod_turn_free").is_none_or(|id| config::get(id) != 0.0)
}

fn all_around() -> bool {
    config::try_by_name("core:lod_all_around").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (lodall turn fog, 12-08): `core:lod_cut_keep` (on). A pick after a turn past 90 degrees (a
/// "cut") cleared the shown far tiles, so every tile of the new view counted as shown for the first time and
/// came out of the fog (`core:lod_first_fade_ms`, 500 ms): tfallnw9's white far view for 0.47 s after its
/// 180-degree turn at 20x, frames 701-729. With it, all around the camera (whose pick has no direction) a cut
/// keeps the shown tiles and fades like any pick; facing only, a cut's tiles show at once, as before the
/// first fade. Off: as before.
fn cut_keep() -> bool {
    config::try_by_name("core:lod_cut_keep").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (fardist, 12-07): `core:lod_by_distance` (on): all around the camera a far tile's level comes
/// from its distance alone, as Distant Horizons' rule, `level = floor(ln(d / unit) / ln(base))`, a tile
/// split now kept split down to one level finer (`select_by_distance`); off: the screen-area split under
/// the leaf budget, as before.
fn by_distance() -> bool {
    // Tests call `select_by_distance` itself; `select_path` there keeps the screen-area rule.
    !cfg!(test) && config::try_by_name("core:lod_by_distance").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (fardist): `core:lod_unit` and `core:lod_base`, the distance rule's first band and its growth;
/// 0 picks by reach: DH's MEDIUM (192, 2) to 2048 blocks of far view, its HIGH (256, 2.2) past it.
/// chiacraft (lodall, 12-07): the picked unit scales with `core:lod_detail` (`detail`, 1-4): 4 is the
/// unit above, 2 (phones, Low) half of it, so each tile goes about one level coarser, as the screen-area
/// rule's `tiles_per_screen` did with it. Only far tiles: the third value keeps the detail-4 unit's
/// first band at level 0 (Manager 12-07: the handover next to the cubes stays L0 at every preset; Low's
/// and Medium's cubes end at 96 and 128 blocks, inside it). A `core:lod_unit` set by hand is taken as it is.
fn dist_rule(reach: f64, detail: f64) -> (f64, f64, f64) {
    let read = |name: &str| config::try_by_name(name).map_or(0.0, config::get);
    let (unit, base) = (read("core:lod_unit"), read("core:lod_base"));
    let (auto_unit, auto_base) = if reach <= 2048.0 { (192.0, 2.0) } else { (256.0, 2.2) };
    let base = if base > 1.0 { base } else { auto_base };
    if unit > 0.0 {
        return (unit, base, unit);
    }
    (auto_unit * (detail.clamp(1.0, 4.0) / 4.0), base, auto_unit)
}

/// `core:lod_detail`, 4 unset.
fn lod_detail() -> f64 {
    config::try_by_name("core:lod_detail").map_or(4.0, config::get)
}

/// The level a tile wants at `d` blocks (`dist_rule`: unit, growth, and the distance kept at level 0).
fn dist_level(d: f64, (unit, base, near): (f64, f64, f64)) -> u32 {
    if d <= unit.max(near) { 0 } else { ((d / unit).ln() / base.ln()).floor().max(0.0) as u32 }
}

/// chiacraft (farpath, 12-07): `core:lod_path_ms` in seconds; 0 off.
fn path_secs() -> f64 {
    config::try_by_name("core:lod_path_ms").map_or(3.0, |id| config::get(id).max(0.0) / 1000.0)
}

/// chiacraft (farpath, 12-07): the flight ahead of `view`, `core:lod_path_ms` of the smoothed velocity
/// (`ahead`), at most 4096 blocks or the reach; none standing, with the setting 0, or in unit tests
/// (the velocity is the process's). Without it the land ahead refined one level per round trip of its
/// parent (L8 to L0, eight trips): at 20x on dev seed 1 Ultra, level 5+ tiles covered up to 66% of
/// the land within about 100 blocks ahead (DH scorecard fmultraon, 12-06).
fn flight_path(view: LodView) -> Option<(DVec2, DVec2)> {
    if cfg!(test) {
        return None;
    }
    let secs = path_secs();
    let from = DVec2::new(view.pos.x, view.pos.z);
    let path = ahead::path(from, secs, (view.reach as f64).min(4096.0));
    (secs > 0.0 && path.0.distance_squared(path.1) > 1.0).then_some(path)
}

fn split_keep() -> f64 {
    config::try_by_name("core:lod_split_keep").map_or(0.125, |id| config::get(id).max(0.0))
}

/// `core:lod_trim_recent_ms`: how long a far tile that left the shown set is kept from `trim`.
fn trim_recent() -> Duration {
    config::try_by_name("core:lod_trim_recent_ms")
        .map_or(Duration::from_millis(3000), |id| Duration::from_millis(config::get(id).max(0.0) as u64))
}

/// chiacraft (firstfog, 12-09): `core:lod_first_frame_fogged`. A far tile's first fade starts just
/// past 1.0 (`FIRST_FADE_MIN`), fully fogged, not at 1.0: the shader's `first_fade` takes 1.0 and
/// under for a cross-fade's dither value and draws the tile as it is. Every tile new to the shown set
/// with no fade of its own (mostly far land behind hills and at the reach, under full fog) drew whole
/// for its first frame: the one-frame towns over the horizon at 20x (tfallPEw f268, f525, f716;
/// FLCq with `core:lod_horizon=0`: more, f268, f513, f773). Off: from 1.0, as before.
fn first_frame_fogged() -> bool {
    config::try_by_name("core:lod_first_frame_fogged").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (holeprobe, 12-09): `core:lod_first_fade_dither`. A tile's first fade (no tile of its
/// own to fade from) comes in by the cross-fade's dither instead of out of the fog colour: a far tile
/// shown late against the sky behind a ridge came in as a fog-grey silhouette growing for 500 ms
/// (FF1a f778-781, f1186-1189, the Manager), where a dither shows what is behind it till it is whole.
/// On by default (Ronald 12-09, HP0a/HP1a pair).
fn first_fade_dither() -> bool {
    config::try_by_name("core:lod_first_fade_dither").is_none_or(|id| config::get(id) != 0.0)
}

/// The least first-fade progress `Lod::solid_fade` gives (`first_frame_fogged`).
const FIRST_FADE_MIN: f32 = 0.001;

/// chiacraft (lod-handover, 12-07): `core:lod_first_fade_ms`, how long a tile shown for the first
/// time takes to come out of the fog (0: at once, as before). 150 ms since firstfade150 (12-09,
/// Ronald's pick: dithered in over 500 ms, late far land read as a pale ghost for ~25 frames at 20x).
fn first_fade_len() -> Duration {
    config::try_by_name("core:lod_first_fade_ms")
        .map_or(Duration::from_millis(150), |id| Duration::from_millis(config::get(id).max(0.0) as u64))
}

fn fade_len() -> Duration {
    let time = config::try_by_name("core:lod_fade_ms").map_or(LOD_FADE, |id| Duration::from_millis(config::get(id).max(0.0) as u64));
    // chiacraft (lod-coarsen, 12-07): `core:lod_fade_min_frames`, at least that many frames of the
    // smoothed frame time (`FRAME_US`, set by `Lod::update`), so a slow frame rate still fades.
    let frames = config::try_by_name("core:lod_fade_min_frames")
        .map_or(15.0, config::get)
        .max(0.0) as u32;
    let frame = Duration::from_micros(FRAME_US.load(std::sync::atomic::Ordering::Relaxed));
    if time.is_zero() { time } else { time.max(frame.saturating_mul(frames)) }
}

/// chiacraft (lod-coarsen, 12-07): the smoothed frame time in µs for `fade_len`'s frame floor
/// (each frame capped at 100 ms: one hitch doesn't stretch every fade).
/// chiacraft (ancestor drop, two-class cap, 12-11): shown splits the cap merged (`select_by_distance`):
/// since the last `lod held` line, and since the last `lod cap` line (each second).
static SHOWN_HELD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SHOWN_HELD_SECOND: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// chiacraft (two-class cap): new (not shown) splits the cap held, since the last `lod cap` line.
static NEW_HELD_SECOND: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FRAME_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// chiacraft (lod-coarsen, 12-07): `core:lod_coarsen_fade`.
/// chiacraft (lod-redesign, 12-10, `core:ho_cells_past_ring`): with part R's ring on (`core:ho_ring` under 1),
/// how far from the camera's cube column the cubes are counted as standing in front of the far tiles: the
/// ring's least radius (the reach times `core:ho_ring`) plus the cubes' band, in blocks. None: the whole load
/// reach, as before. Past it a tile is made in whole cells (`wants_cells`) and no column counts as covered
/// (`cubes_cover`): the one-column tiles there, structures a box a column, showed as the laptop's grey
/// pole field (tlRG1ac M1/N5) once the ring came in from where the cubes had covered them.
fn cells_reach(view: i32) -> Option<i32> {
    if !cells_past_ring() {
        return None;
    }
    let ring = config::try_by_name("core:ho_ring").map_or(1.0, |id| config::get(id).clamp(0.05, 1.0) as f32);
    if ring >= 1.0 {
        return None;
    }
    let reach = (view * 16 - 8).max(0) as f32;
    Some((reach * ring) as i32 + super::world_render::fade_band() as i32)
}

fn cells_past_ring() -> bool {
    // Off under test like `memory_soft`: the far-tile tests check the one-column near band as before.
    !cfg!(test)
        && config::try_by_name("core:ho_cells_past_ring").is_some_and(|id| config::get(id) != 0.0)
        && config::try_by_name("core:ho_ring").is_some_and(|id| config::get(id) < 1.0)
}

fn coarsen_fade() -> bool {
    config::try_by_name("core:lod_coarsen_fade").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (partfade, 12-09): `core:lod_partial_refine_fade` (on): a far tile split into children that cover
/// only part of it (at the reach's edge, past which they aren't picked, or at the hide disc) fades out over
/// them, as a whole group does. Off: it went in one frame and its children came in from the fog over
/// `core:lod_first_fade_ms` (tfallO1: the horizon band was haze for 0.4 s after a turn-back).
fn partial_refine_fade() -> bool {
    config::try_by_name("core:lod_partial_refine_fade").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (lod-coarsen, 12-07, `core:hole_log`): why far tiles left the picture in one frame.
const CUT_WHY: [&str; 6] = [
    "coarsen over part of the parent (coarsen fade off)",
    "coarsen under a fading ancestor",
    "coarsen reversing a refine that had just begun",
    "dropped with nothing shown in its place",
    "fading tile not made (let go while it fades)",
    "shown tile remade in place (a stale tile's new quads)",
];
/// Extra face records kept on the GPU when a tile leaves the selected tree (32 MiB).
const SPARE_QUADS: usize = (32 << 20) / 16;
/// chiacraft (lod-ab fast flight, 11-29): `make_room` keeps the far-tile budget under this
/// share, so an upload never finds it full.
const ROOM_SHARE: f64 = 0.85;
/// chiacraft (farbook 12-07, review 15, `core:room_batch`): the first `make_room` of a frame that
/// finds the budget over `ROOM_SHARE` lets go down to this share in one batch (one keep set, one
/// sort), so the frame's other uploads find room without rebuilding and sorting again.
const ROOM_BATCH: f64 = 0.75;
/// chiacraft (farevict, 12-07, LOD study #2): with `keep_spares`, spares go only over this share of the
/// far memory (Voxy's `NodeCleaner`, 75%).
const EVICT_SHARE: f64 = 0.75;

/// chiacraft (farevict): `core:lod_keep_spares` (on): far tiles no longer wanted stay until the far memory is
/// over `EVICT_SHARE` (`trim`); off: a few spares by count and quads, as before.
fn keep_spares() -> bool {
    !cfg!(test) && config::try_by_name("core:lod_keep_spares").is_none_or(|id| config::get(id) != 0.0)
}
/// After this far below the cave mouth the diffuse sky is gone.
const CAVE_LIGHT_REACH: i32 = 15;

/// A tile: its level and place in the grid of its level's tiles.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct TileKey {
    pub level: u32,
    pub x: i32,
    pub z: i32,
}

impl TileKey {
    /// Width in blocks.
    pub fn size(self) -> i32 {
        CELLS << self.level
    }

    /// Lowest block corner (x, z).
    pub fn origin(self) -> IVec2 {
        IVec2::new(self.x, self.z) * self.size()
    }

    fn scale(self) -> i32 {
        1 << self
            .level
            .saturating_sub(crate::gpu_layout::lod_draw::PACKED_LEVEL)
    }

    fn parent(self) -> TileKey {
        TileKey { level: self.level + 1, x: self.x.div_euclid(2), z: self.z.div_euclid(2) }
    }

    /// Its ancestor at `level` (itself at its own level or above).
    fn ancestor_at(self, level: u32) -> TileKey {
        let up = level.saturating_sub(self.level) as i32;
        TileKey { level: self.level.max(level), x: self.x >> up, z: self.z >> up }
    }

    fn children(self) -> [TileKey; 4] {
        std::array::from_fn(|i| TileKey { level: self.level - 1, x: self.x * 2 + (i as i32 & 1), z: self.z * 2 + (i as i32 >> 1) })
    }

    /// Nearest and farthest horizontal distance from `p` (x, z) to it.
    pub(super) fn distance(self, p: glam::DVec2) -> (f64, f64) {
        let lo = self.origin().as_dvec2();
        let hi = lo + glam::DVec2::splat(self.size() as f64);
        let near = (lo - p).max(p - hi).max(glam::DVec2::ZERO).length();
        let far = (p - lo).abs().max((p - hi).abs()).length();
        (near, far)
    }
}

// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
/// chiacraft (lod-ab 11-29, diagnostic): `WEFT_LOD_TRACE=<blocks>` logs each tile asked within that
/// many blocks of the camera through its steps (asked, columns, cache, GPU queue, dispatch, made,
/// meshed, uploaded) with the time since it was asked and its distance to the camera now, to see where
/// the time goes for the nearest tiles after a fast flight stops. Off (one check) without the variable.
/// chiacraft (lod-ab 11-29, fast flight N1): where the camera will be. A smoothed velocity gives a
/// lead point `core:load_ahead_ms` ahead (0: none); the loading queues (far tiles asked and uploaded,
/// GPU cubes and tiles, cubes finished) score work by its distance to the stretch from the camera to
/// that point, so terrain the flight is heading into is in flight before it gets there, and at a
/// stop (no velocity) it is plain nearest first. Cesium, Battlefield 3 and Luanti look ahead too.
pub mod ahead {
    use std::sync::Mutex;
    use std::time::Instant;

    use glam::{DVec2, DVec3};

    struct State {
        at: Option<(Instant, DVec3)>,
        velocity: DVec3,
        lead: DVec2,
        cam: DVec2,
    }

    static STATE: Mutex<State> = Mutex::new(State { at: None, velocity: DVec3::ZERO, lead: DVec2::ZERO, cam: DVec2::ZERO });

    fn lead_secs() -> f64 {
        crate::config::try_by_name("core:load_ahead_ms").map_or(400.0, crate::config::get) / 1000.0
    }

    /// Once a frame, from the render thread.
    pub fn update(cam: DVec3) {
        let now = Instant::now();
        let mut s = STATE.lock().unwrap();
        if let Some((t, p)) = s.at {
            let dt = (now - t).as_secs_f64();
            let step = cam - p;
            // A teleport or a long stall says nothing of the flight.
            if step.length() > 512.0 || dt > 0.5 {
                s.velocity = DVec3::ZERO;
            } else if dt > 0.0 {
                // About a quarter second of smoothing at 60-240 fps.
                let k = (dt / 0.25).min(1.0);
                // Don't keep prioritizing terrain behind a braking or reversing player.
                let v = step / dt;
                let horizontal = DVec2::new(v.x, v.z);
                let old = DVec2::new(s.velocity.x, s.velocity.z);
                let reset = super::super::streaming::setting("core:stream_predict", 1.0) != 0.0
                    && old.length_squared() > 16.0 && (horizontal.length_squared() < 1.0 || horizontal.dot(old) < 0.0);
                s.velocity = if reset { DVec3::ZERO } else { s.velocity.lerp(v, k) };
            }
        }
        s.at = Some((now, cam));
        let lead = (s.velocity * lead_secs()).clamp_length_max(512.0);
        s.cam = DVec2::new(cam.x, cam.z);
        s.lead = s.cam + DVec2::new(lead.x, lead.z);
    }

    /// The camera and the lead point (x, z), the same when standing or with `core:load_ahead_ms` 0.
    pub fn points() -> (DVec2, DVec2) {
        let s = STATE.lock().unwrap();
        (s.cam, s.lead)
    }

    /// Distance from `p` to the stretch from `a` to `b`.
    pub fn to_stretch(p: DVec2, (a, b): (DVec2, DVec2)) -> f64 {
        let ab = b - a;
        let t = if ab.length_squared() > 1e-9 { ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
        p.distance(a + ab * t)
    }

    /// chiacraft (farpath, 12-07): the stretch the camera flies over in `secs` at its smoothed velocity
    /// from `from` (x, z), at most `max` blocks long; `from` twice when standing.
    pub fn path(from: DVec2, secs: f64, max: f64) -> (DVec2, DVec2) {
        let v = STATE.lock().unwrap().velocity;
        (from, from + (DVec2::new(v.x, v.z) * secs).clamp_length_max(max))
    }

    /// The horizontal speed now, blocks a second (for logs).
    pub fn speed() -> f64 {
        let v = STATE.lock().unwrap().velocity;
        DVec2::new(v.x, v.z).length()
    }

    /// chiacraft (lod-backpressure, 12-07): the smoothed velocity, blocks a second.
    pub fn velocity() -> DVec3 {
        STATE.lock().unwrap().velocity
    }
}
// tile-key: end skip

/// chiacraft (lod-backpressure, 12-07, study #3 "back-pressure the detail, coarse cover first"):
/// what `Lod::request` holds back while the queue is full or the camera is fast. Voxy asks for fewer
/// new meshes as its queue fills (`50 * (1 - pending/4000)^2` a frame); Distant Horizons loads
/// coarsest first and pauses generation in fast flight; Cesium drops requests that will be off screen
/// when they arrive (`cullRequestsWhileMoving`). Methods only, no code taken.
/// - `core:lod_fine_throttle`: tiles finer than one level past the cubes' reach ("fine") asked at
///   most `FINE_PER_FRAME * (1 - pending/IN_FLIGHT)^2` a request; the coarser ones as before.
/// - `core:lod_fine_speed`: above it, no fine tile is asked (their parents cover).
/// - `core:lod_cover_first`: tiles that would leave a hole (not made, no made parent, not covered by
///   made children) asked first, whatever their distance.
/// - `core:lod_cull_moving`: above it, a tile that is not hole cover and would be off screen or behind
///   when it arrives (the camera moved on by its velocity times the smoothed ask-to-made time) is not
///   asked; asked again when the view brings it back.
pub(super) mod backpressure {
    use crate::config;

    pub const FINE_PER_FRAME: f64 = 32.0;

    fn get(name: &str, default: f64) -> f64 {
        config::try_by_name(name).map_or(default, config::get)
    }

    pub fn throttle() -> bool {
        get("core:lod_fine_throttle", 1.0) != 0.0
    }

    pub fn fine_speed() -> f64 {
        get("core:lod_fine_speed", 0.0)
    }

    pub fn cover_first() -> bool {
        get("core:lod_cover_first", 1.0) != 0.0
    }

    /// chiacraft (lod-error-order, 12-11): `core:lod_error_order` (on). Holes on screen first, then by the
    /// error of what is drawn there now, biggest first (`Lod::error_ranked`); no fine quota. tfallTP1d1: at a
    /// stop after a /tp the queue sat at 252 of 256 (239 waiting for the GPU), the quota let about one L0 a
    /// frame through ("fine held 112763" in 10 s) and the 248-490 b ring stood under L5-L7 boxes 6-8 s.
    pub fn error_order() -> bool {
        get("core:lod_error_order", 1.0) != 0.0
    }

    pub fn cull_speed() -> f64 {
        get("core:lod_cull_moving", 20.0)
    }

    /// Whether the camera is faster than `limit` (blocks a second; 0: never).
    pub fn fast(limit: f64) -> bool {
        limit > 0.0 && super::ahead::speed() > limit
    }

    /// Fine tiles a request may ask with `pending` tiles in flight of `cap`.
    pub fn fine_allowed(pending: usize, cap: usize) -> usize {
        let free = 1.0 - (pending as f64 / cap.max(1) as f64).min(1.0);
        (FINE_PER_FRAME * free * free).ceil() as usize
    }
}

/// chiacraft (lod-ab, 12-02): `core:hide_reach` (on). Off, the far tiles' hole around the camera
/// is the whole near disc (before lod-20x item 2), whatever the cubes show.
fn hide_reach() -> bool {
    crate::config::try_by_name("core:hide_reach").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (turnback-eye, lod code review 12-07 #6): `core:hide_keep` (on). The pick's `hide` is
/// held (`Lod::held_hide`): it shrinks at once, but grows only by `HIDE_STEP` or once it has stood
/// `HIDE_SETTLE`, and a change of it no longer clears the tiles kept for turning back
/// (`remembered`). Off: as before, every 16-block step of `covered_reach` (many a second in flight
/// and while the cubes fill in at a stop) cleared them and re-picked, so a turn after a flight asked
/// that side again and it popped.
/// chiacraft (turnback-eye, lod code review 12-07 #7): `core:mask_budget` (ms a frame, 1). The far
/// mask's columns are redone from a queue, nearest first, until the frame's budget is spent (at least
/// 16), and a change of its height range shifts the bits it holds instead of asking every column
/// again; columns come into the window as not shown (far tiles stand in) until their turn. 0: as
/// before, every changed column and the whole window at once (te2a0: 224-421 ms frames at view 64).
fn mask_budget() -> Option<Duration> {
    let ms = crate::config::try_by_name("core:mask_budget").map_or(1.0, crate::config::get);
    (ms > 0.0).then(|| Duration::from_secs_f64(ms as f64 / 1000.0))
}

/// chiacraft (farbook 12-07): `made_quads` summed by level (quads, tiles).
fn level_sums(made: &FxHashMap<TileKey, u32>) -> [(usize, usize); MAX_LEVEL as usize + 1] {
    let mut sum = [(0usize, 0usize); MAX_LEVEL as usize + 1];
    for (k, &q) in made {
        let e = &mut sum[k.level as usize];
        *e = (e.0 + q as usize, e.1 + 1);
    }
    sum
}

/// chiacraft (farbook 12-07): a `core:` on/off switch by name, on when not registered.
fn flag(name: &str) -> bool {
    crate::config::try_by_name(name).is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (memsoft, 12-10): `core:lod_memory_soft`, a failed far-tile upload no longer raises the
/// memory floor (`memory_pressure`: the failed tile's level + 1 for the whole view, every drawn tile
/// finer than that dropped, held 10-160 s). It frees spares, then tiles off screen, farthest first,
/// never one on screen, and lowers the pick's share of the budget (`select_share`) a step, so the
/// next pick coarsens the farthest splits first; it climbs back a step when the step fits (`SOFT_CLIMB`,
/// checked each second). tlRG0ac (laptop, 10x): one L4 upload failure at 835.1 s set floor 5, the tiles shown
/// went from 2006 to 27 and stayed L5+ for 20 s while the budget sat at 8% used.
fn memory_soft() -> bool {
    !cfg!(test) && config::try_by_name("core:lod_memory_soft").is_some_and(|id| config::get(id) != 0.0)
}

/// chiacraft (ancestor drop, 12-10): `core:lod_drop_covered` (off until proven). A split tile in the
/// pick's tree whose children have all been shown, not fading, for `DROP_HOLD` leaves `wanted` (its mesh
/// becomes a spare); the roots and their children (`DROP_KEEP` levels) stay. A split is charged its parent
/// too while that still covers. tlACMac held 87% of the far memory as picked tiles at share 0.60: every
/// ancestor of every leaf was resident, uncharged by the cap. Off under test.
fn drop_covered() -> bool {
    !cfg!(test) && config::try_by_name("core:lod_drop_covered").is_some_and(|id| config::get(id) != 0.0)
}
/// chiacraft (standin-local, 12-10): `core:lod_standin_local` (on by default since 12-12, DF pair). A root (the top level) the
/// tree needs that isn't ready puts stand-ins (the shown tiles' ancestors) only over its own quad, not the
/// whole view's, and memsoft never frees a root. One root missing, a new one entering range in flight for
/// 163 ms or one freed for room, held 200-300 stand-ins view-wide, and its arrival rebuilt the whole shown set
/// in one frame (tlDTac 539.805 s: 1426 -> 1214 shown, the cap unchanged; the slabs started there). Off under test.
fn standin_local() -> bool {
    !cfg!(test) && config::try_by_name("core:lod_standin_local").is_some_and(|id| config::get(id) != 0.0)
}
/// chiacraft (ancestor drop): how long a split tile's children must all be shown before it is let go.
const DROP_HOLD: Duration = Duration::from_secs(2);
/// chiacraft (ancestor drop): the levels from the top whose tiles stay wanted though covered.
const DROP_KEEP: u32 = 2;

/// chiacraft (split order, 12-10): `core:lod_split_near_edge` (on), the distance pick
/// (`select_by_distance`) splits tiles nearest first by their near edge, not their centre. Off under test.
fn split_near_edge() -> bool {
    !cfg!(test) && config::try_by_name("core:lod_split_near_edge").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (pickcost, 12-10): `core:lod_pick_real_cost` (on), the pick counts tiles at their real
/// cost and leaves room for stand-ins and fades (`Lod::pick_quads`, `Lod::pick_cap`). Off under test.
fn pick_real_cost() -> bool {
    !cfg!(test) && config::try_by_name("core:lod_pick_real_cost").is_none_or(|id| config::get(id) != 0.0)
}
/// chiacraft (memsoft): each failed upload lowers the pick's share by this, down to `SOFT_SHARE_MIN`.
const SOFT_SHARE_STEP: f64 = 0.1;
const SOFT_SHARE_MIN: f64 = 0.4;
/// chiacraft (headroom climb, 12-10): a lowered share comes back a step at a time, each only when it
/// fits: the memory held by tiles shown, wanted, standing in or fading (spares left out: they go first
/// when room is made) plus the step plus `SOFT_CLIMB_MARGIN` must stay under `ROOM_SHARE`, after
/// `soft_wait` calm (no failed upload). A failure within `SOFT_TRIAL` of a step doubles the wait
/// (`SOFT_CLIMB` up to `SOFT_WAIT_MAX`); a step that holds `SOFT_TRIAL` sets it back. Replaces the
/// under-50% lift, which never came (trim keeps spares at 75-93%: tlMS1ac held 0.6, then 0.4, to the
/// end), and the plain 10 s climb, which overflowed at rest every step (tlTIPac: 20 refused uploads,
/// ~780 tiles freed every 10 s at 99% used).
const SOFT_CLIMB: Duration = Duration::from_secs(10);
const SOFT_TRIAL: Duration = Duration::from_secs(5);
const SOFT_WAIT_MAX: Duration = Duration::from_secs(160);
const SOFT_CLIMB_MARGIN: f64 = 0.05;

/// chiacraft (holeprobe, 12-09): `core:lod_hole_probe`, `Lod::log_holes` on (log only).
fn hole_probe() -> bool {
    crate::config::try_by_name("core:lod_hole_probe").is_some_and(|id| crate::config::get(id) != 0.0)
}

// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
/// chiacraft (rs1 cover, 12-11, the fold): how long room-making keeps a ready ancestor a shown tile it freed
/// left in its place (`Lod::cover_held`), at most.
const COVER_HOLD: Duration = Duration::from_secs(10);
/// chiacraft (tp-ghost probe, 12-12, `core:hole_log`): a camera step longer than this in one frame is a teleport...
const TP_STEP: f64 = 512.0;
/// ...and `Lod::tp_probe` writes a line every frame for this long after it.
const TP_PROBE: Duration = Duration::from_millis(500);
/// ...then one a second until this long after it (tpG1 tp2: a coarse shell stood over finished cubes 7 s on).
const TP_PROBE_LONG: Duration = Duration::from_secs(8);
/// chiacraft (near lane, 12-12, `core:lod_near_lane`, off): `IN_FLIGHT`'s last `NEAR_LANE` slots are kept for
/// tiles within `NEAR_LANE_REACH` of the camera (nearest edge), which are asked before the rest and started
/// first (`jobs::Lane`). tfCEb1 tpopen: the 256 slots were filled at +0.5 s by farther tiles (the 4-thread
/// start pool flat out, 252 in flight), so the children the L6 box under the camera needed, wanted from +1.5 s
/// (rank ~84), were asked only at +3.2 s and the box stood 4.9 s (Glitch finder: pink crown box f3-f301). Far
/// tiles keep `IN_FLIGHT - NEAR_LANE`; near ones may take the whole cap, never past it.
const NEAR_LANE: usize = 32;
const NEAR_LANE_REACH: f64 = 256.0;
fn near_lane() -> bool {
    config::try_by_name("core:lod_near_lane").is_some_and(|id| config::get(id) != 0.0)
}
/// A parent on the camera path can replace its coarse cover only when all required
/// children have coverage. In tfLR1 the last missing L6 sibling was 2727 blocks away.
/// Only promote existing requests, never add to the wanted tree or cross a root.
fn camera_sibling(key: TileKey, camera: TileKey, max_level: u32) -> bool {
    key.level < max_level && key.parent() == camera.ancestor_at(key.level + 1)
}

/// chiacraft (soft tp, 12-12, `core:lod_soft_tp`, off): for `SOFT_TP_FAST` after a teleport memsoft checks
/// every `SOFT_TP_EVERY`, not once a second. tfCEb1: its check at the teleport saw the old spot's tiles
/// (98% used, 98% picked) and the next came 1 s later (8% picked, 69% spare -> up a step), so the share
/// stood at 0.70 and 51 splits were held by the cap till +1.5 s, the box under the camera among them.
const SOFT_TP_FAST: Duration = Duration::from_secs(2);
const SOFT_TP_EVERY: Duration = Duration::from_millis(200);
fn soft_tp() -> bool {
    config::try_by_name("core:lod_soft_tp").is_some_and(|id| config::get(id) != 0.0)
}
// tile-key: end skip

/// chiacraft (TP1, 12-11): `core:lod_remake_swap` (on), a shown far tile made again swaps when its groves are in.
fn remake_swap() -> bool {
    crate::config::try_by_name("core:lod_remake_swap").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (TP1, 12-11): `core:lod_keep_recent` (off since tfallTP1sA/sB), `keep_partial` holds groups drawn within `KEEP_RECENT`.
fn keep_recent() -> bool {
    crate::config::try_by_name("core:lod_keep_recent").is_none_or(|id| crate::config::get(id) != 0.0)
}

const KEEP_RECENT: Duration = Duration::from_secs(2);

/// chiacraft (masked parent, 12-11): `core:lod_masked_parent` (off, and off when unregistered): a parent not drawn
/// last frame whose children cover only part of it keeps its drawn descendants and draws only the quadrants none of
/// its children draws (`cover`, `MaskedParent`). Off: it took every drawn tile under it (tfEOc1c: a new L7 took 410
/// drawn L0s at the corner opening).
fn masked_parent() -> bool {
    crate::config::try_by_name("core:lod_masked_parent").is_some_and(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (masked parent): parents masked in a cover pass (`cover`), and quadrants a masked parent draws over a child
/// drawn in part (its tiles kept over the parent there), for the `lod masked` line.
static MASKED_MADE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static MASKED_PARTIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A tile's area in level-0 tiles.
fn tile_area(key: TileKey) -> u64 {
    1u64 << (key.level * 2)
}

/// chiacraft (masked parent, `core:lod_masked_parent`): a parent drawn beside the shown set, never in it (`frontier`
/// keeps no tile with its descendant: the fades are grouped by that), over the quadrants its children leave.
#[derive(Clone, Copy, Debug)]
struct MaskedParent {
    /// The quadrants (bit x + 2 z) its children's tiles draw, left out of it.
    kids: u8,
    /// Quadrants its children only now took: still drawn till `held_until`, while those children fade in.
    held: u8,
    held_until: Instant,
    /// When it was first drawn (its fade in, as a first-shown tile's).
    shown: Instant,
    /// When the cover stopped masking it, and whether it is in the shown set now (drawn whole: kept solid
    /// over its fade there), else it fades out as the tiles of a coarsening fade do.
    leaving: Option<(Instant, bool)>,
}

/// chiacraft (masked parent): which parents are masked over which quadrants (order aside), for the shadow cascade.
fn masked_sig(list: &[(TileKey, u8, f32)]) -> (usize, u64) {
    let sum = list.iter().fold(0u64, |s, &(key, quads, _)| {
        let mut h = DefaultHasher::new();
        (key, quads).hash(&mut h);
        s.wrapping_add(h.finish())
    });
    (list.len(), sum)
}

impl MaskedParent {
    /// The quadrants it draws at `now`.
    fn quads(&self, now: Instant) -> u8 {
        let held = if now < self.held_until { self.held } else { 0 };
        (!self.kids | held) & 15
    }
}

/// chiacraft (hysteresis cap, 12-11): a split above a shown tile takes the far-tile cap in order as if this many
/// times nearer (`select_by_distance`, under `core:lod_drop_covered`).
const SHOWN_DISCOUNT: f64 = 2.0;

/// chiacraft (cap edge, 12-12): a split the last pick did not make takes the far-tile cap only up to this share of
/// it (`select_dist`, without `core:lod_drop_covered`); one it made keeps the whole cap. The tile sizes the cap
/// counts move by thousands of quads a frame as tiles land, and with no band the edge split flipped every pick
/// (tfGCe1 at face 374: tree 4501 <-> 4504 at 17.62M of 17.62M, ~300 picks and 43,631 flaps in the run, ~6200 tiles
/// a 10 s let go for room and asked again). 3% is ~530k quads at face 374, far over a frame's wobble.
const CAP_BAND: f64 = 0.97;

/// chiacraft (TP1, 12-11): groups `cover` kept only because they were drawn within `KEEP_RECENT` (not last frame),
/// summed over picks since the last `lod held tiles` line.
static RECENT_HOLDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// chiacraft (merge hold, 12-11): `core:lod_merge_hold` (off since tlMHac), a tile the pick merged to (a leaf now, its finer
/// tiles shown last frame) that isn't made yet keeps last frame's tiles under it till it is (`Lod::cover`).
fn merge_hold() -> bool {
    crate::config::try_by_name("core:lod_merge_hold").is_some_and(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (merge hold, 12-11): tiles `cover` kept as last drawn under a coarser tile not made yet, and the
/// most at once, since the last `lod remake swap` line.
static MERGE_HOLDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static MERGE_HOLD_TILES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// chiacraft (merge hold, 12-11): this pick's quads `cover` kept as last drawn (reset before each pick's cover).
static MERGE_HOLD_QUADS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// chiacraft (merge hold, 12-11): this pick's tiles `cover` kept as last drawn (reset with `MERGE_HOLD_QUADS`).
static MERGE_HOLD_PICK_TILES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// chiacraft (merge hold, 12-11, Manager after tlMHac's slabs): over a stretch, the coarsest tile the hold stood in
/// for, the coarsest tile it kept, and the nearest held tile's near edge (b) (`u64::MAX` none).
static MERGE_HOLD_KEY_LEVEL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static MERGE_HOLD_KEPT_LEVEL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static MERGE_HOLD_NEAREST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
/// chiacraft (merge hold fix, 12-11): since the last `lod remake swap` line, last-drawn tiles kept coarser than the
/// rule wants at their distance (a cold fill's stand-ins; counted), and holds refused past the time cap.
static MERGE_HOLD_COARSE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static MERGE_HOLD_CAPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// chiacraft (merge hold fix, 12-11, tlMHac): the longest a tile may be held (`MERGE_HOLD_MAX`), and less as the
/// camera moves: no longer than it takes to travel `MERGE_HOLD_TRAVEL` blocks, `MERGE_HOLD_MIN` at least.
const MERGE_HOLD_MAX: Duration = Duration::from_millis(1500);
const MERGE_HOLD_TRAVEL: f64 = 64.0;
const MERGE_HOLD_MIN: Duration = Duration::from_millis(150);

fn merge_hold_cap(speed: f64) -> Duration {
    if speed <= 1.0 {
        return MERGE_HOLD_MAX;
    }
    Duration::from_secs_f64(MERGE_HOLD_TRAVEL / speed).clamp(MERGE_HOLD_MIN, MERGE_HOLD_MAX)
}

/// chiacraft (pick cost, 12-11): `core:lod_pick_lean` (off since tlPC1/8ac): a tile made only covers again on the last pick's tree
/// (`Lod::arrived`); the whole pick runs again at most every `pick_refresh` for arrivals alone. Off: every tile
/// made picked the whole tree again (tlHYac at rest, the camera still: a pick nearly every frame, 1.5-1.7 ms).
fn pick_lean() -> bool {
    crate::config::try_by_name("core:lod_pick_lean").is_some_and(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (pick cost, P2, 12-11): `core:lod_pick_step` (2, as before): blocks the camera moves before the
/// tree is picked again (an L0 tile is 32 b; at 3x, 2 b was a pick every 60 ms).
fn pick_step() -> f64 {
    crate::config::try_by_name("core:lod_pick_step").map_or(2.0, crate::config::get).max(0.5)
}

/// chiacraft (free cover, 12-11): `core:lod_free_cover` (on): `gap_free`'s margin for the camera's move since the
/// last pick grows with its speed and the tiles' asked-to-shown time, so a tile freed off screen can't come into
/// view before it would be made again. Off: 64 b at any speed.
fn free_cover() -> bool {
    crate::config::try_by_name("core:lod_free_cover").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (free cover, 12-11): frees refused since the last `lod memory soft` line: shown tiles with no made
/// ancestor to stand in, and tiles off screen by the 64 b margin but not by the speed's.
static FREE_NO_COVER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static FREE_LAG_KEPT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The worker implements the all-around distance rule. Other modes keep their own selectors.
fn pick_thread_on() -> bool {
    by_distance() && all_around() && flag("core:lod_pick_thread")
}

/// chiacraft (pick cost): `core:lod_pick_refresh_ms` (250), the longest a tree may trail tiles made under
/// `core:lod_pick_lean`; 0: a tile made picks the whole tree at once as before, the pick's leaner parts kept
/// (tlPC1ac: the 250 ms trail made near tiles' asked-to-shown p50 26 -> 44 ms at 3x and 10x coverage worse,
/// since the cap's fit and the tiles' heights read tiles made).
fn pick_refresh() -> Duration {
    Duration::from_millis(crate::config::try_by_name("core:lod_pick_refresh_ms").map_or(250.0, crate::config::get) as u64)
}

/// chiacraft (rf1 hole fix, 12-11): groups `cover` drew by their parent (or a coarser tile) instead of keeping
/// their drawn children, because a missing child was held for its imported region (`import_held`), summed for
/// the import hold line.
static HELD_FALLBACKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// chiacraft (reachflap, 12-09): `core:lod_keep_partial`, `Lod::cover` keeps a drawn group's children
/// while a new child is made (on).
fn keep_partial() -> bool {
    crate::config::try_by_name("core:lod_keep_partial").is_none_or(|id| crate::config::get(id) != 0.0)
}

fn hide_keep() -> bool {
    crate::config::try_by_name("core:hide_keep").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// `hide_keep`: how far the held `hide` may lag behind a growing one (blocks), and how long a new
/// value must stand before it is taken. A smaller `hide` only adds tiles under columns the cubes
/// already show, which the mask hides there.
const HIDE_STEP: i32 = 64;
const HIDE_SETTLE: Duration = Duration::from_millis(500);

/// chiacraft (lod-ab N4, 11-29): what the screen showed a few frames ago, from the depth
/// (`world_render::Occlusion::feedback`): the finest tiles' cells (`CELLS` blocks) a sample of it
/// stood on, a sky sample below the horizon put on the sea. Far tiles over them are asked first
/// (`pick`), so a turn at speed loads what comes into view, and what lies behind a hill waits.
/// chiacraft (lod-ab, 12-02): the window's size this frame, for how many far tiles the screen
/// holds (`core:lod_screen_size`): the world's frame is smaller under `core:render_scale` or an
/// upscaler, and the tiles were picked for it (0.25: 20 shown, finest level 4, against 310 and 0).
pub mod screen {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SIZE: AtomicU64 = AtomicU64::new(0);
    /// Set by the app each frame, before the world is drawn.
    pub fn set(width: u32, height: u32) {
        SIZE.store((width as u64) << 32 | height as u64, Ordering::Relaxed);
    }
    /// The window's size, or the world frame's when unset or `core:lod_screen_size` is off.
    pub fn of(world: (u32, u32)) -> (u32, u32) {
        let on = crate::config::try_by_name("core:lod_screen_size").is_none_or(|id| crate::config::get(id) != 0.0);
        let s = SIZE.load(Ordering::Relaxed);
        if !on || s == 0 { world } else { ((s >> 32) as u32, s as u32) }
    }
}

pub mod feedback {
    use glam::IVec2;
    use rustc_hash::FxHashSet;
    use std::sync::Mutex;

    static CELLS_SEEN: Mutex<Option<FxHashSet<IVec2>>> = Mutex::new(None);

    /// `core:lod_feedback` (on).
    pub fn on() -> bool {
        crate::config::try_by_name("core:lod_feedback").is_none_or(|id| crate::config::get(id) != 0.0)
    }

    /// The cells the last read-back frame showed.
    pub fn set(cells: FxHashSet<IVec2>) {
        *CELLS_SEEN.lock().unwrap() = Some(cells);
    }

    /// Every tile up to `max_level` over a cell seen (none while nothing was read back).
    pub(super) fn tiles(max_level: u32) -> rustc_hash::FxHashSet<super::TileKey> {
        let mut out = rustc_hash::FxHashSet::default();
        if !on() {
            return out;
        }
        if let Some(cells) = CELLS_SEEN.lock().unwrap().as_ref() {
            for &c in cells {
                for level in 0..=max_level {
                    let k = super::TileKey { level, x: c.x >> level, z: c.y >> level };
                    if !out.insert(k) {
                        break;
                    }
                }
            }
        }
        out
    }
}

/// A tile's nearest distance to the stretch from the camera to the lead point (`ahead`): the
/// least of its distances to both ends and the middle.
fn ahead_distance(key: TileKey, (a, b): (glam::DVec2, glam::DVec2)) -> f64 {
    key.distance(a)
        .0
        .min(key.distance(b).0)
        .min(key.distance((a + b) * 0.5).0)
}

/// `ahead_distance` in whole blocks, for the GPU queue's sort.
pub(super) fn ahead_score(key: TileKey, stretch: (glam::DVec2, glam::DVec2)) -> i64 {
    ahead_distance(key, stretch) as i64
}

/// `core:lod_near_first`, for the GPU queue.
pub(super) fn near_first_on() -> bool {
    near_first()
}

// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
/// chiacraft (lod-ab, testkit, 11-29): what a flight looks like while it flies, not only after its stop
/// (Ronald via Manager: "popin still has quite a few glitches... its gotta be super clean and smooth";
/// the stop's settle times missed giant tiles, sky holes and black under the camera mid-flight).
/// `core:flight_measure` set to a leg's number by a script (`set_config`) turns it on, 0 ends the leg and
/// logs it. Meanwhile the occlusion pass reads back a small level of the depth each frame
/// (`world_render::Occlusion::read_flight`: ground places seen, and sky seen below the horizon), and
/// every 0.25 s `Lod::flight_tick` adds a sample: the coarsest far tile drawn within 64, 128 and 256
/// blocks (one the cubes cover whole left out), the screen's share that is far tile coarser than level
/// 1 within the cubes' reach, and its share of sky below the horizon (a hole). The leg's p50, p95 and
/// max go to the log. Off, nothing is read back.
pub mod flight {
    use glam::DVec2;
    use std::sync::Mutex;

    /// The last read-back frame: ground places seen (x, z, distance) and how many of its texels
    /// were sky below the horizon, of how many.
    pub struct Seen {
        pub places: Vec<(DVec2, f32)>,
        pub holes: u32,
        pub texels: u32,
    }

    pub(super) struct Leg {
        pub number: u32,
        pub last: Option<std::time::Instant>,
        /// Per sample: coarsest level within 64, 128, 256 (-1: none), coarse share %, hole share %;
        /// (job-backpressure) far jobs in flight, far jobs in the GPU queue, cube jobs in flight,
        /// fine (L0, L1) tiles wanted within `FINE_NEAR` not shown %, the oldest of them in flight
        /// (ms since asked), the coarsest level wanted within 256; (farpath) the flight path's share of leaves and quads %.
        pub samples: Vec<[f32; SAMPLE]>,
        /// (job-backpressure) the job counters when the leg began: far tiles made and back, of them
        /// no longer wanted, dropped by the workers unmade, cubes made, of them out of view.
        pub base: [u64; 5],
        /// Asked-to-shown ms of the fine tiles shown within `FINE_NEAR` during the leg.
        pub fine_ms: Vec<f32>,
    }

    pub(super) const SAMPLE: usize = 13;

    /// chiacraft (farpath, 12-07): the last selection's leaves and quads that only the flight path split
    /// (`Lod::select_path`), % of its leaves and quads.
    static PATH_SHARE: Mutex<(f32, f32)> = Mutex::new((0.0, 0.0));

    pub(super) fn path_share(leaves: f32, quads: f32) {
        *PATH_SHARE.lock().unwrap() = (leaves, quads);
    }

    pub(super) fn path_share_now() -> (f32, f32) {
        *PATH_SHARE.lock().unwrap()
    }

    pub(super) static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
    pub(super) static LEG: Mutex<Option<Leg>> = Mutex::new(None);

    /// The leg being measured (`core:flight_measure`), 0 for none.
    pub fn leg() -> u32 {
        crate::config::try_by_name("core:flight_measure").map_or(0, |id| crate::config::get(id).max(0.0) as u32)
    }

    pub fn set(seen: Seen) {
        *SEEN.lock().unwrap() = Some(seen);
    }

    /// `now`: the job counters as `Leg::base` holds them, at the leg's end.
    pub(super) fn log(leg: Leg, now: [u64; 5]) {
        let mut s = leg.samples;
        if s.is_empty() {
            return;
        }
        let names = [
            "coarsest level within 64",
            "within 128",
            "within 256",
            "coarse (>L1) far tiles in cube reach % of screen",
            "sky below horizon % of screen",
            "far jobs in flight",
            "far jobs in the GPU queue",
            "cube jobs in flight",
            "fine (L0-L1) wanted near not shown %",
            "oldest fine in flight ms",
            "coarsest wanted within 256",
            "flight path leaves %",
            "flight path quads %",
        ];
        let mut out = String::new();
        for (k, name) in names.iter().enumerate() {
            s.sort_by(|a, b| a[k].total_cmp(&b[k]));
            let at = |q: f32| s[((s.len() - 1) as f32 * q).round() as usize][k];
            out.push_str(&format!("; {name} p50 {:.1} p95 {:.1} max {:.1}", at(0.5), at(0.95), s[s.len() - 1][k]));
        }
        log::info!("flight measure leg {}: {} samples{out}", leg.number, s.len());
        let d: Vec<u64> = (0..5).map(|i| now[i].saturating_sub(leg.base[i])).collect();
        let share = |a: u64, b: u64| a as f64 / b.max(1) as f64 * 100.0;
        let mut f = leg.fine_ms;
        f.sort_by(f32::total_cmp);
        let q = |x: f32| if f.is_empty() { -1.0 } else { f[((f.len() - 1) as f32 * x).round() as usize] };
        log::info!(
            "flight jobs leg {}: far tiles made {} of them no longer wanted when back {} ({:.1}%), dropped unmade by the workers {}; cubes made {} of them out of view when back {} ({:.1}%); fine tiles shown near {} asked to shown ms p50 {:.0} p95 {:.0} max {:.0}",
            leg.number,
            d[0],
            d[1],
            share(d[1], d[0]),
            d[2],
            d[3],
            d[4],
            share(d[4], d[3]),
            f.len(),
            q(0.5),
            q(0.95),
            q(1.0)
        );
    }
}
// tile-key: end skip

// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
pub(super) mod trace {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::time::Instant;

    use glam::DVec2;
    use rustc_hash::FxHashMap;

    use super::TileKey;

    struct State {
        radius: f64,
        cam: Mutex<DVec2>,
        asked: Mutex<FxHashMap<TileKey, Instant>>,
    }

    fn state() -> Option<&'static State> {
        static S: OnceLock<Option<State>> = OnceLock::new();
        S.get_or_init(|| {
            let radius = std::env::var("WEFT_LOD_TRACE").ok()?.parse().ok()?;
            log::info!("lodtrace on within {radius} blocks");
            Some(State { radius, cam: Mutex::new(DVec2::ZERO), asked: Mutex::default() })
        })
        .as_ref()
    }

    pub fn on() -> bool {
        state().is_some()
    }

    pub fn camera(p: DVec2) {
        if let Some(s) = state() {
            *s.cam.lock().unwrap() = p;
        }
    }

    /// Asked: its place in the wanted list, the tiles in flight and the list's length.
    pub fn asked(key: TileKey, rank: usize, pending: usize, wanted: usize) {
        let Some(s) = state() else { return };
        let d = key.distance(*s.cam.lock().unwrap()).0;
        if d > s.radius {
            return;
        }
        s.asked.lock().unwrap().insert(key, Instant::now());
        log::info!("lodtrace asked L{} {},{} d{d:.0} rank {rank} of {wanted}, {pending} in flight", key.level, key.x, key.z);
    }

    /// A later step of a traced tile; `last` ends its trace. `n` is a count the step gives (queue length).
    pub fn step(key: TileKey, what: &str, n: usize, last: bool) {
        let Some(s) = state() else { return };
        let mut asked = s.asked.lock().unwrap();
        let Some(&t) = asked.get(&key) else { return };
        if last {
            asked.remove(&key);
        }
        drop(asked);
        let d = key.distance(*s.cam.lock().unwrap()).0;
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        log::info!("lodtrace {what} L{} {},{} d{d:.0} +{ms:.0}ms n{n}", key.level, key.x, key.z);
    }

    /// One marker per traced request, including requests outside the per-tile log radius.
    /// The frame and the job share this marker until pop. A late worker from a previous
    /// world cannot update a new request with the same key. No allocation without tracing.
    pub type Slots = FxHashMap<TileKey, Arc<AtomicUsize>>;

    pub struct Slot(Option<Arc<AtomicUsize>>);

    pub enum Phase {
        StartQueue,
        Columns,
        Cache,
        Custom,
        GpuQueue,
        Readback,
        MeshQueue,
        Mesh,
        Inbox,
        Cancelled,
    }

    impl Slot {
        pub fn begin(slots: &mut Slots, key: TileKey) -> Self {
            Self(on().then(|| {
                let phase = Arc::new(AtomicUsize::new(Phase::StartQueue as usize));
                slots.insert(key, phase.clone());
                phase
            }))
        }

        pub fn set(&self, phase: Phase) {
            if let Some(slot) = &self.0 {
                slot.store(phase as usize, Ordering::Relaxed);
            }
        }
    }

    /// chiacraft (near lane, 12-12): what holds the request's slots, every 250 ms while any are taken
    /// (tfCEb1: 252 in flight +0.5 to +3.2 s, none within the 600-block trace): the tiles in flight by
    /// level, distance and phase. Near counts use the current camera even with the lane off.
    /// Ages are since the request, including time in all earlier phases.
    pub fn slots<'a>(pending: impl Iterator<Item = &'a TileKey>, asked_at: &FxHashMap<TileKey, Instant>, cam: DVec2, slots: &Slots) {
        static LAST: Mutex<Option<Instant>> = Mutex::new(None);
        if state().is_none() {
            return;
        }
        {
            let mut last = LAST.lock().unwrap();
            if last.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(250)) {
                return;
            }
            *last = Some(Instant::now());
        }
        const BANDS: [f64; 6] = [0.0, 256.0, 600.0, 1200.0, 2400.0, f64::MAX];
        const PHASES: [&str; Phase::Cancelled as usize + 1] = [
            "start-queue", "columns", "edits-cache", "custom", "gpu-queue", "readback", "mesh-queue", "mesh", "inbox", "cancelled",
        ];
        // Remakes reinserted into the inbox without a worker have no tracked request.
        let mut counts = [(0usize, 0usize, 0u128); PHASES.len() + 1];
        let mut levels = [0u32; 10];
        let mut bands = [(0u32, 0u128); 5];
        let mut n = 0;
        for k in pending {
            n += 1;
            levels[(k.level as usize).min(9)] += 1;
            let d = k.distance(cam).0;
            let b = BANDS.windows(2).position(|w| d >= w[0] && d < w[1]).unwrap_or(4);
            let ms = asked_at.get(k).map_or(0, |t| t.elapsed().as_millis());
            let phase = slots.get(k).map_or(PHASES.len(), |slot| slot.load(Ordering::Relaxed));
            let (total, close, oldest) = &mut counts[phase];
            *total += 1;
            *close += usize::from(d <= super::NEAR_LANE_REACH);
            *oldest = (*oldest).max(ms);
            bands[b].0 += 1;
            bands[b].1 = bands[b].1.max(ms);
        }
        if n == 0 {
            return;
        }
        let lv: Vec<String> =
            levels.iter().enumerate().filter(|(_, c)| **c > 0).map(|(l, c)| format!("L{l}:{c}")).collect();
        let names = ["0-256", "256-600", "600-1200", "1200-2400", "2400+"];
        let bd: Vec<String> = bands
            .iter()
            .zip(names)
            .filter(|((c, _), _)| *c > 0)
            .map(|((c, ms), name)| format!("{name} {c} (oldest {ms} ms)"))
            .collect();
        let phases = counts
            .iter()
            .zip(PHASES.into_iter().chain(["untracked"]))
            .filter(|((total, _, _), _)| *total > 0)
            .map(|((total, close, oldest), label)| format!("{label} {total} ({close} near, oldest request {oldest} ms)"))
            .collect::<Vec<_>>();
        let near = counts.iter().map(|c| c.1).sum::<usize>();
        log::info!(
            "lodtrace slots: {n} in flight, {near} within {} blocks; by level [{}]; by distance [{}]; by stage [{}]",
            super::NEAR_LANE_REACH, lv.join(" "), bd.join(", "), phases.join(", ")
        );
    }
}
// tile-key: end skip

// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
/// chiacraft (far-g4a, 11-30): each far tile's time from asked to shown, stage by stage
/// (`reports/fast-flight-gpu.md`, question 5). Off unless the `load` channel is at debug; then a
/// summary every 5 s: per kind of tile (GPU-made, far, from the cache) the count and asked-to-shown
/// p50/p95/max, each stage's p50/p95/max, the tiles in flight and queued, and how busy the
/// background pool was with tile jobs and meshing.
pub(super) mod timing {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;

    use log::Level;
    use rustc_hash::FxHashMap;

    use super::TileKey;
    use crate::log::{Channel, on};

    /// The stages, in order; each one's time is from the latest stage before it that the tile went through.
    #[derive(Clone, Copy)]
    pub enum Stage {
        Asked,
        /// Its job began on the background pool: the wait before is the pool's.
        Started,
        /// The server's columns for it (`tile_columns`).
        Columns,
        /// Edits found, the hash made and the disk cache looked in.
        Cached,
        /// Its CPU-made features' heights (`terrain_gpu::tile_custom`).
        Custom,
        /// Taken off the GPU queue into a batch.
        Dispatched,
        /// Its batch's words back from the GPU (the sample and the readback, a slot later).
        Read,
        /// Its mesh job began on the background pool.
        MeshStart,
        Meshed,
        /// Taken from the inbox on the frame thread.
        Popped,
        /// Uploaded (a far tile: its custom heights to the GPU) and shown.
        Shown,
    }
    const STAGES: usize = 11;
    const NAMES: [&str; STAGES] =
        ["asked", "pool wait", "columns", "edits, cache", "custom", "gpu queue", "gpu, readback", "mesh wait", "mesh", "inbox", "upload"];

    /// The kinds of tile: made on the GPU (it has a `Read` stage), far (`far`), or from the cache.
    const KINDS: [&str; 3] = ["gpu-made", "far", "cache"];

    #[derive(Default)]
    struct State {
        stamps: FxHashMap<TileKey, [Option<Instant>; STAGES]>,
        /// Per kind: each shown tile's stage times and its total, ms.
        done: [Vec<[f32; STAGES]>; 3],
        last: Option<Instant>,
    }

    fn state() -> &'static Mutex<State> {
        static S: OnceLock<Mutex<State>> = OnceLock::new();
        S.get_or_init(Mutex::default)
    }

    /// Background pool time on tile jobs (0) and meshes (1), ns.
    static BUSY: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    /// Tiles waiting for the GPU (`terrain_gpu` `lod_queue`).
    pub static GPU_QUEUE: AtomicU64 = AtomicU64::new(0);

    #[inline]
    pub fn enabled() -> bool {
        on(Channel::Load, Level::Debug)
    }

    pub fn stamp(key: TileKey, stage: Stage) {
        if !enabled() {
            return;
        }
        let now = Instant::now();
        let mut s = state().lock().unwrap();
        if matches!(stage, Stage::Asked) {
            let mut t = [None; STAGES];
            t[0] = Some(now);
            s.stamps.insert(key, t);
        } else if let Some(t) = s.stamps.get_mut(&key) {
            t[stage as usize] = Some(now);
        }
    }

    /// Shown: its times go to the summary.
    pub fn shown(key: TileKey, far: bool) {
        if !enabled() {
            return;
        }
        let now = Instant::now();
        let mut s = state().lock().unwrap();
        let Some(mut t) = s.stamps.remove(&key) else { return };
        t[Stage::Shown as usize] = Some(now);
        let mut ms = [f32::NAN; STAGES];
        let mut prev = t[0].unwrap();
        for i in 1..STAGES {
            if let Some(at) = t[i] {
                ms[i] = at.saturating_duration_since(prev).as_secs_f32() * 1000.0;
                prev = at;
            }
        }
        ms[0] = now.saturating_duration_since(t[0].unwrap()).as_secs_f32() * 1000.0;
        let kind = if far {
            1
        } else if t[Stage::Read as usize].is_some() {
            0
        } else {
            2
        };
        s.done[kind].push(ms);
    }

    /// Not shown (dropped, stale, a cache miss): forgotten.
    pub fn forget(key: TileKey) {
        if enabled() {
            state().lock().unwrap().stamps.remove(&key);
        }
    }

    /// When on, now: for `busy`.
    pub fn start() -> Option<Instant> {
        enabled().then(Instant::now)
    }

    /// Background pool time spent on a tile job (`mesh` false) or a mesh, from `t` (`start`).
    pub fn busy(mesh: bool, t: Option<Instant>) {
        if let Some(t) = t {
            BUSY[mesh as usize].fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
        }
    }

    /// Every 5 s from the frame thread: the summary, with `pending` tiles in flight and `inbox` done but not shown.
    pub fn report(pending: usize, inbox: usize) {
        if !enabled() {
            return;
        }
        let now = Instant::now();
        let mut s = state().lock().unwrap();
        let last = *s.last.get_or_insert(now);
        let secs = now.saturating_duration_since(last).as_secs_f64();
        if secs < 5.0 {
            return;
        }
        s.last = Some(now);
        s.stamps
            .retain(|_, t| t[0].is_some_and(|a| now.saturating_duration_since(a).as_secs() < 60));
        let threads = crate::background().current_num_threads() as f64;
        let busy: Vec<f64> = BUSY
            .iter()
            .map(|b| b.swap(0, Ordering::Relaxed) as f64 / 1e9 / secs / threads * 100.0)
            .collect();
        log::debug!(
            target: "load",
            "far tiles per {secs:.1} s: {pending} in flight, {} waiting for the GPU, {inbox} in the inbox, {} not shown yet; background pool ({threads:.0} threads) busy {:.0}% on tile jobs, {:.0}% on meshes",
            GPU_QUEUE.load(Ordering::Relaxed),
            s.stamps.len(),
            busy[0],
            busy[1],
        );
        // The legacy percentages use the background pool size, even when the dedicated
        // pools run the jobs. Pullers can cross pools, so report worker time per second.
        if super::trace::on() {
            log::debug!(
                target: "load",
                "far tile worker seconds per second: starts {:.2}, meshes {:.2} (background percentages above use {threads:.0} threads)",
                busy[0] * threads / 100.0, busy[1] * threads / 100.0
            );
        }
        for (k, done) in s.done.iter_mut().enumerate() {
            if done.is_empty() {
                continue;
            }
            let mut parts = Vec::new();
            for i in 0..STAGES {
                let mut v: Vec<f32> = done.iter().map(|d| d[i]).filter(|x| !x.is_nan()).collect();
                if v.is_empty() {
                    continue;
                }
                v.sort_by(f32::total_cmp);
                let at = |q: f32| v[((v.len() - 1) as f32 * q).round() as usize];
                let name = if i == 0 { "asked to shown" } else { NAMES[i] };
                parts.push(format!("{name} p50 {:.1} p95 {:.1} max {:.1}", at(0.5), at(0.95), v[v.len() - 1]));
            }
            log::debug!(target: "load", "far tiles {} shown {}: {}", KINDS[k], done.len(), parts.join("; "));
            done.clear();
        }
    }
}
// tile-key: end skip

/// A tile for the GPU to make.
pub struct LodJob {
    pub dim: u32,
    pub seed: u64,
    pub key: TileKey,
    done: Sender<TileResult>,
    terrain: Arc<TileTerrain>,
    cache: cache::Entry,
    /// What the server said of columns, taken over the terrain's where the tile samples them.
    columns: Columns,
    // Sample index, imported height and influence on the generated ground.
    edge: Vec<(usize, i16, u16)>,
    edits: Vec<crate::server::area::AreaFill>,
    /// chiacraft: its CPU-made features' heights (`terrain_gpu::tile_custom`).
    pub(super) custom: Vec<i32>,
    /// chiacraft: its columns are whole cells (`merge`), drawn a cell wide.
    cells: bool,
    /// chiacraft (lod-morph): its cells' ground the highest of five columns (`prefilter`); its
    /// `custom` holds their corners' heights.
    pub(super) prefilter: bool,
    /// chiacraft (lod-ab fast flight): the tiles wanted now.
    alive: Alive,
    /// chiacraft (far-trees-past-import, 12-10): where our far trees may stand in an imported world
    /// (`Lod::import_sites`).
    sites: Option<Arc<ImportSites>>,
    /// chiacraft (lod-error-order, 12-11): its place in `Lod::error_ranked`'s order when it was asked, for the
    /// GPU queue (`queue_key`); None with `core:lod_error_order` off.
    order: Option<JobOrder>,
    lane: jobs::Lane,
    // tile-key: skip (request diagnostics only)
    pub(super) slot: trace::Slot,
    // tile-key: end skip
}

/// chiacraft (lod-error-order, 12-11, Manager: one order end to end): (class: 0 a hole on screen, 1 under a
/// box on screen, 2 off screen; the error of what is drawn over it; the ask's sequence number). tfEOc0c and
/// tfEOc1r: the GPU made ~300 land tiles a second either way and re-sorted its queue nearest-first, so the
/// request order only chose what went in, and the lower-left corner strip stood ~6 s with the order on or off.
#[derive(Clone, Copy)]
pub(super) struct JobOrder {
    class: u8,
    error: f32,
    seq: u64,
}

/// chiacraft (lod-error-order, 12-11): a tile to ask, in `Lod::request`'s order: (rank in `wanted`, key, asked as
/// cover, its (class, error) in `Lod::error_ranked`'s order when that ranked it).
type AskOrder = (usize, TileKey, bool, Option<(u8, f32)>);

impl JobOrder {
    /// Class first, then the biggest error (positive, a hole's infinite: its bits grow with it), then asked first.
    fn key(self) -> (u8, u32, i64) {
        (self.class, u32::MAX - self.error.to_bits(), self.seq as i64)
    }
}

/// chiacraft (lod-ab fast flight, 11-29): the tiles wanted now, for the workers to pass over
/// jobs for places the camera has left (Bobby's cancelled loads, Cesium's
/// `cullRequestsWhileMoving`). Flying fast, most of the 256 jobs in flight finished for
/// places already behind and kept the workers from the ones ahead.
type Alive = Arc<parking_lot::RwLock<FxHashSet<TileKey>>>;

/// chiacraft (lod-ab fast flight): how long a tile no longer wanted keeps its job (`Lod::alive_seen`).
const ALIVE_GRACE: std::time::Duration = std::time::Duration::from_secs(1);

impl LodJob {
    /// chiacraft (lod-ab fast flight): whether it is still wanted; if not, it goes back as
    /// `Dropped` and is not made.
    pub(super) fn still_wanted(&self) -> bool {
        let wanted = self.alive.read().contains(&self.key);
        if !wanted {
            // tile-key: skip (request diagnostics only)
            self.slot.set(trace::Phase::Cancelled);
            // tile-key: end skip
            let _ = self.done.send(Ok(BuiltTile::Dropped(self.key)));
        }
        wanted
    }

    pub(super) fn description(&self) -> (u64, &[i32]) {
        (self.terrain.signature, &self.terrain.description)
    }

    /// chiacraft: how many of the terrain's features are made on the CPU.
    pub(super) fn custom_count(&self) -> usize {
        self.terrain.custom.len()
    }

    /// chiacraft (gpu-land tiles): whether its terrain's landform is made on the GPU.
    pub(super) fn has_land(&self) -> bool {
        self.terrain.land.is_some()
    }

    /// chiacraft (lod-error-order, 12-11): the GPU queue's order after the terrain: request()'s (class, then
    /// the biggest error, then asked first) with `core:lod_error_order` on; nearest the stretch to where the
    /// camera will be (`ahead_score`) otherwise, as before.
    pub(super) fn queue_key(&self, stretch: (glam::DVec2, glam::DVec2)) -> (u8, u32, i64) {
        match self.order {
            Some(o) => o.key(),
            None => (0, 0, ahead_score(self.key, stretch)),
        }
    }
}

struct TileTerrain {
    // tile-key: skip (worker cache handle)
    far_inputs: Option<cache::FarInputs>,
    // tile-key: end skip
    forest: forest::Forest,
    cover: Option<cover::Cover>,
    description: Vec<i32>,
    /// chiacraft: the features made on the CPU (`terrain_gpu::describe`).
    custom: Vec<usize>,
    /// chiacraft (gpu-land tiles): the landform made on the GPU from each sample's tables
    /// (`terrain_gpu::describe_tiles`, `core:gpu_land_tiles`).
    land: Option<usize>,
    faces: Vec<[(u32, u32); 6]>,
    ctm: Arc<super::ctm::Ctm>,
    signature: u64,
    stone: u32,
    detail_margin: i32,
    /// chiacraft: what share of its block each state fills and which are leaves or trunks
    /// (`merge::Parts`).
    fill: merge::Parts,
    /// chiacraft (rf1, 12-11, `core:lod_desc_early`): each biome's floor (`Cover::biome_floors`), made on a
    /// thread of its own at set-up so the first far dispatch never makes it on the frame (tfallCAPn1
    /// 187.4 s: a 66 ms `record`, the hooks over every biome's 4096 samples).
    floors: std::sync::OnceLock<Vec<Option<(glam::Vec3, f32)>>>,
    /// chiacraft (LOD review F1, 12-11): the floors' job, `FLOORS_*`: the first far dispatch waits only while it
    /// runs. It waited while the floors were not made, but the job started only at set-up with both keys on: a
    /// `core:far_forest_floor` switched on later (or a failed spawn, or a panicking hook) left it waiting for
    /// good, and no far land was made till a rejoin.
    floors_job: std::sync::atomic::AtomicU8,
    dim: u32,
}

/// chiacraft (F1): `TileTerrain::floors_job`: not started, running, ended (made, or failed: made on the frame).
const FLOORS_NONE: u8 = 0;
const FLOORS_RUNNING: u8 = 1;
const FLOORS_ENDED: u8 = 2;

/// chiacraft (F1): runs `make` as the floors' job, marking it ended however it ends (a panic included).
fn run_floors_job(job: &std::sync::atomic::AtomicU8, make: impl FnOnce()) {
    struct Ended<'a>(&'a std::sync::atomic::AtomicU8);
    impl Drop for Ended<'_> {
        fn drop(&mut self) {
            self.0.store(FLOORS_ENDED, std::sync::atomic::Ordering::Release);
        }
    }
    let _ended = Ended(job);
    make();
}

impl TileTerrain {
    fn new(
        c: &Content,
        dim: u32,
        seed: u64,
        shader: u64,
        textures: &super::textures::GameTextures,
        tints: forest::TintTable,
        shapes: forest::Shapes,
    ) -> Option<(Self, Receiver<forest::Atlases>)> {
        // chiacraft (lod-ab): each part timed on the load channel; fly_load's first update took 9.5 s.
        let t0 = std::time::Instant::now();
        let (description, custom, land) = super::terrain_gpu::describe_tiles(c, dim, seed)?;
        let t_describe = t0.elapsed();
        let looks = super::looks::current();
        let ctm = super::ctm::current();
        let mut hash = DefaultHasher::new();
        (shader, &description).hash(&mut hash);
        // chiacraft (pack-parts, 12-09): the signature's running value after each part, logged below,
        // so two runs' lines show which part changed between them (Q: the warm run took 101 of 14416
        // tiles from the cache, and its cached heights none).
        let mut steps = [hash.finish(); 5];
        for m in &c.mods {
            // chiacraft (mod-rev, 12-10, `core:lod_mods_content`): the mod's revision from its content,
            // so a mod zipped or copied again unchanged keeps every cached far tile.
            let revision = if mods_content() { crate::modloader::content_revision_of(&m.id).unwrap_or(m.revision) } else { m.revision };
            (&m.id, &m.version, revision).hash(&mut hash);
        }
        steps[1] = hash.finish();
        let mut faces = Vec::with_capacity(c.states.len());
        for (id, state) in c.states.iter().enumerate() {
            let id = id as u32;
            (
                state.block,
                state.flags,
                state.model as u32,
                state.layer as u32,
                c.tight[id as usize].opacity,
                shows(c, id),
                ctm.hides(state.flags, id),
            )
                .hash(&mut hash);
            let drawn = looks.drawn(id, state);
            let sides: [_; 6] = std::array::from_fn(|dir| {
                let first = super::mesher::face_layers(c, state, drawn.textures[dir] & face::TEX_MASK, dir)[0];
                (first.tex, first.tint as u32)
            });
            sides.hash(&mut hash);
            faces.push(sides);
            if state.model == BlockModel::Boxes {
                model_boxes(state).hash(&mut hash);
            }
        }
        let t_faces = t0.elapsed();
        steps[2] = hash.finish();
        let (forest, atlases) = forest::Forest::new(c, dim, seed, &faces, textures, tints, shapes, &mut hash);
        let t_forest = t0.elapsed();
        steps[3] = hash.finish();
        let mut cover = cover::Cover::new(c, dim, &faces, textures, &mut hash);
        steps[4] = hash.finish();
        log::info!(
            target: "load",
            "distant terrain signature of dimension {dim}: {:016x} (shader {shader:016x}; after the description {:016x}, mods {:016x}, states {:016x}, forest {:016x}, cover {:016x})",
            steps[4],
            steps[0],
            steps[1],
            steps[2],
            steps[3],
            steps[4]
        );
        // chiacraft (forest-floor, 12-07): the floor hooks weight what lies thicker under crowns
        // by each biome's tree cover, the same the coarse tiles' canopy draws.
        if let Some(cover) = cover.as_mut() {
            cover.set_crowns(
                forest
                    .cover(c)
                    .iter()
                    .map(|t| t.ground.clamp(0.0, 1.0))
                    .collect(),
            );
        }
        log::debug!(
            target: "load",
            "distant terrain set up for {} states: describe {:.0} ms, faces {:.0} ms, forest {:.0} ms, cover {:.0} ms",
            c.states.len(),
            t_describe.as_secs_f64() * 1e3,
            (t_faces - t_describe).as_secs_f64() * 1e3,
            (t_forest - t_faces).as_secs_f64() * 1e3,
            (t0.elapsed() - t_forest).as_secs_f64() * 1e3,
        );
        let stone = c.dims[dim as usize].terrain.as_ref()?.stone;
        let detail_margin = c.dims[dim as usize]
            .features
            .iter()
            .filter(|f| f.impostor)
            .map(|f| f.reach[0] + 1)
            .max()
            .unwrap_or(1);
        let fill = merge::Parts::new(c);
        Some((
            Self {
                far_inputs: None,
                forest, cover, description, custom, land, faces, ctm, signature: hash.finish(),
                stone, detail_margin, fill, floors: std::sync::OnceLock::new(),
                floors_job: std::sync::atomic::AtomicU8::new(FLOORS_NONE), dim,
            },
            atlases,
        ))
    }

    /// chiacraft (rf1, `core:lod_desc_early`): the floors still being made on their thread, so the far
    /// description (`far_description`) would make them on the frame.
    /// Only while their job runs (F1): a job not started or ended leaves them to the frame.
    fn floors_pending(&self) -> bool {
        far_forest_floor_on()
            && self.cover.is_some()
            && self.floors.get().is_none()
            && self.floors_job.load(std::sync::atomic::Ordering::Acquire) == FLOORS_RUNNING
    }

    /// chiacraft (rf1, `core:lod_desc_early`): the floors made on a thread of their own, once: at set-up, or (F1)
    /// on the first frame both keys are on and the floors are not made, if they were switched on later.
    fn make_floors_early(terrain: &Arc<TileTerrain>) {
        use std::sync::atomic::Ordering;
        if !desc_early() || !far_forest_floor_on() || terrain.cover.is_none() || terrain.floors.get().is_some() {
            return;
        }
        if terrain
            .floors_job
            .compare_exchange(FLOORS_NONE, FLOORS_RUNNING, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let job = terrain.clone();
        let spawned = std::thread::Builder::new().name("far floors".into()).spawn(move || {
            let terrain = &job;
            run_floors_job(&terrain.floors_job, || {
                let t0 = Instant::now();
                let floors = terrain.cover.as_ref().map(|hooks| hooks.biome_floors(content(), terrain.dim)).unwrap_or_default();
                let _ = terrain.floors.set(floors);
                log::info!(target: "load", "far description: biome floors made on their thread in {:.0} ms", t0.elapsed().as_secs_f64() * 1e3);
            });
        });
        if let Err(e) = spawned {
            terrain.floors_job.store(FLOORS_ENDED, Ordering::Release);
            log::warn!("far description: no thread for the biome floors ({e}); made on the first far dispatch");
        }
    }

    fn far_description(&self, c: &Content, dim: u32, textures: &super::textures::GameTextures, forest_tex: &[u32]) -> Vec<i32> {
        let terrain = c.dims[dim as usize]
            .terrain
            .as_ref()
            .expect("LOD terrain description");
        let states = std::iter::once(terrain.stone)
            .chain(terrain.sea.map(|(_, state)| state))
            .chain(terrain.rules.iter().flat_map(|r| {
                [r.top, r.deep_top.map(|(b, _)| b), r.ice, r.filler]
                    .into_iter()
                    .flatten()
            }));
        // chiacraft (far-tree-cover, 12-06): each biome's tree cover (`forest::Forest::cover`) and
        // its leaves' colours, for the coarse tiles' canopy (`terrain.wgsl` `far_corner`).
        let cover = if far_tree_cover_on() { self.forest.cover(c) } else { Vec::new() };
        let floors = match (&self.cover, far_forest_floor_on()) {
            // chiacraft (rf1): made at set-up on their own thread when `core:lod_desc_early` is on.
            (Some(hooks), true) => self.floors.get().cloned().unwrap_or_else(|| hooks.biome_floors(c, dim)),
            _ => Vec::new(),
        };
        let states = states.chain(cover.iter().filter_map(|t| t.leaves));
        let mut used = FxHashSet::default();
        let mut pixels = FxHashMap::default();
        let linear = |byte: u8| ((f32::from(byte) / 255.0).powf(2.2) * 255.0).round() as u8;
        let mut words = self.description.clone();
        let palette = words.len();
        // chiacraft (far-tree-cover): a third word, where the cover table starts (0: none); the
        // states' words after it (`far_color`: `palette + 3`), four a state (far-colour, 12-07):
        // the top face's colour and tint, the side face's colour and tint (`far_side`).
        let colors = palette + 3 + c.states.len() * 4;
        words.extend_from_slice(&[c.tint_kinds.len() as i32, colors as i32, 0]);
        words.resize(colors, 0);
        for state in states.filter(|&state| used.insert(state)) {
            let at = palette + 3 + state as usize * 4;
            let translucent = c.states[state as usize].layer == weft_abi::RenderLayer::Translucent;
            for (k, dir) in [(0, 3), (2, 0)] {
                let (tex, tint) = self.faces[state as usize][dir];
                let [r, g, b, a] = *pixels
                    .entry(tex)
                    .or_insert_with(|| textures.impostor_texels(tex, 1)[0]);
                let alpha = if translucent { a.clamp(32, 254) } else { 255 };
                words[at + k] = i32::from_le_bytes([linear(r), linear(g), linear(b), alpha]);
                words[at + k + 1] = tint as i32;
            }
            // chiacraft (far-tree-cover): bit 16, trees may stand on it (`FAR_TREE_GROUND`).
            let ground = !cover.is_empty() && self.forest.tree_ground(c, state);
            words[at + 1] |= i32::from(ground) << 16;
        }
        let color_word = |rgb: u32| {
            let [b, g, r, _] = rgb.to_le_bytes();
            i32::from_le_bytes([linear(r), linear(g), linear(b), 255])
        };
        if c.biomes.is_empty() {
            words.extend(c.tint_kinds.iter().map(|&(_, rgb)| color_word(rgb)));
        } else {
            words.extend(
                c.biomes
                    .iter()
                    .flat_map(|b| b.tints.iter().copied())
                    .map(color_word),
            );
        }
        // chiacraft (far-tree-cover): three words a biome: the share under crowns (0-255) and the
        // crowns' top above the ground (blocks) << 8; the leaves' state (-1: none); (far-colour,
        // 12-07) the highest ground its rules give it (`i32::MAX`: no ceiling), so `lod_far` weighs
        // a band like the beach (up to a block over the sea) by the share of a cell under it.
        if !c.biomes.is_empty() {
            words[palette + 2] = words.len() as i32;
            for b in 0..c.biomes.len() {
                let t = cover.get(b).copied().unwrap_or_default();
                let share = (t.share.clamp(0.0, 1.0) * 255.0).round() as i32;
                let top = if t.leaves.is_some() { t.top.clamp(0, 255) } else { 0 };
                let mut rules = terrain
                    .rules
                    .iter()
                    .filter(|r| r.biome == b as u32)
                    .peekable();
                let ceiling = if rules.peek().is_none() {
                    i32::MAX
                } else {
                    rules
                        .map(|r| r.height.1)
                        .max()
                        .filter(|&h| h < FAR_NO_CEILING)
                        .unwrap_or(i32::MAX)
                };
                words.push(share | top << 8);
                words.push(t.leaves.map_or(-1, |s| s as i32));
                words.push(ceiling);
                // chiacraft (far-tree-cover #9, 12-07): the tree layer's (`terrain.wgsl`
                // `far_trees`): the share of the main scatter's starts kept (0-255) and its spacing
                // << 8; then its four grove models, each its atlas's texture index, height << 16 and
                // radius << 24 (0: none). All 0 with the layer off or no atlases yet.
                let layer = far_tree_layer_on() && !forest_tex.is_empty() && t.spacing > 0;
                let kept = (t.kept.clamp(0.0, 1.0) * 255.0).round() as i32;
                words.push(if layer { kept | t.spacing.clamp(0, 255) << 8 } else { 0 });
                for g in t.groves {
                    let word = g.filter(|_| layer).and_then(|(atlas, height, radius)| {
                        let tex = *forest_tex.get(atlas as usize)?;
                        (tex < 0xffff).then(|| (tex | (height.clamp(1, 255) as u32) << 16 | (radius.clamp(1, 255) as u32) << 24) as i32)
                    });
                    words.push(word.unwrap_or(0));
                }
                // chiacraft (forest-floor, 12-07): the biome's floor (`Cover::biome_floors`): its colour
                // (linear, alpha 255; 0: none) and the share of the ground it covers (0-255), mixed into
                // a sample's top on ground trees may stand on (`terrain.wgsl` `far_corner`).
                match floors.get(b).copied().flatten() {
                    Some((rgb, share)) => {
                        let [r, g, bl] = rgb
                            .to_array()
                            .map(|x| ((x.clamp(0.0, 1.0)).powf(2.2) * 255.0).round() as u8);
                        words.push(i32::from_le_bytes([r, g, bl, 255]));
                        words.push((share.clamp(0.0, 1.0) * 255.0).round() as i32);
                    }
                    None => words.extend([0, 0]),
                }
            }
        }
        words
    }
}

/// A made tile's quads (`mesh`), how many of each part and direction, and the heights they span.
pub struct LodMesh {
    pub key: TileKey,
    pub quads: Vec<[u32; 4]>,
    pub counts: Counts,
    pub y: (i32, i32),
}

/// How many quads a tile has, per part (`ALWAYS`, `BESIDE_CUBES`, `SURFACE`, `FOREST`) and per direction
/// rank (`mesher::DIR_RANK`), in that order.
pub type Counts = [[u32; 6]; PARTS];
/// All a tile shows that is opaque.
pub const ALWAYS: usize = 0;
/// Skirts beside a neighbor as high: only seen where that neighbor's pixels give way to cubes.
pub const BESIDE_CUBES: usize = 1;
/// A see-through surface over the ground (a sea), drawn after everything opaque.
pub const SURFACE: usize = 2;
/// Diagonal cutout faces that the GPU culls by their actual orientation.
pub const PLANTS: usize = 3;
/// View-facing scatter instances, all in direction bucket zero.
pub const FOREST: usize = 4;
const PARTS: usize = 5;

/// chiacraft (far-job-priority, 12-09, review L3, Naughty Dog's job queues, Gyrling GDC 2015):
/// `core:lod_job_priority` (on): the far meshes (`made`) and the far starts (`Lod::request`) wait in one
/// queue in front of their two pools, and each pool thread, when free, takes the best job now, not the
/// oldest: (1) meshes, finishing before starting; then (2) starts of tiles in view; then (3) the rest,
/// each by distance to the lead point (where the camera will be by the time a tile arrives), from the
/// view of the last frame. On the pools' own first-in-first-out queues (tfallR1, cold hv8full) a mesh
/// waited p50 0.4-1.1 s behind older meshes of tiles already passed, the 3 mesh threads ~95% busy, and a
/// start up to 1-2 s behind older starts. Every job spawns one puller on its own pool, so a start thread
/// also finishes meshes while they queue. Off: each job straight onto its pool, as before. Live.
pub(super) mod jobs {
    use std::sync::Mutex;

    use glam::{DVec2, DVec3, Vec4};

    use super::TileKey;
    use crate::config;

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum Kind {
        /// A tile the GPU made, to mesh: finishing.
        Finish,
        /// A tile to start (columns, cache, features).
        Start,
    }

    /// A request carries its place through both queues. A cache hit or dropped job
    /// never reaches the finish queue, so marks keyed only by location could leak
    /// priority to another request at that location.
    #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    pub(super) enum Lane {
        Preview,
        Cover,
        Near,
        Normal,
    }

    struct Job {
        key: TileKey,
        lane: Lane,
        seq: u64,
        run: Box<dyn FnOnce() + Send>,
    }

    #[derive(Clone, Copy)]
    struct View {
        pos: DVec3,
        lead: DVec2,
        planes: [Vec4; 4],
        heights: (f64, f64),
    }

    struct Queues {
        finish: Vec<Job>,
        start: Vec<Job>,
        view: Option<View>,
        seq: u64,
    }

    static Q: Mutex<Queues> = Mutex::new(Queues { finish: Vec::new(), start: Vec::new(), view: None, seq: 0 });

    fn on() -> bool {
        config::try_by_name("core:lod_job_priority").is_none_or(|id| config::get(id) != 0.0)
    }

    /// Each frame: the camera, its lead point and its view, for the next picks.
    pub fn set_view(pos: DVec3, lead: DVec3, planes: [Vec4; 4], heights: (f64, f64)) {
        let mut q = Q.lock().unwrap_or_else(|e| e.into_inner());
        q.view = Some(View { pos, lead: DVec2::new(lead.x, lead.z), planes, heights });
    }

    /// Queues `f` for `key` and starts one puller on `pool`, which runs the best job queued then.
    pub(super) fn spawn(kind: Kind, key: TileKey, lane: Lane, pool: &'static rayon::ThreadPool, f: impl FnOnce() + Send + 'static) {
        if !on() {
            pool.spawn(f);
            return;
        }
        {
            let mut q = Q.lock().unwrap_or_else(|e| e.into_inner());
            q.seq += 1;
            let job = Job { key, lane, seq: q.seq, run: Box::new(f) };
            match kind {
                Kind::Finish => q.finish.push(job),
                Kind::Start => q.start.push(job),
            }
        }
        pool.spawn(run_best);
    }

    /// One puller per job queued: there is always one to take.
    fn run_best() {
        let job = {
            let mut q = Q.lock().unwrap_or_else(|e| e.into_inner());
            let view = q.view;
            if q.finish.is_empty() { best(&mut q.start, view) } else { best(&mut q.finish, view) }
        };
        if let Some(job) = job {
            (job.run)();
        }
    }

    /// Finish work wins over starts. The first imported view has a bounded
    /// preview pass. After it, missing cover precedes nearby detail as usual.
    fn best(jobs: &mut Vec<Job>, view: Option<View>) -> Option<Job> {
        let at = view.map_or(DVec2::ZERO, |v| DVec2::new(v.pos.x, v.pos.z));
        if let Some((i, _)) = jobs
            .iter()
            .enumerate()
            .filter(|(_, j)| j.lane != Lane::Normal)
            .min_by_key(|(_, j)| {
                // Preview requests are already ordered by the group they complete.
                let distance = if j.lane == Lane::Preview { 0.0 } else { j.key.distance(at).0 };
                (j.lane, distance.to_bits(), j.seq)
            })
        {
            return Some(jobs.swap_remove(i));
        }
        let score = |j: &Job| match view {
            Some(v) => {
                let o = j.key.origin().as_dvec2();
                let n = j.key.size() as f64;
                let margin = 16.0;
                let min = (DVec3::new(o.x - margin, v.heights.0, o.y - margin) - v.pos).as_vec3();
                let max = (DVec3::new(o.x + n + margin, v.heights.1, o.y + n + margin) - v.pos).as_vec3();
                (!super::in_planes(min, max, &v.planes), j.key.distance(v.lead).0, j.seq)
            }
            None => (false, 0.0, j.seq),
        };
        let mut at = None;
        let mut top = (true, f64::INFINITY, u64::MAX);
        for (i, j) in jobs.iter().enumerate() {
            let s = score(j);
            if at.is_none() || s < top {
                top = s;
                at = Some(i);
            }
        }
        at.map(|i| jobs.swap_remove(i))
    }
}

/// chiacraft (lod-flight, 12-07, review #2): `core:lod_mesh_pool` (on): the tiles the GPU made are meshed
/// on a small pool of their own (`MADE_THREADS`, below normal), finishing before starting. On the shared
/// `background` FIFO they waited behind every tile start queued before them (up to `IN_FLIGHT`, ~6 ms
/// each) and the server's generation: 0.5-0.7 s p50 between Read and MeshStart (IDEAS, bands), when the
/// mesh itself takes a few ms. Off: `background`, as before. (The timing report's "busy on meshes"
/// share still counts against `background`'s threads.)
fn made_pool() -> &'static rayon::ThreadPool {
    static POOL: crate::Pool = crate::Pool::new();
    if config::try_by_name("core:lod_mesh_pool").is_some_and(|id| config::get(id) == 0.0) {
        return background();
    }
    crate::pool(&POOL, "far mesh", MADE_THREADS, !far_priority())
}

/// chiacraft (farstart, 12-07): `core:lod_far_priority` (on): the far start and far mesh pools run at normal
/// priority, above the cube pools (below normal): after a 20x stop the cube finish and generation pools
/// ran 94-103% busy with 7-40k jobs, and the far pools' few threads, at their priority, waited 1.5-6 s to
/// start a 1 ms job and 0.5-0.9 s to mesh (fs1_fs1), the whole view coarse meanwhile. A coarse view all
/// around is worse than late cubes 100 blocks out. Read once, when the pools start.
fn far_priority() -> bool {
    config::try_by_name("core:lod_far_priority").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (farstart, 12-07): `core:lod_start_pool` (on): a far tile's start (its columns, the cache read,
/// the mods' custom features, then the GPU queue) runs on a small pool of its own (`start_threads`, below
/// normal), not on the shared `background` FIFO. There every tile asked waited behind the integrated
/// server's whole generation backlog: after a 20x stop up to 9.1k cube jobs queued ahead of them, so the
/// `IN_FLIGHT` 256 far jobs came back almost empty for 20-35 s and the view under the camera stood at
/// level 5+ without trees (DH scorecard fmmediumoff x20, stl1). Off: `background`, as before.
fn start_pool() -> &'static rayon::ThreadPool {
    static POOL: crate::Pool = crate::Pool::new();
    if config::try_by_name("core:lod_start_pool").is_some_and(|id| config::get(id) == 0.0) {
        return background();
    }
    crate::pool(&POOL, "far start", start_threads(), !far_priority())
}

/// A third of the workers, 1 to 4: a start is a few ms (a cache read, or columns and features), and the
/// bulk pools keep the rest of a Mac's or a phone's cores.
fn start_threads() -> usize {
    (crate::workers() / 3).clamp(1, 4)
}

/// The far mesh pool's threads: enough to keep up with the GPU's tiles (a mesh is a few ms), few enough
/// to leave the bulk pools theirs on a Mac's or a phone's cores.
const MADE_THREADS: usize = 3;

/// chiacraft (lod-redesign, 12-10): the far probe (`core:lod_float_probe_x/_z/_r`) on the client: each far tile
/// made over the probe disc (twice a tile at most, 200000 lines), its key, level and whether it is merged cells, and
/// per column of it in the disc what its mesh is given: the ground (the saved column's, or the formula's where none
/// came) and the spans. With the server's lines it says which tile, level and path drew a spot.
fn tile_probe(job: &LodJob, words: &[u32]) {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static LINES: AtomicU32 = AtomicU32::new(0);
    static SEEN: std::sync::Mutex<Option<FxHashMap<TileKey, u8>>> = std::sync::Mutex::new(None);
    if LINES.load(Relaxed) >= 200_000 {
        return;
    }
    let (s, o) = (1 << job.key.level, job.key.origin());
    // The tile's middle within half its diagonal of a disc.
    let half = CELLS * s / 2;
    if !crate::server::lod_tops::probe_near(o + IVec2::splat(half), f64::from(half) * 1.5) {
        return;
    }
    {
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        let n = seen
            .get_or_insert_with(Default::default)
            .entry(job.key)
            .or_insert(0);
        if *n >= 2 {
            return;
        }
        *n += 1;
    }
    let c = content();
    let name = |b: u32| {
        c.states
            .get(b as usize)
            .map_or("?", |_| c.block_of(b).name.as_str())
    };
    for j in 0..CELLS {
        for i in 0..CELLS {
            let at = o + IVec2::new(i * s + s / 2, j * s + s / 2);
            if !crate::server::lod_tops::probe_near(at, 0.0) {
                continue;
            }
            let w = sample_offset(i, j);
            let (y, top) = ((words[w] as u16) as i16 as i32, words[w] >> 16);
            let col = job.columns.get(&at);
            let spans: Vec<String> = col
                .map(|col| {
                    col.spans
                        .iter()
                        .map(|sp| format!("{}-{} {}", sp.bottom, sp.top, name(sp.block)))
                        .collect()
                })
                .unwrap_or_default();
            // chiacraft (lod-redesign, 12-10): and what stands over the ground (a sea's top and block,
            // or a cave's depth), and whether a shore corner lifted a wet middle (`WET_RAISED`).
            let over = words[w + 2];
            log::info!(
                "far probe tile L{} {} {}{}: col {} {} ground {} {} ({}), over {} {}{}, spans [{}]",
                job.key.level,
                job.key.x,
                job.key.z,
                if job.cells { " cells" } else { "" },
                at.x,
                at.y,
                y,
                name(top),
                if col.is_some_and(|col| col.top != 0) { "saved" } else { "formula" },
                (over & 0xFFFF) as u16 as i16,
                if over >> 16 == 0 { "-" } else { name(over >> 16) },
                if words[w + 3] & WET_RAISED != 0 { ", wet raised" } else { "" },
                spans.join(", ")
            );
            if LINES.fetch_add(1, Relaxed) >= 200_000 {
                return;
            }
        }
    }
}

/// What came back for `job`, meshed on a worker.
pub fn made(job: LodJob, mut words: Vec<u32>) {
    // tile-key: skip (request diagnostics only)
    job.slot.set(trace::Phase::MeshQueue);
    // tile-key: end skip
    trace::step(job.key, "gpu-made", 0, false);
    timing::stamp(job.key, timing::Stage::Read);
    let key = job.key;
    jobs::spawn(jobs::Kind::Finish, key, job.lane, made_pool(), move || {
        let busy = timing::start();
        // tile-key: skip (request diagnostics only)
        job.slot.set(trace::Phase::Mesh);
        // tile-key: end skip
        timing::stamp(job.key, timing::Stage::MeshStart);
        if !job.still_wanted() {
            return;
        }
        // Preserve the generated material and local relief while joining
        // the export. Only missing samples without live edits enter this list.
        for &(k, anchor, weight) in &job.edge {
            let w = k * WORDS;
            let natural = words[w] as i16 as i32;
            let y = natural + ((anchor as i32 - natural) as f32 * (weight as f32 / 65535.0)).round() as i32;
            if y != natural {
                words[w] = (words[w] & 0xffff_0000) | (y as u16 as u32);
                // Drop a buried liquid or a cave opening at the old elevation.
                if words[w + 2] >> 16 == 0 || words[w + 2] as i16 as i32 <= y {
                    words[w + 2] = 0;
                }
                words[w + 3] &= !0xffff;
            }
        }
        if !job.columns.is_empty() || !job.edits.is_empty() {
            let (s, o) = (1 << job.key.level, job.key.origin());
            let c = content();
            let dim = &c.dims[job.dim as usize];
            let heights = lod_edit_heights(dim.min_cube_y, dim.max_cube_y);
            for k in 0..SAMPLES {
                let (i, j) = ((k as i32 % SIDE) - BORDER, (k as i32 / SIDE) - BORDER);
                let at = o + IVec2::new(i * s + s / 2, j * s + s / 2);
                let w = k * WORDS;
                // chiacraft: at every level (upstream: only cells of 1 or 2), so coarse tiles show what
                // the server saved (an imported world's land, our CPU features) instead of the formula.
                // chiacraft (lod-ab, lu29): the saved column's own biome, where it carries one, for
                // the tints (`lod_tops::BIOME_SHIFT`).
                if let Some(biome) = job
                    .columns
                    .get(&at)
                    .and_then(|col| crate::server::lod_tops::light_biome(col.light))
                {
                    words[w + 1] = (words[w + 1] & !0xFFFF) | biome as u32;
                }
                if let Some(col) = job.columns.get(&at).filter(|col| col.top != 0) {
                    let (y, top, under) = (col.y, col.top, col.under);
                    let natural_y = (words[w] as u16) as i16 as i32;
                    if y != natural_y {
                        if words[w + 2] >> 16 == 0 {
                            words[w + 2] = 0;
                        }
                        let gap = words[w + 3];
                        let depth_mask = lod_gpu::CAVE_DEPTH_MASK;
                        let floor = (gap & depth_mask) as i32;
                        let roof = ((gap >> lod_gpu::CAVE_ROOF_SHIFT) & depth_mask) as i32;
                        let shift = y.saturating_sub(natural_y);
                        words[w + 3] &= !0xFFFF;
                        if floor > roof + 1 && shift >= -roof && shift <= depth_mask as i32 - floor {
                            words[w + 3] |= (floor + shift) as u32
                                | ((roof + shift) as u32) << lod_gpu::CAVE_ROOF_SHIFT
                                | gap & lod_gpu::CAVE_OPEN_FLOOR;
                        }
                    }
                    words[w] = (y as u32 & 0xFFFF) | (top << 16);
                    words[w + 1] = (words[w + 1] & 0xFFFF) | (under << 16);
                    // chiacraft (farwater-beds, 12-06): an imported lake's water over its saved bed,
                    // drawn see-through like a generated sea (`over`); a column known dry loses the
                    // formula's sea (a cave mouth, state 0 with its depth, stays).
                    match if water_beds() { col.water } else { 0 } {
                        0 => {}
                        crate::server::lod_tops::NO_WATER => {
                            if words[w + 2] >> 16 != 0 {
                                words[w + 2] = 0;
                            }
                        }
                        s => words[w + 2] = (col.water_y as i16 as u16 as u32) | (s << 16),
                    }
                } else if !job.edits.is_empty() {
                    apply_surface_edits(c, &job.edits, at, heights.clone(), job.terrain.stone, &mut words[w..w + WORDS]);
                }
            }
        }
        // chiacraft (far-inland-water, 12-15, `core:far_inland_water`): water over columns above the
        // sea that the terrain's mod puts there by decoration (tarns, calderas' lakes), drawn as a
        // generated sea over its bed (see-through, by its depth). Not over a saved column's own
        // water, nor where the sample already has water as high.
        if inland_water()
            && let Some(terrain) = content().dims[job.dim as usize].terrain.as_ref()
            && let (Some(fw), Some((_, water))) = (terrain.far_water, terrain.sea)
        {
            let (s, o) = (1 << job.key.level, job.key.origin());
            for k in 0..SAMPLES {
                let (i, j) = ((k as i32 % SIDE) - BORDER, (k as i32 / SIDE) - BORDER);
                let at = o + IVec2::new(i * s + s / 2, j * s + s / 2);
                let w = k * WORDS;
                if job.columns.get(&at).is_some_and(|col| col.has_water()) {
                    continue;
                }
                let ground = (words[w] as u16) as i16 as i32;
                let over = words[w + 2];
                let Some(level) = fw.level(job.seed, job.dim, at.x, at.y, ground) else { continue };
                if over >> 16 != 0 && (over as u16) as i16 as i32 >= level {
                    continue;
                }
                words[w + 2] = (level as i16 as u16 as u32) | (water << 16);
            }
        }
        tile_probe(&job, &words);
        let snapshot = crate::generation::Snapshot::new(content(), job.dim, job.seed, u32::MAX);
        let meshing = Instant::now();
        let (quads, counts, y) = mesh(snapshot, job.key, &words, &job.columns, &job.terrain, job.cells, job.sites.as_deref());
        mesh_time::add(meshing.elapsed());
        let mesh = Arc::new(LodMesh { key: job.key, quads, counts, y });
        trace::step(job.key, "meshed", 0, false);
        timing::stamp(job.key, timing::Stage::Meshed);
        // tile-key: skip (request diagnostics only)
        job.slot.set(trace::Phase::Inbox);
        // tile-key: end skip
        let _ = job.done.send(Ok(BuiltTile::Meshed(mesh.clone())));
        job.cache.store(&mesh);
        timing::busy(true, busy);
    });
}

fn lod_edit_heights(min_cube_y: i32, max_cube_y: i32) -> std::ops::RangeInclusive<i32> {
    // Open-ended dimensions use i32 extrema. LOD samples only store i16 heights.
    let min_y = min_cube_y.saturating_mul(16).max(i16::MIN as i32);
    let max_y = max_cube_y
        .saturating_mul(16)
        .saturating_add(15)
        .min(i16::MAX as i32);
    min_y..=max_y
}

/// Apply a fill to the same column that the distant mesh samples, including columns that were
/// never loaded. The tile already approximates undisplayed layers with its under-surface block.
fn apply_surface_edits(
    c: &Content,
    edits: &[crate::server::area::AreaFill],
    at: IVec2,
    limits: std::ops::RangeInclusive<i32>,
    stone: u32,
    words: &mut [u32],
) {
    let (min_y, max_y) = limits.into_inner();
    let y = (words[0] as u16) as i16 as i32;
    let top = words[0] >> 16;
    let under = words[1] >> 16;
    let soil = (words[3] >> lod_gpu::SOIL_DEPTH_SHIFT & SOIL_MASK) as i32;
    let liquid = words[2] >> 16;
    let liquid_y = words[2] as u16 as i16 as i32;
    let at_y = |y| DVec3::new(at.x as f64 + 0.5, y as f64 + 0.5, at.y as f64 + 0.5);
    let mut lo = max_y;
    let mut hi = min_y;
    let mut touched = false;
    for edit in edits {
        let (min, max) = edit.shape.bounds();
        let start = ((min.y - 0.5).ceil() as i32).max(min_y);
        let end = ((max.y - 0.5).floor() as i32).min(max_y);
        if start > end || !edit.shape.test_box(at_y(start), at_y(end)).1 {
            continue;
        }
        touched = true;
        lo = lo.min(start);
        if shows(c, edit.state) {
            hi = hi.max(end);
        }
    }
    if !touched {
        return;
    }
    let read = |height: i32| {
        let original = match height.cmp(&y) {
            std::cmp::Ordering::Less if y - height <= soil => under,
            std::cmp::Ordering::Less => stone,
            std::cmp::Ordering::Equal => top,
            std::cmp::Ordering::Greater if liquid != 0 && height <= liquid_y => liquid,
            std::cmp::Ordering::Greater => 0,
        };
        let p = IVec3::new(at.x, height, at.y);
        edits
            .iter()
            .fold(original, |state, edit| edit.state_at(p, state))
    };
    let low = (lo - 1).min(y).max(min_y);
    let high = hi.max(y).max(if liquid == 0 { y } else { liquid_y });
    let mut water = None;
    let mut ground = (low, 0);
    for height in (low..=high).rev() {
        let state = read(height);
        if !shows(c, state) {
            continue;
        }
        if c.states[state as usize].liquid.is_some() {
            water.get_or_insert((height, state));
        } else {
            ground = (height, state);
            break;
        }
    }
    let (new_y, new_top) = ground;
    if ground != (y, top) {
        words[0] = (new_y as u16 as u32) | (new_top << 16);
        words[1] = (words[1] & 0xFFFF) | (read(new_y - 1) << 16);
        let depth = (soil + new_y - y).clamp(0, u16::MAX as i32);
        words[3] = (depth as u32) << lod_gpu::SOIL_DEPTH_SHIFT;
    }
    if liquid != 0 || water.is_some() || ground != (y, top) {
        words[2] = water.map_or(0, |(height, state)| (height as u16 as u32) | (state << 16));
    }
}

/// A record of `world.wgsl`'s `vs_lod`: the `dir` face of a box at (x, y, z) in the tile, size
/// (sx, sy, sz) blocks, drawn with texture `tex`, tinted for `biome` when `tint`, corners in `ao`,
/// lit by block light `light` (`lod_tops::Span::light`) with how much of the sky's it lacks in
/// the top byte.
fn quad(
    dir: u32,
    x: i32,
    y: i32,
    z: i32,
    size: (i32, i32, i32),
    tex: u32,
    tint: u32,
    biome: u32,
    ao: u32,
    light: u32,
    scale: i32,
) -> [u32; 4] {
    let rgb = [0, 8, 16].map(|s| (light >> s) as u8);
    let sky = 15u8.saturating_sub((light >> 24) as u8);
    let extent = |n: i32| (n + scale - 1) / scale;
    let mut r = lod_record(dir, [x / scale, y, z / scale], [extent(size.0), size.1, extent(size.2)], tex, tint, biome, sky, rgb);
    if scale > 1 && (x % scale != 0 || z % scale != 0 || size.0 % scale != 0 || size.2 % scale != 0) {
        let (min, max) = scaled_edges(x, z, scale, [0; 3], [16; 3]);
        r = lod_box(r, min, max, true);
    }
    r[3] |= (ao & 0xFF) << 24;
    r
}

fn scaled_edges(x: i32, z: i32, scale: i32, mut min: [u32; 3], mut max: [u32; 3]) -> ([u32; 3], [u32; 3]) {
    for (axis, at) in [(0, x), (2, z)] {
        let offset = (at % scale) as u32 * 16;
        let scale = scale as u32;
        min[axis] = (offset + min[axis]) / scale;
        max[axis] = ((offset + max[axis] + scale - 1) / scale)
            .max(min[axis] + 1)
            .min(16);
    }
    (min, max)
}

fn sample_offset(i: i32, j: i32) -> usize {
    ((j + BORDER) * SIDE + i + BORDER) as usize * WORDS
}

fn corner_y(words: &[u32], gi: i32, gj: i32) -> i32 {
    let gi = gi.clamp(-1, CELLS);
    let gj = gj.clamp(-1, CELLS);
    let k = sample_offset(gi, gj);
    (words[k] & 0xFFFF) as u16 as i16 as i32
}

/// Empty blocks between the first solid floor and roof, as a half-open interval.
fn cave_gap(words: &[u32], i: i32, j: i32) -> Option<(i32, i32)> {
    let w = words[sample_offset(i, j) + 3];
    let floor = (w & lod_gpu::CAVE_DEPTH_MASK) as i32;
    let roof = ((w >> lod_gpu::CAVE_ROOF_SHIFT) & lod_gpu::CAVE_DEPTH_MASK) as i32;
    (floor > roof + 1).then(|| {
        let y = corner_y(words, i, j);
        (y - floor + 1, y - roof)
    })
}

fn cave_has_floor(words: &[u32], i: i32, j: i32) -> bool {
    words[sample_offset(i, j) + 3] & lod_gpu::CAVE_OPEN_FLOOR == 0
}

fn cave_cut(words: &[u32], i: i32, j: i32) -> bool {
    let w = words[sample_offset(i, j) + 2];
    w != 0 && w >> 16 == 0
}

fn sample_y(words: &[u32], gx: f32, gz: f32) -> i32 {
    let i0 = gx.floor().clamp(-1.0, (CELLS - 1) as f32) as i32;
    let j0 = gz.floor().clamp(-1.0, (CELLS - 1) as f32) as i32;
    let fx = gx - i0 as f32;
    let fz = gz - j0 as f32;
    let h = |x: i32, z: i32| corner_y(words, x, z) as f32;
    let x = |z: i32| h(i0, z) * (1.0 - fx) + h(i0 + 1, z) * fx;
    (x(j0) * (1.0 - fz) + x(j0 + 1) * fz).round() as i32
}

// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
/// chiacraft (lod-mesh reuse, 12-11, `core:alloc_reuse`, read live): the far mesher's face lists kept on
/// each far mesh thread for its next tile, not freed and made again. RF9/RF10's churn probe: `lod::mesh <-
/// made` freed ~2.4 GB a 10 s of 128 B+ pieces in the 20x leg, with 0.9-1.7 GB of 256 KB+ and 512 KB+
/// frees and the reallocs of a list growing: `faces` grown by push from empty, and each of `merged`'s two
/// passes (`merged_along`) a new list as long as its input, the input freed. With the key on, the three
/// come from here and go back here (at most `KEEP` a thread, each bounded by `reuse::Bound`), so a tile's
/// face lists cost nothing once a thread has meshed a few. The same faces in the same order: the picture
/// and the tile key are unchanged (the reuse lines sit in skip blocks beside the lines they stand for).
mod mesh_reuse {
    use super::Face;
    use std::cell::RefCell;

    /// Face lists kept a thread (`faces` and the two merge passes' lists: one tile needs three at once).
    const KEEP: usize = 3;

    thread_local! {
        static KEPT: RefCell<(Vec<Vec<Face>>, crate::reuse::Bound)> = RefCell::new((Vec::new(), crate::reuse::Bound::default()));
    }

    pub fn on() -> bool {
        crate::reuse::on()
    }

    /// An empty face list with room for at least `n`: a kept one, the largest, if any.
    pub fn take(n: usize) -> Vec<Face> {
        let mut v = KEPT.with(|k| k.borrow_mut().0.pop()).unwrap_or_default();
        v.reserve(n);
        v
    }

    /// `v` kept for the next `take` (emptied; shrunk back past its usual use); past `KEEP`, freed.
    pub fn give(v: Vec<Face>) {
        let used = v.len();
        give_used(v, used);
    }

    /// `give` for a list already drained: `used` is how many it held (the bound's measure of its use).
    pub fn give_used(mut v: Vec<Face>, used: usize) {
        v.clear();
        KEPT.with(|k| {
            let mut k = k.borrow_mut();
            let (kept, bound) = &mut *k;
            bound.settle(&mut v, used);
            if kept.len() < KEEP {
                kept.push(v);
                kept.sort_by_key(Vec::capacity);
            }
        });
    }
}

// tile-key: end skip

/// The tile's top faces and the walls down to lower neighbors: the top block for its own
/// height, then the block under it for the rest, lit as the column the cell is sampled at; then
/// what stands on the ground (`add_structures`). Sorted by part and direction (`Counts`).
fn mesh(
    snapshot: crate::generation::Snapshot<'_>,
    key: TileKey,
    words: &[u32],
    columns: &Columns,
    terrain: &TileTerrain,
    cells: bool,
    sites: Option<&ImportSites>,
) -> (Vec<[u32; 4]>, Counts, (i32, i32)) {
    let c = snapshot.c;
    let s = 1 << key.level;
    let scale = key.scale();
    let origin = key.origin();
    let at = |i: i32, j: i32| {
        let k = sample_offset(i, j);
        let (a, b) = (words[k], words[k + 1]);
        let col = IVec2::new(origin.x + i * s + s / 2, origin.y + j * s + s / 2);
        (
            a >> 16,
            b & 0xFFFF,
            b >> 16,
            columns
                .get(&col)
                .map_or(0, |c| c.light & ((1 << crate::server::lod_tops::BIOME_SHIFT) - 1)),
        )
    };
    // What stands over a cell's ground: its top and block.
    let over = |i: i32, j: i32| {
        let w = words[sample_offset(i, j) + 2];
        ((w & 0xFFFF) as u16 as i16 as i32, w >> 16)
    };
    let cave_mouth = |i: i32, j: i32| {
        let (depth, surface) = over(i, j);
        (surface == 0 && depth > 0).then(|| corner_y(words, i, j) + depth)
    };
    // Under a surface (a sea) the sky's light on the ground after `depth` blocks of it, as in the
    // cubes.
    static SKY: std::sync::LazyLock<[([u8; 17], Option<i32>); 16]> = std::sync::LazyLock::new(|| {
        std::array::from_fn(|opacity| {
            let mut sky = [15; 17];
            for depth in 1..sky.len() {
                sky[depth] = crate::world::light::step(sky[depth - 1], opacity as u8, true);
            }
            let dark = sky.iter().position(|&v| v == 0).map(|d| d as i32);
            (sky, dark)
        })
    });
    let sky_under = |surface: u32| &SKY[c.tight[surface as usize].opacity.min(15) as usize];
    let light_of = |i: i32, j: i32, y: i32, light: u32| match over(i, j) {
        (top_y, surface) if surface != 0 => light | ((15 - sky_under(surface).0[(top_y - y).clamp(0, 16) as usize]) as u32) << 24,
        _ => light,
    };
    if key.level >= 2 && wet_log() {
        let raised = (0..CELLS)
            .flat_map(|j| (0..CELLS).map(move |i| (i, j)))
            .filter(|&(i, j)| words[sample_offset(i, j) + 3] & WET_RAISED != 0)
            .count();
        if raised > 0 {
            let kept = prefilter(key.level) && prefilter_wet();
            log::debug!(
                target: "load",
                "far wet L{} {} {}: {} cells a shore corner lifts over the sea ({})",
                key.level,
                key.x,
                key.z,
                raised,
                if kept { "kept wet" } else { "drawn dry" }
            );
        }
    }
    let mut h = height_grid(words, key.level == 0);
    // Ground deeper than the sky's light reaches is as dark at any depth: it is laid as high as
    // that, a flat floor of few quads and no walls.
    let deepest = h.iter().flatten().copied().min().unwrap_or(0);
    for j in -1..=CELLS {
        for i in -1..=CELLS {
            let (top_y, surface) = over(i, j);
            // chiacraft: at every level, as `made` takes the columns (upstream: only cells of 1 or 2).
            {
                let p = origin + IVec2::new(i * s + s / 2, j * s + s / 2);
                if columns
                    .get(&p)
                    .is_some_and(|col| col.top != 0 || !col.spans.is_empty())
                {
                    h[(i + 1) as usize][(j + 1) as usize] = corner_y(words, i, j);
                }
            }
            if surface != 0
                && let Some(dark) = sky_under(surface).1
            {
                let y = &mut h[(i + 1) as usize][(j + 1) as usize];
                *y = (*y).max(top_y - dark);
            }
        }
    }
    // Far off a face is its first layer.
    let face_of = |state: u32, dir| terrain.faces[state as usize][dir];
    // chiacraft (far-cover, 12-04): the cover hooks (`surface_cover`, base's decoration:
    // `decor::far_plant`) give a level-0 tile its cells' plant states, for its far plants below,
    // without generating its cubes. Not Weft's even tint from them, at any level (`vs_lod`'s
    // cover darkens the ground from the plants instead): the land looks as before the hook.
    // chiacraft (forest-floor, 12-07): with `core:far_forest_floor`, up to `FAR_FLOOR_LEVELS` the
    // same samples also give the cells' floor colour, the tops' (`cover`), from the hooks' floor.
    let floor = far_forest_floor_on() && key.level <= FAR_FLOOR_LEVELS;
    let plant_levels = far_plant_levels();
    let mut plant_states = None;
    let mut cover: Option<cover::Colors> = None;
    if let Some(hooks) = terrain
        .cover
        .as_ref()
        .filter(|_| key.level <= plant_levels || floor)
    {
        let mut states = [[[(0, u8::MAX, u8::MAX); 4]; GRID]; GRID];
        let want_states = key.level <= plant_levels;
        let colors = hooks.colors(c, snapshot.seed, key, words, columns, want_states.then_some(&mut states), floor);
        if want_states {
            plant_states = Some(states);
        }
        if floor {
            cover = Some(colors);
        }
    }
    let mut forest = terrain
        .forest
        .instances(c, key, Some((words, &h)), columns, sites);
    // chiacraft (import-hold, 12-08, `core:far_import_scatter`): none in an imported world, whose land
    // carries its own trees: a level-0 tile over columns not in yet drew our scatter (saguaros, our
    // trees) on the formula's ground there (`Detail::structures` asks only the saved columns).
    let scatter = key.level == 0 && (!imported(snapshot.dim) || far_import_scatter());
    // chiacraft (far-trees-past-import, 12-10): but past its edge our trees stand on a level-0 tile too,
    // as the cubes there grow them (the band right past the cubes at view 8: without them the cubes'
    // trees faded out over bare snow, the ghost trees of ftq_o1_v8_k1), on the block columns that are
    // ours (`ImportSites`) only; its plants stay as before.
    let trees_only = key.level == 0 && !scatter && sites.is_some();
    let mut detail = (scatter || trees_only).then(|| detail::Detail::new(snapshot));
    let generated = detail
        .as_mut()
        .map(|detail| detail.structures(key, columns, &h, &mut forest, sites.filter(|_| trees_only)));
    if trees_only {
        detail = None;
    }
    let ground_light = |i: i32, j: i32, y, light| shade_sky(light_of(i, j, y, light), forest.shadow[(i + 1) as usize][(j + 1) as usize]);
    let mut faces = Vec::new();
// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
    if mesh_reuse::on() {
        faces = mesh_reuse::take(0);
    }
// tile-key: end skip
    let (mut lo, mut hi) = (i32::MAX, i32::MIN);
    let mut plant_mesh = Vec::new();
    // chiacraft (far-cover, 12-04): a far tile's plants, whether or not a feature gives the land
    // an even cover tint (Weft's `surface_cover` cells): one record a cell with a plant, which the
    // pack lays as a darker square on its ground past where the tufts stop (`vs_lod`'s cover). Up
    // to `FAR_PLANT_LEVELS`, the plant from the cover hooks (one sample a cell, `Cover::colors`);
    // at level 0 without hooks, read from its cube (`Detail::plant_at`, a whole cube generated).
    if key.level <= plant_levels && (plant_states.is_some() || detail.is_some()) {
        // chiacraft (far-tree-cover, 12-09, `core:far_plant_samples`): a coarse cell (level 1 and up)
        // with the hooks' samples carries a record at each sample with a plant, at that sample's
        // block, as wide as a sample's share of the cell: one at its middle halved the ground's cover
        // at each level (ftc43: d2 and d1 banks bare where d4 had a thin carpet), and stood on the
        // water beside a cell's land (ftc43 near_d2: tufts over the sea by the islet). Up to four, so
        // its tufts stay a block tall and come no closer than the samples do.
        let spread = key.level >= 1 && far_plant_samples() > 1 && plant_states.is_some();
        let side = s.min(2);
        let unit = 16 / s.min(16);
        for j in 0..CELLS {
            for i in 0..CELLS {
                let mut no_cell = None;
                let cell = match &mut cover {
                    Some(cells) => &mut cells[(i + 1) as usize][(j + 1) as usize],
                    None => &mut no_cell,
                };
                if over(i, j) != (0, 0) {
                    continue;
                }
                let corner_at = origin + IVec2::new(i * s, j * s);
                // Each spot: its block's offset in the cell, the hooks' plant there, and its record's
                // x and z edges (sixteenths of the cell).
                let mut spots = [(IVec2::ZERO, None, [0u32, 16], [0u32, 16]); 4];
                let mut count = 1;
                if spread {
                    let states = plant_states.as_ref().unwrap();
                    let stride = (s / side) as u32;
                    count = 0;
                    for &(plant, x, z) in states[(i + 1) as usize][(j + 1) as usize]
                        .iter()
                        .take(far_plant_samples())
                    {
                        if x == u8::MAX {
                            continue;
                        }
                        let (x, z) = (x as u32, z as u32);
                        // The sample's block, a sample's share wide around it, kept in the cell.
                        let span = |o: u32| {
                            let mid = o * unit as u32 + unit as u32 / 2;
                            let half = stride * unit as u32 / 2;
                            let lo = mid.saturating_sub(half).min(16 - 2 * half);
                            [lo, lo + 2 * half]
                        };
                        spots[count] = (IVec2::new(x as i32, z as i32), Some(plant), span(x), span(z));
                        count += 1;
                    }
                } else {
                    spots[0].0 = IVec2::splat(s / 2);
                }
                let water_plants_on_bed = far_water_plants_on_bed();
                let mut planted = false;
                for &(offset, sampled, xs, zs) in &spots[..count] {
                    // chiacraft (far-tree-cover, 12-09, `core:far_water_plants_on_bed`): a saved plant in a
                    // column with water over its bed (an imported world's seagrass, kelp) stands on that
                    // bed under the water, as the cubes draw it, past the water checks below; it stood on
                    // `LodColumn::top_y`, the water's top (farwater-beds), a tuft on the sea (ftc58: the
                    // bay's seagrass in clumps on the surface). Ronald 12-09: "Under the water".
                    let at_pos = corner_at + offset;
                    let col = columns.get(&at_pos);
                    let saved = col.map_or(0, |col| col.plant);
                    let saved_plant = saved != 0 && saved != crate::server::lod_tops::NO_PLANT;
                    let on_bed = saved_plant && water_plants_on_bed && col.is_some_and(|col| col.has_water());
                    // chiacraft (far-tree-cover, 12-09): no record over water. The cell's own corner
                    // is dry (`over` above), but the ground mesh dips to the sea at a wet corner
                    // beside it, and a record reaching that corner's half stood on the water (ftc46
                    // probe: magenta dots over the sea by the islets at d2).
                    let near_x: &[i32] = match (xs[0] < 8, xs[1] > 8) {
                        (true, true) => &[0, 1],
                        (true, false) => &[0],
                        _ => &[1],
                    };
                    let near_z: &[i32] = match (zs[0] < 8, zs[1] > 8) {
                        (true, true) => &[0, 1],
                        (true, false) => &[0],
                        _ => &[1],
                    };
                    if !on_bed
                        && near_x
                            .iter()
                            .any(|&dx| near_z.iter().any(|&dz| over(i + dx, j + dz).1 != 0))
                    {
                        continue;
                    }
                    // Nor on a bar at the sea's own level beside water: its top is flush with the sea
                    // around it, so the tufts stood in open water (ftc47 near_d2: a clump on a
                    // sandbar out in the bay, pack on and off).
                    let top = column(&h, i, j);
                    let wet_guard = far_plant_wet_guard();
                    if !on_bed
                        && wet_guard
                        && (-1..=1).any(|dz| (-1..=1).any(|dx| matches!(over(i + dx, j + dz), (sea, s) if s != 0 && top <= sea)))
                    {
                        continue;
                    }
                    // A saved plant (an imported world's grass or flower), or a saved none, first. A
                    // saved plant stands on its column's top as drawn (`LodColumn::top_y`), which may be
                    // spans over the cell's ground (an imported hill over the terrain formula's); a water
                    // plant on its bed (above).
                    let y = match col {
                        Some(col) if on_bed => col.y + 1,
                        Some(col) if saved_plant => col.top_y() + 1,
                        _ => column(&h, i, j) + 1,
                    };
                    // chiacraft (far-tree-cover, 12-09, `core:far_plant_wet_guard`): never under water: no record
                    // whose base is at or below the water's surface in its cell or one beside it, at any
                    // level, saved plants too (Ronald 12-09: "check if the plants are underwater").
                    if !on_bed
                        && wet_guard
                        && (-1..=1).any(|dz| (-1..=1).any(|dx| matches!(over(i + dx, j + dz), (sea, s) if s != 0 && y <= sea)))
                    {
                        continue;
                    }
                    if saved == 0 && col.is_some_and(|col| col.spans.iter().any(|s| s.bottom <= y && s.top >= y)) {
                        continue;
                    }
                    let (_, biome, _, light) = at(i, j);
                    let p = IVec3::new(at_pos.x, y, at_pos.y);
                    let state = match (saved, sampled, &plant_states, &mut detail) {
                        (crate::server::lod_tops::NO_PLANT, ..) => 0,
                        (s, ..) if s != 0 => s,
                        (_, Some(sampled), ..) => sampled,
                        (_, None, plant_states, detail) => match (plant_states, detail) {
                            (Some(states), _) => states[(i + 1) as usize][(j + 1) as usize][0].0,
                            (None, Some(detail)) => detail.plant_at(p),
                            (None, None) => 0,
                        },
                    };
                    let color = terrain
                        .cover
                        .as_ref()
                        .and_then(|cv| cv.plant_color(c, state, biome as u16));
                    let top = detail::plant_record(
                        c,
                        IVec2::new(i, j),
                        s / scale,
                        y,
                        state,
                        biome,
                        ground_light(i, j, y, light),
                        color,
                        (xs, zs),
                        &mut plant_mesh,
                    );
                    if top > y {
                        hi = hi.max(top);
                        planted = true;
                    }
                }
                // The floor's colour stays under a plant (forest-floor).
                if planted && !floor {
                    *cell = None;
                }
            }
        }
    }
    let plants = |i: i32, j: i32| {
        cover
            .as_ref()
            .and_then(|cells| cells[(i + 1) as usize][(j + 1) as usize])
            .filter(|cell| cell.share == 0.0)
    };
    // chiacraft (forest-floor, 12-07): a cell's floor (`Cover::colors`' `floor`), for its top face
    // (`lod_face::FLOOR`): its share in steps; none under the first half step, or for a ground
    // tinted other than as grass (kind 1) or a biome past 255 (`lod_set_floor`'s bits).
    let floor_of = |i: i32, j: i32, tint: u32, biome: u32| {
        let cell = cover
            .as_ref()
            .and_then(|cells| cells[(i + 1) as usize][(j + 1) as usize])
            .filter(|cell| cell.share > 0.0 && tint <= 1 && biome < 256)?;
        let level = (cell.share.min(1.0) * lod_face::FLOOR_LEVELS as f32).round() as u8;
        (level > 0).then_some(cover::Appearance { gain: cell.gain, pattern: None, floor: level })
    };
    // chiacraft (cave-sky, 12-03): how far a cave under a roof lies from an open cut, in blocks
    // through the cave's columns, up to the sky's reach. A sinkhole's shaft is wider below than
    // its mouth: the walls and faces under its rim take the shaft's light from the side, as the
    // cubes' sky light spreads (upstream shaded them by depth under the roof only: nc87 cs7,
    // seed 5's sinkhole walls black under a 5-block rim beside the open shaft).
    let open_reach = {
        let bfs = Instant::now();
        let span = -BORDER..SIDE - BORDER;
        let index = |i: i32, j: i32| ((j + BORDER) * SIDE + i + BORDER) as usize;
        let mut queue = std::collections::VecDeque::new();
        for j in span.clone() {
            for i in span.clone() {
                if cave_cut(words, i, j) {
                    queue.push_back((i, j));
                }
            }
        }
        // A tile with no cut has nothing to spread: no grid at all.
        let mut reach = if queue.is_empty() { Vec::new() } else { vec![i32::MAX; (SIDE * SIDE) as usize] };
        for &(i, j) in &queue {
            reach[index(i, j)] = 0;
        }
        let spread = !queue.is_empty();
        while let Some((i, j)) = queue.pop_front() {
            let next = reach[index(i, j)] + s;
            if next >= CAVE_LIGHT_REACH {
                continue;
            }
            for (ni, nj) in [(i - 1, j), (i + 1, j), (i, j - 1), (i, j + 1)] {
                if span.contains(&ni) && span.contains(&nj) && reach[index(ni, nj)] > next && cave_gap(words, ni, nj).is_some() {
                    reach[index(ni, nj)] = next;
                    queue.push_back((ni, nj));
                }
            }
        }
        mesh_time::add_open_reach(bfs.elapsed(), spread);
        move |i: i32, j: i32| {
            if !reach.is_empty() && span.contains(&i) && span.contains(&j) { reach[index(i, j)] } else { i32::MAX }
        }
    };
    for j in 0..CELLS {
        for i in 0..CELLS {
            let y = column(&h, i, j);
            let (top, biome, _, light) = at(i, j);
            let lit = ground_light(i, j, y, light);
            let lit = cave_mouth(i, j).map_or(lit, |mouth| {
                // chiacraft (cave-sky, 12-02): a cut's floor in reach lies open to the sky at every
                // level (upstream: level 0 only; nc76 cp0: a level-2 tile drew seed 5's sinkhole floor
                // at sky-15, black, where its cubes are lit stone).
                let loss = if cave_has_floor(words, i, j) { 0 } else { mouth - y };
                shade_sky(lit, loss)
            });
            let (tex, tint) = face_of(top, 3);
            if cave_mouth(i, j).is_none() || cave_has_floor(words, i, j) {
                faces.push(Face {
                    blend: 0,
                    dir: 3,
                    at: [i * s, y, j * s],
                    size: [s, 1, s],
                    tex,
                    tint,
                    biome,
                    ao: ao_bits(&h, i, j, 3, y),
                    light: lit,
                    part: ALWAYS,
                    cover: plants(i, j)
                        .map(|cell| cover::Appearance { gain: cell.gain, pattern: None, floor: 0 })
                        .or_else(|| floor_of(i, j, tint, biome)),
                });
            }
            (lo, hi) = (lo.min(y), hi.max(y + 1));
            if let Some((floor, roof)) = cave_gap(words, i, j) {
                for (dir, by) in [(3, floor - 1), (2, roof)] {
                    // A coarse search can stop at the adjacent lip while the
                    // cave continues below. Close that sampled interval in
                    // shadow so a view under the roof cannot see the sky.
                    let truncated_floor = dir == 3 && !cave_has_floor(words, i, j);
                    let loss = if truncated_floor { CAVE_LIGHT_REACH } else { CAVE_LIGHT_REACH.min(open_reach(i, j)) };
                    let (tex, tint) = face_of(terrain.stone, dir as usize);
                    faces.push(Face {
                        blend: 0,
                        dir,
                        at: [i * s, by, j * s],
                        size: [s, 1, s],
                        tex,
                        tint,
                        biome,
                        ao: 0xFF,
                        light: shade_sky(light, loss),
                        part: ALWAYS,
                        cover: None,
                    });
                    lo = lo.min(by);
                }
            }
            // A sea's surface, unshaded as a liquid's.
            let (top_y, surface) = over(i, j);
            if surface != 0 && top_y > y {
                let (tex, tint) = face_of(surface, 3);
                let part = if c.states[surface as usize].layer == weft_abi::RenderLayer::Translucent { SURFACE } else { ALWAYS };
                // chiacraft (farwater-depth, 12-06): a see-through sea's depth over its ground, 1..15
                // blocks, in the AO byte its flat top has no use for (`vs_lod` reads it back for
                // `fs_lod_surface`): the bed under it lit as the water leaves it, as near water's.
                // Water's only (tint 3, the shader's `WATER_TINT`, which alone reads it back): ice is
                // see-through too, and its depth read as corner shade drew dark triangles over a
                // frozen lake (ps_gen fwd, every preset).
                let mut ao = if part == SURFACE && tint == 3 && water_depth() { (top_y - y).clamp(1, 15) as u32 } else { 0xFF };
                // chiacraft (far-water-match, 12-08, `core:far_water_blend`): by a biome border, the
                // other biome around it and its share, for `vs_lod` to mix the two waters' tints
                // as the cubes blend theirs (one biome a cell: a hard step between two seas' colours).
                let mut blend = 0;
                // Only biomes known: in an imported world a sample whose saved column is not here yet
                // (cold, a neighbour's not loaded) holds the formula's biome, not the import's, and
                // read as a border it laid a straight band of the other water along the tile's edge
                // until the tile was remade (tfallfade0 f702-742).
                let known = |di: i32, dj: i32| {
                    let (ni, nj) = (i + di, j + dj);
                    let col = IVec2::new(origin.x + ni * s + s / 2, origin.y + nj * s + s / 2);
                    if columns.is_empty()
                        || columns
                            .get(&col)
                            .and_then(|c| crate::server::lod_tops::light_biome(c.light))
                            .is_some()
                    {
                        at(ni, nj).1
                    } else {
                        biome
                    }
                };
                if part == SURFACE
                    && tint == 3
                    && water_blend()
                    && let Some((other, corners)) = water_blend_of(biome, water_blend_r(key.level), known)
                {
                    // The corners' low 3 bits beside the depth; 0xFF stays "no depth, plain AO" (the
                    // one corner bit lost there is a quarter at one corner of a 15-deep cell).
                    ao = 0x80 | (corners & 7) << 4 | if ao == 0xFF { 0 } else { ao };
                    if ao == 0xFF {
                        ao = 0xEF;
                    }
                    blend = (other + 1) | corners << 16;
                }
                faces.push(Face {
                    blend,
                    dir: 3,
                    at: [i * s, top_y, j * s],
                    size: [s, 1, s],
                    tex,
                    tint,
                    biome,
                    ao,
                    light,
                    part,
                    cover: None,
                });
                hi = hi.max(top_y + 1);
            }
        }
    }
    for j in 0..CELLS {
        for i in 0..CELLS {
            let (top, biome, under, light) = at(i, j);
            let y = column(&h, i, j);
            let gap = cave_gap(words, i, j);
            let soil = (words[sample_offset(i, j) + 3] >> lod_gpu::SOIL_DEPTH_SHIFT & SOIL_MASK) as i32;
            let light = ground_light(i, j, y, light);
            for (dir, (di, dj)) in [(0usize, (-1, 0)), (1, (1, 0)), (4, (0, -1)), (5, (0, 1))] {
                // At the tile's edge the tile beside may be of another level, its ground not
                // where this one's sample says: the wall goes on down below it (a skirt), or
                // the sky shows through the crack.
                let (ni, nj) = (i + di, j + dj);
                let ny = column(&h, ni, nj);
                let edge = !((0..CELLS).contains(&ni) && (0..CELLS).contains(&nj));
                let other_gap = cave_gap(words, ni, nj);
                let mouth = cave_mouth(ni, nj).or_else(|| cave_mouth(i, j));
                if gap.is_some() || other_gap.is_some() || mouth.is_some() {
                    let (floor, roof) = gap.unwrap_or((y + 1, y + 1));
                    let bottom = if edge && other_gap.is_none() {
                        ny.min(y)
                            .saturating_sub(s + 2)
                            .max(y - lod_face::HEIGHT_MASK as i32)
                    } else {
                        ny + 1
                    };
                    // chiacraft (cave-sky, 12-02): a cut with its floor in reach is a sinkhole open
                    // to the sky at every level, from whichever column the mouth is (upstream: level
                    // 0 only and the neighbor's: a coarser tile drew a lit sinkhole floor between
                    // walls black from 15 under its lip, nc73 cl2).
                    let open_cut = |a: i32, b: i32| cave_cut(words, a, b) && cave_has_floor(words, a, b);
                    let open_sky = if cave_mouth(ni, nj).is_some() { open_cut(ni, nj) } else { open_cut(i, j) };
                    let sky = (bottom, y + 1, if open_sky { None } else { mouth }, i32::MAX);
                    // Under the cave's roof the wall is lit from the side as far as the cave beside
                    // it lies from an open cut (`open_reach`).
                    let below_roof = other_gap.map(|(a, b)| (a, b, Some(b + CAVE_LIGHT_REACH / 2), open_reach(ni, nj)));
                    let mut emit = |from: i32, to: i32, state: u32, mouth: Option<i32>, side: i32| {
                        if from >= to {
                            return;
                        }
                        let (tex, tint) = face_of(state, dir);
                        let mut start = from;
                        while start < to {
                            let end = mouth.map_or(to, |h| {
                                if start < h - CAVE_LIGHT_REACH {
                                    to.min(h - CAVE_LIGHT_REACH)
                                } else if start < h {
                                    to.min(start + 3)
                                } else {
                                    to
                                }
                            });
                            let lit = mouth.map_or(light, |h| shade_sky(light, (h - (start + (end - start) / 2)).min(side)));
                            // A cave's gap is air to the wall's corners, not rock.
                            let ao = ao_span_with(&h, i, j, dir, end - 1, start, |x, y, z| {
                                cave_gap(words, x, z).is_some_and(|(floor, roof)| (floor..roof).contains(&y))
                            });
                            faces.push(Face {
                                blend: 0,
                                dir: dir as u32,
                                at: [i * s, start, j * s],
                                size: [s, end - start, s],
                                tex,
                                tint,
                                biome,
                                ao,
                                light: lit,
                                part: ALWAYS,
                                cover: None,
                            });
                            lo = lo.min(start);
                            start = end;
                        }
                    };
                    // Continue the sides below the floor, including a sampled
                    // floor next to a deeper opening. Keep open shafts open.
                    let under_floor = if gap.is_some() || cave_has_floor(words, i, j) { i16::MIN as i32 } else { floor };
                    for (a, b, shadow, side) in std::iter::once(sky).chain(below_roof) {
                        for (solid_lo, solid_hi) in [(under_floor, floor), (roof, y + 1)] {
                            let (lo, hi) = (a.max(solid_lo), b.min(solid_hi));
                            emit(lo, hi.min(y - soil), terrain.stone, shadow, side);
                            emit(lo.max(y - soil), hi.min(y), under, shadow, side);
                            emit(lo.max(y), hi, top, shadow, side);
                        }
                    }
                    continue;
                }
                // Past a neighbor as high, real cubes may stand in for it lower than its sample
                // says (it is interpolated): a skirt down below that, or the sky shows through
                // between them.
                if ny > y && !edge {
                    continue;
                }
                let mut skirt = ny.min(y - 1) - s - 2;
                // A coarse edge can interpolate its neighbour up a steep slope,
                // above the finer tile that actually meets it. Reach down to the
                // low samples in the two-column border, including the ends of
                // the step. Interior walls and roofed openings stay unchanged.
                if edge && s > 1 {
                    for across in 1..=BORDER {
                        for along in -1..=1 {
                            let x = i + di * across + dj * along;
                            let z = j + dj * across + di * along;
                            let raw = words[sample_offset(x, z)] as i16 as i32;
                            skirt = skirt.min(raw - s - 2);
                        }
                    }
                }
                // Under a sea the wall goes on down to where the ground really is, the tile's
                // deepest for all (their rows stay alike): seen from the cubes' water at the edge
                // of the view, a look goes under the floor laid higher.
                if over(i, j).1 != 0 {
                    skirt = skirt.min(deepest - s - 2);
                }
                // Beside one as high inside the tile it is only ever seen where that one's
                // pixels give way to cubes.
                let part = if ny == y && !edge { BESIDE_CUBES } else { ALWAYS };
                let has_top = ny < y || edge;
                let top_y = if has_top { y - 1 } else { y };
                skirt = skirt
                    .max(top_y - lod_face::HEIGHT_MASK as i32)
                    .max(i16::MIN as i32);
                let mut bottom = skirt + 1;
                lo = lo.min(bottom);
                let (under_tex, under_tint) = face_of(under, dir);
                if ny < y
                    && over(i, j).1 == 0
                    && light & 0xFF_FFFF == 0
                    && (key.level >= canopy_level() || face_of(top, 3).1 != 1)
                    && let Some(cell) = plants(ni, nj)
                {
                    // A taller grass canopy hides the foot of the next riser. A coarse
                    // cell stands for several steps, so scale the band with the cell.
                    let start = (ny + 1).max(bottom);
                    let end = (start + (cell.height * s as f32).round() as i32).min(y + 1);
                    if end > start {
                        if start > bottom {
                            faces.push(Face {
                                blend: 0,
                                dir: dir as u32,
                                at: [i * s, bottom, j * s],
                                size: [s, start - bottom, s],
                                tex: under_tex,
                                tint: under_tint,
                                biome,
                                ao: 0xFF,
                                light,
                                part: if edge { ALWAYS } else { BESIDE_CUBES },
                                cover: None,
                            });
                        }
                        faces.push(Face {
                            blend: 0,
                            dir: dir as u32,
                            at: [i * s, start, j * s],
                            size: [s, end - start, s],
                            tex: cell.texture,
                            tint: 0,
                            biome,
                            ao: 0xFF,
                            light,
                            part,
                            cover: Some(cover::Appearance { gain: cell.gain, pattern: Some(cell.pattern), floor: 0 }),
                        });
                        bottom = end;
                    }
                }
                if has_top && bottom <= y {
                    let (tex, tint) = face_of(top, dir);
                    faces.push(Face {
                        blend: 0,
                        dir: dir as u32,
                        at: [i * s, y, j * s],
                        size: [s, 1, s],
                        tex,
                        tint,
                        biome,
                        ao: ao_bits(&h, i, j, dir, y),
                        light,
                        part,
                        cover: None,
                    });
                }
                if bottom < y {
                    faces.push(Face {
                        blend: 0,
                        dir: dir as u32,
                        at: [i * s, bottom, j * s],
                        size: [s, y - bottom, s],
                        tex: under_tex,
                        tint: under_tint,
                        biome,
                        ao: ao_span(&h, i, j, dir, top_y, (ny + 1).max(bottom).min(top_y)),
                        light,
                        part,
                        cover: None,
                    });
                }
            }
        }
    }
    let record = |f: &Face| {
        let mut q = quad(f.dir, f.at[0], f.at[1], f.at[2], (f.size[0], f.size[1], f.size[2]), f.tex, f.tint, f.biome, f.ao, f.light, scale);
        if let Some(cover) = f.cover.filter(|c| c.floor > 0) {
            crate::gpu_layout::lod_set_floor(&mut q, cover.gain, cover.floor as u32, f.biome, f.tint == 1);
        } else if let Some(cover) = f.cover {
            crate::gpu_layout::lod_set_gain(&mut q, cover.gain);
            if let Some(tex) = cover.pattern {
                crate::gpu_layout::lod_set_cover_pattern(&mut q, tex);
            }
        }
        if f.blend != 0 {
            crate::gpu_layout::lod_set_water_blend(&mut q, (f.blend & 0xFFFF) - 1, f.blend >> 16);
        }
        q
    };
    let raw = faces.len() as u32;
    let faces = merged(faces);
    let mut src = [0u32; quad_src::N];
    src[quad_src::RAW] = raw;
    for f in &faces {
        let k = match (f.part, f.dir) {
            (ALWAYS, 2 | 3) => quad_src::TOPS,
            (ALWAYS, _) => quad_src::WALLS,
            (BESIDE_CUBES, _) => quad_src::BESIDE,
            _ => quad_src::SURFACE,
        };
        src[k] += 1;
    }
    let mut parts: [Vec<[u32; 4]>; PARTS] = std::array::from_fn(|p| faces.iter().filter(|f| f.part == p).map(record).collect());
    let before_cells = parts[ALWAYS].len();
    if cells {
        add_cells(&mut parts[ALWAYS], &mut lo, &mut hi, c, key, words, columns, &h, &face_of, &terrain.ctm);
    } else {
        let mut glass = Vec::new();
        src[quad_src::FILLED] = add_structures(
            &mut parts[ALWAYS],
            &mut glass,
            &mut lo,
            &mut hi,
            c,
            key,
            words,
            columns,
            generated.as_ref(),
            &h,
            &face_of,
            &terrain.ctm,
        );
        src[quad_src::SURFACE] += glass.len() as u32;
        parts[SURFACE].extend(glass);
    }
    src[quad_src::CELLS] = (parts[ALWAYS].len() - before_cells) as u32;
    {
        // chiacraft (farcost): what of the added records a merge could take (measurement only).
        use crate::gpu_layout::lod_face as l;
        let added = &parts[ALWAYS][before_cells..];
        let boxed = |r: &[u32; 4]| r[0] >> l::PARTIAL_SHIFT & 1 != 0;
        let leafy = |r: &[u32; 4]| matches!((r[0] >> l::TINT_SHIFT) & crate::gpu_layout::tint::MASK, l::FILLED_LEAVES | l::TABLE_LEAVES);
        src[quad_src::BOXES] = added.iter().filter(|r| boxed(r)).count() as u32;
        src[quad_src::LEAVES] = added.iter().filter(|r| leafy(r)).count() as u32;
        let plain: rustc_hash::FxHashSet<[u32; 4]> = added.iter().filter(|r| !boxed(r)).copied().collect();
        src[quad_src::ROW] = plain
            .iter()
            .filter(|r| {
                let x = r[0] & l::POS_MASK;
                x > 0 && plain.contains(&[r[0] & !l::POS_MASK | (x - 1), r[1], r[2], r[3]])
            })
            .count() as u32;
    }
    {
        // chiacraft (farcost C1): block parts' faces alike along a row drawn as one; how many
        // records that takes is counted with it off too (`box-row`).
        let runs = box_runs(&parts[ALWAYS][before_cells..]);
        src[quad_src::BOX_ROW] = (parts[ALWAYS].len() - before_cells - runs.len()) as u32;
        src[quad_src::BOX_2D] = box_columns(&runs);
        if box_runs_on() {
            parts[ALWAYS].truncate(before_cells);
            parts[ALWAYS].extend(runs);
        }
    }
    let room = MAX_QUADS.saturating_sub(parts.iter().map(Vec::len).sum());
    plant_mesh.truncate(room);
    let rank = |q: &[u32; 4]| super::mesher::DIR_RANK[((q[0] >> lod_face::DIR_SHIFT) & face::DIR_MASK) as usize] as usize;
    let mut counts = [[0; 6]; PARTS];
    for (part, n) in parts.iter_mut().zip(&mut counts) {
        part.sort_by_key(rank);
        for q in part.iter() {
            n[rank(q)] += 1;
        }
    }
    counts[PLANTS][0] = plant_mesh.len() as u32;
    parts[PLANTS] = plant_mesh;
    if key.level == 0 {
        let mask = lod_face::POS_MASK;
        for q in parts.iter_mut().flatten() {
            let x = ((q[0] & mask) + lod_face::DETAIL_PAD) & mask;
            let z = ((q[0] >> lod_face::Z_SHIFT) + lod_face::DETAIL_PAD) & mask;
            q[0] = (q[0] & !(mask | (mask << lod_face::Z_SHIFT))) | x | (z << lod_face::Z_SHIFT);
        }
    }
    let space = MAX_QUADS.saturating_sub(parts.iter().map(Vec::len).sum());
    forest.instances.truncate(space);
    if !forest.instances.is_empty() {
        (lo, hi) = (lo.min(forest.y.0), hi.max(forest.y.1));
        parts[FOREST] = forest.instances;
    }
    counts[FOREST][0] = parts[FOREST].len() as u32;
    src[quad_src::PLANTS] = counts[PLANTS][0];
    src[quad_src::FOREST] = counts[FOREST][0];
    quad_src::put(key, src);
// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
    if mesh_reuse::on() {
        mesh_reuse::give(faces);
    }
// tile-key: end skip
    (parts.concat(), counts, (lo, hi))
}

/// chiacraft (farcost, 12-04): where a meshed far tile's quads come from, for the 60 s "lod quad
/// sources" line (the Manager's far land cost: which levels and which parts make the quads).
/// Kept beside the meshes, not in them, so the mesh cache is unchanged; a tile from the cache has
/// none (counted as unknown).
mod quad_src {
    use super::TileKey;
    use rustc_hash::FxHashMap;
    use std::sync::Mutex;

    /// The terrain's faces before merging (all parts).
    pub const RAW: usize = 0;
    /// After merging: the ground's tops and bottoms, its walls, skirts beside the cubes, surfaces.
    pub const TOPS: usize = 1;
    pub const WALLS: usize = 2;
    pub const BESIDE: usize = 3;
    pub const SURFACE: usize = 4;
    /// Added unmerged: cells or structures (`add_cells`, `add_structures`), plants, forest instances.
    pub const CELLS: usize = 5;
    pub const PLANTS: usize = 6;
    pub const FOREST: usize = 7;
    /// Of `CELLS`: box records (a block's part, `lod_box`: one block, never merged), leaf ones, and
    /// plain ones a row merge along x would take into the one before (same record but for x, at x - 1).
    pub const BOXES: usize = 8;
    pub const LEAVES: usize = 9;
    pub const ROW: usize = 10;
    /// Of `BOXES`: ones a run along the row takes into the one before (`box_runs`, farcost C1).
    pub const BOX_ROW: usize = 11;
    /// Faces touching a far leaf block drawn whole (`add_structures`, `core:lod_cull_filled`), taken
    /// out or not.
    pub const FILLED: usize = 12;
    /// Of the records after `box_runs`: ones a second pass across the rows would take (`box_columns`).
    pub const BOX_2D: usize = 13;
    pub const N: usize = 14;
    pub const NAMES: [&str; N] = [
        "raw",
        "tops",
        "walls",
        "beside",
        "surface",
        "cells",
        "plants",
        "forest",
        "boxes",
        "leaves",
        "row-mergeable",
        "box-row",
        "filled-touching",
        "box-2d",
    ];

    static MAP: Mutex<Option<FxHashMap<TileKey, [u32; N]>>> = Mutex::new(None);

    pub fn put(key: TileKey, src: [u32; N]) {
        MAP.lock()
            .unwrap()
            .get_or_insert_with(FxHashMap::default)
            .insert(key, src);
    }

    pub fn get(key: &TileKey) -> Option<[u32; N]> {
        MAP.lock()
            .unwrap()
            .as_ref()
            .and_then(|m| m.get(key).copied())
    }

    pub fn retain(keep: impl Fn(&TileKey) -> bool) {
        if let Some(m) = MAP.lock().unwrap().as_mut() {
            m.retain(|k, _| keep(k));
        }
    }
}

/// chiacraft (cave-sky, 12-03): the far mesher's time per tile and the part of it `open_reach`
/// takes, on the `load` channel at debug every 512 tiles (Manager: show the BFS costs next to nothing).
mod mesh_time {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::time::Duration;
    static TILES: AtomicU64 = AtomicU64::new(0);
    static MESH_NS: AtomicU64 = AtomicU64::new(0);
    static REACH_NS: AtomicU64 = AtomicU64::new(0);
    static SPREAD: AtomicU64 = AtomicU64::new(0);

    pub fn add_open_reach(took: Duration, spread: bool) {
        REACH_NS.fetch_add(took.as_nanos() as u64, Relaxed);
        SPREAD.fetch_add(spread as u64, Relaxed);
    }

    pub fn add(took: Duration) {
        let mesh = MESH_NS.fetch_add(took.as_nanos() as u64, Relaxed) + took.as_nanos() as u64;
        let tiles = TILES.fetch_add(1, Relaxed) + 1;
        if tiles.is_multiple_of(512) {
            let reach = REACH_NS.load(Relaxed);
            log::debug!(
                target: "load",
                "far mesh time: {tiles} tiles, {:.1} us a tile, of it open_reach {:.2} us ({:.2}%), {} tiles with a cut",
                mesh as f64 / tiles as f64 / 1e3,
                reach as f64 / tiles as f64 / 1e3,
                reach as f64 * 100.0 / mesh.max(1) as f64,
                SPREAD.load(Relaxed),
            );
        }
    }
}

fn shade_sky(light: u32, loss: i32) -> u32 {
    let lost = (loss.clamp(0, 15) as u32).max(light >> 24);
    light & 0xFF_FFFF | (lost << 24)
}

/// A face of a tile before it is packed.
#[derive(Clone, Copy, PartialEq)]
struct Face {
    dir: u32,
    at: [i32; 3],
    size: [i32; 3],
    tex: u32,
    tint: u32,
    biome: u32,
    ao: u32,
    light: u32,
    cover: Option<cover::Appearance>,
    /// Which of `Counts`' parts.
    part: usize,
    /// chiacraft (far-water-match, 12-08, `core:far_water_blend`): a sea top's neighbouring biome
    /// plus one (0: none) in the low 16 bits, its corners' shares above (`water_blend_of`).
    blend: u32,
}

/// `faces` with neighbors alike made one face: a flat stretch of ground is a few quads, a straight
/// cliff a few strips, not one a cell. Runs along a row first (walls facing x along z, the others
/// along x), then tops' runs alike side by side into rectangles; walls stop at strips, their
/// rows being of other heights. A face stretches only where its shading would (the corners at
/// both ends shaded alike).
fn merged(faces: Vec<Face>) -> Vec<Face> {
    let rows = merged_along(faces, |f| Some(if f.dir <= 1 { 2 } else { 0 }));
    merged_along(rows, |f| (f.dir == 2 || f.dir == 3).then_some(2))
}

/// Runs of faces alike but for where they are along the axis `along` gives (none: kept as they
/// are) made one face.
fn merged_along(mut faces: Vec<Face>, along: impl Fn(&Face) -> Option<usize>) -> Vec<Face> {
    // Alike but for where along the row: sorted together, in order along it.
    let key = |f: &Face| {
        let a = along(f);
        let mut pos = f.at;
        if let Some(a) = a {
            pos[a] = 0;
        }
        (f.dir, f.part, pos, f.size, f.tex, f.tint, f.biome, f.ao, f.light, f.cover, f.blend, a.map_or(0, |a| f.at[a]))
    };
    faces.sort_unstable_by_key(key);
// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
    // `core:alloc_reuse`: the output list from the thread's kept ones and the input given back, the same
    // faces pushed as the loop below (`merge_push`).
    if mesh_reuse::on() {
        let used = faces.len();
        let mut out = mesh_reuse::take(used);
        for f in faces.drain(..) {
            merge_push(&mut out, f, &along);
        }
        // The review's R1 (12-11): given back with the length it held, not the drained 0, so the bound's
        // average is the lists' real use and they aren't shrunk and grown again tile after tile.
        mesh_reuse::give_used(faces, used);
        return out;
    }
// tile-key: end skip
    let mut out: Vec<Face> = Vec::with_capacity(faces.len());
    for f in faces {
        if let Some(last) = out.last_mut()
            && let Some(a) = along(&f)
        {
            let (mut a_pos, mut f_pos) = (last.at, f.at);
            (a_pos[a], f_pos[a]) = (0, 0);
            let mut a_size = last.size;
            a_size[a] = f.size[a];
            let alike = Face { at: f_pos, ..f } == Face { at: a_pos, size: a_size, ..*last };
            if alike && last.at[a] + last.size[a] == f.at[a] && (f.part == SURFACE || stretches(f.dir, f.ao, a)) {
                last.size[a] += f.size[a];
                continue;
            }
        }
        out.push(f);
    }
    out
}

// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
/// chiacraft (lod-mesh reuse): one face into `out` as `merged_along`'s loop takes it: into the last one
/// when alike and touching along the axis, else pushed (`core:alloc_reuse`'s path).
fn merge_push(out: &mut Vec<Face>, f: Face, along: &impl Fn(&Face) -> Option<usize>) {
    if let Some(last) = out.last_mut()
        && let Some(a) = along(&f)
    {
        let (mut a_pos, mut f_pos) = (last.at, f.at);
        (a_pos[a], f_pos[a]) = (0, 0);
        let mut a_size = last.size;
        a_size[a] = f.size[a];
        let alike = Face { at: f_pos, ..f } == Face { at: a_pos, size: a_size, ..*last };
        if alike && last.at[a] + last.size[a] == f.at[a] && (f.part == SURFACE || stretches(f.dir, f.ao, a)) {
            last.size[a] += f.size[a];
            return;
        }
    }
    out.push(f);
}
// tile-key: end skip

/// chiacraft (farcost C1, 12-04): `records` (a tile's added cells or structures) with a block
/// part's faces alike along a row drawn as one (`lod_box_run`): the same record but one cell
/// further on, the first ending at its cell's edge and the next starting at its own, shaded so it
/// stretches. A far plant is left as it is. Each run stays where its first record was, the rest in
/// their order.
// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
// chiacraft (lod-mesh churn, 12-11): its own frame in the churn probe's sites (inlined, its frees read as `lod::mesh`).
#[inline(never)]
// tile-key: end skip
fn box_runs(records: &[[u32; 4]]) -> Vec<[u32; 4]> {
    use crate::gpu_layout::{lod_box_run, lod_face as l};
    let boxed = |r: &[u32; 4]| {
        r[0] >> l::PARTIAL_SHIFT & 1 != 0
            && !(r[3] >> l::COVER_SHIFT & 1 != 0 && (r[0] >> l::TINT_SHIFT) & crate::gpu_layout::tint::MASK == l::PLANT)
    };
    // Where along the row (position bits), and its edges along it (low edge, high edge less one).
    let along = |r: &[u32; 4]| {
        let (_, axis) = lod_box_run(r);
        let (pos, edge) = if axis == 2 { (l::Z_SHIFT, 8) } else { (0, 0) };
        (pos, edge)
    };
    // Alike but for where along the row and the edges there.
    let key = |r: &[u32; 4]| {
        let (pos, edge) = along(r);
        let mut k = *r;
        k[0] &= !(l::POS_MASK << pos);
        k[3] &= !(0xFF << edge) & !(l::BOX_RUN_MASK << l::BOX_RUN_SHIFT);
        k
    };
    let mut order: Vec<u32> = (0..records.len() as u32)
        .filter(|&i| boxed(&records[i as usize]))
        .collect();
    if order.len() < 2 {
        return records.to_vec();
    }
    order.sort_unstable_by_key(|&i| {
        let r = &records[i as usize];
        let (pos, _) = along(r);
        (key(r), (r[0] >> pos) & l::POS_MASK)
    });
    // Each run's first record, its new form; the others taken in.
    let mut first: rustc_hash::FxHashMap<u32, [u32; 4]> = rustc_hash::FxHashMap::default();
    let mut taken = vec![false; records.len()];
    let mut run: Option<(u32, [u32; 4], u32)> = None; // first index, record, last position
    for &i in &order {
        let r = records[i as usize];
        let (pos, edge) = along(&r);
        let at = (r[0] >> pos) & l::POS_MASK;
        if let Some((f, ref mut head, last)) = run {
            let (n, _) = lod_box_run(head);
            let dir = (r[0] >> l::DIR_SHIFT) & crate::gpu_layout::face::DIR_MASK;
            let ends = (head[3] >> (edge + 4)) & 15 == 15 && (r[3] >> edge) & 15 == 0;
            if key(head) == key(&r)
                && at == last + 1
                && ends
                && n < l::BOX_RUN_MASK
                && stretches(dir, r[3] >> 24, if edge == 8 { 2 } else { 0 })
            {
                // The run reaches this cell, ending where it ends.
                head[3] = head[3] & !(15 << (edge + 4)) & !(l::BOX_RUN_MASK << l::BOX_RUN_SHIFT)
                    | r[3] & (15 << (edge + 4))
                    | (n + 1) << l::BOX_RUN_SHIFT;
                taken[i as usize] = true;
                run = Some((f, *head, at));
                continue;
            }
            if n > 0 {
                first.insert(f, *head);
            }
        }
        run = Some((i, r, at));
    }
    if let Some((f, head, _)) = run
        && lod_box_run(&head).0 > 0
    {
        first.insert(f, head);
    }
    records
        .iter()
        .enumerate()
        .filter(|&(i, _)| !taken[i])
        .map(|(i, r)| first.get(&(i as u32)).copied().unwrap_or(*r))
        .collect()
}

/// chiacraft (worldpass, 12-05, measurement only): of `runs` (`box_runs`' records), how many a
/// second pass across the rows would take into the one before: the same record but one further on
/// across (z for tops and bottoms, y for walls). Voxy merges a face layer in both directions this
/// way (`ScanMesher2D`); counted before it is built.
// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
// chiacraft (lod-mesh churn, 12-11): its own frame in the churn probe's sites (inlined, its frees read as `lod::mesh`).
#[inline(never)]
// tile-key: end skip
fn box_columns(runs: &[[u32; 4]]) -> u32 {
    use crate::gpu_layout::lod_face as l;
    let boxed = |r: &[u32; 4]| r[0] >> l::PARTIAL_SHIFT & 1 != 0;
    let all: rustc_hash::FxHashSet<[u32; 4]> = runs.iter().filter(|r| boxed(r)).copied().collect();
    all.iter()
        .filter(|r| {
            let dir = (r[0] >> l::DIR_SHIFT) & crate::gpu_layout::face::DIR_MASK;
            let mut b = **r;
            if dir == 2 || dir == 3 {
                let z = (r[0] >> l::Z_SHIFT) & l::POS_MASK;
                if z == 0 {
                    return false;
                }
                b[0] = r[0] & !(l::POS_MASK << l::Z_SHIFT) | (z - 1) << l::Z_SHIFT;
            } else {
                let y = r[2] & 0xFFFF;
                b[2] = r[2] & !0xFFFF | (y.wrapping_sub(1) & 0xFFFF);
            }
            all.contains(&b)
        })
        .count() as u32
}

/// chiacraft (farcost C1): `core:lod_box_runs`, on unless set off.
fn box_runs_on() -> bool {
    config::try_by_name("core:lod_box_runs").is_none_or(|id| config::get(id) != 0.0)
}

/// Whether a face's shading holds when it is stretched along axis `along`: each corner shaded
/// like the one at the other end of the face.
fn stretches(dir: u32, ao: u32, along: usize) -> bool {
    let corners = &CORNERS[dir as usize];
    let shade = |k: usize| (ao >> (2 * k)) & 3;
    (0..4).all(|k| {
        let other = (0..4).find(|&m| m != k && (0..3).all(|ax| ax == along || corners[m][ax] == corners[k][ax]));
        other.is_none_or(|m| shade(m) == shade(k))
    })
}

fn height_grid(words: &[u32], exact: bool) -> [[i32; GRID]; GRID] {
    let mut h = [[0i32; GRID]; GRID];
    for j in -1..=CELLS {
        for i in -1..=CELLS {
            // Interpolating across an open cut lowers intact roof columns into pillars.
            let cave = (j..=(j + 1).min(CELLS))
                .any(|z| (i..=(i + 1).min(CELLS)).any(|x| cave_cut(words, x, z) || cave_gap(words, x, z).is_some()));
            let y = if exact || cave {
                corner_y(words, i, j)
            } else if i < CELLS && j < CELLS {
                sample_y(words, i as f32 + 0.5, j as f32 + 0.5)
            } else {
                let (i0, fx) = if i < CELLS { (i, 0.5) } else { (CELLS, 0.0) };
                let (j0, fz) = if j < CELLS { (j, 0.5) } else { (CELLS, 0.0) };
                let s = |x: i32, z: i32| corner_y(words, x, z) as f32;
                let a = s(i0, j0) * (1.0 - fx) + s((i0 + 1).min(CELLS), j0) * fx;
                let b = s(i0, (j0 + 1).min(CELLS)) * (1.0 - fx) + s((i0 + 1).min(CELLS), (j0 + 1).min(CELLS)) * fx;
                (a * (1.0 - fz) + b * fz).round() as i32
            };
            h[(i + 1) as usize][(j + 1) as usize] = y;
        }
    }
    h
}

fn column(h: &[[i32; GRID]; GRID], i: i32, j: i32) -> i32 {
    h[(i + 1).clamp(0, CELLS + 1) as usize][(j + 1).clamp(0, CELLS + 1) as usize]
}

fn ao_bits(h: &[[i32; GRID]; GRID], i: i32, j: i32, dir: usize, by: i32) -> u32 {
    ao_bits_with(h, i, j, dir, by, |_, _, _| false)
}

/// `ao_bits` with `air(i, y, j)` saying which blocks under a column's top are open: a cave's gap
/// (chiacraft, cave-sky 12-03; the height grid alone took everything under a column's top for
/// rock, so a wall in a cave beside a sinkhole's shaft had every corner shut, ao 0: cv1, the far
/// wall a flat dark band where the cubes' wall goes from lit to dark).
fn ao_bits_with(h: &[[i32; GRID]; GRID], i: i32, j: i32, dir: usize, by: i32, air: impl Fn(i32, i32, i32) -> bool) -> u32 {
    ao_bits_by(i, j, dir, by, |p| column(h, p[0], p[2]) >= p[1] && !air(p[0], p[1], p[2]))
}

/// chiacraft (far-relief, 12-09): `ao_bits_with` with the test for a solid block (cell x, y, cell z)
/// given whole, so a structure's faces can read its spans too (`ao_span_solid`).
fn ao_bits_by(i: i32, j: i32, dir: usize, by: i32, solid: impl Fn([i32; 3]) -> bool) -> u32 {
    let nrm = FACE_DIRS[dir];
    let axis = dir / 2;
    let (ta, tb) = match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    let base = [i + nrm[0], by + nrm[1], j + nrm[2]];
    let mut bits = 0u32;
    for (k, corner) in CORNERS[dir].iter().enumerate() {
        let sa = corner[ta] * 2 - 1;
        let sb = corner[tb] * 2 - 1;
        let mut p1 = base;
        let mut p2 = base;
        let mut p3 = base;
        p1[ta] += sa;
        p2[tb] += sb;
        p3[ta] += sa;
        p3[tb] += sb;
        let (s1, s2, s3) = (solid(p1), solid(p2), solid(p3));
        let ao = if s1 && s2 { 0 } else { 3 - u32::from(s1) - u32::from(s2) - u32::from(s3) };
        bits |= ao << (2 * k);
    }
    bits
}

fn ao_span(h: &[[i32; GRID]; GRID], i: i32, j: i32, dir: usize, top: i32, bot: i32) -> u32 {
    ao_span_with(h, i, j, dir, top, bot, |_, _, _| false)
}

/// `ao_span` with `air` as in `ao_bits_with`.
fn ao_span_with(h: &[[i32; GRID]; GRID], i: i32, j: i32, dir: usize, top: i32, bot: i32, air: impl Fn(i32, i32, i32) -> bool) -> u32 {
    ao_span_solid(i, j, dir, top, bot, |p| column(h, p[0], p[2]) >= p[1] && !air(p[0], p[1], p[2]))
}

/// chiacraft (far-relief, 12-09): `ao_span` with `ao_bits_by`'s whole solid test.
fn ao_span_solid(i: i32, j: i32, dir: usize, top: i32, bot: i32, solid: impl Fn([i32; 3]) -> bool) -> u32 {
    let hi = ao_bits_by(i, j, dir, top, &solid);
    let lo = ao_bits_by(i, j, dir, bot, &solid);
    let mut bits = 0u32;
    for (k, c) in CORNERS[dir].iter().enumerate() {
        let src = if c[1] == 1 { hi } else { lo };
        bits |= ((src >> (2 * k)) & 3) << (2 * k);
    }
    bits
}

/// `lo..=hi` with the ranges in `cover` taken out.
// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
// chiacraft (lod-mesh churn, 12-11): its own frame in the churn probe's sites (inlined, its frees read as `lod::mesh`).
#[inline(never)]
// tile-key: end skip
fn exposed(lo: i32, hi: i32, cover: &[Span]) -> Vec<(i32, i32)> {
    let mut segs = vec![(lo, hi)];
    for span in cover {
        let (a, b) = (span.bottom, span.top);
        let mut next = Vec::new();
        for (s, e) in segs {
            if b < s || a > e {
                next.push((s, e));
            } else {
                if s < a {
                    next.push((s, a - 1));
                }
                if e > b {
                    next.push((b + 1, e));
                }
            }
        }
        segs = next;
    }
    segs
}

/// A model's boxes in sixteenths, or one box around them when there are many. Tilt is dropped:
/// the distant shape is the box as it was placed.
// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
// chiacraft (lod-mesh churn, 12-11): its own frame in the churn probe's sites (inlined, its frees read as `lod::mesh`).
#[inline(never)]
// tile-key: end skip
fn model_boxes(st: &StateInfo) -> Vec<([u32; 3], [u32; 3], [u32; 6])> {
    let mut raw: Vec<([u32; 3], [u32; 3], [u32; 6])> = st
        .boxes
        .iter()
        .map(|b| {
            let edge = |v: f32| (v * 16.0).round().clamp(0.0, 16.0) as u32;
            (b.min.map(edge), b.max.map(edge), b.textures)
        })
        .filter(|(mn, mx, _)| mn.iter().zip(mx).all(|(a, c)| a < c))
        .collect();
    if raw.len() > MAX_MODEL_BOXES && far_thin() {
        // chiacraft (far-thin, 12-10): the largest boxes, not one box around them all: a fence's
        // or a pane's many boxes became a whole block (the garden's and the rose window's solid
        // columns).
        let volume = |(mn, mx, _): &([u32; 3], [u32; 3], [u32; 6])| (0..3).map(|i| mx[i] - mn[i]).product::<u32>();
        raw.sort_by_key(|b| std::cmp::Reverse(volume(b)));
        raw.truncate(MAX_MODEL_BOXES);
    } else if raw.len() > MAX_MODEL_BOXES {
        let mut mn = [16u32; 3];
        let mut mx = [0u32; 3];
        for (a, c, _) in &raw {
            for i in 0..3 {
                mn[i] = mn[i].min(a[i]);
                mx[i] = mx[i].max(c[i]);
            }
        }
        let tex = raw[0].2;
        raw = vec![(mn, mx, tex)];
    }
    raw
}

/// chiacraft (far-thin, 12-10): `core:far_thin`, on unless set off: a thin box model (a pane,
/// bars, a fence, a rod, a chain: its boxes cover under half its footprint seen from above) in a
/// merged cell is drawn as its own boxes scaled into the cell, in its own colour, not as a whole
/// cell (`add_cells`); and a model with more boxes than `MAX_MODEL_BOXES` keeps its largest, not
/// one box around them all (`model_boxes`). Off: whole cells and one box, as before. Far tiles
/// made again on a change.
fn far_thin() -> bool {
    config::try_by_name("core:far_thin").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (far-thin): a thin model's boxes (see `far_thin`), None for any other block.
// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
// chiacraft (lod-mesh churn, 12-11): its own frame in the churn probe's sites (inlined, its frees read as `lod::mesh`).
#[inline(never)]
// tile-key: end skip
fn thin_boxes(st: &StateInfo) -> Option<Vec<([u32; 3], [u32; 3], [u32; 6])>> {
    if st.model != BlockModel::Boxes || !far_thin() {
        return None;
    }
    let boxes: Vec<_> = model_boxes(st);
    let mut rows = [0u16; 16];
    for b in st.boxes.iter().filter(|b| !b.flat) {
        let edge = |v: f32| (v * 16.0).round().clamp(0.0, 16.0) as u32;
        let (mn, mx) = (b.min.map(edge), b.max.map(edge));
        for z in mn[2]..mx[2] {
            for x in mn[0]..mx[0] {
                rows[z as usize] |= 1 << x;
            }
        }
    }
    let area: u32 = rows.iter().map(|r| r.count_ones()).sum();
    (area > 0 && area * 2 < 256 && !boxes.is_empty()).then_some(boxes)
}

// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
/// chiacraft (rf14b, 12-11, `core:alloc_reuse`): `add_cells`' helpers without a list a call. RF14probe
/// (tfallRF14probe, 5090 x20 leg): after the mesher's face lists were kept, ~2.4 GB of 128 B+ frees a leg
/// stayed in `add_cells`, `model_boxes`' fresh list for every face of every box-model cell (its `own`
/// texture) and `thin_boxes`' for every span, with `exposed`'s per span face. On: a block state's boxes are
/// made once a tile and shared, and the exposed runs go into kept lists; the same boxes and runs in the
/// same order, so the same quads. Off: the functions, as before.
mod cells_reuse {
    use std::cell::RefCell;
    use std::rc::Rc;

    use rustc_hash::FxHashMap;

    use super::{Span, StateInfo};

    pub(super) type ModelBox = ([u32; 3], [u32; 3], [u32; 6]);

    /// A list as the functions gave it: their own `Vec`, one shared for the tile, or a kept one that goes
    /// back to `Kept` when dropped. Iterates its items by value, as the `Vec` did.
    pub(super) enum List<'k, T: Copy> {
        Owned(std::vec::IntoIter<T>),
        Shared(Rc<[T]>, usize),
        Kept(Vec<T>, usize, &'k RefCell<Vec<Vec<T>>>),
    }

    impl<T: Copy> List<'_, T> {
        pub(super) fn first(&self) -> Option<&T> {
            match self {
                List::Owned(it) => it.as_slice().first(),
                List::Shared(items, at) => items.get(*at),
                List::Kept(items, at, _) => items.get(*at),
            }
        }
    }

    impl<T: Copy> Iterator for List<'_, T> {
        type Item = T;
        fn next(&mut self) -> Option<T> {
            match self {
                List::Owned(it) => it.next(),
                List::Shared(items, at) => {
                    let item = items.get(*at).copied();
                    *at += 1;
                    item
                }
                List::Kept(items, at, _) => {
                    let item = items.get(*at).copied();
                    *at += 1;
                    item
                }
            }
        }
    }

    impl<T: Copy> Drop for List<'_, T> {
        fn drop(&mut self) {
            if let List::Kept(items, _, pool) = self {
                let mut items = std::mem::take(items);
                items.clear();
                pool.borrow_mut().push(items);
            }
        }
    }

    /// One tile's: the boxes of the block states met so far (by the state's address, which holds while the
    /// tile's `Content` is borrowed) and the kept run lists.
    pub(super) struct Kept {
        on: bool,
        boxes: RefCell<FxHashMap<usize, Rc<[ModelBox]>>>,
        thin: RefCell<FxHashMap<usize, Option<Rc<[ModelBox]>>>>,
        runs: RefCell<Vec<Vec<(i32, i32)>>>,
    }

    impl Kept {
        pub(super) fn new(on: bool) -> Kept {
            Kept { on, boxes: RefCell::default(), thin: RefCell::default(), runs: RefCell::default() }
        }

        pub(super) fn model_boxes(&self, st: &StateInfo) -> List<'_, ModelBox> {
            if !self.on {
                return List::Owned(super::model_boxes(st).into_iter());
            }
            let at = st as *const StateInfo as usize;
            let items = self.boxes.borrow_mut().entry(at).or_insert_with(|| super::model_boxes(st).into()).clone();
            List::Shared(items, 0)
        }

        pub(super) fn thin_boxes(&self, st: &StateInfo) -> Option<List<'_, ModelBox>> {
            if !self.on {
                return super::thin_boxes(st).map(|boxes| List::Owned(boxes.into_iter()));
            }
            let at = st as *const StateInfo as usize;
            let items = self.thin.borrow_mut().entry(at).or_insert_with(|| super::thin_boxes(st).map(Into::into)).clone();
            items.map(|items| List::Shared(items, 0))
        }

        pub(super) fn exposed(&self, lo: i32, hi: i32, cover: &[Span]) -> List<'_, (i32, i32)> {
            if !self.on {
                return List::Owned(super::exposed(lo, hi, cover).into_iter());
            }
            let (mut segs, mut next) = {
                let mut pool = self.runs.borrow_mut();
                (pool.pop().unwrap_or_default(), pool.pop().unwrap_or_default())
            };
            exposed_into(lo, hi, cover, &mut segs, &mut next);
            next.clear();
            self.runs.borrow_mut().push(next);
            List::Kept(segs, 0, &self.runs)
        }
    }

    /// `exposed` into `segs` (`next` its working list): the same runs in the same order.
    pub(super) fn exposed_into(lo: i32, hi: i32, cover: &[Span], segs: &mut Vec<(i32, i32)>, next: &mut Vec<(i32, i32)>) {
        segs.clear();
        segs.push((lo, hi));
        for span in cover {
            let (a, b) = (span.bottom, span.top);
            next.clear();
            for &(s, e) in segs.iter() {
                if b < s || a > e {
                    next.push((s, e));
                } else {
                    if s < a {
                        next.push((s, a - 1));
                    }
                    if e > b {
                        next.push((b + 1, e));
                    }
                }
            }
            std::mem::swap(segs, next);
        }
    }
}
// tile-key: end skip

/// chiacraft (far-thin): `from`..`to` sixteenths of a cell `units` wide, in whole units, at least
/// one (a pane's 2/16 in a 4-block cell is one block, in a 32-unit cell four).
fn thin_span(from: u32, to: u32, units: i32) -> (i32, i32) {
    let a = ((from as i32 * units + 8) / 16).clamp(0, units - 1);
    let b = ((to as i32 * units + 8) / 16).clamp(a + 1, units);
    (a, b)
}

/// Saved spans in this tile, one box per run of block, at the column itself. The ground is left
/// where the tile has it, so a roof is not smoothed into the neighbors.
#[allow(clippy::too_many_arguments)]
// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
// chiacraft (lod-mesh churn, 12-11): its own frame in the churn probe's sites (inlined, its frees read as `lod::mesh`).
#[inline(never)]
// tile-key: end skip
fn add_structures(
    out: &mut Vec<[u32; 4]>,
    glass: &mut Vec<[u32; 4]>,
    lo: &mut i32,
    hi: &mut i32,
    c: &Content,
    key: TileKey,
    words: &[u32],
    columns: &Columns,
    generated: Option<&detail::Structures>,
    h: &[[i32; GRID]; GRID],
    face_of: &impl Fn(u32, usize) -> (u32, u32),
    ctm: &super::ctm::Ctm,
) -> u32 {
    let s = 1 << key.level;
    let scale = key.scale();
    let origin = key.origin();
    let (x0, z0) = (origin.x, origin.y);
    let (x1, z1) = (x0 + CELLS * s, z0 + CELLS * s);
    let inside = |p: IVec2| (x0..x1).contains(&p.x) && (z0..z1).contains(&p.y);
    let columns = generated.map_or(columns, |g| &g.columns);
    let mut here: Vec<IVec2> = columns
        .iter()
        .filter(|(p, col)| !col.spans.is_empty() && inside(**p))
        .map(|(p, _)| *p)
        .collect();
    if let Some(g) = generated {
        here.extend(g.outside.keys().copied());
    }
    let (cx, cz) = (x0 + CELLS * s / 2, z0 + CELLS * s / 2);
    here.sort_by_key(|p| (p.x - cx).abs() + (p.y - cz).abs());
    let leaves = c.components.id("leaves");
    // chiacraft (worldpass, 12-05): a far leaf block is drawn whole (`FILLED_LEAVES`, no cut-out
    // texels), so any face touching one is never seen, though the cubes' fancy leaves
    // (`core:mc_leaves`) keep the faces between leaves. Taken out (`core:lod_cull_filled`): in its
    // own column, and beside only within the tile (another tile may draw that column at another
    // level or not at all). `cut` counts them, taken or not, for the quad sources line.
    let cull_filled = cull_filled();
    let filled_of = std::cell::RefCell::new(rustc_hash::FxHashMap::<u32, bool>::default());
    let filled = |b: u32| {
        *filled_of.borrow_mut().entry(b).or_insert_with(|| {
            let st = &c.states[b as usize];
            st.layer != weft_abi::RenderLayer::Translucent
                && leaves.is_some_and(|tag| c.components.has(crate::components::BLOCK, b, tag))
                && (st.model != BlockModel::Boxes || {
                    let boxes = model_boxes(st);
                    boxes.len() == 1 && boxes[0].0 == [0; 3] && boxes[0].1 == [16; 3]
                })
        })
    };
    let cut = std::cell::Cell::new(0u32);
    let hides = |block: u32, by: &Span, near: bool| {
        if super::mesher::face_hidden(c, ctm, block, by.block) {
            return true;
        }
        if near && filled(by.block) {
            cut.set(cut.get() + 1);
            return cull_filled;
        }
        false
    };
    // chiacraft (far-relief, 12-09, `core:far_span_ao`): at level 0 a structure's faces take their
    // corner shade from the spans beside them as well as the ground grid, as the cubes' faces do.
    // The grid is the ground alone, so every face standing above it had none: a far facade flat and
    // light until its cubes came (the cathedral, FFfilmW f125 against f126: the relief's dark share
    // half the cubes', Ronald "lighter, then it gets the correct shadow").
    let span_ao = s == 1 && span_ao();
    let see_glass = far_glass_see();
    let occludes_of = std::cell::RefCell::new(rustc_hash::FxHashMap::<u32, bool>::default());
    let occludes = |b: u32| {
        *occludes_of.borrow_mut().entry(b).or_insert_with(|| {
            let st = &c.states[b as usize];
            st.layer == weft_abi::RenderLayer::Opaque
                && (st.model == BlockModel::Cube
                    || st.model == BlockModel::Boxes && {
                        let boxes = model_boxes(st);
                        boxes.len() == 1 && boxes[0].0 == [0; 3] && boxes[0].1 == [16; 3]
                    })
        })
    };
    let solid = |p: [i32; 3]| {
        column(h, p[0], p[2]) >= p[1]
            || span_ao
                && columns
                    .get(&IVec2::new(x0 + p[0] * s, z0 + p[2] * s))
                    .is_some_and(|n| {
                        n.spans
                            .iter()
                            .any(|sp| sp.bottom <= p[1] && p[1] <= sp.top && occludes(sp.block))
                    })
    };
    for p in here {
        if out.len() + glass.len() >= MAX_QUADS {
            return cut.get();
        }
        let Some(col) = columns.get(&p) else { continue };
        let (i, j) = ((p.x - x0) / s, (p.y - z0) / s);
        let outside = generated.and_then(|g| g.outside.get(&p));
        let (biome, ground, spans) = if let Some((biome, spans)) = outside {
            (*biome, i16::MIN as i32, spans.as_slice())
        } else {
            (words[sample_offset(i, j) + 1] & 0xFFFF, column(h, i, j), col.spans.as_slice())
        };
        // How high the ground beside covers this column's sides.
        let skirt_hi = |ni: i32, nj: i32| {
            if outside.is_some() {
                return i32::MIN;
            }
            let n = column(h, ni, nj);
            if ni == i && nj == j || n < ground {
                i32::MIN
            } else if n > ground {
                n
            } else {
                n - 1
            }
        };
        let (lx, lz) = (p.x - x0, p.y - z0);
        for span in spans {
            let (bottom, span_hi, block, light) = (span.bottom.max(ground + 1), span.top, span.block, span.light);
            if bottom > span_hi {
                continue;
            }
            // chiacraft (lod-redesign stage 2, `core:far_glass_see`): a see-through block's faces
            // to the tile's `SURFACE` part, blended as the cubes' glass.
            let st = &c.states[block as usize];
            let sink: &mut Vec<[u32; 4]> =
                if see_glass && st.layer == weft_abi::RenderLayer::Translucent && st.liquid.is_none() { &mut *glass } else { &mut *out };
            if c.states[block as usize].model == BlockModel::Boxes {
                for (mn, mx, textures) in model_boxes(&c.states[block as usize]) {
                    let height = span_hi - bottom + 1;
                    let extrude = mn[1] == 0 && mx[1] == 16 && height > 1;
                    let mut y = bottom;
                    while y <= span_hi {
                        let top = if extrude { span_hi } else { y };
                        for dir in 0..6 {
                            let at_edge = [mn[0] == 0, mx[0] == 16, mn[1] == 0, mx[1] == 16, mn[2] == 0, mx[2] == 16][dir];
                            let hidden = at_edge
                                && match dir {
                                    2 => {
                                        y <= ground + 1
                                            || col
                                                .spans
                                                .iter()
                                                .any(|s| s.bottom <= y - 1 && s.top >= y - 1 && hides(block, s, true))
                                    }
                                    3 => {
                                        (y <= ground && mx[1] == 16)
                                            || col
                                                .spans
                                                .iter()
                                                .any(|s| s.bottom <= top + 1 && s.top >= top + 1 && hides(block, s, true))
                                    }
                                    _ => {
                                        let (dx, dz) = [(-1, 0), (1, 0), (0, 0), (0, 0), (0, -1), (0, 1)][dir];
                                        let np = IVec2::new(p.x + dx, p.y + dz);
                                        let hide = skirt_hi((np.x - x0).div_euclid(s), (np.y - z0).div_euclid(s));
                                        let beside = columns.get(&np).map_or(&[][..], |n| n.spans.as_slice());
                                        (hide != i32::MIN && top <= hide)
                                            || beside
                                                .iter()
                                                .any(|s| s.bottom <= y && s.top >= top && hides(block, s, inside(np)))
                                    }
                                };
                            if hidden {
                                continue;
                            }
                            let (fb, tint) = face_of(block, dir);
                            let own = textures[dir] & face::TEX_MASK;
                            let tex = if own == 0 { fb } else { own };
                            let r = quad(
                                dir as u32,
                                lx,
                                y,
                                lz,
                                (1, if extrude { height } else { 1 }, 1),
                                tex,
                                tint,
                                biome,
                                ao_bits_by(i, j, dir, top, solid),
                                light,
                                scale,
                            );
                            let (mn, mx) = scaled_edges(lx, lz, scale, mn, mx);
                            let mut r = lod_box(r, mn, mx, extrude);
                            if c.states[block as usize].layer == weft_abi::RenderLayer::Cutout {
                                // chiacraft (12-04): leaves at every level, the finest too. Left
                                // unmarked there (upstream: `key.level > 0`), a level-0 tile's leaves
                                // came out a flat-coloured box with no tint and no crown light:
                                // dark blobs past Medium's view of 8 where the next level showed
                                // green crowns (hv1202 r37, face classes "other covered").
                                let foliage = leaves.is_some_and(|tag| c.components.has(crate::components::BLOCK, block, tag));
                                let table = foliage && leaf_table();
                                let gain = if table {
                                    crate::gpu_layout::lod_leaf_table(biome as u16, tint as u8)
                                } else {
                                    let rgb = c.kind_color(tint as u8, Some(biome as u16));
                                    crate::gpu_layout::lod_color_gain([16, 8, 0].map(|s| ((rgb >> s) & 255) as f32 / 255.0))
                                };
                                crate::gpu_layout::lod_set_gain(&mut r, gain);
                                if foliage {
                                    let mode = if table { lod_face::TABLE_LEAVES } else { lod_face::FILLED_LEAVES };
                                    r[0] |= mode << lod_face::TINT_SHIFT;
                                }
                            }
                            sink.push(r);
                        }
                        if extrude {
                            break;
                        }
                        y += 1;
                    }
                }
            } else {
                if !col
                    .spans
                    .iter()
                    .any(|s| s.bottom == span_hi + 1 && hides(block, s, true))
                {
                    let (tex, tint) = face_of(block, 3);
                    sink.push(quad(3, lx, span_hi, lz, (1, 1, 1), tex, tint, biome, ao_bits_by(i, j, 3, span_hi, solid), light, scale));
                }
                let held = col
                    .spans
                    .iter()
                    .any(|s| s.top + 1 == bottom && hides(block, s, true));
                if !held && bottom > ground + 1 {
                    let (tex, tint) = face_of(block, 2);
                    sink.push(quad(2, lx, bottom, lz, (1, 1, 1), tex, tint, biome, ao_bits_by(i, j, 2, bottom, solid), light, scale));
                }
                for (dir, dx, dz) in [(0usize, -1, 0), (1, 1, 0), (4, 0, -1), (5, 0, 1)] {
                    let (tex, tint) = face_of(block, dir);
                    let np = IVec2::new(p.x + dx, p.y + dz);
                    let beside = columns.get(&np).map_or(&[][..], |n| n.spans.as_slice());
                    let near = inside(np);
                    let mut cover: Vec<Span> = beside
                        .iter()
                        .copied()
                        .filter(|s| hides(block, s, near))
                        .collect();
                    let n_top = skirt_hi((np.x - x0).div_euclid(s), (np.y - z0).div_euclid(s));
                    if n_top != i32::MIN {
                        cover.push(Span { bottom: n_top.saturating_sub(4096), top: n_top, block: 0, light: 0 });
                    }
                    for (s0, e0) in exposed(bottom, span_hi, &cover) {
                        let ao = ao_span_solid(i, j, dir, e0 + 1, s0, solid);
                        sink.push(quad(dir as u32, lx, s0, lz, (1, e0 - s0 + 1, 1), tex, tint, biome, ao, light, scale));
                    }
                }
            }
            *lo = (*lo).min(bottom);
            *hi = (*hi).max(span_hi + 1);
            if out.len() + glass.len() >= MAX_QUADS {
                return cut.get();
            }
        }
    }
    cut.get()
}

/// chiacraft (worldpass, 12-05): `core:lod_cull_filled`, on unless set off.
/// chiacraft (lod-morph, 12-07): `core:lod_prefilter`: whether a tile of `level` takes each cell's
/// ground as the highest of its middle column and its four corners (`terrain.wgsl` `lod`, the job's
/// fourth word), from level 2 (4 blocks a cell) up. LOD study #5a: DH's "air never wins"; with the
/// middle alone a crest could be 8 blocks lower or higher a level up, and jumped when a fade
/// swapped them (the flap log's distant mountains' shape flicker).
pub(crate) fn prefilter(level: u32) -> bool {
    level >= 2 && config::try_by_name("core:lod_prefilter").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (lod-morph, 12-07): `core:lod_morph`: whether a far tile fading in over its parent (or out
/// to it) slides its ground from its parent's (`morph_grid`, the world shaders' `lod_morph`). LOD
/// study #5b: CDLOD's geomorph, by the fade's time rather than the distance (our levels change by a
/// timed dither, `fade_len`).
fn morph_on() -> bool {
    config::try_by_name("core:lod_morph").is_none_or(|id| config::get(id) != 0.0)
}

/// A cell of `ground_grid` with no ground top.
const NO_GROUND: i16 = i16::MIN;

/// chiacraft (lod-morph): a tile's ground for `morph_grid`: each of its cells' highest whole top face
/// among what it always shows (ground, roofs; not plants, boxes or seas), as the height of its
/// plane, the `lod_morph` vertices' own; `NO_GROUND` where none. From its quads, so a tile from the
/// cache has one too.
fn ground_grid(key: TileKey, quads: &[[u32; 4]], counts: &Counts) -> Arc<[i16]> {
    use crate::gpu_layout::lod_face as l;
    let mut grid = vec![NO_GROUND; (CELLS * CELLS) as usize];
    let unit = 1i32 << key.level.min(crate::gpu_layout::lod_draw::PACKED_LEVEL);
    let pad = if key.level == 0 { l::DETAIL_PAD as i32 } else { 0 };
    let always = counts[ALWAYS].iter().sum::<u32>() as usize;
    let wide = (1u32 << l::SIZE_BITS) - 1;
    for q in &quads[..always.min(quads.len())] {
        if q[0] >> l::PARTIAL_SHIFT != 0 || (q[0] >> l::DIR_SHIFT) & crate::gpu_layout::face::DIR_MASK != 3 {
            continue;
        }
        let (x, z) = ((q[0] & l::POS_MASK) as i32 - pad, ((q[0] >> l::Z_SHIFT) & l::POS_MASK) as i32 - pad);
        let top = ((q[2] << 16) as i32 >> 16) + ((q[2] >> l::HALF_SHIFT) & l::HEIGHT_MASK) as i32;
        let (w, d) = (((q[3] & wide) + 1) as i32, (((q[3] >> l::DEPTH_SHIFT) & wide) + 1) as i32);
        if x % unit != 0 || z % unit != 0 {
            continue;
        }
        for j in (z / unit).max(0)..((z + d) / unit).min(CELLS) {
            for i in (x / unit).max(0)..((x + w) / unit).min(CELLS) {
                let cell = &mut grid[(j * CELLS + i) as usize];
                *cell = (*cell).max(top.clamp(i16::MIN as i32 + 1, i16::MAX as i32) as i16);
            }
        }
    }
    grid.into()
}

pub(crate) fn cull_filled() -> bool {
    config::try_by_name("core:lod_cull_filled").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft: merged cells' spans (`merge`, `core:lod_merge`), each a box a whole cell wide
/// over the cell's ground, faces hidden by the cells beside it. Every block a full box (far off a
/// model's shape is under a pixel), leaves filled as on coarse tiles.
#[allow(clippy::too_many_arguments)]
// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
// chiacraft (lod-mesh churn, 12-11): its own frame in the churn probe's sites (inlined, its frees read as `lod::mesh`).
#[inline(never)]
// tile-key: end skip
fn add_cells(
    out: &mut Vec<[u32; 4]>,
    lo: &mut i32,
    hi: &mut i32,
    c: &Content,
    key: TileKey,
    words: &[u32],
    columns: &Columns,
    h: &[[i32; GRID]; GRID],
    face_of: &impl Fn(u32, usize) -> (u32, u32),
    ctm: &super::ctm::Ctm,
) {
    let s = 1 << key.level;
    let scale = key.scale();
    let origin = key.origin();
    let leaves = c.components.id("leaves");
    let table = leaf_table();
    // tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
    // chiacraft (rf14b, 12-11, `core:alloc_reuse`): these shadow the helpers for this tile (`cells_reuse`):
    // a state's boxes made once a tile, the exposed runs in kept lists; off, the functions as before.
    let kept = cells_reuse::Kept::new(crate::reuse::on());
    let model_boxes = |st: &StateInfo| kept.model_boxes(st);
    let thin_boxes = |st: &StateInfo| kept.thin_boxes(st);
    let exposed = |lo: i32, hi: i32, cover: &[Span]| kept.exposed(lo, hi, cover);
    // tile-key: end skip
    // A cell's face is hidden by an opaque one or by the same block (a canopy is one mass).
    let hides = |block: u32, by: &Span| by.block == block || super::mesher::face_hidden(c, ctm, block, by.block);
    // A box model's own face texture, as the one-column draw takes it (leaves' tinted one).
    let own = |block: u32, dir: usize, fallback: u32| {
        let state = &c.states[block as usize];
        if state.model != BlockModel::Boxes {
            return fallback;
        }
        model_boxes(state)
            .first()
            .map(|(_, _, textures)| textures[dir] & face::TEX_MASK)
            .filter(|&t| t != 0)
            .unwrap_or(fallback)
    };
    let finish = |block: u32, tint: u32, biome: u32, mut r: [u32; 4]| {
        if c.states[block as usize].layer == weft_abi::RenderLayer::Cutout {
            let foliage = leaves.is_some_and(|tag| c.components.has(crate::components::BLOCK, block, tag));
            let gain = if foliage && table {
                crate::gpu_layout::lod_leaf_table(biome as u16, tint as u8)
            } else {
                let rgb = c.kind_color(tint as u8, Some(biome as u16));
                crate::gpu_layout::lod_color_gain([16, 8, 0].map(|s| ((rgb >> s) & 255) as f32 / 255.0))
            };
            crate::gpu_layout::lod_set_gain(&mut r, gain);
            if foliage {
                let mode = if table { lod_face::TABLE_LEAVES } else { lod_face::FILLED_LEAVES };
                r[0] |= mode << lod_face::TINT_SHIFT;
            }
        }
        r
    };
    for j in 0..CELLS {
        for i in 0..CELLS {
            if out.len() >= MAX_QUADS {
                return;
            }
            let p = origin + IVec2::new(i * s + s / 2, j * s + s / 2);
            let Some(col) = columns.get(&p).filter(|col| !col.spans.is_empty()) else { continue };
            let biome = words[sample_offset(i, j) + 1] & 0xFFFF;
            let ground = column(h, i, j);
            let (lx, lz) = (i * s, j * s);
            for span in &col.spans {
                let (bottom, top, block, light) = (span.bottom.max(ground + 1), span.top, span.block, span.light);
                if bottom > top {
                    continue;
                }
                // chiacraft (far-thin): a thin block's own boxes, scaled into the cell.
                if let Some(boxes) = thin_boxes(&c.states[block as usize]) {
                    let units = s / scale;
                    for (mn, mx, textures) in boxes {
                        let (x0, x1) = thin_span(mn[0], mx[0], units);
                        let (z0, z1) = thin_span(mn[2], mx[2], units);
                        let (bx, bz, sx, sz) = (lx + x0 * scale, lz + z0 * scale, (x1 - x0) * scale, (z1 - z0) * scale);
                        let tex_of = |dir: usize| {
                            let (tex, tint) = face_of(block, dir);
                            let own = textures[dir] & face::TEX_MASK;
                            (if own != 0 { own } else { tex }, tint)
                        };
                        if !col
                            .spans
                            .iter()
                            .any(|o| o.bottom == top + 1 && hides(block, o))
                        {
                            let (tex, tint) = tex_of(3);
                            out.push(finish(
                                block,
                                tint,
                                biome,
                                quad(3, bx, top, bz, (sx, 1, sz), tex, tint, biome, ao_bits(h, i, j, 3, top), light, scale),
                            ));
                        }
                        if bottom > ground + 1
                            && !col
                                .spans
                                .iter()
                                .any(|o| o.top + 1 == bottom && hides(block, o))
                        {
                            let (tex, tint) = tex_of(2);
                            out.push(finish(
                                block,
                                tint,
                                biome,
                                quad(2, bx, bottom, bz, (sx, 1, sz), tex, tint, biome, ao_bits(h, i, j, 2, bottom), light, scale),
                            ));
                        }
                        for dir in [0usize, 1, 4, 5] {
                            let (tex, tint) = tex_of(dir);
                            let ao = ao_span(h, i, j, dir, top + 1, bottom);
                            out.push(finish(
                                block,
                                tint,
                                biome,
                                quad(dir as u32, bx, bottom, bz, (sx, top - bottom + 1, sz), tex, tint, biome, ao, light, scale),
                            ));
                        }
                    }
                    *lo = (*lo).min(bottom);
                    *hi = (*hi).max(top + 1);
                    continue;
                }
                if !col
                    .spans
                    .iter()
                    .any(|o| o.bottom == top + 1 && hides(block, o))
                {
                    let (tex, tint) = face_of(block, 3);
                    let tex = own(block, 3, tex);
                    out.push(finish(
                        block,
                        tint,
                        biome,
                        quad(3, lx, top, lz, (s, 1, s), tex, tint, biome, ao_bits(h, i, j, 3, top), light, scale),
                    ));
                }
                if bottom > ground + 1
                    && !col
                        .spans
                        .iter()
                        .any(|o| o.top + 1 == bottom && hides(block, o))
                {
                    let (tex, tint) = face_of(block, 2);
                    let tex = own(block, 2, tex);
                    out.push(finish(
                        block,
                        tint,
                        biome,
                        quad(2, lx, bottom, lz, (s, 1, s), tex, tint, biome, ao_bits(h, i, j, 2, bottom), light, scale),
                    ));
                }
                for (dir, di, dj) in [(0usize, -1, 0), (1, 1, 0), (4, 0, -1), (5, 0, 1)] {
                    let (tex, tint) = face_of(block, dir);
                    let tex = own(block, dir, tex);
                    let np = IVec2::new(p.x + di * s, p.y + dj * s);
                    let beside = columns.get(&np).map_or(&[][..], |n| n.spans.as_slice());
                    let mut cover: Vec<Span> = beside.iter().copied().filter(|o| hides(block, o)).collect();
                    let n_top = column(h, i + di, j + dj);
                    cover.push(Span { bottom: n_top.saturating_sub(4096), top: n_top, block: 0, light: 0 });
                    for (s0, e0) in exposed(bottom, top, &cover) {
                        let ao = ao_span(h, i, j, dir, e0 + 1, s0);
                        out.push(finish(
                            block,
                            tint,
                            biome,
                            quad(dir as u32, lx, s0, lz, (s, e0 - s0 + 1, s), tex, tint, biome, ao, light, scale),
                        ));
                    }
                }
                *lo = (*lo).min(bottom);
                *hi = (*hi).max(top + 1);
            }
        }
    }
}

static LOD_SETTLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// chiacraft: every far tile the view wants is made, none waiting to be made again.
pub fn settled() -> bool {
    LOD_SETTLED.load(std::sync::atomic::Ordering::Relaxed)
}

/// chiacraft (lod-ab): how long tiles' columns took, merged and not, logged every 10 s at most.
fn tile_columns_timed(cells: bool, took: Duration) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static SUMS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    static LAST: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
    let i = if cells { 0 } else { 2 };
    SUMS[i].fetch_add(1, Relaxed);
    SUMS[i + 1].fetch_add(took.as_micros() as u64, Relaxed);
    let mut last = LAST.lock().unwrap();
    if last.is_none_or(|t| t.elapsed() >= Duration::from_secs(10)) {
        *last = Some(Instant::now());
        let [a, b, c, d] = SUMS.each_ref().map(|v| v.load(Relaxed));
        let ms = |n: u64, us: u64| if n == 0 { 0.0 } else { us as f64 / n as f64 / 1e3 };
        log::info!("lod tiles' columns so far: {a} merged, {:.1} ms each; {c} one-column, {:.2} ms each", ms(a, b), ms(c, d));
    }
}

/// chiacraft: whether `key` is drawn in merged cells: `core:lod_merge` on, a coarse tile, and no
/// part of it within the cubes' reach `near` (a cell a whole cell wide over the blocks there would
/// stand in front of them: lu17-lu20). As Distant Horizons, whose LOD begins past the render
/// distance.
fn wants_cells(key: TileKey, near: (IVec2, i32)) -> bool {
    // chiacraft (lod-redesign, `core:ho_cells_past_ring`): level 1 past the ring in cells too; its one-column
    // form (a 2-block cell's structures a block wide) was the denser half of the pole field.
    if key.level < 1 || key.level < 2 && !cells_l1() && !cells_past_ring() || !merge_on() {
        return false;
    }
    let (lo, size) = (key.origin(), key.size());
    let gap = |c: i32, lo: i32| (lo - c).max(c - (lo + size)).max(0);
    gap(near.0.x, lo.x).max(gap(near.0.y, lo.y)) > near.1
}

/// chiacraft (cover-batch, 12-10): the longest the distant terrain waits for the join's texture
/// preload (`core:cover_texels_batch`); past it the far cover decodes what is missing itself.
const PRELOAD_WAIT: Duration = Duration::from_secs(20);

/// chiacraft (load-priority, 12-06): `core:lod_stand_in`, off unless set on (12-06: lp_tp_on2 still showed a pale water cell over the lake at 11 s and other land at 3-6 s). Within the cubes'
/// reach a coarse tile is drawn one column a cell (`wants_cells`), each cell's one saved sample a
/// block wide: right after a teleport, before the cubes show that ground, an imported hill stood
/// as a bed of nails for 1-3 s (bdc tp, 5090 Ultra; Bliss + DH whole from 1 s). Now such a tile
/// is made in whole cells while the cubes don't show its ground (`Lod::cells_for`), and made
/// again one-column once they do (`Lod::swap_stand_ins`), as a crossing tile is.
fn stand_in() -> bool {
    config::try_by_name("core:lod_stand_in").is_some_and(|id| config::get(id) != 0.0)
}

/// chiacraft (lod-ab, 11-29): `core:lod_keep_crossing`: a merged-cell tile come into the cubes' reach
/// stays until its remake lands unless the cubes show all its ground (off: it goes at once, as before).
fn keep_crossing() -> bool {
    config::try_by_name("core:lod_keep_crossing").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (lod-ab step 2b): `core:lod_leaf_table`, on unless set off: far leaf boxes tinted from
/// the live biome table (`gpu_layout::lod_leaf_table`); off, the content's own colour baked in.
pub(crate) fn leaf_table() -> bool {
    config::try_by_name("core:lod_leaf_table").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (worldpass, 12-05): `core:lod_cells_l1`, off unless set on: level-1 tiles past the
/// cubes' reach drawn in merged cells two blocks wide (`add_cells`), not block by block
/// (`add_structures`). The Manager: a picture change, so off until Ronald picks a preset for it.
fn cells_l1() -> bool {
    config::try_by_name("core:lod_cells_l1").is_some_and(|id| config::get(id) != 0.0)
}

/// chiacraft (far-tree-cover, 12-06): `core:far_tree_cover`, on unless set off: the coarsest far
/// tiles (`FAR_LEVEL` and up, made on the GPU) draw a canopy where trees grow (`forest::Forest::cover`).
/// chiacraft (far-colour): a rule's height bound at or over this is no ceiling.
const FAR_NO_CEILING: i32 = 1 << 15;

fn far_tree_cover_on() -> bool {
    config::try_by_name("core:far_tree_cover").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (forest-floor, 12-07): `core:far_forest_floor`, on unless set off: the floor patches
/// decorations lay over the ground (a forest's leaf litter, moss, dirt) colour far tiles' tops up
/// to `FAR_FLOOR_LEVELS` (`Cover::colors`) and the GPU-made tiles' (`far_description`).
/// chiacraft (farwalls, 12-09): `core:lod_canopy_level` (2): the finest level whose risers take the grass
/// canopy band over their foot. Below it a riser is drawn as the cubes draw it (the top block's side over
/// dirt, its AO): the band, bright and green (`vs_lod`'s `grass_wall`), stood where the cubes past their
/// tufts show dirt, and the hill beside the cubes' square read lighter than it (Ronald 12-09, f250-272).
/// Only a riser under a grass top (top face tinted as grass): others keep the band at every level, as
/// before (Near LOD smooth FW 12-09: badland terraces at level 0-1 read 4-5 luma lighter without it and
/// met the cubes with a jump, f337-338).
fn canopy_level() -> u32 {
    if !ho_look() {
        return 0;
    }
    config::try_by_name("core:lod_canopy_level").map_or(2, |id| config::get(id).max(0.0) as u32)
}

/// chiacraft (rf1 D, 12-11): `core:lod_list_remake_hold` (off until proven): a tile a whole list's slices
/// mark stale is held, its old mesh shown, and made again once (`Lod::release_list_holds`).
fn list_remake_hold() -> bool {
    config::try_by_name("core:lod_list_remake_hold").is_some_and(|id| config::get(id) != 0.0)
}

/// chiacraft (rf1 D): a held tile, once the list passed it, goes after this long with no new hit...
const LIST_QUIET: Duration = Duration::from_millis(300);
/// ...or this long after its first hit, whichever comes first.
const LIST_CAP: Duration = Duration::from_secs(2);
/// A held tile goes this long after its first hit even if the list has not passed it (a region named
/// and never sent): its old mesh is not kept for good.
const LIST_LONG: Duration = Duration::from_secs(30);

/// chiacraft (rf1, 12-11): `core:lod_column_intake` (off until proven): the saved far columns made into
/// the store on a thread of their own (`intake`), the frame only taking its work in.
pub fn column_intake() -> bool {
    config::try_by_name("core:lod_column_intake").is_some_and(|id| config::get(id) != 0.0)
}

/// chiacraft (rf1, 12-11): `core:lod_merge_versions` (off until proven): merged cells go stale by their
/// store blocks' change versions (`merge::changed_after`), with no per-cell marks on the frame.
fn merge_versions() -> bool {
    config::try_by_name("core:lod_merge_versions").is_some_and(|id| config::get(id) != 0.0)
}

/// chiacraft (rf1, 12-11): `core:lod_desc_early` (off until proven): each biome's floor for the far
/// description made at set-up on a thread of its own, the first far dispatch waiting for it.
fn desc_early() -> bool {
    config::try_by_name("core:lod_desc_early").is_some_and(|id| config::get(id) != 0.0)
}

fn far_forest_floor_on() -> bool {
    config::try_by_name("core:far_forest_floor").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (import-hold, 12-08): `core:far_import_scatter` (off): our impostor scatter in an
/// imported world's level-0 tiles, as before when on.
fn far_import_scatter() -> bool {
    config::try_by_name("core:far_import_scatter").is_some_and(|id| config::get(id) != 0.0)
}

/// chiacraft (far-tree-cover, 12-09): `core:far_plant_samples`, the far plant records a coarse cell
/// may carry (1 = one at its middle, as before).
/// chiacraft (far-tree-cover, 12-09): `core:far_plant_tint` in twentieths, for the cache key and the
/// mesh form (`cover::Cover::plant_floor` reads the setting itself).
fn far_plant_tint() -> u8 {
    (config::try_by_name("core:far_plant_tint")
        .map_or(0.0, config::get)
        .clamp(0.0, 1.0)
        * 20.0)
        .round() as u8
        + 128 * !far_plant_wet_guard() as u8
        + 64 * !far_water_plants_on_bed() as u8
}

/// chiacraft (far-tree-cover, 12-09): `core:far_water_plants_on_bed`, a saved plant over a water bed
/// stands on the bed under the water, not on the water's top (on by default; Ronald 12-09: "Under the
/// water"). In the cache key with `far_plant_tint`.
fn far_water_plants_on_bed() -> bool {
    config::try_by_name("core:far_water_plants_on_bed").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (far-tree-cover, 12-09): `core:far_plant_wet_guard`, no far plant record at or under the
/// water beside it (on by default; off only for the probes that show where they were).
fn far_plant_wet_guard() -> bool {
    config::try_by_name("core:far_plant_wet_guard").is_none_or(|id| config::get(id) != 0.0)
}

fn far_plant_samples() -> usize {
    config::try_by_name("core:far_plant_samples")
        .map_or(1.0, config::get)
        .clamp(1.0, 4.0) as usize
}

/// chiacraft (import-hold, 12-08): `core:far_import_hold_ms`, the longest a tile waits for its
/// imported index region (`Lod::request`); 0 = none, as before.
fn import_hold_ms() -> u64 {
    config::try_by_name("core:far_import_hold_ms")
        .map_or(8000.0, config::get)
        .max(0.0) as u64
}

/// chiacraft (mod-rev, 12-10): `core:lod_mods_content` (on): the far terrain's signature takes each
/// mod's revision from its content (`modloader::content_revision_of`). 0: its file's size and time,
/// as before.
fn mods_content() -> bool {
    config::try_by_name("core:lod_mods_content").is_none_or(|id| config::get(id) > 0.5)
}

/// chiacraft (pack-reload, 12-10): `core:lod_pack_reload` (on): the far terrain made again when the
/// textures are (`Lod::update`). 0: made once a world, as before.
fn pack_reload() -> bool {
    config::try_by_name("core:lod_pack_reload").is_none_or(|id| config::get(id) > 0.5)
}

/// chiacraft (pack-early, 12-09): `core:lod_cache_early`, on; 0: a tile made before its imported
/// columns came is stored and looked up like any other, as before.
fn cache_early() -> bool {
    config::try_by_name("core:lod_cache_early").is_none_or(|id| config::get(id) > 0.5)
}

/// chiacraft (import-hold, 12-09): `core:far_import_hold_holes` (off since pair O): a far tile with
/// nothing drawn where it goes is held for its imported region too; off, it is made at once from the formula.
fn import_hold_holes() -> bool {
    config::try_by_name("core:far_import_hold_holes").is_some_and(|id| config::get(id) != 0.0)
}

/// chiacraft (import-hold): the server's saved index region, in blocks (`lod_tops::REGION_BLOCKS`).
const IMPORT_REGION_BLOCKS: i32 = crate::server::lod_tops::REGION_BLOCKS;

/// chiacraft (import-hold, 12-08): what `Lod::request` held for imported regions since the server
/// began a whole list (`Lod::set_regions`), logged when the last region is in.
/// chiacraft (column settle, 12-11): `core:lod_column_settle_ms` (0 = off, the default) and
/// `core:lod_column_settle_cap_ms` (4000): a made tile marked stale only by newly saved columns is asked
/// again once no column under it changed for the settle time, or at the cap from its first mark. Its old
/// copy stays meanwhile. tfallTP1sA/sB: an L6 (2048 b) was made 7-11 times in 6-9 s as columns landed
/// under it, each copy waiting for its groves hidden (with swap off its L7 parent took 259 tiles 8.4 s).
fn column_settle() -> Option<(Duration, Duration)> {
    let ms = config::try_by_name("core:lod_column_settle_ms").map_or(0.0, config::get).max(0.0) as u64;
    (ms > 0).then(|| {
        let cap = config::try_by_name("core:lod_column_settle_cap_ms").map_or(4000.0, config::get).max(0.0) as u64;
        (Duration::from_millis(ms), Duration::from_millis(cap.max(ms)))
    })
}

/// chiacraft (column settle): a tile's column marks since it was last asked.
struct ColumnMark {
    first: Instant,
    last: Instant,
    marks: u32,
    waited: bool,
}

#[derive(Default)]
struct ImportHoldProbe {
    since: Option<Instant>,
    regions: usize,
    held: u64,
    released: u64,
    timed_out: u64,
    longest_ms: u64,
    /// chiacraft (rf1 hole fix): tiles over a pending region made at once because nothing was drawn
    /// where they go (formula stand-ins, `standins`).
    holes_made: u64,
}

/// chiacraft (rf1 hole fix, 12-11): a far tile made from the formula over an imported region still on its
/// way (`Lod::standins`): when it was asked, first shown, its regions all landed (its swap asked).
#[derive(Clone, Copy)]
struct StandIn {
    asked: Instant,
    shown: Option<Instant>,
    landed: Option<Instant>,
    /// Asked again after its regions landed: the next upload is its real land.
    swap_asked: bool,
}

/// chiacraft (forest-floor): the CPU-made levels whose tops take the floor's colour.
const FAR_FLOOR_LEVELS: u32 = 4;

/// chiacraft (far-tree-cover, 12-07): the longest a far tile waits for its groves before it shows
/// without them (`Lod::showable`), logged when hit. Till then the tile in its place stays drawn with
/// its own groves, a level off for a moment, and the new one swaps in with its groves in one frame
/// (Manager, Ronald's bar: an area never shows treeless and pops back). Only a guard: groves come in
/// milliseconds (ftc13), a wait over `GROVE_SLOW` is logged.
const GROVE_WAIT: Duration = Duration::from_millis(10_000);
const GROVE_SLOW: Duration = Duration::from_millis(1500);

/// chiacraft (far-tree-cover, 12-07): GPU-made far tiles' groves, made on the CPU by the finer
/// tiles' rule (`Forest::far_records`) on a thread of their own, after the tile's ground was sent:
/// jobs in, (tile, groves) out, written into the tile's trees region when they come
/// (`FarLod::set_trees`). Threads of their own, so they never take a worker from the tiles' ground:
/// a quarter of the cores, 1 to 4 (ftc14: on one thread a tile's groves came 5-22 s late, a mod's
/// per-site thinning hook costs milliseconds a grove).
type GroveJob = (Arc<TileTerrain>, TileKey, Alive, Option<Arc<ImportSites>>, u64);
/// chiacraft (far-tree-cover, 12-07): the groves' jobs, taken nearest the camera first and those in
/// view before those behind it (`grove_rank`), not in the order sent (ftc21far1: after a teleport the
/// threads made the last place's tiles, still wanted for `ALIVE_GRACE`, while the new view's waited).
#[derive(Default)]
struct GroveQueue {
    jobs: parking_lot::Mutex<Vec<GroveJob>>,
    more: parking_lot::Condvar,
}
type Groves = (GroveQueue, Receiver<(TileKey, u64, Vec<[u32; 4]>)>);

/// Where the camera is and looks, for `grove_rank`: x, z, forward x, z (flat), half the horizontal FOV.
static GROVE_VIEW: parking_lot::Mutex<(f64, f64, f64, f64, f64)> = parking_lot::Mutex::new((0.0, 0.0, 0.0, -1.0, std::f64::consts::PI));

fn grove_view(camera: &super::world_render::Camera) {
    let f = camera.forward();
    let flat = glam::DVec2::new(f.x as f64, f.z as f64).normalize_or(glam::DVec2::new(0.0, -1.0));
    let half_v = (camera.fov as f64).to_radians() / 2.0;
    let half_h = (half_v.tan() * 16.0 / 9.0).atan();
    *GROVE_VIEW.lock() = (camera.pos.x, camera.pos.z, flat.x, flat.y, half_h);
}

/// A tile's place in the groves' queue (lower first): its nearest distance, four times that and more
/// when it is wholly outside the horizontal view (its own width as margin).
fn grove_rank(key: TileKey, view: (f64, f64, f64, f64, f64)) -> f64 {
    let p = glam::DVec2::new(view.0, view.1);
    let (near, _) = key.distance(p);
    let size = key.size() as f64;
    let to = key.origin().as_dvec2() + glam::DVec2::splat(size / 2.0) - p;
    let d = to.length();
    if d <= size {
        return near;
    }
    let margin = (size * 0.71 / d).atan();
    let angle = (to / d)
        .dot(glam::DVec2::new(view.2, view.3))
        .clamp(-1.0, 1.0)
        .acos();
    if angle <= view.4 + margin { near } else { near * 4.0 + 4096.0 }
}

fn far_groves() -> &'static Groves {
    static GROVES: std::sync::OnceLock<Groves> = std::sync::OnceLock::new();
    GROVES.get_or_init(|| {
        let (out, results) = crossbeam_channel::unbounded();
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get() / 4).clamp(1, 4);
        for i in 0..threads {
            let out = out.clone();
            let _ = std::thread::Builder::new().name(format!("far groves {i}")).spawn(move || {
                let queue = &far_groves().0;
                loop {
                    let ((terrain, key, alive, sites, seq), behind) = {
                        let mut jobs = queue.jobs.lock();
                        while jobs.is_empty() {
                            queue.more.wait(&mut jobs);
                        }
                        let view = *GROVE_VIEW.lock();
                        let best = (0..jobs.len())
                            .min_by(|&a, &b| grove_rank(jobs[a].1, view).total_cmp(&grove_rank(jobs[b].1, view)))
                            .unwrap_or(0);
                        (jobs.swap_remove(best), jobs.len())
                    };
                    let cut = !alive.read().contains(&key);
                    let queued = grove_job_taken(key, seq, cut);
                    if cut {
                        continue;
                    }
                    let t = Instant::now();
                    let waited = t.duration_since(queued);
                    if waited >= GROVE_SLOW {
                        log::info!("far trees: tile {key:?} groves waited {} ms in the queue ({behind} behind it)", waited.as_millis());
                    }
                    let make = || terrain.forest.far_records(content(), key, sites.as_deref());
                    let trees = match &terrain.far_inputs {
                        Some(cache) if !imported(terrain.dim) && sites.is_none() => cache.groves(key, false, make),
                        Some(cache) if imported(terrain.dim) && far_trees_past_import()
                            && sites.as_ref().is_some_and(|s| s.procedural(key, terrain.forest.crown_reach())) =>
                        {
                            cache.groves(key, true, make)
                        }
                        _ => make(),
                    };
                    let took = t.elapsed();
                    if took >= Duration::from_millis(250) {
                        let g = forest::last_grove_cost();
                        log::info!(
                            "far trees: tile {key:?} groves made in {} ms ({} groves; {} patches, {} columns {} ms, {} grounds {} ms, thinning {} ms)",
                            took.as_millis(),
                            trees.len(),
                            g.patches,
                            g.columns,
                            g.column_us / 1000,
                            g.grounds,
                            g.ground_us / 1000,
                            g.thin_us / 1000
                        );
                    }
                    far_trees_timed(trees.len(), took);
                    grove_entry_done(&mut grove_jobs().lock(), key, seq);
                    if out.send((key, seq, trees)).is_err() {
                        return;
                    }
                }
            });
        }
        log::info!("far trees: {threads} grove threads");
        (GroveQueue::default(), results)
    })
}

/// chiacraft (far-tree-cover, 12-07): far tiles' grove jobs by tile, queued (`false`) or taken by a
/// thread (`true`), since when; a job dropped for a tile cut meanwhile leaves none (ftc21far1: tiles
/// whose groves took 32 ms on average still waited past the cap; the cap line says where its job is).
/// chiacraft (grove seq, 12-11): with the job's number (`GROVE_SEQ`), so a thread finishing or dropping an older job
/// for a tile made again never takes the newer job's entry (CS0/CS1: L6 (3,1), made again 6 times, logged "no grove job"
/// at each).
type GroveJobs = FxHashMap<TileKey, (Instant, bool, u64)>;

fn grove_jobs() -> &'static parking_lot::Mutex<GroveJobs> {
    static JOBS: std::sync::OnceLock<parking_lot::Mutex<GroveJobs>> = std::sync::OnceLock::new();
    JOBS.get_or_init(Default::default)
}

/// chiacraft (grove seq): each GPU-made tile's grove job a number, its ground's too (`BuiltTile::Far`), rising.
static GROVE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Job `seq` for tile `key` queued: it takes the tile's entry (one job a tile, as in the queue).
fn grove_entry_queued(jobs: &mut GroveJobs, key: TileKey, seq: u64, now: Instant) {
    if jobs.len() >= 8192 {
        jobs.clear();
    }
    jobs.insert(key, (now, false, seq));
}

/// Job `seq` taken by a thread (`cut`: dropped, its tile no longer wanted): when it was queued, if the entry is still
/// its own; a newer job's entry is left as it is.
fn grove_entry_taken(jobs: &mut GroveJobs, key: TileKey, seq: u64, cut: bool) -> Option<Instant> {
    let j = jobs.get_mut(&key).filter(|j| j.2 == seq)?;
    let queued = j.0;
    if cut {
        jobs.remove(&key);
    } else {
        j.1 = true;
    }
    Some(queued)
}

/// Job `seq` done: its entry goes, a newer job's stays.
fn grove_entry_done(jobs: &mut GroveJobs, key: TileKey, seq: u64) {
    if jobs.get(&key).is_some_and(|j| j.2 == seq) {
        jobs.remove(&key);
    }
}

fn send_groves(terrain: Arc<TileTerrain>, key: TileKey, seq: u64, alive: Alive, sites: Option<Arc<ImportSites>>) {
    grove_entry_queued(&mut grove_jobs().lock(), key, seq, Instant::now());
    let queue = &far_groves().0;
    let mut jobs = queue.jobs.lock();
    // One per tile: a newer one (its ground made again) takes the older's place.
    jobs.retain(|j| j.1 != key);
    jobs.push((terrain, key, alive, sites, seq));
    drop(jobs);
    queue.more.notify_one();
}

/// A thread takes tile `key`'s job `seq` (`cut`: dropped, its tile no longer wanted): when it was queued.
fn grove_job_taken(key: TileKey, seq: u64, cut: bool) -> Instant {
    grove_entry_taken(&mut grove_jobs().lock(), key, seq, cut).unwrap_or_else(Instant::now)
}

/// chiacraft (far-tree-cover, 12-07): what the far tiles' CPU-made groves cost (`Forest::far_records`),
/// logged every 256 tiles: tiles, groves a tile, ms a tile (mean, worst).
fn far_trees_timed(groves: usize, took: Duration) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static N: AtomicU64 = AtomicU64::new(0);
    static GROVES: AtomicU64 = AtomicU64::new(0);
    static US: AtomicU64 = AtomicU64::new(0);
    static WORST: AtomicU64 = AtomicU64::new(0);
    let us = took.as_micros() as u64;
    GROVES.fetch_add(groves as u64, Relaxed);
    US.fetch_add(us, Relaxed);
    WORST.fetch_max(us, Relaxed);
    let n = N.fetch_add(1, Relaxed) + 1;
    if n.is_multiple_of(64) {
        log::info!(
            "far trees: {n} tiles, {:.0} groves a tile, {:.2} ms a tile (worst {:.2})",
            GROVES.load(Relaxed) as f64 / n as f64,
            US.load(Relaxed) as f64 / n as f64 / 1e3,
            WORST.load(Relaxed) as f64 / 1e3
        );
    }
}

/// chiacraft (far-tree-cover, 12-07): `core:far_grove_wait`, a far tile shown only once its groves
/// are in where another stands in (`Lod::showable`).
fn grove_wait_on() -> bool {
    config::try_by_name("core:far_grove_wait").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (far-tree-cover #9, 12-07): `core:far_tree_layer`, the coarsest far tiles' trees drawn
/// as groves (`terrain.wgsl` `far_trees`), not only their canopy's colour. Needs the cover on.
fn far_tree_layer_on() -> bool {
    far_tree_cover_on() && config::try_by_name("core:far_tree_layer").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft: `core:lod_merge`, on unless set off (the old one-column-per-cell draw kept for A/B).
fn merge_on() -> bool {
    config::try_by_name("core:lod_merge").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (lod-ab 11-29): `core:lod_near_first`, far tiles asked nearest first and split before
/// their parent is made (on by default; off is upstream's order, for A/B runs).
fn near_first() -> bool {
    config::try_by_name("core:lod_near_first").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft (lod-ab 11-29): `core:lod_hide_cover`, the cube disc drawn by tiles until the cubes
/// cover it (on by default; off is upstream's fixed `hide`).
fn hide_cover() -> bool {
    config::try_by_name("core:lod_hide_cover").is_none_or(|id| config::get(id) != 0.0)
}

/// chiacraft: `core:lod_memory`, the bytes of saved far columns held before the rest is paged
/// to disk; None (0) holds them all.
fn saved_memory() -> Option<usize> {
    let mb = config::try_by_name("core:lod_memory").map_or(0.0, config::get);
    (mb > 0.0).then(|| mb as usize * (1 << 20))
}

/// Whether the box touches the inside of all four planes (`world_render::projection_planes`).
fn in_planes(min: glam::Vec3, max: glam::Vec3, planes: &[glam::Vec4; 4]) -> bool {
    let center = (min + max) * 0.5;
    let half = (max - min) * 0.5;
    planes
        .iter()
        .all(|plane| plane.dot(center.extend(1.0)) + plane.truncate().abs().dot(half) >= 0.0)
}

/// chiacraft (pick thread, 12-11): what the request order (`order_tiles`) reads of the view, on either thread.
struct OrderCtx {
    p: DVec2,
    pos: DVec3,
    stretch: (DVec2, DVec2),
    seen: FxHashSet<TileKey>,
    planes: [glam::Vec4; 4],
    all: bool,
    heights: (f64, f64),
    near_first: bool,
    max_level: u32,
    lean: bool,
}

impl OrderCtx {
    fn new(view: LodView, heights: (f64, f64), max_level: u32, lean: bool) -> Self {
        let p = DVec2::new(view.pos.x, view.pos.z);
        // chiacraft (N1): nearest the stretch to where the camera will be (`ahead`).
        let (_, lead) = ahead::points();
        OrderCtx {
            p,
            pos: view.pos,
            stretch: (p, lead),
            // chiacraft (N4): tiles over what the screen shows first, among the rest (`feedback`).
            seen: feedback::tiles(max_level),
            planes: super::world_render::projection_planes(view.projection),
            all: all_around(),
            heights,
            near_first: near_first(),
            max_level,
            lean,
        }
    }
}

/// The order tiles are asked in (`Lod::wanted`): from `order` (the tree's tiles), with `missed` the tiles the
/// disk cache missed, `ask` whether `request` may ask a tile (not made, or made again), `cached` whether the disk
/// cache holds its heights. (pick thread, 12-11: a free function, so the pick thread orders alike.)
fn order_tiles(
    mut order: Vec<TileKey>,
    needed: &FxHashSet<TileKey>,
    missed: impl Fn(&TileKey) -> bool,
    ctx: &OrderCtx,
    ask: impl Fn(&TileKey) -> bool,
    cached: impl Fn(&TileKey) -> bool,
) -> Vec<TileKey> {
    let mut fallback = FxHashSet::default();
    for mut key in needed.iter().copied().filter(|k| missed(k)) {
        loop {
            if !fallback.insert(key) || key.level == ctx.max_level {
                break;
            }
            key = key.parent();
        }
    }
    let (p, stretch, near_first, heights) = (ctx.p, ctx.stretch, ctx.near_first, ctx.heights);
    // chiacraft (view-all, 12-06): with detail all around (`core:lod_all_around`), the frustum orders the
    // asking: tiles in view (by the conservative height envelope) before those behind or beside.
    let behind = |key: &TileKey| -> u64 {
        if !ctx.all {
            return 0;
        }
        let o = key.origin();
        let size = key.size() as f64;
        let min = (DVec3::new(o.x as f64, heights.0, o.y as f64) - ctx.pos).as_vec3();
        let max = (DVec3::new(o.x as f64 + size, heights.1, o.y as f64 + size) - ctx.pos).as_vec3();
        u64::from(!in_planes(min, max, &ctx.planes))
    };
    // chiacraft (pick cost, P3, `core:lod_pick_lean`): only the tiles `request` may ask (not made, or made
    // again) are put in order, first; the made ones follow as they come (none of the readers of `wanted` but
    // `request` reads its order, and `request` skips them).
    let mut made_rest = Vec::new();
    if ctx.lean {
        let (asked, made): (Vec<TileKey>, Vec<TileKey>) = order.into_iter().partition(|k| ask(k));
        order = asked;
        made_rest = made;
    }
    let seen = &ctx.seen;
    order.sort_by_cached_key(|key| {
        let unseen = (!seen.is_empty() && !seen.contains(key)) as u64;
        let behind = behind(key);
        let distance = if near_first { ahead_distance(*key, stretch) } else { key.distance(p).0 }.to_bits();
        let cached_leaf =
            cached(key) && needed.contains(key) && (key.level == 0 || !key.children().iter().any(|k| needed.contains(k)));
        let coarse = ctx.max_level - key.level;
        // chiacraft (lod-ab pop-in, 11-29): the rest nearest first, coarse first only where tiles
        // are as near (the ones the camera stands in: the root covers before its children). Coarse
        // first over the whole view kept the finest tiles beside the player waiting behind every
        // coarse tile out to the horizon: after a fast flight's stop, giant steps and a sky hole
        // next to the player for seconds (pqdevA). Distant Horizons and Voxy queue by distance.
        if fallback.contains(key) {
            (0, 0, coarse as u64, distance)
        } else if cached_leaf {
            (1, 0, key.level as u64, distance)
        } else if near_first {
            (2 + behind, unseen, distance, coarse as u64)
        } else {
            (2 + behind, unseen, coarse as u64, distance)
        }
    });
    order.extend(made_rest);
    order
}

/// chiacraft (pick thread, 12-11): a tile's quads for the cap (`Lod::pick_quads`): made, its real count
/// (`core:lod_pick_real_cost`); a far GPU tile, its fixed size; else what it had when last made, else its
/// level's mean, else a guess. The same on the frame thread and the pick thread.
#[derive(Clone, Copy)]
struct QuadsRule {
    mean: [usize; MAX_LEVEL as usize + 1],
    real: bool,
    far_gpu: bool,
    far_quads: usize,
}

impl QuadsRule {
    fn quads(&self, k: &TileKey, ready: impl FnOnce() -> Option<usize>, made: impl FnOnce() -> Option<u32>) -> usize {
        if self.real {
            if let Some(q) = ready() {
                return q;
            }
            if self.far_gpu && k.level >= FAR_LEVEL {
                return self.far_quads;
            }
        }
        let mean = self.mean[k.level as usize];
        made().map_or_else(|| if mean > 0 { mean } else { guess_quads(k.level) }, |q| q as usize)
    }
}

fn split_ancestors(keys: impl Iterator<Item = TileKey>, max_level: u32) -> FxHashSet<TileKey> {
    let mut above = FxHashSet::default();
    for mut key in keys {
        while key.level < max_level {
            key = key.parent();
            if !above.insert(key) {
                break;
            }
        }
    }
    above
}

/// chiacraft (pick thread, 12-11): what `select_by_distance` reads besides the tiles' heights and quads, so the
/// same choice runs on the frame thread (`Lod`'s maps) or the pick thread (its mirror).
struct SelectCtx<'a> {
    max_level: u32,
    memory_min_level: u32,
    still: bool,
    split_now: &'a FxHashSet<TileKey>,
    shown_above: &'a FxHashSet<TileKey>,
    /// The let-go splits the charge reads (`Lod::damped_drop_gone` under `core:drop_damp`).
    drop_gone: &'a FxHashSet<TileKey>,
    drop: bool,
    cap: usize,
    /// chiacraft (cap edge, 12-12): the last pick's tree; a split with a child in it was made (`CAP_BAND`).
    last: &'a FxHashSet<TileKey>,
}

/// chiacraft (pick thread, 12-11): `Lod::select_by_distance`'s choice, from `span_of` (a tile's made or cached
/// height range) and `quads_of` (its quads for the cap), on either thread.
fn select_dist(
    view: LodView,
    heights: (f64, f64),
    rule: (f64, f64, f64),
    ctx: &SelectCtx,
    span_of: impl Fn(TileKey) -> Option<(f64, f64)>,
    quads_of: impl Fn(&TileKey) -> usize + Copy,
) -> FxHashSet<TileKey> {
    let top = CELLS << ctx.max_level;
    let p = DVec2::new(view.pos.x, view.pos.z);
    let reach = view.reach as f64;
    let (lo, hi) = (((p - reach) / top as f64).floor().as_ivec2(), ((p + reach) / top as f64).floor().as_ivec2());
    let in_range = |key: TileKey| {
        let (near, far) = key.distance(p);
        near <= reach && far >= view.hide as f64
    };
    // chiacraft (split order, 12-10, `core:lod_split_near_edge`): `edge` the flat distance to the
    // tile's near edge instead of its centre, for the order splits take the cap in (`wants_split`'s
    // level keeps the centre).
    // chiacraft (pick cost, P5): the tile's height range looked up once for both distances (`distances`).
    let span = |key: TileKey| -> (f64, f64) { span_of(key).unwrap_or(heights) };
    // Flat distance (to the centre, or with `edge` to the near edge) and the height range: the 3D distance.
    let distance_to = |key: TileKey, edge: bool, (low, high): (f64, f64)| {
        let size = key.size() as f64;
        let flat = if edge { key.distance(p).0 } else { (key.origin().as_dvec2() + size * 0.5).distance(p) };
        let dy = (low - view.pos.y).max(view.pos.y - high).max(0.0);
        (flat * flat + dy * dy).sqrt()
    };
    let near_edge = split_near_edge();
    let split_now = ctx.split_now;
    let drop = ctx.drop;
    let shown_above = ctx.shown_above;
    let total_cap = ctx.cap;
    // Nearest first (a min-heap on distance), so a cap reached refuses the farthest splits.
    let mut queue = BinaryHeap::new();
    let mut tree = FxHashSet::default();
    let wants_split = |key: TileKey, d: f64| {
        if key.level == 0 || key.level <= ctx.memory_min_level {
            return false;
        }
        // The block ring (`core:lod_block_ring`, `view * 16 + 88` at most presets) stays a floor: level 0
        // in it, as the screen-area rule gave it, where DH's first band ends sooner (Ultra's 600 > HIGH's 563).
        let in_ring = (key.distance(p).0 as i32) < view.ring;
        let wanted = if in_ring { 0 } else { dist_level(d, rule) };
        // A stationary camera should see the same bamboo and fine crowns on a
        // reopen and a return flight. Use the geometric midpoint of the first
        // hysteresis band instead of inheriting the approach's level. Keep the
        // outer bands and the moving camera stable under the existing cap.
        if ctx.still && key.level == 1 && wanted == 1 {
            let (unit, base, _) = rule;
            return d < unit * base * base.sqrt();
        }
        key.level > wanted || (key.level == wanted && split_now.contains(&key))
    };
    let push = |key: TileKey, tree: &mut FxHashSet<TileKey>, queue: &mut BinaryHeap<_>| {
        tree.insert(key);
        let y = span(key);
        let d = distance_to(key, false, y);
        if wants_split(key, d) {
            // Nearest first by the near edge (with the key): a large tile reaching to just ahead
            // takes the cap before smaller ones whose centres are nearer (tlTIPfc's return leg:
            // two L7 tiles with centres 3000-3500 b away and near edges a few hundred b ahead were
            // held under the cap, flat slabs over the middle distance).
            let order = if near_edge { distance_to(key, true, y) } else { d };
            // A shown split as if `SHOWN_DISCOUNT` times nearer (hysteresis cap); off, as it is.
            let order = if drop && shown_above.contains(&key) { order / SHOWN_DISCOUNT } else { order };
            queue.push((std::cmp::Reverse(order.to_bits()), key));
        }
    };
    for z in lo.y..=hi.y {
        for x in lo.x..=hi.x {
            let key = TileKey { level: ctx.max_level, x, z };
            if in_range(key) {
                push(key, &mut tree, &mut queue);
            }
        }
    }
    let mut quads: usize = tree.iter().map(quads_of).sum();
    let mut held = 0;
    // chiacraft (ancestor drop, `core:lod_drop_covered`): a split is charged its children, less the parent
    // only where the last pick let the parent go (`drop_gone`: below the kept levels, not a stand-in, all
    // four children shown for `DROP_HOLD`): till then it covers and stays resident. Off: children less
    // parent, the leaves alone.
    let (mut shown_held, mut new_held) = (0u64, 0u64);
    // A shown split refused: no new split behind it takes room (the edge never swaps a shown split for a new one).
    let mut shown_refused = false;
    // chiacraft (cap edge, 12-12): without the drop key, once a split is refused no farther split takes room (the
    // far edge coarsens as one band from the outside in), and a split the last pick did not make fits only under
    // `CAP_BAND` of the cap. Before, a refused split let smaller farther ones in after it, and which one was refused
    // changed pick to pick as tile sizes moved (`CAP_BAND`).
    let new_cap = (total_cap as f64 * CAP_BAND) as usize;
    while let Some((_, key)) = queue.pop() {
        let children = key.children().map(|child| in_range(child).then_some(child));
        let sum = children.iter().flatten().map(quads_of).sum::<usize>();
        let goes = !drop || ctx.drop_gone.contains(&key);
        let added = if goes { sum.saturating_sub(quads_of(&key)) } else { sum };
        let shown = drop && shown_above.contains(&key);
        let next = quads.saturating_add(added);
        if !drop && (next > total_cap || next > new_cap && !children.iter().flatten().any(|c| ctx.last.contains(c))) {
            // No later candidate can be admitted on this path. Count the rest
            // without popping the heap and estimating every child's mesh.
            let remaining = queue.len() + 1;
            held += remaining;
            new_held += remaining as u64;
            break;
        }
        if drop && (next > total_cap || shown_refused && !shown) {
            // A new split held changes nothing on screen; a shown one held merges (the farthest first).
            if shown {
                shown_held += 1;
                shown_refused = true;
            } else {
                new_held += 1;
            }
            held += 1;
            continue;
        }
        quads = next;
        for child in children.into_iter().flatten() {
            push(child, &mut tree, &mut queue);
        }
    }
    SHOWN_HELD.fetch_add(shown_held, std::sync::atomic::Ordering::Relaxed);
    SHOWN_HELD_SECOND.fetch_add(shown_held, std::sync::atomic::Ordering::Relaxed);
    NEW_HELD_SECOND.fetch_add(new_held, std::sync::atomic::Ordering::Relaxed);
    if flap_log() {
        let _log = crate::diag::part("lod log lines");
        log::info!(
            "lod by distance: tree {}, ~{:.2}M quads (cap {:.2}M, {held} splits held, {shown_held} of them shown), unit {} base {}",
            tree.len(),
            quads as f64 / 1e6,
            total_cap as f64 / 1e6,
            rule.0,
            rule.1
        );
    }
    flight::path_share(0.0, 0.0);
    tree
}

#[derive(Clone, Copy, PartialEq)]
struct LodView {
    pos: DVec3,
    projection: Mat4,
    tiles_per_screen: f64,
    hide: i32,
    reach: i32,
    /// chiacraft (lod-block-ring, 12-03): tiles nearer than this (blocks across) split to level 0
    /// whatever the budget (`core:lod_block_ring`); 0 none.
    ring: i32,
}

// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
/// Inputs that invalidate a settled distance plan. Per-tile arrival costs deliberately stay out:
/// pressure recovery changes the share or floor and can invalidate the plan even at the floor.
#[derive(Clone, Copy, PartialEq)]
struct PickSettings {
    reach: i32,
    hide: i32,
    ring: i32,
    scale: f64,
    rule: (f64, f64, f64),
    share: f64,
    budget: usize,
    selection_budget: usize,
    far_gpu: bool,
    floor: u32,
    drop: bool,
    real_cost: bool,
    near_edge: bool,
}

impl LodView {
    /// chiacraft (pick cost, P2, `core:lod_pick_step`): `similar`, with the camera's step for a new pick in blocks.
    fn similar_step(self, other: Self, step: f64) -> bool {
        self.hide == other.hide
            && self.ring == other.ring
            && self.reach == other.reach
            && self.pos.distance_squared(other.pos) < step * step
            && (self.tiles_per_screen - other.tiles_per_screen).abs() <= self.tiles_per_screen * 0.02
            && self.projection.abs_diff_eq(other.projection, 0.02)
    }

    fn similar(self, other: Self) -> bool {
        self.hide == other.hide
            && self.ring == other.ring
            && self.reach == other.reach
            && self.pos.distance_squared(other.pos) < 2.0 * 2.0
            && (self.tiles_per_screen - other.tiles_per_screen).abs() <= self.tiles_per_screen * 0.02
            && self.projection.abs_diff_eq(other.projection, 0.02)
    }

    /// chiacraft (lodturn): `similar` but for the direction: the same spot, lens (its focal lengths), reach and
    /// rules, as all around the camera picks the same tiles whichever way it looks.
    fn same_place(self, other: Self) -> bool {
        let lens = |m: Mat4| (m.row(0).truncate().length(), m.row(1).truncate().length());
        let (a, b) = (lens(self.projection), lens(other.projection));
        self.hide == other.hide
            && self.ring == other.ring
            && self.reach == other.reach
            && self.pos.distance_squared(other.pos) < 2.0 * 2.0
            && (self.tiles_per_screen - other.tiles_per_screen).abs() <= self.tiles_per_screen * 0.02
            && (a.0 - b.0).abs() <= a.0 * 0.02
            && (a.1 - b.1).abs() <= a.1 * 0.02
    }

    fn area(self, min: glam::Vec3, max: glam::Vec3, planes: &[glam::Vec4; 4]) -> f64 {
        if !in_planes(min, max, planes) {
            return 0.0;
        }
        self.span_area(min, max)
    }

    /// chiacraft (view-all, 12-06): the screen area the box would cover with the camera turned to face
    /// it (its middle at the screen's middle), same lens: the same split rule in every direction
    /// (`core:lod_all_around`). Points ahead have clip w = forward · p, as in `projection`'s last row.
    fn area_faced(self, min: glam::Vec3, max: glam::Vec3) -> f64 {
        let m = self.projection;
        let (fx, fy) = (m.row(0).truncate().length(), m.row(1).truncate().length());
        let center = (min + max) * 0.5;
        let forward = if center.length_squared() > 1e-6 { center.normalize() } else { m.row(3).truncate().normalize_or(glam::Vec3::NEG_Z) };
        let right = forward.cross(glam::Vec3::Y);
        let right = if right.length_squared() > 1e-6 { right.normalize() } else { glam::Vec3::X };
        let up = right.cross(forward);
        let faced = Mat4::from_cols((right * fx).extend(0.0), (up * fy).extend(0.0), glam::Vec4::W, forward.extend(0.0)).transpose();
        LodView { projection: faced, ..self }.span_area(min, max)
    }

    /// The screen share of the box's projection under `projection`, clipped to the screen (no frustum test).
    fn span_area(self, min: glam::Vec3, max: glam::Vec3) -> f64 {
        const NEAR: f32 = 0.05;
        let corners: [_; 8] = std::array::from_fn(|corner| {
            let at = glam::Vec3::new([min.x, max.x][corner & 1], [min.y, max.y][(corner >> 1) & 1], [min.z, max.z][corner >> 2]);
            self.projection * at.extend(1.0)
        });
        let (mut low, mut high) = (glam::Vec2::splat(1.0), glam::Vec2::splat(-1.0));
        let mut include = |point: glam::Vec2| {
            low = low.min(point);
            high = high.max(point);
        };
        for clip in corners.iter().filter(|clip| clip.w >= NEAR) {
            include(glam::Vec2::new(clip.x, clip.y) / clip.w);
        }
        // A box spanning the near plane can still cover only a sliver of the screen.
        for (i, behind) in corners.iter().enumerate().filter(|(_, clip)| clip.w < NEAR) {
            for axis in [1, 2, 4] {
                let ahead = corners[i ^ axis];
                if ahead.w >= NEAR {
                    let at = behind.lerp(ahead, (NEAR - behind.w) / (ahead.w - behind.w));
                    include(glam::Vec2::new(at.x, at.y) / NEAR);
                }
            }
        }
        let span = (high.min(glam::Vec2::ONE) - low.max(-glam::Vec2::ONE)).max(glam::Vec2::ZERO);
        span.x as f64 * span.y as f64 * self.tiles_per_screen * 0.25
    }
}
// tile-key: end skip

/// The client's distant terrain: which tiles to show, asking for missing ones, taking made ones.
/// chiacraft (lod-ab fb1, 12-03): the dimensions (bit per id, under 64) whose world is an imported
/// one: the server sent a far grid for them (`ToClient::LodFar`, sent only where the save has a
/// `far.bin`). Their land is the import's, not our formula's, so the far forest (`forest.rs`
/// `instances`) places none of our scatter trees there (on lod_hv7imp groves of our savanna trees
/// stood on the import's land 740-1040 blocks out). The server already leaves our scatter out of an
/// import's saved columns (`lod_tops`, `imported`).
static IMPORTED_DIMS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// chiacraft (cube-ground, 12-08): dimensions whose `ToClient::LodFar` (imported or not) came since
/// the client last reset their terrain (`Client::reset_terrain`): till then the terrain thread
/// makes no guesses (`core:import_wait_ms`), as it can't tell an imported world from ours yet.
static IMPORT_KNOWN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether dimension `dim`'s `ToClient::LodFar` came since its terrain was reset (`IMPORT_KNOWN`).
pub(crate) fn import_known(dim: u32) -> bool {
    dim >= 64 || IMPORT_KNOWN.load(std::sync::atomic::Ordering::Relaxed) >> dim & 1 != 0
}

/// Dimension `dim`'s terrain was reset (a join, a change of dimension): its `LodFar` comes again.
pub(crate) fn forget_import(dim: u32) {
    if dim < 64 {
        IMPORT_KNOWN.fetch_and(!(1u64 << dim), std::sync::atomic::Ordering::Relaxed);
    }
    let mut g = IMPORT_REGIONS.lock().unwrap_or_else(|e| e.into_inner());
    if g.as_ref().is_some_and(|(d, _)| *d == dim) {
        *g = None;
    }
}

/// chiacraft (import-edge-guess, 12-10): every saved index region the server listed for an
/// imported dimension (`ToClient::LodRegions`' `pending`, kept: `import_pending` forgets a region
/// once its columns are in), by dimension. A cube column outside all of them is past the import's
/// edge, where our formula is the world (`import_edge_regions`).
static IMPORT_REGIONS: std::sync::Mutex<Option<(u32, std::sync::Arc<FxHashSet<IVec2>>)>> = std::sync::Mutex::new(None);

/// chiacraft (import-edge-guess, 12-10): `core:import_edge_guess` (on; 0 = as before). In an
/// imported dimension with `core:import_guesses` 0, the client still makes the cubes of columns
/// outside every saved index region the server listed (past the import's edge: the formula is
/// right there, and the server sends none beyond its simulation distance); None while that list
/// has not come (nothing made, as before) or with the key off.
pub(crate) fn import_edge_regions(dim: u32) -> Option<std::sync::Arc<FxHashSet<IVec2>>> {
    if crate::config::try_by_name("core:import_edge_guess").is_some_and(|id| crate::config::get(id) == 0.0) {
        return None;
    }
    import_regions(dim)
}

/// chiacraft (import-edge-guess): whether cube column `col` (in cubes) lies outside `regions`.
pub(crate) fn outside_import(regions: &FxHashSet<IVec2>, col: IVec2) -> bool {
    !regions.contains(&(col * 16).div_euclid(IVec2::splat(IMPORT_REGION_BLOCKS)))
}

/// chiacraft (far-trees-past-import, 12-10): `core:far_trees_past_import` (on; 0 = as before). In an
/// imported world the far tiles drew none of our trees (`forest::Forest::instances`, `Shapes::new`):
/// right inside the import, whose saved columns carry its own, but past its edge, where the cubes are
/// our formula's and grow our trees, the far land stood bare: at view 8 the cubes' trees in their
/// fade band dithered against bare snow (pale ghost trees, ieg_o1_v8_k1). With it, one of our far
/// trees stands where the cubes would grow ours: on block columns with no saved column, in an index
/// region whose columns have all come (`ImportSites`); none till the server's list has come.
/// chiacraft (far-trees-past-import, 12-10): `core:forest_rebake_step`, the 8-bit move in any biome
/// colour that bakes the far forests' atlases again (`Lod::forest_colors`); 0 or 1: any change.
fn forest_rebake_step() -> u32 {
    crate::config::try_by_name("core:forest_rebake_step").map_or(2, |id| crate::config::get(id).max(0.0) as u32)
}

pub(crate) fn far_trees_past_import() -> bool {
    crate::config::try_by_name("core:far_trees_past_import").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (far-trees-past-import): the import's saved index regions of dimension `dim`: None while
/// the server's list has not come.
pub(crate) fn import_regions(dim: u32) -> Option<std::sync::Arc<FxHashSet<IVec2>>> {
    let g = IMPORT_REGIONS.lock().unwrap_or_else(|e| e.into_inner());
    g.as_ref()
        .filter(|(d, _)| *d == dim)
        .map(|(_, r)| r.clone())
}

/// chiacraft (far-trees-past-import, 12-10): where our far trees may stand in an imported world, as
/// the far tiles' tree jobs see it (`Lod::import_sites`, read-only). Every column of every imported
/// cube is in the saved index (`lod_tops::imported_tops` marks them all differing, and an imported
/// column always keeps a plant or `NO_PLANT`), and the client keeps every column it is sent
/// (`Lod::set_columns`); so a block column with no saved column, in a region whose columns have all
/// come, is not the import's: the cubes grow ours there, and so do the far tiles. The edge is the
/// import's own, to the column (a region only partly imported included).
pub(crate) struct ImportSites {
    /// The client's saved columns of this dimension (`Lod::columns`).
    columns: Arc<SavedColumns>,
    grid: Option<Arc<ImportGrid>>,
    /// Index regions listed and not in yet (`Lod::import_pending`): their columns are on their way.
    pending: FxHashSet<IVec2>,
}

/// chiacraft (far-trees-past-import): what `Lod::import_sites` was made from: the dimension, the
/// columns' version, and the regions on their way (whether of this dimension, how many).
type ImportSitesFrom = (u32, u64, bool, usize);

/// chiacraft (far-trees-past-import): what a block column is to our far trees (`ImportSites::site`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Site {
    /// No saved column, its region's all in: ours.
    Ours,
    /// A saved column: the import's.
    Imported,
    /// Its region's columns are on their way.
    Pending,
}

impl ImportSites {
    // Only cache procedural groves entirely beyond the imported footprint.
    // A saved or pending column anywhere under a crown can suppress a tree.
    fn procedural(&self, key: TileKey, pad: i32) -> bool {
        let lo = key.origin() - pad;
        let side = key.size() + 2 * pad;
        let hi = lo + side;
        self.pending.is_empty()
            && !self.grid.as_deref().and_then(|g| g.as_ref()).is_some_and(|g| g.overlaps(lo, hi))
            && !self.columns.any_in(lo.x, lo.y, side, side)
    }

    /// Offset the roots of generated templates by the same amount as their ground.
    fn root_shift(&self, p: IVec2, height: i32) -> i32 {
        let Some((anchor, weight)) = self.grid.as_deref().and_then(|g| g.as_ref()).and_then(|g| g.edge_height(p)) else {
            return 0;
        };
        ((anchor as i32 - height) as f32 * (weight as f32 / 65535.0)).round() as i32
    }

    pub(crate) fn site(&self, p: IVec2) -> Site {
        if !self.pending.is_empty()
            && self
                .pending
                .contains(&p.div_euclid(IVec2::splat(IMPORT_REGION_BLOCKS)))
        {
            Site::Pending
        } else if self.columns.contains(p.x, p.y)
            || self.grid.as_deref().and_then(|g| g.as_ref()).is_some_and(|g| g.cell(p.x, p.y).is_some())
        {
            Site::Imported
        } else {
            Site::Ours
        }
    }

    /// Whether every block column of `lo..=hi` (x, z) is the import's: a far tile wholly over its land,
    /// where none of ours can stand (`forest::Forest::instances` stops there, as it did for the whole
    /// imported world before).
    pub(crate) fn all_imported(&self, lo: IVec2, hi: IVec2) -> bool {
        self.columns
            .all_in(lo.x, lo.y, hi.x - lo.x + 1, hi.y - lo.y + 1)
    }

    /// For the far tile cache's key (`cache::Entry::new`): over tile `key` and a pad round it (crowns
    /// across its edge), which regions are on their way and which hold saved columns there.
    /// Return whether this footprint still intersects a pending region alongside its hash.
    pub(crate) fn sig(&self, key: TileKey) -> (u64, bool) {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let mut pending = false;
        let pad = key.size().max(256);
        let (lo, hi) = (key.origin() - pad, key.origin() + key.size() - 1 + pad);
        let (a, b) = (lo.div_euclid(IVec2::splat(IMPORT_REGION_BLOCKS)), hi.div_euclid(IVec2::splat(IMPORT_REGION_BLOCKS)));
        for z in a.y..=b.y {
            for x in a.x..=b.x {
                let r = IVec2::new(x, z);
                let (r0, r1) = ((r * IMPORT_REGION_BLOCKS).max(lo), (r * IMPORT_REGION_BLOCKS + IMPORT_REGION_BLOCKS - 1).min(hi));
                let any = self
                    .columns
                    .any_in(r0.x, r0.y, r1.x - r0.x + 1, r1.y - r0.y + 1);
                let waiting = self.pending.contains(&r);
                pending |= waiting;
                (waiting, any).hash(&mut h);
            }
        }
        (h.finish() | 1, pending)
    }
}

/// chiacraft (far-trees-past-import): for the far tile cache's key, what our far trees over tile `key`
/// of dimension `dim` depend on: 0 outside an imported world or with the key off, else whether the
/// server's list has come (`sites`) and `ImportSites::sig`.
pub(crate) fn past_import_sig(dim: u32, key: TileKey, sites: Option<&ImportSites>) -> (u64, bool) {
    if !imported(dim) || !far_trees_past_import() {
        return (0, false);
    }
    sites.map_or((2, true), |s| s.sig(key))
}

/// Whether dimension `dim`'s world is an imported one (`IMPORTED_DIMS`).
pub(crate) fn imported(dim: u32) -> bool {
    dim < 64 && IMPORTED_DIMS.load(std::sync::atomic::Ordering::Relaxed) >> dim & 1 != 0
}

// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
type Ranked = (u8, f64, bool, usize, TileKey, bool);

/// Only capacity survives a selection. A different view or a newly ready
/// sibling can change any priority, even for tiles that have not moved.
#[derive(Default)]
struct RankScratch {
    drawn: FxHashMap<TileKey, Option<TileKey>>,
    boxes: FxHashMap<TileKey, (bool, f64)>,
    ranked: Vec<Ranked>,
    chain: Vec<TileKey>,
}

pub struct Lod {
    /// The land's height at the camera's column, kept while it stays in it.
    ground: Option<((u32, IVec2), i32)>,
    jobs: Sender<LodJob>,
    done: (Sender<TileResult>, Receiver<TileResult>),
    /// chiacraft (lod-ab fast flight): finished tiles not uploaded yet, most needed last.
    inbox: Vec<TileResult>,
    /// chiacraft (farbook 12-07, R6, `core:inbox_sort_once`): what the inbox was last sorted for
    /// (the camera's and the lead's 16-block cell, `picks_made`); sorted again only when that or the
    /// inbox's content changed.
    inbox_sorted: Option<(glam::IVec2, glam::IVec2, u64)>,
    /// chiacraft (farbook 12-07, `core:room_batch`): `make_room` let go of a batch this frame.
    room_batched: bool,
    /// chiacraft (farbook 12-07): picks made (changes of `frontier`/`alive` the inbox order reads).
    picks_made: u64,
    /// chiacraft (lod-ab fast flight): the tiles wanted now, shared with the workers, and how
    /// many jobs they passed over.
    alive: Alive,
    /// chiacraft (lod-ab fast flight): when each tile was last wanted. A tile stays alive for
    /// `ALIVE_GRACE` after it leaves `wanted`: the set is remade at every view change and tiles at
    /// its edges came and went frame by frame, so the workers dropped jobs still wanted and they
    /// were asked again without end (ffb, 11-29: 96,000 a 10 s, the start never settled).
    alive_seen: FxHashMap<TileKey, Instant>,
    // Reuse the change lists between picks. Only the frame thread mutates alive_seen.
    alive_added: Vec<TileKey>,
    alive_expired: Vec<TileKey>,
    dropped: u64,
    /// chiacraft (job-backpressure, 12-06, the flight measure): when each tile in flight was asked;
    /// tiles made that came back (meshed or far) and of them those no longer wanted when they came
    /// (not alive, not shown: the camera had moved past, the work wasted); the asked-to-shown times
    /// (ms) of fine tiles (L0, L1) shown near the camera since the last flight sample.
    asked_at: FxHashMap<TileKey, Instant>,
    slot_trace: trace::Slots,
    made_back: u64,
    made_unwanted: u64,
    fine_shown_ms: Vec<f32>,
    /// chiacraft (lod-backpressure, 12-07): the ask-to-made time (ms, smoothed) for `core:lod_cull_moving`'s
    /// arrival guess; the heights `pick` was given; tiles `request` held back (fine throttle, too fast,
    /// off screen on arrival) and asked as coarse cover first, for the churn log; and whether a tile was
    /// held for speed (asked again once the camera slows).
    arrive_ms: f64,
    heights_at: (f64, f64),
    held: [u64; 4],
    /// chiacraft (lod-error-order, 12-11): `error_ranked` calls, tiles ranked, ns spent and the longest call's ns
    /// since the last churn line.
    order_probe: [u64; 4],
    /// chiacraft (lod-error-order, 12-11): asks so far, the GPU queue's last tie-break (`JobOrder`).
    ask_seq: u64,
    held_fast: bool,
    /// chiacraft (import-hold, 12-08): an imported world's saved index regions the server said are
    /// on their way (`ToClient::LodRegions`) and not in yet, of dimension `import_pending_dim`; the
    /// tiles `request` holds over them (`core:far_import_hold_ms`) and since when; when the first
    /// held one runs out; and the probe: tiles held, released, past the limit, the longest wait.
    import_pending: FxHashSet<IVec2>,
    import_pending_dim: u32,
    /// chiacraft (far-trees-past-import, 12-10): the far tree jobs' view of the import
    /// (`import_sites`), with what it was made from; dropped before the columns change, so the store
    /// isn't copied for it (`Arc::make_mut`).
    import_sites: Option<(ImportSitesFrom, Arc<ImportSites>)>,
    import_grid: Option<(u32, Arc<ImportGrid>)>,
    import_held: FxHashMap<TileKey, Instant>,
    import_wake: Option<Instant>,
    import_probe: ImportHoldProbe,
    /// chiacraft (column settle, `column_settle`): made tiles stale by saved columns only, the wake for
    /// the first to settle, and tiles waited / asked settled / asked at the cap / longest wait ms.
    column_stale: FxHashMap<TileKey, ColumnMark>,
    column_wake: Option<Instant>,
    settle_probe: [u64; 4],
    /// chiacraft (rf1 hole fix, 12-11): formula stand-ins over pending imported regions, swapped once
    /// the moment their regions land, and how long each showed (`standin_shown_ms`, `standin_swap_ms`:
    /// landed to its replacement shown) for the `lod import stand-ins` line.
    standins: FxHashMap<TileKey, StandIn>,
    standin_shown_ms: Vec<u32>,
    standin_swap_ms: Vec<u32>,
    standins_gone: usize,
    /// chiacraft (lod-ab diagnostic): picks made and tiles new to the alive set since the last churn log.
    picks: u64,
    alive_new: u64,
    dim: u32,
    seed: u64,
    /// chiacraft (pack-reload, 12-10): `textures::reloads()` when the far terrain was last described
    /// (`pack_reload`).
    textures_seen: u64,
    shader: Option<u64>,
    cache_dir: PathBuf,
    terrain: Option<Arc<TileTerrain>>,
    /// chiacraft (joinclient, 12-05): the far forests' sample shapes for (dim, seed), being made
    /// in the background (`forest::Shapes`); `terrain` is made when they come.
    shaping: Option<(u32, u64, Receiver<forest::Shapes>)>,
    /// chiacraft (cover-batch, 12-10, `core:cover_texels_batch`): since when the terrain has waited
    /// for the join's texture preload (`GameTextures::preloaded`), at most `PRELOAD_WAIT`.
    shapes_held: Option<Instant>,
    /// chiacraft (rf1, `core:lod_desc_early`): frames the first far dispatch waited for the biome floors
    /// (with tiles to make), till it is logged once.
    desc_waited: Option<u32>,
    baking: Option<Receiver<forest::Atlases>>,
    /// chiacraft (lod-ab, 11-28): the biome colours the forest atlases were last baked with, a
    /// bake again under way when they changed (the seasons' leaves, `set_biome_tints`), and its
    /// atlases still to write into the textures, a few a frame (`FOREST_WRITES`).
    forest_tints: Option<forest::TintTable>,
    /// chiacraft (far-trees-past-import, 12-10): how far the colours had moved for the bake running (`forest_colors`'s log).
    rebake_moved: u32,
    rebaking: Option<(Receiver<forest::Atlases>, Instant)>,
    refill: std::collections::VecDeque<(usize, Vec<Vec<u8>>)>,
    /// Drawn height bounds guide priorities, never conservative visibility bounds.
    ready: ReadyMap,
    /// chiacraft (far-tree-cover, 12-07): far tiles uploaded whose CPU groves haven't come yet, and
    /// since when: they don't replace a tile already covering their place till then (`showable`),
    /// at most `GROVE_WAIT`.
    grove_wait: FxHashMap<TileKey, Instant>,
    /// chiacraft (TP1, 12-11): shown far tiles made again, held till ground and groves are in (`RemakeHold`); those
    /// sent back to the inbox after `GROVE_WAIT` (uploaded as before); held, swapped, timed out, dropped (gone or a
    /// failed swap), the longest wait (ms) since the last `lod held tiles` line.
    remake_hold: FxHashMap<TileKey, RemakeHold>,
    remake_expired: FxHashSet<TileKey>,
    remake_counts: [u64; 4],
    remake_max_ms: u128,
    /// chiacraft (far-tree-cover, 12-07): far tiles uploaded before their groves, and since when
    /// each has been drawn without them (`frontier`): the bare time, logged (`groves_bare_log`).
    groves_missing: FxHashSet<TileKey>,
    bare_since: FxHashMap<TileKey, Instant>,
    bare_ms: Vec<u32>,
    uploaded_without: u32,
    bare_after_cap: u32,
    /// The only job allowed to write groves into a resident ground slot.
    grove_due: FxHashMap<TileKey, u64>,
    /// Groves that beat their ground to the upload queue, keyed by the same job ID.
    groves_next: FxHashMap<(TileKey, u64), Vec<[u32; 4]>>,
    remake_retry: FxHashMap<TileKey, Instant>,
    groves_next_used: u64,
    /// Far tiles shown at the cap without their groves, since when (logged when they come).
    groves_capped: FxHashMap<TileKey, Instant>,
    /// chiacraft (ringbudget, 12-03): each tile's quads as last meshed, uploaded or not, so the
    /// lod memory line can say what the wanted set would take (a ring past the cubes overflowed the
    /// budget on the import: fc3b/fc3c).
    made_quads: FxHashMap<TileKey, u32>,
    /// chiacraft (farbook 12-07, review 14, `core:level_sums`): `made_quads` summed by level (quads,
    /// tiles), kept as tiles are made, so a pick reads its per-level means without summing every entry.
    made_sums: [(usize, usize); MAX_LEVEL as usize + 1],
    cached_heights: cache::Heights,
    cache_misses: FxHashSet<TileKey>,
    memory_min_level: u32,
    memory_retry: Option<Instant>,
    /// chiacraft (lod-ab): when the floor next tries one level finer, and the wait after that
    /// (doubled by each raise). Upstream kept the floor until the world changed.
    memory_recover: Option<(Instant, Duration)>,
    /// chiacraft (memsoft, `core:lod_memory_soft`): the share of the far-tile memory the pick may fill
    /// (`SELECT_SHARE`, lowered by failed uploads), when the pressure was last checked, and what this
    /// second's failures did: spares freed, stand-ins and shown tiles freed off screen, uploads refused.
    select_share: f64,
    /// chiacraft (pickcost): far tiles are made on the GPU (`core:lod_pick_real_cost`).
    far_gpu: bool,
    soft_checked: Option<Instant>,
    /// chiacraft (headroom climb): the last failed upload or step up, the wait before the next step,
    /// and the last step up until it holds `SOFT_TRIAL` or fails.
    soft_calm: Option<Instant>,
    soft_wait: Duration,
    soft_lifted: Option<Instant>,
    soft_freed: [u32; 4],
    generation: u64,
    pending: FxHashSet<TileKey>,
    /// Tiles wanted, nearest first (the coarser first among tiles as near; chiacraft, lod-ab 11-29), and the view that selected them.
    wanted: Vec<TileKey>,
    /// Membership for the memory cap, merge tracking and cover holds. Keep in sync with `wanted`.
    wanted_set: FxHashSet<TileKey>,
    /// chiacraft (TP1 diagnostic, 12-11): the pick's tree while `change_frontier` runs, and a copy while
    /// tiles a pick cut are tracked (`tp_held`: when each left; `tp_logged`: the last `lod held tiles` line).
    cut_tree: FxHashSet<TileKey>,
    tp_tree: FxHashSet<TileKey>,
    tp_held: FxHashMap<TileKey, Instant>,
    tp_logged: Option<Instant>,
    /// chiacraft (two-class cap): the last `lod cap` line.
    cap_logged: Option<Instant>,
    wanted_at: Option<LodView>,
    /// chiacraft (view-all, 12-06): the view being picked stands where the last one stood (within 2
    /// blocks): a turn in place, whose splits `select_in` keeps.
    turn_hold: bool,
    /// chiacraft (converge, 12-04): when the view last moved (not `similar` to `wanted_at`), and
    /// whether the pick since is the still one (`STILL_PICK`, no split hysteresis).
    moved_at: Instant,
    still_pick: bool,
    /// True once a stationary selection has actually been applied, including worker picks.
    still_applied: bool,
    // Ordinary-view tiles protected from eviction, and where they were last seen.
    remembered: FxHashMap<TileKey, DVec3>,
    /// chiacraft (lod-ab): spare tiles `make_room` let go, for the churn log.
    room_freed: u64,
    /// chiacraft (standin-evict, 12-04): tiles `pick` keeps only to stand in for the view's
    /// unmade roots (the last shown set), not chosen by the view itself: let go when the budget
    /// is full (`free_standins`).
    standin: FxHashSet<TileKey>,
    /// chiacraft (standin-evict): how many `free_standins` let go, for the churn log.
    standin_freed: u64,
    /// Ready or pending tiles requested exclusively for a magnified view.
    zoom_only: FxHashSet<TileKey>,
    zooming: bool,
    dirty: bool,
    /// chiacraft (pick cost, 12-11, `core:lod_pick_lean`): a tile was made (not a root): `cover` runs again on the
    /// last pick's tree (`last_needed`), the whole pick only once `pick_refresh` has passed since the last one.
    arrived: bool,
    last_needed: FxHashSet<TileKey>,
    last_full_pick: Option<Instant>,
    owed_refresh: bool,
    /// chiacraft (pick thread, 12-11, `core:lod_pick_thread`): the thread, while on; the changes its mirror hasn't
    /// had (last-made quads, the cache's misses, the cached heights read again; `ready`'s are in `ReadyMap`); the
    /// frame count and the epoch (bumped where a result in flight no longer fits: reset, cut, release, settings);
    /// what it did since the last `lod pick thread` line (`thread_probe`: asks, results used, too old, the last
    /// tree covered again for want of one, picks here; ages in frames, thread ms).
    pick_thread: Option<pick_thread::PickThread>,
    made_changed: Vec<TileKey>,
    made_full: bool,
    miss_changed: Vec<(TileKey, bool)>,
    miss_cleared: bool,
    heights_dirty: bool,
    pick_frame: u64,
    pick_epoch: u64,
    thread_probe: [u64; 5],
    thread_ages: Vec<u32>,
    thread_ms: Vec<f32>,
    /// chiacraft (pick cost, P0): picks by cause since the last `lod pick why` line (moved, other `dirty`,
    /// arrivals that picked the whole tree, arrivals that only covered again, released), and every frame's lod
    /// pick ms (0 without one).
    pick_why: [u32; 5],
    pick_ms: Vec<f32>,
    pick_why_logged: Option<Instant>,
    /// chiacraft (pick cost, P0): tiles within 512 b of the camera made, with when they were asked, till shown;
    /// asked-to-shown ms of those shown since the last `lod pick why` line.
    near_wait: FxHashMap<TileKey, Instant>,
    near_shown_ms: Vec<f32>,
    max_level: u32,
    /// A bit per cube column around the camera's (`MASK_MARGIN` past the view, addressed
    /// modulo the window's width so it does not move with the camera): its cubes show its
    /// ground. Its half width and center, and whether it changed since uploaded.
    mask: Vec<u32>,
    half: i32,
    center: IVec2,
    mask_changed: bool,
    mask_logged: Option<Instant>,
    /// chiacraft (lod-ab 11-29): whether the cubes show the ground in the disc `hide` leaves to them
    /// (`update_mask`). After a fast flight they don't, and the tiles there come back meanwhile.
    hide_covered: bool,
    /// chiacraft (tp-ghost probe, 12-12, `core:hole_log`): the camera last frame, and when a teleport (a step over
    /// `TP_STEP`) last landed, for `tp_probe`'s lines over the `TP_PROBE` after it.
    tp_cam: Option<DVec3>,
    tp_at: Option<Instant>,
    /// chiacraft (soft tp, 12-12, `core:lod_soft_tp`): the camera last frame, and till when memsoft checks fast
    /// after a teleport (`SOFT_TP_FAST`).
    soft_tp_cam: Option<DVec3>,
    soft_fast_until: Option<Instant>,
    /// The cube columns taken this frame (`update_mask`), by the level of the far tile shown over each (the
    /// last: none), and how many of them start a fade.
    tp_taken: ([u32; 10], u32),
    /// The whole seconds after the teleport `tp_probe` last wrote a line at (past `TP_PROBE`).
    tp_sec: u64,
    /// chiacraft (lod-redesign, 12-09, part R, `core:ho_ring`): where the cubes end now (`lod_fade`),
    /// blocks across from the camera, and when it was last moved (`ring_radius`).
    ring: Option<(f32, Instant)>,
    /// The ring last logged (`ring_radius`, `--log load=debug`): radius and when.
    ring_logged: (u32, Option<Instant>),
    /// chiacraft (lod-ab 11-30): blocks from the camera's column to the nearest column in that disc
    /// the cubes don't show yet (`update_mask`): `hide` reaches no further, so no tile is left out
    /// where a cube is missing.
    covered_reach: i32,
    /// chiacraft (turnback-eye, 12-07): the pick's `hide` as held (`held_hide`), and the last raw
    /// value with since when it stood.
    hide_held: i32,
    hide_seen: (i32, Instant),
    /// chiacraft (turnback-eye, 12-07, probe): raw `hide` changes, held changes, the turn-back
    /// tiles cleared by a `hide` change (times, tiles) and kept over one (times, tiles), logged
    /// every 10 s as `lod hide:`; the last raw value.
    hide_probe: [u32; 6],
    hide_raw: i32,
    pick_raw: i32,
    hide_logged: Option<Instant>,
    /// chiacraft (turnback-eye, 12-07): columns `update_mask` redid last frame (`lod mask` log).
    mask_redone: usize,
    /// chiacraft (farrec2, 12-07): columns whose mask bits or fade byte changed since the renderer's copy
    /// last took them, and whether the whole window did (`WorldRenderer::lod_mask_dirty`, its cover cache).
    mask_dirty: Vec<IVec2>,
    mask_dirty_all: bool,
    /// chiacraft (turnback-eye, 12-07): columns `update_mask` set last frame for its window (made
    /// anew on a range or view change, or moved with the camera), and whether it was made anew.
    mask_window: (usize, bool),
    mask_parts: [f32; 6],
    /// chiacraft (turnback-eye 12-07, probe): this frame's slowest queued column (ms).
    mask_slowest: f32,
    /// chiacraft (turnback-eye 12-07, `core:mask_budget`): columns waiting to be redone in the far
    /// mask (whether their change fades the tiles out), in the order taken (nearest last), whether
    /// that order needs sorting again, and the centre it was sorted for.
    mask_pending: FxHashMap<IVec2, bool>,
    mask_order: Vec<IVec2>,
    mask_unsorted: bool,
    mask_sorted_at: Option<IVec2>,
    /// chiacraft (lod-ab N3, 11-29): columns whose ground the cubes just took (their mask slot) and
    /// since when: far tiles there thin out over `fade_len` in a dither the cubes' pixels complement,
    /// a byte each after the layers (`fade_words`; 255 done).
    fading: FxHashMap<usize, (Instant, Duration)>,
    /// chiacraft (lod-ab diagnostic, lu25: merge-on remade tiles without end at one pose): why
    /// tiles are asked for, logged every 10 s (`CHURN` names), and every key ever asked for.
    churn: [u32; 10],
    churn_logged: Option<Instant>,
    memory_logged: Option<Instant>,
    asked: FxHashSet<TileKey>,
    /// When `trim_asked` last ran.
    trimmed_at: Option<Instant>,
    /// When the `memory:` line was last logged.
    pool_logged: Option<Instant>,
    /// What the server said of columns of `columns_dim`.
    columns: Arc<SavedColumns>,
    columns_dim: u32,
    /// chiacraft (import-wait, 12-03): `columns_dim` has any saved columns yet.
    columns_seen: bool,
    /// chiacraft (import-wait, 12-03): an imported dimension whose saved columns have not come yet
    /// (its index being worked out again on the server, ~440 s for lod_hv7imp), and since when:
    /// no far tile is wanted there till they come, nor is the far land settled. Before, its
    /// land was drawn from the formula meanwhile, worldgen in place of the import (mc1202 hv21:
    /// settled shots of generated land where the castle stands).
    import_wait: Option<(u32, Instant)>,
    /// chiacraft: `columns` merged per level (`merge`, `core:lod_merge`), and how many times
    /// they changed, so a tile made from older ones keeps nothing stale.
    merged: Arc<merge::Merged>,
    /// chiacraft (rf1, `core:lod_column_intake`): the thread that makes the saved columns' store (`intake`).
    intake: Option<intake::Intake>,
    /// chiacraft (region-landing, 12-12): each message sent to the intake thread, in order: when it came to the
    /// client, when it went to the thread, and the messages still in the thread then (the `lod region in` line).
    intake_sent: std::collections::VecDeque<(Instant, Instant, usize)>,
    /// chiacraft (LOD review F2, 12-11): `core:lod_column_intake` as this session first read it, kept till it
    /// ends (`Lod::column_intake`). Toggled mid-session, off to on started the thread on an empty store that
    /// took its first message as a reset; on to off left the thread's messages never taken, their regions
    /// never in and `list_open` set. A change now takes effect at the next join.
    intake_on: Option<bool>,
    /// chiacraft (rf1 D, `core:lod_list_remake_hold`): tiles a whole list's slices hit, held (first and last
    /// hit) till `release_list_holds`; whether a whole list is being taken, and the furthest column row it
    /// reached; each tile's remakes by a list (`list_done`'s line).
    list_holds: FxHashMap<TileKey, (Instant, Instant)>,
    list_open: bool,
    list_front: Option<i32>,
    list_remakes: FxHashMap<TileKey, u32>,
    /// chiacraft (lod-ab step 2): `core:lod_merge` and `core:lod_crowns` as tiles were last made.
    mesh_form: Option<(bool, bool, bool, bool, bool, bool, bool, bool, u32, usize, u8, (u32, bool))>,
    columns_version: u64,
    /// chiacraft: the cubes' reach (camera column, half width in blocks): merged cells are drawn
    /// only in tiles wholly past it (`wants_cells`), and the tiles made with or without them.
    near: (IVec2, i32),
    made_cells: FxHashMap<TileKey, bool>,
    edits: Arc<Vec<crate::server::area::AreaFill>>,
    edits_dim: u32,
    /// Made tiles to make again for columns that changed, shown as they are till then.
    stale: FxHashSet<TileKey>,
    /// A coarse tile and the complete finer cover sharing its dither.
    transitions: FxHashMap<TileKey, Fade>,
    /// chiacraft (lod-handover, 12-07): tiles shown with nothing to fade from (no coarser or finer
    /// tile of theirs shown before), and when: they come out of the fog (`draw_frontier`).
    first_shown: FxHashMap<TileKey, Instant>,
    /// chiacraft (lod-morph): each made tile's ground (`ground_grid`), for the fades' `morph_grid`;
    /// tiles let go of leave it at the next trim (`trim_grounds`).
    grounds: FxHashMap<TileKey, Arc<[i16]>>,
    /// The most grounds held at once, logged (`load`) at each new 1024 (CPU memory: 2 KB each).
    grounds_peak: usize,
    /// How many grounds the last trim kept (`trim_grounds` waits for 512 more).
    grounds_kept: usize,
    solid: Vec<TileKey>,
    /// chiacraft (lod-coarsen, 12-07): the last `update`, for the frame time (`FRAME_US`).
    last_update: Option<Instant>,
    /// chiacraft (lod-coarsen, 12-07, `core:hole_log`): far tiles that left the picture in one
    /// frame, by `CUT_WHY`, since the last log line, and lines written so far (one per tile, the
    /// first `CUT_LINES`, then a count a second).
    cuts: [u32; 6],
    cut_lines: u32,
    cut_logged: Option<Instant>,
    frontier: FxHashSet<TileKey>,
    /// chiacraft (lod-redesign, `core:ho_cells_past_ring`): `cells_reach` this frame.
    cells_reach: Option<i32>,
    /// chiacraft (lod-detail-band, 12-08): the last all-around pick by distance (`select_by_distance`'s
    /// tree) and the rule it was made with (`dist_rule`): a shown tile keeps the band only if that pick
    /// chose it under the rule in force now.
    band: FxHashSet<TileKey>,
    band_rule: Option<(f64, f64, f64)>,
    /// When set, `band` is the selected topology before temporary stand-ins and residency decisions.
    settled_plan: Option<(DVec3, PickSettings)>,
    // Settings of the active worker epoch, and the newest request still outstanding.
    pick_settings: Option<PickSettings>,
    pick_pending: Option<u64>,
    /// chiacraft (saved-guess): dropped guesses' columns without and with far cover
    /// (`check_dropped_cover`), a few uncovered ones for the next log line, and its last time.
    drop_cover: [u64; 2],
    drop_uncovered: Vec<IVec2>,
    drop_logged: Option<Instant>,
    hidden: bool,
    /// chiacraft (lod-ab, 12-01, `core:lod_flap_log`): when each tile last left the shown set.
    left_at: FxHashMap<TileKey, Instant>,
    /// chiacraft (merge hold, 12-11): every ancestor of a tile shown last frame, built before each pick's
    /// `cover` under `core:lod_merge_hold` (empty otherwise).
    frontier_above: FxHashSet<TileKey>,
    /// chiacraft (merge hold fix, 12-11): since when each tile has been held, and those held in this cover pass
    /// (a tile not held in a pass is forgotten: it or its children showed); the cap for this pass (`merge_hold_cap`).
    hold_times: std::sync::Mutex<(FxHashMap<TileKey, Instant>, FxHashSet<TileKey>)>,
    hold_cap: Duration,
    /// chiacraft (masked parent, `core:lod_masked_parent`): parents drawn over part of themselves, beside
    /// `frontier` (`MaskedParent`); and those `cover` masked in this pass, with their children's quadrants.
    masked: FxHashMap<TileKey, MaskedParent>,
    mask_pass: std::sync::Mutex<FxHashMap<TileKey, u8>>,
    /// The area (in level-0 tiles) masked parents draw in this cover pass, so a parent above tells a child's
    /// quadrant drawn whole by tiles and masked parents from one drawn in part.
    mask_area: std::sync::atomic::AtomicU64,
    /// The draw list holds a masked parent whose quadrants or fade change with time (remade each frame).
    masked_moving: bool,
    /// The `lod masked` line: when last written, and parents handed to the shown set or faded out since.
    masked_log: (Option<Instant>, u64, u64),
    /// The masked parent on whatever the key says (unit tests: the config isn't registered there).
    masked_force: bool,
    /// chiacraft (pick cost, P5): `frontier_above` was built for the pick running now (`select_by_distance`
    /// reads it instead of building the same set).
    frontier_above_fresh: bool,
    /// chiacraft (merge hold, 12-11): MB kept over the pick by the hold, each pick with any, and how long each
    /// stretch of picks with a hold lasted (ms), since the last `lod remake swap` line; the stretch going on.
    merge_mb: Vec<f32>,
    merge_spans: Vec<u64>,
    merge_since: Option<Instant>,
    /// chiacraft (merge hold, 12-11): the stretch going on: most tiles and MB kept at once, and its picks
    /// (logged when it ends: `lod merge hold: let go`).
    merge_stretch: (u64, f32, u32),
    /// chiacraft (ancestor drop, `core:lod_drop_covered`): since when each split tile of the tree has had
    /// all its children shown and none fading (`DROP_HOLD`).
    covered_since: FxHashMap<TileKey, Instant>,
    /// chiacraft (ancestor drop): the last pick's split tiles let go of (in the tree, not in `wanted`), those
    /// kept as cover, and those kept for their level (`DROP_KEEP`).
    drop_gone: FxHashSet<TileKey>,
    /// chiacraft (cap1, 12-11, `core:drop_damp`): the `drop_gone` of the pick before the last (`damped_drop_gone`).
    drop_gone_prev: FxHashSet<TileKey>,
    /// chiacraft (rs1, 12-11, `core:refused_keeps_parent`): tiles whose upload was refused, and when: their
    /// ancestors are not let go for `REFUSED_HOLD` (`drop_split`); with `core:hole_log`, whether their area
    /// stayed drawn (`cover_probe`).
    refused_at: FxHashMap<TileKey, Instant>,
    /// chiacraft (rs1 cover, 12-11, `core:hole_log`): shown tiles freed off screen for room, and when, for the
    /// cover probe: one found on screen with its area undrawn is a hole the room-making left.
    freed_shown: FxHashMap<TileKey, Instant>,
    /// chiacraft (rs1 cover, 12-11, the fold): ready ancestors a shown tile freed for room left in its place
    /// (`memory_soft_fail`), when, and the freed tiles relying on each. Neither room-making nor the trim frees
    /// one till each of its tiles is ready again or no longer wanted, or `COVER_HOLD` passes
    /// (`prune_cover_held`, after each pick); cleared with the far land. tlRC (laptop x10, `relied` within one
    /// pass): 24 freed-off-screen holes to 0, memory peak not higher.
    cover_held: FxHashMap<TileKey, (Instant, Vec<TileKey>)>,
    /// chiacraft (rs1 cover, 12-11, `core:hole_log`): every tile room-making freed in the last 5 s, and when, for
    /// the dropped-cut probe (`dropped_probe`; tlRCon f790: a sky box at a "dropped" cut 0.6 s after a room pass).
    room_freed_at: FxHashMap<TileKey, Instant>,
    /// `dropped_probe`'s lines this second, and when the second began.
    dropped_lines: (u32, Option<Instant>),
    drop_covering: FxHashSet<TileKey>,
    drop_kept: FxHashSet<TileKey>,
    /// chiacraft (ancestor drop): tiles let go of since, to count those asked for again.
    drop_ever: FxHashSet<TileKey>,
    /// chiacraft (ancestor drop): a tile the pick wants as a leaf again while its children still show
    /// (a merge): since when, till it is shown; then how long the children were held (ms).
    merge_wait: FxHashMap<TileKey, Instant>,
    merge_held_ms: Vec<u32>,
    /// chiacraft (ancestor drop): the far memory share held by merge-waiting children outside the pick, a
    /// sample a pick while any wait (`lod held`).
    merge_outside: Vec<f32>,
    /// chiacraft (ancestor drop): merge waits begun, tiles asked again after a drop, shown tiles a removal
    /// was refused for (the ancestor gap), large one-pick cuts of the shown set, and their near-band tiles.
    drop_counts: [u64; 6],
    /// chiacraft (cut split, 12-11, Manager): one-pick cuts by kind since the last `lod held` line: fallback cuts
    /// (the coarser tile split in the pick's tree: its children didn't cover) and their near-band tiles; rule merges
    /// (not split: the distance rule merged them), their tiles and the nearest and farthest block taken.
    cut_kinds: [u64; 4],
    rule_range: (f64, f64),
    /// chiacraft (ancestor drop): the pick's own estimate for the climb: outside the pick (stand-ins and
    /// fades not wanted) and the unmade part of the tree, as shares (`pick_cap`, `select_by_distance`).
    pick_outside: f64,
    pick_unmade: f64,
    held_logged: Option<Instant>,
    /// chiacraft (lod-replay, 12-11, PR #6): `WEFT_LOD_RECORD`'s recorder of each pick's cover inputs (`replay`).
    recorder: Option<Box<replay::Recorder>>,
    /// chiacraft (lod-replay): the switches `cover` reads, taken once a pass (the replay sets the recorded ones).
    cover_flags: CoverFlags,
    /// chiacraft (lod-replay): the time a cover pass measures its holds' ages from (`keep_recent`, `merge_hold`),
    /// one instant a pass so a replay can give the same ages.
    cover_now: Instant,
}

/// chiacraft (lod-replay, 12-11): the config switches `Lod::cover` reads, as they were for a pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CoverFlags {
    keep_partial: bool,
    keep_recent: bool,
    merge_hold: bool,
    masked_parent: bool,
}

impl CoverFlags {
    fn now() -> Self {
        Self { keep_partial: keep_partial(), keep_recent: keep_recent(), merge_hold: merge_hold(), masked_parent: masked_parent() }
    }
}
// tile-key: end skip

/// Replacement ground waiting for its own groves. The old slot stays visible.
struct RemakeHold {
    custom: Vec<i32>,
    tile: ReadyTile,
    seq: u64,
    since: Instant,
}

#[derive(Clone, Copy, Default)]
struct ReadyTile {
    y: (i32, i32),
    quads: usize,
    last_used: u64,
    far: bool,
}

/// chiacraft (pick thread, 12-11, `core:lod_pick_thread`): the made far tiles, each insert and remove noted
/// while `track` is on, so the pick thread's mirror (`pick_thread::Mirror`) gets every change. Reads go
/// through `Deref`; there is no `DerefMut`, so a new way to change the map has to come through here. A tile's
/// `y` and `quads` never change once made (`iter_mut_meta` is for `last_used`).
#[derive(Default)]
struct ReadyMap {
    map: FxHashMap<TileKey, ReadyTile>,
    changed: Vec<TileKey>,
    cleared: bool,
    track: bool,
}

impl std::ops::Deref for ReadyMap {
    type Target = FxHashMap<TileKey, ReadyTile>;
    fn deref(&self) -> &Self::Target {
        &self.map
    }
}

impl<'a> IntoIterator for &'a ReadyMap {
    type Item = (&'a TileKey, &'a ReadyTile);
    type IntoIter = std::collections::hash_map::Iter<'a, TileKey, ReadyTile>;
    fn into_iter(self) -> Self::IntoIter {
        self.map.iter()
    }
}

impl ReadyMap {
    fn note(&mut self, key: TileKey) {
        if self.track {
            self.changed.push(key);
        }
    }
    fn note_clear(&mut self) {
        if self.track {
            self.cleared = true;
            self.changed.clear();
        }
    }
    fn insert(&mut self, key: TileKey, tile: ReadyTile) -> Option<ReadyTile> {
        self.note(key);
        self.map.insert(key, tile)
    }
    fn remove(&mut self, key: &TileKey) -> Option<ReadyTile> {
        let old = self.map.remove(key);
        if old.is_some() {
            self.note(*key);
        }
        old
    }
    #[cfg(test)]
    fn clear(&mut self) {
        self.note_clear();
        self.map.clear();
    }
    fn drain(&mut self) -> std::collections::hash_map::Drain<'_, TileKey, ReadyTile> {
        self.note_clear();
        self.map.drain()
    }
    #[cfg(test)]
    fn extend(&mut self, tiles: impl IntoIterator<Item = (TileKey, ReadyTile)>) {
        for (key, tile) in tiles {
            self.insert(key, tile);
        }
    }
    /// Every tile, to change `last_used` (never `y` or `quads`, which the mirror keeps).
    fn iter_mut_meta(&mut self) -> std::collections::hash_map::IterMut<'_, TileKey, ReadyTile> {
        self.map.iter_mut()
    }
}

struct Fade {
    fine: Vec<TileKey>,
    refining: bool,
    start: Instant,
    // Snapshot the frame-time floor once. A slower frame must never move
    // an existing transition backwards or resurrect a finished one.
    duration: Duration,
    /// chiacraft (lod-morph): the fine tiles' height grids (`morph_grid`), those that have one.
    morph: Vec<(TileKey, Arc<[i32]>)>,
}

/// chiacraft (farbook 12-08, `core:morph_hoist`): a fade's fine tiles that have a ground, by key, with
/// the levels among them, so a morph grid cell finds the tile under it in one lookup a level. Fine
/// tiles do not overlap, so this finds the one `fine.iter().find(inside)` found.
struct FineIndex<'a> {
    grounds: FxHashMap<TileKey, &'a [i16]>,
    levels: Vec<u32>,
}

impl<'a> FineIndex<'a> {
    fn new(all: &'a FxHashMap<TileKey, Arc<[i16]>>, fine: &[TileKey]) -> Self {
        let mut levels: Vec<u32> = fine.iter().map(|k| k.level).collect();
        levels.sort_unstable();
        levels.dedup();
        // A fine tile without a ground stays out: the search found it and gave no top, as a miss does.
        let grounds = fine
            .iter()
            .filter_map(|&k| Some((k, &**all.get(&k)?)))
            .collect();
        FineIndex { grounds, levels }
    }

    /// The fine tile holding block column `p`, and its ground.
    fn find(&self, p: IVec2) -> Option<(TileKey, &'a [i16])> {
        self.levels.iter().find_map(|&level| {
            let size = CELLS << level;
            let k = TileKey { level, x: p.x.div_euclid(size), z: p.y.div_euclid(size) };
            self.grounds.get(&k).map(|&g| (k, g))
        })
    }
}

/// Columns the mask reaches past the view radius (cubes are kept that far).
const MASK_MARGIN: i32 = 3;

/// chiacraft (tile-pack, 12-09): the far tile cache's waiting tiles written when the far terrain
/// is let go (leaving the world, or another dimension).
impl Drop for Lod {
    fn drop(&mut self) {
        cache::flush(&self.cache_dir);
    }
}

// tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
/// chiacraft (lc1, 12-11, `core:pick_flip_probe`): the picks of the last 10 s against each other, for
/// the laptop's standing churn (LC1: 4-6k tiles trimmed and asked again every 10 s, the wanted set the
/// same size). Per pick: whether the wanted set changed, tiles in and out, and tiles back that the pick
/// before had let go (an A-B-A flip); the cap and the quads outside the pick at their least and most.
#[derive(Default)]
struct PickFlips {
    last: FxHashSet<TileKey>,
    before: FxHashSet<TileKey>,
    since: Option<Instant>,
    picks: usize,
    still: usize,
    changed: usize,
    still_changed: usize,
    added: usize,
    removed: usize,
    back: usize,
    distinct_back: FxHashSet<TileKey>,
    cap: (usize, usize),
    outside: (usize, usize),
    /// Tiles in, then out: how many were (ready, shown, with cached heights, their parent ready, their
    /// parent with cached heights) at the pick: names which of the pick's ready-dependent inputs moves.
    tags: [[usize; 5]; 2],
}

/// `pick_flips`' tag bits: the tile ready, shown, with cached heights; its parent ready, with cached heights.
const FLIP_TAGS: [&str; 5] = ["ready", "shown", "cached heights", "parent ready", "parent cached heights"];

static PICK_FLIPS: std::sync::Mutex<Option<PickFlips>> = std::sync::Mutex::new(None);

fn pick_flips(wanted: &[TileKey], still: bool, cap: usize, outside: usize, tag: impl Fn(TileKey) -> u8) {
    let mut guard = PICK_FLIPS.lock().unwrap_or_else(|e| e.into_inner());
    let f = guard.get_or_insert_with(|| PickFlips { cap: (usize::MAX, 0), outside: (usize::MAX, 0), ..Default::default() });
    let now: FxHashSet<TileKey> = wanted.iter().copied().collect();
    f.picks += 1;
    f.still += usize::from(still);
    let added = now.difference(&f.last).count();
    let removed = f.last.difference(&now).count();
    if added + removed > 0 && f.picks > 1 {
        f.changed += 1;
        f.still_changed += usize::from(still);
        f.added += added;
        f.removed += removed;
        for (side, keys) in [(0, now.difference(&f.last)), (1, f.last.difference(&now))] {
            for &k in keys {
                let t = tag(k);
                for (b, n) in f.tags[side].iter_mut().enumerate() {
                    *n += usize::from(t >> b & 1 == 1);
                }
            }
        }
        for &k in now.difference(&f.last) {
            if f.before.contains(&k) {
                f.back += 1;
                f.distinct_back.insert(k);
            }
        }
    }
    f.cap = (f.cap.0.min(cap), f.cap.1.max(cap));
    f.outside = (f.outside.0.min(outside), f.outside.1.max(outside));
    f.before = std::mem::replace(&mut f.last, now);
    let since = *f.since.get_or_insert_with(Instant::now);
    if since.elapsed() >= Duration::from_secs(10) {
        let m = |q: usize| q as f64 / 1e6;
        log::info!(
            "lod pick flips: {} picks ({} still) in {:.1} s, {} changed the wanted set ({} still), {} tiles in and {} out, {} back that the pick before let go ({} distinct); cap {:.2}-{:.2}M quads, outside the pick {:.2}-{:.2}M",
            f.picks,
            f.still,
            since.elapsed().as_secs_f64(),
            f.changed,
            f.still_changed,
            f.added,
            f.removed,
            f.back,
            f.distinct_back.len(),
            m(f.cap.0),
            m(f.cap.1),
            m(f.outside.0),
            m(f.outside.1),
        );
        let tags = |side: usize| {
            FLIP_TAGS.iter().zip(f.tags[side]).map(|(name, n)| format!("{n} {name}")).collect::<Vec<_>>().join(", ")
        };
        log::info!("lod pick flips: tiles in were {}; tiles out were {}", tags(0), tags(1));
        let (last, before) = (std::mem::take(&mut f.last), std::mem::take(&mut f.before));
        *f = PickFlips { last, before, cap: (usize::MAX, 0), outside: (usize::MAX, 0), since: Some(Instant::now()), ..Default::default() };
    }
}

/// chiacraft (rs1, 12-11, `core:refused_keeps_parent`): how long a refused upload keeps its ancestors.
const REFUSED_HOLD: Duration = Duration::from_secs(10);

/// chiacraft (rf13, 12-11): a fade's fine tiles in order, each with its morph grid (none yet: to make).
type MorphSlots = Vec<(TileKey, Option<Arc<[i32]>>)>;

/// chiacraft (rf13, 12-11): a `core:` switch that is off until set (`flag` is on when not registered).
fn opt_in(name: &str) -> bool {
    crate::config::try_by_name(name).is_some_and(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (rf13, 12-11): one frontier change's morph grids, for the line past 5 ms: grids made and
/// kept, their summed time (serial: as one thread would take; per grid, the cost `core:morph_fast`
/// cuts), the made-after wall time (`core:morph_par`), and the largest group.
#[derive(Default)]
struct MorphStats {
    made: usize,
    kept: usize,
    serial: std::time::Duration,
    wall_new: std::time::Duration,
    par: bool,
    groups: usize,
    largest: Option<(TileKey, bool, usize)>,
}

impl MorphStats {
    fn note_group(&mut self, parent: TileKey, refining: bool, fine: usize) {
        self.groups += 1;
        if self.largest.is_none_or(|l| fine > l.2) {
            self.largest = Some((parent, refining, fine));
        }
    }

    fn log(&self) {
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
        let wall = if opt_in("core:morph_fast") || opt_in("core:morph_par") { self.wall_new } else { self.serial };
        if self.made == 0 || ms(wall).max(ms(self.serial)) < 5.0 {
            return;
        }
        let (lk, lr, ln) = self.largest.map_or((None, false, 0), |(k, r, n)| (Some(k), r, n));
        log::debug!(
            target: "load",
            "lod morph: {} grids made, {} kept, in {} groups; serial {:.2} ms ({:.1} us a grid), wall {:.2} ms{}; largest group {:?} {} over {} fine (fast {}, par {})",
            self.made,
            self.kept,
            self.groups,
            ms(self.serial),
            ms(self.serial) * 1000.0 / self.made as f64,
            ms(wall),
            if self.par { " on the pool" } else { "" },
            lk,
            if lr { "refining" } else { "coarsening" },
            ln,
            opt_in("core:morph_fast"),
            opt_in("core:morph_par"),
        );
    }
}

impl Lod {
    /// chiacraft (first-compile-5): the distant tiles' shader once the GPU terrain is up after
    /// the join (`GpuTerrain::ready_now`): taken up at the next `update` as a world change is, the
    /// tiles then filling in as after a teleport.
    pub fn set_shader(&mut self, shader: Option<u64>) {
        if shader != self.shader {
            self.shader = shader;
            self.dim = u32::MAX;
        }
    }

    pub fn new(jobs: Sender<LodJob>, cache_dir: PathBuf, shader: Option<u64>) -> Lod {
        Lod {
            ground: None,
            jobs,
            done: unbounded(),
            inbox: Vec::new(),
            inbox_sorted: None,
            room_batched: false,
            picks_made: 0,
            alive: Alive::default(),
            alive_seen: FxHashMap::default(),
            alive_added: Vec::new(),
            alive_expired: Vec::new(),
            picks: 0,
            alive_new: 0,
            dropped: 0,
            asked_at: FxHashMap::default(),
            slot_trace: trace::Slots::default(),
            made_back: 0,
            made_unwanted: 0,
            fine_shown_ms: Vec::new(),
            arrive_ms: 500.0,
            heights_at: (-64.0, 320.0),
            held: [0; 4],
            order_probe: [0; 4],
            ask_seq: 0,
            held_fast: false,
            import_pending: FxHashSet::default(),
            import_pending_dim: u32::MAX,
            import_sites: None,
            import_grid: None,
            import_held: FxHashMap::default(),
            import_wake: None,
            import_probe: ImportHoldProbe::default(),
            column_stale: FxHashMap::default(),
            column_wake: None,
            settle_probe: [0; 4],
            standins: FxHashMap::default(),
            standin_shown_ms: Vec::new(),
            standin_swap_ms: Vec::new(),
            standins_gone: 0,
            dim: u32::MAX,
            seed: 0,
            textures_seen: 0,
            shader,
            cache_dir,
            terrain: None,
            shaping: None,
            shapes_held: None,
            desc_waited: None,
            baking: None,
            forest_tints: None,
            rebake_moved: 0,
            rebaking: None,
            refill: std::collections::VecDeque::new(),
            ready: ReadyMap::default(),
            grove_wait: FxHashMap::default(),
            remake_hold: FxHashMap::default(),
            remake_expired: FxHashSet::default(),
            remake_counts: [0; 4],
            remake_max_ms: 0,
            groves_missing: FxHashSet::default(),
            bare_since: FxHashMap::default(),
            bare_ms: Vec::new(),
            uploaded_without: 0,
            bare_after_cap: 0,
            grove_due: FxHashMap::default(),
            remake_retry: FxHashMap::default(),
            groves_next: FxHashMap::default(),
            groves_next_used: 0,
            groves_capped: FxHashMap::default(),
            cached_heights: cache::Heights::default(),
            cache_misses: FxHashSet::default(),
            memory_min_level: 0,
            memory_retry: None,
            memory_recover: None,
            select_share: SELECT_SHARE,
            far_gpu: false,
            soft_checked: None,
            soft_calm: None,
            soft_wait: SOFT_CLIMB,
            soft_lifted: None,
            soft_freed: [0; 4],
            generation: 0,
            pending: FxHashSet::default(),
            wanted: Vec::new(),
            wanted_set: FxHashSet::default(),
            cut_tree: FxHashSet::default(),
            cap_logged: None,
            tp_tree: FxHashSet::default(),
            tp_held: FxHashMap::default(),
            tp_logged: None,
            made_quads: FxHashMap::default(),
            made_sums: [(0, 0); MAX_LEVEL as usize + 1],
            wanted_at: None,
            turn_hold: false,
            moved_at: Instant::now(),
            still_pick: false,
            still_applied: false,
            remembered: FxHashMap::default(),
            room_freed: 0,
            standin: FxHashSet::default(),
            standin_freed: 0,
            zoom_only: FxHashSet::default(),
            zooming: false,
            dirty: false,
            arrived: false,
            last_needed: FxHashSet::default(),
            pick_thread: None,
            made_changed: Vec::new(),
            made_full: false,
            miss_changed: Vec::new(),
            miss_cleared: false,
            heights_dirty: false,
            pick_frame: 0,
            pick_epoch: 0,
            thread_probe: [0; 5],
            thread_ages: Vec::new(),
            thread_ms: Vec::new(),
            last_full_pick: None,
            owed_refresh: false,
            pick_why: [0; 5],
            pick_ms: Vec::new(),
            pick_why_logged: None,
            near_wait: FxHashMap::default(),
            near_shown_ms: Vec::new(),
            max_level: 1,
            mask: Vec::new(),
            half: 0,
            center: IVec2::ZERO,
            mask_changed: false,
            mask_logged: None,
            hide_covered: true,
            tp_cam: None,
            tp_at: None,
            soft_tp_cam: None,
            soft_fast_until: None,
            tp_taken: ([0; 10], 0),
            tp_sec: 0,
            ring: None,
            ring_logged: (0, None),
            covered_reach: 0,
            hide_held: 0,
            hide_probe: [0; 6],
            hide_raw: 0,
            pick_raw: 0,
            hide_logged: None,
            hide_seen: (0, Instant::now()),
            mask_redone: 0,
            mask_dirty: Vec::new(),
            mask_dirty_all: true,
            mask_window: (0, false),
            mask_parts: [0.0; 6],
            mask_slowest: 0.0,
            mask_pending: FxHashMap::default(),
            mask_order: Vec::new(),
            mask_unsorted: false,
            mask_sorted_at: None,
            fading: FxHashMap::default(),
            churn: [0; 10],
            churn_logged: None,
            memory_logged: None,
            asked: FxHashSet::default(),
            trimmed_at: None,
            pool_logged: None,
            columns: Arc::default(),
            columns_dim: u32::MAX,
            columns_seen: false,
            import_wait: None,
            merged: Arc::default(),
            intake: None,
            intake_sent: std::collections::VecDeque::new(),
            intake_on: None,
            list_holds: FxHashMap::default(),
            list_open: false,
            list_front: None,
            list_remakes: FxHashMap::default(),
            mesh_form: None,
            near: (IVec2::ZERO, 0),
            made_cells: FxHashMap::default(),
            columns_version: 0,
            edits: Arc::default(),
            edits_dim: u32::MAX,
            stale: FxHashSet::default(),
            transitions: FxHashMap::default(),
            last_update: None,
            cuts: [0; 6],
            cut_lines: 0,
            cut_logged: None,
            first_shown: FxHashMap::default(),
            grounds: FxHashMap::default(),
            grounds_peak: 0,
            grounds_kept: 0,
            solid: Vec::new(),
            frontier: FxHashSet::default(),
            cells_reach: None,
            band: FxHashSet::default(),
            band_rule: None,
            settled_plan: None,
            pick_settings: None,
            pick_pending: None,
            drop_cover: [0; 2],
            drop_uncovered: Vec::new(),
            drop_logged: None,
            hidden: false,
            left_at: FxHashMap::default(),
            frontier_above: FxHashSet::default(),
            hold_times: std::sync::Mutex::new((FxHashMap::default(), FxHashSet::default())),
            hold_cap: MERGE_HOLD_MAX,
            masked: FxHashMap::default(),
            mask_pass: std::sync::Mutex::new(FxHashMap::default()),
            mask_area: std::sync::atomic::AtomicU64::new(0),
            masked_moving: false,
            masked_log: (None, 0, 0),
            masked_force: false,
            frontier_above_fresh: false,
            merge_mb: Vec::new(),
            merge_spans: Vec::new(),
            merge_since: None,
            merge_stretch: (0, 0.0, 0),
            covered_since: FxHashMap::default(),
            drop_gone: FxHashSet::default(),
            drop_gone_prev: FxHashSet::default(),
            refused_at: FxHashMap::default(),
            freed_shown: FxHashMap::default(),
            cover_held: FxHashMap::default(),
            room_freed_at: FxHashMap::default(),
            dropped_lines: (0, None),
            drop_covering: FxHashSet::default(),
            drop_kept: FxHashSet::default(),
            drop_ever: FxHashSet::default(),
            merge_wait: FxHashMap::default(),
            merge_held_ms: Vec::new(),
            merge_outside: Vec::new(),
            drop_counts: [0; 6],
            cut_kinds: [0; 4],
            rule_range: (f64::MAX, 0.0),
            pick_outside: 0.0,
            pick_unmade: 0.0,
            held_logged: None,
            recorder: replay::Recorder::open(),
            cover_flags: CoverFlags::now(),
            cover_now: Instant::now(),
        }
    }

    /// `ToClient::LodColumns`: tiles with those columns are made again. `part`: a later part of
    /// a whole list (chiacraft, lod-ab 11-28), every tile already made again by its first.
    /// chiacraft (lod-ab fb1): dimension `dim` is (or isn't) an imported world (`IMPORTED_DIMS`); on
    /// a change every tile is made again, as its far forest differs.
    pub fn set_imported(&mut self, dim: u32, grid: Vec<u8>) {
        self.import_sites = None;
        let on = !grid.is_empty();
        self.import_grid = on.then(|| {
            let decode = move || {
                let far = FarTerrain::read(content(), &grid);
                if far.is_none() {
                    log::warn!("lod: invalid or oversized imported grid for dimension {dim}");
                }
                far
            };
            (dim, Arc::new(ImportGrid::new(Box::new(decode))))
        });
        if dim >= 64 {
            return;
        }
        let bit = 1u64 << dim;
        let old = IMPORTED_DIMS.load(std::sync::atomic::Ordering::Relaxed);
        let new = if on { old | bit } else { old & !bit };
        if new != old {
            IMPORTED_DIMS.store(new, std::sync::atomic::Ordering::Relaxed);
        }
        // chiacraft (cube-ground, 12-08): known only after the imported bit is set, so the terrain
        // thread never sees "known, not imported" in an imported world (`core:import_wait_ms`).
        IMPORT_KNOWN.fetch_or(bit, std::sync::atomic::Ordering::Relaxed);
        if new == old && !on {
            return;
        }
        self.import_wait = (on && !(self.columns_dim == dim && self.columns_seen)).then(|| (dim, Instant::now()));
        if self.import_wait.is_some() {
            log::info!("lod: dimension {dim} is imported and its saved columns have not come: far land held till they do");
        }
        log::info!(
            "lod: dimension {dim} {} an imported world: far forests {}",
            if on { "is" } else { "is not" },
            if on { "left out" } else { "drawn" }
        );
        self.stale.extend(self.ready.keys().copied());
        self.stale.extend(self.pending.iter().copied());
        self.column_stale.clear();
        if !self.stale.is_empty() {
            self.dirty = true;
        }
    }

    fn grid_for(&self, dim: u32) -> Option<Arc<ImportGrid>> {
        self.import_grid.as_ref().filter(|(d, _)| *d == dim).map(|(_, grid)| grid.clone())
    }

    /// chiacraft (far-trees-past-import, 12-10): the far tree jobs' view of the import
    /// (`ImportSites`: the saved columns, read-only, and the regions on their way), made again when
    /// either changed. None outside an imported world, with `core:far_trees_past_import` off, till the
    /// server's list of regions has come, or before this dimension's columns are known: no tree of
    /// ours then (`forest::Forest::instances`).
    fn import_sites(&mut self) -> Option<Arc<ImportSites>> {
        if !imported(self.dim) || !far_trees_past_import() || import_regions(self.dim).is_none() || self.columns_dim != self.dim {
            self.import_sites = None;
            return None;
        }
        let pending = self.import_pending_dim == self.dim;
        let from = (self.dim, self.columns_version, pending, if pending { self.import_pending.len() } else { 0 });
        if let Some((was, sites)) = &self.import_sites
            && *was == from
        {
            return Some(sites.clone());
        }
        let sites = Arc::new(ImportSites {
            columns: self.columns.clone(),
            grid: self.grid_for(self.dim),
            pending: if pending { self.import_pending.clone() } else { FxHashSet::default() },
        });
        self.import_sites = Some((from, sites.clone()));
        Some(sites)
    }

    /// chiacraft (import-hold, 12-08): the server's word on dimension `dim`'s saved index regions
    /// (`ToClient::LodRegions`): `pending` on their way (a whole list begun), `done` sent with no
    /// columns (their columns, when they have some, say so themselves: `set_columns`).
    pub fn set_regions(&mut self, dim: u32, pending: &[(i32, i32)], done: &[(i32, i32)]) {
        // chiacraft (import-edge-guess): the whole list kept, for the terrain thread. The server
        // names a region `done` only after listing it `pending` (one sweep's list, mod.rs), but
        // both are kept: a region the client heard of only as done is the import's too.
        if !pending.is_empty() || !done.is_empty() {
            let mut g = IMPORT_REGIONS.lock().unwrap_or_else(|e| e.into_inner());
            let old = g
                .as_ref()
                .filter(|(d, _)| *d == dim)
                .map(|(_, r)| r.clone());
            let mut set = old.as_deref().cloned().unwrap_or_default();
            set.extend(pending.iter().chain(done).map(|&(x, z)| IVec2::new(x, z)));
            // chiacraft (far-trees-past-import, 12-10): a list new or grown changes where our far
            // trees stand (`forest::Forest::instances`): the tiles made before it are made again.
            let grown = old.as_ref().is_none_or(|o| o.len() != set.len());
            *g = Some((dim, std::sync::Arc::new(set)));
            drop(g);
            if grown && dim == self.dim && imported(dim) && far_trees_past_import() {
                self.stale.extend(self.ready.keys().copied());
                self.stale.extend(self.pending.iter().copied());
                self.column_stale.clear();
                if !self.stale.is_empty() {
                    self.dirty = true;
                }
            }
        }
        if !pending.is_empty() {
            if dim != self.import_pending_dim {
                self.import_pending.clear();
                self.standins.clear();
                self.import_pending_dim = dim;
            }
            if self.import_pending.is_empty() {
                self.import_probe = ImportHoldProbe { since: Some(Instant::now()), ..ImportHoldProbe::default() };
            }
            self.import_pending
                .extend(pending.iter().map(|&(x, z)| IVec2::new(x, z)));
            self.import_probe.regions += pending.len();
        }
        if dim == self.import_pending_dim {
            for &(x, z) in done {
                self.import_region_in(IVec2::new(x, z));
            }
        }
    }

    /// chiacraft (region-landing, 12-12): a message's last slice taken from the intake thread (`core:lod_column_intake`,
    /// on by default, so `Client::take_lod_columns`' own line never showed: tfRL1 had none): its first region, its
    /// ring round the camera, and against the list's start when it came, went to the thread and was taken in.
    fn region_in_probe(&mut self, dim: u32, regions: &[IVec2], columns: usize) {
        let Some((came, sent, ahead)) = self.intake_sent.pop_front() else { return };
        let (Some(since), Some(&r)) = (self.import_list_since(dim), regions.first()) else { return };
        let at = self.wanted_at.map_or(IVec2::ZERO, |v| {
            IVec2::new(v.pos.x.floor() as i32, v.pos.z.floor() as i32).div_euclid(IVec2::splat(IMPORT_REGION_BLOCKS))
        });
        let d = r - at;
        let ms = |a: Instant, b: Instant| b.saturating_duration_since(a).as_secs_f64() * 1000.0;
        log::debug!(
            target: "load",
            "lod region in {} {}: ring {}, +{:.0} ms after the list, came +{:.0}, to the thread +{:.0}, on the thread and waiting {:.0} ms ({ahead} messages ahead of it there), {} columns in its last slice, {} regions; {} messages behind it",
            r.x,
            r.y,
            d.x.abs().max(d.y.abs()),
            ms(since, Instant::now()),
            ms(since, came),
            ms(since, sent),
            ms(sent, Instant::now()),
            columns,
            regions.len(),
            self.intake_sent.len()
        );
    }

    /// chiacraft (region-landing, 12-12): when the whole list now on its way to dimension `dim` was named
    /// (`set_regions`), while some of its regions are still to come.
    pub fn import_list_since(&self, dim: u32) -> Option<Instant> {
        (dim == self.import_pending_dim && !self.import_pending.is_empty())
            .then_some(self.import_probe.since)
            .flatten()
    }

    /// chiacraft (import-hold): region `r` is in; the probe logged when the last one is.
    fn import_region_in(&mut self, r: IVec2) {
        if !self.import_pending.remove(&r) {
            return;
        }
        self.dirty = true;
        // chiacraft (far-trees-past-import, 12-10): its block columns with no saved column are ours
        // now (`ImportSites`): the tiles whose trees reach into it (a pad round each, as
        // `ImportSites::sig`) are made again.
        if imported(self.dim) && far_trees_past_import() && self.import_pending_dim == self.dim {
            let (lo, hi) = (r * IMPORT_REGION_BLOCKS, r * IMPORT_REGION_BLOCKS + IMPORT_REGION_BLOCKS - 1);
            let meets = |key: &TileKey| {
                let pad = key.size().max(256);
                let (a, b) = (key.origin() - pad, key.origin() + key.size() - 1 + pad);
                a.x <= hi.x && b.x >= lo.x && a.y <= hi.y && b.y >= lo.y
            };
            let near: Vec<TileKey> = self.ready.keys().chain(self.pending.iter()).copied().filter(meets).collect();
            for k in &near {
                self.column_stale.remove(k);
            }
            // chiacraft (rf1 D, `core:lod_list_remake_hold`): in a whole list, held with the rest and made
            // again once (each region in marked them again: a tile near many, once a region).
            if list_remake_hold() && self.list_open {
                for key in near {
                    self.list_hold(key);
                }
            } else {
                self.stale.extend(near);
            }
        }
        // chiacraft (rf1 hole fix, 12-11): a formula stand-in whose regions have all landed is made again now,
        // once, not held by D to the list's end (RF1on2's 5.3 s stand-in).
        let landed: Vec<TileKey> = self
            .standins
            .iter()
            .filter(|(_, s)| s.landed.is_none())
            .map(|(&k, _)| k)
            .filter(|&k| !self.import_region_pending(k))
            .collect();
        let now = Instant::now();
        for key in landed {
            if let Some(s) = self.standins.get_mut(&key) {
                s.landed = Some(now);
            }
            self.list_holds.remove(&key);
            if self.ready.contains_key(&key) || self.pending.contains(&key) {
                self.churn[3] += u32::from(self.stale.insert(key));
            } else {
                self.standins.remove(&key);
            }
        }
        if self.import_pending.is_empty() {
            let p = &self.import_probe;
            log::info!(
                "lod: import hold: {} regions in after {:.1} s; {} tiles held for them, {} asked when theirs came, {} past the limit ({} ms), longest {} ms; {} made at once with nothing drawn there (formula stand-ins, swapped as their regions landed), {} group-frames drawn by a coarser tile for a held child",
                p.regions,
                p.since.map_or(0.0, |t| t.elapsed().as_secs_f64()),
                p.held,
                p.released,
                p.timed_out,
                import_hold_ms(),
                p.longest_ms,
                p.holes_made,
                HELD_FALLBACKS.swap(0, std::sync::atomic::Ordering::Relaxed)
            );
            self.import_held.clear();
            self.import_wake = None;
        }
    }

    /// chiacraft (import-hold, 12-09): a whole message of saved columns taken (`Client` `lod_inbox`,
    /// its last slice): the regions they are of are in. Marked per slice before, a region was "in"
    /// with its first slice and a tile asked then had formula land over the rest (tfallL0's posts,
    /// "0 tiles held").
    pub fn import_columns_in(&mut self, dim: u32, cols: &[crate::server::lod_tops::LodColumn]) {
        if dim == self.import_pending_dim && !self.import_pending.is_empty() {
            let mut last = None;
            for col in cols {
                let r = IVec2::new(col.x, col.z).div_euclid(IVec2::splat(IMPORT_REGION_BLOCKS));
                if last != Some(r) {
                    last = Some(r);
                    self.import_region_in(r);
                }
            }
        }
        self.list_maybe_done(dim);
    }

    /// chiacraft (rf1 D): a message of saved columns taken whole: the whole list is done when no region
    /// of it is still on its way (a message a region: `list_done` after each let every hold go per region).
    fn list_maybe_done(&mut self, dim: u32) {
        if dim != self.import_pending_dim || self.import_pending.is_empty() {
            self.list_done();
        }
    }

    /// chiacraft (rf1, `core:lod_column_intake`): `import_columns_in` with the regions worked out on the
    /// intake thread.
    fn import_regions_in(&mut self, dim: u32, regions: &[IVec2]) {
        if dim == self.import_pending_dim && !self.import_pending.is_empty() {
            for &r in regions {
                self.import_region_in(r);
            }
        }
        self.list_maybe_done(dim);
    }

    /// chiacraft (import-hold): whether tile `key`'s columns (with its sampling border) reach into
    /// an imported region still on its way.
    /// chiacraft (rf1 hole fix, 12-11): whether last frame's picture has land over tile `key`'s place: the
    /// tile, a coarser tile over it, or shown tiles under it (two levels down) covering it all. The import
    /// hold waits only where this is so: never with the sky showing through.
    fn drawn_over(&self, key: TileKey) -> bool {
        fn below(shown: &FxHashSet<TileKey>, k: TileKey, depth: u32) -> bool {
            k.level > 0 && depth > 0 && k.children().iter().all(|&c| shown.contains(&c) || below(shown, c, depth - 1))
        }
        if self.frontier.contains(&key) {
            return true;
        }
        let mut up = key;
        while up.level < MAX_LEVEL {
            up = up.parent();
            if self.frontier.contains(&up) {
                return true;
            }
        }
        below(&self.frontier, key, 2)
    }

    /// While a nearby root is absent, its immediate child can fill the gap
    /// sooner. Only prioritize tiles already requested for this view.
    fn missing_near_cover(&self, key: TileKey, at: DVec2) -> bool {
        key.level > 0
            && (key.level == self.max_level || key.level + 1 == self.max_level)
            && key.distance(at).0 <= NEAR_LANE_REACH
            && !self.ready.contains_key(&key)
            && (key.level == self.max_level || !self.ready.contains_key(&key.parent()))
            && !self.drawn_over(key)
    }

    /// chiacraft (rf1 hole fix): whether tile `key`, or one under it, waits for its imported region
    /// (`import_held`): not being made, so a group missing it must not be kept drawn without it (`cover`).
    fn held_under(&self, key: TileKey) -> bool {
        if self.import_held.is_empty() {
            return false;
        }
        self.import_held.contains_key(&key)
            || self.import_held.keys().any(|&h| {
                if h.level >= key.level {
                    return false;
                }
                let mut up = h;
                while up.level < key.level {
                    up = up.parent();
                }
                up == key
            })
    }

    /// chiacraft (rf1 hole fix): tile `key` uploaded: a formula stand-in's first showing, or its real land
    /// after its regions landed (how long the stand-in showed and how long after its regions it was
    /// swapped go to the `lod import stand-ins` line, written once none is left).
    fn standin_uploaded(&mut self, key: TileKey) {
        let Some(s) = self.standins.get_mut(&key) else { return };
        if !s.swap_asked {
            s.shown.get_or_insert_with(Instant::now);
            return;
        }
        let s = self.standins.remove(&key).expect("present");
        let now = Instant::now();
        let ms = |d: Duration| d.as_millis().min(u32::MAX as u128) as u32;
        self.standin_shown_ms.push(ms(now - s.shown.unwrap_or(s.asked)));
        self.standin_swap_ms.push(ms(now - s.landed.unwrap_or(now)));
        if self.standins.is_empty() {
            self.standins_log();
        }
    }

    /// chiacraft (rf1 hole fix): once every region is in, a stand-in whose regions landed 10 s ago and whose
    /// real land never came (it left the view, or was dropped) is no longer followed; the line is written
    /// when none is left.
    fn standins_tick(&mut self) {
        if self.standins.is_empty() || !self.import_pending.is_empty() {
            return;
        }
        let before = self.standins.len();
        self.standins
            .retain(|_, s| s.landed.is_none_or(|t| t.elapsed() < Duration::from_secs(10)));
        self.standins_gone += before - self.standins.len();
        if self.standins.is_empty() {
            self.standins_log();
        }
    }

    /// chiacraft (rf1 hole fix): the formula stand-ins since the last line: how many, how long they showed
    /// (median, p90, longest) and how long after their regions landed their real land showed.
    fn standins_log(&mut self) {
        let (mut shown, mut swap) = (std::mem::take(&mut self.standin_shown_ms), std::mem::take(&mut self.standin_swap_ms));
        let gone = std::mem::take(&mut self.standins_gone);
        if shown.is_empty() {
            if gone > 0 {
                log::info!("lod import stand-ins: {gone} formula stand-ins left the view before their real land came");
            }
            return;
        }
        shown.sort_unstable();
        swap.sort_unstable();
        let q = |v: &[u32], f: f64| v[((v.len() - 1) as f64 * f).round() as usize];
        log::info!(
            "lod import stand-ins: {} far tiles shown from the formula over regions on their way: shown median {} ms, p90 {} ms, longest {} ms; real land shown after its regions landed: median {} ms, longest {} ms; {gone} left the view before it came",
            shown.len(),
            q(&shown, 0.5),
            q(&shown, 0.9),
            q(&shown, 1.0),
            q(&swap, 0.5),
            q(&swap, 1.0)
        );
    }

    fn import_region_pending(&self, key: TileKey) -> bool {
        let margin = sample_margin(key.level, self.terrain.as_deref().map_or(1, |t| t.detail_margin)).max((BORDER + 1) << key.level);
        let lo = (key.origin() - margin).div_euclid(IVec2::splat(IMPORT_REGION_BLOCKS));
        let hi = (key.origin() + (key.size() + margin)).div_euclid(IVec2::splat(IMPORT_REGION_BLOCKS));
        (lo.y..=hi.y).any(|z| (lo.x..=hi.x).any(|x| self.import_pending.contains(&IVec2::new(x, z))))
    }

    pub fn set_columns(&mut self, dim: u32, all: bool, part: bool, cols: &[LodColumn]) {
        if self.columns_reset(dim, all) {
            // chiacraft (lod-ab, step 2): paged to a swap file past `core:lod_memory` MB.
            self.columns = Arc::new(saved_memory().map_or_else(SavedColumns::default, SavedColumns::paged));
        }
        // chiacraft (rf1, `core:lod_merge_versions`): the blocks made again stamped with a version past every
        // job's, so their merged cells go stale by it (`merge::changed_after`), none marked here.
        let versions = merge_versions();
        // A change left unmarked is seen by the cells' versions from now on.
        self.merged.set_versions(versions);
        let stamp = versions.then(|| {
            self.columns_version += 1;
            self.columns_version
        });
        let changed = Arc::make_mut(&mut self.columns).set_at(
            cols.iter()
                .map(|col| (IVec2::new(col.x, col.z), (col.top != u32::MAX).then_some(col))),
            stamp,
        );
        self.columns_taken(dim, all, part, !cols.is_empty(), &changed, versions);
    }

    /// chiacraft (rf1): a whole list, or another dimension, begins the saved columns again: true if so
    /// (the caller puts the new store in place).
    fn columns_reset(&mut self, dim: u32, all: bool) -> bool {
        // chiacraft (far-trees-past-import): made again from the new columns (`import_sites`).
        self.import_sites = None;
        if !(all || dim != self.columns_dim) {
            return false;
        }
        self.columns_dim = dim;
        self.columns_seen = false;
        self.merged.clear();
        self.columns_version += 1;
        self.column_stale.clear();
        // chiacraft (rf1 D, `core:lod_list_remake_hold`): a whole list begins: its tiles held (`list_hold`),
        // made again once the list has passed them, never from the nearly empty new store.
        if all && list_remake_hold() {
            self.list_open = true;
            self.list_front = None;
            let keys: Vec<TileKey> = self.ready.keys().chain(self.pending.iter()).copied().collect();
            for key in keys {
                self.list_hold(key);
            }
            return true;
        }
        // One still being made has the columns from before this, so it is made again too.
        self.stale.extend(self.ready.keys().copied());
        self.stale.extend(self.pending.iter().copied());
        true
    }

    /// chiacraft (rf1 D, 12-11, `core:lod_list_remake_hold`): tile `key` hit by a slice of a whole list:
    /// held, its old mesh shown, till `release_list_holds` lets it go (tfallTP1f1: L7 0 1 made again 133
    /// times over one list's 17 s, a make each slice, "stale by columns 442").
    fn list_hold(&mut self, key: TileKey) {
        let now = Instant::now();
        self.list_holds
            .entry(key)
            .and_modify(|(_, last)| *last = now)
            .or_insert((now, now));
    }

    /// chiacraft (rf1 D): whether the whole list being taken has passed tile `key`'s columns (with its
    /// sampling border). The server sends a whole list a region a message, nearest the players first
    /// (`regions_near`), and names them first (`ToClient::LodRegions`): passed once no region the tile
    /// reaches is still on its way (`import_region_pending`). With no such word, by store block rows
    /// (a message's columns come in rows): every row before the one taken now is in.
    fn list_passed(&self, key: TileKey) -> bool {
        if self.import_pending_dim == self.columns_dim {
            // Its far trees reach further (`import_region_in`'s pad, `far-trees-past-import`): a tile let go
            // before the regions in that pad were in was held and made again as each came (tfallRF1on1: L6 3 1
            // made 13 times over the list). Let go the first time once its own regions are in (its real land
            // early, not the first mesh held for the whole pad); made again after that, once the pad's are.
            if self.list_remakes.contains_key(&key) && imported(self.dim) && far_trees_past_import() {
                let pad = key.size().max(256);
                let r = IVec2::splat(IMPORT_REGION_BLOCKS);
                let (lo, hi) = ((key.origin() - pad).div_euclid(r), (key.origin() + (key.size() - 1 + pad)).div_euclid(r));
                if (lo.y..=hi.y).any(|z| (lo.x..=hi.x).any(|x| self.import_pending.contains(&IVec2::new(x, z)))) {
                    return false;
                }
            }
            return !self.import_region_pending(key);
        }
        let side = crate::server::lod_store::BLOCK_SIDE;
        let margin = sample_margin(key.level, self.terrain.as_deref().map_or(1, |t| t.detail_margin));
        let z1 = key.origin().y + key.size() + margin;
        self.list_front
            .is_some_and(|f| z1.div_euclid(side) < f.div_euclid(side))
    }

    /// chiacraft (rf1 D, `core:lod_list_remake_hold`): held tiles made again (marked stale, once) when the
    /// list is done, or, once the list has passed their columns (`list_passed`), after `LIST_QUIET` with no
    /// new hit or `LIST_CAP` after the first. Each frame, before the pick asks.
    fn release_list_holds(&mut self) {
        self.standins_tick();
        if self.list_holds.is_empty() {
            return;
        }
        let now = Instant::now();
        let open = self.list_open;
        let go: Vec<TileKey> = self
            .list_holds
            .iter()
            .filter(|&(&k, &(first, last))| {
                !open
                    || now - first >= LIST_LONG
                    || self.list_passed(k) && (now - last >= LIST_QUIET || now - first >= LIST_CAP)
            })
            .map(|(&k, _)| k)
            .collect();
        for key in go {
            self.list_holds.remove(&key);
            if self.ready.contains_key(&key) || self.pending.contains(&key) {
                self.list_mark(key);
            }
        }
        if !self.stale.is_empty() {
            self.dirty = true;
        }
    }

    /// chiacraft (rf1 D): tile `key` marked stale by a whole list's columns, counted per tile for the
    /// `lod list remakes` line (both ways, the key on or off).
    fn list_mark(&mut self, key: TileKey) {
        if self.stale.insert(key) {
            self.churn[3] += 1;
            *self.list_remakes.entry(key).or_default() += 1;
        }
    }

    /// chiacraft (rf1 D): a message of saved columns taken whole: a list open ends (its holds all go next
    /// frame) and its remakes per tile are logged.
    fn list_done(&mut self) {
        if !self.list_open && self.list_remakes.is_empty() {
            return;
        }
        self.list_open = false;
        self.list_front = None;
        if self.list_remakes.is_empty() {
            return;
        }
        let remakes = std::mem::take(&mut self.list_remakes);
        let total: u32 = remakes.values().sum();
        let (most, n) = remakes
            .iter()
            .max_by_key(|&(k, &n)| (n, k.level))
            .map(|(&k, &n)| (k, n))
            .expect("not empty");
        log::info!(
            "lod list remakes: {} tiles made again {total} times over the list, most {n} for one tile (L{} {} {}), {} held now ({})",
            remakes.len(),
            most.level,
            most.x,
            most.z,
            self.list_holds.len(),
            if list_remake_hold() { "held" } else { "not held" }
        );
    }

    /// chiacraft (rf1): after a slice's columns went into the store, `changed` those that changed: the
    /// cells over them (by marks, or by the blocks' versions with `versions`) and the tiles over them.
    fn columns_taken(&mut self, dim: u32, all: bool, part: bool, any: bool, changed: &[IVec2], versions: bool) {
        let all = all || part && dim == self.columns_dim;
        if any {
            self.columns_seen = true;
            if let Some((_, since)) = self.import_wait.take_if(|(d, _)| *d == dim) {
                log::info!("lod: dimension {dim}'s saved columns came after {:.1} s: far land shown", since.elapsed().as_secs_f64());
                self.dirty = true;
            }
        }
        let settle = column_settle().is_some();
        let now = Instant::now();
        for &p in changed {
            let (x, z) = (p.x, p.y);
            self.columns_version += 1;
            if !all && !versions {
                self.merged.forget(x, z, self.columns_version, MAX_LEVEL);
            }
            if all || self.ready.is_empty() && self.pending.is_empty() {
                continue;
            }
            for level in 0..=MAX_LEVEL {
                let side = (CELLS as i64) << level;
                let border = i64::from(sample_margin(level, self.terrain.as_deref().map_or(1, |t| t.detail_margin)));
                let range = |p: i32| (p as i64 - border).div_euclid(side) as i32..=(p as i64 + border).div_euclid(side) as i32;
                for z in range(z) {
                    for x in range(x) {
                        let key = TileKey { level, x, z };
                        if self.ready.contains_key(&key) || self.pending.contains(&key) {
                            self.churn[3] += u32::from(self.stale.insert(key));
                            if settle {
                                self.column_mark(key, now);
                            }
                        }
                    }
                }
            }
        }
        if !self.stale.is_empty() {
            self.dirty = true;
        }
    }

    /// chiacraft (column settle, `column_settle`): a tile marked stale by saved columns: when it was first and
    /// last marked since it was last asked. One being made is marked too: its job has the old columns, and asked
    /// again the moment it landed it was L6 (3,1)'s loop (tfallTP1sA/sB); once in, it waits like any made tile.
    fn column_mark(&mut self, key: TileKey, now: Instant) {
        if !self.ready.contains_key(&key) && !self.pending.contains(&key) {
            return;
        }
        let m = self
            .column_stale
            .entry(key)
            .or_insert(ColumnMark { first: now, last: now, marks: 0, waited: false });
        m.last = now;
        m.marks += 1;
    }

    /// chiacraft (F2): whether saved columns go through the intake thread this session: the key as first read,
    /// kept till the session ends.
    pub fn column_intake(&mut self) -> bool {
        self.intake_latched(column_intake)
    }

    fn intake_latched(&mut self, read: impl FnOnce() -> bool) -> bool {
        *self.intake_on.get_or_insert_with(read)
    }

    /// chiacraft (rf1, 12-11, `core:lod_column_intake`): a message of saved columns for the intake thread
    /// (`intake`), which makes the store; `intake_take` brings its work in.
    pub fn intake_send(&mut self, dim: u32, all: bool, part: bool, cols: Vec<LodColumn>, came: Instant) {
        if self.intake.is_none() {
            self.intake = intake::Intake::new(IMPORT_REGION_BLOCKS, saved_memory());
        }
        match &mut self.intake {
            Some(i) => {
                self.intake_sent.push_back((came, Instant::now(), self.intake_sent.len()));
                i.send(intake::Message { dim, all, part, cols });
            }
            // No thread: on the frame, as before (a whole message at once).
            None => {
                self.set_columns(dim, all, part, &cols);
                self.import_columns_in(dim, &cols);
            }
        }
    }

    /// chiacraft (rf1, `core:lod_column_intake`): messages still being taken in on the intake thread.
    pub fn intake_busy(&self) -> bool {
        self.intake.as_ref().is_some_and(intake::Intake::busy)
    }

    /// chiacraft (rf1, `core:lod_column_intake`): what the intake thread made, taken for at most `budget`:
    /// its store copy swapped in, the blocks it made stamped, the bookkeeping of each slice in order.
    /// The columns and first slices taken.
    pub fn intake_take(&mut self, budget: Duration) -> (usize, usize) {
        let t = Instant::now();
        let (mut columns, mut firsts) = (0, 0);
        while t.elapsed() < budget {
            let Some(done) = self.intake.as_mut().and_then(intake::Intake::take) else { break };
            let versions = merge_versions();
            self.merged.set_versions(versions);
            for slice in &done.slices {
                // The thread began its store again on this slice; so does the bookkeeping.
                self.columns_reset(slice.dim, slice.first && (slice.all || slice.reset));
                let (all, part) = if slice.first { (slice.all, slice.part) } else { (false, true) };
                self.columns_taken(slice.dim, all, part, slice.columns > 0, &slice.changed, versions);
                if (!slice.first || slice.part && !slice.all)
                    && let Some((lo, hi)) = slice.area
                {
                    self.columns_area_changed(lo, hi);
                }
                columns += slice.columns;
                firsts += usize::from(slice.first);
            }
            // Stamped before any job has this copy: a job's columns version is past every block in it.
            self.columns_version += 1;
            let blocks: Vec<IVec2> = done.slices.iter().flat_map(|s| s.blocks.iter().copied()).collect();
            done.store.stamp(&blocks, self.columns_version);
            self.columns = done.store;
            for slice in done.slices {
                if let Some(regions) = slice.regions {
                    self.region_in_probe(slice.dim, &regions, slice.columns);
                    self.import_regions_in(slice.dim, &regions);
                }
            }
        }
        (columns, firsts)
    }

    /// chiacraft (join-speed, 12-03): a later slice of a whole list of saved columns
    /// (`Client::take_lod_columns`) was added after other frames: the merged cells are made again
    /// and the tiles over its area (`lo..=hi`, block columns) that were made or asked since are
    /// made again. In one frame, as all parts came before, no tile was made in between.
    /// chiacraft (v64-speed): only the merged cells over the area are made again; all of them
    /// cleared at each slice freed ~1 GB at view 64 (an 842 ms frame in flight).
    pub fn columns_area_changed(&mut self, lo: IVec2, hi: IVec2) {
        self.columns_version += 1;
        // chiacraft (rf1, `core:lod_merge_versions`): the blocks carry their change (`set_columns`'s stamp).
        if merge_versions() {
            self.merged.set_versions(true);
        } else {
            self.merged
                .forget_area(lo, hi, self.columns_version, MAX_LEVEL);
        }
        if self.ready.is_empty() && self.pending.is_empty() {
            return;
        }
        let detail_margin = self.terrain.as_deref().map_or(1, |t| t.detail_margin);
        let hit = |key: &TileKey| {
            let side = (CELLS as i64) << key.level;
            let border = i64::from(sample_margin(key.level, detail_margin));
            let (x0, z0) = (key.x as i64 * side - border, key.z as i64 * side - border);
            let (x1, z1) = (x0 + side + 2 * border, z0 + side + 2 * border);
            (lo.x as i64) < x1 && (hi.x as i64) >= x0 && (lo.y as i64) < z1 && (hi.y as i64) >= z0
        };
        let keys: Vec<TileKey> = self
            .ready
            .keys()
            .chain(self.pending.iter())
            .filter(|k| hit(k))
            .copied()
            .collect();
        // chiacraft (rf1 D, `core:lod_list_remake_hold`): held, not marked: made again once, after the list
        // passed them (`release_list_holds`). Off: marked each slice, as before.
        let hold = list_remake_hold();
        let settle = column_settle().is_some();
        let now = Instant::now();
        if hold {
            self.list_open = true;
            self.list_front = Some(self.list_front.map_or(hi.y, |f| f.max(hi.y)));
        }
        for key in keys {
            if hold {
                self.list_hold(key);
            } else {
                self.list_mark(key);
                if settle {
                    self.column_mark(key, now);
                }
            }
        }
        if !self.stale.is_empty() {
            self.dirty = true;
        }
    }

    pub(super) fn set_edits(&mut self, dim: u32, all: bool, edits: &[crate::server::area::AreaFill]) {
        let reset = all || dim != self.edits_dim;
        let detail_margin = self.terrain.as_deref().map_or(1, |t| t.detail_margin);
        // chiacraft: the whole list again (the server sends it with every teleport) remakes only
        // the tiles an added or gone edit meets, not every tile (lu26: ~620 tiles each pose).
        let changed: Vec<crate::server::area::AreaFill> = if all && dim == self.edits_dim {
            let c = content();
            let mut old: Vec<String> = self.edits.iter().map(|e| e.spec(c)).collect();
            let mut new: Vec<String> = edits.iter().map(|e| e.spec(c)).collect();
            old.sort_unstable();
            new.sort_unstable();
            let only = |a: &[String], b: &[String]| {
                a.iter()
                    .filter(|s| b.binary_search(s).is_err())
                    .cloned()
                    .collect::<FxHashSet<String>>()
            };
            let (gone, added) = (only(&old, &new), only(&new, &old));
            self.edits
                .iter()
                .filter(|e| gone.contains(&e.spec(c)))
                .chain(edits.iter().filter(|e| added.contains(&e.spec(c))))
                .cloned()
                .collect()
        } else {
            edits.to_vec()
        };
        let whole = reset && !(all && dim == self.edits_dim);
        let affected = self
            .ready
            .keys()
            .chain(&self.pending)
            .copied()
            .filter(|&key| {
                whole
                    || changed
                        .iter()
                        .any(|edit| tile_meets_edit(key, edit, detail_margin))
            });
        let affected: Vec<TileKey> = affected.collect();
        for k in &affected {
            self.column_stale.remove(k);
        }
        let before = self.stale.len();
        self.stale.extend(affected);
        self.churn[9] += (self.stale.len() - before) as u32;
        self.dirty |= !self.stale.is_empty();
        if reset {
            self.edits = Arc::default();
            self.edits_dim = dim;
        }
        Arc::make_mut(&mut self.edits).extend_from_slice(edits);
    }

    pub fn reload(&mut self) {
        self.save_view();
        self.dim = u32::MAX;
    }

    /// chiacraft (memory-leaks, 12-06): `asked` (every key ever asked, for the churn log's new / again
    /// counts) and `made_cells` (each asked tile's cell form) only grew, a key a tile for the whole
    /// session (light-memory study); `made_cells` was also scanned whole each time the cubes' reach
    /// moved. Every 10 s: `asked` keeps the keys within twice the far view of the camera (one further
    /// out counts as new again if asked), `made_cells` the keys still shown, in flight or arriving
    /// (the only ones it is read for).
    fn trim_asked(&mut self) {
        if self.trimmed_at.is_some_and(|t| t.elapsed().as_secs() < 10) {
            return;
        }
        self.trimmed_at = Some(Instant::now());
        if let Some(view) = self.wanted_at {
            let p = glam::DVec2::new(view.pos.x, view.pos.z);
            let keep = 2.0 * f64::from(view.reach.max(1)) + f64::from(TileKey { level: self.max_level, x: 0, z: 0 }.size());
            self.asked.retain(|k| k.distance(p).0 <= keep);
        }
        let arriving: FxHashSet<TileKey> = self
            .inbox
            .iter()
            .map(|r| match r {
                Ok(BuiltTile::Meshed(m)) => m.key,
                Ok(BuiltTile::Dropped(k)) | Ok(BuiltTile::Far(k, ..)) | Err(k) => *k,
            })
            .collect();
        self.made_cells
            .retain(|k, _| self.ready.contains_key(k) || self.pending.contains(k) || arriving.contains(k));
    }

    pub(super) fn save_view(&self) {
        let (Some(terrain), Some(view)) = (&self.terrain, self.wanted_at) else { return };
        if self.dim == u32::MAX {
            return;
        }
        let mut ordinary: Vec<_> = self
            .remembered
            .keys()
            .filter_map(|&key| self.ready.get(&key).filter(|t| !t.far).map(|t| (key, t.y)))
            .collect();
        if ordinary.is_empty() {
            return;
        }
        let pos = glam::DVec2::new(view.pos.x, view.pos.z);
        ordinary.sort_unstable_by_key(|(key, _)| (key.distance(pos).0.to_bits(), std::cmp::Reverse(key.level), *key));
        // Saving while the lens is still held must keep its hints too.
        let lens = self.zoom_only.iter().filter_map(|&key| {
            let t = self.ready.get(&key)?;
            (!t.far && !self.remembered.contains_key(&key)).then_some((key, t.y))
        });
        let previous = self
            .cached_heights
            .iter()
            .filter(|(key, _)| !(self.remembered.contains_key(key) || self.zoom_only.contains(key)) || !self.ready.contains_key(key))
            .map(|(&key, &y)| (key, y));
        cache::write_heights(&self.cache_dir, self.dim, self.seed, terrain.signature, ordinary.into_iter().chain(lens).chain(previous));
    }

    pub(super) fn weather_sample(&self, dim: u32, cell: IVec2) -> Option<(u16, i16)> {
        if self.columns_dim != dim {
            return None;
        }
        self.columns.weather_sample(cell)
    }

    pub fn columns_len(&self) -> usize {
        self.columns.len()
    }

    /// Tiles asked for and not back yet.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    pub(super) fn ready_for_entry(&self, dim: u32, seed: u64) -> bool {
        Self::distance() == 0
            || (self.dim, self.seed) == (dim, seed)
                && (self.terrain.is_none()
                    || self.hidden
                    || self.wanted_at.is_some() && self.wanted.iter().all(|key| self.ready.contains_key(key)))
    }

    /// Distance in blocks it reaches (`core:lod_distance` cubes), 0 when off.
    pub fn distance() -> i32 {
        let c = content();
        c.game
            .catalog
            .ids(ek::CONFIG)
            .get("core:lod_distance")
            .map_or(0, |&id| config::get(id) as i32)
            * 16
    }

    /// Picks, asks for and hands the renderer this frame's tiles. `view`: the view radius in
    /// cubes (inside it the real cubes are drawn).
    /// chiacraft (lod-ab, 11-28): the far forests turn with the biome colours (the seasons, base's
    /// Minecraft colours). When the client's table changes (`ClientWorld::biome_tints`), the
    /// atlases are baked again in the background with it and written into the same textures, a
    /// few a frame, so the tiles' records keep their texture indices. Upstream baked the content's
    /// registered colours once.
    fn forest_colors(
        &mut self,
        gpu: &mut dyn weft_render::Backend,
        render: &mut super::world_render::WorldRenderer,
        world: &super::world::ClientWorld,
        c: &crate::content::Content,
    ) {
        const FOREST_WRITES: usize = 16;
        if let Some((rx, started)) = &self.rebaking
            && let Ok(images) = rx.try_recv()
        {
            log::debug!(target: "load", "distant forest: {} atlases baked again in {:.0} ms (colours moved {})", images.len(), started.elapsed().as_secs_f64() * 1e3, self.rebake_moved);
            self.refill = images.into_iter().enumerate().collect();
            self.rebaking = None;
        }
        for _ in 0..FOREST_WRITES {
            let Some((i, mips)) = self.refill.pop_front() else { break };
            render.refill_forest(gpu, i, &mips);
        }
        let Some(terrain) = &self.terrain else { return };
        if self.baking.is_some() || self.rebaking.is_some() || !self.refill.is_empty() {
            return;
        }
        let tints = forest::TintTable { table: world.biome_tints(), kinds: c.tint_kinds.len() };
        // chiacraft (far-trees-past-import, 12-10, `core:forest_rebake_step`): only a visible move since
        // the last bake, in a colour an atlas takes, bakes again; the table it is held against stays the
        // baked one, so slow drift adds up. Before, any change rebaked every atlas: in an imported world
        // the table is told every second (base's snow line), 506 atlases baked each time (ftr, 12-10).
        let moved = self
            .forest_tints
            .as_ref()
            .map_or(u32::MAX, |old| old.moved(&tints, terrain.forest.tint_kinds()));
        if moved >= forest_rebake_step().max(1) {
            self.rebake_moved = moved;
            self.rebaking = Some((terrain.forest.rebake(tints.clone()), Instant::now()));
            self.forest_tints = Some(tints);
        }
    }

    pub fn update(
        &mut self,
        gpu: &mut dyn weft_render::Backend,
        render: &mut super::world_render::WorldRenderer,
        world: &mut super::world::ClientWorld,
        textures: &super::textures::GameTextures,
        seed: u64,
        camera: &super::world_render::Camera,
        frame: &weft_render::FrameInfo,
        early: &mut weft_render::CommandList,
        far_compute: Option<weft_render::PipelineId>,
        normal_fov: f32,
        view: i32,
        upload_budget: Duration,
        animate: bool,
    ) {
        let cam = camera.pos;
        ahead::update(cam);
        // chiacraft (soft tp, 12-12): a teleport starts memsoft's fast checks.
        if soft_tp() {
            if self.soft_tp_cam.is_some_and(|p| (cam - p).length() > TP_STEP) {
                self.soft_fast_until = Some(Instant::now() + SOFT_TP_FAST);
            }
            self.soft_tp_cam = Some(cam);
        }
        // chiacraft (tp-ghost probe, 12-12, `core:hole_log`): a teleport starts `tp_probe`'s lines.
        if super::world::ClientWorld::hole_log() {
            if self.tp_cam.is_some_and(|p| (cam - p).length() > TP_STEP) {
                self.tp_at = Some(Instant::now());
                self.tp_sec = 0;
                log::info!("lod tp probe: teleport to {:.0} {:.0} {:.0}", cam.x, cam.y, cam.z);
            }
            self.tp_cam = Some(cam);
        }
        let c = content();
        let dim = world.dim;
        let reach = Self::distance();
        self.room_batched = false;
        // chiacraft (lod-ab): an update over 200 ms says so (fly_load's first took 9.5 s).
        struct Slow(std::time::Instant);
        impl Drop for Slow {
            fn drop(&mut self) {
                let ms = self.0.elapsed().as_secs_f64() * 1e3;
                if ms > 200.0 {
                    log::debug!(target: "load", "distant terrain: slow update {ms:.0} ms");
                }
            }
        }
        let _slow = Slow(std::time::Instant::now());
        // chiacraft (pack-reload, 12-10, `core:lod_pack_reload`): textures built again (a resource pack
        // on or off) make the far terrain again as a new world would: its description, forests and
        // cover read their colours, and its signature (the tile cache's key) their pixels. Before,
        // a pack that came after the far terrain was described (tfall: about half the runs, the pack
        // 0.4-5 s after the signature) left the far land in the old textures' colours all run, and
        // runs of one exe split between two signatures, so a warm run missed every cached tile.
        let textures_now = if pack_reload() { super::textures::reloads() } else { self.textures_seen };
        let world_changed = (dim, seed) != (self.dim, self.seed) || textures_now != self.textures_seen;
        if textures_now != self.textures_seen && self.dim != u32::MAX {
            log::info!(target: "load", "distant terrain: textures built again (a resource pack changed), the far land made again");
        }
        self.textures_seen = textures_now;
        if (reach != 0 && world_changed) || (reach == 0 && self.terrain.is_some()) {
            self.save_view();
            self.cached_heights.clear();
            self.heights_dirty = true;
            self.cache_misses.clear();
            self.miss_cleared = true;
            self.miss_changed.clear();
            self.memory_min_level = 0;
            self.memory_retry = None;
            self.memory_recover = None;
            self.select_share = SELECT_SHARE;
            self.soft_checked = None;
            self.soft_calm = None;
            self.soft_wait = SOFT_CLIMB;
            self.soft_lifted = None;
            self.cover_held.clear();
            self.refused_at.clear();
            self.remake_hold.clear();
            self.remake_retry.clear();
            self.remake_expired.clear();
            self.grove_due.clear();
            self.groves_next.clear();
            self.grove_wait.clear();
            self.groves_missing.clear();
            self.groves_capped.clear();
            self.bare_since.clear();
            self.freed_shown.clear();
            self.room_freed_at.clear();
            for (key, _) in self.ready.drain() {
                render.remove_lod(key);
            }
            self.pick_epoch += 1;
            self.pick_settings = None;
            self.pick_pending = None;
            self.last_needed.clear();
            self.band.clear();
            self.band_rule = None;
            render.far_lod.invalidate_description(gpu);
            self.pending.clear();
            self.asked_at.clear();
            self.slot_trace.clear();
            self.done = unbounded();
            self.inbox.clear();
            self.stale.clear();
            self.column_stale.clear();
            self.column_wake = None;
            self.wanted.clear();
            self.wanted_set.clear();
            self.alive_seen.clear();
            self.asked.clear();
            self.made_cells.clear();
            self.alive.write().clear();
            self.frontier.clear();
            self.transitions.clear();
            self.solid.clear();
            self.wanted_at = None;
            self.settled_plan = None;
            self.remembered.clear();
            self.zoom_only.clear();
            self.zooming = false;
            self.ground = None;
            self.mask.clear();
            self.masked.clear();
            render.lod_draw.clear();
            render.lod_masked.clear();
            render.lod_shadow_tiles.clear();
            render.invalidate_lod_sun();
            render.clear_forest(gpu);
        }
        let setup = crate::diag::part("lod resources");
        render.far_lod.collect(gpu);
        if reach == 0 {
            // chiacraft: no mask left behind, so `plain_fog` (world.wgsl) is vanilla's again; with
            // far terrain turned off its old half kept Distant Horizons' fog over the cubes alone.
            render.lod_half = 0;
            render.lod_fade = 0;
            self.dim = u32::MAX;
            self.terrain = None;
            self.shaping = None;
            self.baking = None;
            self.rebaking = None;
            self.refill.clear();
            self.forest_tints = None;
            world.take_changed_columns();
            return;
        }
        // chiacraft (joinclient, 12-05): the far forests' sample shapes are made in the background
        // and the terrain when they come; till then there is no far land (`terrain` None), and the
        // entry does not wait for it (`ready_for_entry`): it fills in after, like a teleport. Made
        // here, they were the entry's one long frame (jc_c laptop: 2.86 s in "client render").
        if world_changed {
            (self.dim, self.seed) = (dim, seed);
            self.rebaking = None;
            self.refill.clear();
            self.terrain = None;
            self.baking = None;
            self.shaping = self
                .shader
                .is_some()
                .then(|| (dim, seed, forest::Shapes::start(dim, seed)));
            self.shapes_held = None;
        }
        // chiacraft (cover-batch, 12-10, `core:cover_texels_batch`): the terrain (its forest atlases and
        // far cover read a small image of every top and plant texture) is made once the join's preload
        // has loaded them all, so those reads hit kept mips, not a whole read and decode each (R7: the
        // cover step before "textures preloaded" took 29-34 s short of memory). At most `PRELOAD_WAIT`.
        let preload_pending = self.shaping.is_some() && cover::texels_batch() && !textures.preloaded() && {
            let held = *self.shapes_held.get_or_insert_with(Instant::now);
            held.elapsed() < PRELOAD_WAIT
        };
        if !preload_pending
            && let Some((d, s, rx)) = &self.shaping
            && let Ok(shapes) = rx.try_recv()
        {
            self.shapes_held = None;
            let wanted = (*d, *s) == (dim, seed);
            self.shaping = None;
            if wanted {
                let tints = forest::TintTable { table: world.biome_tints(), kinds: c.tint_kinds.len() };
                self.forest_tints = Some(tints.clone());
                (self.terrain, self.baking) = self
                    .shader
                    .and_then(|s| TileTerrain::new(c, dim, seed, s, textures, tints, shapes))
                    .map(|(mut terrain, rx)| {
                        // Custom GPU heights use only procedural inputs. Groves
                        // additionally check the import footprint on the worker.
                        if cache_pack::on() {
                            terrain.far_inputs = Some(cache::FarInputs::new(
                                &self.cache_dir, dim, seed, terrain.signature, &terrain.custom,
                            ));
                        }
                        (Arc::new(terrain), rx)
                    })
                    .unzip();
                if let Some(terrain) = &self.terrain {
                    TileTerrain::make_floors_early(terrain);
                    self.desc_waited = desc_early().then_some(0);
                    let t0 = std::time::Instant::now();
                    self.cached_heights = cache::read_heights(&self.cache_dir, dim, seed, terrain.signature);
                    self.heights_dirty = true;
                    log::debug!(target: "load", "distant terrain: cached heights read in {:.0} ms", t0.elapsed().as_secs_f64() * 1e3);
                }
            }
        }
        if let Some(rx) = &self.baking
            && render.upload_forest(gpu, rx.try_recv().ok())
        {
            self.baking = None;
        }
        self.forest_colors(gpu, render, world, c);
        // chiacraft (rf1, `core:lod_merge_versions`): what the merged cells' jobs go by.
        self.merged.set_versions(merge_versions());
        // chiacraft (rf1 D): tiles a whole list held, made again once it passed them.
        self.release_list_holds();
        drop(setup);
        if self.terrain.is_none() {
            // A reload can discard a settled view. The normal readiness update
            // below won't run until the replacement terrain exists.
            LOD_SETTLED.store(false, std::sync::atomic::Ordering::Relaxed);
            world.take_changed_columns();
            return;
        }

        // chiacraft (turnback-eye, 12-07): its time in `update split` / `slow frame` (`lod mask`).
        // A frame over 2 ms logged (`lod mask: ... ms`), at most once a second, with the most since.
        let p = crate::diag::part("lod mask");
        let mask_start = Instant::now();
        self.update_mask(gpu, render, world, seed, cam, view);
        let mask_ms = mask_start.elapsed().as_secs_f32() * 1000.0;
        drop(p);
        if mask_ms > 2.0 {
            type Worst = (Option<Instant>, f32, usize, (usize, bool), [f32; 6], f32);
            static LAST: std::sync::Mutex<Worst> = std::sync::Mutex::new((None, 0.0, 0, (0, false), [0.0; 6], 0.0));
            let mut last = LAST.lock().unwrap();
            if mask_ms > last.1 {
                (last.1, last.2, last.3, last.4, last.5) =
                    (mask_ms, self.mask_redone, self.mask_window, self.mask_parts, self.mask_slowest);
            }
            if last.0.is_none_or(|t| t.elapsed().as_secs() >= 1) {
                let p = last.4;
                log::info!(
                    "lod mask: {:.2} ms, {} columns redone, {} window columns set{} (the most since the last line); ms take {:.2}, window {:.2}, columns {:.2}, fades {:.2}, disc {:.2}, upload {:.2}; slowest queued column {:.2} ms",
                    last.1,
                    last.2,
                    last.3.0,
                    if last.3.1 { " (window made anew)" } else { "" },
                    p[0],
                    p[1],
                    p[2],
                    p[3],
                    p[4],
                    p[5],
                    last.5
                );
                *last = (Some(Instant::now()), 0.0, 0, (0, false), [0.0; 6], 0.0);
            }
        }
        let crossing = crate::diag::part("lod near crossings");
        self.flight_tick(cam, view);
        // chiacraft (lod-ab step 2): a setting that changes far tiles' meshes (`core:lod_merge`,
        // `core:lod_crowns`, `core:lod_leaf_table`) makes every tile again on its own; before, `lod_merge` took effect only
        // as tiles crossed the cubes' reach, so a still camera kept the old ones (fb1).
        let form = (
            merge_on(),
            merge::crowns_on(),
            leaf_table(),
            box_runs_on(),
            cull_filled(),
            cells_l1(),
            far_tree_cover_on(),
            far_forest_floor_on(),
            far_plant_levels(),
            far_plant_samples(),
            far_plant_tint(),
            // Paired: tuples past 12 have no `PartialEq`/`Debug`.
            (canopy_level(), far_thin()),
        );
        if self.mesh_form.is_some_and(|f| f != form) {
            // chiacraft (far-tree-cover): the GPU-made tiles' cover table is in their description.
            render.far_lod.invalidate_description(gpu);
            log::info!(
                "lod: far tiles' settings changed (merge, crowns, leaf table, box runs, cull filled, cells at level 1, far tree cover, forest floor, plant levels, plant samples, plant tint, canopy level, far thin) {form:?}: every tile made again"
            );
            self.merged.clear();
            self.stale.extend(self.ready.keys().copied());
            self.stale.extend(self.pending.iter().copied());
            self.column_stale.clear();
            if !self.stale.is_empty() {
                self.dirty = true;
            }
        }
        self.mesh_form = Some(form);
        // chiacraft: a tile is remade when it crosses the cubes' reach (whole cells past it only).
        let mut near = (IVec2::new((cam.x / 16.0).floor() as i32, (cam.z / 16.0).floor() as i32) * 16 + 8, (view + MASK_MARGIN + 1) * 16);
        // chiacraft (lod-redesign, `core:ho_cells_past_ring`): with the ring, the cubes stand in front only inside it.
        if let Some(r) = cells_reach(view) {
            near.1 = near.1.min(r);
        }
        self.cells_reach = cells_reach(view);
        if near != self.near {
            self.near = near;
            let wrong: Vec<TileKey> = self
                .made_cells
                .iter()
                .filter(|&(&key, &cells)| cells != self.cells_for(key, near))
                .map(|(&key, _)| key)
                .collect();
            // chiacraft (lod-ab, 11-29, the Researcher's DH/Voxy round): only where the cubes already
            // show all its ground. In flight they often don't yet, and the drop was a hole until the
            // remake landed (102 such drops in a 20x leg): kept, it stands in until then.
            let keep = keep_crossing();
            let covered: Vec<bool> = wrong
                .iter()
                .map(|&key| !keep || self.cubes_cover(key))
                .collect();
            for (key, covered) in wrong.into_iter().zip(covered) {
                // A tile in whole cells now within the reach goes at once, not when its remake
                // lands: after a teleport under load it stood in front of the camera (lu23 on23b
                // forest). A gap there is behind the cubes; a one-column tile now far may stay.
                if covered && self.made_cells.remove(&key) == Some(true) && self.ready.remove(&key).is_some() {
                    render.remove_lod(key);
                    self.dirty = true;
                    self.churn[5] += 1;
                }
                if self.ready.contains_key(&key) || self.pending.contains(&key) {
                    self.churn[4] += u32::from(self.stale.insert(key));
                    self.column_stale.remove(&key);
                    self.dirty = true;
                }
            }
        }
        if stand_in() {
            self.swap_stand_ins(render);
        }
        drop(crossing);
        let ground = crate::diag::part("lod ground and hide");
        let land = self.land_height(c, cam);
        // chiacraft (farcost): `core:lod_show` 0 hides them too (kept, not drawn), to measure their cost.
        let shown = config::try_by_name("core:lod_show").is_none_or(|id| config::get(id) != 0.0);
        let hidden = !shown || land.is_some_and(|h| cam.y < (h - UNDERGROUND) as f64);
        // Above the loaded cubes the tiles also fill the middle of the view.
        let spill = self
            .terrain
            .as_deref()
            .map_or(0, |t| t.detail_margin.min(lod_face::DETAIL_PAD as i32));
        // chiacraft (lod-ab 11-29): nor where the cubes don't cover the disc yet (fast flight): the tiles
        // draw there meanwhile, and the mask hides them per column as the cubes come.
        let hide = if land.is_some_and(|h| cam.y > (h + view * 8) as f64) || !self.hide_covered && hide_cover() {
            0
        } else {
            // chiacraft (lod-ab 11-30, 20x item 2): only out to the first column the cubes don't
            // show. Left to the cubes at 90% shown, the disc kept up to 40% of its columns with
            // neither cubes nor tiles: the sky through square holes beside the camera at 20x (kNxtFU
            // c20 8.4 s, pale squares with the cubes' sand sides as a rim; dev's 20x sky max 12.6%).
            (view / 2 * 16)
                .min(if hide_reach() { self.covered_reach } else { i32::MAX })
                // chiacraft (lod-redesign, part R): never past where the cubes start to give way (the
                // ring less its band), so tiles stand wherever cubes aren't drawn.
                .min(self.ring_hide_cap())
                .saturating_sub(spill)
                .max(0)
        };
        render.lod_shadow_hole = hide;
        if let Some(at) = self.tp_at {
            let (t, sec) = (at.elapsed(), at.elapsed().as_secs());
            if t < TP_PROBE {
                self.tp_probe(at, cam, hide, view, world);
            } else if t < TP_PROBE_LONG {
                if sec > self.tp_sec {
                    self.tp_sec = sec;
                    self.tp_probe(at, cam, hide, view, world);
                }
            } else {
                self.tp_at = None;
            }
        }
        drop(ground);
        render.reserve_lod(self.wanted.len());
        let trees = crate::diag::part("lod grove arrivals");
        let grove_span = crate::diag::span("lod/grove arrivals");
        let upload_start = Instant::now();
        // An eased FOV can settle a few float steps below its target at high frame rates.
        let zooming = camera.fov < normal_fov - 0.01;
        let released = self.zooming && !zooming;
        self.zooming = zooming;
        let mut far_built = 0;
        // chiacraft (far-tree-cover, 12-07): far tiles' groves made since (`far_groves`), into their tiles.
        // Only for tiles still wanted or shown: a tile cut since gets none, and none are kept for it.
        let waiting_before = self.grove_wait.len();
        // Leave time for ground even after a burst of tree completions. Stop
        // before receiving the next result so deferred groves stay in FIFO order.
        let mut arrivals = far_groves().1.try_iter();
        let mut received = 0;
        while received == 0 || received % 16 != 0 || upload_start.elapsed() < upload_budget / 2 {
            let Some((key, seq, trees)) = arrivals.next() else { break };
            received += 1;
            // Completion order is independent of ground uploads. Never let a delayed
            // result for a previous job paint the slot currently occupying this key.
            if self.remake_hold.get(&key).is_some_and(|h| h.seq == seq) {
                let h = self.remake_hold.remove(&key).unwrap();
                if self.ready.contains_key(&key) && !self.stale.contains(&key) {
                    self.remake_swap_now(gpu, render, key, h.custom, h.tile, trees, h.since);
                }
                continue;
            }
            if self.grove_due.get(&key) != Some(&seq) {
                if self.pending.contains(&key) {
                    self.groves_next.insert((key, seq), trees);
                }
                continue;
            }
            self.grove_due.remove(&key);
            self.groves_missing.remove(&key);
            if let Some(since) = self.bare_since.remove(&key) {
                let ms = since.elapsed().as_millis() as u32;
                // After the cap a tile stood in for it (a swap held 10 s); otherwise none did (first sight).
                let swap = self.groves_capped.contains_key(&key);
                if ms >= 1000 {
                    log::info!(
                        "far trees: tile {key:?} drawn without its groves for {ms} ms ({})",
                        if swap { "after the cap" } else { "first sight" }
                    );
                }
                self.bare_after_cap += u32::from(swap);
                self.bare_ms.push(ms);
                self.groves_bare_log(false);
            }
            if let Some(capped) = self.groves_capped.remove(&key) {
                log::info!("far trees: tile {key:?} groves in {} ms after the cap", capped.elapsed().as_millis());
            }
            let waited = self.grove_wait.remove(&key);
            if let Some(since) = waited
                && since.elapsed() >= GROVE_SLOW
            {
                log::info!("far trees: tile {key:?} groves in after {} ms (slow)", since.elapsed().as_millis());
            }
            if self.ready.contains_key(&key) {
                render.set_far_trees(gpu, key, trees);
            }
        }
        // A timed-out replacement keeps its job ID when returned to the inbox.
        if !self.remake_hold.is_empty() {
            let keys: Vec<TileKey> = self.remake_hold.keys().copied().collect();
            for key in keys {
                let Some(hold) = self.remake_hold.get(&key) else { continue };
                if !self.ready.contains_key(&key) || self.stale.contains(&key) {
                    self.remake_hold.remove(&key);
                    self.dirty = true;
                    self.remake_counts[3] += 1;
                } else if hold.since.elapsed() >= GROVE_WAIT && !self.pending.contains(&key) {
                    let hold = self.remake_hold.remove(&key).unwrap();
                    self.remake_counts[2] += 1;
                    self.remake_expired.insert(key);
                    self.pending.insert(key);
                    self.inbox.push(Ok(BuiltTile::Far(key, hold.custom, true, hold.seq)));
                }
            }
        }
        if !self.grove_wait.is_empty() {
            let ready = &self.ready;
            let capped = &mut self.groves_capped;
            self.grove_wait.retain(|key, since| {
                if !ready.contains_key(key) {
                    return false;
                }
                let late = since.elapsed() >= GROVE_WAIT;
                if late {
                    let job = match grove_jobs().lock().get(key) {
                        Some((at, false, _)) => format!("its job queued {} ms ago", at.elapsed().as_millis()),
                        Some((at, true, _)) => format!("its job being made, queued {} ms ago", at.elapsed().as_millis()),
                        None => "no job in the queue".into(),
                    };
                    log::info!("far trees: tile {key:?} shown without its groves after {} ms (the cap; {job})", GROVE_WAIT.as_millis());
                    if capped.len() < 4096 {
                        capped.insert(*key, Instant::now());
                    }
                }
                !late
            });
        }
        // showable() can now replace an ancestor with its children. This drain and
        // the timeout above only remove waits. Re-cover once for the whole batch,
        // even when the last ground upload finished while the camera was still.
        self.arrived |= self.grove_wait.len() < waiting_before;
        if !self.groves_missing.is_empty() {
            let now = Instant::now();
            let (ready, frontier, since) = (&self.ready, &self.frontier, &mut self.bare_since);
            self.groves_missing.retain(|key| {
                if !ready.contains_key(key) {
                    since.remove(key);
                    return false;
                }
                if frontier.contains(key) {
                    since.entry(*key).or_insert(now);
                }
                true
            });
        }
        // chiacraft (lod-ab fast flight, 11-29): what finished waits in `inbox`, uploaded most
        // needed first (shown or wanted now, then near the camera, then coarse), not in the order
        // workers finished: flying fast, tiles for places already behind came first and used the
        // frame's upload budget while holes in view waited.
        drop(grove_span);
        drop(trees);
        let sort = crate::diag::part("lod inbox ranking");
        let sort_span = crate::diag::span("lod/inbox ranking");
        trace::camera(glam::DVec2::new(cam.x, cam.z));
        grove_view(camera);
        if self.baking.is_none() {
            let before = self.inbox.len();
            self.inbox.extend(self.done.1.try_iter());
            let cell = |v: glam::DVec2| glam::IVec2::new((v.x / 16.0).floor() as i32, (v.y / 16.0).floor() as i32);
            let sorted_for = (cell(glam::DVec2::new(cam.x, cam.z)), cell(ahead::points().1), self.picks_made);
            let resort = !flag("core:inbox_sort_once") || self.inbox.len() != before || self.inbox_sorted != Some(sorted_for);
            if self.inbox.len() > 1 && resort {
                self.inbox_sorted = Some(sorted_for);
                let mut inbox = std::mem::take(&mut self.inbox);
                let wanted = self.alive.read();
                let frontier = &self.frontier;
                let p = glam::DVec2::new(cam.x, cam.z);
                let near_first = near_first();
                let stretch = (p, ahead::points().1);
                let cover_first = near_lane() && backpressure::error_order();
                let rank = |r: &TileResult| {
                    let key = match r {
                        Ok(BuiltTile::Meshed(m)) => m.key,
                        Ok(BuiltTile::Far(key, ..) | BuiltTile::Dropped(key)) => *key,
                        Err(key) => *key,
                    };
                    let shown = frontier.contains(&key) || wanted.contains(&key);
                    let near = ahead_distance(key, stretch);
                    // Sorted descending: popped from the end, the most needed last. Near first, the
                    // coarser first only among tiles as near (as `pick` asks them).
                    let (a, b) = if near_first { (near as i64, -(key.level as i64)) } else { (-(key.level as i64), near as i64) };
                    let cover = cover_first && shown && self.missing_near_cover(key, p);
                    (std::cmp::Reverse((!shown, !cover, a, b)), key)
                };
                inbox.sort_by_cached_key(rank);
                self.inbox = inbox;
            }
        }
        drop(sort_span);
        drop(sort);
        let uploads = crate::diag::part("lod tile uploads");
        let upload_span = crate::diag::span("lod/tile uploads");
        // Always make progress. Check before the next pop, including after
        // stale jobs, cache misses and replacements waiting on their groves.
        let mut first = true;
        while self.baking.is_none()
            && far_built < FAR_TILES_PER_FRAME
            && (first || upload_start.elapsed() < upload_budget)
            && let Some(result) = self.inbox.pop()
        {
            first = false;
            let key = match &result {
                Ok(BuiltTile::Meshed(m)) => m.key,
                Ok(BuiltTile::Far(key, ..) | BuiltTile::Dropped(key)) => *key,
                Err(key) => *key,
            };
            self.pending.remove(&key);
            let early_groves = match &result {
                Ok(BuiltTile::Far(_, _, true, seq)) => self.groves_next.remove(&(key, *seq)),
                _ => None,
            };
            let asked_at = self.asked_at.remove(&key);
            if !self.slot_trace.is_empty() {
                self.slot_trace.remove(&key);
            }
            if matches!(result, Ok(BuiltTile::Meshed(_) | BuiltTile::Far(..))) {
                if let Some(t) = asked_at
                    && key.distance(glam::DVec2::new(cam.x, cam.z)).0 < 512.0
                    && self.near_wait.len() < 1 << 14
                {
                    self.near_wait.insert(key, t);
                }
                self.made_back += 1;
                if let Some(t) = asked_at {
                    self.arrive_ms += (t.elapsed().as_secs_f64() * 1000.0 - self.arrive_ms) * 0.05;
                }
                if !self.frontier.contains(&key) && !self.alive.read().contains(&key) {
                    self.made_unwanted += 1;
                }
            }
            // chiacraft (pick cost, `core:lod_pick_lean`): a finer tile made covers again on the last tree; a root
            // (stand-ins hang on them), a failure or a drop picks the whole tree as before.
            if pick_lean()
                && !pick_refresh().is_zero()
                && key.level < self.max_level
                && matches!(result, Ok(BuiltTile::Meshed(_) | BuiltTile::Far(..)))
            {
                self.arrived = true;
            } else {
                self.dirty = true;
            }
            trace::step(key, "popped", self.inbox.len(), false);
            timing::stamp(key, timing::Stage::Popped);
            if !zooming && self.zoom_only.contains(&key) {
                timing::forget(key);
                if !self.ready.contains_key(&key) {
                    self.zoom_only.remove(&key);
                }
                continue;
            }
            if self.stale.contains(&key) || key.level < self.memory_min_level.min(self.max_level) {
                timing::forget(key);
                continue;
            }
            // chiacraft (lod-ab fast flight, 11-29): room first, from tiles nothing needs now.
            match &result {
                Ok(BuiltTile::Meshed(m)) => {
                    let q = m.quads.len() as u32;
                    let e = &mut self.made_sums[key.level as usize];
                    if self.ready.track {
                        self.made_changed.push(key);
                    }
                    match self.made_quads.insert(key, q) {
                        Some(old) => e.0 = e.0 + q as usize - old as usize,
                        None => *e = (e.0 + q as usize, e.1 + 1),
                    }
                    self.make_room(key, m.quads.len(), false, render)
                }
                Ok(BuiltTile::Far(..)) => self.make_room(key, 0, true, render),
                Ok(BuiltTile::Dropped(_)) | Err(_) => {}
            }
            let tile = match result {
                Ok(BuiltTile::Meshed(m)) => {
                    if !render.upload_lod(gpu, textures, m.key, &m.quads, m.counts, m.y) {
                        // chiacraft (lod-ab diagnostic, lu26: one at the first pose kept the floor at 3).
                        log::info!(
                            "lod upload failed: {:?} with {} quads ({}), {} tiles ready, {} quads in ready tiles, floor {}",
                            m.key,
                            m.quads.len(),
                            if self.made_cells.get(&key) == Some(&true) { "cells" } else { "one-column" },
                            self.ready.len(),
                            self.ready.values().map(|t| t.quads).sum::<usize>(),
                            self.memory_min_level
                        );
                        // chiacraft (standin-evict): stand-ins go before the detail does.
                        if memory_soft() {
                            self.memory_soft_fail(key, m.quads.len(), false, render);
                        } else if self.free_standins(Some(key), render, |r| r.lod_budget_used() <= ROOM_SHARE) == 0 {
                            self.memory_pressure(key, |k| render.remove_lod(k));
                        }
                        break;
                    }
                    if morph_on() {
                        self.grounds
                            .insert(key, ground_grid(key, &m.quads, &m.counts));
                    }
                    self.grove_due.remove(&key);
                    self.grove_wait.remove(&key);
                    self.groves_missing.remove(&key);
                    ReadyTile { y: m.y, quads: m.quads.len(), last_used: self.generation, far: false }
                }
                Ok(BuiltTile::Far(key, custom, trees, seq)) => {
                    // chiacraft (TP1 remake swap, 12-11, tfallTP1d1 197.2 s): a shown tile made again isn't uploaded
                    // without its groves: uploaded, it waited for them hidden (`showable`), and its group fell back to
                    // a coarser tile, 64-534 shown tiles at once. The shown slot stays till both are in (`RemakeHold`).
                    let expired = self.remake_expired.remove(&key);
                    self.remake_hold.remove(&key);
                    // Only over a slot with its groves in: one still waiting has nothing to keep.
                    if trees
                        && !expired
                        && remake_swap()
                        && grove_wait_on()
                        && self.ready.contains_key(&key)
                        && self.frontier.contains(&key)
                        && !self.grove_wait.contains_key(&key)
                    {
                        let y = land.unwrap_or(0);
                        let quads = super::world_render::far_lod::TILE_WORDS.div_ceil(4) as usize;
                        let tile = ReadyTile { y: (y.saturating_sub(128), y.saturating_add(128)), quads, last_used: self.generation, far: true };
                        let since = Instant::now();
                        if let Some(groves) = early_groves {
                            far_built += 1;
                            self.remake_swap_now(gpu, render, key, custom, tile, groves, since);
                        } else {
                            self.remake_hold.insert(key, RemakeHold { custom, tile, seq, since });
                            self.remake_counts[0] += 1;
                            // Its job dropped while it was cut a moment (`grove_job_taken`): again now.
                            if !grove_jobs().lock().contains_key(&key) && self.terrain.is_some() {
                                let sites = self.import_sites();
                                if let Some(terrain) = &self.terrain {
                                    log::info!("far trees: tile {key:?} held for its groves with no grove job: sent again");
                                    send_groves(terrain.clone(), key, seq, self.alive.clone(), sites);
                                }
                            }
                        }
                        timing::forget(key);
                        continue;
                    }
                    far_built += 1;
                    let with_groves = early_groves.is_some();
                    let uploaded = match early_groves {
                        Some(groves) => render.upload_far_lod_with_trees(gpu, key, custom, groves),
                        None => render.upload_far_lod(gpu, key, custom, trees),
                    };
                    if !uploaded {
                        if self.ready.contains_key(&key) {
                            self.retry_remake(key);
                        }
                        if memory_soft() {
                            self.memory_soft_fail(key, 0, true, render);
                        } else if self.free_standins(Some(key), render, |r| r.lod_budget_used() <= ROOM_SHARE) == 0 {
                            self.memory_pressure(key, |k| render.remove_lod(k));
                        }
                        break;
                    }
                    self.grove_due.remove(&key);
                    self.grove_wait.remove(&key);
                    self.groves_missing.remove(&key);
                    if with_groves {
                        self.groves_next_used += 1;
                    }
                    if trees && !with_groves {
                        self.grove_due.insert(key, seq);
                        if self.groves_missing.len() >= 4096 {
                            self.groves_missing.clear();
                        }
                        self.groves_missing.insert(key);
                        self.uploaded_without += 1;
                    }
                    if trees && !with_groves && grove_wait_on() {
                        self.grove_wait.insert(key, Instant::now());
                        // Its job dropped while it was cut a moment (`grove_job_taken`): again now.
                        if !grove_jobs().lock().contains_key(&key) && self.terrain.is_some() {
                            let sites = self.import_sites();
                            if let Some(terrain) = &self.terrain {
                                log::info!("far trees: tile {key:?} uploaded with no grove job: sent again");
                                send_groves(terrain.clone(), key, seq, self.alive.clone(), sites);
                            }
                        }
                    }
                    // The height envelope is only a priority hint. Geometry stays on the GPU.
                    let y = land.unwrap_or(0);
                    let quads = super::world_render::far_lod::TILE_WORDS.div_ceil(4) as usize;
                    ReadyTile { y: (y.saturating_sub(128), y.saturating_add(128)), quads, last_used: self.generation, far: true }
                }
                Ok(BuiltTile::Dropped(_)) => {
                    self.dropped += 1;
                    timing::forget(key);
                    continue;
                }
                Err(_) => {
                    timing::forget(key);
                    self.cache_misses.insert(key);
                    if self.ready.track {
                        self.miss_changed.push((key, true));
                    }
                    self.churn[8] += 1;
                    continue;
                }
            };
            if self.cache_misses.remove(&key) && self.ready.track {
                self.miss_changed.push((key, false));
            }
            trace::step(key, "uploaded", 0, true);
            timing::shown(key, matches!(tile, ReadyTile { far: true, .. }));
            if key.level <= 1
                && let Some(t) = asked_at
                && key.distance(glam::DVec2::new(cam.x, cam.z)).0 <= FINE_NEAR
            {
                self.fine_shown_ms.push(t.elapsed().as_secs_f32() * 1000.0);
            }
            // chiacraft (lod-coarsen, 12-07, `core:hole_log`): a shown tile's quads swapped at once.
            if self.ready.contains_key(&key) && self.frontier.contains(&key) && super::world::ClientWorld::hole_log() {
                self.cut(5, key, Instant::now());
            }
            self.ready.insert(key, tile);
            self.standin_uploaded(key);
        }
        drop(upload_span);
        drop(uploads);
        timing::report(self.pending.len(), self.inbox.len());
        if !self.pending.is_empty() {
            trace::slots(self.pending.iter(), &self.asked_at, glam::DVec2::new(cam.x, cam.z), &self.slot_trace);
        }
        // chiacraft (lod-ab, 12-02): the tiles a screen holds by the window's pixels, not the world's
        // (smaller under render scale or an upscaler): a low render scale blurs, it doesn't coarsen
        // the far terrain (`screen`).
        let viewport = screen::of((frame.width, frame.height));
        PLANT_SCREEN_H.store(viewport.1, std::sync::atomic::Ordering::Relaxed);
        let far_compute = far_compute.filter(|_| render.far_lod.enabled());
        self.far_gpu = far_compute.is_some();
        let quality = lod_detail();
        let aspect = viewport.0.max(1) as f32 / viewport.1.max(1) as f32;
        let guard = super::world_render::Camera { fov: (camera.fov * 1.1).min(175.0), ..*camera };
        let selection = LodView {
            pos: cam,
            projection: guard.proj(aspect) * guard.view(),
            tiles_per_screen: viewport.0.max(1) as f64 * viewport.1.max(1) as f64 / (CELLS as f64 * 24.0 / quality).powi(2),
            hide: self.held_hide(hide),
            reach,
            ring: block_ring(view),
        };
        // chiacraft (far-job-priority): the far job queue's picks follow this frame's view and lead point.
        let ahead = (ahead::velocity() * (self.arrive_ms / 1000.0)).clamp_length_max(2048.0);
        jobs::set_view(cam, cam + ahead, super::world_render::projection_planes(selection.projection), self.heights_at);
        if !self.remake_retry.is_empty() {
            let now = Instant::now();
            let waiting = self.remake_retry.len();
            self.remake_retry.retain(|k, at| *at > now && self.ready.contains_key(k));
            self.dirty |= self.remake_retry.len() != waiting;
        }
        if self.memory_retry.is_some_and(|t| t <= Instant::now()) {
            self.memory_retry = None;
            self.dirty = true;
        }
        // chiacraft (memsoft): once a second while failed uploads hold the pick's share down: a line
        // (memory used, held without spares, share, what was freed), and the share a step back up
        // when the step fits (`SOFT_CLIMB`).
        if (self.select_share < SELECT_SHARE || self.soft_freed[3] > 0)
            && self
                .soft_checked
                .is_none_or(|t| {
                    let fast = self.soft_fast_until.is_some_and(|u| Instant::now() < u);
                    t.elapsed() >= if fast { SOFT_TP_EVERY } else { Duration::from_secs(1) }
                })
        {
            let used = render.lod_budget_used();
            let now = Instant::now();
            if self.soft_lifted.is_some_and(|t| now - t >= SOFT_TRIAL) {
                self.soft_lifted = None;
                self.soft_wait = SOFT_CLIMB;
            }
            let f = std::mem::take(&mut self.soft_freed);
            // chiacraft (memsoft, 12-10, tlMS2ac's loop at share 0.40 and 99% used): what holds the far
            // memory, as shares of the budget: tiles the pick wants, then of the rest tiles fading, stand-ins,
            // shown tiles the pick no longer wants (kept until what replaces them is ready) and spares.
            let held = {
                let wanted: FxHashSet<TileKey> = self.wanted.iter().copied().collect();
                let mut fading: FxHashSet<TileKey> = FxHashSet::default();
                for (&parent, fade) in &self.transitions {
                    fading.insert(parent);
                    fading.extend(&fade.fine);
                }
                let mut q = [0usize; 5];
                for (k, t) in &self.ready {
                    let i = if wanted.contains(k) {
                        0
                    } else if fading.contains(k) {
                        1
                    } else if self.standin.contains(k) {
                        2
                    } else if self.frontier.contains(k) {
                        3
                    } else {
                        4
                    };
                    q[i] += t.quads;
                }
                let budget = super::world_render::lod_budget_quads().max(1) as f64;
                q.map(|n| n as f64 / budget * 100.0)
            };
            // chiacraft (memsoft headroom climb, 12-10): the share comes back a step only when what is
            // held without spares, plus the step and a margin, stays under `ROOM_SHARE`.
            let kept = (held[0] + held[1] + held[2] + held[3]) / 100.0;
            // chiacraft (ancestor drop, 12-10, Horizon gap): with the cap honest, the step is tested on the
            // pick's own estimate, not on ready memory (which reads low right after a jump): the share after
            // the step, what is held outside the pick, and the margin times the tree's unmade part.
            let (fits, climb) = if drop_covered() {
                let terms = [
                    self.select_share + SOFT_SHARE_STEP,
                    self.pick_outside,
                    SOFT_CLIMB_MARGIN * self.pick_unmade,
                ];
                let sum: f64 = terms.iter().sum();
                // The term that blocks: the larger of the two over the step, or the step itself.
                let blocker = if terms[1] >= terms[2] && terms[1] > 0.0 {
                    "outside the pick"
                } else if terms[2] > 0.0 {
                    "the unmade margin"
                } else {
                    "the step"
                };
                (
                    sum <= ROOM_SHARE,
                    format!(
                        "; climb {:.3} + outside {:.3} + margin {:.3} = {:.3} {} {:.2}{}",
                        terms[0],
                        terms[1],
                        terms[2],
                        sum,
                        if sum <= ROOM_SHARE { "<=" } else { ">" },
                        ROOM_SHARE,
                        if sum <= ROOM_SHARE { String::new() } else { format!(" (blocked by {blocker})") }
                    ),
                )
            } else {
                (kept + SOFT_SHARE_STEP + SOFT_CLIMB_MARGIN <= ROOM_SHARE, String::new())
            };
            let calm = self.soft_calm.is_none_or(|t| now - t >= self.soft_wait);
            let lift = self.select_share < SELECT_SHARE && fits && calm;
            // chiacraft (rs1 cover, the fold): what `cover_held` keeps from room-making and the trim.
            let held_quads: usize = self.cover_held.keys().filter_map(|k| self.ready.get(k)).map(|t| t.quads).sum();
            log::info!(
                "lod memory soft: used {:.0}%, pick share {:.2}{}, next step after {} s calm; this second {} uploads refused, freed {} spares, {} stand-ins and {} shown tiles off screen; held {:.0}% picked, {:.0}% fading, {:.0}% stand-ins, {:.0}% shown not picked, {:.0}% spare{}; frees refused: {} shown tiles with no cover, {} kept by the speed's margin ({:.0} b now); covers held {} ({:.2}M quads, {:.1}% of the budget)",
                used * 100.0,
                self.select_share,
                if lift { " -> up a step" } else { "" },
                self.soft_wait.as_secs(),
                f[3],
                f[0],
                f[1],
                f[2],
                held[0],
                held[1],
                held[2],
                held[3],
                held[4],
                climb,
                FREE_NO_COVER.swap(0, std::sync::atomic::Ordering::Relaxed),
                FREE_LAG_KEPT.swap(0, std::sync::atomic::Ordering::Relaxed),
                if free_cover() { (64.0 + ahead::velocity().length() * (self.arrive_ms / 1000.0)).clamp(64.0, 512.0) } else { 64.0 },
                self.cover_held.len(),
                held_quads as f64 / 1e6,
                100.0 * held_quads as f64 / super::world_render::lod_budget_quads().max(1) as f64
            );
            if lift {
                self.select_share = (self.select_share + SOFT_SHARE_STEP).min(SELECT_SHARE);
                self.soft_calm = Some(now);
                self.soft_lifted = Some(now);
                self.dirty = true;
            }
            self.soft_checked = (self.select_share < SELECT_SHARE).then(Instant::now);
        }
        // chiacraft (lod-ab): one failed upload kept the floor up all session, and with it no spare
        // tiles: tiles flickering in and out of the view were remade thousands of times a minute.
        if self.memory_min_level > 0
            && self.memory_retry.is_none()
            && let Some((at, wait)) = self.memory_recover
            && at <= Instant::now()
        {
            let used = render.lod_budget_used();
            // chiacraft (ringbudget, 12-03): also down a step while the tiles the view wants fit under
            // `select`'s cap, which then holds the finer set too (a failure again only doubles the
            // wait): with the wanted set held near 0.8 of the budget, `used` (spares too) stayed over
            // 0.5 and one failed upload kept the floor up all run (fdt: core:lod_detail 6, floor 2
            // for 20 minutes, wanted 0.77-0.80).
            let wanted: usize = self
                .wanted
                .iter()
                .filter_map(|k| self.made_quads.get(k))
                .map(|&q| q as usize)
                .sum();
            let wanted_share = wanted as f64 / super::world_render::lod_budget_quads() as f64;
            // chiacraft (standin-evict, 12-04): straight to 0 while the wanted set fits under
            // `select`'s cap, which holds the finer set under the budget by itself. One step a try
            // took 60-80 s from floor 3 or 2 after bm1_max's teleports (20-40 s waits), with the
            // view wanting 13-55% of the budget all along.
            if wanted_share <= SELECT_SHARE + 0.02 {
                self.memory_min_level = 0;
                self.dirty = true;
            } else if used < 0.5 {
                self.memory_min_level -= 1;
                self.dirty = true;
            }
            log::info!(
                "lod memory floor {} (budget {:.0}% used, wanted {:.0}%, next try in {:?})",
                self.memory_min_level,
                used * 100.0,
                wanted_share * 100.0,
                wait
            );
            self.memory_recover = (self.memory_min_level > 0).then(|| (Instant::now() + wait, wait));
        }
        // chiacraft (converge, 12-04): fcv, three like runs of one pose (gland ft0, seed 1, view
        // 32): two settled on 1173 tiles, one on 1142, its far band 32k pixels apart. Each split held
        // by `core:lod_split_keep` (up to 12.5% over the tile budget) kept whatever the way in had
        // split, so more than one set was stable. Once the view has stood `STILL_PICK`, picked again
        // without the hold; its first move brings the hold back.
        if self.wanted_at.is_some_and(|v| selection.similar(v) || (by_distance() && all_around() && selection.same_place(v))) {
            if !self.still_pick && self.moved_at.elapsed() >= STILL_PICK {
                // Invalidate worker results that still use the moving split band.
                if by_distance() {
                    self.pick_epoch += 1;
                }
                self.still_pick = true;
                self.dirty = true;
            }
        } else {
            self.moved_at = Instant::now();
            if self.still_pick && by_distance() {
                self.pick_epoch += 1;
            }
            self.still_pick = false;
            self.still_applied = false;
        }
        // chiacraft (lod-backpressure): tiles held for speed are asked once the camera slows (a stop
        // need not bring a new pick before the queue drains).
        if self.held_fast && !backpressure::fast(backpressure::fine_speed()) {
            self.held_fast = false;
            self.dirty = true;
        }
        // chiacraft (import-hold): a tile held for its region is asked once its hold runs out.
        if self.import_wake.is_some_and(|at| at <= Instant::now()) {
            self.import_wake = None;
            self.dirty = true;
        }
        // chiacraft (column settle): a tile waiting for its columns to settle is asked when they have.
        if self.column_wake.is_some_and(|at| at <= Instant::now()) {
            self.column_wake = None;
            self.dirty = true;
        }
        // chiacraft (lodturn, 12-07): all around the camera (`core:lod_all_around`) the pick has no direction: a turn
        // in place (same spot, lens, reach) keeps it and only takes the new view for the requests' order, instead of
        // picking, covering and trimming every far tile again each frame a turn lasts (`core:lod_turn_free`).
        let turned = !self.dirty
            && !self.arrived
            && !released
            && turn_free()
            && all_around()
            && self
                .wanted_at
                .is_some_and(|previous| !selection.similar(previous) && selection.same_place(previous));
        if turned {
            self.wanted_at = Some(selection);
        }
        let step = pick_step();
        let moved = self
            .wanted_at
            .is_none_or(|previous| !selection.similar_step(previous, step));
        // chiacraft (pick cost, `core:lod_pick_lean`): a tree trailing tiles made (covered again only) is picked
        // again once `pick_refresh` has passed.
        let owed = pick_lean()
            && self.last_full_pick.is_some_and(|t| t.elapsed() >= pick_refresh())
            && self.owed_refresh;
        // chiacraft (pick thread, `core:lod_pick_thread`): a result in hand is taken in on this frame.
        self.pick_thread_sync();
        self.pick_frame += 1;
        // Invalidate even if the camera hasn't moved. In particular, never apply a high-budget
        // result after a memory backoff, or allow a pre-zoom result to replace lens coverage.
        let settings = (self.pick_thread.is_some() && !zooming && self.plan_key(selection, zooming).is_none()
            && !self.import_wait.is_some_and(|(d, _)| d == self.dim))
            .then(|| self.pick_settings_for(selection));
        if settings != self.pick_settings {
            self.pick_settings = settings;
            self.pick_epoch += 1;
            self.pick_pending = None;
            self.dirty = true;
        }
        let thread_done = self.pick_thread.as_ref().and_then(|t| t.take())
            .filter(|done| done.epoch == self.pick_epoch);
        if thread_done.as_ref().is_some_and(|done| Some(done.frame) == self.pick_pending) {
            self.pick_pending = None;
        }
        // A settings change can arrive while nothing else is dirty.
        if self.settled_plan.is_some() && self.settled_plan != self.plan_key(selection, zooming) {
            self.dirty = true;
        }
        let wants = self.dirty || self.arrived || owed || released || moved;
        let changed = !turned && wants || thread_done.is_some();
        let now = Instant::now();
        // chiacraft (lod-coarsen, 12-07): the frame time `fade_len`'s frame floor reads.
        if let Some(last) = self.last_update {
            let elapsed = now - last;
            let dt = elapsed.as_micros().min(100_000) as u64;
            let old = FRAME_US.load(std::sync::atomic::Ordering::Relaxed);
            // A single missed frame must not skip half a handover. Advance both
            // sides together by at most two normal frames, allowing sustained low
            // frame rates to adapt. Keep the zero-minimum time-only mode intact.
            let step = Duration::from_micros(old.saturating_mul(2).max(33_334));
            if elapsed > step && config::try_by_name("core:lod_fade_min_frames").is_none_or(|id| config::get(id) > 0.0) {
                for fade in self.transitions.values_mut() {
                    if last.saturating_duration_since(fade.start) < fade.duration {
                        fade.start += elapsed - step;
                    }
                }
                for start in self.first_shown.values_mut() {
                    *start += elapsed - step;
                }
            }
            FRAME_US.store(if old == 0 { dt } else { (old * 7 + dt) / 8 }, std::sync::atomic::Ordering::Relaxed);
        }
        self.last_update = Some(now);
        let mut frame_pick_ms = 0.0f32;
        if changed {
            // chiacraft (pick cost): only tiles made since the last pick, which is recent: cover again on its tree.
            let cover_only = pick_lean()
                && !self.dirty
                && !released
                && !moved
                && !owed
                && self.last_full_pick.is_some()
                && !self.last_needed.is_empty();
            let why = if released {
                4
            } else if moved {
                0
            } else if self.dirty {
                1
            } else if cover_only {
                3
            } else {
                2
            };
            self.pick_why[why] += 1;
            self.dirty = false;
            self.arrived = false;
            // After a cut to the opposite view, its resident detail can show in the first frame.
            let cut = self.wanted_at.is_some_and(|v| {
                v.projection
                    .row(3)
                    .truncate()
                    .dot(selection.projection.row(3).truncate())
                    < 0.0
            }) && !(cut_keep() && all_around());
            let other = self
                .wanted_at
                .is_some_and(|v| v.tiles_per_screen != selection.tiles_per_screen || v.reach != reach);
            // dev's rule cleared on any change of the raw `hide` between picks.
            let by_hide = self.wanted_at.is_some() && self.pick_raw != self.hide_raw;
            self.pick_raw = self.hide_raw;
            if by_hide && !other {
                let i = if hide_keep() { 4 } else { 2 };
                self.hide_probe[i] += 1;
                self.hide_probe[i + 1] += self.remembered.len() as u32;
            }
            if other || !hide_keep() && by_hide {
                self.remembered.clear();
            }
            self.turn_hold = self
                .wanted_at
                .is_some_and(|v| v.pos.distance_squared(selection.pos) < 2.0 * 2.0);
            self.wanted_at = Some(selection);
            let d = &c.dims[dim as usize];
            let heights = ((d.min_cube_y as f64 * 16.0).max(i16::MIN as f64), (d.max_cube_y as f64 * 16.0 + 16.0).min(i16::MAX as f64));
            let normal = zooming.then(|| {
                let wide = super::world_render::Camera { fov: (normal_fov * 1.1).min(175.0), ..guard };
                LodView { projection: wide.proj(aspect) * wide.view(), ..selection }
            });
            if released {
                self.frontier.clear();
                self.transitions.clear();
            }
            // chiacraft (farrec, 12-07): the frame thread's share of a far re-pick and its frontier, in
            // `update split` (`--log frame=debug`).
            // chiacraft (merge hold, 12-11; pick cost P5): where last frame's tiles stand, for `cover`'s hold and the
            // cap's shown splits (`select_by_distance`), built once. The pick's top level first, as `pick` sets it.
            let above_part = crate::diag::part("lod frontier: above");
            self.frontier_above.clear();
            let lean = pick_lean();
            if merge_hold() || lean && drop_covered() {
                if !cover_only {
                    self.max_level = root_level(selection.reach);
                }
                for &k in &self.frontier {
                    let mut up = k;
                    while up.level < self.max_level {
                        up = up.parent();
                        if !self.frontier_above.insert(up) {
                            break;
                        }
                    }
                }
            }
            self.frontier_above_fresh = lean && drop_covered();
            drop(above_part);
            let part = crate::diag::part("lod pick");
            let pick_start = Instant::now();
            // chiacraft (pick thread): the thread chooses for the plain all-around view; a release, a cut, a new lens or
            // reach, zoom and import holds pick here. A result too old for the view now is dropped.
            let thread_ok = settings.is_some() && !released && !cut && !other;
            if self.pick_thread.is_some() && (released || cut || other) {
                self.pick_epoch += 1;
                self.pick_pending = None;
            }
            let done = match thread_done {
                Some(done) if thread_ok && self.pick_fits(&done, selection) => Some(done),
                Some(_) => {
                    self.thread_probe[2] += 1;
                    None
                }
                None => None,
            };
            let mut needed = if let Some(done) = done {
                self.thread_probe[1] += 1;
                if self.thread_ages.len() < 1 << 16 {
                    self.thread_ages.push(self.pick_frame.saturating_sub(done.frame) as u32);
                    self.thread_ms.push(done.ms);
                }
                let needed = self.pick_from(selection, heights, None, Some((done.needed, done.order)));
                // Snapshot the accepted split band, not the one from before this result.
                if wants && !turned {
                    self.ask_pick(selection, heights);
                }
                self.picks_made += 1;
                self.last_needed.clone_from(&needed);
                self.last_full_pick = Some(now);
                self.owed_refresh = false;
                needed
            } else if cover_only {
                if thread_ok {
                    self.ask_pick(selection, heights);
                }
                self.owed_refresh = true;
                self.last_needed.clone()
            } else if thread_ok && !self.last_needed.is_empty() {
                // Till the thread's tree comes, the last one covers again (the tiles made since show): never a frame
                // with no tiles chosen.
                self.ask_pick(selection, heights);
                self.thread_probe[3] += 1;
                self.last_needed.clone()
            } else {
                if self.pick_thread.is_some() {
                    self.thread_probe[4] += 1;
                }
                let needed = self.pick(selection, heights, normal);
                // chiacraft (farbook): the inbox is re-sorted after a pick (core:inbox_sort_once).
                self.picks_made += 1;
                if pick_lean() || self.pick_thread.is_some() {
                    self.last_needed.clone_from(&needed);
                    self.last_full_pick = Some(now);
                    self.owed_refresh = false;
                } else {
                    self.last_needed.clear();
                }
                needed
            };
            self.frontier_above_fresh = false;
            frame_pick_ms = pick_start.elapsed().as_secs_f32() * 1000.0;
            drop(part);
            let part = crate::diag::part("lod frontier");
            if released {
                let _sub = crate::diag::part("lod frontier: release");
                self.release_zoom(|key| render.remove_lod(key));
            }
            let mut next = Vec::new();
            let sub = crate::diag::part("lod frontier: cover");
            MERGE_HOLD_QUADS.store(0, std::sync::atomic::Ordering::Relaxed);
            MERGE_HOLD_PICK_TILES.store(0, std::sync::atomic::Ordering::Relaxed);
            self.hold_cap = merge_hold_cap(ahead::speed());
            self.mask_pass.get_mut().unwrap().clear();
            self.cover_flags = CoverFlags::now();
            self.cover_now = Instant::now();
            if let Some(mut r) = self.recorder.take() {
                r.begin(self, selection, &needed);
                self.recorder = Some(r);
            }
            for &root in needed.iter().filter(|k| k.level == self.max_level) {
                self.cover(root, &needed, &mut next);
            }
            let mask_pass = std::mem::take(self.mask_pass.get_mut().unwrap());
            if let Some(mut r) = self.recorder.take() {
                r.end(self, selection, &next, &mask_pass);
                self.recorder = Some(r);
            }
            // chiacraft (merge hold fix): a tile not held in this pass is forgotten (it or its children showed).
            {
                let times = self.hold_times.get_mut().unwrap();
                let held = std::mem::take(&mut times.1);
                times.0.retain(|k, _| held.contains(k));
            }
            // chiacraft (merge hold): what the hold kept over the pick this time, in MB, and its stretches.
            let held_quads = MERGE_HOLD_QUADS.load(std::sync::atomic::Ordering::Relaxed);
            if held_quads > 0 {
                let per_quad = super::world_render::lod_face_bytes() as f64
                    / super::world_render::lod_budget_quads().max(1) as f64;
                let mb = (held_quads as f64 * per_quad / 1048576.0) as f32;
                if self.merge_mb.len() < 100_000 {
                    self.merge_mb.push(mb);
                }
                self.merge_since.get_or_insert(now);
                let tiles = MERGE_HOLD_PICK_TILES.load(std::sync::atomic::Ordering::Relaxed);
                let st = &mut self.merge_stretch;
                *st = (st.0.max(tiles), st.1.max(mb), st.2 + 1);
            } else if let Some(since) = self.merge_since.take() {
                let ms = (now - since).as_millis() as u64;
                self.merge_spans.push(ms);
                // chiacraft (merge hold, 12-11, Manager after tlMHac): one line per stretch let go of, so a
                // hitch can be tied to (or cleared of) the release; short stretches only counted in the 10 s line.
                let (tiles, mb, picks) = std::mem::take(&mut self.merge_stretch);
                let relaxed = std::sync::atomic::Ordering::Relaxed;
                let key_level = MERGE_HOLD_KEY_LEVEL.swap(0, relaxed);
                let kept_level = MERGE_HOLD_KEPT_LEVEL.swap(0, relaxed);
                let nearest = MERGE_HOLD_NEAREST.swap(u64::MAX, relaxed);
                if ms >= 250 {
                    log::info!(
                        "lod merge hold: let go after {ms} ms, {picks} picks, most at once {tiles} tiles, {mb:.1} MB; held for up to L{key_level}, kept tiles up to L{kept_level}, nearest held tile {} b",
                        if nearest == u64::MAX { -1 } else { nearest as i64 }
                    );
                }
            }
            drop(sub);
            let sub = crate::diag::part("lod frontier: change");
            if cut {
                self.frontier.clear();
                self.transitions.clear();
                if cut_keep() {
                    self.first_shown.clear();
                }
            }
            // Release discarded the lens-only meshes and reset the frontier above.
            // These replacements already covered the view. Fading them in as first
            // arrivals would expose the sky across the entire frame.
            if released {
                self.first_shown.clear();
            }
            if animate && !released && !(cut && cut_keep()) {
                // chiacraft (TP1 diagnostic, 12-11): the pick's tree, lent to the pick-cut line and kept for the
                // held tiles' line while any are tracked (`tp_log`), then taken back.
                self.cut_tree = std::mem::take(&mut needed);
                self.change_frontier(next.into_iter().collect(), now);
                needed = std::mem::take(&mut self.cut_tree);
                if !self.tp_held.is_empty() {
                    self.tp_tree = needed.clone();
                }
            } else {
                // Preview, cuts and lens release supply their own transition.
                self.transitions.clear();
                self.frontier = next.into_iter().collect();
            }
            // chiacraft (masked parent): after the shown set changed (a cut starts it afresh).
            if cut {
                self.masked.clear();
            }
            self.masked_update(mask_pass, now);
            drop(sub);
            drop(part);
            // chiacraft (ancestor drop): split tiles let go of are spares to `trim` (their meshes kept
            // only while the far memory has room, oldest used first).
            for k in &self.drop_gone {
                needed.remove(k);
            }
            needed.extend(&self.frontier);
            for (&parent, fade) in &self.transitions {
                needed.insert(parent);
                needed.extend(&fade.fine);
            }
            needed.extend(self.masked.keys());
            self.held_log();
            self.cover_probe();
            self.freed_probe();
            let p = crate::diag::part("lod trim");
            self.trim(&needed, render);
            drop(p);
            let p = crate::diag::part("lod request");
            self.request(far_compute.is_some());
            if let Some(r) = self.recorder.as_mut()
                && !r.write(&self.pending)
            {
                self.recorder = None;
            }
            drop(p);
            log::debug!(target: "load", "lod fov {:.2}, range {}, tiles {}, levels {}..{}, shown {} (finest {:?}), zoom-only resident {}, far GPU {}",
                camera.fov, reach, self.wanted.len(), self.wanted.iter().map(|k| k.level).min().unwrap_or(0), self.max_level,
                self.frontier.len(), self.frontier.iter().map(|k| k.level).min(), self.zoom_only.iter().filter(|k| self.ready.contains_key(k)).count(),
                self.frontier.iter().filter(|key| self.ready.get(key).is_some_and(|t| t.far)).count());
        }
        if !self.near_wait.is_empty() {
            let frontier = &self.frontier;
            let shown_ms = &mut self.near_shown_ms;
            self.near_wait.retain(|k, t| {
                if frontier.contains(k) {
                    if shown_ms.len() < 1 << 16 {
                        shown_ms.push(t.elapsed().as_secs_f32() * 1000.0);
                    }
                    false
                } else {
                    t.elapsed() < Duration::from_secs(30)
                }
            });
        }
        self.pick_why_log(frame_pick_ms);
        // chiacraft (lodall, 12-07, `load` debug): how far ahead the ground is loaded, once a second.
        if crate::log::on(crate::log::Channel::Load, log::Level::Debug) {
            self.log_ahead(world, camera, aspect, view, reach);
            if config::try_by_name("core:lod_level_log").is_some_and(|id| config::get(id) != 0.0) {
                self.log_levels(camera, reach);
            }
        }
        // chiacraft (lod-ab): every far tile the view wants is made and none is being remade
        // (`settled`, testkit's `lod_settled`: shots wait for it, not for luck with the load).
        let floor = self.memory_min_level.min(self.max_level);
        LOD_SETTLED.store(
            self.terrain.is_some()
                // chiacraft (ringbudget, 12-03): not while a failed upload holds the memory floor up:
                // its tiles are coarser than the view wants (fc3c's first C1 shot, 64-block slabs
                // under floor 6, counted settled).
                && self.memory_min_level == 0
                // chiacraft (converge): nor before the still pick (one set for a pose).
                && self.still_pick && self.still_applied && self.pick_pending.is_none()
                // chiacraft (import-wait): nor while an imported dimension's saved columns are awaited.
                && self.import_wait.is_none_or(|(d, _)| d != self.dim)
                && self.pending.is_empty()
                // Ground can be resident while the frontier still shows a coarse
                // parent. Ignore waits for tiles outside the current selection.
                && self.grove_wait.keys().all(|k| !self.wanted_set.contains(k))
                // Stale tiles the view no longer wants wait for the trim, never for a remake.
                && !self.wanted.iter().any(|k| self.stale.contains(k))
                && self.wanted.iter().all(|k| k.level < floor || self.ready.contains_key(k)),
            std::sync::atomic::Ordering::Relaxed,
        );
        if changed || self.hidden != hidden {
            render.invalidate_lod_sun();
            render.lod_shadow_tiles.clear();
            if !hidden {
                render
                    .lod_shadow_tiles
                    .extend(self.frontier.iter().map(|&tile| (tile, 1.0)));
            }
        }
        // chiacraft (lod-redesign, 12-09, part F `core:ho_fades`): the draw list is remade while first fades
        // run (and once more as the last ends), or with nothing else changing a first-shown tile kept the
        // fade value it was last drawn with: part-dithered, see-through, till the next pick.
        let first_running = ho_fades() && !self.first_shown.is_empty() && {
            let first = first_fade_len();
            self.first_shown.retain(|_, t| now - *t < first);
            true
        };
        let masked_running = std::mem::take(&mut self.masked_moving);
        if changed || !self.transitions.is_empty() || self.hidden != hidden || first_running || masked_running {
            self.hidden = hidden;
            if self
                .transitions
                .values()
                .all(|f| now - f.start >= f.duration)
            {
                self.transitions.clear();
            }
            render.lod_draw.clear();
            // chiacraft (masked parent): the far shadow cascade is drawn again when what the masked parents cover changes.
            let masked_before = masked_sig(&render.lod_masked);
            render.lod_masked.clear();
            render.lod_morph.clear();
            self.trim_grounds();
            if !hidden {
                let _part = crate::diag::part("lod draw frontier");
                self.draw_frontier(now, &mut render.lod_draw);
                // chiacraft (masked parent): beside the shown set, with the quadrants each draws.
                self.draw_masked(now, &mut render.lod_masked);
                if masked_sig(&render.lod_masked) != masked_before {
                    render.invalidate_lod_sun();
                }
                // chiacraft (lod-morph): the fading fine tiles' height grids (`morph_grid`).
                for fade in self.transitions.values() {
                    render.lod_morph.extend(fade.morph.iter().cloned());
                }
            }
            // chiacraft (lod-coarsen, 12-07, `core:hole_log`): a fading tile let go mid-fade.
            if !self.transitions.is_empty() && super::world::ClientWorld::hole_log() {
                let gone: Vec<TileKey> = self
                    .transitions
                    .iter()
                    .flat_map(|(&parent, fade)| std::iter::once(parent).chain(fade.fine.iter().copied()))
                    .filter(|k| !self.ready.contains_key(k))
                    .collect();
                for key in gone {
                    self.cut(4, key, now);
                }
            }
        }
        self.check_dropped_cover(hidden);
        self.tp_log();
        // chiacraft (rf1, 12-11, `core:lod_desc_early`): the first far dispatch waits while the biome floors
        // are still being made on their thread, never making them on the frame; the frames it waited logged.
        if desc_early()
            && !render.far_lod.has_description()
            && let Some(terrain) = &self.terrain
        {
            TileTerrain::make_floors_early(terrain);
        }
        let floors_wait = desc_early()
            && !render.far_lod.has_description()
            && self.terrain.as_ref().is_some_and(|t| t.floors_pending())
            && far_compute.is_some();
        if floors_wait
            && render.far_lod.has_build()
            && let Some(n) = self.desc_waited.as_mut()
        {
            *n += 1;
        }
        if let (Some(compute), Some(terrain), false) = (far_compute, &self.terrain, floors_wait) {
            if render.far_lod.has_build()
                && let Some(n) = self.desc_waited.take()
            {
                log::info!(target: "load", "far description: the first far dispatch waited {n} frames for the biome floors");
            }
            // chiacraft (far-tree-cover #9): the forest atlases' texture indices, for the tree layer.
            let forest_tex = render.forest_texture_indices();
            render.far_lod.prepare(
                gpu,
                early,
                frame.slot,
                compute,
                terrain.description.len(),
                terrain.custom.len(),
                // chiacraft (gpu-land tiles): far tiles take the land's CPU heights (`describe_tiles`).
                false,
                || {
                    // chiacraft (rf1): its own part in `slow record` / `update split`.
                    let _p = crate::diag::part("far description");
                    terrain.far_description(c, dim, textures, &forest_tex)
                },
            );
        }
        render.release_empty_pages(gpu);
        // chiacraft (memory-leaks, 12-06): the mesh pool's pages, the process's memory and the far tiles'
        // bookkeeping every 10 s, to see them level off on a long flight (`release_empty_pages`, `trim_asked`).
        if self.pool_logged.is_none_or(|t| t.elapsed().as_secs() >= 10) {
            self.pool_logged = Some(Instant::now());
            let ((faces, faces_empty), (quads, quads_empty)) = render.mesh_pages();
            log::info!(
                "memory: process {}, mesh pool face pages {faces} ({faces_empty} empty), quad pages {quads} ({quads_empty} empty); far tiles asked {}, made_cells {}, ready {}",
                crate::diag::size(crate::diag::memory()),
                self.asked.len(),
                self.made_cells.len(),
                self.ready.len()
            );
        }
    }

    fn memory_pressure(&mut self, key: TileKey, mut remove: impl FnMut(TileKey)) {
        self.settled_plan = None;
        self.refused_at.insert(key, Instant::now());
        if let Some(r) = self.recorder.as_mut() {
            r.refused(key);
        }
        self.churn[7] += 1;
        self.memory_retry = Some(Instant::now() + Duration::from_secs(1));
        self.dirty = true;
        // chiacraft (lod-ab): spare tiles go first; detail drops only when the tiles in view fill
        // the budget by themselves.
        let mut keep: FxHashSet<TileKey> = self.wanted.iter().chain(&self.frontier).copied().collect();
        keep.extend(self.cover_held.keys().copied());
        for (&parent, fade) in &self.transitions {
            keep.insert(parent);
            keep.extend(&fade.fine);
        }
        let spare: Vec<TileKey> = self
            .ready
            .keys()
            .copied()
            .filter(|k| !keep.contains(k))
            .collect();
        if !spare.is_empty() {
            for key in spare {
                self.evict(key, &mut remove);
            }
            return;
        }
        log::debug!(target: "alloc", "LOD tile {key:?} could not be uploaded, reducing detail");
        self.memory_min_level = self
            .memory_min_level
            .max((key.level + 1).min(self.max_level));
        let wait = self
            .memory_recover
            .map_or(Duration::from_secs(10), |(_, w)| (w * 2).min(Duration::from_secs(160)));
        self.memory_recover = Some((Instant::now() + wait, wait));
        self.remembered.clear();
        self.dirty = true;
    }

    /// chiacraft (memsoft, `core:lod_memory_soft`): a far tile's upload failed (`key`, `quads`; `far` a
    /// GPU-made one). No new work for a second (`request`), as before; then room until the budget
    /// with it is under `ROOM_SHARE`: spares (no longer wanted or shown) oldest used first, then
    /// tiles off screen, farthest first, stand-ins or shown alike. A tile on screen or fading stays,
    /// whatever it costs: the next pick asks for less (`select_share` a step lower), farthest splits
    /// first. The floor (`memory_min_level`) is never raised.
    fn memory_soft_fail(&mut self, key: TileKey, quads: usize, far: bool, render: &mut super::world_render::WorldRenderer) {
        self.settled_plan = None;
        self.refused_at.insert(key, Instant::now());
        if let Some(r) = self.recorder.as_mut() {
            r.refused(key);
        }
        self.soft_freed[3] += 1;
        self.churn[7] += 1;
        self.reclaim_soft_room(key, quads, far, render);
        // Only stall new requests on an actual refusal. When make_room saved
        // the upload, the smaller pick can start filling in on this frame.
        self.memory_retry = Some(Instant::now() + Duration::from_secs(1));
        self.soft_backoff();
    }

    // Evicting wanted tiles without lowering the selection budget requests the
    // same tiles on the next pick. Back off even when we saved the upload.
    fn soft_backoff(&mut self) {
        self.dirty = true;
        self.select_share = (self.select_share - SOFT_SHARE_STEP).max(SOFT_SHARE_MIN);
        self.soft_checked.get_or_insert_with(Instant::now);
        self.soft_calm = Some(Instant::now());
        // chiacraft (headroom climb): a failure soon after a step up: that step did not fit.
        if self
            .soft_lifted
            .take()
            .is_some_and(|t| t.elapsed() < SOFT_TRIAL)
        {
            self.soft_wait = (self.soft_wait * 2).min(SOFT_WAIT_MAX);
        }
    }

    // Reuse the failure path's visibility and transition protections before an upload
    // that cannot fit. Preserve the finished mesh and the tile being replaced.
    fn reclaim_soft_room(&mut self, key: TileKey, quads: usize, far: bool, render: &mut super::world_render::WorldRenderer) {
        let enough = |r: &super::world_render::WorldRenderer| r.lod_share_after(key, quads, far) <= ROOM_SHARE;
        let mut fading: FxHashSet<TileKey> = FxHashSet::default();
        for (&parent, fade) in &self.transitions {
            fading.insert(parent);
            fading.extend(&fade.fine);
        }
        // The ordered request list would make this a linear scan per resident tile.
        let wanted: FxHashSet<_> = self.wanted.iter().copied().collect();
        let mut spare: Vec<(u64, u32, TileKey)> = self
            .ready
            .iter()
            .filter(|(k, _)| {
                **k != key
                    && !fading.contains(k)
                    && !wanted.contains(k)
                    && !self.frontier.contains(k)
                    && !self.standin.contains(k)
                    && !self.cover_held.contains_key(k)
            })
            .map(|(&k, t)| (t.last_used, k.level, k))
            .collect();
        spare.sort_unstable();
        for (_, _, old) in spare {
            if enough(render) {
                break;
            }
            if self.evict(old, |k| render.remove_lod(k)) {
                self.soft_freed[0] += 1;
            }
        }
        if !enough(render) && self.wanted_at.is_some() {
            let off: Vec<TileKey> = self.ready.keys().copied().filter(|k| *k != key && !fading.contains(k)).collect();
            let gap_free = self.gap_free(&off);
            let p = self.wanted_at.map_or(glam::DVec2::ZERO, |v| glam::DVec2::new(v.pos.x, v.pos.z));
            let mut off: Vec<(std::cmp::Reverse<u64>, TileKey)> = off
                .into_iter()
                .filter(|k| gap_free.contains(k))
                .map(|k| (std::cmp::Reverse(k.distance(p).0.to_bits()), k))
                .collect();
            off.sort_unstable();
            let mut freed = FxHashSet::default();
            for (_, k) in off {
                if enough(render) {
                    break;
                }
                if !self.evict(k, |key| render.remove_lod(key)) {
                    continue;
                }
                let standin = self.standin.remove(&k);
                self.soft_freed[if standin { 1 } else { 2 }] += 1;
                freed.insert(k);
            }
            if !freed.is_empty() {
                self.wanted.retain(|k| !freed.contains(k));
                self.wanted_set.retain(|k| !freed.contains(k));
            }
        }
    }

    /// chiacraft (memsoft, 12-10, tlTIPac's near collapses): of `keys`, those that may go without a gap on
    /// screen: past the cubes' load reach, off screen, and the box of what would show in their place (the
    /// nearest ready ancestor, with its own heights) off screen too. A parent counts as covered only by all
    /// four children (`hole`, the frontier), so freeing one child behind the camera put the coarse parent
    /// over its siblings on screen: the near view fell to flat coarse tiles for 0.7-1.7 s after each failure.
    /// The view is the last pick's, so boxes are widened by `LAG` blocks for the camera's move since.
    fn gap_free(&self, keys: &[TileKey]) -> FxHashSet<TileKey> {
        const LAG: f64 = 64.0;
        let Some(view) = self.wanted_at else { return FxHashSet::default() };
        let planes = super::world_render::projection_planes(view.projection);
        let p = glam::DVec2::new(view.pos.x, view.pos.z);
        let reach = f64::from((self.half + 1) * 16);
        // chiacraft (free cover, 12-11, `core:lod_free_cover`): the margin as far as the camera moves while a tile
        // freed now would be made again (tlJT21bc 10x: freed 542.26 s, on screen as sky 0.57 s later, ~64 b on).
        let lag = if free_cover() {
            (LAG + ahead::velocity().length() * (self.arrive_ms / 1000.0)).clamp(LAG, 512.0)
        } else {
            LAG
        };
        let off_screen_by = |o: IVec2, size: i32, y: (i32, i32), lag: f64| {
            let min = (DVec3::new(o.x as f64 - lag, y.0 as f64, o.y as f64 - lag) - view.pos).as_vec3();
            let max = (DVec3::new((o.x + size) as f64 + lag, y.1 as f64, (o.y + size) as f64 + lag) - view.pos).as_vec3();
            view.area(min, max, &planes) <= 0.0
        };
        let off_screen = |o: IVec2, size: i32, y: (i32, i32)| off_screen_by(o, size, y, LAG);
        let shown_instead = |k: TileKey| {
            let mut up = k;
            while up.level < self.max_level {
                up = up.parent();
                if let Some(t) = self.ready.get(&up) {
                    return Some((up, t.y));
                }
            }
            None
        };
        keys.iter()
            .copied()
            .filter(|&k| {
                let Some(tile) = self.ready.get(&k) else { return true };
                // chiacraft (standin-local): never a root under `core:lod_standin_local`: nothing stands above it,
                // and a missing root sent the pick into stand-ins (tlDTac 538.5-539.8 s).
                if k.level >= self.max_level && standin_local() {
                    return false;
                }
                let instead = shown_instead(k);
                if !(k.distance(p).0 >= reach
                    && off_screen(k.origin(), k.size(), tile.y)
                    && instead.is_none_or(|(up, y)| off_screen(up.origin(), up.size(), y)))
                {
                    return false;
                }
                // chiacraft (free cover, 12-11): a shown tile goes only with a made ancestor to stand in. With none,
                // its place went to nothing: tlJT21bc 10x f788-801, a square of sky in the sea floor 0.57 s after a
                // memory soft round freed 611 shown tiles off screen.
                if instead.is_none() && self.frontier.contains(&k) {
                    FREE_NO_COVER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    return false;
                }
                if lag > LAG
                    && !(off_screen_by(k.origin(), k.size(), tile.y, lag)
                        && instead.is_none_or(|(up, y)| off_screen_by(up.origin(), up.size(), y, lag)))
                {
                    FREE_LAG_KEPT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    return false;
                }
                true
            })
            .collect()
    }

    /// chiacraft (memsoft): a ready tile let go for room. A shown tile goes only when nothing on screen would
    /// fall to a coarser tile (`gap_free`, tested against what is ready now, after this pass's earlier frees);
    /// otherwise the removal is refused and counted (`lod held`'s ancestor gap refusals, or `lod gap guard`
    /// with the drop off). At every setting since 12-11 (Manager): under the drop key only, tlSLac's 10x leg
    /// freed 579 tiles after an upload failure and a far strip 2.2 km out showed sky for 0.3 s (f830-846).
    fn evict(&mut self, k: TileKey, remove: impl FnOnce(TileKey)) -> bool {
        // Candidate lists can predate the hold, even within one eviction pass.
        // chiacraft (fold merge, 12-11): a masked parent is drawn too (beside `frontier`, over the quadrants its
        // children leave): freed, those quadrants showed nothing. Only `make_room` kept it before.
        if self.cover_held.contains_key(&k) || self.masked.contains_key(&k) || !self.ready.contains_key(&k) {
            return false;
        }
        let shown = self.frontier.contains(&k);
        if shown {
            if !self.gap_free(&[k]).contains(&k) {
                self.drop_counts[2] += 1;
                return false;
            }
            let Some(up) = self.ready_ancestor(k) else { return false };
            // Do not extend the original deadline under sustained pressure.
            self.cover_held.entry(up).or_insert_with(|| (Instant::now(), Vec::new())).1.push(k);
        }
        if super::world::ClientWorld::hole_log() {
            let now = Instant::now();
            self.room_freed_at.insert(k, now);
            if shown {
                self.freed_shown.insert(k, now);
            }
        }
        self.ready.remove(&k);
        self.grove_due.remove(&k);
        self.remake_hold.remove(&k);
        self.remake_retry.remove(&k);
        self.grove_wait.remove(&k);
        self.remembered.remove(&k);
        if !self.pending.contains(&k) {
            self.zoom_only.remove(&k);
        }
        remove(k);
        self.churn[6] += 1;
        true
    }

    fn change_frontier(&mut self, next: FxHashSet<TileKey>, now: Instant) {
        // Reuse the same changes for diagnostics, visibility history, parent
        // matching and first fades. Both sets stay fixed through this pass.
        let departed: Vec<_> = self.frontier.difference(&next).copied().collect();
        if departed.is_empty() && self.frontier.len() == next.len() {
            return;
        }
        let arrived: Vec<_> = next.difference(&self.frontier).copied().collect();
        // chiacraft (ancestor drop, 12-10, tlACFac 540.48 s: one pick took 166 shown tiles, near bands too):
        // shown tiles that left in one change for a coarser tile, counted and logged when more than 32 and
        // 5% of the shown set (`lod held`'s one-pick cuts), with those within 512 blocks.
        if drop_covered() || flap_log() {
            let p = self
                .wanted_at
                .map_or(glam::DVec2::ZERO, |v| glam::DVec2::new(v.pos.x, v.pos.z));
            let (mut cut, mut near) = (0u64, 0u64);
            // chiacraft (TP1 diagnostic, 12-11): the coarser tiles that took their place, and the tiles that left.
            let mut took: FxHashMap<TileKey, u32> = FxHashMap::default();
            let mut left = Vec::new();
            for &key in &departed {
                let mut up = key;
                while up.level < self.max_level {
                    up = up.parent();
                    if next.contains(&up) {
                        cut += 1;
                        near += u64::from(key.distance(p).0 < 512.0);
                        *took.entry(up).or_default() += 1;
                        left.push(key);
                        break;
                    }
                }
            }
            // chiacraft (cut split, 12-11, Manager): by kind. A fallback cut (the taker split in the pick's tree) is
            // a fault, the pass line; a rule merge (not split) is the distance rule after the camera moved, counted
            // with its range (tfallCAPn1 581.8 s and 597.0 s: 1164 and 1248 L0s into L1s 1.2-2 km out).
            let (mut fallback, mut fallback_near, mut rule) = (0u64, 0u64, 0u64);
            let mut range = (f64::MAX, 0.0f64);
            for &key in &left {
                let mut up = key.parent();
                while !next.contains(&up) {
                    up = up.parent();
                }
                let d = key.distance(p).0;
                if up.children().iter().any(|c| self.cut_tree.contains(c)) {
                    fallback += 1;
                    fallback_near += u64::from(d < 512.0);
                } else {
                    rule += 1;
                    range = (range.0.min(d), range.1.max(d));
                }
            }
            let big = |n: u64| n > 32 && n as f64 > 0.05 * self.frontier.len() as f64;
            if big(fallback) {
                self.cut_kinds[0] += 1;
                self.cut_kinds[1] += fallback_near;
            }
            if big(rule) {
                self.cut_kinds[2] += 1;
                self.cut_kinds[3] += rule;
                self.rule_range = (self.rule_range.0.min(range.0), self.rule_range.1.max(range.1));
            }
            if cut > 32 && cut as f64 > 0.05 * self.frontier.len() as f64 {
                self.drop_counts[3] += 1;
                self.drop_counts[4] += near;
                // The largest five: level, position, near edge, tiles taken; split in the pick's tree or not, and
                // when split why its children didn't cover: in the tree but not ready, ready but waiting for
                // groves (`showable`), else a grandchild short.
                let mut top: Vec<(TileKey, u32)> = took.into_iter().collect();
                top.sort_unstable_by_key(|&(k, n)| (std::cmp::Reverse(n), k.level, k.x, k.z));
                let named: Vec<String> = top
                    .iter()
                    .take(5)
                    .map(|&(k, n)| {
                        let kids: Vec<TileKey> = k.children().into_iter().filter(|c| self.cut_tree.contains(c)).collect();
                        let unready = kids.iter().filter(|c| !self.ready.contains_key(c)).count();
                        let groves = kids.iter().filter(|c| self.ready.contains_key(c) && self.grove_wait.contains_key(c)).count();
                        let what = if kids.is_empty() {
                            " (not split in the tree)".to_string()
                        } else {
                            format!(" (split: {} children, {unready} not ready, {groves} waiting for groves)", kids.len())
                        };
                        format!("L{} {} {} {:.0} b took {n}{what}", k.level, k.x, k.z, k.distance(p).0)
                    })
                    .collect();
                let rule_at = if rule > 0 { format!(" ({:.0}-{:.0} b)", range.0, range.1) } else { String::new() };
                log::info!(
                    "lod pick cut: {cut} shown tiles left in one pick for a coarser one, {near} within 512 blocks: {fallback} by fallback ({fallback_near} within 512), {rule} by rule merge{rule_at} (shown {} -> {}, pick share {:.2}); {} coarser tiles: {}",
                    self.frontier.len(),
                    next.len(),
                    self.select_share,
                    top.len(),
                    named.join(", ")
                );
                // Tracked till shown again (`tp_log`), at most 4096.
                for key in left {
                    if self.tp_held.len() < 4096 {
                        self.tp_held.entry(key).or_insert(now);
                    }
                }
            }
        }
        if flap_log() {
            let _log = crate::diag::part("lod log lines");
            let p = self
                .wanted_at
                .map_or(glam::DVec2::ZERO, |v| glam::DVec2::new(v.pos.x, v.pos.z));
            for &key in &arrived {
                if let Some(&t) = self.left_at.get(&key)
                    && now - t < Duration::from_secs(2)
                {
                    let (near, far) = key.distance(p);
                    log::info!(
                        "lod flap: L{} {} {} back after {:.0} ms, {:.0}-{:.0} blocks away, shown {} -> {}",
                        key.level,
                        key.x,
                        key.z,
                        (now - t).as_secs_f64() * 1e3,
                        near,
                        far,
                        self.frontier.len(),
                        next.len()
                    );
                }
            }
        }
        // chiacraft (lod-ab, 12-01): when each tile last left the shown set, for the flap log and for
        // `trim`, which keeps a tile shown within `core:lod_trim_recent_ms` (`trim_recent`).
        let window = trim_recent().max(Duration::from_secs(2));
        for &key in &departed {
            self.left_at.insert(key, now);
        }
        self.left_at.retain(|_, t| now - *t < window);
        let mut old = std::mem::take(&mut self.transitions);
        let new_duration = fade_len();
        old.retain(|_, fade| !new_duration.is_zero() && now - fade.start < fade.duration);
        let mut groups: FxHashMap<TileKey, (bool, Vec<TileKey>)> = FxHashMap::default();
        let top = self.max_level.max(
            old.keys()
                .chain(&self.frontier)
                .map(|k| k.level)
                .max()
                .unwrap_or(0),
        );
        let ancestor = |mut key: TileKey, has: &dyn Fn(&TileKey) -> bool| {
            let mut found = None;
            while key.level < top {
                key = key.parent();
                if has(&key) {
                    found = Some(key);
                }
            }
            found
        };
        // Frontiers are disjoint covers. An unchanged tile cannot have an
        // ancestor in the previous frontier. Its only possible fading ancestor
        // is already recorded, so walk the tree only for newly visible tiles.
        for (&parent, fade) in &old {
            if fade.refining {
                for &key in &fade.fine {
                    if next.contains(&key) {
                        groups.entry(parent).or_insert_with(|| (true, Vec::new())).1.push(key);
                    }
                }
            }
        }
        for &key in &arrived {
            if let Some(parent) = ancestor(key, &|k| self.frontier.contains(k) || old.contains_key(k)) {
                groups
                    .entry(parent)
                    .or_insert_with(|| (true, Vec::new()))
                    .1
                    .push(key);
            }
        }
        let log_cuts = super::world::ClientWorld::hole_log();
        let mut dropped = Vec::new();
        // chiacraft (farbook 12-07, `core:cut_log_set`): the hole log's "no finer tile takes its place"
        // test against every ancestor of the next set, made once, not a scan of `next` per dropped
        // tile (O(n x m): 180-320 ms frames while a world loads with `core:hole_log` on). The same cuts.
        let mut above_next: Option<FxHashSet<TileKey>> = None;
        let cut_set = log_cuts && flag("core:cut_log_set");
        for &key in &departed {
            if let Some(parent) = ancestor(key, &|k| next.contains(k)) {
                groups
                    .entry(parent)
                    .or_insert_with(|| (false, Vec::new()))
                    .1
                    .push(key);
            } else if log_cuts
                && !old.contains_key(&key)
                && !if cut_set {
                    above_next
                        .get_or_insert_with(|| {
                            let mut above = FxHashSet::default();
                            for &n in &next {
                                let mut k = n;
                                while k.level < top {
                                    k = k.parent();
                                    if !above.insert(k) {
                                        break;
                                    }
                                }
                            }
                            above
                        })
                        .contains(&key)
                } else {
                    next.iter()
                        .any(|n| n.level < key.level && ancestor(*n, &|k| *k == key).is_some())
                }
            {
                // chiacraft (lod-coarsen, 12-07): neither a coarser nor a finer tile takes its place.
                dropped.push(key);
            }
        }
        for key in dropped {
            self.cut(3, key, now);
            if super::world::ClientWorld::hole_log() {
                self.dropped_probe(key, now);
            }
        }
        for (parent, fade) in old
            .iter()
            .filter(|(p, f)| !f.refining && next.contains(p))
        {
            groups
                .entry(*parent)
                .or_insert_with(|| (false, fade.fine.clone()));
        }
        let fades_part = crate::diag::part("lod frontier: fades");
        let area = |key: TileKey| 1u64 << (key.level * 2);
        let mut solid = next.clone();
        let mut groups: Vec<_> = groups.into_iter().collect();
        groups.sort_unstable_by_key(|(k, _)| std::cmp::Reverse(k.level));
        // chiacraft (rf13, 12-11, `core:morph_fast` / `core:morph_par`, off until proven): the morph grids
        // to make gathered across the groups and made after them (`make_morph`), not one by one inside
        // each group: ~400 in one frame after a flight held the frame thread ~23 ms (RF6/RF9c/RF10c).
        let morph_new = morph_on() && (opt_in("core:morph_fast") || opt_in("core:morph_par"));
        let mut pending: Vec<(TileKey, MorphSlots)> = Vec::new();
        let mut morph_stats = MorphStats::default();
        for (parent, (refining, fine)) in groups {
            // At the inner/outer radius only part of the parent may belong to either view.
            // chiacraft (lod-coarsen, 12-07, `core:lod_coarsen_fade`): a coarser tile still fades in
            // over the finer ones that leave, which stay drawn in the dither's complement until it
            // has; where they never covered it, it comes in through the dither from nothing.
            // chiacraft (partfade, 12-09): a refine over part of the parent fades too (`partial_refine_fade`): its
            // parent stays in the dither's complement, and where no child takes its place (past the reach,
            // all fog there; in the hide disc, under the cubes' mask) it dithers out instead of going at once.
            let partial_ok = if refining { partial_refine_fade() } else { coarsen_fade() };
            if fine.iter().map(|&k| area(k)).sum::<u64>() != area(parent) && !partial_ok {
                if !refining && log_cuts {
                    self.cut(0, parent, now);
                }
                continue;
            }
            if ancestor(parent, &|k| self.transitions.contains_key(k)).is_some() {
                if !refining && log_cuts {
                    self.cut(1, parent, now);
                }
                continue;
            }
            let (start, duration) = match old.get(&parent) {
                Some(f) if f.refining == refining => (f.start, f.duration),
                // Reverse at the same coverage, even if the frame budget changed.
                Some(f) => (now - (f.duration - (now - f.start)), f.duration),
                None => (now, new_duration),
            };
            if now - start >= duration {
                if !refining && log_cuts {
                    self.cut(2, parent, now);
                }
                continue;
            }
            if refining {
                for k in &fine {
                    solid.remove(k);
                }
            } else {
                solid.remove(&parent);
            }
            // chiacraft (lodall, 12-07, fz1): a fade going on over the same tiles keeps its grids; only
            // tiles without one yet (no ground then) are tried again. Rebuilt for every running fade at
            // each frontier change, they took 93-137 ms a frame while an imported world's far index
            // came in (`update lod frontier`, Near/far handover's fz1).
            // chiacraft (farbook 12-08, `core:morph_hoist`): with one, the fade's fine tiles are found by
            // key (`FineIndex`), not by searching them per tile and per grid cell. A coarsening fade lays
            // one parent over many fine tiles, so the search was (fine tiles)^2 x 1156 cells: fb4's
            // 162-184 ms `lod frontier: morph` frames as a world opens. The same grids.
            let hoist = flag("core:morph_hoist");
            // Small groups are usually four siblings. Only build a set
            // when there is a previous fade large enough to justify one.
            let fine_set: Option<FxHashSet<TileKey>> = (hoist && fine.len() > 8 && old.contains_key(&parent))
                .then(|| fine.iter().copied().collect());
            let kept = old.get(&parent).filter(|f| {
                f.refining == refining
                    && f.fine.len() == fine.len()
                    && match &fine_set {
                        Some(set) => f.fine.iter().all(|k| set.contains(k)),
                        None => f.fine.iter().all(|k| fine.contains(k)),
                    }
            });
            let morph_part = crate::diag::part("lod frontier: morph");
            morph_stats.note_group(parent, refining, fine.len());
            let morph = if morph_new {
                // A kept grid as before; the others left to `make_morph`, in the fine tiles' order.
                let previous = kept.map_or(&[][..], |f| &f.morph[..]);
                if previous.len() == fine.len() && previous.iter().map(|(k, _)| k).eq(fine.iter()) {
                    // Same ordered set with all heights present. No index,
                    // pending slots or second lookup for an unchanged fade.
                    morph_stats.kept += previous.len();
                    previous.to_vec()
                } else {
                    let had: Option<FxHashMap<_, _>> = (previous.len() > 8)
                        .then(|| previous.iter().map(|(k, grid)| (*k, grid)).collect());
                    let slots: MorphSlots = fine.iter().map(|&k| {
                        let grid = match &had {
                            Some(map) => map.get(&k).copied(),
                            None => previous.iter().find(|(key, _)| *key == k).map(|(_, grid)| grid),
                        };
                        (k, grid.cloned())
                    }).collect();
                    morph_stats.kept += slots.iter().filter(|s| s.1.is_some()).count();
                    pending.push((parent, slots));
                    Vec::new()
                }
            } else if morph_on() {
                let index = hoist.then(|| FineIndex::new(&self.grounds, &fine));
                let had: Option<FxHashMap<TileKey, &Arc<[i32]>>> = kept
                    .filter(|_| hoist)
                    .map(|f| f.morph.iter().map(|(k, g)| (*k, g)).collect());
                fine.iter()
                    .filter_map(|&k| {
                        let had = match &had {
                            Some(map) => map.get(&k).map(|&g| g.clone()),
                            None => kept
                                .and_then(|f| f.morph.iter().find(|(m, _)| *m == k))
                                .map(|(_, g)| g.clone()),
                        };
                        let had = match had {
                            Some(g) => {
                                morph_stats.kept += 1;
                                Some(g)
                            }
                            None => {
                                let t = Instant::now();
                                let g = self.morph_grid(parent, k, &fine, index.as_ref());
                                morph_stats.made += 1;
                                morph_stats.serial += t.elapsed();
                                g
                            }
                        };
                        Some((k, had?))
                    })
                    .collect()
            } else {
                Vec::new()
            };
            drop(morph_part);
            self.transitions
                .insert(parent, Fade { fine, refining, start, duration, morph });
        }
        if !pending.is_empty() {
            let _morph_part = crate::diag::part("lod frontier: morph");
            self.make_morph(pending, &mut morph_stats);
        }
        morph_stats.log();
        // chiacraft (lod-handover, 12-07): a tile new to the shown set that no fade brings in (as a
        // refining child or a coarsening parent) would appear in one frame: it comes out of the fog.
        drop(fades_part);
        let _first_part = crate::diag::part("lod frontier: first shown");
        let first = first_fade_len();
        self.first_shown
            .retain(|k, t| now - *t < first && next.contains(k));
        if !first.is_zero() {
            // chiacraft (farbook 12-08, `core:first_shown_set`): the tiles a fade brings in, gathered
            // once, not every fade (and its fine tiles) searched per new tile: O(new x fades) was the
            // 170-190 ms `lod frontier: change` frame as a world opens (fb2, every arm). The same set.
            let fading: Option<FxHashSet<TileKey>> = flag("core:first_shown_set").then(|| {
                let mut set = FxHashSet::default();
                for (&parent, fade) in &self.transitions {
                    if fade.refining {
                        set.extend(fade.fine.iter().copied());
                    } else {
                        set.insert(parent);
                    }
                }
                set
            });
            for &key in &arrived {
                let fading_in = match &fading {
                    Some(set) => set.contains(&key),
                    None => self
                        .transitions
                        .iter()
                        .any(|(&parent, fade)| if fade.refining { fade.fine.contains(&key) } else { parent == key }),
                };
                if !fading_in {
                    self.first_shown.insert(key, now);
                }
            }
        }
        self.solid.clear();
        self.solid.extend(solid);
        self.frontier = next;
    }

    /// chiacraft (lod-morph): fine tile `key`'s height grid while it fades over `parent` (with the
    /// other tiles of the fade, `fine`): `lod_draw` MORPH's header, then for each of its cells -1..=32
    /// its ground's top and its parent's less that, or past the parent. None without both grounds.
    fn morph_grid(&self, parent: TileKey, key: TileKey, fine: &[TileKey], index: Option<&FineIndex>) -> Option<Arc<[i32]>> {
        use crate::gpu_layout::{lod_draw as d, lod_face as l};
        let parent_ground = self.grounds.get(&parent)?;
        self.grounds.get(&key)?;
        let inside = |k: TileKey, p: IVec2| {
            let o = k.origin();
            p.x >= o.x && p.y >= o.y && p.x < o.x + k.size() && p.y < o.y + k.size()
        };
        let top = |k: TileKey, ground: &[i16], p: IVec2| {
            let c = (p - k.origin()) >> k.level as i32;
            Some(ground[(c.y * CELLS + c.x) as usize]).filter(|&t| t != NO_GROUND)
        };
        let side = d::MORPH_SIDE as i32;
        let mut grid = vec![0i32; d::MORPH_VEC4S as usize * 4];
        grid[0] = 1 << key.level.min(d::PACKED_LEVEL);
        grid[1] = if key.level == 0 { l::DETAIL_PAD as i32 } else { 0 };
        let s = 1i32 << key.level;
        let origin = key.origin();
        for j in -1..side - 1 {
            for i in -1..side - 1 {
                let p = origin + IVec2::new(i * s + s / 2, j * s + s / 2);
                let word = if !inside(parent, p) {
                    i32::MIN
                } else {
                    let own = if let Some(index) = index {
                        index.find(p).and_then(|(k, g)| top(k, g, p))
                    } else {
                        fine.iter()
                            .find(|&&k| inside(k, p))
                            .and_then(|&k| top(k, self.grounds.get(&k)?, p))
                    };
                    match own {
                        None => NO_GROUND as u16 as i32,
                        Some(t) => {
                            let lift = top(parent, parent_ground, p).map_or(0, |pt| (pt as i32 - t as i32).clamp(-32767, 32767));
                            (lift << 16) | t as u16 as i32
                        }
                    }
                };
                grid[4 + ((j + 1) * side + i + 1) as usize] = word;
            }
        }
        Some(grid.into())
    }

    /// chiacraft (rf13, 12-11): the morph grids `update_frontier` left to make (`pending`: each fade's
    /// fine tiles in order, a kept grid or none), made and put in the fades. `core:morph_fast`: a
    /// group's fine index made only when it has a grid to make, and a grid's cells inside its own tile
    /// read from that tile's ground directly (fine tiles don't overlap, so that is the tile the index
    /// finds): only the 132 border cells look up the tile under them. `core:morph_par`: 32 grids or
    /// more shared with frame helpers. The same grids either way.
    fn make_morph(&mut self, pending: Vec<(TileKey, MorphSlots)>, stats: &mut MorphStats) {
        let fast = opt_in("core:morph_fast");
        let hoist = flag("core:morph_hoist");
        let grounds = &self.grounds;
        let fines: Vec<&[TileKey]> = pending
            .iter()
            .map(|(p, _)| self.transitions.get(p).map_or(&[][..], |f| &f.fine[..]))
            .collect();
        // GPU-only terrain can have no CPU heights at either end of a
        // transition. Count only buildable grids toward the parallel threshold.
        // Missing slots stay empty and are reconsidered on the next update.
        let mut jobs = Vec::new();
        let mut indexes = Vec::with_capacity(pending.len());
        for (g, (parent, slots)) in pending.iter().enumerate() {
            let start = jobs.len();
            if grounds.contains_key(parent) {
                for (i, (key, grid)) in slots.iter().enumerate() {
                    if grid.is_none() && grounds.contains_key(key) {
                        jobs.push((g, i));
                    }
                }
            }
            indexes.push((hoist && jobs.len() > start).then(|| FineIndex::new(grounds, fines[g])));
        }
        let make = |&(g, i): &(usize, usize)| {
            let t = Instant::now();
            let (parent, slots) = &pending[g];
            let grid = Self::morph_grid_in(grounds, *parent, slots[i].0, fines[g], indexes[g].as_ref(), fast);
            (g, i, grid, t.elapsed())
        };
        let wall = Instant::now();
        let par = opt_in("core:morph_par") && jobs.len() >= 32;
        // The render thread participates. It can complete the entire
        // burst if helpers are late, without waiting for a global pool
        // slot. Keep the slot assignments in submission order.
        let made: Vec<_> = if par {
            crate::frame_par(jobs.len(), &|i| make(&jobs[i]))
        } else {
            jobs.iter().map(make).collect()
        };
        stats.wall_new += wall.elapsed();
        stats.par |= par;
        drop(indexes);
        let mut pending = pending;
        for (g, i, grid, took) in made {
            stats.made += 1;
            stats.serial += took;
            pending[g].1[i].1 = grid;
        }
        for (parent, slots) in pending {
            if let Some(fade) = self.transitions.get_mut(&parent) {
                fade.morph = slots.into_iter().filter_map(|(k, g)| Some((k, g?))).collect();
            }
        }
    }

    /// chiacraft (rf13): `morph_grid` over `grounds` (no `self`, for the pool); `fast` reads a cell
    /// inside `key` from `key`'s own ground.
    fn morph_grid_in(
        grounds: &FxHashMap<TileKey, Arc<[i16]>>,
        parent: TileKey,
        key: TileKey,
        fine: &[TileKey],
        index: Option<&FineIndex>,
        fast: bool,
    ) -> Option<Arc<[i32]>> {
        use crate::gpu_layout::{lod_draw as d, lod_face as l};
        let parent_ground = grounds.get(&parent)?;
        let own_ground = grounds.get(&key)?;
        let inside = |k: TileKey, p: IVec2| {
            let o = k.origin();
            p.x >= o.x && p.y >= o.y && p.x < o.x + k.size() && p.y < o.y + k.size()
        };
        let top = |k: TileKey, ground: &[i16], p: IVec2| {
            let c = (p - k.origin()) >> k.level as i32;
            Some(ground[(c.y * CELLS + c.x) as usize]).filter(|&t| t != NO_GROUND)
        };
        let side = d::MORPH_SIDE as i32;
        // Allocate directly in the retained grid. The padded last
        // words remain zero, as in the serial reference.
        let mut result: Arc<[i32]> = std::iter::repeat_n(0i32, d::MORPH_VEC4S as usize * 4).collect();
        let grid = Arc::get_mut(&mut result).unwrap();
        grid[0] = 1 << key.level.min(d::PACKED_LEVEL);
        grid[1] = if key.level == 0 { l::DETAIL_PAD as i32 } else { 0 };
        let s = 1i32 << key.level;
        let origin = key.origin();
        let pack = |t: i16, pt: i16| {
            let lift = if t == NO_GROUND || pt == NO_GROUND { 0 } else { (pt as i32 - t as i32).clamp(-32767, 32767) };
            (lift << 16) | t as u16 as i32
        };
        // Border samples can belong to differently sized neighbours.
        // Keep their original world-space search, including outside sentinels.
        let sample = |i: i32, j: i32| {
            let p = origin + IVec2::new(i * s + s / 2, j * s + s / 2);
            if !inside(parent, p) {
                return i32::MIN;
            }
            let own = if let Some(index) = index {
                index.find(p).and_then(|(k, g)| top(k, g, p))
            } else {
                fine.iter().find(|&&k| inside(k, p)).and_then(|&k| top(k, grounds.get(&k)?, p))
            };
            pack(own.unwrap_or(NO_GROUND), top(parent, parent_ground, p).unwrap_or(NO_GROUND))
        };
        let direct = fast && key.ancestor_at(parent.level) == parent;
        let local = origin - parent.origin() + IVec2::splat(s / 2);
        for (r, row) in grid[4..].chunks_exact_mut(side as usize).enumerate() {
            let j = r as i32 - 1;
            if !direct || !(0..CELLS).contains(&j) {
                for (c, word) in row.iter_mut().enumerate() {
                    *word = sample(c as i32 - 1, j);
                }
                continue;
            }
            row[0] = sample(-1, j);
            row[side as usize - 1] = sample(CELLS, j);
            // The interior belongs entirely to this tile. Select one
            // parent row, then advance in local coordinates across it.
            let py = (local.y + j * s) >> parent.level;
            let coarse = &parent_ground[(py * CELLS) as usize..];
            let fine_row = &own_ground[(j * CELLS) as usize..];
            for i in 0..CELLS as usize {
                let px = (local.x + i as i32 * s) >> parent.level;
                row[i + 1] = pack(fine_row[i], coarse[px as usize]);
            }
        }
        Some(result)
    }

    /// chiacraft (lod-morph): lets go of the grounds no fade can use (`grounds`). A fade is a shown
    /// tile and its children or grandchildren (refining), or shown tiles and their parent or
    /// grandparent (coarsening), so only those keep theirs: the shown set's tiles, their two levels
    /// of ancestors, the tiles one or two levels under a shown tile, and the running fades' tiles.
    /// Every made tile kept its ground before (lodall 12-07, lm1 at Ultra: 15-17k tiles, 30-34 MB);
    /// a tile let go of that fades in later does so without the slide, as with morph off.
    fn trim_grounds(&mut self) {
        let n = self.grounds.len();
        if n / 1024 > self.grounds_peak / 1024 {
            log::debug!(target: "load", "lod morph grounds peak {n} tiles ({:.1} MB CPU)", (n * 2048) as f64 / 1048576.0);
        }
        self.grounds_peak = self.grounds_peak.max(n);
        if !morph_on() {
            self.grounds.clear();
            self.grounds_kept = 0;
            return;
        }
        if n <= self.grounds_kept + 512 {
            return;
        }
        let mut near: FxHashSet<TileKey> = FxHashSet::default();
        for &k in &self.frontier {
            let p = k.parent();
            near.extend([k, p, p.parent()]);
        }
        for (&p, fade) in &self.transitions {
            near.insert(p);
            near.extend(fade.fine.iter().copied());
        }
        let (ready, frontier) = (&self.ready, &self.frontier);
        self.grounds.retain(|k, _| {
            ready.contains_key(k) && (near.contains(k) || frontier.contains(&k.parent()) || frontier.contains(&k.parent().parent()))
        });
        self.grounds_kept = self.grounds.len();
        log::debug!(
            target: "load",
            "lod morph grounds trimmed {n} -> {} tiles ({:.1} MB CPU)",
            self.grounds_kept,
            (self.grounds_kept * 2048) as f64 / 1048576.0
        );
    }

    /// chiacraft (lod-coarsen, 12-07, `core:hole_log`): a far tile that left the picture in one
    /// frame, and why (`CUT_WHY`): a line per tile for the first `CUT_LINES`, then a count a second.
    fn cut(&mut self, why: usize, key: TileKey, now: Instant) {
        const CUT_LINES: u32 = 200;
        self.cuts[why] += 1;
        if self.cut_lines < CUT_LINES {
            self.cut_lines += 1;
            let far = self
                .wanted_at
                .map_or(0.0, |v| key.distance(glam::DVec2::new(v.pos.x, v.pos.z)).0);
            log::info!("lod cut: L{} {} {} {:.0} blocks away: {}", key.level, key.x, key.z, far, CUT_WHY[why]);
        }
        if self
            .cut_logged
            .is_none_or(|t| now - t >= Duration::from_secs(1))
        {
            let c = self.cuts;
            log::info!(
                "lod cuts (1 s+): {} part, {} under fading, {} reversed, {} dropped, {} not made, {} remade",
                c[0],
                c[1],
                c[2],
                c[3],
                c[4],
                c[5]
            );
            self.cuts = [0; 6];
            self.cut_logged = Some(now);
        }
    }

    /// chiacraft (lod-handover, 12-07): a tile's fade value with its first fade (`first_shown`):
    /// 1 + how far it has got, under 2 (2: shown whole).
    fn solid_fade(&self, key: TileKey, now: Instant) -> f32 {
        Self::first_fade_at(self.first_shown.get(&key).copied(), now)
    }

    /// A tile's fade value `now`, first shown at `shown` (None: long ago, solid).
    fn first_fade_at(shown: Option<Instant>, now: Instant) -> f32 {
        match shown {
            Some(t) => {
                let p = (now - t).as_secs_f32() / first_fade_len().as_secs_f32().max(1e-3);
                // chiacraft (firstfog, 12-09): the first frame (p 0) gave exactly 1.0, which the
                // shader reads as no first fade (`first_fade`: `f <= 1.0`) and `lod_fade_visible` as
                // shown: the tile drew whole and unfogged for one frame before its fade from the fog.
                let low = if first_frame_fogged() { FIRST_FADE_MIN } else { 0.0 };
                if p >= 1.0 {
                    2.0
                } else if first_fade_dither() {
                    // chiacraft (holeprobe, 12-09): under 1, the dither of a fade in (`lod_fade_visible`):
                    // the tile comes in pixel by pixel over what is behind it, unfogged.
                    p.clamp(FIRST_FADE_MIN, 0.99)
                } else {
                    1.0 + p.clamp(low, 0.99)
                }
            }
            None => 2.0,
        }
    }

    /// chiacraft (saved-guess, 12-07): the columns of cubes the terrain thread dropped as wrong
    /// guesses (`DROPPED_GUESSES`): one with no drawn far tile over it shows a hole, not far land,
    /// till the server's cube comes. Counted, and logged with a few of them every 5 s.
    /// chiacraft (TP1 diagnostic, 12-11, Manager): every 250 ms while tiles a pick cut (`lod pick cut`) are out of
    /// the picture, why each still is: not in the pick's tree (its parent not split: the distance rule or the
    /// cap), asked and not uploaded, not asked, waiting for groves, held by a fade, or ready and in the tree but
    /// not shown (a sibling short, so `cover` shows an ancestor). ADFoff 198.93 s: 499 near tiles stayed out
    /// 1.8 s after the L6s above them came back in 17 ms. Tracked 10 s at most. Log only.
    fn tp_log(&mut self) {
        if self.tp_held.is_empty() || self.tp_logged.is_some_and(|t| t.elapsed() < Duration::from_millis(250)) {
            return;
        }
        let now = Instant::now();
        self.tp_logged = Some(now);
        let p = self
            .wanted_at
            .map_or(glam::DVec2::ZERO, |v| glam::DVec2::new(v.pos.x, v.pos.z));
        let mut fading: FxHashSet<TileKey> = FxHashSet::default();
        for (&parent, fade) in &self.transitions {
            fading.insert(parent);
            fading.extend(&fade.fine);
        }
        const WHY: [&str; 7] = [
            "not in the pick's tree (parent not split)",
            "asked, not uploaded",
            "not asked",
            "waiting for groves",
            "held by a fade",
            "ready, in the tree, not shown (a sibling short)",
            "ready, in the tree, not shown (siblings whole)",
        ];
        let mut count = [0u32; 7];
        let mut examples: [Vec<String>; 7] = Default::default();
        let (mut back, mut back_max, mut expired, mut oldest, mut merged) = (0u32, 0u128, 0u32, 0u128, 0u32);
        let held: Vec<(TileKey, Instant)> = self.tp_held.iter().map(|(&k, &t)| (k, t)).collect();
        for (k, since) in held {
            let ms = now.duration_since(since).as_millis();
            if self.frontier.contains(&k) {
                back += 1;
                back_max = back_max.max(ms);
                self.tp_held.remove(&k);
                continue;
            }
            if ms > 10_000 {
                expired += 1;
                self.tp_held.remove(&k);
                continue;
            }
            // chiacraft (TP1, 12-11): out of the pick's tree, it was merged, not held: no longer tracked.
            if !self.tp_tree.contains(&k) {
                merged += 1;
                self.tp_held.remove(&k);
                continue;
            }
            oldest = oldest.max(ms);
            let showable = |t: &TileKey| self.ready.contains_key(t) && !self.grove_wait.contains_key(t);
            let i = if !self.tp_tree.contains(&k) {
                0
            } else if !self.ready.contains_key(&k) {
                if self.pending.contains(&k) { 1 } else { 2 }
            } else if self.grove_wait.contains_key(&k) {
                3
            } else if fading.contains(&k) || fading.contains(&k.parent()) {
                4
            } else if k.level < self.max_level
                && k.parent().children().iter().any(|c| self.tp_tree.contains(c) && !showable(c))
            {
                5
            } else {
                6
            };
            count[i] += 1;
            if examples[i].len() < 3 {
                // chiacraft (TP1, 12-11): a sibling short: which, and why (not asked, asked, waiting for groves).
                let short = if i == 5 {
                    k.parent()
                        .children()
                        .into_iter()
                        .find(|c| self.tp_tree.contains(c) && !showable(c))
                        .map_or(String::new(), |c| {
                            let why = if self.grove_wait.contains_key(&c) {
                                "waiting for groves"
                            } else if self.pending.contains(&c) {
                                "asked, not uploaded"
                            } else {
                                "not asked"
                            };
                            format!(" (short: L{} {} {} {why})", c.level, c.x, c.z)
                        })
                } else {
                    String::new()
                };
                examples[i].push(format!("L{} {} {} {:.0} b{short}", k.level, k.x, k.z, k.distance(p).0));
            }
        }
        let parts: Vec<String> = (0..7)
            .filter(|&i| count[i] > 0)
            .map(|i| format!("{} {} [{}]", count[i], WHY[i], examples[i].join(", ")))
            .collect();
        log::info!(
            "lod held tiles: {} still out (oldest {oldest} ms){}{}; back since the last line {back} (longest {back_max} ms), given up after 10 s {expired}, merged (left the tree, untracked) {merged}; remakes held now {}, groups kept as drawn within 2 s {}",
            self.tp_held.len(),
            if parts.is_empty() { "" } else { ": " },
            parts.join("; "),
            self.remake_hold.len(),
            RECENT_HOLDS.load(std::sync::atomic::Ordering::Relaxed)
        );
        if self.tp_held.is_empty() {
            self.tp_tree.clear();
        }
    }

    fn check_dropped_cover(&mut self, hidden: bool) {
        let cols: Vec<IVec2> = std::mem::take(&mut *DROPPED_GUESSES.lock().unwrap());
        if cols.is_empty() {
            return;
        }
        let mut seen = FxHashSet::default();
        for col in cols {
            if !seen.insert(col) {
                continue;
            }
            let b = col * 16 + IVec2::splat(8);
            let covered = !hidden
                && (0..=MAX_LEVEL).any(|level| {
                    let size = CELLS << level;
                    let key = TileKey { level, x: b.x.div_euclid(size), z: b.y.div_euclid(size) };
                    self.frontier.contains(&key) && self.ready.contains_key(&key)
                });
            self.drop_cover[usize::from(covered)] += 1;
            if !covered && self.drop_uncovered.len() < 8 {
                self.drop_uncovered.push(b);
            }
        }
        if self
            .drop_logged
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
        {
            self.drop_logged = Some(Instant::now());
            log::info!(
                target: "load",
                "saved guesses dropped: {} columns over a drawn far tile, {} with none (a hole till the server's cube comes){}",
                self.drop_cover[1],
                self.drop_cover[0],
                if self.drop_uncovered.is_empty() { String::new() } else { format!(", at {:?}", self.drop_uncovered) }
            );
            self.drop_uncovered.clear();
        }
    }

    /// chiacraft (masked parent, `core:lod_masked_parent`): the parents this cover pass masked (`cover`) against
    /// those drawn so far, after the shown set changed. A quadrant a child only now took stays drawn while that
    /// child fades in (`first_fade_len`); one a child left the parent draws at once (no hole, the child is gone).
    /// A parent no longer masked that is now in the shown set is drawn whole there at once (no first fade: it was
    /// drawn) and kept solid here over the fades; else it fades out as a coarsening fade's tiles do.
    fn masked_update(&mut self, pass: FxHashMap<TileKey, u8>, now: Instant) {
        if pass.is_empty() && self.masked.is_empty() {
            return;
        }
        let first = first_fade_len();
        for (&key, &kids) in &pass {
            match self.masked.get_mut(&key) {
                Some(m) => {
                    let quads = m.quads(now);
                    let gained = kids & !m.kids;
                    // (LOD review M2) Held only under the dithered first fade, where `draw_masked` dithers the held
                    // quadrant out as the child's fade in's complement; a fade from the fog draws the child whole
                    // (fogged), so the quadrant is cut at once there, as the two would fight.
                    if gained != 0 && first_fade_dither() {
                        m.held = (if now < m.held_until { m.held } else { 0 }) | gained;
                        m.held_until = now + first;
                    }
                    m.held &= kids;
                    m.kids = kids;
                    m.leaving = None;
                    self.masked_moving |= m.quads(now) != quads || m.held != 0;
                }
                None => {
                    self.masked
                        .insert(key, MaskedParent { kids, held: 0, held_until: now, shown: now, leaving: None });
                    self.masked_moving = true;
                }
            }
        }
        for (key, m) in self.masked.iter_mut() {
            if m.leaving.is_none() && !pass.contains_key(key) {
                let solid = self.frontier.contains(key);
                m.leaving = Some((now, solid));
                if solid {
                    self.first_shown.remove(key);
                    self.masked_log.1 += 1;
                } else {
                    self.masked_log.2 += 1;
                }
                self.masked_moving = true;
            }
        }
        if self
            .masked_log
            .0
            .is_none_or(|t| now - t >= Duration::from_secs(10))
        {
            let relaxed = std::sync::atomic::Ordering::Relaxed;
            let made = MASKED_MADE.swap(0, relaxed);
            let partial = MASKED_PARTIAL.swap(0, relaxed);
            let p = self
                .wanted_at
                .map_or(DVec2::ZERO, |v| DVec2::new(v.pos.x, v.pos.z));
            let nearest = self
                .masked
                .keys()
                .map(|k| k.distance(p).0.max(0.0))
                .fold(f64::MAX, f64::min);
            log::info!(
                "lod masked: {} parents drawn over part of themselves now (levels {}), nearest {} b; masked in passes since the last line {made}, quadrants drawn over a child drawn in part {partial}, handed to the shown set {}, faded out {}",
                self.masked.len(),
                self.masked.keys().map(|k| k.level).min().map_or("-".to_string(), |lo| format!(
                    "{lo}..{}",
                    self.masked.keys().map(|k| k.level).max().unwrap_or(lo)
                )),
                if nearest == f64::MAX { -1 } else { nearest as i64 },
                self.masked_log.1,
                self.masked_log.2
            );
            self.masked_log = (Some(now), 0, 0);
        }
    }

    /// chiacraft (masked parent): the masked parents to draw `now`, with the quadrants each draws and its fade; those
    /// done leaving are let go of. Marks the list as moving while any fade or held quadrant runs.
    fn draw_masked(&mut self, now: Instant, out: &mut Vec<(TileKey, u8, f32)>) {
        if self.masked.is_empty() {
            return;
        }
        let first = first_fade_len();
        let out_len = fade_len().max(first);
        let ready = &self.ready;
        let mut moving = false;
        self.masked.retain(|&key, m| {
            let fade = match m.leaving {
                Some((t, solid)) => {
                    let p = (now - t).as_secs_f32() / out_len.as_secs_f32().max(1e-3);
                    if p >= 1.0 {
                        return false;
                    }
                    moving = true;
                    if solid { 2.0 } else { (1.0 - p).clamp(0.01, 0.99) }
                }
                None => {
                    let fade = Self::first_fade_at((now - m.shown < first).then_some(m.shown), now);
                    moving |= fade < 2.0;
                    fade
                }
            };
            if !ready.contains_key(&key) {
                return true;
            }
            let held = if now < m.held_until { m.held & 15 } else { 0 };
            moving |= held != 0;
            // (LOD review M2) A held quadrant and its child, both solid, fought over the same depth: it is drawn on
            // its own, fading out as a refining fade's parent does (`detail - 1`), the dither's complement of the
            // child's first fade in, which began when the hold did.
            if held != 0 && m.leaving.is_none() {
                let start = m.held_until.checked_sub(first).unwrap_or(m.held_until);
                let p = (now.saturating_duration_since(start).as_secs_f32() / first.as_secs_f32().max(1e-3)).clamp(0.01, 0.99);
                out.push((key, held, p - 1.0));
                let rest = !m.kids & 15;
                if rest != 0 {
                    out.push((key, rest, fade));
                }
            } else {
                let quads = m.quads(now);
                if quads != 0 {
                    out.push((key, quads, fade));
                }
            }
            true
        });
        self.masked_moving |= moving;
    }

    fn draw_frontier(&self, now: Instant, out: &mut Vec<(TileKey, f32)>) {
        if self.transitions.is_empty() {
            out.extend(
                self.frontier
                    .iter()
                    .map(|&key| (key, self.solid_fade(key, now))),
            );
            return;
        }
        out.extend(
            self.solid
                .iter()
                .map(|&key| (key, self.solid_fade(key, now))),
        );
        for (&parent, fade) in &self.transitions {
            let progress = ((now - fade.start).as_secs_f32() / fade.duration.as_secs_f32()).min(1.0);
            let detail = if fade.refining { progress } else { 1.0 - progress };
            if detail < 1.0 {
                out.push((parent, detail - 1.0));
            }
            if detail > 0.0 {
                out.extend(fade.fine.iter().map(|&key| (key, detail)));
            }
        }
    }

    /// chiacraft (lod-ab fast flight, 11-29): before an upload, lets go of the tiles nothing
    /// shows or fades now (spares kept for turning back, `remembered` ones included), the
    /// longest unused first and the finest of those first, until the far-tile budget would be
    /// under `ROOM_SHARE` with this tile in it. Upstream filled the budget with remembered tiles
    /// (never trimmed at full detail) until an upload failed, then let go of every spare at once
    /// or lowered the detail (`memory_pressure`): the whole-world import failed uploads at 12.58
    /// million quads in every run, with holes until the tiles were made again. What is shown is
    /// never let go, so the picture once settled is the same.
    fn make_room(&mut self, key: TileKey, quads: usize, far: bool, render: &mut super::world_render::WorldRenderer) {
        if render.lod_share_after(key, quads, far) <= ROOM_SHARE {
            return;
        }
        let target = if flag("core:room_batch") && !self.room_batched {
            self.room_batched = true;
            ROOM_BATCH
        } else {
            ROOM_SHARE
        };
        let mut keep: FxHashSet<TileKey> = self.wanted.iter().chain(&self.frontier).chain(self.masked.keys()).copied().collect();
        keep.extend(self.cover_held.keys().copied());
        keep.insert(key);
        for (&parent, fade) in &self.transitions {
            keep.insert(parent);
            keep.extend(&fade.fine);
        }
        let mut spare: Vec<(u64, u32, TileKey)> = self
            .ready
            .iter()
            .filter(|(k, _)| !keep.contains(k))
            .map(|(&k, t)| (t.last_used, k.level, k))
            .collect();
        spare.sort_unstable();
        let mut freed = 0;
        for (_, _, old) in spare {
            if render.lod_share_after(key, quads, far) <= target {
                break;
            }
            if self.evict(old, |k| render.remove_lod(k)) {
                freed += 1;
            }
        }
        self.room_freed += freed;
        if render.lod_share_after(key, quads, far) > ROOM_SHARE {
            self.free_standins(Some(key), render, |r| r.lod_share_after(key, quads, far) <= ROOM_SHARE);
        }
        if memory_soft() && render.lod_share_after(key, quads, far) > 1.0 {
            self.reclaim_soft_room(key, quads, far, render);
            // If it still cannot fit, memory_soft_fail handles the refusal.
            if render.lod_share_after(key, quads, far) <= 1.0 {
                self.soft_backoff();
            }
        }
    }

    /// chiacraft (standin-evict, 12-04): lets go of stand-ins (`standin`: the last shown set, kept
    /// while the view's own roots are unmade) until `enough`, off-screen first, then the finest and
    /// farthest. bm1_max: after a wide view had filled the whole budget (12.58M quads), a teleport
    /// kept that view's tiles as stand-ins, which `make_room` and `memory_pressure` never let go:
    /// every new upload failed, the floor rose to 2-3 and stepped down every 20-40 s, and the far
    /// tiles took 73 and 112 s to finish (cubes 2 s). A stand-in on screen let go leaves its
    /// ground to the coarser tiles until the view's own tiles come, as at a first load.
    fn free_standins(
        &mut self,
        except: Option<TileKey>,
        render: &mut super::world_render::WorldRenderer,
        enough: impl Fn(&super::world_render::WorldRenderer) -> bool,
    ) -> usize {
        let Some(view) = self.wanted_at else { return 0 };
        let mut fading: FxHashSet<TileKey> = FxHashSet::default();
        for (&parent, fade) in &self.transitions {
            fading.insert(parent);
            fading.extend(&fade.fine);
        }
        let planes = super::world_render::projection_planes(view.projection);
        let p = glam::DVec2::new(view.pos.x, view.pos.z);
        let mut old: Vec<(bool, u32, std::cmp::Reverse<u64>, TileKey)> = self
            .standin
            .iter()
            .filter(|k| Some(**k) != except && !fading.contains(k))
            .filter_map(|&k| {
                let tile = self.ready.get(&k)?;
                let origin = k.origin();
                let min = (DVec3::new(origin.x as f64, tile.y.0 as f64, origin.y as f64) - view.pos).as_vec3();
                let max = (DVec3::new(origin.x as f64 + k.size() as f64, tile.y.1 as f64, origin.y as f64 + k.size() as f64) - view.pos)
                    .as_vec3();
                let on_screen = view.area(min, max, &planes) > 0.0;
                // chiacraft (memsoft): never one on screen under `core:lod_memory_soft`.
                if on_screen && memory_soft() {
                    return None;
                }
                Some((on_screen, k.level, std::cmp::Reverse(k.distance(p).0.to_bits()), k))
            })
            .collect();
        old.sort_unstable();
        let mut freed = FxHashSet::default();
        for (_, _, _, k) in old {
            if enough(render) {
                break;
            }
            if !self.evict(k, |key| render.remove_lod(key)) {
                continue;
            }
            self.standin.remove(&k);
            freed.insert(k);
        }
        if !freed.is_empty() {
            // Not asked again for this view: `pick` chose them only to stand in.
            self.wanted.retain(|k| !freed.contains(k));
            self.wanted_set.retain(|k| !freed.contains(k));
            self.standin_freed += freed.len() as u64;
            self.dirty = true;
        }
        freed.len()
    }

    fn trim(&mut self, needed: &FxHashSet<TileKey>, render: &mut super::world_render::WorldRenderer) {
        self.generation += 1;
        let recent_window = trim_recent();
        let now = Instant::now();
        let mut count = 0;
        let mut quads = 0;
        for (&key, tile) in self.ready.iter_mut_meta() {
            // chiacraft (lod-ab, 12-01): nor one shown within `core:lod_trim_recent_ms`: dropped
            // as a spare the moment its level was left, it had to be made again when the selection
            // came back to it a moment later, the coarser level standing in meanwhile.
            if needed.contains(&key)
                || self.left_at.get(&key).is_some_and(|t| now.saturating_duration_since(*t) < recent_window)
                || self.cover_held.contains_key(&key)
                || self.memory_min_level == 0 && self.remembered.contains_key(&key)
            {
                tile.last_used = self.generation;
            } else {
                quads += tile.quads;
                count += 1;
            }
        }
        // Room for the other directions around the camera, including empty tiles.
        // chiacraft (lod-ab): under a raised floor still a few spares (upstream kept none), or
        // tiles at the edge of the view are remade every time they flicker back in.
        let (limit, spare_quads) = if self.memory_retry.is_some() {
            (0, 0)
        } else if self.memory_min_level == 0 {
            (3 * self.wanted.len(), SPARE_QUADS)
        } else {
            (self.wanted.len(), SPARE_QUADS / 2)
        };
        // chiacraft (farevict, 12-07, LOD study #2): `core:lod_keep_spares` (on): spares stay until the far
        // memory is over `EVICT_SHARE`, oldest used first, as Voxy's last-drawn cleaner (75%): land flown
        // over is still there on the way back (the count kept to 16 times the wanted set, for the map).
        let keep_spares = keep_spares() && self.memory_retry.is_none() && self.memory_min_level == 0;
        let most = 16 * self.wanted.len().max(64);
        // Small pools used to rebuild the same tiles on the return leg while
        // 10% sat idle below ROOM_SHARE. Borrow at most half of that gap for
        // reusable tiles. Emergency trims and make_room still take precedence.
        let budget = super::world_render::lod_budget_quads();
        let target = if budget <= (512 << 20) / 16 { (EVICT_SHARE + ROOM_SHARE) * 0.5 } else { EVICT_SHARE };
        let over = |render: &super::world_render::WorldRenderer, count: usize| render.lod_budget_used() > target || count > most;
        if if keep_spares { !over(&*render, count) } else { count <= limit && quads <= spare_quads } {
            return;
        }
        // Only materialize the eviction list when over budget. This generation
        // was assigned above, so every unmarked tile is a spare.
        let mut spare = Vec::with_capacity(count);
        for (&key, tile) in self.ready.iter_mut_meta() {
            if tile.last_used != self.generation {
                spare.push((tile.last_used, key, tile.quads));
            }
        }
        spare.sort_unstable();
        for (_, key, size) in spare {
            self.ready.remove(&key);
            if !self.pending.contains(&key) {
                self.zoom_only.remove(&key);
            }
            render.remove_lod(key);
            self.churn[6] += 1;
            quads -= size;
            count -= 1;
            if if keep_spares { !over(&*render, count) } else { count <= limit && quads <= spare_quads } {
                break;
            }
        }
    }

    fn release_zoom(&mut self, mut remove: impl FnMut(TileKey)) {
        self.zoom_only.retain(|key| {
            if let Some(tile) = self.ready.remove(key) {
                // Release GPU memory immediately but keep the measured heights
                // for the next zoom and save_view. Mesh signatures still apply.
                if !tile.far && tile.y.0 <= tile.y.1
                    && (self.cached_heights.len() < cache::VIEW_ROWS || self.cached_heights.contains_key(key))
                {
                    self.cached_heights.insert(*key, tile.y);
                    self.heights_dirty = true;
                }
                remove(*key);
            }
            // Ignore a late completion unless a subsequent ordinary view needs it.
            self.pending.contains(key)
        });
    }

    /// How high the land is at the camera's column.
    fn land_height(&mut self, c: &Content, cam: DVec3) -> Option<i32> {
        let at = IVec2::new(cam.x.floor() as i32, cam.z.floor() as i32);
        // The procedural mountain can be hundreds of blocks above an
        // imported valley. Unknown ground must not hide the entire horizon.
        if imported(self.dim) {
            return if self.columns_dim == self.dim {
                self.columns.resident_ground(at.x, at.y)
            } else {
                None
            };
        }
        if self.ground.is_none_or(|g| g.0 != (self.dim, at)) {
            let height = c.dims[self.dim as usize]
                .column(self.seed, at.x, at.y)
                .map_or(i32::MIN, |col| col.height);
            self.ground = Some(((self.dim, at), height));
        }
        self.ground.map(|g| g.1).filter(|&h| h != i32::MIN)
    }

    /// chiacraft (lod-ab, testkit): whether the cubes show column `col`'s ground (the mask's part 0).
    /// chiacraft (lod-ab, 11-29): whether the cubes show the ground of every column under `key`.
    /// Whether `key` is made in merged cells now: past the cubes' reach (`wants_cells`), or a
    /// coarse tile within it whose ground the cubes don't show yet (`stand_in`).
    fn cells_for(&self, key: TileKey, near: (IVec2, i32)) -> bool {
        wants_cells(key, near) || key.level >= 2 && merge_on() && stand_in() && !self.cubes_cover(key)
    }

    /// chiacraft (load-priority): stand-in tiles (whole cells within the cubes' reach) whose ground
    /// the cubes now show go at once and are made again one-column; the cubes stand in front.
    fn swap_stand_ins(&mut self, render: &mut super::world_render::WorldRenderer) {
        let near = self.near;
        let done: Vec<TileKey> = self
            .made_cells
            .iter()
            .filter(|&(&key, &cells)| cells && !wants_cells(key, near) && self.cubes_cover(key))
            .map(|(&key, _)| key)
            .collect();
        for key in done {
            self.made_cells.remove(&key);
            if self.ready.remove(&key).is_some() {
                render.remove_lod(key);
                self.dirty = true;
                self.churn[5] += 1;
            }
            if self.ready.contains_key(&key) || self.pending.contains(&key) || self.wanted.contains(&key) {
                self.churn[4] += u32::from(self.stale.insert(key));
                self.column_stale.remove(&key);
                self.dirty = true;
            }
        }
    }

    fn cubes_cover(&self, key: TileKey) -> bool {
        let (o, s) = (key.origin(), key.size());
        let (a, b) =
            (IVec2::new(o.x.div_euclid(16), o.y.div_euclid(16)), IVec2::new((o.x + s - 1).div_euclid(16), (o.y + s - 1).div_euclid(16)));
        // chiacraft (lod-redesign, `core:ho_cells_past_ring`): past the ring's least radius no cubes are drawn.
        let inside = |col: IVec2| {
            self.cells_reach
                .is_none_or(|r| ((col - self.center).abs().max_element() * 16 + 8) <= r)
        };
        (a.y..=b.y).all(|z| (a.x..=b.x).all(|x| inside(IVec2::new(x, z)) && self.column_ground_shown(IVec2::new(x, z))))
    }

    fn column_ground_shown(&self, col: IVec2) -> bool {
        let half = self.half;
        if self.mask.is_empty() || (col - self.center).abs().max_element() > half {
            return false;
        }
        let w = 2 * half + 1;
        let i = (col.y.rem_euclid(w) * w + col.x.rem_euclid(w)) as usize;
        self.column_settled(i)
    }

    // The ground bit starts the handoff. Until the fade ends the cube shader
    // still discards pixels, so both the hide disc and stand-in retirement
    // must keep the tile that supplies the complementary pixels.
    fn column_settled(&self, i: usize) -> bool {
        self.mask.get(i / 32).is_some_and(|m| m >> (i % 32) & 1 != 0) && !self.fading.contains_key(&i)
    }

    /// chiacraft (lodall, 12-07, Manager's 20x metric): once a second, `lod ahead:` how far along the
    /// flight (the smoothed velocity, or the look when slow) the ground is loaded at its final detail:
    /// inside the cubes' ring (`view * 16 - 8`, or part R's when on: `ring=`) a column whose cubes show its ground, past it a far
    /// tile shown at the wanted level or finer. A point fails as `cube` (ground not shown yet),
    /// `coarse` (a shown tile coarser than wanted) or `hole` (no tile shown there). Also the nearest
    /// failing place in the view cone (horizontal, the camera's field of view), the counts within
    /// 128 blocks, and the near cubes' client queues (arrived not settled, waiting to mesh, held to
    /// settle, meshing, meshed but held in a batch); the server's queues are in its `load` line.
    /// chiacraft (landrate, 12-10, `core:lod_level_log`, off): four times a second, the far tiles drawn
    /// in front of the camera by distance band and level, beside the level the distance rule wants
    /// there; `over` counts tiles drawn coarser than their distance wants (a stand-in), `unmade` those
    /// in the frontier with no tile ready. Names the levels behind a strip seen at a film frame.
    fn log_levels(&self, camera: &super::world_render::Camera, reach: i32) {
        static LAST: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
        {
            let mut last = LAST.lock().unwrap();
            if last.is_some_and(|t| t.elapsed() < Duration::from_millis(250)) {
                return;
            }
            *last = Some(Instant::now());
        }
        const BANDS: [f64; 8] = [0.0, 256.0, 512.0, 1024.0, 1536.0, 2048.0, 3072.0, f64::MAX];
        let rule = self
            .band_rule
            .unwrap_or_else(|| dist_rule(reach as f64, lod_detail()));
        let cam = glam::DVec2::new(camera.pos.x, camera.pos.z);
        let f = camera.forward();
        let look = glam::DVec2::new(f.x as f64, f.z as f64)
            .try_normalize()
            .unwrap_or(glam::DVec2::X);
        // Per band: tiles drawn by level, coarser than wanted, frontier tiles not ready.
        let mut drawn = [[0u32; MAX_LEVEL as usize + 1]; BANDS.len() - 1];
        let mut over = [0u32; BANDS.len() - 1];
        let mut unmade = [0u32; BANDS.len() - 1];
        for k in &self.frontier {
            let c = k.origin().as_dvec2() + k.size() as f64 * 0.5;
            let to = c - cam;
            let d = to.length();
            if to.dot(look) < 0.0 && d > k.size() as f64 {
                continue;
            }
            let Some(b) = BANDS.windows(2).position(|w| d >= w[0] && d < w[1]) else { continue };
            if !self.ready.contains_key(k) {
                unmade[b] += 1;
                continue;
            }
            drawn[b][(k.level as usize).min(MAX_LEVEL as usize)] += 1;
            if k.level > dist_level(d, rule) {
                over[b] += 1;
            }
        }
        let bands: Vec<String> = (0..BANDS.len() - 1)
            .filter(|&b| drawn[b].iter().any(|&n| n > 0) || unmade[b] > 0)
            .map(|b| {
                let levels: Vec<String> = drawn[b]
                    .iter()
                    .enumerate()
                    .filter(|(_, n)| **n > 0)
                    .map(|(l, n)| format!("L{l}:{n}"))
                    .collect();
                let mid = if BANDS[b + 1] == f64::MAX { BANDS[b] } else { (BANDS[b] + BANDS[b + 1]) * 0.5 };
                format!(
                    "{}-{} want L{} [{}] over {} unmade {}",
                    BANDS[b],
                    if BANDS[b + 1] == f64::MAX { "end".into() } else { format!("{}", BANDS[b + 1]) },
                    dist_level(mid, rule),
                    levels.join(" "),
                    over[b],
                    unmade[b]
                )
            })
            .collect();
        log::debug!(target: "load", "lod levels ahead at {:.0} {:.0}: {}", cam.x, cam.y, bands.join(" | "));
    }

    // Keep frame counters and the periodic ahead diagnosis on the same boundary.
    const TRACE_HANDOVER: f64 = 64.0;

    /// Cheap, fixed-size sampling for frame traces, including stationary turns.
    /// Probe the view rather than velocity. This measures residency, not visible pixels.
    pub(super) fn trace_cover(&self, camera: &super::world_render::Camera, view: i32) -> super::streaming::CoverTrace {
        use glam::DVec2;
        let ring = self.ring.map_or((view * 16 - 8).max(0) as f64, |(r, _)| f64::from(r.max(0.0)));
        let mut counts = super::streaming::CoverTrace { ring_blocks: ring.round() as u32, ..Default::default() };
        if self.mask.is_empty() || view <= 0 {
            return counts;
        }
        let cam = DVec2::new(camera.pos.x, camera.pos.z);
        let f = camera.forward();
        let Some(dir) = DVec2::new(f.x as f64, f.z as f64).try_normalize() else { return counts };
        for side in [-0.4, 0.0, 0.4] {
            let ray = (dir + DVec2::new(-dir.y, dir.x) * side).normalize();
            for step in 1..=view.min(8) {
                let p = cam + ray * f64::from(step * 16);
                let col = (p / 16.0).floor().as_ivec2();
                if self.column_ground_shown(col) {
                    counts.near += 1;
                } else {
                    let covered = (0..=self.max_level).any(|level| {
                        let n = (CELLS << level) as f64;
                        self.frontier.contains(&TileKey { level, x: (p.x / n).floor() as i32, z: (p.y / n).floor() as i32 })
                    });
                    if !covered {
                        counts.bare += 1;
                        continue;
                    }
                    counts.fallback += 1;
                    let w = self.half * 2 + 1;
                    let index = (col.y.rem_euclid(w) * w + col.x.rem_euclid(w)) as usize;
                    let distance = f64::from(step * 16);
                    if (col - self.center).abs().max_element() <= self.half && self.fading.contains_key(&index) {
                        counts.fading += 1;
                    } else if distance > ring {
                        counts.outside += 1;
                    } else if distance >= ring - Self::TRACE_HANDOVER {
                        counts.handover += 1;
                    } else {
                        counts.inner += 1;
                    }
                }
            }
        }
        counts
    }

    fn log_ahead(&self, world: &super::world::ClientWorld, camera: &super::world_render::Camera, aspect: f32, view: i32, reach: i32) {
        static LAST: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
        {
            let mut last = LAST.lock().unwrap();
            if last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
                return;
            }
            *last = Some(Instant::now());
        }
        if self.mask.is_empty() {
            return;
        }
        let cam = glam::DVec2::new(camera.pos.x, camera.pos.z);
        // chiacraft (lod-redesign, 12-10): where the cubes end now: part R's ring when it is pulled
        // in with speed (`core:ho_ring`), so its band out to `view * 16 - 8` is checked as far
        // tiles (the laptop's 20x slabs and sky hole sat there, unseen by this line).
        let ring = self
            .ring
            .map_or((view * 16 - 8).max(0) as f64, |(r, _)| (r as f64).max(0.0));
        let reach = reach.max(0) as f64;
        let v = ahead::velocity();
        let speed = glam::DVec2::new(v.x, v.z).length();
        let f = camera.forward();
        let look = glam::DVec2::new(f.x as f64, f.z as f64)
            .try_normalize()
            .unwrap_or(glam::DVec2::X);
        let dir = if speed > 2.0 { glam::DVec2::new(v.x, v.z) / speed } else { look };
        let wanted: FxHashSet<TileKey> = self.wanted.iter().copied().collect();
        let key = |p: glam::DVec2, level: u32| {
            let n = (CELLS << level) as f64;
            TileKey { level, x: (p.x / n).floor() as i32, z: (p.y / n).floor() as i32 }
        };
        // chiacraft (far-send probe, 12-08): a near column not shown yet is `far` when a far tile
        // draws its ground meanwhile, `cube` (bare) when nothing does. In the last `TRACE_HANDOVER` blocks
        // of the ring a far-covered one is not a miss: the load edge, where far tiles hand over
        // (tfall8's 86 b/s seconds all stopped at 248 = the ring's last sample).
        let covered = |p: glam::DVec2| (0..=MAX_LEVEL).any(|l| self.frontier.contains(&key(p, l)));
        // What fails at `p`, `d` blocks from the camera; None when loaded or past the far tiles.
        let fails = |p: glam::DVec2, d: f64| -> Option<&'static str> {
            if d <= ring {
                let col = IVec2::new((p.x / 16.0).floor() as i32, (p.y / 16.0).floor() as i32);
                if self.column_ground_shown(col) {
                    return None;
                }
                return match covered(p) {
                    false => Some("cube"),
                    true if d < ring - Self::TRACE_HANDOVER => Some("far"),
                    true => None,
                };
            }
            if d > reach {
                return None;
            }
            let shown = (0..=MAX_LEVEL).find(|&l| self.frontier.contains(&key(p, l)));
            let want = (0..=MAX_LEVEL).find(|&l| wanted.contains(&key(p, l)));
            match (shown, want) {
                (None, _) => Some("hole"),
                (Some(s), Some(w)) if s > w => Some("coarse"),
                _ => None,
            }
        };
        // Along the flight, every 8 blocks.
        let (mut ahead_d, mut ahead_kind) = (reach.max(ring), "none");
        let mut d = 0.0;
        while d <= reach.max(ring) {
            if let Some(k) = fails(cam + dir * d, d) {
                (ahead_d, ahead_kind) = (d, k);
                break;
            }
            d += 8.0;
        }
        // In the view cone: near columns, then wanted far tiles not shown at their level.
        let half_h = ((camera.fov.to_radians() * 0.5).tan() * aspect).atan() as f64 + 0.05;
        let in_cone = |p: glam::DVec2| {
            let to = p - cam;
            to.length() < 24.0 || to.normalize_or_zero().dot(look) >= half_h.cos()
        };
        let (mut nearest, mut nearest_kind) = (f64::MAX, "none");
        // cube (bare), coarse, hole, far (near column under a far tile); bare ones with no cube
        // here at all (not arrived) and their nearest.
        let mut within = [0u32; 4];
        let (mut bare_none, mut bare_none_nearest) = (0u32, f64::MAX);
        let mut note = |d: f64, k: &'static str| {
            if d < nearest {
                (nearest, nearest_kind) = (d, k);
            }
            if d <= 128.0 {
                within[match k {
                    "cube" => 0,
                    "coarse" => 1,
                    "far" => 3,
                    _ => 2,
                }] += 1;
            }
        };
        let r = (ring / 16.0).ceil() as i32 + 1;
        let c0 = IVec2::new((cam.x / 16.0).floor() as i32, (cam.y / 16.0).floor() as i32);
        for z in -r..=r {
            for x in -r..=r {
                let col = c0 + IVec2::new(x, z);
                let lo = (col * 16).as_dvec2();
                let near = (lo - cam)
                    .max(cam - (lo + 16.0))
                    .max(glam::DVec2::ZERO)
                    .length();
                let mid = lo + 8.0;
                if near > ring || mid.distance(cam) > ring || !in_cone(mid) {
                    continue;
                }
                if !self.column_ground_shown(col) {
                    if covered(mid) {
                        if near < ring - Self::TRACE_HANDOVER {
                            note(near, "far");
                        }
                    } else {
                        note(near, "cube");
                        if world.column_cubes(col) == 0 {
                            bare_none += 1;
                            bare_none_nearest = bare_none_nearest.min(near);
                        }
                    }
                }
            }
        }
        // chiacraft (holeprobe, 12-09): the in-view holes, for `log_holes`.
        let probe = hole_probe();
        let mut holes: Vec<(f64, TileKey)> = Vec::new();
        for &k in &self.wanted {
            if self.frontier.contains(&k) {
                continue;
            }
            let (near, far) = k.distance(cam);
            if far <= ring || near > reach {
                continue;
            }
            let lo = k.origin().as_dvec2();
            let mid = lo + k.size() as f64 * 0.5;
            let closest = cam.clamp(lo, lo + k.size() as f64);
            if !in_cone(mid) && !in_cone(closest) {
                continue;
            }
            // chiacraft (holeprobe, 12-09): test the tile's point toward its centre that lies between the
            // ring and the reach. Its centre itself, with the distance clamped, counted a tile straddling the
            // reach as a hole (nothing is drawn past the reach, by design) and one over the camera as one (the
            // cubes cover it): 261 of 261 "holes" in HP0a's 20x flight were those.
            let to_mid = mid - cam;
            let along = to_mid
                .length()
                .clamp(ring + 16.0, (reach - 16.0).max(ring + 16.0));
            let p = (cam + to_mid.try_normalize().unwrap_or(dir) * along).clamp(lo, lo + k.size() as f64);
            let d = p.distance(cam);
            if d <= ring || d > reach {
                continue;
            }
            if let Some(kind) = fails(p, d) {
                note(near.max(ring), kind);
                if probe && kind == "hole" {
                    holes.push((near, k));
                }
            }
        }
        if probe {
            self.log_holes(holes, cam);
        }
        let q = world.near_queues();
        log::debug!(
            target: "load",
            "lod ahead: speed={speed:.0} ring={ring:.0} reach={reach:.0} ahead={ahead_d:.0} ahead_kind={ahead_kind} cone_nearest={} cone_kind={nearest_kind} cone128_cube={} cone128_coarse={} cone128_hole={} cone128_far={} bare_none={} bare_none_nearest={} settle={} to_mesh={} held={} meshing={} batched={}",
            if nearest == f64::MAX { -1.0 } else { nearest.round() },
            within[0],
            within[1],
            within[2],
            within[3],
            bare_none,
            if bare_none_nearest == f64::MAX { -1.0 } else { bare_none_nearest.round() },
            q[0],
            q[1],
            q[2],
            q[3],
            q[4]
        );
        // chiacraft (remesh probe, 12-10): the near mesh jobs of the last second, and the first meshes
        // still waiting in front of the flight.
        let (w128, wring, wnear) = world.first_waiting_ahead(ring);
        log::debug!(
            target: "load",
            "near mesh: speed={speed:.0} {}; first meshes waiting ahead/beside: {w128} within 128, {wring} within the ring, nearest {}",
            super::world::mesh_probe::line(),
            if wnear == f64::MAX { -1.0 } else { wnear.round() }
        );
    }

    /// chiacraft (holeprobe, 12-09, `core:lod_hole_probe`): once a second with `log_ahead`, the wanted
    /// far tiles in view with nothing shown where they go (`lod ahead`'s cone_kind=hole), counted by why
    /// and the nearest `HOLE_LINES` each on a line. Why: `not asked` (neither made nor in flight: held
    /// back by `request`'s throttle, speed or arrival cull, or not reached yet), `in flight` (asked, not
    /// made), `grove wait` (made, held for its groves: `showable`), `made, not shown` (made and showable
    /// but the frontier has not taken it), with how long ago it left the shown set (`left_at`) and the
    /// nearest made and the nearest shown ancestor. The warm 20x return leg had holes 2.8-3.6 km out in
    /// view every second (FF1a), filled late with a first fade from the fog (grey ghosts).
    fn log_holes(&self, mut holes: Vec<(f64, TileKey)>, cam: glam::DVec2) {
        const HOLE_LINES: usize = 12;
        holes.sort_by(|a, b| a.0.total_cmp(&b.0));
        let now = Instant::now();
        let why = |k: &TileKey| -> &'static str {
            if self.ready.contains_key(k) {
                if self.showable(*k) { "made, not shown" } else { "grove wait" }
            } else if self.pending.contains(k) {
                "in flight"
            } else {
                "not asked"
            }
        };
        let mut count: FxHashMap<&'static str, usize> = FxHashMap::default();
        for (_, k) in &holes {
            *count.entry(why(k)).or_default() += 1;
        }
        let mut by: Vec<_> = count.into_iter().collect();
        by.sort_unstable();
        log::info!(
            "lod hole probe: {} in view; {}",
            holes.len(),
            by.iter()
                .map(|(w, n)| format!("{w} {n}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        for &(near, k) in holes.iter().take(HOLE_LINES) {
            let (mut made, mut shown) = (None, None);
            let mut up = k;
            while up.level < self.max_level {
                up = up.parent();
                if made.is_none() && self.ready.contains_key(&up) {
                    made = Some(up.level);
                }
                if shown.is_none() && self.frontier.contains(&up) {
                    shown = Some(up.level);
                }
            }
            let kids = k
                .children()
                .iter()
                .filter(|c| self.frontier.contains(c))
                .count();
            let left = self
                .left_at
                .get(&k)
                .map(|t| (now - *t).as_millis() as i64)
                .unwrap_or(-1);
            let lvl = |l: Option<u32>| l.map_or("none".to_string(), |l| format!("L{l}"));
            log::info!(
                "lod hole: L{} {} {} {:.0} b ({:.0}, {:.0} from the camera): {}; left the shown set {} ms ago (-1 never); made ancestor {}, shown ancestor {}, children shown {kids}/4; cache miss {}",
                k.level,
                k.x,
                k.z,
                near,
                k.origin().x as f64 + k.size() as f64 * 0.5 - cam.x,
                k.origin().y as f64 + k.size() as f64 * 0.5 - cam.y,
                why(&k),
                left,
                lvl(made),
                lvl(shown),
                self.cache_misses.contains(&k)
            );
        }
    }

    /// chiacraft (lod-ab, testkit): one in-flight sample every 0.25 s while `flight::leg()` is set,
    /// the leg logged when it goes back to 0 (`flight`).
    fn flight_tick(&mut self, cam: DVec3, view: i32) {
        let number = flight::leg();
        let mut leg = flight::LEG.lock().unwrap();
        let counters = self.job_counters();
        if leg.as_ref().is_some_and(|l| l.number != number) {
            flight::log(leg.take().unwrap(), counters);
        }
        if number == 0 {
            self.fine_shown_ms.clear();
            return;
        }
        let l = leg.get_or_insert_with(|| {
            self.fine_shown_ms.clear();
            flight::Leg { number, last: None, samples: Vec::new(), base: counters, fine_ms: Vec::new() }
        });
        l.fine_ms.append(&mut self.fine_shown_ms);
        let now = Instant::now();
        if l.last.is_some_and(|t| now - t < Duration::from_millis(250)) {
            return;
        }
        l.last = Some(now);
        let p = glam::DVec2::new(cam.x, cam.z);
        // A tile drawn whole by cubes is not seen: left out when every column of it shows ground.
        let covered = |key: TileKey| {
            let (o, n) = (key.origin(), key.size());
            if n > 1024 {
                return false;
            }
            let (a, b) = (
                IVec2::new(o.x.div_euclid(16), o.y.div_euclid(16)),
                IVec2::new((o.x + n - 1).div_euclid(16), (o.y + n - 1).div_euclid(16)),
            );
            (a.y..=b.y).all(|z| (a.x..=b.x).all(|x| self.column_ground_shown(IVec2::new(x, z))))
        };
        let mut coarsest = [-1f32; 3];
        for &key in &self.frontier {
            let near = key.distance(p).0;
            if near > 256.0 || covered(key) {
                continue;
            }
            for (k, r) in [64.0, 128.0, 256.0].into_iter().enumerate() {
                if near <= r {
                    coarsest[k] = coarsest[k].max(key.level as f32);
                }
            }
        }
        let (mut coarse, mut hole) = (0f32, 0f32);
        if let Some(seen) = flight::SEEN.lock().unwrap().as_ref() {
            let reach = (view * 16) as f32;
            let mut n = 0u32;
            for &(at, d) in &seen.places {
                if d > reach || self.column_ground_shown(IVec2::new((at.x / 16.0).floor() as i32, (at.y / 16.0).floor() as i32)) {
                    continue;
                }
                // The far tile drawn here: the frontier's tile over this place, at whichever level.
                let level = (0..=self.max_level).find(|&level| {
                    let size = (CELLS << level) as f64;
                    self.frontier
                        .contains(&TileKey { level, x: (at.x / size).floor() as i32, z: (at.y / size).floor() as i32 })
                });
                n += level.is_some_and(|l| l > 1) as u32;
            }
            let texels = seen.texels.max(1) as f32;
            coarse = n as f32 / texels * 100.0;
            hole = seen.holes as f32 / texels * 100.0;
        }
        // (job-backpressure) the queues, and the fine tiles wanted near the camera.
        let (mut fine, mut fine_missing, mut oldest, mut wanted_coarsest) = (0u32, 0u32, 0f32, -1f32);
        for &key in &self.wanted {
            let d = key.distance(p).0;
            if d <= 256.0 {
                wanted_coarsest = wanted_coarsest.max(key.level as f32);
            }
            if key.level > 1 || d > FINE_NEAR {
                continue;
            }
            fine += 1;
            if !self.ready.contains_key(&key) {
                fine_missing += 1;
                if let Some(t) = self.asked_at.get(&key) {
                    oldest = oldest.max((now - *t).as_secs_f32() * 1000.0);
                }
            }
        }
        let relaxed = std::sync::atomic::Ordering::Relaxed;
        l.samples.push([
            coarsest[0],
            coarsest[1],
            coarsest[2],
            coarse,
            hole,
            self.pending.len() as f32,
            timing::GPU_QUEUE.load(relaxed) as f32,
            super::terrain::CUBES_IN_FLIGHT.load(relaxed) as f32,
            if fine == 0 { 0.0 } else { fine_missing as f32 / fine as f32 * 100.0 },
            oldest,
            wanted_coarsest,
            flight::path_share_now().0,
            flight::path_share_now().1,
        ]);
    }

    /// chiacraft (job-backpressure, 12-06): the counters a flight leg logs (`flight::Leg::base`).
    fn job_counters(&self) -> [u64; 5] {
        let relaxed = std::sync::atomic::Ordering::Relaxed;
        [
            self.made_back,
            self.made_unwanted,
            self.dropped,
            super::terrain::CUBES_MADE.load(relaxed),
            super::terrain::CUBES_MADE_GONE.load(relaxed),
        ]
    }

    /// Every possible ground-mask lookup for this tile, including the neighbor across a wall,
    /// resolves to a shown cube. Partial coverage is still tested per pixel.
    /// chiacraft (12-06): only upstream's test calls it; the draw uses `covered_columns` on its copy.
    #[cfg(test)]
    pub(super) fn ground_covered(&self, key: TileKey, heights: (i32, i32), spill: i32, camera: IVec3) -> bool {
        covered_columns(&self.mask, self.center, self.half, key, heights, spill, camera).is_some()
    }

    /// Keeps the mask of columns shown by cubes current: columns that changed, and the ones
    /// coming into the window when the camera moved to another column. A bit per column for
    /// its ground (seen through what is clear), then a bit per column for its top (a sea's
    /// surface): a sea with its floor not drawn yet shows the tile's floor under the cubes' water.
    /// `core:hide_keep`: the pick's `hide` from this frame's (`raw`): down at once, up only by
    /// `HIDE_STEP` or once `raw` has stood `HIDE_SETTLE`. Off, `raw`.
    fn held_hide(&mut self, raw: i32) -> i32 {
        self.hide_probe[0] += u32::from(raw != self.hide_raw);
        self.hide_raw = raw;
        let before = self.hide_held;
        let held = self.held_hide_inner(raw);
        self.hide_probe[1] += u32::from(held != before);
        held
    }

    fn held_hide_inner(&mut self, raw: i32) -> i32 {
        if !hide_keep() {
            self.hide_held = raw;
            return raw;
        }
        let now = Instant::now();
        if raw != self.hide_seen.0 {
            self.hide_seen = (raw, now);
        }
        if raw < self.hide_held || raw >= self.hide_held + HIDE_STEP || now - self.hide_seen.1 >= HIDE_SETTLE {
            self.hide_held = raw;
        }
        self.hide_held
    }

    /// chiacraft (turnback-eye 12-07): queues `col` to be redone in the far mask (`core:mask_budget`).
    /// (Fields, not `&mut self`: `update_mask`'s `set` holds `ready` and `wanted`.)
    fn mask_queue(q: (&mut FxHashMap<IVec2, bool>, &mut Vec<IVec2>, &mut bool), col: IVec2, fades: bool) {
        match q.0.entry(col) {
            std::collections::hash_map::Entry::Occupied(mut e) => *e.get_mut() |= fades,
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(fades);
                q.1.push(col);
                *q.2 = true;
            }
        }
    }

    /// chiacraft (lod-redesign, 12-09, part R, `core:ho_ring`; reports/lod-handover-redesign-1209.md):
    /// where the cubes end this frame (`lod_fade`). Distant Horizons pulls its LOD's near edge in with
    /// speed (`getNearClipPlaneInBlocks`, 0.2x at 100 b/s); so do we: the whole reach (`view * 16 - 8`)
    /// at 10 b/s or less, `core:ho_ring` of it at 100 b/s or more, linear between. The radius follows
    /// that target at most `core:ho_ring_in`/`_out` blocks a second, so the cubes' dither band
    /// (`core:cube_fade_band`) sweeps over the land and no column switches in one frame; cubes that
    /// arrive past it wait loaded, undrawn, until the band reaches them (the cold 20x late batches at
    /// 192-256 b). 1: the whole reach always, as before.
    fn ring_radius(&mut self, view: i32) -> u32 {
        let reach = (view * 16 - 8).max(0) as f32;
        let floor = config::try_by_name("core:ho_ring").map_or(1.0, |id| config::get(id).clamp(0.05, 1.0) as f32);
        let now = Instant::now();
        if floor >= 1.0 {
            self.ring = Some((reach, now));
            return reach as u32;
        }
        let speed = ahead::speed() as f32;
        let k = ((speed - 10.0) / 90.0).clamp(0.0, 1.0);
        let target = reach * (1.0 - k * (1.0 - floor));
        let (was, at) = self.ring.unwrap_or((target, now));
        let dt = (now - at).as_secs_f32().min(0.25);
        let rate = |key: &str, default: f32| config::try_by_name(key).map_or(default, |id| config::get(id).max(1.0) as f32);
        let r = if target < was {
            (was - rate("core:ho_ring_in", 160.0) * dt).max(target)
        } else {
            (was + rate("core:ho_ring_out", 60.0) * dt).min(target)
        }
        .min(reach);
        self.ring = Some((r, now));
        // Once a second at most, and only when it moved: the ring, its target and the speed it was set by.
        let moved = (r as u32).abs_diff(self.ring_logged.0) >= 4;
        if moved
            && self
                .ring_logged
                .1
                .is_none_or(|t| now - t >= Duration::from_secs(1))
        {
            self.ring_logged = (r as u32, Some(now));
            log::debug!(target: "load", "ho ring: {:.0} blocks (target {:.0}, reach {:.0}, {:.0} b/s)", r, target, reach, speed);
        }
        r as u32
    }

    /// chiacraft (lod-redesign, part R): how far `hide` may reach: where the ring's band begins.
    fn ring_hide_cap(&self) -> i32 {
        match self.ring {
            Some((r, _)) => (r as i32 - super::world_render::fade_band() as i32).max(0),
            None => i32::MAX,
        }
    }

    /// chiacraft (tp-ghost probe): the finest shown far tile over block column `p`, if any.
    fn shown_level_at(&self, p: IVec2) -> Option<u32> {
        (0..=self.max_level).find(|&level| {
            let size = CELLS << level;
            self.frontier.contains(&TileKey { level, x: p.x.div_euclid(size), z: p.y.div_euclid(size) })
        })
    }

    /// chiacraft (tp-ghost probe, 12-12, `core:hole_log`): for `TP_PROBE` after a teleport, a line a frame. flyFresh1/2b
    /// (5090, a3167eb3c): at the /tp arrival one empty fog frame, then coarse far land (sand-coloured boxes over a snow
    /// mountain) cross-fading into the cubes for 0.25-0.7 s. The line says what stands near the camera then: the disc
    /// left to the cubes (`hide`, 0 while they don't cover it) and their ring; the cube columns shown and fading; the
    /// columns taken this frame by the level of the far tile each fades from; and the shown tiles within the cubes'
    /// reach by level, with each level's nearest.
    fn tp_probe(&self, at: Instant, cam: DVec3, hide: i32, view: i32, world: &super::world::ClientWorld) {
        let p = glam::DVec2::new(cam.x, cam.z);
        let reach = f64::from(view * 16);
        let mut by_level = [(0u32, f64::MAX); 10];
        for k in &self.frontier {
            let near = k.distance(p).0;
            if near <= reach {
                let e = &mut by_level[k.level.min(8) as usize];
                e.0 += 1;
                e.1 = e.1.min(near);
            }
        }
        let tiles: Vec<String> = by_level
            .iter()
            .enumerate()
            .filter(|(_, e)| e.0 > 0)
            .map(|(l, e)| format!("L{l} {} (nearest {:.0} b)", e.0, e.1))
            .collect();
        let taken: Vec<String> = self
            .tp_taken
            .0
            .iter()
            .enumerate()
            .filter(|(_, n)| **n > 0)
            .map(|(l, n)| if l == 9 { format!("none {n}") } else { format!("L{l} {n}") })
            .collect();
        let w = 2 * self.half + 1;
        let words = ((w * w) as usize).div_ceil(32);
        let shown: u32 = self.mask.get(..words).map_or(0, |m| m.iter().map(|x| x.count_ones()).sum());
        let here = self.shown_level_at(IVec2::new(cam.x.floor() as i32, cam.z.floor() as i32));
        // The camera's column: its cubes here, the highest cube the mask gives the cubes (`update_mask`'s layer
        // bits) in blocks, and the shown far tile over it with its height range. A tile standing above that cube
        // is drawn there whatever the cubes show.
        let col = IVec2::new((cam.x / 16.0).floor() as i32, (cam.z / 16.0).floor() as i32);
        let column = {
            let (header, slot) = (2 * words, (col.y.rem_euclid(w) * w + col.x.rem_euclid(w)) as usize);
            let (low, layers) = match self.mask.get(header..header + 2) {
                Some(h) => (h[0] as i32, (h[1] & !PER_CUBE) as usize),
                None => (0, 0),
            };
            let at = header + 2 + slot * layers;
            let top = self.mask.get(at..at + layers).and_then(|bits| {
                bits.iter().enumerate().rev().find(|(_, b)| **b != 0).map(|(i, b)| low + i as i32 * 32 + 31 - b.leading_zeros() as i32)
            });
            let tile = (0..=self.max_level).find_map(|level| {
                let size = CELLS << level;
                let key = TileKey { level, x: (cam.x.floor() as i32).div_euclid(size), z: (cam.z.floor() as i32).div_euclid(size) };
                self.frontier.contains(&key).then(|| (key, self.ready.get(&key).map(|t| t.y)))
            });
            format!(
                "column {},{}: {} cubes here, top cube the cubes have {}, tile over it {}",
                col.x,
                col.y,
                world.column_cubes(col),
                top.map_or("none".to_string(), |y| format!("y {}..{}", y * 16, y * 16 + 15)),
                match tile {
                    Some((k, Some(y))) => format!("L{} {},{} y {}..{}", k.level, k.x, k.z, y.0, y.1),
                    Some((k, None)) => format!("L{} {},{} (not ready)", k.level, k.x, k.z),
                    None => "none".to_string(),
                }
            )
        };
        // chiacraft (tp-ghost probe, 12-12): tpG1g tp2 had the camera's column given to the cubes to the view's top
        // while the white L6 shell stood over the summit ahead. Every column in the mask with a coarse (L2+) far
        // tile shown over its middle, by why the tile can show there: the column not the cubes' (part 0), the
        // tile's top above the highest cube the mask gives the cubes, or the column in the cubes' fade band
        // (`cube_faded`, from the ring less `fade_band` out), each with its nearest in blocks.
        let coarse = {
            let header = 2 * words;
            let (low, layers) = match self.mask.get(header..header + 2) {
                Some(h) => (h[0] as i32, (h[1] & !PER_CUBE) as usize),
                None => (0, 0),
            };
            let band_from = self.ring.map_or(f64::MAX, |r| f64::from(r.0) - f64::from(super::world_render::fade_band()));
            let (mut n, mut not_cubes, mut above, mut band) = (0u32, (0u32, f64::MAX), (0u32, f64::MAX), (0u32, f64::MAX));
            let mut levels = [0u32; 10];
            for dz in -self.half..=self.half {
                for dx in -self.half..=self.half {
                    let c = self.center + IVec2::new(dx, dz);
                    let mid = c * 16 + IVec2::splat(8);
                    let Some(level) = self.shown_level_at(mid).filter(|&l| l >= 2) else { continue };
                    let size = CELLS << level;
                    let key = TileKey { level, x: mid.x.div_euclid(size), z: mid.y.div_euclid(size) };
                    let Some(y) = self.ready.get(&key).map(|t| t.y) else { continue };
                    n += 1;
                    levels[level.min(9) as usize] += 1;
                    let d = (mid.as_dvec2() - p).length();
                    let near = |e: &mut (u32, f64)| {
                        e.0 += 1;
                        e.1 = e.1.min(d);
                    };
                    let slot = (c.y.rem_euclid(w) * w + c.x.rem_euclid(w)) as usize;
                    if self.mask.get(slot / 32).is_none_or(|m| m >> (slot % 32) & 1 == 0) {
                        near(&mut not_cubes);
                    } else {
                        let at = header + 2 + slot * layers;
                        let top = self.mask.get(at..at + layers).and_then(|bits| {
                            bits.iter().enumerate().rev().find(|(_, b)| **b != 0).map(|(i, b)| low + i as i32 * 32 + 31 - b.leading_zeros() as i32)
                        });
                        if top.is_none_or(|t| y.1 > t * 16 + 15) {
                            near(&mut above);
                        }
                    }
                    if d >= band_from {
                        near(&mut band);
                    }
                }
            }
            let at = |e: (u32, f64)| if e.0 == 0 { "0".to_string() } else { format!("{} (nearest {:.0} b)", e.0, e.1) };
            let lv: Vec<String> = levels.iter().enumerate().filter(|(_, c)| **c > 0).map(|(l, c)| format!("L{l} {c}")).collect();
            format!(
                "coarse tiles over {n} mask columns [{}]: not the cubes' {}, above the cubes' top {}, in the fade band from {band_from:.0} b {}",
                lv.join(", "),
                at(not_cubes),
                at(above),
                at(band)
            )
        };
        log::info!(
            "lod tp probe: +{} ms, hide {hide} ({}, covered reach {}), ring {:.0}; cube columns shown {shown}, fading {}; taken now {} (fading from {}), by the tile under them: [{}]; shown within the cubes' reach {reach:.0} b: [{}]; under the camera {}; {column}; {coarse}",
            at.elapsed().as_millis(),
            if self.hide_covered { "left to the cubes" } else { "drawn by tiles" },
            self.covered_reach,
            self.ring.map_or(-1.0, |r| r.0),
            self.fading.len(),
            self.tp_taken.0.iter().sum::<u32>(),
            self.tp_taken.1,
            taken.join(", "),
            tiles.join(", "),
            here.map_or("none".to_string(), |l| format!("L{l}")),
        );
    }

    fn update_mask(
        &mut self,
        gpu: &mut dyn weft_render::Backend,
        render: &mut super::world_render::WorldRenderer,
        world: &mut super::world::ClientWorld,
        seed: u64,
        cam: DVec3,
        view: i32,
    ) {
        let half = view + MASK_MARGIN;
        let w = 2 * half + 1;
        let center = IVec2::new((cam.x / 16.0).floor() as i32, (cam.z / 16.0).floor() as i32);
        let slot = |col: IVec2| (col.y.rem_euclid(w) * w + col.x.rem_euclid(w)) as usize;
        let words = ((w * w) as usize).div_ceil(32);
        let (low, high) = world.lod_range();
        let layers = (high.saturating_sub(low).saturating_add(1).max(0) as usize).div_ceil(32);
        let header = 2 * words;
        // chiacraft (lod-handover, 12-07): the stride's top bit tells the shaders the layer bits
        // hand over by cube (`core:lod_cube_handover`), with no column test before them.
        let per_cube = cube_handover();
        // chiacraft (cube-ground, 12-08): `core:lod_cube_ground`, per cube only over complete ground.
        let gated = per_cube && cube_ground();
        let info = [low as u32, layers as u32 | if per_cube { PER_CUBE } else { 0 }];
        // chiacraft (turnback-eye 12-07, probe): ms of take, window, changed columns, fades, disc, upload.
        self.mask_parts = [0.0; 6];
        let mut slowest = 0f32;
        let mask_t = Instant::now();
        // chiacraft (import-guards, 12-09, probe): each second, the column checks that found a column's
        // ground shown over a missing cube taken as sky (`world::SKY_FORGIVEN`).
        {
            static LAST: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
            let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
            if last.is_none_or(|t| t.elapsed().as_secs_f32() >= 1.0) {
                *last = Some(Instant::now());
                let n = super::world::SKY_FORGIVEN.swap(0, std::sync::atomic::Ordering::Relaxed);
                if n > 0 {
                    log::info!(
                        target: "weft_engine::client::lod",
                        "import probe (handover): {n} column checks in 1 s found ground shown over a missing cube taken as sky (columns whose surface cube isn't drawn)"
                    );
                }
            }
        }
        let changed = world.take_changed_columns();
        self.mask_redone = changed.len();
        self.mask_window = (0, false);
        let world = &*world;
        // chiacraft (near cubes, 11-30, debug): `core:pit_log`.
        let pit = super::world::ClientWorld::pit_log();
        // chiacraft (turnback-eye 12-07, #7): `core:mask_short`.
        let short = crate::config::try_by_name("core:mask_short").is_none_or(|id| crate::config::get(id) != 0.0);
        let (ready, wanted) = (&self.ready, &self.wanted);
        let fades_at = header + info.len() + (w * w) as usize * layers;
        let fade_words = ((w * w) as usize).div_ceil(4);
        // chiacraft (cube-fade-in, 12-08): after the fade bytes, a layer word set per column, its "new"
        // bits: the cubes its running fade is for (`cube_fade_byte` in `world.wgsl`). Always there,
        // 0 with `core:lod_cube_fade_in` off (the shaders then fade all of a fading column's cubes).
        let news_at = fades_at + fade_words;
        let mask_len = news_at + (w * w) as usize * layers;
        let fade_in = per_cube && cube_fade_in();
        let set = |mask: &mut Vec<u32>, col: IVec2| {
            let i = slot(col);
            let bit = 1u32 << (i % 32);
            let ground = world.column_shown(col, seed, true);
            let surface = world.column_shown(col, seed, false);
            let mut changed = false;
            let mut taken = false;
            for (part, shown) in [(0, ground), (1, surface)] {
                let word = part * words + i / 32;
                let old = mask[word];
                mask[word] = if shown { old | bit } else { old & !bit };
                changed |= old != mask[word];
                taken |= part == 0 && old & bit == 0 && shown;
            }
            if pit
                && changed
                && (ground || surface)
                && let Some(r) = world.pit_report(col)
            {
                // The far tiles over the column: the finest made and the finest wanted level (-1: none).
                let key =
                    |level: u32| TileKey { level, x: (col.x * 16).div_euclid(CELLS << level), z: (col.y * 16).div_euclid(CELLS << level) };
                let made = (0..=MAX_LEVEL)
                    .find(|&l| ready.contains_key(&key(l)))
                    .map_or(-1, |l| l as i32);
                let want = (0..=MAX_LEVEL)
                    .find(|&l| wanted.contains(&key(l)))
                    .map_or(-1, |l| l as i32);
                log::info!(
                    "pit: col {} {} ground {ground} surface {surface} tile L{made} want L{want} cam {:.0} {:.0} {:.0} {r}",
                    col.x,
                    col.y,
                    cam.x,
                    cam.y,
                    cam.z
                );
            }
            let offset = header + info.len() + i * layers;
            let had = mask[offset..offset + layers].iter().any(|&w| w != 0);
            // chiacraft: in a column the cubes show, what is over its lowest shown cube is theirs
            // too (cubes not stored there are sky), so distant terrain wider or higher than the
            // blocks (`core:lod_merge`'s whole cells) never stands in the air over them.
            let mut above = false;
            // chiacraft (lod-handover, 12-07): by cube, a drawn cube is the cubes' if it holds
            // ground or rests on one that is (air drawn over a cube not here yet is not: the tile
            // stands in for what is missing under it).
            let mut resting = false;
            // chiacraft (lod-handover mask, 12-07, `core:mask_short`): the cubes of the column that
            // are here, still to pass: none left, every layer above is 0 (only a cube here shows).
            let mut left = if short { world.column_cubes(col) } else { u32::MAX };
            // chiacraft (cube-fade-in): the layer bits set now that were not (per word), and all set.
            let mut added = [0u32; 8];
            let mut now_set = [0u32; 8];
            for (word, stored) in mask[offset..offset + layers].iter_mut().enumerate() {
                let mut shown = 0u32;
                if per_cube && left > 0 && (!gated || ground || surface) {
                    let first = low + word as i32 * 32;
                    for y in first..=high.min(first + 31) {
                        let Some((drawn, air)) = world.cube_shown_air(IVec3::new(col.x, y, col.y)) else {
                            resting = false;
                            continue;
                        };
                        resting = drawn && (!air || y == low || resting);
                        if resting {
                            shown |= 1 << (y - first);
                        }
                        left = left.saturating_sub(1);
                        if left == 0 {
                            break;
                        }
                    }
                } else if !per_cube && (ground || surface) {
                    let first = low + word as i32 * 32;
                    for y in first..=high.min(first + 31) {
                        if !(above && short) {
                            above |= world.cube_shown(IVec3::new(col.x, y, col.y));
                        }
                        if above {
                            shown |= 1 << (y - first);
                        }
                    }
                }
                changed |= *stored != shown;
                if word < added.len() {
                    added[word] = shown & !*stored;
                    now_set[word] = shown;
                }
                *stored = shown;
            }
            if per_cube {
                // The column fades in when its first cube is taken (`cubes_have`).
                taken = !had && mask[offset..offset + layers].iter().any(|&w| w != 0);
            }
            if fade_in && layers <= added.len() {
                // chiacraft (cube-fade-in, 12-08): the cubes new to the column fade in, and only
                // they. A cube joining a column already shown (a tower's upper cube) starts the
                // column's fade again for itself; one joining a fade not yet half done joins it,
                // so the cubes that came first don't step back to the far tile.
                let at = (i % 4) * 8;
                let byte = (mask[fades_at + i / 4] >> at) & 255;
                let news = &mut mask[news_at + i * layers..news_at + (i + 1) * layers];
                // Not within two columns of the eye: what a player builds there shows at once.
                let any_added = added[..layers].iter().any(|&a| a != 0) && (col - center).abs().max_element() > 2;
                if taken {
                    news.copy_from_slice(&now_set[..layers]);
                } else if any_added && byte != 255 && byte < 128 {
                    for (n, a) in news.iter_mut().zip(&added[..layers]) {
                        *n |= a;
                    }
                } else if any_added {
                    news.copy_from_slice(&added[..layers]);
                    taken = true;
                }
                // A cube gone is no longer new.
                for (n, s) in news.iter_mut().zip(&now_set[..layers]) {
                    *n &= s;
                }
            }
            (changed, taken.then_some(i))
        };
        let inside = |col: IVec2, at: IVec2| (col - at).abs().max_element() <= half;
        let fade = fade_len();
        let now = Instant::now();
        let mut taken = Vec::new();
        self.mask_parts[0] = mask_t.elapsed().as_secs_f32() * 1000.0;
        let mask_t = Instant::now();
        let budget = mask_budget();
        let same_window = half == self.half && self.mask.len() >= header + info.len();
        if same_window && budget.is_some() && self.mask[header..header + info.len()] != info {
            // chiacraft (turnback-eye 12-07, `core:mask_budget`): the range moved (the eye crossed a
            // cube, or the view's height did): the layer bits are shifted to the new range, not asked
            // again of every column this frame; every column is queued to be redone, nearest first.
            // chiacraft (lodall fix 12-07): the layers word carries lod-handover's PER_CUBE flag in its
            // top bit; read raw, a per-cube mask's old_layers was 2^31 + layers (laptop panic, slice end 2147483685).
            let (old_low, old_layers) = (self.mask[header] as i32, (self.mask[header + 1] & !PER_CUBE) as usize);
            let old_fades = header + info.len() + (w * w) as usize * old_layers;
            let old = std::mem::take(&mut self.mask);
            self.mask = vec![0; mask_len];
            self.mask[..header].copy_from_slice(&old[..header]);
            self.mask[header..header + info.len()].copy_from_slice(&info);
            if let Some(f) = old.get(old_fades..old_fades + fade_words) {
                self.mask[fades_at..news_at].copy_from_slice(f);
            } else {
                self.mask[fades_at..news_at].fill(u32::MAX);
                self.fading.clear();
            }
            let shift = low - old_low;
            // Per cube (lod-handover's `core:lod_cube_handover`, where it is), a bit is that cube's
            // own: layers not held before are 0 (the tile stands in until the column's turn).
            let per_cube = crate::config::try_by_name("core:lod_cube_handover").is_some_and(|id| crate::config::get(id) != 0.0);
            let top = (high - low + 1).max(0) as usize;
            for i in 0..(w * w) as usize {
                let from = &old[header + 2 + i * old_layers..header + 2 + (i + 1) * old_layers];
                // Bit b of the new column is old bit b + shift; over the old top, shown if any was
                // (per cube: not).
                let any = !per_cube && from.iter().any(|&v| v != 0);
                let bit = |b: i64| -> u32 {
                    if b < 0 {
                        0
                    } else if (b as usize) < old_layers * 32 {
                        from[b as usize / 32] >> (b as usize % 32) & 1
                    } else {
                        u32::from(any)
                    }
                };
                let to = &mut self.mask[header + 2 + i * layers..header + 2 + (i + 1) * layers];
                for (k, word) in to.iter_mut().enumerate() {
                    let b0 = (k * 32) as i64 + shift as i64;
                    // Inside the old bits: a word or two shifted; at either end, bit by bit.
                    let mut v = if b0 >= 0 && b0 as usize + 32 <= old_layers * 32 {
                        let (q, r) = (b0 as usize / 32, b0 as usize % 32);
                        if r == 0 { from[q] } else { from[q] >> r | from[q + 1] << (32 - r) }
                    } else {
                        (0..32).fold(0u32, |v, j| v | bit(b0 + j) << j)
                    };
                    let left = top.saturating_sub(k * 32);
                    if left < 32 {
                        v &= (1u32 << left) - 1;
                    }
                    *word = v;
                }
            }
            for z in -half..=half {
                for x in -half..=half {
                    Self::mask_queue(
                        (&mut self.mask_pending, &mut self.mask_order, &mut self.mask_unsorted),
                        center + IVec2::new(x, z),
                        false,
                    );
                }
            }
            self.mask_window = ((w * w) as usize, true);
            self.mask_changed = true;
            self.mask_dirty_all = true;
        } else if half != self.half || self.mask.get(header..header + info.len()) != Some(&info) || self.mask.len() != mask_len {
            self.half = half;
            self.mask = vec![0; mask_len];
            self.mask[header..header + info.len()].copy_from_slice(&info);
            self.mask[fades_at..news_at].fill(u32::MAX);
            self.fading.clear();
            self.center = center;
            self.mask_pending.clear();
            self.mask_order.clear();
            for z in -half..=half {
                for x in -half..=half {
                    let col = center + IVec2::new(x, z);
                    set(&mut self.mask, col);
                }
            }
            self.mask_window = ((w * w) as usize, true);
            self.mask_changed = true;
            self.mask_dirty_all = true;
        }
        if center != self.center {
            let old = self.center;
            self.center = center;
            for z in -half..=half {
                for x in -half..=half {
                    let col = center + IVec2::new(x, z);
                    if !inside(col, old) {
                        // chiacraft (farrec2): its slot held another column: every tile over it is asked again.
                        self.mask_dirty.push(col);
                        // A column come into the window: its slot's fade is the old column's.
                        if self.fading.remove(&slot(col)).is_some() {
                            let i = slot(col);
                            self.mask[fades_at + i / 4] |= 255 << ((i % 4) * 8);
                        }
                        // chiacraft (cube-fade-in): nor its new cubes.
                        let i = slot(col);
                        self.mask[news_at + i * layers..news_at + (i + 1) * layers].fill(0);
                        if budget.is_some() {
                            // Not known yet: the far tiles stand in (as for a column not loaded)
                            // until its turn in the queue.
                            let i = slot(col);
                            self.mask[i / 32] &= !(1 << (i % 32));
                            self.mask[words + i / 32] &= !(1 << (i % 32));
                            self.mask[header + 2 + i * layers..header + 2 + (i + 1) * layers].fill(0);
                            Self::mask_queue((&mut self.mask_pending, &mut self.mask_order, &mut self.mask_unsorted), col, false);
                            self.mask_changed = true;
                        } else {
                            let (c, _) = set(&mut self.mask, col);
                            self.mask_changed |= c;
                        }
                        self.mask_window.0 += 1;
                    }
                }
            }
        }
        self.mask_parts[1] = mask_t.elapsed().as_secs_f32() * 1000.0;
        let mask_t = Instant::now();
        if let Some(budget) = budget {
            for col in changed {
                Self::mask_queue((&mut self.mask_pending, &mut self.mask_order, &mut self.mask_unsorted), col, true);
            }
            // Nearest first: sorted farthest first, taken from the end.
            if self.mask_sorted_at != Some(center) || self.mask_unsorted {
                let c = center;
                self.mask_order
                    .sort_unstable_by_key(|col| std::cmp::Reverse((*col - c).abs().max_element()));
                self.mask_sorted_at = Some(center);
                self.mask_unsorted = false;
            }
            let start = Instant::now();
            let mut done = 0usize;
            while let Some(col) = self.mask_order.pop() {
                let Some(fades) = self.mask_pending.remove(&col) else { continue };
                if !inside(col, center) {
                    continue;
                }
                let one = Instant::now();
                let (c, t) = set(&mut self.mask, col);
                slowest = slowest.max(one.elapsed().as_secs_f32() * 1000.0);
                self.mask_changed |= c;
                if c {
                    self.mask_dirty.push(col);
                }
                if fades {
                    taken.extend(t);
                }
                done += 1;
                // Checked every column: one can take ~0.5 ms (te4b: 64 columns in 28 ms checked every 16).
                if done >= 16 && start.elapsed() >= budget {
                    break;
                }
            }
            self.mask_redone = done;
        } else {
            for col in changed {
                if inside(col, center) {
                    let (c, t) = set(&mut self.mask, col);
                    self.mask_changed |= c;
                    if c {
                        self.mask_dirty.push(col);
                    }
                    taken.extend(t);
                }
            }
        }
        // chiacraft (lod-ab N3): far tiles thin out over columns just taken, so a cube column's
        // shape and colour cross-fade in rather than switch on one frame. Only for what loading
        // brings in (`take_changed_columns`), not a window made anew.
        self.mask_parts[2] = mask_t.elapsed().as_secs_f32() * 1000.0;
        self.mask_slowest = slowest;
        let mask_t = Instant::now();
        // chiacraft (tp-ghost probe, `core:hole_log`): after a teleport, the far tile each column taken now fades from.
        self.tp_taken = ([0; 10], 0);
        if self.tp_at.is_some_and(|t| now - t < TP_PROBE) {
            for &i in &taken {
                let (sx, sz) = ((i % w as usize) as i32, (i / w as usize) as i32);
                let lo = center - IVec2::splat(half);
                let col = lo + IVec2::new((sx - lo.x).rem_euclid(w), (sz - lo.y).rem_euclid(w));
                let level = self.shown_level_at(col * 16 + IVec2::splat(8));
                self.tp_taken.0[level.map_or(9, |l| l.min(8) as usize)] += 1;
            }
            self.tp_taken.1 = if fade.is_zero() { 0 } else { taken.len() as u32 };
        }
        if !fade.is_zero() {
            for i in taken {
                self.fading.insert(i, (now, fade));
            }
        }
        let mut fades_changed = false;
        let mut news_changed = false;
        if !self.fading.is_empty() {
            fades_changed = true;
            let mask = &mut self.mask;
            let dirty = &mut self.mask_dirty;
            // chiacraft (farrec2): the column a slot holds now (the window's, centred on `center`).
            let column = |i: usize| {
                let (sx, sz) = ((i % w as usize) as i32, (i / w as usize) as i32);
                let lo = center - IVec2::splat(half);
                lo + IVec2::new((sx - lo.x).rem_euclid(w), (sz - lo.y).rem_euclid(w))
            };
            self.fading.retain(|&i, (since, duration)| {
                let shown = per_cube || mask[i / 32] >> (i % 32) & 1 != 0;
                let t = (now - *since).as_secs_f32() / duration.as_secs_f32();
                let byte = if !shown || fade.is_zero() || t >= 1.0 { 255 } else { (t * 254.0) as u32 };
                let word = &mut mask[fades_at + i / 4];
                let at = (i % 4) * 8;
                if (*word >> at) & 255 != byte {
                    dirty.push(column(i));
                }
                *word = *word & !(255 << at) | byte << at;
                if byte == 255 {
                    // chiacraft (cube-fade-in): faded in, its cubes are no longer new.
                    let news = &mut mask[news_at + i * layers..news_at + (i + 1) * layers];
                    if news.iter().any(|&n| n != 0) {
                        news.fill(0);
                        news_changed = true;
                    }
                }
                byte != 255
            });
        }
        self.mask_parts[3] = mask_t.elapsed().as_secs_f32() * 1000.0;
        let mask_t = Instant::now();
        render.lod_half = half as u32;
        // chiacraft (lod-ab, 11-29): the cubes fade into far tiles over a band before where they end
        // (`world_render::fade_band`), so the switch from tile to cube is a dither, not a snap (Ronald:
        // "all of a sudden becomes like cubes"). Ours from 11-04 (dac38cd8d), lost when distant terrain
        // went back to upstream's code (1d6aa7c0e).
        render.lod_fade = self.ring_radius(view);
        // chiacraft (lod-ab 11-29): the share of columns in `hide`'s disc (view / 2 cubes) whose ground
        // the cubes show; below 60% the tiles come back there, at 90% they go again. pqdevA's 20x stop
        // had 1 of 1521 columns shown and a sky hole under the camera for seconds.
        let r = view / 2;
        let (mut inside_disc, mut shown) = (0u32, 0u32);
        let mut nearest_missing = i32::MAX;
        for z in -r..=r {
            for x in -r..=r {
                if x * x + z * z <= r * r {
                    let i = slot(center + IVec2::new(x, z));
                    inside_disc += 1;
                    let bit = u32::from(self.column_settled(i));
                    shown += bit;
                    if bit == 0 {
                        nearest_missing = nearest_missing.min(x * x + z * z);
                    }
                }
            }
        }
        // The nearest missing column's near side, less the camera's place in its own column.
        self.covered_reach = if nearest_missing == i32::MAX {
            (r + 1) * 16
        } else {
            (((nearest_missing as f32).sqrt() - 1.0) * 16.0)
                .floor()
                .max(0.0) as i32
        };
        // chiacraft (coarsepatch, 12-06, debug): `core:hole_log`, the nearest columns still missing.
        if nearest_missing != i32::MAX && super::world::ClientWorld::hole_log() {
            static LAST: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
            let mut last = LAST.lock().unwrap();
            if last.is_none_or(|t| t.elapsed().as_secs() >= 5) {
                *last = Some(Instant::now());
                let mut missing: Vec<(i32, IVec2)> = Vec::new();
                for z in -r..=r {
                    for x in -r..=r {
                        let i = slot(center + IVec2::new(x, z));
                        if x * x + z * z <= r * r && !self.column_settled(i) {
                            missing.push((x * x + z * z, center + IVec2::new(x, z)));
                        }
                    }
                }
                missing.sort_unstable_by_key(|m| m.0);
                log::info!("lod holes: {} of {inside_disc} disc columns not shown, centre {center}", missing.len());
                for (_, col) in missing.iter().take(8) {
                    log::info!("lod hole: col {} {}{}", col.x, col.y, world.hole_report(*col));
                }
            }
        }
        let share = shown as f32 / inside_disc.max(1) as f32;
        if self.hide_covered && share < 0.6 || !self.hide_covered && share >= 0.9 {
            self.hide_covered = !self.hide_covered;
            log::info!(
                "lod hide disc {} ({:.0}% of its columns shown)",
                if self.hide_covered { "left to the cubes" } else { "drawn by tiles" },
                share * 100.0
            );
        }
        self.mask_parts[4] = mask_t.elapsed().as_secs_f32() * 1000.0;
        let mask_t = Instant::now();
        if self.mask_changed {
            self.mask_changed = false;
            // chiacraft (lod-ab, lu21): what the near mask holds, to see why merged cells showed
            // over near blocks in some runs and not others.
            if self
                .mask_logged
                .is_none_or(|t: Instant| t.elapsed().as_secs() >= 10)
            {
                self.mask_logged = Some(Instant::now());
                let cols = (w * w) as usize;
                let bits = |part: usize| {
                    (0..cols)
                        .filter(|&i| self.mask[part * words + i / 32] >> (i % 32) & 1 != 0)
                        .count()
                };
                let layer_bits: u32 = self.mask[header + info.len()..fades_at]
                    .iter()
                    .map(|v| v.count_ones())
                    .sum();
                log::info!(
                    target: "weft_engine::client::lod",
                    "lod mask: {} of {cols} columns ground shown, {} surface, {layer_bits} cube layers; range {low}..={high}, centre {center}, cam y {:.0}; {} columns queued",
                    bits(0),
                    bits(1),
                    cam.y,
                    self.mask_pending.len()
                );
            }
            render.set_lod_mask(gpu, &self.mask);
            render.lod_mask_cpu.0.clone_from(&self.mask);
        } else if fades_changed {
            // chiacraft (cube-fade-in): the new bits only when they changed.
            let end = if news_changed { self.mask.len() } else { news_at };
            render.set_lod_mask_from(gpu, fades_at, &self.mask[fades_at..end]);
            render.lod_mask_cpu.0.clone_from(&self.mask);
        }
        // chiacraft (far ground cull, 12-06): the copy `WorldRenderer::draw` reads is the mask just
        // uploaded, and where it is centred (`covered_columns` asks for the camera's column).
        self.mask_parts[5] += mask_t.elapsed().as_secs_f32() * 1000.0;
        if render.lod_mask_cpu.1 != (self.center, self.half) {
            render.lod_mask_cpu.0.clone_from(&self.mask);
            render.lod_mask_cpu.1 = (self.center, self.half);
        }
        // chiacraft (farrec2): the copy now holds every change; its cover cache asks again over them.
        render.lod_mask_dirty.0.append(&mut self.mask_dirty);
        render.lod_mask_dirty.1 |= std::mem::take(&mut self.mask_dirty_all);
    }

    fn select(&self, view: LodView, heights: (f64, f64)) -> FxHashSet<TileKey> {
        self.select_in(view, heights, all_around())
    }

    /// `select` with the split rule chosen: `all` splits by `LodView::area_faced` (the same in every
    /// direction), else by the screen area each tile covers now (only tiles in the frustum split).
    fn select_in(&self, view: LodView, heights: (f64, f64), all: bool) -> FxHashSet<TileKey> {
        self.select_path(view, heights, all, flight_path(view))
    }

    /// `select_in` with the flight ahead given (`flight_path`): tiles not made yet within two tile
    /// sizes of that stretch split on the conservative envelope, as under the camera.
    fn select_path(&self, view: LodView, heights: (f64, f64), all: bool, path: Option<(DVec2, DVec2)>) -> FxHashSet<TileKey> {
        if all && by_distance() {
            return self.select_by_distance(view, heights, dist_rule(view.reach as f64, lod_detail()));
        }
        let top = CELLS << self.max_level;
        let p = glam::DVec2::new(view.pos.x, view.pos.z);
        let reach = view.reach as f64;
        let (lo, hi) = (((p - reach) / top as f64).floor().as_ivec2(), ((p + reach) / top as f64).floor().as_ivec2());
        let planes = super::world_render::projection_planes(view.projection);
        // Allow overlap from slopes, walls and conservative height envelopes.
        // chiacraft (view-all, 12-06): all around, the screens it takes to look round: the full turn over
        // the lens's width, and a quarter more for the land below the lens's lower edge (the memory caps
        // below still hold the quads).
        let around = if all {
            let fx = view.projection.row(0).truncate().length().max(1e-3) as f64;
            (std::f64::consts::TAU / (2.0 * (1.0 / fx).atan())).clamp(1.0, 8.0) * 1.25
        } else {
            1.0
        };
        let budget = (view.tiles_per_screen * 8.0 * around).ceil().max(16.0) as usize;
        // Pre-refine the central crowns while scrolling through a long lens.
        // Score the central patch as it would appear at the next magnification,
        // within the same split and quad budgets. Keep the normal view intact.
        let fy = view.projection.row(1).truncate().length();
        let focus = (self.zooming && !all && fy > 20.0 && fy < 74.0).then(|| {
            let scale = (74.0 / fy).min(2.6);
            let projection = Mat4::from_scale(glam::Vec3::new(scale, scale, 1.0)) * view.projection;
            (LodView { projection, ..view }, super::world_render::projection_planes(projection))
        });
        let area = |min: glam::Vec3, max: glam::Vec3| {
            if all {
                return view.area_faced(min, max);
            }
            let base = view.area(min, max, &planes);
            if base > 0.0 && let Some((lens, inner)) = &focus {
                return base.max(lens.area(min, max, inner));
            }
            base
        };
        let mut tree = FxHashSet::default();
        let mut queue = BinaryHeap::new();
        let near_first = near_first();
        // chiacraft (farpath, 12-07): within two tile sizes of the flight ahead (from the camera on, so
        // also all round the camera while flying: a turn or a reversal at speed finds refined land).
        let on_path = |key: TileKey| {
            path.is_some_and(|path| {
                let size = key.size() as f64;
                let centre = key.origin().as_dvec2() + size * 0.5;
                ahead::to_stretch(centre, path) - size * std::f64::consts::FRAC_1_SQRT_2 < 2.0 * size
            })
        };
        // A split only the path asked for: the tile not made, not under the camera (flight_measure's cost).
        let path_only = |key: TileKey| {
            path.is_some()
                && !self.ready.contains_key(&key)
                && !self.cached_heights.contains_key(&key)
                && key.distance(p).0 >= key.size() as f64
                && on_path(key)
        };
        let (mut path_leaves, mut path_quads) = (0usize, 0usize);
        let in_range = |key: TileKey| {
            let (near, far) = key.distance(p);
            near <= reach && far >= view.hide as f64
        };
        let priority = |key: TileKey| {
            if key.level <= self.memory_min_level {
                return None;
            }
            let known = self
                .ready
                .get(&key)
                .map(|t| t.y)
                .or_else(|| self.cached_heights.get(&key).copied());
            let origin = key.origin();
            let bounds = |height: (f64, f64)| {
                let min = (DVec3::new(origin.x as f64, height.0, origin.y as f64) - view.pos).as_vec3();
                let max =
                    (DVec3::new(origin.x as f64 + key.size() as f64, height.1, origin.y as f64 + key.size() as f64) - view.pos).as_vec3();
                (min, max)
            };
            let (min, max) = bounds(heights);
            let possible = area(min, max);
            if possible == 0.0 {
                return None;
            }
            // chiacraft (lod-ab 11-29): a tile not made yet splits on the conservative envelope (below
            // every made tile, as an unsampled peak), so the finest tiles beside the camera are asked at
            // once instead of one level per round trip of their parent (up to 7 after a fast flight).
            // Only at the camera itself (within a tile's size of it): split everywhere, the wanted set
            // filled with fine tiles over the whole reach, and a coarse tile, which goes only once all
            // four of its children are made, stood as giant steps under the camera for 7-17 s after
            // the 20x stop (near3 nNfA/nLodA/nAllA against nOffA's 1-2 s, 11-29).
            let Some((low, high)) = known else {
                let at_camera = key.distance(p).0 < key.size() as f64;
                return (near_first && (at_camera || on_path(key)) && possible > 1.0).then_some((false, possible.to_bits(), key));
            };
            let (min, max) = bounds((low as f64, high as f64));
            let sampled = area(min, max);
            // Drawn bounds prioritize visible geometry. An unsampled peak remains eligible within
            // the conservative height envelope, below visible geometry that exceeds its budget.
            if sampled > 1.0 { Some((true, sampled.to_bits(), key)) } else { (possible > 1.0).then_some((false, possible.to_bits(), key)) }
        };
        for z in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                let key = TileKey { level: self.max_level, x, z };
                if in_range(key) {
                    tree.insert(key);
                    if let Some(candidate) = priority(key) {
                        queue.push(candidate);
                    }
                }
            }
        }
        let mut leaves = tree.len();
        let mut refused = 0;
        // chiacraft (ringbudget, 12-03): the ring's splits are held to the far-tile memory, in
        // quads: each tile's as last meshed, else its level's mean among the tiles made. At view 32
        // on the import the ring at 96 wanted 11.5-11.8M of the 12.58M quads (fcr; 6.4-7.7M without
        // it), and any fade or start-up overlap then failed an upload and raised the floor (fc3c:
        // 64-block slabs). Ring splits stop at `ring_share()` of the budget; the nearest, largest
        // tiles split first, so the ground just past the cubes keeps its blocks.
        let quads_of = self.pick_quads();
        let cap = (super::world_render::lod_selection_quads() as f64 * ring_share()) as usize;
        let mut quads: usize = tree.iter().map(quads_of).sum();
        let mut ring_held = 0;
        let total_cap = self.pick_cap();
        let mut total_held = 0;
        // chiacraft (lod-ab, 12-01): `core:lod_split_keep` (0.125): a tile split now (shown finer)
        // stays split while the tree is within the budget and this share over it; a new split needs the
        // budget itself. Without the gap, two tiles near the budget's edge traded places as the camera
        // moved a little, and a distant mountain flipped between a smooth hill and its spires.
        let keep = if self.still_pick { 0.0 } else { split_keep() };
        let split_now: FxHashSet<TileKey> = if keep > 0.0 {
            let mut set = FxHashSet::default();
            for &k in &self.frontier {
                let mut k = k;
                while k.level < self.max_level {
                    k = k.parent();
                    if !set.insert(k) {
                        break;
                    }
                }
            }
            set
        } else {
            FxHashSet::default()
        };
        let roomy = budget + (budget as f64 * keep) as usize;
        while let Some((_, _, key)) = queue.pop() {
            let children = key.children().map(|child| in_range(child).then_some(child));
            let count = children.iter().flatten().count();
            // chiacraft (view-all, 12-06): turning in place (`turn_hold`), a tile split now stays split
            // whatever the tile count (the memory cap below still holds): a turn never coarsens resident detail.
            let limit = if split_now.contains(&key) { if all && self.turn_hold { usize::MAX } else { roomy } } else { budget };
            // chiacraft (lod-block-ring): in the ring past the cubes a tile on screen splits down to
            // level 0 (1-block cells) over the budget, so the first tiles past the cubes are as fine
            // as they are (lc13: level 1-2 there at fov 70, their crowns 2-4-block boxes).
            let in_ring = key.level > 0 && (key.distance(p).0 as i32) < view.ring;
            let added = children
                .iter()
                .flatten()
                .map(quads_of)
                .sum::<usize>()
                .saturating_sub(quads_of(&key));
            // chiacraft (ringbudget, 12-03): no split at all past `SELECT_SHARE` of the budget. fcp: the
            // ring cap alone held only splits over the tile count; under it the ring's level-0 tiles
            // still split, the wanted set reached 12.62M of 12.58M, uploads failed and the floor rose
            // to 6 (lod_settled never held, 300 s per pose).
            if quads + added > total_cap {
                refused += 1;
                total_held += 1;
                continue;
            }
            let ring_room = in_ring && quads + added <= cap;
            if in_ring && !ring_room {
                ring_held += 1;
            }
            if !ring_room && leaves + count - 1 > limit {
                refused += 1;
                continue;
            }
            leaves = leaves + count - 1;
            quads += added;
            if path_only(key) {
                path_leaves += count - 1;
                path_quads += added;
            }
            for child in children.into_iter().flatten() {
                tree.insert(child);
                if let Some(candidate) = priority(child) {
                    queue.push(candidate);
                }
            }
        }
        if flap_log() {
            log::info!(
                "lod budget: {leaves} leaves of {budget}, {refused} splits refused, tree {}, ~{:.2}M quads (ring cap {:.2}M, {ring_held} ring splits held; total cap {:.2}M, {total_held} splits held)",
                tree.len(),
                quads as f64 / 1e6,
                cap as f64 / 1e6,
                total_cap as f64 / 1e6
            );
        }
        if path.is_some() || path_leaves > 0 {
            flight::path_share(path_leaves as f32 / leaves.max(1) as f32 * 100.0, path_quads as f32 / quads.max(1) as f32 * 100.0);
        } else {
            flight::path_share(0.0, 0.0);
        }
        tree
    }

    /// chiacraft (pickcost, 12-10, `core:lod_pick_real_cost`): what a tile costs the pick, in quads. A
    /// ready tile its real cost (a GPU-made far tile its fixed buffer, `far_lod::TILE_WORDS`), a tile not
    /// made yet that will be GPU-made the same, others as before (their last made count, else their
    /// level's mean, else `guess_quads`). Before, a GPU-made tile never entered `made_quads` and was
    /// counted at the CPU tiles' level mean: the cap and the memory disagreed at any share.
    fn pick_quads(&self) -> impl Fn(&TileKey) -> usize + Copy + '_ {
        let rule = self.quads_rule();
        move |k: &TileKey| -> usize {
            rule.quads(k, || self.ready.get(k).map(|t| t.quads), || self.made_quads.get(k).copied())
        }
    }

    /// chiacraft (pick thread, 12-11): what `pick_quads` reads besides the tiles, so the pick thread counts alike.
    fn quads_rule(&self) -> QuadsRule {
        QuadsRule {
            mean: if flag("core:level_sums") { self.made_sums } else { level_sums(&self.made_quads) }
                .map(|(q, n)| q.checked_div(n).unwrap_or(0)),
            real: pick_real_cost(),
            far_gpu: self.far_gpu,
            far_quads: super::world_render::far_lod::TILE_WORDS.div_ceil(4) as usize,
        }
    }

    /// chiacraft (pickcost, 12-10, `core:lod_pick_real_cost`): the quads the pick may fill: its share
    /// of the budget (`select_share`), and no more than `ROOM_SHARE` of it less what stand-ins and
    /// fading tiles the last pick did not want hold. They count against the memory but were not the
    /// pick's, so at share 0.40 the memory still filled (tlMS2ac: 56 refused uploads, 2.9 s apart).
    /// Off: the share alone, as before.
    fn pick_cap(&self) -> usize {
        let budget = super::world_render::lod_budget_quads();
        let cap = (super::world_render::lod_selection_quads() as f64 * self.select_share) as usize;
        if !pick_real_cost() {
            return cap;
        }
        cap.min(((budget as f64 * ROOM_SHARE) as usize).saturating_sub(self.outside_quads(false)))
    }

    /// chiacraft (pickcost): the far memory held by tiles outside the last pick: stand-ins and fading tiles,
    /// and with `shown` also shown tiles it no longer wants (merge-waiting children). `shown` is for the
    /// climb's estimate only (conservative there): in the cap it would pump in flight, a coarser pick
    /// leaving more children shown and the cap smaller again (Horizon gap's review).
    fn outside_quads(&self, shown: bool) -> usize {
        let wanted = &self.wanted_set;
        let mut held: FxHashSet<TileKey> = self.standin.iter().copied().collect();
        for (&parent, fade) in &self.transitions {
            held.insert(parent);
            held.extend(&fade.fine);
        }
        if shown {
            held.extend(self.frontier.iter().copied());
        }
        held.iter()
            .filter(|k| !wanted.contains(k))
            .filter_map(|k| self.ready.get(k))
            .map(|t| t.quads)
            .sum()
    }

    /// chiacraft (fardist, 12-07, LOD study #1): the tiles all around `view` at the level their distance
    /// wants (`dist_level`, to the tile's centre, its height range counted), independent of screen area.
    /// Only the innermost split settles to a fixed boundary when still. In motion a tile
    /// split now stays split while its children are one level finer than wanted (the band against
    /// flapping at a boundary); it merges once the camera is a whole band away. The memory floor and the
    /// quad cap (`SELECT_SHARE` of the far-tile memory) still hold, nearest tiles split first.
    fn select_by_distance(&self, view: LodView, heights: (f64, f64), rule: (f64, f64, f64)) -> FxHashSet<TileKey> {
        let split_now = self.split_now(rule);
        // chiacraft (ancestor drop, hysteresis cap, 12-11, Manager): every split above a shown tile, at any depth.
        // Under `core:lod_drop_covered` one queue, nearest first, with a shown split counted at half its distance
        // (`SHOWN_DISCOUNT`): a new split takes the room of a shown one only from twice as near, the farthest shown
        // merge first, and once a shown split is refused no new split takes room after it. The two-class cap (all
        // shown splits first) starved the way ahead: tlDCNac at 10x held 6,000-10,500 new splits a second while
        // fine tiles 1-1.5 km away the picture already showed kept the cap (10x out 52% ahead, 17.9 s at 0%). Before
        // either, the cap
        // refused whichever split popped while the sum sat at its edge and let smaller later ones in; the tile
        // sizes it counts move by thousands of quads a frame as tiles land, so the refused split changed pick to
        // pick, and a shown one merged its whole subtree for one frame (tlDCFac 391.98 s: 1101 tiles, 524
        // within 512 b, under 14 L3 and 5 L4 splits, with a 36-77 ms hitch; tlDCac 3x: far dips of 159-526).
        let drop = drop_covered();
        // chiacraft (pick cost, P5, `core:lod_pick_lean`): the caller's `frontier_above` (the same set, built once
        // for this pick and the merge hold) when it is fresh.
        let built: FxHashSet<TileKey>;
        let shown_above: &FxHashSet<TileKey> = if drop && self.frontier_above_fresh {
            &self.frontier_above
        } else if drop {
            built = split_ancestors(self.frontier.iter().copied(), self.max_level);
            &built
        } else {
            built = FxHashSet::default();
            &built
        };
        let damped = self.damped_drop_gone();
        let empty = FxHashSet::default();
        let ctx = SelectCtx {
            max_level: self.max_level,
            memory_min_level: self.memory_min_level,
            still: self.still_pick,
            split_now: &split_now,
            shown_above,
            drop_gone: damped.as_ref().unwrap_or(&self.drop_gone),
            drop,
            cap: self.pick_cap(),
            // chiacraft (cap edge): the last pick's tree under this rule (as `split_now`'s band).
            last: if self.band_rule == Some(rule) { &self.band } else { &empty },
        };
        let span_of = |key: TileKey| {
            self.ready
                .get(&key)
                .map(|t| (t.y.0 as f64, t.y.1 as f64))
                .or_else(|| self.cached_heights.get(&key).map(|&(l, h)| (l as f64, h as f64)))
        };
        select_dist(view, heights, rule, &ctx, span_of, self.pick_quads())
    }

    // The worker can skip requests. Hysteresis must use the band accepted for rendering,
    // even if a newer result was computed and discarded. Walk ancestors on the selector thread.
    fn split_now(&self, rule: (f64, f64, f64)) -> FxHashSet<TileKey> {
        if self.band_rule != Some(rule) {
            return FxHashSet::default();
        }
        split_ancestors(self.frontier.intersection(&self.band).copied(), self.max_level)
    }

    fn plan_key(&self, view: LodView, zooming: bool) -> Option<(DVec3, PickSettings)> {
        if !self.still_pick
            || zooming
            || self.memory_retry.is_some()
            || self.import_wait.is_some_and(|(d, _)| d == self.dim)
            || !opt_in("core:lod_stable_plan")
            || !all_around()
            || !by_distance()
        {
            return None;
        }
        Some((view.pos, self.pick_settings_for(view)))
    }

    fn pick_settings_for(&self, view: LodView) -> PickSettings {
        PickSettings {
            reach: view.reach,
            hide: view.hide,
            ring: view.ring,
            scale: view.tiles_per_screen,
            rule: dist_rule(view.reach as f64, lod_detail()),
            share: self.select_share,
            budget: super::world_render::lod_budget_quads(),
            selection_budget: super::world_render::lod_selection_quads(),
            far_gpu: self.far_gpu,
            floor: self.memory_min_level,
            drop: drop_covered(),
            real_cost: pick_real_cost(),
            near_edge: split_near_edge(),
        }
    }

    fn pick(&mut self, view: LodView, heights: (f64, f64), normal: Option<LodView>) -> FxHashSet<TileKey> {
        self.pick_from(view, heights, normal, None)
    }

    /// `pick`, with the tree and its request order already chosen by the pick thread (`given`, for `normal` none:
    /// `pick_thread`); the rest (stand-ins, drop split, merge track, alive) as for a pick here.
    fn pick_from(
        &mut self,
        view: LodView,
        heights: (f64, f64),
        normal: Option<LodView>,
        given: Option<(FxHashSet<TileKey>, Vec<TileKey>)>,
    ) -> FxHashSet<TileKey> {
        self.heights_at = heights;
        self.max_level = root_level(view.reach);
        if self.import_wait.is_some_and(|(d, _)| d == self.dim) {
            self.settled_plan = None;
            self.wanted.clear();
            self.wanted_set.clear();
            return FxHashSet::default();
        }
        // chiacraft (pick cost, 12-11: laptop 3x "lod pick" 0.36 ms a frame on 732058d33, 1.45 on b4c51c9eb with
        // the drop key): its parts, in the `update split` line.
        self.still_applied = self.still_pick;
        let part = crate::diag::part("lod pick: select");
        let mut sorted = None;
        let plan = self.plan_key(view, normal.is_some());
        let reuse = plan.is_some() && plan == self.settled_plan && !self.band.is_empty() && given.is_none();
        let (mut needed, wide) = match (given, normal) {
            // Rebuild residency, ordering and coverage below, even when the target tree is unchanged.
            (None, None) if reuse => (self.band.clone(), None),
            (Some((needed, order)), _) => {
                sorted = Some(order);
                (needed, None)
            }
            // Zoomed: the zoom's own detail where it looks (frustum), the normal lens's all around.
            (None, Some(wide)) if !view.similar(wide) => {
                (self.select_in(view, heights, false), Some(self.select(wide, heights)))
            }
            (None, _) => (self.select(normal.unwrap_or(view), heights), None),
        };
        // chiacraft (lod-detail-band): what the all-around pick by distance chose, and by which rule.
        self.settled_plan = plan;
        if !reuse && all_around() && by_distance() {
            self.band.clone_from(wide.as_ref().unwrap_or(&needed));
            self.band_rule = Some(dist_rule(normal.unwrap_or(view).reach as f64, lod_detail()));
        }
        let p = glam::DVec2::new(view.pos.x, view.pos.z);
        let reach = view.reach as f64;
        self.remembered.retain(|&key, at| {
            let (near, far) = key.distance(p);
            near <= reach && far >= view.hide as f64 && view.pos.distance_squared(*at) <= (2.0 * key.size() as f64).powi(2)
        });
        self.remembered.extend(
            wide.as_ref()
                .unwrap_or(&needed)
                .iter()
                .map(|&key| (key, view.pos)),
        );
        self.zoom_only
            .retain(|key| !self.remembered.contains_key(key));
        drop(part);
        let part = crate::diag::part("lod pick: stand-ins");
        self.standin.clear();
        // chiacraft (standin-local, 12-10, tlDTac 539.805 s): under `core:lod_standin_local` only the shown tiles
        // under a root that isn't ready stand in, not the whole view's: one root missing (a new one entering
        // range, or one freed for room) turned every shown tile's ancestors into stand-ins, 200-300 tiles, and
        // its arrival rebuilt the whole shown set in one frame (1426 -> 1214 shown, the cap unchanged).
        let missing: FxHashSet<TileKey> = needed
            .iter()
            .copied()
            .filter(|k| k.level == self.max_level && !self.ready.contains_key(k))
            .collect();
        let local = standin_local();
        if !missing.is_empty() {
            for &key in self.frontier.iter().filter(|k| k.level <= self.max_level) {
                let (near, far) = key.distance(p);
                if near > reach || far < view.hide as f64 {
                    continue;
                }
                if local && !missing.contains(&key.ancestor_at(self.max_level)) {
                    continue;
                }
                let mut ancestor = key;
                loop {
                    if needed.insert(ancestor) && wide.as_ref().is_none_or(|w| !w.contains(&ancestor)) {
                        self.standin.insert(ancestor);
                    }
                    if ancestor.level == self.max_level {
                        break;
                    }
                    ancestor = ancestor.parent();
                }
            }
        }
        drop(part);
        let part = crate::diag::part("lod pick: drop split");
        self.drop_split(&needed, wide.is_none());
        drop(part);
        let part = crate::diag::part("lod pick: merge track and estimate");
        self.wanted.clear();
        self.wanted
            .extend(needed.iter().copied().filter(|k| !self.drop_gone.contains(k)));
        let lean = pick_lean();
        self.wanted_set.clear();
        self.wanted_set.extend(self.wanted.iter().copied());
        if drop_covered() {
            self.merge_track(&needed);
            // chiacraft (ancestor drop): the climb's own estimate, from this pick (`lod memory soft`).
            let budget = super::world_render::lod_budget_quads().max(1) as f64;
            let quads_of = self.pick_quads();
            let (mut tree, mut unmade) = (0usize, 0usize);
            for k in &self.wanted {
                let q = quads_of(k);
                tree += q;
                if !self.ready.contains_key(k) {
                    unmade += q;
                }
            }
            self.pick_unmade = if tree == 0 { 0.0 } else { unmade as f64 / tree as f64 };
            self.pick_outside = self.outside_quads(true) as f64 / budget;
        }
        if let Some(wide) = &wide {
            self.wanted.extend(wide.difference(&needed).copied());
            self.wanted_set.extend(wide.difference(&needed).copied());
        }
        drop(part);
        self.prune_cover_held();
        // chiacraft (lc1, 12-11, `core:pick_flip_probe`, off): does the pick flip while standing?
        if opt_in("core:pick_flip_probe") {
            let cap = self.pick_cap();
            let outside = self.outside_quads(false);
            let tag = |k: TileKey| -> u8 {
                let parent = (k.level < MAX_LEVEL).then(|| k.parent());
                u8::from(self.ready.contains_key(&k))
                    | u8::from(self.frontier.contains(&k)) << 1
                    | u8::from(self.cached_heights.contains_key(&k)) << 2
                    | u8::from(parent.is_some_and(|p| self.ready.contains_key(&p))) << 3
                    | u8::from(parent.is_some_and(|p| self.cached_heights.contains_key(&p))) << 4
            };
            pick_flips(&self.wanted, self.still_pick, cap, outside, tag);
        }
        let _part = crate::diag::part("lod pick: alive and order");
        {
            let _age = crate::diag::part("lod pick: age jobs");
            let now = Instant::now();
            self.picks += 1;
            self.alive_added.clear();
            self.alive_expired.clear();
            for &key in &self.wanted {
                if self.alive_seen.insert(key, now).is_none() {
                    self.alive_added.push(key);
                }
            }
            self.alive_new += self.alive_added.len() as u64;
            self.alive_seen.retain(|&key, seen| {
                let keep = now.duration_since(*seen) < ALIVE_GRACE;
                if !keep {
                    self.alive_expired.push(key);
                }
                keep
            });
        }
        let changes = self.alive_added.len() + self.alive_expired.len();
        if changes != 0 {
            let _publish = crate::diag::part("lod pick: publish jobs");
            // Workers only query membership. Publish one complete update, including
            // swaps with no net size change. Build large replacements outside the lock.
            if changes >= self.alive_seen.len() {
                let next = self.alive_seen.keys().copied().collect();
                let old = std::mem::replace(&mut *self.alive.write(), next);
                drop(old);
            } else {
                let mut alive = self.alive.write();
                for key in &self.alive_expired {
                    alive.remove(key);
                }
                alive.extend(self.alive_added.iter().copied());
            }
        }
        let _order = crate::diag::part("lod pick: order jobs");
        let order = std::mem::take(&mut self.wanted);
        if let Some(sorted) = sorted {
            // chiacraft (pick thread): the thread's order over its tree; stand-ins found here (not in its tree) first,
            // and the tiles let go (`drop_gone`) left out, as `wanted` leaves them.
            let mut out: Vec<TileKey> = order.into_iter().filter(|k| self.standin.contains(k)).collect();
            out.extend(sorted.into_iter().filter(|k| !self.drop_gone.contains(k)));
            self.wanted = out;
            return needed;
        }
        let ctx = OrderCtx::new(view, heights, self.max_level, lean);
        self.wanted = order_tiles(
            order,
            &needed,
            |k| self.cache_misses.contains(k),
            &ctx,
            |k| !self.ready.contains_key(k) || self.stale.contains(k),
            |k| self.cached_heights.contains_key(k),
        );
        // Keep the lens requests first in the queue, but never replace the
        // ordinary coverage tree with just the narrow frustum while zoomed.
        // Both sets are already requested. Only the wide set is remembered.
        if let Some(wide) = wide {
            needed.extend(wide);
        }
        needed
    }

    /// chiacraft (ancestor drop, `core:lod_drop_covered`): sorts the tree's split tiles (those with a child
    /// in it) into let go (`drop_gone`: all children shown, none fading, for `DROP_HOLD`), cover
    /// (`drop_covering`) and kept for their level (`drop_kept`, the top `DROP_KEEP` levels). The tree stays
    /// whole for `cover`, which finds the shown set through it; only `wanted` leaves out the let go ones,
    /// so their meshes become spares. Stand-ins are never let go. Off, or zoomed: none.
    /// chiacraft (rs1, 12-11): whether a tile under `k` (or `k`) had its upload refused within `REFUSED_HOLD`.
    fn refused_under(&self, k: TileKey, now: Instant) -> bool {
        self.refused_at
            .iter()
            .any(|(r, t)| r.level <= k.level && r.ancestor_at(k.level) == k && now - *t < REFUSED_HOLD)
    }

    /// chiacraft (rs1, 12-11): whether the shown set draws all of `k`'s area: a shown, ready tile at `k` or
    /// above it, or all four children's areas drawn (down to level 0).
    fn area_drawn(&self, k: TileKey) -> bool {
        let mut up = k;
        loop {
            if self.frontier.contains(&up) {
                return self.ready.contains_key(&up);
            }
            if up.level >= self.max_level {
                break;
            }
            up = up.parent();
        }
        k.level > 0 && k.children().iter().all(|&c| self.area_drawn(c))
    }

    /// chiacraft (rs1, 12-11, `core:hole_log`): for each upload refused in the last 2 s, after each frontier
    /// change, whether its area is still drawn by the shown set; logs when it is not (tlRD1x3 537.975 s: L3 9,5
    /// refused at the full budget, then a near tile drawn as sky for 0.17 s), with what is shown there and
    /// whether the refused tile's ancestors are ready, wanted or let go by the drop.
    fn cover_probe(&mut self) {
        if self.refused_at.is_empty() || !super::world::ClientWorld::hole_log() {
            return;
        }
        let now = Instant::now();
        let recent: Vec<(TileKey, Instant)> = self
            .refused_at
            .iter()
            .filter(|(_, t)| now - **t < Duration::from_secs(2))
            .map(|(&k, &t)| (k, t))
            .collect();
        for (k, t) in recent {
            if self.area_drawn(k) {
                continue;
            }
            let mut chain = Vec::new();
            let mut up = k;
            while up.level < self.max_level {
                up = up.parent();
                chain.push(format!(
                    "L{} {},{}{}{}{}{}",
                    up.level,
                    up.x,
                    up.z,
                    if self.ready.contains_key(&up) { " ready" } else { "" },
                    if self.frontier.contains(&up) { " shown" } else { "" },
                    if self.wanted.contains(&up) { " wanted" } else { "" },
                    if self.drop_gone.contains(&up) { " let go" } else { "" },
                ));
            }
            let shown_under = self
                .frontier
                .iter()
                .filter(|f| f.level < k.level && f.ancestor_at(k.level) == k)
                .count();
            log::info!(
                "lod cover probe: refused {:?} {:.0} ms ago, its area not all drawn; itself{}{}; {} shown tiles under it; above: {}",
                k,
                (now - t).as_secs_f64() * 1000.0,
                if self.ready.contains_key(&k) { " ready" } else { " not ready" },
                if self.frontier.contains(&k) { " shown" } else { "" },
                shown_under,
                chain.join(" > ")
            );
        }
    }

    /// chiacraft (rs1 cover, 12-11, `core:hole_log`): a shown tile freed off screen for room (`memory_soft_fail`)
    /// in the last 5 s, now on screen with its area not all drawn: the hole the room-making left (tlLC1h 819.0 s:
    /// freed facing +z, seen at the turn back). Logged once a tile, with what is shown and ready above it.
    fn freed_probe(&mut self) {
        if self.freed_shown.is_empty() {
            return;
        }
        let now = Instant::now();
        self.freed_shown.retain(|_, t| now - *t < Duration::from_secs(5));
        let Some(view) = self.wanted_at else { return };
        let planes = super::world_render::projection_planes(view.projection);
        let heights = self.heights_at;
        let seen: Vec<(TileKey, Instant)> = self
            .freed_shown
            .iter()
            .filter(|(k, _)| !self.area_drawn(**k))
            .filter(|(k, _)| {
                let (o, size) = (k.origin(), k.size());
                let min = (DVec3::new(o.x as f64, heights.0, o.y as f64) - view.pos).as_vec3();
                let max = (DVec3::new((o.x + size) as f64, heights.1, (o.y + size) as f64) - view.pos).as_vec3();
                view.area(min, max, &planes) > 0.0
            })
            .map(|(&k, &t)| (k, t))
            .collect();
        for (k, t) in seen {
            self.freed_shown.remove(&k);
            let mut chain = Vec::new();
            let mut up = k;
            while up.level < self.max_level {
                up = up.parent();
                chain.push(format!(
                    "L{} {},{}{}{}{}",
                    up.level,
                    up.x,
                    up.z,
                    if self.ready.contains_key(&up) { " ready" } else { "" },
                    if self.frontier.contains(&up) { " shown" } else { "" },
                    if self.wanted.contains(&up) { " wanted" } else { "" },
                ));
            }
            log::info!(
                "lod cover probe: freed off screen {:?} {:.0} ms ago, now on screen with its area not all drawn; itself{}; above: {}",
                k,
                (now - t).as_secs_f64() * 1000.0,
                if self.ready.contains_key(&k) { " ready" } else { " not ready" },
                chain.join(" > ")
            );
        }
    }

    /// chiacraft (rs1 cover, 12-11, `core:hole_log`): a shown tile dropped with nothing in its place (`CUT_WHY` 3):
    /// whether room-making freed it or a tile above or below it in the last 5 s, how long ago, and what above it
    /// is ready, shown or wanted now. tlRCon x10 f790: a sky box near the camera at a "1 dropped" cut, 0.6 s after
    /// a room pass that freed 635 shown tiles, with no cover-probe line. Up to 8 lines a second.
    fn dropped_probe(&mut self, key: TileKey, now: Instant) {
        self.room_freed_at.retain(|_, t| now - *t < Duration::from_secs(5));
        if self.dropped_lines.1.is_none_or(|t| now - t >= Duration::from_secs(1)) {
            self.dropped_lines = (0, Some(now));
        }
        if self.dropped_lines.0 >= 8 {
            return;
        }
        self.dropped_lines.0 += 1;
        let ms = |t: &Instant| (now - *t).as_millis();
        let itself = self.room_freed_at.get(&key).map_or_else(|| "not freed".to_string(), |t| format!("freed {} ms ago", ms(t)));
        let below = self.room_freed_at.iter().filter(|(k, _)| k.level < key.level && k.ancestor_at(key.level) == key).count();
        let mut chain = Vec::new();
        let mut up = key;
        while up.level < self.max_level {
            up = up.parent();
            chain.push(format!(
                "L{} {},{}{}{}{}{}",
                up.level,
                up.x,
                up.z,
                if self.ready.contains_key(&up) { " ready" } else { "" },
                if self.frontier.contains(&up) { " shown" } else { "" },
                if self.wanted.contains(&up) { " wanted" } else { "" },
                self.room_freed_at.get(&up).map_or(String::new(), |t| format!(" freed {} ms ago", ms(t))),
            ));
        }
        let far = self.wanted_at.map_or(0.0, |v| key.distance(glam::DVec2::new(v.pos.x, v.pos.z)).0);
        log::info!(
            "lod dropped probe: L{} {},{} {:.0} b away, {itself}, ready {}, wanted {}, {below} under it freed; above: {}",
            key.level,
            key.x,
            key.z,
            far,
            self.ready.contains_key(&key),
            self.wanted.contains(&key),
            chain.join(" < ")
        );
    }

    /// chiacraft (rs1 cover): `k`'s nearest ready ancestor, the tile that takes its place if it goes.
    fn ready_ancestor(&self, k: TileKey) -> Option<TileKey> {
        let mut up = k;
        while up.level < self.max_level {
            up = up.parent();
            if self.ready.contains_key(&up) {
                return Some(up);
            }
        }
        None
    }

    /// chiacraft (rs1 cover, the fold): `cover_held` bounded: a freed tile leaves it once ready again or no longer
    /// wanted, and an ancestor once none rely on it, `COVER_HOLD` has passed, or it is gone itself.
    fn prune_cover_held(&mut self) {
        if self.cover_held.is_empty() {
            return;
        }
        let wanted = &self.wanted_set;
        let ready = &self.ready;
        self.cover_held.retain(|up, (at, tiles)| {
            tiles.retain(|t| !ready.contains_key(t) && wanted.contains(t));
            !tiles.is_empty() && at.elapsed() < COVER_HOLD && ready.contains_key(up)
        });
    }

    /// chiacraft (cap1, 12-11, `core:drop_damp`): the let-go set the pick's charge reads (`SelectCtx::drop_gone`):
    /// with the key, only the splits both of the last two picks let go, so a split at the cap's edge can't trade
    /// places with another from one pick to the next through the cheaper charge; a copy, for either thread.
    /// Off: none (the last pick's `drop_gone` as it is).
    fn damped_drop_gone(&self) -> Option<FxHashSet<TileKey>> {
        opt_in("core:drop_damp").then(|| self.drop_gone.intersection(&self.drop_gone_prev).copied().collect())
    }

    fn drop_split(&mut self, needed: &FxHashSet<TileKey>, plain: bool) {
        self.drop_gone_prev = std::mem::take(&mut self.drop_gone);
        self.drop_covering.clear();
        self.drop_kept.clear();
        let now = Instant::now();
        self.refused_at.retain(|_, t| now - *t < REFUSED_HOLD);
        if !self.room_freed_at.is_empty() {
            self.room_freed_at.retain(|_, t| now - *t < Duration::from_secs(5));
        }
        if !drop_covered() || !plain {
            self.covered_since.clear();
            return;
        }
        let mut fading: FxHashSet<TileKey> = FxHashSet::default();
        for (&parent, fade) in &self.transitions {
            fading.insert(parent);
            fading.extend(&fade.fine);
        }
        let is_split = |k: &TileKey| k.level > 0 && k.children().iter().any(|c| needed.contains(c));
        // chiacraft (pick cost, P6, `core:lod_pick_lean`): finest first by level buckets, not a sort of the whole
        // tree (only the level order matters: a child's cover is known before its parent's).
        let split: Vec<TileKey> = if pick_lean() {
            let mut by_level: Vec<Vec<TileKey>> = vec![Vec::new(); MAX_LEVEL as usize + 1];
            for &k in needed.iter().filter(|k| is_split(k)) {
                by_level[(k.level as usize).min(MAX_LEVEL as usize)].push(k);
            }
            by_level.into_iter().flatten().collect()
        } else {
            let mut split: Vec<TileKey> = needed.iter().copied().filter(is_split).collect();
            split.sort_unstable_by_key(|k| (k.level, k.x, k.z));
            split
        };
        // Finest first, so a child's own cover is known when its parent is checked.
        let mut covered: FxHashSet<TileKey> = FxHashSet::default();
        for &k in &split {
            // All four children in the tree: a merge shows the children until the parent is made again
            // only when all four are drawable (`cover`), so a part split (at the reach's edge) keeps its parent.
            let whole = !fading.contains(&k)
                && !self.frontier.contains(&k)
                && k.children()
                    .iter()
                    .all(|c| covered.contains(c) || self.frontier.contains(c) && !fading.contains(c) && self.ready.contains_key(c));
            if whole {
                covered.insert(k);
            }
        }
        self.covered_since.retain(|k, _| covered.contains(k));
        for &k in &covered {
            self.covered_since.entry(k).or_insert(now);
        }
        let keep_from = self.max_level.saturating_sub(DROP_KEEP - 1);
        let refused_hold = opt_in("core:refused_keeps_parent");
        for &k in &split {
            if k.level >= keep_from {
                self.drop_kept.insert(k);
            } else if !self.standin.contains(&k)
                && self
                    .covered_since
                    .get(&k)
                    .is_some_and(|t| now - *t >= DROP_HOLD)
                && !(refused_hold && self.refused_under(k, now))
            {
                self.drop_gone.insert(k);
            } else {
                self.drop_covering.insert(k);
            }
        }
        if self.drop_ever.len() > 1 << 16 {
            self.drop_ever.clear();
        }
        self.drop_ever.extend(self.drop_gone.iter().copied());
    }

    /// chiacraft (ancestor drop): merge waits (a leaf of the tree not ready while one of its children is
    /// still shown: the camera moved away and the parent must be made again), how long the children were
    /// held till it showed, tiles asked for again after they were let go, and the far memory share the
    /// waiting children hold outside the pick (`lod held`).
    fn merge_track(&mut self, needed: &FxHashSet<TileKey>) {
        let now = Instant::now();
        let mut outside = 0usize;
        for &k in &self.wanted {
            if self.ready.contains_key(&k) {
                continue;
            }
            if self.drop_ever.remove(&k) {
                self.drop_counts[1] += 1;
                // Within the cubes' ring and 128 b: a cell-made child the cubes took and gave back (Horizon gap).
                if self
                    .wanted_at
                    .is_some_and(|v| k.distance(glam::DVec2::new(v.pos.x, v.pos.z)).0 < f64::from((self.half + 1) * 16) + 128.0)
                {
                    self.drop_counts[5] += 1;
                }
            }
            let leaf = k.level == 0 || !k.children().iter().any(|c| needed.contains(c));
            if leaf && k.level > 0 {
                let shown: Vec<TileKey> = k.children().into_iter().filter(|c| self.frontier.contains(c)).collect();
                if !shown.is_empty() {
                    if let std::collections::hash_map::Entry::Vacant(wait) = self.merge_wait.entry(k) {
                        wait.insert(now);
                        self.drop_counts[0] += 1;
                    }
                    outside += shown.iter().filter_map(|c| self.ready.get(c)).map(|t| t.quads).sum::<usize>();
                }
            }
        }
        let wanted = &self.wanted_set;
        let mut done = Vec::new();
        self.merge_wait.retain(|k, t| {
            if self.frontier.contains(k) {
                done.push((now - *t).as_millis().min(u32::MAX as u128) as u32);
                false
            } else {
                wanted.contains(k)
            }
        });
        self.merge_held_ms.extend(done);
        if !self.merge_wait.is_empty() {
            let budget = super::world_render::lod_budget_quads().max(1) as f64;
            self.merge_outside.push((outside as f64 / budget) as f32);
        }
    }

    /// chiacraft (ancestor drop): once every 10 s with the key on, what the pick holds (leaves, split tiles
    /// kept for their level, split tiles still covering), merge waits and how long children were held
    /// (median, 99th percentile, worst), tiles asked again after a drop, the share merge-waiting children
    /// held outside the pick (median, worst), ancestor gap refusals and large one-pick cuts of the shown set.
    /// With the key off, only the gap guard's refusals (`lod gap guard`, when any).
    fn held_log(&mut self) {
        // chiacraft (two-class cap, 12-11, Manager): each second, shown splits the cap merged (only when the
        // shown splits alone are over it: a lowered share) and new splits it held.
        if drop_covered() && self.cap_logged.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
            self.cap_logged = Some(Instant::now());
            let shown = SHOWN_HELD_SECOND.swap(0, std::sync::atomic::Ordering::Relaxed);
            let new = NEW_HELD_SECOND.swap(0, std::sync::atomic::Ordering::Relaxed);
            log::info!(
                "lod cap: this second {shown} shown splits merged by the cap, {new} new splits held (summed over picks), pick share {:.2}",
                self.select_share
            );
        }
        if self.held_logged.is_some_and(|t| t.elapsed() < Duration::from_secs(10)) {
            return;
        }
        // chiacraft (TP1, 12-11): every 10 s with any, at every setting: shown tiles made again held for their groves
        // (none take a GPU slot while held: the old slot is the shown tile; their ground waits on the CPU), and groups
        // `cover` kept as drawn within 2 s.
        let c = std::mem::take(&mut self.remake_counts);
        let recent = RECENT_HOLDS.swap(0, std::sync::atomic::Ordering::Relaxed);
        let merged = MERGE_HOLDS.swap(0, std::sync::atomic::Ordering::Relaxed);
        let merged_most = MERGE_HOLD_TILES.swap(0, std::sync::atomic::Ordering::Relaxed);
        let coarse = MERGE_HOLD_COARSE.swap(0, std::sync::atomic::Ordering::Relaxed);
        let capped = MERGE_HOLD_CAPPED.swap(0, std::sync::atomic::Ordering::Relaxed);
        let q = |v: &mut Vec<f64>, p: f64| {
            v.sort_by(f64::total_cmp);
            v.get(((v.len().max(1) - 1) as f64 * p).round() as usize).copied().unwrap_or(0.0)
        };
        let mut mb: Vec<f64> = self.merge_mb.drain(..).map(f64::from).collect();
        let mut spans: Vec<f64> = self.merge_spans.drain(..).map(|s| s as f64).collect();
        let picks = mb.len();
        let merge_line = format!(
            "; kept tiles {:.1} MB at most (p95 {:.1}, over the pick at most this: the tile merged to is counted but not made) in {picks} picks, stretches {} (longest {:.0} ms, p95 {:.0}; going on {} ms); kept tiles coarser than the rule {coarse}, holds refused past the time cap {capped} (cap now {} ms)",
            q(&mut mb, 1.0),
            q(&mut mb, 0.95),
            spans.len(),
            q(&mut spans, 1.0),
            q(&mut spans, 0.95),
            self.merge_since.map_or(0, |t| t.elapsed().as_millis()),
            self.hold_cap.as_millis()
        );
        // chiacraft (grove seq): grounds made again that took their early groves (`groves_next`); kept ones whose
        // ground is no longer on its way are let go of.
        let early = std::mem::take(&mut self.groves_next_used);
        let pending = &self.pending;
        self.groves_next.retain(|(k, _), _| pending.contains(k));
        if c.iter().any(|&n| n > 0) || !self.remake_hold.is_empty() || recent > 0 || merged > 0 || coarse > 0 || capped > 0 || early > 0 {
            let ground: usize = self.remake_hold.values().map(|h| h.custom.len() * 4).sum();
            let oldest = self.remake_hold.values().map(|h| h.since.elapsed().as_millis()).max().unwrap_or(0);
            log::info!(
                "lod remake swap: in 10 s {} held, {} swapped (longest wait {} ms), {} timed out (uploaded as before), {} dropped; held now {} (oldest {oldest} ms, {} KB of ground on the CPU, 0 extra GPU slots); groups kept as drawn within 2 s {recent} (summed over picks); merge hold: {merged} tiles kept as last drawn under a coarser tile not made yet (summed over picks, most at once {merged_most}){merge_line}; grounds made again uploaded with their groves already in {early}",
                c[0],
                c[1],
                std::mem::take(&mut self.remake_max_ms),
                c[2],
                c[3],
                self.remake_hold.len(),
                ground / 1024
            );
        }
        // chiacraft (gap guard, 12-11): with the drop off, the `lod held` line is not logged; the guard's
        // refusals still are, so a run shows the guard held.
        if !drop_covered() {
            self.held_logged = Some(Instant::now());
            let refused = std::mem::take(&mut self.drop_counts[2]);
            if refused > 0 {
                log::info!("lod gap guard: {refused} frees refused in 10 s (a coarser tile would have shown on screen)");
            }
            // chiacraft (cut split, 12-11): the one-pick cuts by kind, with the drop off too (with `core:lod_flap_log`).
            let k = std::mem::take(&mut self.cut_kinds);
            let r = std::mem::replace(&mut self.rule_range, (f64::MAX, 0.0));
            if k.iter().any(|&n| n > 0) {
                log::info!(
                    "lod cuts: in 10 s fallback cuts {} ({} near-band tiles), rule merges {} ({} tiles{})",
                    k[0],
                    k[1],
                    k[2],
                    k[3],
                    if k[2] > 0 { format!(", {:.0}-{:.0} b", r.0, r.1) } else { String::new() }
                );
            }
            return;
        }
        self.held_logged = Some(Instant::now());
        let budget = super::world_render::lod_budget_quads().max(1) as f64;
        let mut q = [0usize; 4];
        for k in &self.wanted {
            let Some(t) = self.ready.get(k) else { continue };
            let i = if self.drop_kept.contains(k) {
                1
            } else if self.drop_covering.contains(k) {
                2
            } else {
                0
            };
            q[i] += t.quads;
        }
        q[3] = self
            .drop_gone
            .iter()
            .filter_map(|k| self.ready.get(k))
            .map(|t| t.quads)
            .sum();
        let pct = |n: usize| n as f64 / budget * 100.0;
        let mut ms = std::mem::take(&mut self.merge_held_ms);
        ms.sort_unstable();
        let at = |v: &[u32], f: f64| if v.is_empty() { 0 } else { v[((v.len() - 1) as f64 * f).round() as usize] };
        let mut out = std::mem::take(&mut self.merge_outside);
        out.sort_unstable_by(f32::total_cmp);
        let out_at = |f: f64| if out.is_empty() { 0.0 } else { out[((out.len() - 1) as f64 * f).round() as usize] as f64 * 100.0 };
        let c = std::mem::take(&mut self.drop_counts);
        let k = std::mem::take(&mut self.cut_kinds);
        let r = std::mem::replace(&mut self.rule_range, (f64::MAX, 0.0));
        log::info!(
            "lod held: picked {:.0}% leaves, {:.0}% kept levels, {:.0}% cover ({} split tiles covering, {} kept, {} let go, {:.0}% of those still resident); merge waits {} ({} still waiting), children held {} ms median, {} ms p99, {} ms worst over {}; asked again after a drop {} ({} by the cubes' ring); merge-waiting children outside the pick {:.1}% median, {:.1}% worst; ancestor gap refusals {}; shown splits merged by the cap {}; one-pick cuts of the shown set {} ({} near-band tiles): fallback cuts {} ({} near-band tiles), rule merges {} ({} tiles{})",
            pct(q[0]),
            pct(q[1]),
            pct(q[2]),
            self.drop_covering.len(),
            self.drop_kept.len(),
            self.drop_gone.len(),
            pct(q[3]),
            c[0],
            self.merge_wait.len(),
            at(&ms, 0.5),
            at(&ms, 0.99),
            ms.last().copied().unwrap_or(0),
            ms.len(),
            c[1],
            c[5],
            out_at(0.5),
            out_at(1.0),
            c[2],
            SHOWN_HELD.swap(0, std::sync::atomic::Ordering::Relaxed),
            c[3],
            c[4],
            k[0],
            k[1],
            k[2],
            k[3],
            if k[2] > 0 { format!(", {:.0}-{:.0} b", r.0, r.1) } else { String::new() }
        );
    }

    fn retry_remake(&mut self, key: TileKey) {
        if !self.pending.contains(&key) {
            self.stale.insert(key);
            self.column_stale.remove(&key);
            self.remake_retry.insert(key, Instant::now() + Duration::from_secs(1));
            self.dirty = true;
        }
    }

    /// chiacraft (TP1 remake swap, 12-11): a held remake's ground and groves into a new slot in one `add`; the old
    /// slot is retired in the same frame (`far_lod::add`), so the tile never leaves the picture. A failed upload
    /// keeps the old slot and schedules a fresh job if the tile is still wanted.
    #[allow(clippy::too_many_arguments)]
    fn remake_swap_now(
        &mut self,
        gpu: &mut dyn weft_render::Backend,
        render: &mut super::world_render::WorldRenderer,
        key: TileKey,
        custom: Vec<i32>,
        tile: ReadyTile,
        groves: Vec<[u32; 4]>,
        since: Instant,
    ) {
        if render.upload_far_lod_with_trees(gpu, key, custom, groves) {
            self.grove_due.remove(&key);
            self.remake_counts[1] += 1;
            self.remake_max_ms = self.remake_max_ms.max(since.elapsed().as_millis());
            self.grove_wait.remove(&key);
            self.groves_missing.remove(&key);
            self.ready.insert(key, tile);
        } else {
            self.remake_counts[3] += 1;
            if let Some(r) = self.recorder.as_mut() {
                r.rejected(key);
            }
            self.retry_remake(key);
            log::info!("lod remake swap: {key:?} keeping the old slot and retrying if wanted");
        }
    }

    /// chiacraft (far-tree-cover, 12-07): whether a ready tile may be drawn. One still waiting for its
    /// groves (`grove_wait`) isn't while a whole tile above it, or its four children, stand in (the
    /// Manager: no tree pops at a level change); with none, its ground shows first.
    fn showable(&self, key: TileKey) -> bool {
        let whole = |k: &TileKey| self.ready.contains_key(k) && !self.grove_wait.contains_key(k);
        if !self.ready.contains_key(&key) {
            return false;
        }
        if !self.grove_wait.contains_key(&key) {
            return true;
        }
        if key.level > 0 && key.children().iter().all(whole) {
            return false;
        }
        let mut up = key;
        while up.level < self.max_level {
            up = up.parent();
            if whole(&up) {
                return false;
            }
        }
        true
    }

    /// chiacraft (far-tree-cover, 12-07): how long far tiles were drawn without their groves, every 8
    /// such tiles (`all`: whatever there is): of the tiles uploaded before their groves, how many
    /// were drawn bare, and for how long (median, 90th percentile, worst). The goal is none.
    fn groves_bare_log(&mut self, all: bool) {
        if self.bare_ms.is_empty() || !all && !self.bare_ms.len().is_multiple_of(8) {
            return;
        }
        let mut ms = self.bare_ms.clone();
        ms.sort_unstable();
        let at = |q: f64| ms[((ms.len() - 1) as f64 * q).round() as usize];
        log::info!(
            "far trees: {} tiles drawn without their groves ({} after the cap, the rest first sight) of {} uploaded before them: median {} ms, p90 {} ms, worst {} ms",
            ms.len(),
            self.bare_after_cap,
            self.uploaded_without,
            at(0.5),
            at(0.9),
            at(1.0)
        );
    }

    fn cover(&self, key: TileKey, needed: &FxHashSet<TileKey>, shown: &mut Vec<TileKey>) -> bool {
        let start = shown.len();
        // chiacraft (merge hold fix): where each needed child's cover went in `shown`, and if it covered.
        let mut parts: [Option<(usize, usize, bool)>; 4] = [None; 4];
        if key.level > 0 {
            let children = key.children();
            let mut required = false;
            let mut complete = true;
            // chiacraft (reachflap, 12-09): the needed children that could not be covered.
            let mut missing = 0;
            let mut missing_new = 0;
            // chiacraft (rf1 hole fix): missing children waiting for their imported region (`held_under`).
            let mut missing_held = 0;
            // chiacraft (masked parent): the area masked parents under each child draw (`mask_area`).
            let mut masked_area = [0u64; 4];
            for (i, child) in children.into_iter().enumerate().filter(|(_, k)| needed.contains(k)) {
                required = true;
                let from = shown.len();
                let area_before = self.mask_area.load(std::sync::atomic::Ordering::Relaxed);
                let covered = self.cover(child, needed, shown);
                masked_area[i] = self.mask_area.load(std::sync::atomic::Ordering::Relaxed) - area_before;
                parts[i] = Some((from, shown.len(), covered));
                complete &= covered;
                if !covered {
                    missing += 1;
                    if self.held_under(child) {
                        missing_held += 1;
                    }
                    if !self.frontier.contains(&child) && (child.level == 0 || !child.children().iter().any(|k| self.frontier.contains(k))) {
                        missing_new += 1;
                    }
                }
            }
            if required && complete {
                return true;
            }
            // chiacraft (reachflap, 12-09, `core:lod_keep_partial`): a group already drawn by its children
            // last frame (one of them shown then, the parent not) keeps them while a child new to the picture is made, instead of
            // falling back to the parent for those frames. At the reach's edge a child comes into range
            // every few picks; the parent drawn meanwhile showed land past the reach its children never
            // draw: distant towns over the horizon for 2-14 frames, ~9 groups a second on the 20x out
            // leg (FF1a/FF1b, `lod flap` L3 back after 16-40 ms at 3500-4350 blocks). Kept, the picture
            // is the last frame's until the child is made.
            // chiacraft (TP1, 12-11, `core:lod_keep_recent`): or drawn within `KEEP_RECENT` (`left_at`): after one
            // frame's fallback to a coarser tile the group came back only once its missing child was made (tfallTP1d1
            // 197.2 s: 63 tiles out 10 s+, a fine tile 2.5 km out low in the queue during a refill).
            // chiacraft (rf1 hole fix, 12-11): never for a child held for its imported region: it isn't being
            // made, so its place showed the sky till the region came (tfallRFLK3b, 4.3 s); the parent, or a
            // coarser tile, draws it instead (the import hold's own rule: land drawn over a held tile).
            // chiacraft (masked parent, 12-11, `core:lod_masked_parent`): a parent not drawn last frame (nor masked
            // then: `masked` is beside the frontier) whose children cover part of it, with tiles under it that were,
            // keeps them and draws only the quadrants none of its children draws (`MaskedParent`). The fallback below
            // took them all: tfEOc1c, a new L7 over 410 drawn L0s. A child held for its region draws nothing, so the
            // parent draws its quadrant (the import hold's rule). Not for a GPU-made tile (its own vertex path).
            if required
                && missing > 0
                && (self.masked_force || self.cover_flags.masked_parent)
                && key.level <= crate::gpu_layout::lod_draw::MASK_LEVEL_MASK
                && !self.frontier.contains(&key)
                && self.showable(key)
                && self.ready.get(&key).is_some_and(|t| !t.far)
                && shown[start..].iter().any(|k| self.frontier.contains(k))
            {
                // A quadrant is its children's only where they draw all of it: the tiles shown under the child and
                // the quadrants masked parents under it draw add up to its area (`cover` returning true doesn't say
                // so: a group kept as drawn, `keep_partial`, returns true with holes). A child drawn in part leaves
                // its quadrant to the parent, its tiles kept over it (LOD review A1, 12-11: cut there, its holes showed).
                let whole = |from: usize, to: usize, masked: u64, child: TileKey| {
                    shown[from..to].iter().map(|k| tile_area(*k)).sum::<u64>() + masked == tile_area(child)
                };
                let children = key.children();
                let mut kids = 0u8;
                for (i, p) in parts.iter().enumerate() {
                    let Some((from, to, _)) = *p else { continue };
                    if whole(from, to, masked_area[i], children[i]) {
                        kids |= 1 << i;
                    } else if to > from {
                        MASKED_PARTIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                MASKED_MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.mask_pass.lock().unwrap().insert(key, kids);
                let drawn = u64::from(4 - kids.count_ones()) * (tile_area(key) / 4);
                self.mask_area.fetch_add(drawn, std::sync::atomic::Ordering::Relaxed);
                return true;
            }
            if required && missing > 0 && missing_held > 0 && self.cover_flags.keep_partial {
                HELD_FALLBACKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            if required
                && missing > 0
                && missing_held == 0
                && missing == missing_new
                && !self.frontier.contains(&key)
                && self.cover_flags.keep_partial
            {
                if shown[start..].iter().any(|k| self.frontier.contains(k)) {
                    return true;
                }
                if self.cover_flags.keep_recent
                    && shown[start..]
                        .iter()
                        .any(|k| self.left_at.get(k).is_some_and(|t| self.cover_now.saturating_duration_since(*t) < KEEP_RECENT))
                {
                    RECENT_HOLDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    return true;
                }
            }
            if !required {
                if self.showable(key) {
                    shown.push(key);
                    return true;
                }
                if children.iter().all(|&k| self.showable(k)) {
                    shown.extend(children);
                    return true;
                }
            }
        }
        if self.showable(key) {
            // A complete cached leaf cover needs no intermediate meshes. Only replace partial
            // coverage with a parent when a branch really is missing.
            shown.truncate(start);
            shown.push(key);
            return true;
        }
        // chiacraft (merge hold, 12-11, `core:lod_merge_hold`): neither this tile nor its children cover it, but
        // finer tiles under it were shown last frame (the pick merged them to it, by the cap or the rule, and it
        // isn't made yet; or a child of a split went missing): last frame's tiles under it stay while every one is
        // still whole, till it or its children are. Without, the gap went up to the first made ancestor and it took
        // every shown tile under it (tlHYac 646.035 s: the cap merged an L5 split 279 b off, the L5 not made, and its
        // L6 parent took 442 shown tiles, 103 within 512 b; 715.022: an L6 90 b off took 574). The tile is a leaf
        // of the pick, so it is asked as before.
        if self.cover_flags.merge_hold && key.level > 0 && self.frontier_above.contains(&key) {
            if let Some(kept_from) = self.hold_fill(key, &parts, shown, start) {
                let n = (shown.len() - kept_from) as u64;
                let quads: usize = shown[kept_from..].iter().filter_map(|k| self.ready.get(k)).map(|t| t.quads).sum();
                MERGE_HOLD_QUADS.fetch_add(quads as u64, std::sync::atomic::Ordering::Relaxed);
                MERGE_HOLDS.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
                MERGE_HOLD_TILES.fetch_max(n, std::sync::atomic::Ordering::Relaxed);
                MERGE_HOLD_PICK_TILES.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
                MERGE_HOLD_KEY_LEVEL.fetch_max(key.level as u64, std::sync::atomic::Ordering::Relaxed);
                let kept = shown[kept_from..].iter().map(|k| k.level).max().unwrap_or(0);
                MERGE_HOLD_KEPT_LEVEL.fetch_max(kept as u64, std::sync::atomic::Ordering::Relaxed);
                if let Some(v) = self.wanted_at {
                    let near = key.distance(DVec2::new(v.pos.x, v.pos.z)).0.max(0.0) as u64;
                    MERGE_HOLD_NEAREST.fetch_min(near, std::sync::atomic::Ordering::Relaxed);
                }
                return true;
            }
            shown.truncate(start);
        }
        false
    }

    /// chiacraft (pick thread): starts or stops the thread with its key; a new one gets the whole mirror.
    fn pick_thread_sync(&mut self) {
        let on = pick_thread_on();
        if self.pick_thread.as_ref().is_some_and(|t| t.stopped()) {
            log::warn!("lod pick thread stopped; refreshing selection");
            self.pick_thread = None;
            self.ready.track = false;
            self.pick_pending = None;
            self.dirty = true;
        }
        if on == self.pick_thread.is_some() {
            return;
        }
        self.made_changed.clear();
        self.miss_changed.clear();
        self.ready.changed.clear();
        self.ready.cleared = false;
        self.pick_epoch += 1;
        self.pick_pending = None;
        self.dirty = true;
        if !on {
            self.pick_thread = None;
            self.ready.track = false;
            return;
        }
        self.pick_thread = pick_thread::PickThread::start();
        if let Some(t) = &self.pick_thread {
            self.ready.track = true;
            t.send(self.pick_delta_full(), None);
            self.made_full = false;
            self.miss_cleared = false;
            self.heights_dirty = false;
            log::info!("lod pick thread: started, mirror of {} tiles made", self.ready.len());
        }
    }

    fn pick_delta_full(&self) -> pick_thread::Delta {
        pick_thread::Delta {
            full: true,
            ready: self.ready.iter().map(|(&k, t)| (k, Some((t.quads, t.y)))).collect(),
            made_full: Some(self.made_quads.clone()),
            made: Vec::new(),
            heights: Some(self.cached_heights.clone()),
            miss_cleared: true,
            miss: self.cache_misses.iter().map(|&k| (k, true)).collect(),
        }
    }

    /// chiacraft (pick thread): the changes since the last ask, for the thread's mirror.
    fn pick_delta(&mut self) -> pick_thread::Delta {
        if std::mem::take(&mut self.ready.cleared) || self.ready.changed.len() > 1 << 18 {
            self.ready.changed.clear();
            self.made_changed.clear();
            self.miss_changed.clear();
            (self.made_full, self.miss_cleared, self.heights_dirty) = (false, false, false);
            return self.pick_delta_full();
        }
        let ready = std::mem::take(&mut self.ready.changed);
        let ready = ready.into_iter().map(|k| (k, self.ready.get(&k).map(|t| (t.quads, t.y)))).collect();
        let made_full = std::mem::take(&mut self.made_full).then(|| self.made_quads.clone());
        let made = if made_full.is_some() {
            self.made_changed.clear();
            Vec::new()
        } else {
            self.made_changed.drain(..).map(|k| (k, self.made_quads.get(&k).copied())).collect()
        };
        let heights = std::mem::take(&mut self.heights_dirty).then(|| self.cached_heights.clone());
        pick_thread::Delta {
            full: false,
            ready,
            made_full,
            made,
            heights,
            miss_cleared: std::mem::take(&mut self.miss_cleared),
            miss: std::mem::take(&mut self.miss_changed),
        }
    }

    /// chiacraft (pick thread): asks the thread for the tree of `view` (the frame thread's own `max_level` and
    /// rule, the cap now, the band's splits, the frontier's ancestors, the splits let go).
    fn ask_pick(&mut self, view: LodView, heights: (f64, f64)) {
        let max_level = root_level(view.reach);
        let rule = dist_rule(view.reach as f64, lod_detail());
        let _part = crate::diag::part("lod pick: snapshot");
        let lean = pick_lean();
        let ask = pick_thread::Ask {
            frame: self.pick_frame,
            epoch: self.pick_epoch,
            view,
            heights,
            rule,
            max_level,
            memory_min_level: self.memory_min_level,
            still: self.still_pick,
            frontier: self.frontier.clone(),
            band: if self.band_rule == Some(rule) { self.band.clone() } else { FxHashSet::default() },
            drop_gone: self.damped_drop_gone().unwrap_or_else(|| self.drop_gone.clone()),
            drop: drop_covered(),
            cap: self.pick_cap(),
            quads: self.quads_rule(),
            stale: if lean { self.stale.clone() } else { FxHashSet::default() },
            lean,
        };
        let delta = self.pick_delta();
        if let Some(t) = &self.pick_thread {
            self.pick_pending = Some(self.pick_frame);
            t.send(delta, Some(ask));
            self.thread_probe[0] += 1;
        }
    }

    /// chiacraft (pick thread): a result still fits the view now: same epoch, level count, rule, reach, ring and
    /// lens, the camera within a quarter of the block ring (16 b at least) of where it was asked, and a tree.
    fn pick_fits(&self, done: &pick_thread::Done, view: LodView) -> bool {
        let max_level = root_level(view.reach);
        let room = (view.ring as f64 / 4.0).max(16.0);
        done.epoch == self.pick_epoch
            && !done.needed.is_empty()
            && done.max_level == max_level
            && done.rule == dist_rule(view.reach as f64, lod_detail())
            && done.view.reach == view.reach
            && done.view.hide == view.hide
            && done.view.ring == view.ring
            && (done.view.tiles_per_screen - view.tiles_per_screen).abs() <= view.tiles_per_screen * 0.02
            && done.view.pos.distance_squared(view.pos) <= room * room
    }

    /// chiacraft (pick cost, P0, 12-11): every 10 s, picks by cause and each frame's lod pick time (p50, p95, max,
    /// frames without a pick counted as 0), at every setting.
    fn pick_why_log(&mut self, frame_ms: f32) {
        if self.pick_ms.len() < 1 << 16 {
            self.pick_ms.push(frame_ms);
        }
        let Some(at) = self.pick_why_logged else {
            self.pick_why_logged = Some(Instant::now());
            return;
        };
        if at.elapsed() < Duration::from_secs(10) {
            return;
        }
        self.pick_why_logged = Some(Instant::now());
        let mut ms = std::mem::take(&mut self.pick_ms);
        ms.sort_by(f32::total_cmp);
        let q = |p: f64| ms.get(((ms.len().max(1) - 1) as f64 * p).round() as usize).copied().unwrap_or(0.0);
        let w = std::mem::take(&mut self.pick_why);
        let mut near = std::mem::take(&mut self.near_shown_ms);
        near.sort_by(f32::total_cmp);
        let nq = |p: f64| near.get(((near.len().max(1) - 1) as f64 * p).round() as usize).copied().unwrap_or(0.0);
        let near_line = format!(
            "; tiles within 512 b asked to shown: {} p50 {:.0} p95 {:.0} max {:.0} ms",
            near.len(),
            nq(0.5),
            nq(0.95),
            nq(1.0)
        );
        log::info!(
            "lod pick why: in 10 s {} frames, {} with a pick; picks: moved {}, other {}, tiles made (whole pick) {}, tiles made (covered again only) {}, released {}; lod pick a frame p50 {:.2} p95 {:.2} p99 {:.2} max {:.2} ms (lean {}){near_line}",
            ms.len(),
            ms.iter().filter(|&&m| m > 0.0).count(),
            w[0],
            w[1],
            w[2],
            w[3],
            w[4],
            q(0.5),
            q(0.95),
            q(0.99),
            q(1.0),
            u8::from(pick_lean())
        );
        // chiacraft (pick thread): what the thread did, and how old its trees were when used (frames since asked).
        let probe = std::mem::take(&mut self.thread_probe);
        if self.pick_thread.is_some() || probe.iter().any(|&n| n > 0) {
            let (replaced, unused) = self.pick_thread.as_ref().map_or((0, 0), |t| t.replaced());
            let mut ages = std::mem::take(&mut self.thread_ages);
            ages.sort_unstable();
            let aq = |p: f64| ages.get(((ages.len().max(1) - 1) as f64 * p).round() as usize).copied().unwrap_or(0);
            let mut tms = std::mem::take(&mut self.thread_ms);
            tms.sort_by(f32::total_cmp);
            let tq = |p: f64| tms.get(((tms.len().max(1) - 1) as f64 * p).round() as usize).copied().unwrap_or(0.0);
            log::info!(
                "lod pick thread: in 10 s {} asked ({replaced} replaced before taken), {} trees used ({unused} replaced unused, {} too old for the view dropped), {} frames the last tree covered again waiting, {} picked here; age when used p50 {} p95 {} max {} frames; thread ms a pick p50 {:.2} p95 {:.2} max {:.2}",
                probe[0],
                probe[1],
                probe[2],
                probe[3],
                probe[4],
                aq(0.5),
                aq(0.95),
                aq(1.0),
                tq(0.5),
                tq(0.95),
                tq(1.0)
            );
        }
    }

    /// chiacraft (merge hold fix, 12-11, tlMHac's x10 cold slabs): the hold for `key` (a pick leaf not made, finer
    /// tiles under it shown last frame). What its made children covered this frame (`parts`, from `cover`) stays;
    /// last frame's tiles fill only its children that didn't cover (`last_drawn`; coarse ones counted).
    /// Held no longer than `hold_cap` from its first hold. On success the tiles kept start at the index returned;
    /// on `None` the caller falls back as before. Before: the made children's cover was thrown away and last frame's
    /// tiles drawn instead, a refill's coarse stand-ins kept as long as `key` wasn't made (f0-45: 6 s).
    fn hold_fill(
        &self,
        key: TileKey,
        parts: &[Option<(usize, usize, bool)>; 4],
        shown: &mut Vec<TileKey>,
        start: usize,
    ) -> Option<usize> {
        {
            let mut times = self.hold_times.lock().unwrap();
            let since = *times.0.entry(key).or_insert(self.cover_now);
            times.1.insert(key);
            if self.cover_now.saturating_duration_since(since) >= self.hold_cap {
                MERGE_HOLD_CAPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return None;
            }
        }
        let made: Vec<TileKey> = parts
            .iter()
            .flatten()
            .filter(|p| p.2)
            .flat_map(|&(from, to, _)| shown[from..to].to_vec())
            .collect();
        shown.truncate(start);
        shown.extend(made);
        let kept_from = shown.len();
        for (i, child) in key.children().into_iter().enumerate() {
            if parts[i].is_some_and(|p| p.2) {
                continue;
            }
            if !self.last_drawn(child, shown) {
                return None;
            }
        }
        Some(kept_from)
    }

    /// chiacraft (merge hold fix): `key` is coarser than the distance rule wants at its distance from the last pick's
    /// camera (`band_rule`; level 0 in the block ring), measured as `select_dist` does (centre, height range).
    fn coarse_for_rule(&self, key: TileKey) -> bool {
        let (Some(rule), Some(v)) = (self.band_rule, self.wanted_at) else {
            return false;
        };
        let p = DVec2::new(v.pos.x, v.pos.z);
        if (key.distance(p).0 as i32) < v.ring {
            return key.level > 0;
        }
        let (low, high) = self.ready.get(&key).map_or(self.heights_at, |t| (t.y.0 as f64, t.y.1 as f64));
        let size = key.size() as f64;
        let flat = (key.origin().as_dvec2() + size * 0.5).distance(p);
        let dy = (low - v.pos.y).max(v.pos.y - high).max(0.0);
        key.level > dist_level((flat * flat + dy * dy).sqrt(), rule)
    }

    /// chiacraft (merge hold, 12-11): pushes last frame's shown tiles under `key` (`frontier`); false if one of
    /// them is no longer whole (`showable`). Where nothing under `key` was shown, nothing is pushed: no hole that
    /// wasn't there last frame.
    fn last_drawn(&self, key: TileKey, shown: &mut Vec<TileKey>) -> bool {
        if self.frontier.contains(&key) {
            // chiacraft (merge hold fix, tlMHac): a last-drawn tile coarser than the rule wants where it stands (a cold
            // fill's stand-in) is counted, not refused: it lies inside a child of the held tile, so falling back would
            // draw an ancestor coarser still. The time cap bounds it.
            if self.coarse_for_rule(key) {
                MERGE_HOLD_COARSE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            if self.showable(key) {
                shown.push(key);
                return true;
            }
            return false;
        }
        if key.level == 0 || !self.frontier_above.contains(&key) {
            return true;
        }
        key.children().into_iter().all(|child| self.last_drawn(child, shown))
    }


    /// chiacraft (lod-error-order, 12-11, Manager: Cesium's and Distant Horizons' order, one for a stop and a
    /// flight): the wanted tiles to ask, as (rank in `wanted`, key, hole): holes on screen first (nothing drawn
    /// over them: no ancestor drawn, its children not all drawn, drawn meaning in `frontier`, the shown set,
    /// not merely made: a group `keep_partial` or `keep_recent` holds has its parent made but not drawn, the
    /// architect 12-11; tested per tile, not through `cover`), then the rest on screen by the error of what is
    /// drawn there now (the nearest drawn ancestor, or the tile itself while stale and still shown): on screen
    /// or not, and its size over its distance, biggest first, then those under boxes off screen the same way. An L7 box over ground 250 b away is the worst error on
    /// screen; refining a 4 km tile far out the least. Only the first `take` are put in order (a partial
    /// select: the laptop's 3x stutter tracks the pick's ms a frame, Manager 12-11).
    fn rank_requests(&self, view: LodView, heights: (f64, f64), take: usize, scratch: &mut RankScratch) -> Vec<AskOrder> {
        let RankScratch { drawn, boxes, ranked, chain } = scratch;
        drawn.clear();
        boxes.clear();
        ranked.clear();
        let p = glam::DVec2::new(view.pos.x, view.pos.z);
        let planes = super::world_render::projection_planes(view.projection);
        // Use the same lead segment as near meshing. Only the order changes:
        // keep the all-around tree and its memory limits intact on turns.
        let stretch = ahead::points();
        let moving = stretch.0.distance_squared(stretch.1) > (CELLS as f64).powi(2);
        let judge = |k: TileKey| {
            let (o, size) = (k.origin(), k.size() as f64);
            // Through a narrow lens the dimension-wide height range makes
            // every intervening valley look visible. Rank the drawn parent's
            // measured bounds (including crowns) with a cell of tolerance.
            // Keep the conservative envelope for missing coverage.
            let (lo, hi) = if self.zooming && self.frontier.contains(&k) {
                self.ready.get(&k).filter(|t| t.y.0 <= t.y.1).map_or(heights, |t| {
                    let pad = (size / f64::from(CELLS)).max(2.0);
                    (f64::from(t.y.0) - pad, f64::from(t.y.1) + pad)
                })
            } else {
                heights
            };
            let min = (DVec3::new(o.x as f64, lo, o.y as f64) - view.pos).as_vec3();
            let max = (DVec3::new(o.x as f64 + size, hi, o.y as f64 + size) - view.pos).as_vec3();
            let dy = (lo - view.pos.y).max(view.pos.y - hi).max(0.0);
            let flat = if moving { ahead_distance(k, stretch) } else { k.distance(p).0 };
            (in_planes(min, max, &planes), size / (flat * flat + dy * dy).sqrt().max(16.0))
        };
        for (rank, &key) in self.wanted.iter().enumerate() {
            // Most of the wanted set is settled during a flight.
            let again = !self.stale.is_empty() && self.stale.contains(&key);
            if !again && self.ready.contains_key(&key) {
                continue;
            }
            if self.pending.contains(&key) || self.remake_retry.contains_key(&key) || self.remake_hold.contains_key(&key) {
                continue;
            }
            // A stale tile is drawn where it stands only if it is drawn at all: one made stale in flight (the
            // import's column slices, tfEOc1) was never shown, and ranked by its own size it waited ~5 s behind
            // far tiles (136 of 241 on-screen L0s near the camera asked again 5.1-6.5 s after the list began).
            let over = if again && self.frontier.contains(&key)
                || key.level > 0 && key.children().iter().all(|k| self.frontier.contains(k))
            {
                Some(key)
            } else {
                chain.clear();
                let mut up = key;
                let found = loop {
                    if up.level >= self.max_level {
                        break None;
                    }
                    up = up.parent();
                    if let Some(&known) = drawn.get(&up) {
                        break known;
                    }
                    chain.push(up);
                    if self.frontier.contains(&up) {
                        break Some(up);
                    }
                };
                for &k in chain.iter() {
                    drawn.insert(k, found);
                }
                found
            };
            // Judged by the tile drawn over it, not by itself (tfEOc1, Glitch finder: a coarse strip at the
            // lower-left edge stood 12 s; the box reached past the view's edge, and its children there, off
            // screen, came last, while the box goes only once every child is in). Every tile under one box
            // shares its place, so the box is replaced as one. A hole is judged by itself.
            let hole = over.is_none();
            let (seen, error) = match over {
                Some(b) => *boxes.entry(b).or_insert_with(|| judge(b)),
                None => (judge(key).0, f64::INFINITY),
            };
            // chiacraft (root floor, 12-12, tfGCe1; Far job priority's claude/root-floor a28fa9e43): a root with nothing
            // over it is first wherever it is. Off screen it ranked last (class 2), and its job kept that order in the start
            // and GPU queues while on-screen asks kept coming in ahead: L7 -1,0 behind the camera after the /tp, asked at
            // +0.06 s, made at +5.6 s, so the look turn showed sky (13% of the view), then the root alone, 128-block cells,
            // as flat slabs till +7 s. A root is the floor every turn falls back on, and there are only a few.
            let floor = hole && key.level >= self.max_level;
            let class = if hole && (seen || floor) { 0 } else if seen { 1 } else { 2 };
            // In zoom and panoramas thousands of descendants can tie on one drawn
            // ancestor's error. Finish its immediate quartet before spending
            // those slots on grandchildren that cannot yet be displayed.
            let unlock = (self.zooming || view.reach >= PANORAMA_ROOT)
                && (floor || over.is_some_and(|parent| parent.level == key.level + 1));
            ranked.push((class, error, !unlock, rank, key, hole));
        }
        let by = |a: &Ranked, b: &Ranked| {
            a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)).then(a.2.cmp(&b.2)).then(a.3.cmp(&b.3))
        };
        if take < ranked.len() {
            ranked.select_nth_unstable_by(take, by);
            ranked.truncate(take);
        }
        ranked.sort_unstable_by(by);
        ranked
            .iter().copied()
            .map(|(class, error, _, rank, key, hole)| (rank, key, hole, Some((class, error as f32))))
            .collect()
    }

    fn error_ranked(&self, view: LodView, heights: (f64, f64), take: usize) -> Vec<AskOrder> {
        let _rank = crate::diag::part("lod request: rank");
        thread_local! {
            static SCRATCH: std::cell::RefCell<RankScratch> = std::cell::RefCell::default();
        }
        SCRATCH.with_borrow_mut(|scratch| {
            let result = self.rank_requests(view, heights, take, scratch);
            // Do not retain panorama-sized allocations for normal play.
            if scratch.ranked.capacity().max(scratch.boxes.capacity()).max(scratch.drawn.capacity()) > 32768 {
                *scratch = RankScratch::default();
            }
            result
        })
    }

    // tile-key: end skip
    /// Asks for the nearest wanted tiles not made yet, or made before columns changed.
    fn request(&mut self, far: bool) {
        if self.memory_retry.is_some() {
            return;
        }
        // chiacraft (far-trees-past-import, 12-10): where our far trees may stand in an imported world.
        let sites = self.import_sites();
        let Some(terrain) = &self.terrain else { return };
        let columns = (self.columns_dim == self.dim).then_some(&self.columns);
        let edits = (self.edits_dim == self.dim).then_some(&self.edits);
        // Released zoom jobs may finish, but no longer occupy ordinary request slots.
        let retired = if self.zooming { 0 } else { self.zoom_only.len() };
        let wanted_len = self.wanted.len();
        // chiacraft (lod-backpressure, 12-07): coarse cover first, then the rest with the fine throttle,
        // the speed limit and the arrival cull (`backpressure`).
        let view = self.wanted_at;
        let coarse = view.map_or(0, |view| {
            // tile-key: skip (request priority only)
            // Error ranking bypasses the cover-first pass and fine quota.
            // Without a speed limit there is no consumer of the fine split.
            if backpressure::error_order() && backpressure::fine_speed() <= 0.0 {
                return 0;
            }
            // tile-key: end skip
            let p = glam::DVec2::new(view.pos.x, view.pos.z);
            self.wanted
                .iter()
                .filter(|k| k.distance(p).0 >= view.hide.max(0) as f64)
                .map(|k| k.level + 1)
                .min()
                .unwrap_or(0)
                .min(self.max_level)
        });
        let error_order = backpressure::error_order();
        let mut fine_left = if backpressure::throttle() && !error_order {
            backpressure::fine_allowed(self.pending.len(), IN_FLIGHT + retired)
        } else {
            usize::MAX
        };
        let fast = backpressure::fast(backpressure::fine_speed());
        let cull = view
            .filter(|_| backpressure::fast(backpressure::cull_speed()))
            .map(|view| {
                let ahead = (ahead::velocity() * (self.arrive_ms / 1000.0)).clamp_length_max(2048.0);
                (super::world_render::projection_planes(view.projection), view.pos + ahead)
            });
        let max_level = self.max_level;
        // Nothing drawn over it: not made, not covered by made children, no made parent.
        let hole = |ready: &FxHashMap<TileKey, ReadyTile>, key: TileKey| {
            if ready.contains_key(&key) || key.level > 0 && key.children().iter().all(|k| ready.contains_key(k)) {
                return false;
            }
            let mut up = key;
            while up.level < max_level {
                up = up.parent();
                if ready.contains_key(&up) {
                    return false;
                }
            }
            true
        };
        let mut order: Vec<AskOrder> = Vec::new();
        if error_order {
            if let Some(view) = view
                && self.pending.len() < IN_FLIGHT + retired
            {
                let t0 = Instant::now();
                // Twice the free slots and some: the loop below passes over a few (import hold, arrival cull).
                let free = IN_FLIGHT + retired - self.pending.len();
                order = self.error_ranked(view, self.heights_at, 2 * free + 64);
                let ns = t0.elapsed().as_nanos() as u64;
                self.order_probe[0] += 1;
                self.order_probe[1] += order.len() as u64;
                self.order_probe[2] += ns;
                self.order_probe[3] = self.order_probe[3].max(ns);
            }
        } else if backpressure::cover_first() {
            order.extend(
                self.wanted
                    .iter()
                    .enumerate()
                    .filter(|&(_, &k)| k.level >= coarse && !self.pending.contains(&k) && hole(&self.ready, k))
                    .map(|(rank, &k)| (rank, k, true, None)),
            );
        }
        if !error_order {
            order.extend(
                self.wanted
                    .iter()
                    .enumerate()
                    .map(|(rank, &k)| (rank, k, false, None)),
            );
        }
        // tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
        // chiacraft (near lane, 12-12, `core:lod_near_lane`): the tiles wanted within `NEAR_LANE_REACH` of the
        // camera first, nearest first, ahead in the GPU queue too (behind holes); far tiles stop `NEAR_LANE`
        // slots short of the cap. Camera siblings follow the original near tiles by distance.
        let lane = near_lane() && view.is_some();
        let lane_at = view.map_or(DVec2::ZERO, |v| DVec2::new(v.pos.x, v.pos.z));
        let siblings = lane && config::try_by_name("core:lod_near_siblings").is_some_and(|id| config::get(id) != 0.0);
        let cell = (lane_at / f64::from(CELLS)).floor().as_ivec2();
        let camera = TileKey { level: 0, x: cell.x, z: cell.y };
        let is_near = |k: &TileKey| {
            k.distance(lane_at).0 <= NEAR_LANE_REACH || siblings && camera_sibling(*k, camera, max_level)
        };
        let mut near_pending = if lane { self.pending.iter().filter(|k| is_near(k)).count() } else { 0 };
        if lane && self.pending.len() < IN_FLIGHT + retired {
            // The near list precedes error_ranked. Preserve a missing root's hole
            // priority here too, or its ordinary near entry consumes the request
            // before the hole entry is reached. Do not promote stale replacements.
            let mut near: Vec<_> = self
                .wanted
                .iter()
                .enumerate()
                .filter(|(_, k)| {
                    is_near(k) && !self.pending.contains(k) && (!self.ready.contains_key(k) || self.stale.contains(k))
                })
                .map(|(r, &k)| {
                    let cover = error_order && self.missing_near_cover(k, lane_at);
                    (std::cmp::Reverse(cover), k.distance(lane_at).0.to_bits(), r, k)
                })
                .collect();
            near.sort_unstable();
            let front = near.into_iter().map(|(std::cmp::Reverse(cover), _, r, k)| {
                let error = if cover { f32::INFINITY } else { f32::MAX };
                (r, k, cover, Some((0u8, error)))
            });
            order.splice(0..0, front);
        }
        // A coarse parent can stay on screen until all four children have
        // coverage. Complete visible groups on the first imported view before
        // spending the start pool on kilometre-wide column merges. Only promote
        // selected, uncovered tiles. Leave room for roots and the near lane.
        let mut preview_count = 0;
        if self.asked.len() < IN_FLIGHT
            && self.pending.len() < IN_FLIGHT + retired
            && imported(self.dim)
            && let Some(view) = view
        {
            let planes = super::world_render::projection_planes(view.projection);
            let (lo, hi) = self.heights_at;
            let mut groups = Vec::new();
            for (rank, &key) in self.wanted.iter().enumerate() {
                // Four-block cells for the visible landscape, two-block cells
                // closer in. Whole sibling groups share the parent's distance.
                let reach = match key.level {
                    2 => 768.0,
                    1 => 384.0,
                    _ => continue,
                };
                if key.level >= max_level || self.pending.contains(&key) || !hole(&self.ready, key) {
                    continue;
                }
                let parent = key.parent();
                let distance = parent.distance(lane_at).0;
                if distance > reach {
                    continue;
                }
                let o = parent.origin().as_dvec2();
                let end = o + DVec2::splat(parent.size() as f64);
                let min = (DVec3::new(o.x, lo, o.y) - view.pos).as_vec3();
                let max = (DVec3::new(end.x, hi, end.y) - view.pos).as_vec3();
                if in_planes(min, max, &planes) {
                    groups.push((std::cmp::Reverse(key.level), distance.to_bits(), parent, rank, key));
                }
            }
            groups.sort_unstable();
            groups.truncate(IN_FLIGHT / 2);
            preview_count = groups.len();
            let front = groups.into_iter().map(|(_, _, _, rank, key)| (rank, key, true, Some((0, f32::INFINITY))));
            order.splice(0..0, front);
        }
        // tile-key: end skip
        let heights = self.heights_at;
        let hold_ms = import_hold_ms();
        let settle = column_settle();
        // tile-key: skip (request diagnostics only)
        let dispatch = crate::diag::part("lod request: dispatch");
        // tile-key: end skip
        for (index, (rank, key, cover, ranked)) in order.into_iter().enumerate() {
            // tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
            let preview_tile = index < preview_count;
            let near_tile = lane && is_near(&key);
            if lane && !near_tile && self.pending.len() - near_pending.min(self.pending.len()) >= (IN_FLIGHT + retired).saturating_sub(NEAR_LANE) {
                if preview_tile {
                    continue;
                }
                break;
            }
            // tile-key: end skip
            if self.pending.len() >= IN_FLIGHT + retired {
                break;
            }
            // Leave the mark: the one in flight still has the old columns.
            if self.pending.contains(&key) || key.level < self.memory_min_level.min(self.max_level) {
                continue;
            }
            if self.remake_retry.contains_key(&key) || self.remake_hold.contains_key(&key) {
                continue;
            }
            let again = self.stale.contains(&key);
            if self.ready.contains_key(&key) && !again {
                continue;
            }
            // chiacraft (column settle): stale by saved columns only, its old copy shown: waits till they settle or the cap.
            if again
                && self.ready.contains_key(&key)
                && let Some((quiet, cap)) = settle
                && let Some(m) = self.column_stale.get_mut(&key)
            {
                let now = Instant::now();
                let (quiet_at, cap_at) = (m.last + quiet, m.first + cap);
                if now < quiet_at && now < cap_at {
                    if !m.waited {
                        m.waited = true;
                        self.settle_probe[0] += 1;
                    }
                    let at = quiet_at.min(cap_at);
                    self.column_wake = Some(self.column_wake.map_or(at, |w| w.min(at)));
                    continue;
                }
            }
            // chiacraft (import-hold, 12-08, `core:far_import_hold_ms`): in an imported world a tile
            // over an index region still on its way waits for it while something else is drawn there
            // (its old self, a coarser tile, its children): made now, its land there is our formula's
            // (tfallSd3's posts and yellow block on the shore, gone ~30 frames later). Where nothing
            // is drawn yet, it waits too only with `core:far_import_hold_holes` (off since pair O: ~1100
            // tiles held after a /tp); off, it is made at once, as before.
            if hold_ms > 0
                && self.import_pending_dim == self.dim
                && !self.import_pending.is_empty()
                && imported(self.dim)
                // chiacraft (rf1 hole fix, 12-11): held only while last frame's picture has land over it (itself,
                // a coarser tile, or its children: `drawn_over`), never with nothing drawn: holding holes while D
                // held a list left the sky showing through for 4.3 s (tfallRFLK3b). A hole is made at once from the
                // formula and swapped the moment its regions land (`standins`, `import_region_in`).
                && (import_hold_holes() || self.drawn_over(key))
                && self.import_region_pending(key)
            {
                let since = match self.import_held.entry(key) {
                    std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        self.import_probe.held += 1;
                        *e.insert(Instant::now())
                    }
                };
                let until = since + Duration::from_millis(hold_ms);
                if Instant::now() < until {
                    self.import_wake = Some(self.import_wake.map_or(until, |w| w.min(until)));
                    continue;
                }
                self.import_probe.timed_out += 1;
            }
            if let Some(since) = self.import_held.remove(&key) {
                self.import_probe.released += 1;
                self.import_probe.longest_ms = self
                    .import_probe
                    .longest_ms
                    .max(since.elapsed().as_millis() as u64);
            }
            let fine = key.level < coarse;
            if cover {
                self.held[3] += 1;
            } else {
                if fine && fast {
                    self.held[1] += 1;
                    self.held_fast = true;
                    continue;
                }
                if fine && fine_left == 0 {
                    self.held[0] += 1;
                    continue;
                }
                if let Some((planes, at)) = &cull
                    && !hole(&self.ready, key)
                {
                    let o = key.origin();
                    let n = key.size() as f64;
                    let margin = 16.0;
                    let min = (DVec3::new(o.x as f64 - margin, heights.0, o.y as f64 - margin) - *at).as_vec3();
                    let max = (DVec3::new(o.x as f64 + n + margin, heights.1, o.y as f64 + n + margin) - *at).as_vec3();
                    let center = (min + max) * 0.5;
                    let half = (max - min) * 0.5;
                    if !planes
                        .iter()
                        .all(|plane| plane.dot(center.extend(1.0)) + plane.truncate().abs().dot(half) >= 0.0)
                    {
                        self.held[2] += 1;
                        continue;
                    }
                }
            }
            if fine {
                fine_left = fine_left.saturating_sub(1);
            }
            self.stale.remove(&key);
            if let Some(m) = self.column_stale.remove(&key)
                && m.waited
            {
                let waited = m.first.elapsed();
                self.settle_probe[3] = self.settle_probe[3].max(waited.as_millis() as u64);
                if settle.is_some_and(|(_, cap)| waited >= cap) {
                    self.settle_probe[2] += 1;
                    log::info!(
                        "lod column settle: L{} {} {} asked at the cap after {} ms, {} column marks, last {} ms ago",
                        key.level,
                        key.x,
                        key.z,
                        waited.as_millis(),
                        m.marks,
                        m.last.elapsed().as_millis()
                    );
                } else {
                    self.settle_probe[1] += 1;
                }
            }
            self.churn[if again {
                1
            } else if self.asked.insert(key) {
                0
            } else {
                2
            }] += 1;
            // chiacraft (rf1 hole fix): made over an imported region still on its way, its land there is the
            // formula's: a stand-in, swapped as its regions land. Asked again after they did: its swap.
            if self.import_pending_dim == self.dim && !self.import_pending.is_empty() && imported(self.dim) && self.import_region_pending(key) {
                if !self.standins.contains_key(&key) {
                    self.import_probe.holes_made += 1;
                }
                self.standins
                    .entry(key)
                    .or_insert(StandIn { asked: Instant::now(), shown: None, landed: None, swap_asked: false });
            } else if let Some(s) = self.standins.get_mut(&key)
                && s.landed.is_some()
            {
                s.swap_asked = true;
            }
            self.pending.insert(key);
            // tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
            let slot = trace::Slot::begin(&mut self.slot_trace, key);
            if near_tile {
                near_pending += 1;
            }
            let job_lane = if preview_tile {
                jobs::Lane::Preview
            } else if near_tile {
                if cover { jobs::Lane::Cover } else { jobs::Lane::Near }
            } else {
                jobs::Lane::Normal
            };
            // tile-key: end skip
            self.asked_at.insert(key, Instant::now());
            trace::asked(key, rank, self.pending.len(), wanted_len);
            timing::stamp(key, timing::Stage::Asked);
            if self.zooming && !self.remembered.contains_key(&key) && !self.ready.contains_key(&key) {
                self.zoom_only.insert(key);
            }
            let (dim, seed) = (self.dim, self.seed);
            let (done, terrain, columns) = (self.done.0.clone(), terrain.clone(), columns.cloned());
            let grid = self.grid_for(dim);
            let cells = self.cells_for(key, self.near);
            self.made_cells.insert(key, cells);
            let crowns = cells && merge::crowns_on();
            let merged = cells.then(|| (self.merged.clone(), self.columns_version));
            let edits = edits.cloned();
            let dir = self.cache_dir.clone();
            let jobs = self.jobs.clone();
            let probe = !again && key.level < self.max_level && self.cached_heights.contains_key(&key) && !self.cache_misses.contains(&key);
            // chiacraft (pack-early, 12-09, `core:lod_cache_early`): in an imported world, a tile asked
            // while its columns are on their way (none yet, or a region it reaches still pending) is made
            // from what has come; it is made again when they come (`set_columns`). PP: such tiles
            // (columns hash d1fba762150c532c, none) were stored, and in the warm run overwrote the
            // whole ones; now one is never stored, and may show the last run's tile for its place.
            let early = cache_early()
                && imported(self.dim)
                && (!(self.columns_dim == self.dim && self.columns_seen)
                    || self.import_pending_dim == self.dim && !self.import_pending.is_empty() && self.import_region_pending(key));
            let alive = self.alive.clone();
            let sites = sites.clone();
            self.ask_seq += 1;
            let order = ranked.map(|(class, error)| JobOrder { class, error, seq: self.ask_seq });
            jobs::spawn(jobs::Kind::Start, key, job_lane, start_pool(), move || {
                let busy = timing::start();
                timing::stamp(key, timing::Stage::Started);
                if !alive.read().contains(&key) {
                    // tile-key: skip (request diagnostics only)
                    slot.set(trace::Phase::Cancelled);
                    // tile-key: end skip
                    let _ = done.send(Ok(BuiltTile::Dropped(key)));
                    return;
                }
                let t0 = Instant::now();
                // tile-key: skip (request diagnostics only)
                slot.set(trace::Phase::Columns);
                // tile-key: end skip
                let (mut columns, mut column_hash) = tile_columns(
                    key,
                    columns.as_deref(),
                    terrain.detail_margin,
                    merged
                        .as_ref()
                        .map(|(m, v)| (m.as_ref(), *v, &terrain.fill, crowns)),
                );
                let mut edge = Vec::new();
                if let Some(grid) = grid.as_deref().and_then(|g| g.as_ref()) {
                    let areas = edits.as_deref().map_or(&[][..], |e| e.as_slice());
                    column_hash = fill_import_grid(key, grid, terrain.stone, &mut columns, column_hash, areas, &mut edge);
                }
                tile_columns_timed(cells, t0.elapsed());
                trace::step(key, "columns", 0, false);
                // tile-key: skip (request diagnostics only)
                slot.set(trace::Phase::Cache);
                // tile-key: end skip
                timing::stamp(key, timing::Stage::Columns);
                let edits: Vec<_> = edits
                    .iter()
                    .flat_map(|edits| edits.iter())
                    .filter(|edit| tile_meets_edit(key, edit, terrain.detail_margin))
                    .cloned()
                    .collect();
                let pre = prefilter(key.level);
                let tile_custom = |far| {
                    // tile-key: skip (request diagnostics only)
                    slot.set(trace::Phase::Custom);
                    // tile-key: end skip
                    let custom = super::terrain_gpu::tile_custom(
                        content(),
                        dim,
                        seed,
                        key.origin(),
                        key.level,
                        far,
                        pre && !far,
                        &terrain.custom,
                        terrain.land,
                    );
                    timing::stamp(key, timing::Stage::Custom);
                    custom
                };
                if far && key.level >= FAR_LEVEL && columns.is_empty() && edge.is_empty() && edits.is_empty() {
                    let custom = match &terrain.far_inputs {
                        Some(cache) => cache.heights(key, terrain.custom.len(), || tile_custom(true)),
                        _ => tile_custom(true),
                    };
                    let trees = far_tree_layer_on();
                    trace::step(key, "far-made", 0, false);
                    let seq = GROVE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    // tile-key: skip (request diagnostics only)
                    slot.set(trace::Phase::Inbox);
                    // tile-key: end skip
                    let _ = done.send(Ok(BuiltTile::Far(key, custom, trees, seq)));
                    // chiacraft (far-tree-cover, 12-07): its groves after its ground, in their own job
                    // (the Manager: the ground's making must not wait on them).
                    if trees {
                        send_groves(terrain.clone(), key, seq, alive.clone(), sites.clone());
                    }
                    timing::busy(false, busy);
                    return;
                }
                let mut hash = DefaultHasher::new();
                column_hash.hash(&mut hash);
                for edit in &edits {
                    edit.spec(content()).hash(&mut hash);
                }
                let edits_hash = if edits.is_empty() { column_hash } else { hash.finish() };
                let mut cache = cache::Entry::new(
                    &dir,
                    dim,
                    seed,
                    key,
                    terrain.signature,
                    edits_hash,
                    cells,
                    (
                        crowns,
                        leaf_table(),
                        cull_filled(),
                        pre,
                        far_forest_floor_on(),
                        key.level >= canopy_level(),
                        if key.level <= far_plant_levels() { far_plant_samples() as u8 } else { 0 },
                        far_plant_tint(),
                    ),
                    past_import_sig(dim, key, sites.as_deref()),
                );
                cache.set_early(early);
                let loaded = cache.load(key);
                timing::stamp(key, timing::Stage::Cached);
                if let Some(mesh) = loaded {
                    trace::step(key, "cache-hit", 0, false);
                    // tile-key: skip (request diagnostics only)
                    slot.set(trace::Phase::Inbox);
                    // tile-key: end skip
                    let _ = done.send(Ok(BuiltTile::Meshed(Arc::new(mesh))));
                } else if probe {
                    trace::step(key, "cache-miss", 0, true);
                    // tile-key: skip (request diagnostics only)
                    slot.set(trace::Phase::Inbox);
                    // tile-key: end skip
                    let _ = done.send(Err(key));
                } else {
                    let custom = tile_custom(false);
                    trace::step(key, "to-gpu-queue", 0, false);
                    // tile-key: skip (request diagnostics only)
                    slot.set(trace::Phase::GpuQueue);
                    // tile-key: end skip
                    let _ = jobs.send(LodJob {
                        dim,
                        seed,
                        key,
                        done,
                        terrain,
                        cache,
                        columns,
                        edge,
                        edits,
                        custom,
                        cells,
                        prefilter: pre,
                        alive,
                        sites,
                        // tile-key: skip (request diagnostics only)
                        slot,
                        // tile-key: end skip
                        order,
                        lane: job_lane,
                    });
                }
                timing::busy(false, busy);
            });
        }
        // tile-key: skip (request diagnostics only)
        drop(dispatch);
        // tile-key: end skip
        self.stale
            .retain(|k| self.ready.contains_key(k) || self.pending.contains(k));
        self.column_stale
            .retain(|k, _| self.stale.contains(k) && (self.ready.contains_key(k) || self.pending.contains(k)));
        self.trim_asked();
        if self.churn.iter().any(|&n| n > 0)
            && self
                .churn_logged
                .is_none_or(|t| t.elapsed().as_secs() >= 10)
        {
            self.churn_logged = Some(Instant::now());
            let c = std::mem::take(&mut self.churn);
            log::info!(
                "lod churn: asked {} new, {} stale, {} again after a drop; stale by columns {}, near {}, edits {}; dropped near {}, trimmed {}, memory {}, cache misses {}; wanted {}, ready {}, pending {}, stale {}, floor {}; made room by letting {} spares and {} stand-ins go, {} jobs no longer wanted passed over; {} picks, {} tiles new to the alive set, {} alive",
                c[0],
                c[1],
                c[2],
                c[3],
                c[4],
                c[9],
                c[5],
                c[6],
                c[7],
                c[8],
                self.wanted.len(),
                self.ready.len(),
                self.pending.len(),
                self.stale.len(),
                self.memory_min_level,
                self.room_freed,
                self.standin_freed,
                self.dropped,
                std::mem::take(&mut self.picks),
                std::mem::take(&mut self.alive_new),
                self.alive_seen.len()
            );
            if settle.is_some() || self.settle_probe.iter().any(|&n| n > 0) {
                let s = std::mem::take(&mut self.settle_probe);
                log::info!(
                    "lod column settle: {} tiles waited for their columns, {} asked once settled, {} at the cap, longest wait {} ms; {} waiting now",
                    s[0],
                    s[1],
                    s[2],
                    s[3],
                    self.column_stale.values().filter(|m| m.waited).count()
                );
            }
            let o = std::mem::take(&mut self.order_probe);
            if o[0] > 0 {
                log::info!(
                    "lod order: {} calls, {:.0} tiles each, {:.3} ms each, longest {:.3} ms",
                    o[0],
                    o[1] as f64 / o[0] as f64,
                    o[2] as f64 / o[0] as f64 / 1e6,
                    o[3] as f64 / 1e6
                );
            }
            let h = std::mem::take(&mut self.held);
            log::info!(
                "lod back-pressure: fine held {} (throttle), {} (too fast), {} off screen on arrival; {} asked as coarse cover first; ask-to-made ~{:.0} ms",
                h[0],
                h[1],
                h[2],
                h[3],
                self.arrive_ms
            );
        }
        if self.hide_probe.iter().any(|&n| n > 0) && self.hide_logged.is_none_or(|t| t.elapsed().as_secs() >= 10) {
            self.hide_logged = Some(Instant::now());
            let p = std::mem::take(&mut self.hide_probe);
            log::info!(
                "lod hide: raw changed {} times, held {}; now raw {} held {}; turn-back tiles cleared by it {} times ({} tiles), kept over it {} times ({} tiles); {} remembered",
                p[0],
                p[1],
                self.hide_raw,
                self.hide_held,
                p[2],
                p[3],
                p[4],
                p[5],
                self.remembered.len()
            );
        }
        // chiacraft (lod-ab diagnostic, lu27: +1.2-1.6 GB with the merge on): what the merged
        // cells and the saved columns hold, every minute.
        if self
            .memory_logged
            .is_none_or(|t| t.elapsed().as_secs() >= 60)
        {
            self.memory_logged = Some(Instant::now());
            // chiacraft (lodall 12-08, `core:lod_memory_off_thread`, on): the walk over every merged
            // cell and saved column (14.7M slots, 83M columns on hv8full) froze a frame 147-336 ms each
            // minute (Far bookkeeping's as1A/as1B; tfallnw10 499 s, 277 ms). On a thread of its own now.
            let quads = self.ready.values().map(|t| t.quads).sum::<usize>();
            let (merged, columns) = (self.merged.clone(), self.columns.clone());
            let report = move || {
                let (cells, made, spans, bytes) = merged.stats();
                let (blocks, saved, saved_spans, saved_bytes, on_disk) = columns.stats();
                log::info!(
                    "lod memory: merged cells {cells} slots, {made} with a column, {spans} spans, ~{} MB; saved columns {saved} in {blocks} blocks, {saved_spans} spans, ~{} MB held, ~{} MB on disk; ready quads {}; process {:.2} GB (peak {:.2})",
                    bytes >> 20,
                    saved_bytes >> 20,
                    on_disk >> 20,
                    quads,
                    crate::diag::memory() as f64 / (1u64 << 30) as f64,
                    crate::diag::memory_peak() as f64 / (1u64 << 30) as f64
                );
            };
            if flag("core:lod_memory_off_thread") {
                let _ = std::thread::Builder::new()
                    .name("lod memory log".into())
                    .spawn(report);
            } else {
                report();
            }
            // What the wanted set takes by level (quads as last meshed; GPU-made far tiles and tiles
            // not meshed yet unknown), against the far-tile budget.
            if self.made_quads.len() > 1 << 17 {
                let keep: FxHashSet<TileKey> = self
                    .wanted
                    .iter()
                    .chain(self.ready.keys())
                    .copied()
                    .collect();
                self.made_quads.retain(|k, _| keep.contains(k));
                self.made_full = true;
                self.made_sums = level_sums(&self.made_quads);
            }
            let mut by_level = [0usize; MAX_LEVEL as usize + 1];
            let mut tiles = [0usize; MAX_LEVEL as usize + 1];
            let mut unknown = 0;
            for k in &self.wanted {
                match self.made_quads.get(k) {
                    Some(&q) => {
                        by_level[k.level as usize] += q as usize;
                        tiles[k.level as usize] += 1;
                    }
                    None => unknown += 1,
                }
            }
            let total: usize = by_level.iter().sum();
            let levels: Vec<String> = by_level
                .iter()
                .zip(&tiles)
                .enumerate()
                .filter(|(_, (_, n))| **n > 0)
                .map(|(l, (q, n))| format!("L{l} {n} tiles {:.2}M", *q as f64 / 1e6))
                .collect();
            // chiacraft (farcost): the same set by where its quads come from, per level.
            let mut by_src = [[0u64; quad_src::N]; MAX_LEVEL as usize + 1];
            for k in &self.wanted {
                if let Some(src) = quad_src::get(k) {
                    for (t, v) in by_src[k.level as usize].iter_mut().zip(src) {
                        *t += v as u64;
                    }
                }
            }
            if self.made_quads.len() > 1 << 16 {
                // chiacraft (farbook 12-07, review 13): against a set (`core:quad_src_set`); the
                // `wanted` Vec's `contains` per entry was O(n x m), a 10-100 ms frame once a minute.
                if flag("core:quad_src_set") {
                    let wanted: FxHashSet<TileKey> = self.wanted.iter().copied().collect();
                    quad_src::retain(|k| wanted.contains(k));
                } else {
                    let wanted = &self.wanted;
                    quad_src::retain(|k| wanted.contains(k));
                }
            }
            let src_line: Vec<String> = by_src
                .iter()
                .enumerate()
                .filter(|(_, v)| v.iter().any(|&n| n > 0))
                .map(|(l, v)| {
                    let parts: Vec<String> = quad_src::NAMES
                        .iter()
                        .zip(v)
                        .map(|(n, q)| format!("{n} {}k", q / 1000))
                        .collect();
                    format!("L{l}: {}", parts.join(" "))
                })
                .collect();
            log::info!("lod quad sources (wanted, k quads): {}", src_line.join(" | "));
            log::info!(
                "lod wanted quads: {:.2}M of the budget's {:.2}M in {} tiles ({} not meshed or GPU-made); {}; floor {}",
                total as f64 / 1e6,
                super::world_render::lod_budget_quads() as f64 / 1e6,
                self.wanted.len(),
                unknown,
                levels.join(", "),
                self.memory_min_level
            );
        }
    }
    // tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
}
// tile-key: end skip

fn sample_margin(level: u32, detail_margin: i32) -> i32 {
    forest::shadow_margin(1 << level).max(if level == 0 { detail_margin } else { 0 })
}

fn tile_meets_edit(key: TileKey, edit: &crate::server::area::AreaFill, detail_margin: i32) -> bool {
    let (lo, hi) = edit.shape.bounds();
    let at = key.origin().as_dvec2();
    let margin = sample_margin(key.level, detail_margin).max((BORDER + 1) << key.level) as f64;
    let lower = at - margin;
    let upper = at + (key.size() as f64 + margin);
    hi.x >= lower.x && hi.z >= lower.y && lo.x <= upper.x && lo.z <= upper.y
}

/// Use the export at every tile level, including the meshing border. Finer
/// tiles reuse the nearest grid sample, so crossing a level boundary never
/// switches terrain generators. Saved columns and live edits win.
/// Do this before selecting the formula-only GPU path and before the cache lookup.
fn fill_import_grid(
    key: TileKey,
    grid: &FarTerrain,
    stone: u32,
    columns: &mut Columns,
    saved_hash: u64,
    edits: &[crate::server::area::AreaFill],
    edge: &mut Vec<(usize, i16, u16)>,
) -> u64 {
    let step = 1 << key.level;
    let origin = key.origin();
    let mut hash = DefaultHasher::new();
    saved_hash.hash(&mut hash);
    let before = columns.len();
    let c = content();
    for k in 0..SIDE * SIDE {
        let at = origin + IVec2::new(k % SIDE - BORDER, k / SIDE - BORDER) * step + step / 2;
        if columns.contains_key(&at) || edits.iter().any(|edit| {
            let (lo, hi) = edit.shape.bounds();
            let (x, z) = (at.x as f64 + 0.5, at.y as f64 + 0.5);
            x >= lo.x && x <= hi.x && z >= lo.z && z <= hi.z
        }) {
            continue;
        }
        if let Some(col) = grid.column(c, at, stone) {
            col.hash(&mut hash);
            columns.insert(at, Arc::new(col));
        } else if let Some((anchor, weight)) = grid.edge_height(at) {
            edge.push((k as usize, anchor, weight));
        }
    }
    if !edge.is_empty() {
        edge.hash(&mut hash);
    }
    if columns.len() == before && edge.is_empty() { saved_hash } else { hash.finish() }
}

/// Snapshot only columns in the tile and its sampling border, in a stable order for the disk key.
fn tile_columns(
    key: TileKey,
    saved: Option<&SavedColumns>,
    detail_margin: i32,
    merged: Option<(&merge::Merged, u64, &merge::Parts, bool)>,
) -> (Columns, u64) {
    let mut columns = Columns::default();
    let mut hash = DefaultHasher::new();
    if let Some(saved) = saved.filter(|s| !s.is_empty()) {
        let o = key.origin();
        // chiacraft: each cell the merge of every saved column in it (`merge`), not its middle's.
        if let Some((merged, version, parts, crowns)) = merged.filter(|_| key.level >= 1) {
            true.hash(&mut hash);
            let (cx, cz) = (o.x >> key.level, o.y >> key.level);
            for k in 0..SIDE * SIDE {
                let (i, j) = (k % SIDE - BORDER, k / SIDE - BORDER);
                if let Some(col) = merged.get(saved, parts, version, key.level, cx + i, cz + j, crowns) {
                    col.hash(&mut hash);
                    columns.insert(IVec2::new(col.x, col.z), col);
                }
            }
            return (columns, hash.finish());
        }
        // chiacraft: a coarse tile reads only its samples' columns (`made`, `mesh`): looked up one
        // by one, not every column in its reach (a whole imported world's).
        if key.level >= 2 {
            let step = 1 << key.level;
            for k in 0..SIDE * SIDE {
                let at = o + IVec2::new((k % SIDE - BORDER) * step + step / 2, (k / SIDE - BORDER) * step + step / 2);
                if let Some(col) = saved.get(at.x, at.y) {
                    col.hash(&mut hash);
                    columns.insert(at, Arc::new(col));
                }
            }
            return (columns, hash.finish());
        }
        let border = sample_margin(key.level, detail_margin);
        let bounds = |v: i32| v.saturating_sub(border)..=v.saturating_add(key.size()).saturating_add(border - 1);
        let (x_range, z_range) = (bounds(o.x), bounds(o.y));
        saved.each_in(*x_range.start(), *z_range.start(), *x_range.end(), *z_range.end(), |col| {
            col.hash(&mut hash);
            columns.insert(IVec2::new(col.x, col.z), Arc::new(col));
        });
    }
    (columns, hash.finish())
}

/// chiacraft (lod-handover, 12-07): the top bit of the mask's layer stride (`Lod::update_mask`).
pub(crate) const PER_CUBE: u32 = 1 << 31;

/// chiacraft (cube-ground, 12-08): `core:lod_cube_ground`, read live.
fn cube_ground() -> bool {
    crate::config::try_by_name("core:lod_cube_ground").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (cube-fade-in, 12-08): `core:lod_cube_fade_in`, read live: cubes new to a column dither in
/// as the far tile's complement while it fades, each joining cube on its own (`update_mask`'s new bits,
/// `world.wgsl`'s `cube_fading_in`; `CubeTable`'s `FADE_IN` sends them to the fade pipelines).
/// chiacraft (lod-redesign, 12-10): part of part F's one fade rule: on with `core:ho_fades`, the cubes'
/// half of the same fade (the far tile fades out by the column's fade byte, its new cubes fade in as
/// its complement); `core:ho_fades=0` turns both off, `core:lod_cube_fade_in=1` still turns it on alone.
pub(crate) fn cube_fade_in() -> bool {
    ho_fades() || crate::config::try_by_name("core:lod_cube_fade_in").is_some_and(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (cube-fade-in, 12-08): what a copy of the mask (`WorldRenderer::lod_mask_cpu`, centred on
/// `center`, `half` columns each way) says of the cube at `cube` (cube coordinates): whether its layer
/// bit is set (the cubes have it), its column's fade byte (255: not fading) and whether it is one of
/// the column's new cubes (`update_mask`). None outside the window or with no mask yet.
pub(crate) fn cube_fade_state(mask: &[u32], center: IVec2, half: i32, cube: IVec3) -> Option<(bool, u32, bool)> {
    let col = IVec2::new(cube.x, cube.z);
    if mask.is_empty() || (col - center).abs().max_element() > half {
        return None;
    }
    let w = 2 * half + 1;
    let cols = (w * w) as usize;
    let i = (col.y.rem_euclid(w) * w + col.x.rem_euclid(w)) as usize;
    let header = 2 * cols.div_ceil(32);
    let low = *mask.get(header)? as i32;
    let stride = (*mask.get(header + 1)? & !PER_CUBE) as usize;
    let layer = cube.y - low;
    if layer < 0 || layer as usize >= stride * 32 {
        return None;
    }
    let (word, bit) = (layer as usize / 32, layer as u32 % 32);
    let set = mask.get(header + 2 + i * stride + word)? >> bit & 1 != 0;
    let fades = header + 2 + cols * stride;
    let byte = mask.get(fades + i / 4)? >> ((i % 4) * 8) & 255;
    let news = fades + cols.div_ceil(4);
    let new = mask
        .get(news + i * stride + word)
        .is_some_and(|v| v >> bit & 1 != 0);
    Some((set, byte, new))
}

/// chiacraft (lod-handover, 12-07): `core:lod_cube_handover`, read live.
fn cube_handover() -> bool {
    crate::config::try_by_name("core:lod_cube_handover").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (far ground cull, 12-06): `Lod::ground_covered` on a copy of the mask (`WorldRenderer`'s
/// `lod_mask_cpu`), with the columns it checked (first, last) and its margin in blocks: upstream's
/// body, unchanged but for returning those.
#[allow(clippy::too_many_arguments)]
pub(super) fn covered_columns(
    mask: &[u32],
    mask_center: IVec2,
    mask_half: i32,
    key: TileKey,
    heights: (i32, i32),
    spill: i32,
    camera: IVec3,
) -> Option<(IVec2, IVec2, i64)> {
    let center = IVec2::new(camera.x, camera.z);
    if mask.is_empty() || mask_center != center || heights.0 < i32::from(i16::MIN) || heights.1 > i32::from(i16::MAX) {
        return None;
    }
    let origin = key.origin().as_i64vec2();
    let lo = origin - i64::from(spill);
    let hi = origin + i64::from(key.size()) + i64::from(spill);
    let magnitude = lo
        .abs()
        .max(hi.abs())
        .max_element()
        .max(i64::from(heights.0).abs())
        .max(i64::from(heights.1).abs());
    // Packed box edges, the quarter-block wall offset, and interpolation in world-space f32.
    let margin = 2 * i64::from(key.scale()) + (magnitude as f64 * 4.0 * f64::from(f32::EPSILON)).ceil() as i64;
    if magnitude + margin + i64::from(lod_face::DETAIL_PAD) > i64::from(i32::MAX) {
        return None;
    }
    let first = ((lo - margin) >> 4u32).as_ivec2();
    let last = ((hi + margin) >> 4u32).as_ivec2();
    if (first - center)
        .abs()
        .max((last - center).abs())
        .max_element()
        > mask_half
    {
        return None;
    }
    let width = 2 * mask_half + 1;
    let header = 2 * (width as usize * width as usize).div_ceil(32);
    let base_y = mask[header] as i32;
    let stride = (mask[header + 1] & !PER_CUBE) as usize;
    let bottom = ((i64::from(heights.0) - margin) >> 4) as i32 - base_y;
    let top = ((i64::from(heights.1) + margin) >> 4) as i32 - base_y;
    if bottom < 0 || top < bottom || top as usize / 32 >= stride {
        return None;
    }
    for z in first.y..=last.y {
        for x in first.x..=last.x {
            let i = (z.rem_euclid(width) * width + x.rem_euclid(width)) as usize;
            if mask[i / 32] & (1 << (i % 32)) == 0 {
                return None;
            }
            let column = header + 2 + i * stride;
            for word in bottom / 32..=top / 32 {
                let from = (bottom - word * 32).max(0);
                let to = (top - word * 32).min(31);
                let needed = (u32::MAX << from) & (u32::MAX >> (31 - to));
                if mask[column + word as usize] & needed != needed {
                    return None;
                }
            }
        }
    }
    Some((first, last, margin))
}

/// chiacraft (farrec2, 12-07): what `covered_columns` finds for a tile, apart from the window and the
/// copy's centre (`WorldRenderer::draw` checks those each frame), for its cover cache: covered (with
/// the columns checked and the margin) or the first column found not to be, or never (the heights out
/// of the mask's range: asked again when the whole mask changes).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Cover {
    Covered(IVec2, IVec2, i64),
    Fails(IVec2),
    Never,
}

/// chiacraft (farrec2): `covered_columns`' test with the column it failed on; `half` the mask's.
pub(super) fn cover_scan(mask: &[u32], half: i32, key: TileKey, heights: (i32, i32), spill: i32) -> Cover {
    if mask.is_empty() || heights.0 < i32::from(i16::MIN) || heights.1 > i32::from(i16::MAX) {
        return Cover::Never;
    }
    let origin = key.origin().as_i64vec2();
    let lo = origin - i64::from(spill);
    let hi = origin + i64::from(key.size()) + i64::from(spill);
    let magnitude = lo
        .abs()
        .max(hi.abs())
        .max_element()
        .max(i64::from(heights.0).abs())
        .max(i64::from(heights.1).abs());
    let margin = 2 * i64::from(key.scale()) + (magnitude as f64 * 4.0 * f64::from(f32::EPSILON)).ceil() as i64;
    if magnitude + margin + i64::from(lod_face::DETAIL_PAD) > i64::from(i32::MAX) {
        return Cover::Never;
    }
    let first = ((lo - margin) >> 4u32).as_ivec2();
    let last = ((hi + margin) >> 4u32).as_ivec2();
    let width = 2 * half + 1;
    let header = 2 * (width as usize * width as usize).div_ceil(32);
    let (Some(&base), Some(&stride)) = (mask.get(header), mask.get(header + 1)) else { return Cover::Never };
    let (base_y, stride) = (base as i32, (stride & !PER_CUBE) as usize);
    let bottom = ((i64::from(heights.0) - margin) >> 4) as i32 - base_y;
    let top = ((i64::from(heights.1) + margin) >> 4) as i32 - base_y;
    if bottom < 0 || top < bottom || top as usize / 32 >= stride {
        return Cover::Never;
    }
    // Wider than the window: never all in it.
    if last.x - first.x >= width || last.y - first.y >= width {
        return Cover::Never;
    }
    for z in first.y..=last.y {
        for x in first.x..=last.x {
            let i = (z.rem_euclid(width) * width + x.rem_euclid(width)) as usize;
            if mask[i / 32] & (1 << (i % 32)) == 0 {
                return Cover::Fails(IVec2::new(x, z));
            }
            let column = header + 2 + i * stride;
            for word in bottom / 32..=top / 32 {
                let from = (bottom - word * 32).max(0);
                let to = (top - word * 32).min(31);
                let needed = (u32::MAX << from) & (u32::MAX >> (31 - to));
                if mask[column + word as usize] & needed != needed {
                    return Cover::Fails(IVec2::new(x, z));
                }
            }
        }
    }
    Cover::Covered(first, last, margin)
}

/// chiacraft (pick thread, 12-11, `core:lod_pick_thread`): the far tree's choice (`select_dist`) and its request
/// order (`order_tiles`) on a thread of their own, from a mirror of the tiles made (their quads and heights), the
/// tiles' cached heights and the disk cache's misses, kept by the changes `Lod` sends with each ask. The frame
/// thread asks (latest wins) and takes the newest result a frame or two later; the rest of the pick (stand-ins,
/// drop split, merge track, alive, cover) stays on it (`Lod::pick_from`). tlPC0/1/8ac: one pick 1.5-2 ms, on more
/// than 5% of frames at 3x however rarely it ran, and picking less made near tiles later.
mod pick_thread {
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Instant;

    use rustc_hash::{FxHashMap, FxHashSet};

    use super::{LodView, OrderCtx, QuadsRule, SelectCtx, TileKey, cache, order_tiles, select_dist};

    /// What the frame thread asks: the view and everything the choice reads that isn't a tile's own.
    pub(super) struct Ask {
        pub frame: u64,
        pub epoch: u64,
        pub view: LodView,
        pub heights: (f64, f64),
        pub rule: (f64, f64, f64),
        pub max_level: u32,
        pub memory_min_level: u32,
        pub still: bool,
        pub frontier: FxHashSet<TileKey>,
        pub band: FxHashSet<TileKey>,
        pub drop_gone: FxHashSet<TileKey>,
        pub drop: bool,
        pub cap: usize,
        pub quads: QuadsRule,
        pub stale: FxHashSet<TileKey>,
        pub lean: bool,
    }

    /// A made tile's quads and height range.
    pub(super) type Made = (usize, (i32, i32));

    /// The changes since the last ask: tiles made or dropped (quads, heights), last-made quads, the cached heights
    /// when they were read again, the cache's misses. A `full` one replaces the mirror.
    #[derive(Default)]
    pub(super) struct Delta {
        pub full: bool,
        pub ready: Vec<(TileKey, Option<Made>)>,
        pub made_full: Option<FxHashMap<TileKey, u32>>,
        pub made: Vec<(TileKey, Option<u32>)>,
        pub heights: Option<cache::Heights>,
        pub miss_cleared: bool,
        pub miss: Vec<(TileKey, bool)>,
    }

    impl Delta {
        fn merge(&mut self, next: Delta) {
            if next.full {
                *self = next;
                return;
            }
            self.ready.extend(next.ready);
            if next.made_full.is_some() {
                self.made.clear();
                self.made_full = next.made_full;
            }
            self.made.extend(next.made);
            if next.heights.is_some() {
                self.heights = next.heights;
            }
            if next.miss_cleared {
                self.miss.clear();
                self.miss_cleared = true;
            }
            self.miss.extend(next.miss);
        }
    }

    /// A result: the tree and every tile of it in request order (made ones last), for the ask's frame and view.
    pub(super) struct Done {
        pub frame: u64,
        pub epoch: u64,
        pub view: LodView,
        pub rule: (f64, f64, f64),
        pub max_level: u32,
        pub needed: FxHashSet<TileKey>,
        pub order: Vec<TileKey>,
        pub ms: f32,
    }

    #[derive(Default)]
    struct Slot {
        ask: Option<Ask>,
        delta: Delta,
        done: Option<Done>,
        quit: bool,
        /// Asks replaced before the thread took them, results replaced before the frame took them.
        replaced: u64,
        unused: u64,
    }

    #[derive(Default)]
    struct Mirror {
        ready: FxHashMap<TileKey, Made>,
        made: FxHashMap<TileKey, u32>,
        heights: cache::Heights,
        miss: FxHashSet<TileKey>,
    }

    impl Mirror {
        fn apply(&mut self, delta: Delta) {
            if delta.full {
                self.ready.clear();
                self.made.clear();
                self.miss.clear();
            }
            for (k, v) in delta.ready {
                match v {
                    Some(v) => self.ready.insert(k, v),
                    None => self.ready.remove(&k),
                };
            }
            if let Some(made) = delta.made_full {
                self.made = made;
            }
            for (k, v) in delta.made {
                match v {
                    Some(v) => self.made.insert(k, v),
                    None => self.made.remove(&k),
                };
            }
            if let Some(h) = delta.heights {
                self.heights = h;
            }
            if delta.miss_cleared {
                self.miss.clear();
            }
            for (k, missed) in delta.miss {
                if missed {
                    self.miss.insert(k);
                } else {
                    self.miss.remove(&k);
                }
            }
        }
    }

    type Shared = Arc<(Mutex<Slot>, Condvar)>;

    pub(super) struct PickThread {
        shared: Shared,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl PickThread {
        pub fn start() -> Option<Self> {
            let shared: Shared = Arc::new((Mutex::new(Slot::default()), Condvar::new()));
            let theirs = shared.clone();
            let handle = std::thread::Builder::new()
                .name("lod pick".into())
                .spawn(move || run(theirs))
                .map_err(|e| log::warn!("lod pick thread: not started ({e}); picks stay on the frame thread"))
                .ok()?;
            Some(PickThread { shared, handle: Some(handle) })
        }

        pub fn stopped(&self) -> bool {
            self.handle.as_ref().is_none_or(|h| h.is_finished())
        }

        /// The changes, and an ask if any (replacing one not taken yet).
        pub fn send(&self, delta: Delta, ask: Option<Ask>) {
            let (lock, wake) = &*self.shared;
            let mut slot = lock.lock().unwrap();
            slot.delta.merge(delta);
            if let Some(ask) = ask {
                if slot.ask.replace(ask).is_some() {
                    slot.replaced += 1;
                }
                wake.notify_one();
            }
        }

        /// The newest result not taken yet.
        pub fn take(&self) -> Option<Done> {
            self.shared.0.lock().unwrap().done.take()
        }

        /// Asks and results replaced unseen since the last call.
        pub fn replaced(&self) -> (u64, u64) {
            let mut slot = self.shared.0.lock().unwrap();
            (std::mem::take(&mut slot.replaced), std::mem::take(&mut slot.unused))
        }
    }

    impl Drop for PickThread {
        fn drop(&mut self) {
            {
                let (lock, wake) = &*self.shared;
                lock.lock().unwrap_or_else(|e| e.into_inner()).quit = true;
                wake.notify_one();
            }
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    fn run(shared: Shared) {
        let mut mirror = Mirror::default();
        let (lock, wake) = &*shared;
        loop {
            let (ask, delta) = {
                let mut slot = lock.lock().unwrap();
                while slot.ask.is_none() && !slot.quit {
                    slot = wake.wait(slot).unwrap();
                }
                if slot.quit {
                    return;
                }
                (slot.ask.take().unwrap(), std::mem::take(&mut slot.delta))
            };
            mirror.apply(delta);
            let start = Instant::now();
            let split_now = super::split_ancestors(ask.frontier.intersection(&ask.band).copied(), ask.max_level);
            let shown_above = if ask.drop {
                super::split_ancestors(ask.frontier.iter().copied(), ask.max_level)
            } else {
                FxHashSet::default()
            };
            let ctx = SelectCtx {
                max_level: ask.max_level,
                memory_min_level: ask.memory_min_level,
                still: ask.still,
                split_now: &split_now,
                shown_above: &shown_above,
                drop_gone: &ask.drop_gone,
                drop: ask.drop,
                cap: ask.cap,
                last: &ask.band,
            };
            let m = &mirror;
            let span_of = |k: TileKey| {
                m.ready
                    .get(&k)
                    .map(|&(_, y)| (y.0 as f64, y.1 as f64))
                    .or_else(|| m.heights.get(&k).map(|&(l, h)| (l as f64, h as f64)))
            };
            let rule = ask.quads;
            let quads_of = |k: &TileKey| rule.quads(k, || m.ready.get(k).map(|r| r.0), || m.made.get(k).copied());
            let needed = select_dist(ask.view, ask.heights, ask.rule, &ctx, span_of, quads_of);
            let order_ctx = OrderCtx::new(ask.view, ask.heights, ask.max_level, ask.lean);
            let order = order_tiles(
                needed.iter().copied().collect(),
                &needed,
                |k| m.miss.contains(k),
                &order_ctx,
                |k| !m.ready.contains_key(k) || ask.stale.contains(k),
                |k| m.heights.contains_key(k),
            );
            let done = Done {
                frame: ask.frame,
                epoch: ask.epoch,
                view: ask.view,
                rule: ask.rule,
                max_level: ask.max_level,
                needed,
                order,
                ms: start.elapsed().as_secs_f32() * 1000.0,
            };
            let mut slot = lock.lock().unwrap();
            if slot.done.replace(done).is_some() {
                slot.unused += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// LOD review F2: the intake key is read once a session; a change mid-session waits for the next join.
    #[test]
    fn column_intake_is_fixed_per_session() {
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        assert!(lod.intake_latched(|| true));
        assert!(lod.intake_latched(|| false));
        let mut next = Lod::new(unbounded().0, PathBuf::new(), None);
        assert!(!next.intake_latched(|| false));
        assert!(!next.intake_latched(|| true));
    }

    /// LOD review F1: the floors' job is marked ended however it ends, a panic included, so the first far
    /// dispatch never waits for it for good.
    #[test]
    fn floors_job_ends_even_when_it_panics() {
        use std::sync::atomic::{AtomicU8, Ordering};
        let job = AtomicU8::new(super::FLOORS_RUNNING);
        super::run_floors_job(&job, || {});
        assert_eq!(job.load(Ordering::Acquire), super::FLOORS_ENDED);
        let job = AtomicU8::new(super::FLOORS_RUNNING);
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| super::run_floors_job(&job, || panic!("hook"))));
        assert!(caught.is_err());
        assert_eq!(job.load(Ordering::Acquire), super::FLOORS_ENDED);
    }

    use super::*;

    // tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
    /// chiacraft (rf14b): `add_cells`' kept runs are `exposed`'s, run for run, and a kept list goes back
    /// for the next span; the off path is `exposed` itself.
    #[test]
    fn kept_exposed_matches_exposed() {
        let mut seed = 11u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n
        };
        for on in [true, false] {
            let kept = cells_reuse::Kept::new(on);
            for _ in 0..2000 {
                let lo = next(64) as i32 - 16;
                let hi = lo + next(64) as i32;
                let cover: Vec<Span> = (0..next(5))
                    .map(|_| {
                        let bottom = next(96) as i32 - 24;
                        Span { bottom, top: bottom + next(24) as i32, block: 0, light: 0 }
                    })
                    .collect();
                let plain = exposed(lo, hi, &cover);
                assert!(kept.exposed(lo, hi, &cover).collect::<Vec<_>>() == plain, "kept runs differ ({on})");
                let mut segs = Vec::new();
                cells_reuse::exposed_into(lo, hi, &cover, &mut segs, &mut Vec::new());
                assert!(segs == plain, "exposed_into differs");
            }
        }
    }
    // tile-key: end skip

    /// chiacraft (lod-mesh reuse): `merge_push` (`core:alloc_reuse`'s path) gives `merged_along`'s faces, in
    /// order, for rows of tops and walls alike and not, touching and not, and a surface part.
    #[test]
    fn merge_push_matches_merged_along() {
        let mut faces = Vec::new();
        let mut seed = 7u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n
        };
        for _ in 0..4000 {
            let dir = next(6);
            faces.push(Face {
                dir,
                at: [next(8) as i32, next(3) as i32, next(8) as i32],
                size: [1, 1 + next(2) as i32, 1],
                tex: next(2),
                tint: 0,
                biome: next(2),
                ao: if next(3) == 0 { 0 } else { next(256) },
                light: next(2),
                cover: None,
                part: if next(4) == 0 { SURFACE } else { ALWAYS },
                blend: 0,
            });
        }
        for along in [|f: &Face| Some(if f.dir <= 1 { 2 } else { 0 }), |f: &Face| (f.dir == 2 || f.dir == 3).then_some(2)] {
            let plain = merged_along(faces.clone(), along);
            let mut sorted = faces.clone();
            let key = |f: &Face| {
                let a = along(f);
                let mut pos = f.at;
                if let Some(a) = a {
                    pos[a] = 0;
                }
                (f.dir, f.part, pos, f.size, f.tex, f.tint, f.biome, f.ao, f.light, f.cover, f.blend, a.map_or(0, |a| f.at[a]))
            };
            sorted.sort_unstable_by_key(key);
            let mut reused = Vec::new();
            for f in sorted {
                merge_push(&mut reused, f, &along);
            }
            assert!(plain.len() < faces.len(), "the set merges some");
            assert!(plain == reused, "merge_push differs from merged_along");
        }
    }

    /// chiacraft (rf13): `core:morph_fast`'s grids (own cells from the tile's own ground) equal the
    /// index's and the search's, over a fade of mixed levels with holes in the grounds.
    #[test]
    fn morph_fast_matches_morph() {
        let parent = TileKey { level: 2, x: 1, z: -1 };
        let [a, b, c, d] = parent.children();
        let mut fine: Vec<TileKey> = vec![a, b, c];
        fine.extend(d.children());
        let mut grounds: FxHashMap<TileKey, Arc<[i16]>> = FxHashMap::default();
        let ground = |seed: i32| -> Arc<[i16]> {
            (0..CELLS * CELLS)
                .map(|i| {
                    let h = (i.wrapping_mul(2654435761u32 as i32) ^ seed.wrapping_mul(40503)) & 0x7fff;
                    if h % 17 == 0 { NO_GROUND } else { (h % 300) as i16 - 40 }
                })
                .collect()
        };
        grounds.insert(parent, ground(1));
        for (n, &k) in fine.iter().enumerate() {
            // One fine tile without a ground: its grid is none, its cells a miss for its neighbours.
            if n != 4 {
                grounds.insert(k, ground(n as i32 + 2));
            }
        }
        let index = FineIndex::new(&grounds, &fine);
        // The review's ask (12-11): against the original `morph_grid` too, not only `morph_grid_in`'s slow path.
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        lod.grounds = grounds.clone();
        for &k in &fine {
            let slow = Lod::morph_grid_in(&grounds, parent, k, &fine, Some(&index), false);
            let fast = Lod::morph_grid_in(&grounds, parent, k, &fine, Some(&index), true);
            let search = Lod::morph_grid_in(&grounds, parent, k, &fine, None, false);
            assert_eq!(slow, fast, "{k:?}");
            assert_eq!(slow, search, "{k:?}");
            assert_eq!(lod.morph_grid(parent, k, &fine, Some(&index)), fast, "the original morph_grid, {k:?}");
            assert_eq!(lod.morph_grid(parent, k, &fine, None), fast, "the original morph_grid searching, {k:?}");
        }
    }

    #[test]
    fn a_thin_box_is_at_least_one_unit_and_stays_in_its_cell() {
        // A pane's 7/16..9/16: one block of a 4-block cell, four units of a 32-unit one.
        assert_eq!(thin_span(7, 9, 4), (2, 3));
        assert_eq!(thin_span(7, 9, 32), (14, 18));
        // An end rod's 2/16 off centre, a whole width, an edge sliver.
        assert_eq!(thin_span(7, 8, 2), (1, 2));
        assert_eq!(thin_span(0, 16, 8), (0, 8));
        assert_eq!(thin_span(15, 16, 4), (3, 4));
        assert_eq!(thin_span(0, 1, 4), (0, 1));
    }

    fn selection(fov: f32, height: u32, reach: i32) -> LodView {
        let camera = super::super::world_render::Camera {
            pos: DVec3::new(0.0, 100.0, 0.0),
            yaw: 0.0,
            pitch: 0.0,
            fov,
            bob: (glam::Vec3::ZERO, 0.0, 0.0),
        };
        LodView {
            pos: camera.pos,
            projection: camera.proj(16.0 / 9.0) * camera.view(),
            tiles_per_screen: height as f64 * height as f64 * (16.0 / 9.0) / (CELLS as f64 * 6.0).powi(2),
            hide: 64,
            reach,
            ring: 0,
        }
    }

    /// chiacraft (cap edge, 12-12): `select_dist` over a far view at `cap` with `last` the previous tree; tile
    /// sizes from `quads_of`.
    fn cap_pick(cap: usize, last: &FxHashSet<TileKey>, quads_of: impl Fn(&TileKey) -> usize + Copy) -> FxHashSet<TileKey> {
        let view = selection(70.0, 1080, 8192);
        let empty = FxHashSet::default();
        let ctx = SelectCtx {
            max_level: root_level(view.reach),
            memory_min_level: 0,
            still: false,
            split_now: &empty,
            shown_above: &empty,
            drop_gone: &empty,
            drop: false,
            cap,
            last,
        };
        select_dist(view, (60.0, 120.0), CAP_RULE, &ctx, |_| None, quads_of)
    }

    const CAP_RULE: (f64, f64, f64) = (256.0, 2.2, 256.0);

    /// A tile's size for the cap tests: 500 to 50,000 quads by its key, with `wobble` per mille moved by `pick`.
    fn cap_quads(k: &TileKey, wobble: u64, pick: u64) -> usize {
        let h = (k.x as i64 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ (k.z as i64 as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
            ^ (k.level as u64).wrapping_mul(0x1656_67B1_9E37_79F9);
        let base = 500 + (h % 49_501) as usize;
        let w = (h ^ pick.wrapping_mul(0x27D4_EB2F_1656_67C5)).rotate_left(17) % (2 * wobble + 1);
        base * (1000 + w as usize - wobble as usize) / 1000
    }

    /// The tree's leaves that its distance wants split, and the splits made, by the distance `select_dist` orders by.
    fn cap_edges(tree: &FxHashSet<TileKey>) -> (Vec<f64>, Vec<f64>) {
        let view = selection(70.0, 1080, 8192);
        let p = DVec2::new(view.pos.x, view.pos.z);
        let d = |k: TileKey| (k.origin().as_dvec2() + k.size() as f64 * 0.5).distance(p);
        let (mut split, mut held) = (Vec::new(), Vec::new());
        for &k in tree {
            if k.level > 0 && k.children().iter().any(|c| tree.contains(c)) {
                split.push(d(k));
            } else if k.level > dist_level(d(k), CAP_RULE) {
                held.push(d(k));
            }
        }
        (split, held)
    }

    /// chiacraft (cap edge, 12-12): at the cap, tile sizes moving 1% a pick never take a split back (tfGCe1: the
    /// edge flipped every pick, 4501 <-> 4504, each flip let go for room and asked again).
    #[test]
    fn the_cap_edge_holds_while_sizes_wobble() {
        let full: usize = cap_pick(usize::MAX, &FxHashSet::default(), |k| cap_quads(k, 0, 0)).iter().map(|k| cap_quads(k, 0, 0)).sum();
        let cap = full / 2;
        let mut last = cap_pick(cap, &FxHashSet::default(), |k| cap_quads(k, 10, 0));
        assert!(!cap_edges(&last).1.is_empty(), "the cap holds splits");
        for pick in 1..40 {
            let next = cap_pick(cap, &last, |k| cap_quads(k, 10, pick));
            let gone: Vec<_> = last.iter().filter(|k| !next.contains(k)).collect();
            assert!(gone.is_empty(), "pick {pick} took back {gone:?}");
            last = next;
        }
    }

    /// chiacraft (cap edge, 12-12): once a split is refused no farther one takes room: the far edge coarsens from
    /// the outside in, not a nearer slab left with smaller tiles split behind it. One tile mid-way costs more than
    /// any cap; before, every split past it was still made.
    #[test]
    fn no_split_past_the_first_refused() {
        let fresh = cap_pick(usize::MAX, &FxHashSet::default(), |_| 1000);
        let view = selection(70.0, 1080, 8192);
        let p = DVec2::new(view.pos.x, view.pos.z);
        let d = |k: &TileKey| (k.origin().as_dvec2() + k.size() as f64 * 0.5).distance(p);
        let mut splits: Vec<TileKey> =
            fresh.iter().copied().filter(|k| k.level > 0 && k.children().iter().any(|c| fresh.contains(c))).collect();
        splits.sort_by(|a, b| d(a).total_cmp(&d(b)));
        let x = splits[splits.len() / 2];
        // A split popped before `x` is at most its ancestors' half-diagonals farther: under a root's size.
        let root = splits.iter().map(|k| k.size() as f64).fold(0.0, f64::max);
        let past = |tree: &FxHashSet<TileKey>| {
            tree.iter().filter(|k| k.level > 0 && k.children().iter().any(|c| tree.contains(c)) && d(k) > d(&x) + root).count()
        };
        assert!(past(&fresh) > 0, "the view splits past {x:?} at all");
        let costly = |k: &TileKey| if k.level < x.level && k.parent() == x { 1 << 40 } else { 1000 };
        let tree = cap_pick(fresh.len() * 2000, &FxHashSet::default(), costly);
        assert!(!tree.iter().any(|k| k.level < x.level && k.parent() == x), "{x:?} was refused");
        assert_eq!(past(&tree), 0, "splits made past the refused {x:?}");
    }

    /// chiacraft (cap edge, 12-12): under the cap the band and the stop change nothing: every split the distance
    /// wants is made, whatever the last tree.
    #[test]
    fn under_the_cap_the_tree_is_unchanged() {
        let fresh = cap_pick(usize::MAX, &FxHashSet::default(), |k| cap_quads(k, 0, 0));
        assert!(cap_edges(&fresh).1.is_empty());
        let full: usize = fresh.iter().map(|k| cap_quads(k, 0, 0)).sum();
        assert_eq!(cap_pick(full + full / 20, &FxHashSet::default(), |k| cap_quads(k, 0, 0)), fresh);
        assert_eq!(cap_pick(full, &fresh, |k| cap_quads(k, 0, 0)), fresh);
    }

    fn settle(lod: &mut Lod, view: LodView, heights: (f64, f64)) {
        for _ in 0..=MAX_LEVEL {
            lod.pick(view, heights, None);
            if lod.wanted.iter().all(|k| lod.ready.contains_key(k)) {
                return;
            }
            lod.ready.extend(
                lod.wanted
                    .iter()
                    .map(|&key| (key, ReadyTile { y: (heights.0 as i32, heights.1 as i32), ..ReadyTile::default() })),
            );
        }
        panic!("selection did not settle");
    }

    #[test]
    fn tile_coverage_requires_every_ground_column_and_cube_in_the_height_span() {
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        let key = TileKey { level: 0, x: -1, z: 0 };
        let camera = IVec3::new(-1, 16, 0);
        lod.center = IVec2::new(camera.x, camera.z);
        lod.half = 4;
        let width = 2 * lod.half + 1;
        let columns = (width * width) as usize;
        let header = 2 * columns.div_ceil(32);
        lod.mask = vec![u32::MAX; header + 2 + columns * 2];
        lod.mask[header..header + 2].copy_from_slice(&[(-16i32) as u32, 2]);
        let covered = |lod: &Lod| lod.ground_covered(key, (238, 273), 0, camera);
        assert!(covered(&lod));
        assert!(!lod.ground_covered(key, (238, 273), 0, camera + IVec3::X));
        // The negative-X neighbor can be sampled by a wall. Its span crosses two Y words.
        let column = ((-1i32).rem_euclid(width) * width + (-3i32).rem_euclid(width)) as usize;
        let at = header + 2 + column * 2;
        for (index, bit) in [(column / 32, column % 32), (at, 31), (at + 1, 0)] {
            lod.mask[index] &= !(1 << bit);
            assert!(!covered(&lod));
            lod.mask[index] |= 1 << bit;
        }
        lod.mask[at + 1] &= !(1 << 2);
        assert!(covered(&lod));
    }

    #[test]
    fn edit_heights_fit_lod_samples_in_open_ended_dimensions() {
        let min = i16::MIN as i32;
        let max = i16::MAX as i32;
        assert_eq!(lod_edit_heights(i32::MIN, i32::MAX), min..=max);
        assert_eq!(lod_edit_heights(i32::MIN, 4), min..=79);
        assert_eq!(lod_edit_heights(-4, i32::MAX), -64..=max);
        assert_eq!(lod_edit_heights(-4, 4), -64..=79);
        assert!(lod_edit_heights(2048, i32::MAX).is_empty());
        assert!(lod_edit_heights(i32::MIN, -2049).is_empty());
    }

    #[test]
    fn tile_crossing_near_plane_can_cover_only_the_bottom_of_the_view() {
        let view = selection(70.0, 1080, 4096);
        let planes = super::super::world_render::projection_planes(view.projection);
        let min = glam::Vec3::new(-32.0, -800.0, -1024.0);
        let max = glam::Vec3::new(32.0, -650.0, 8.0);
        let area = view.area(min, max, &planes);
        assert!(area > 0.0 && area < view.tiles_per_screen * 0.1, "projected area: {area}");
    }

    #[test]
    fn projected_detail_and_range() {
        let view = selection(70.0, 1080, 4096);
        let planes = super::super::world_render::projection_planes(view.projection);
        assert_eq!(view.area(glam::Vec3::new(-32.0, -100.0, -32.0), glam::Vec3::new(32.0, -99.0, 32.0), &planes), 0.0);
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        let level_at = |lod: &Lod, x: i32, z: i32| {
            lod.wanted
                .iter()
                .filter(|k| {
                    let o = k.origin();
                    x >= o.x && x < o.x + k.size() && z >= o.y && z < o.y + k.size()
                })
                .map(|k| k.level)
                .min()
                .unwrap()
        };
        settle(&mut lod, selection(70.0, 1080, 4096), (0.0, 256.0));
        let normal = lod.wanted.len();
        let normal_level = level_at(&lod, 0, -2048);
        settle(&mut lod, selection(70.0, 2160, 4096), (0.0, 256.0));
        assert!(level_at(&lod, 0, -2048) < normal_level);
        settle(&mut lod, selection(14.0, 1080, 4096), (0.0, 256.0));
        assert!(level_at(&lod, 0, -2048) < normal_level);
        assert!(level_at(&lod, 0, 2048) > normal_level);
        settle(&mut lod, selection(70.0, 1080, 16 * 1_048_576), (0.0, 256.0));
        assert!(lod.max_level > 5);
        assert!(lod.wanted.len() < normal * 8, "{} -> {} tiles", normal, lod.wanted.len());
        // chiacraft (lod-ab, `core:lod_near_first`, on): asked nearest first, coarse first only
        // among tiles as near (upstream asks coarse first over the whole view).
        let stretch = (glam::DVec2::new(0.0, 0.0), ahead::points().1);
        assert!(lod.wanted.windows(2).all(|pair| {
            let (a, b) = (ahead_distance(pair[0], stretch), ahead_distance(pair[1], stretch));
            a < b || a == b && pair[0].level >= pair[1].level
        }));
        let far = lod.wanted.len();
        settle(&mut lod, selection(1.4, 1080, 16 * 1_048_576), (0.0, 256.0));
        assert!(lod.wanted.len() < 8192, "extreme zoom requests {} tiles", lod.wanted.len());
        eprintln!("adaptive LOD nodes normal={normal}, million-range={far}, 50x={}", lod.wanted.len());
    }

    #[test]
    fn memory_pressure_keeps_the_parent_instead_of_requesting_finer_tiles() {
        let view = selection(70.0, 1080, 4096);
        let heights = (0.0, 256.0);
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        settle(&mut lod, view, heights);
        let fine = lod.wanted.iter().find(|k| k.level == 0).copied().unwrap();
        // chiacraft (lod-ab): spare ready tiles go first; detail drops once only the tiles in
        // view are left.
        for _ in 0..4 {
            if lod.memory_min_level > fine.level {
                break;
            }
            lod.memory_pressure(fine, |_| {});
        }
        assert!(lod.memory_min_level > fine.level);
        let needed = lod.pick(view, heights, None);
        assert!(needed.contains(&fine.parent()));
        assert!(lod.wanted.iter().all(|key| key.level > fine.level));

        let mut shown = Vec::new();
        assert!(lod.cover(fine.parent(), &needed, &mut shown));
        assert_eq!(shown, [fine.parent()]);
    }

    #[test]
    fn camera_lane_completes_one_group_per_level() {
        // Camera (90, -150) in tfLR1, including its negative Z coordinate.
        let camera = TileKey { level: 0, x: 2, z: -5 };
        let root = TileKey { level: 7, x: 0, z: -1 };
        let last = TileKey { level: 6, x: 1, z: -2 };
        assert!(camera_sibling(last, camera, 7));
        assert!(!camera_sibling(root, camera, 7));
        assert!(!camera_sibling(TileKey { x: -1, ..last }, camera, 7));
        assert!(!camera_sibling(last, camera, 6));
        for level in 1..=7 {
            let parent = camera.ancestor_at(level);
            assert!(parent.children().into_iter().all(|k| camera_sibling(k, camera, 7)));
            let neighbour = TileKey { z: parent.z + 1, ..parent };
            assert!(neighbour.children().into_iter().all(|k| !camera_sibling(k, camera, 7)));
        }
    }

    /// chiacraft (lod-error-order, 12-11): the GPU queue's key keeps request()'s order: holes on screen, then
    /// on screen by the biggest error, then off screen; ties asked first.
    #[test]
    fn gpu_queue_keeps_the_error_order() {
        let o = |class, error, seq| JobOrder { class, error, seq }.key();
        let mut keys = vec![o(2, 9.0, 1), o(1, 0.5, 2), o(1, 4.0, 9), o(0, f32::INFINITY, 7), o(0, f32::INFINITY, 3), o(1, 4.0, 4)];
        keys.sort();
        assert_eq!(
            keys,
            vec![o(0, f32::INFINITY, 3), o(0, f32::INFINITY, 7), o(1, 4.0, 4), o(1, 4.0, 9), o(1, 0.5, 2), o(2, 9.0, 1)]
        );
    }

    /// chiacraft (root floor, 12-12): every root with nothing over it is in the first class, behind the camera too.
    #[test]
    fn error_order_asks_every_missing_root_first() {
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        lod.max_level = 7;
        let view = selection(70.0, 1080, 4096);
        let heights = (0.0, 256.0);
        lod.pick(view, heights, None);
        let class = |r: &AskOrder| r.3.map_or(u8::MAX, |c| c.0);
        let ranked = lod.error_ranked(view, heights, usize::MAX);
        let roots: Vec<&AskOrder> = ranked.iter().filter(|r| r.1.level == lod.max_level).collect();
        assert!(roots.len() > 1);
        assert!(roots.iter().all(|r| class(r) == 0), "a root behind the camera too");
        assert!(ranked.iter().any(|r| class(r) == 2), "finer tiles off screen still go last");
    }

    /// chiacraft (lod-error-order, 12-11): with only the coarse levels made (L5 up), the first tile asked is
    /// one near the camera (the biggest drawn size over the distance), not a far tile's refinement; and once
    /// nothing is drawn over the camera's own corner (its ancestors made but not in `frontier`), those holes
    /// come first.
    #[test]
    fn error_order_asks_the_worst_drawn_first() {
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        lod.max_level = 7;
        let view = selection(70.0, 1080, 4096);
        let heights = (0.0, 256.0);
        lod.pick(view, heights, None);
        let p = DVec2::new(view.pos.x, view.pos.z);
        let coarse: Vec<TileKey> = lod.wanted.iter().copied().filter(|k| k.level >= 5).collect();
        assert!(!coarse.is_empty());
        for &key in &coarse {
            lod.ready.insert(key, ReadyTile { y: (0, 256), ..ReadyTile::default() });
            lod.frontier.insert(key);
        }
        let ranked = lod.error_ranked(view, heights, usize::MAX);
        assert!(!ranked.is_empty());
        assert!(ranked.iter().all(|&(_, _, hole, _)| !hole), "every tile has an L5+ over it");
        let first = ranked[0].1;
        assert!(first.distance(p).0 < 1024.0, "first asked {first:?} at {} b", first.distance(p).0);
        let far = ranked
            .iter()
            .position(|&(_, k, _, _)| k.distance(p).0 > 2048.0)
            .unwrap_or(ranked.len());
        let near = ranked
            .iter()
            .filter(|&&(_, k, _, _)| k.level < 5 && k.distance(p).0 < 512.0)
            .count();
        assert!(far >= near, "{far} asked before the first tile past 2048 b, {near} under 512 b");

        // Nothing over the camera's corner: its tiles are holes and go first.
        let mut up = first;
        while up.level < lod.max_level {
            up = up.parent();
            lod.frontier.remove(&up);
        }
        // Made but not drawn (a hold keeps the children) counts as nothing drawn.
        let ranked = lod.error_ranked(view, heights, 64);
        assert!(ranked[0].2, "a hole first");
        // Off-screen holes may come later (after the tiles on screen), never an on-screen tile before the first.
        assert!(ranked.iter().take_while(|&&(_, _, hole, _)| hole).count() > 0);

        // A tile made stale before it was ever shown ranks by what is drawn over it, not by its own size.
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        lod.max_level = 7;
        lod.pick(view, heights, None);
        for &key in &coarse {
            lod.ready.insert(key, ReadyTile { y: (0, 256), ..ReadyTile::default() });
            lod.frontier.insert(key);
        }
        let fresh = lod.error_ranked(view, heights, usize::MAX);
        let near = fresh[0].1;
        lod.stale.insert(near);
        let again = lod.error_ranked(view, heights, usize::MAX);
        assert_eq!(again[0].1, near, "stale but never shown keeps its place");
    }

    #[test]
    fn turning_keeps_normal_detail_ready() {
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        let view = selection(70.0, 1080, 4096);
        let heights = (0.0, 256.0);
        settle(&mut lod, view, heights);
        let original = lod.pick(view, heights, None);
        let back = LodView { projection: view.projection * Mat4::from_rotation_y(std::f32::consts::PI), ..view };
        // chiacraft (view-all, 12-06): split by distance all around (`core:lod_all_around`, on), a turn
        // keeps the very same tiles; only by the frustum did the view behind want others.
        assert!(
            !lod.select_in(view, heights, false)
                .is_subset(&lod.select_in(back, heights, false))
        );
        let away = lod.pick(back, heights, None);
        assert_eq!(away, original);
        assert!(original.iter().all(|key| lod.remembered.contains_key(key)));
        assert_eq!(lod.pick(view, heights, None), original);
    }

    /// chiacraft (farpath, 12-07): with a flight path ahead, tiles not made yet along it split on the
    /// envelope as under the camera (the land ahead asked at its final level, not one level a round
    /// trip); behind the camera nothing changes.
    #[test]
    fn flight_path_splits_unmade_tiles_ahead() {
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        lod.max_level = 7;
        let view = selection(70.0, 1080, 4096);
        let heights = (0.0, 256.0);
        let path = Some((DVec2::ZERO, DVec2::new(0.0, -1500.0)));
        let leaf = |tiles: &FxHashSet<TileKey>, x: f64, z: f64| {
            tiles
                .iter()
                .filter(|k| k.level == 0 || !k.children().iter().any(|c| tiles.contains(c)))
                .find(|k| {
                    let o = k.origin();
                    let s = k.size() as f64;
                    (o.x as f64..o.x as f64 + s).contains(&x) && (o.y as f64..o.y as f64 + s).contains(&z)
                })
                .map(|k| k.level)
        };
        let still = lod.select_path(view, heights, true, None);
        let flying = lod.select_path(view, heights, true, path);
        let (before, after) = (leaf(&still, 0.5, -600.0).unwrap(), leaf(&flying, 0.5, -600.0).unwrap());
        assert!(after < before, "600 blocks ahead: level {after} flying, {before} standing");
        assert_eq!(leaf(&still, 0.5, 600.0), leaf(&flying, 0.5, 600.0), "behind the camera");
    }

    // tile-key: skip (selection, view, probes: no tile is shaped here; `build.rs` `mesher_hash`)
    /// chiacraft (rs1 cover, the fold): room-making (`memory_soft_fail`, through `gap_free`) never frees a shown
    /// tile that has no ready tile above it to take its place, however far off screen; with a ready ancestor (also
    /// off screen) it may go, and that ancestor is then held (`cover_held`) till the tile is ready again or no
    /// longer wanted, or `COVER_HOLD` passes.
    #[test]
    fn freeing_keeps_a_cover_for_shown_tiles() {
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        lod.max_level = 7;
        lod.half = 0;
        lod.wanted_at = Some(selection(70.0, 1080, 4096));
        // Behind the camera (yaw 0 looks to -z), far past the cubes' reach.
        let shown = TileKey { level: 0, x: 0, z: 50 };
        let tile = || ReadyTile { y: (0, 128), quads: 100, last_used: 0, far: false };
        lod.ready.insert(shown, tile());
        lod.frontier.insert(shown);
        assert!(!lod.gap_free(&[shown]).contains(&shown), "an uncovered shown tile stays");
        let above = shown.parent().parent();
        lod.ready.insert(above, tile());
        assert_eq!(lod.ready_ancestor(shown), Some(above));
        assert!(lod.gap_free(&[shown]).contains(&shown), "with a ready tile above it, it may go");
        // Freed with `above` standing in: held while the tile is wanted and not ready again.
        lod.ready.remove(&shown);
        lod.wanted.push(shown);
        lod.cover_held.insert(above, (Instant::now(), vec![shown]));
        lod.prune_cover_held();
        assert!(lod.cover_held.contains_key(&above), "held while its tile is wanted and not made");
        lod.ready.insert(shown, tile());
        lod.prune_cover_held();
        assert!(lod.cover_held.is_empty(), "let go once its tile is ready again");
        lod.ready.remove(&shown);
        lod.cover_held.insert(above, (Instant::now(), vec![shown]));
        lod.wanted.clear();
        lod.prune_cover_held();
        assert!(lod.cover_held.is_empty(), "let go once its tile is no longer wanted");
        lod.wanted.push(shown);
        lod.cover_held.insert(above, (Instant::now() - COVER_HOLD, vec![shown]));
        lod.prune_cover_held();
        assert!(lod.cover_held.is_empty(), "let go after `COVER_HOLD`");
    }

    /// chiacraft (rs1 cover, PR #3): every free goes through `evict`, so `make_room` (before each upload), the
    /// stand-in removal, `memory_soft_fail` and `memory_pressure` all skip a held cover, skip a tile no longer
    /// ready, and hold the ancestor of a shown tile they free. `make_room` and `free_standins` need the renderer, so
    /// `evict` is tested here as they call it, and `memory_pressure` (a closure for the renderer) whole.
    #[test]
    fn every_free_keeps_a_held_cover() {
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        lod.max_level = 7;
        lod.half = 0;
        lod.wanted_at = Some(selection(70.0, 1080, 4096));
        let tile = || ReadyTile { y: (0, 128), quads: 100, last_used: 0, far: false };
        // Behind the camera (yaw 0 looks to -z), far past the cubes' reach.
        let shown = TileKey { level: 0, x: 0, z: 50 };
        let above = shown.parent().parent();
        lod.ready.insert(shown, tile());
        lod.ready.insert(above, tile());
        lod.frontier.insert(shown);
        let mut removed = Vec::new();
        // A shown tile freed: its ready ancestor is held, first.
        assert!(lod.evict(shown, |k| removed.push(k)));
        assert!(lod.cover_held.get(&above).is_some_and(|(_, t)| t == &vec![shown]), "the ancestor in its place is held");
        // The held cover is refused by every path that frees through `evict`.
        assert!(!lod.evict(above, |k| removed.push(k)), "a held cover is not freed");
        // A tile already gone (a stale candidate list) is not freed again.
        assert!(!lod.evict(shown, |k| removed.push(k)), "a tile no longer ready is skipped");
        assert_eq!(removed, vec![shown]);
        // `memory_pressure` (memsoft off): spares go, the held cover stays.
        let spare = TileKey { level: 0, x: 40, z: 50 };
        lod.ready.insert(spare, tile());
        lod.frontier.remove(&shown);
        let mut gone = Vec::new();
        lod.memory_pressure(TileKey { level: 0, x: 0, z: 0 }, |k| gone.push(k));
        assert_eq!(gone, vec![spare], "a spare is freed, the held cover is not");
        assert!(lod.ready.contains_key(&above));
    }
    // tile-key: end skip

    /// chiacraft (fardist, 12-07): the distance rule gives every tile its distance's level or one finer,
    /// alike ahead and behind, and a tile split now at its wanted level stays split (the band).
    #[test]
    fn distance_rule_levels_and_band() {
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        lod.max_level = 7;
        let view = selection(70.0, 1080, 4096);
        let heights = (0.0, 256.0);
        let rule = dist_rule(4096.0, 4.0);
        let leaf = |tiles: &FxHashSet<TileKey>, x: f64, z: f64| {
            tiles
                .iter()
                .filter(|k| k.level == 0 || !k.children().iter().any(|c| tiles.contains(c)))
                .find(|k| {
                    let o = k.origin();
                    let s = k.size() as f64;
                    (o.x as f64..o.x as f64 + s).contains(&x) && (o.y as f64..o.y as f64 + s).contains(&z)
                })
                .copied()
                .unwrap()
        };
        let tiles = lod.select_by_distance(view, heights, rule);
        for d in [200.0, 700.0, 1500.0, 3000.0] {
            let (ahead, behind) = (leaf(&tiles, 0.5, -d), leaf(&tiles, 0.5, d));
            assert_eq!(ahead.level, behind.level, "{d} blocks ahead and behind");
            let centre = ahead.origin().as_dvec2() + ahead.size() as f64 * 0.5;
            let wanted = dist_level(centre.distance(DVec2::ZERO), rule);
            assert!(ahead.level <= wanted && wanted <= ahead.level + 1, "{d}: level {} wanted {wanted}", ahead.level);
        }
        // The band: a tile at its wanted level, split now (and chosen so by the last pick under this
        // rule), stays split.
        let at = leaf(&tiles, 0.5, -1500.0);
        assert!(at.level > 0);
        lod.frontier.extend(at.children());
        lod.band = tiles.iter().copied().chain(at.children()).collect();
        lod.band_rule = Some(rule);
        let held = lod.select_by_distance(view, heights, rule);
        assert_eq!(leaf(&held, 0.5, -1500.0).level + 1, at.level, "split now stays split");
        // chiacraft (lod-detail-band): under another rule (lod_detail 2) the same shown tiles keep no
        // band: the coarser rule's pick is the one it makes from nothing.
        let coarse = dist_rule(4096.0, 2.0);
        let mut fresh = Lod::new(unbounded().0, PathBuf::new(), None);
        fresh.max_level = 7;
        assert_eq!(
            lod.select_by_distance(view, heights, coarse),
            fresh.select_by_distance(view, heights, coarse),
            "a new rule keeps no band"
        );
        assert!(tiles.len() > 16 && dist_level(100.0, rule) == 0 && dist_level(600.0, rule) == 1);
    }

    /// chiacraft (view-all, 12-06): the faced rule splits alike in every direction: tiles at the same
    /// distance ahead and behind the camera end at the same level.
    #[test]
    fn a_turn_in_place_is_the_same_place_but_not_a_similar_view() {
        let ahead = selection(70.0, 1080, 4096);
        let turned_camera =
            super::super::world_render::Camera { pos: ahead.pos, yaw: 150.0, pitch: -20.0, fov: 70.0, bob: (glam::Vec3::ZERO, 0.0, 0.0) };
        let turned = LodView { projection: turned_camera.proj(16.0 / 9.0) * turned_camera.view(), ..ahead };
        assert!(!turned.similar(ahead));
        assert!(turned.same_place(ahead));
        let zoomed = selection(30.0, 1080, 4096);
        assert!(!zoomed.same_place(ahead), "another lens picks other tiles");
        let moved = LodView { pos: ahead.pos + DVec3::new(3.0, 0.0, 0.0), ..turned };
        assert!(!moved.same_place(ahead));
    }

    #[test]
    fn all_around_splits_alike_ahead_and_behind() {
        let lod = Lod::new(unbounded().0, PathBuf::new(), None);
        let view = selection(70.0, 1080, 4096);
        let heights = (0.0, 256.0);
        let mut lod = lod;
        lod.max_level = 7;
        let tiles = lod.select_in(view, heights, true);
        let level_at = |x: f64, z: f64| {
            tiles
                .iter()
                .filter(|k| k.level == 0 || !k.children().iter().any(|c| tiles.contains(c)))
                .find(|k| {
                    let o = k.origin();
                    let s = k.size() as f64;
                    (o.x as f64..o.x as f64 + s).contains(&x) && (o.y as f64..o.y as f64 + s).contains(&z)
                })
                .map(|k| k.level)
        };
        for d in [300.0, 900.0, 2000.0] {
            let ahead = level_at(0.5, -d);
            assert!(ahead.is_some());
            assert_eq!(ahead, level_at(0.5, d), "at {d} blocks");
            assert_eq!(ahead, level_at(d, 0.5), "at {d} blocks, to the side");
        }
    }

    #[test]
    fn zoom_sweep_only_retains_ordinary_detail() {
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        let normal = selection(70.0, 1080, 4096);
        let zoom = selection(14.0, 1080, 4096);
        let heights = (0.0, 256.0);
        let mut expected = FxHashSet::default();
        for yaw in [0.0, 1.0, 2.0, 3.0, 4.0, 5.0] {
            let turn = Mat4::from_rotation_y(yaw);
            let wide = LodView { projection: normal.projection * turn, ..normal };
            let narrow = LodView { projection: zoom.projection * turn, ..zoom };
            for _ in 0..=MAX_LEVEL {
                let tiles = lod.pick(narrow, heights, Some(wide));
                expected.extend(lod.select(wide, heights));
                if lod.wanted.iter().all(|k| lod.ready.contains_key(k)) {
                    assert!(!tiles.is_subset(&lod.select(wide, heights)));
                    break;
                }
                for &key in &lod.wanted {
                    if !lod.remembered.contains_key(&key) {
                        lod.zoom_only.insert(key);
                    }
                    lod.ready
                        .insert(key, ReadyTile { y: (0, 256), ..ReadyTile::default() });
                }
            }
        }
        assert_eq!(lod.remembered.keys().copied().collect::<FxHashSet<_>>(), expected);
        assert_eq!(lod.pick(normal, heights, None), lod.select(normal, heights));
        let late = *lod.zoom_only.iter().next().unwrap();
        lod.pending.insert(late);
        lod.release_zoom(|_| {});
        assert_eq!(lod.ready.keys().copied().collect::<FxHashSet<_>>(), expected);
        assert_eq!(lod.zoom_only, FxHashSet::from_iter([late]));
    }

    #[test]
    fn cached_view_selects_leaves_before_meshes_arrive() {
        let view = selection(70.0, 1080, 4096);
        let heights = (0.0, 256.0);
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        settle(&mut lod, view, heights);
        let expected = lod.select(view, heights);
        lod.cached_heights
            .extend(lod.ready.drain().map(|(key, tile)| (key, tile.y)));
        let wanted = lod.pick(view, heights, None);
        assert_eq!(wanted, expected);
        let leaf = lod.wanted[0];
        assert!(leaf.level < lod.max_level);
        assert!(leaf.level == 0 || !leaf.children().iter().any(|k| wanted.contains(k)));
        lod.cache_misses.insert(leaf);
        assert_eq!(lod.pick(view, heights, None), expected);
        assert_eq!(lod.wanted[0].level, lod.max_level);
    }

    /// chiacraft (grove seq): two back-to-back remakes of one tile keep the newer job's entry: the older job finishing,
    /// or dropped as cut, never takes it (CS0/CS1: "no grove job" for L6 (3,1) at each of its 6 remakes).
    #[test]
    fn grove_jobs_keep_the_newer_remake() {
        let key = TileKey { level: 6, x: 3, z: 1 };
        let mut jobs = GroveJobs::default();
        let t0 = Instant::now();
        grove_entry_queued(&mut jobs, key, 1, t0);
        assert_eq!(grove_entry_taken(&mut jobs, key, 1, false), Some(t0));
        // Made again while job 1 is being made: job 2 takes the entry; job 1 finishing leaves it.
        let t1 = t0 + Duration::from_millis(5);
        grove_entry_queued(&mut jobs, key, 2, t1);
        grove_entry_done(&mut jobs, key, 1);
        assert_eq!(jobs.get(&key), Some(&(t1, false, 2)));
        // An older job dropped as cut leaves it too.
        assert_eq!(grove_entry_taken(&mut jobs, key, 1, true), None);
        assert_eq!(jobs.get(&key), Some(&(t1, false, 2)));
        // Its own job takes and ends it.
        assert_eq!(grove_entry_taken(&mut jobs, key, 2, false), Some(t1));
        assert_eq!(jobs.get(&key), Some(&(t1, true, 2)));
        grove_entry_done(&mut jobs, key, 2);
        assert!(jobs.is_empty());
    }

    /// chiacraft (masked parent): a parent with 1 of 4 children drawn draws only the other 3 quadrants, keeping
    /// that child; a child made later takes its quadrant once it has faded in, the parent drawing it meanwhile.
    #[test]
    fn masked_parent_draws_only_the_quadrants_its_children_leave() {
        use crate::gpu_layout::lod_draw as d;
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        lod.masked_force = true;
        let parent = TileKey { level: 3, x: -1, z: 0 };
        let children = parent.children();
        let needed: FxHashSet<_> = [parent].into_iter().chain(children).collect();
        // Last frame child 2 was drawn (the parent was not); its three siblings aren't made.
        lod.ready
            .extend([parent, children[2]].into_iter().map(|k| (k, ReadyTile::default())));
        lod.frontier = [children[2]].into_iter().collect();
        let mut shown = Vec::new();
        assert!(lod.cover(parent, &needed, &mut shown));
        assert_eq!(shown, [children[2]]);
        let pass = std::mem::take(lod.mask_pass.get_mut().unwrap());
        assert_eq!(pass.get(&parent), Some(&0b0100));
        let t0 = Instant::now();
        lod.masked_update(pass, t0);
        let mut out = Vec::new();
        lod.draw_masked(t0 + Duration::from_secs(10), &mut out);
        assert_eq!(out, [(parent, 0b1011, 2.0)]);
        // The shader's word: masked, quadrants 0, 1 and 3 drawn, at the parent's level, no morph slot read.
        let data = crate::gpu_layout::lod_masked_data(parent.level, 2.0, 0b1011) as u32;
        assert_eq!(data >> d::MASKED_SHIFT, 1);
        assert_eq!((data >> d::QUADS_SHIFT) & d::QUADS_MASK, 0b1011);
        assert_eq!((data >> d::MASK_LEVEL_SHIFT) & d::MASK_LEVEL_MASK, 3);
        assert_eq!(data & d::FADE_MASK, d::FADE_MASK);
        // The quadrant of a point, as `lod_quad_cut` takes it: child 2 is x low, z high.
        let half = (CELLS << parent.level) / 2;
        let o = parent.origin();
        let quad = |x: i32, z: i32| (x.div_euclid(half) & 1) + 2 * (z.div_euclid(half) & 1);
        assert_eq!(quad(o.x + 1, o.y + half + 1), 2);
        assert_eq!(children[2].origin(), IVec2::new(o.x, o.y + half));

        // Child 0 made: it is shown and takes quadrant 0, which the parent draws till it has faded in.
        lod.ready.insert(children[0], ReadyTile::default());
        shown.clear();
        assert!(lod.cover(parent, &needed, &mut shown));
        assert_eq!(shown, [children[0], children[2]]);
        let pass = std::mem::take(lod.mask_pass.get_mut().unwrap());
        assert_eq!(pass.get(&parent), Some(&0b0101));
        let t1 = t0 + Duration::from_secs(20);
        lod.frontier = shown.iter().copied().collect();
        lod.masked_update(pass, t1);
        out.clear();
        lod.draw_masked(t1, &mut out);
        // (M2) The held quadrant is drawn on its own, dithering out as child 0's first fade's complement.
        assert_eq!(out.len(), 2);
        assert_eq!((out[0].0, out[0].1), (parent, 0b0001));
        assert!(out[0].2 < -0.98 && out[0].2 > -1.0, "held quadrant fade {}", out[0].2);
        assert_eq!(out[1], (parent, 0b1010, 2.0));
        out.clear();
        lod.draw_masked(t1 + first_fade_len() / 2, &mut out);
        assert!((out[0].2 + 0.5).abs() < 0.05, "half way through the hold: {}", out[0].2);
        out.clear();
        lod.draw_masked(t1 + Duration::from_secs(1), &mut out);
        assert_eq!(out, [(parent, 0b1010, 2.0)]);

        // Not masked again (all four children drawn): it fades out, then is let go of.
        lod.ready
            .extend([children[1], children[3]].into_iter().map(|k| (k, ReadyTile::default())));
        shown.clear();
        assert!(lod.cover(parent, &needed, &mut shown));
        assert_eq!(shown, children);
        let pass = std::mem::take(lod.mask_pass.get_mut().unwrap());
        assert!(pass.is_empty());
        let t2 = t1 + Duration::from_secs(2);
        lod.masked_update(pass, t2);
        out.clear();
        lod.draw_masked(t2 + Duration::from_secs(10), &mut out);
        assert!(out.is_empty());
        assert!(lod.masked.is_empty());
    }

    /// chiacraft (masked parent, LOD review A1): a child drawn only in part leaves its quadrant to the parent, its
    /// tiles kept; a child that is itself masked parent draws all of its quadrant, which stays the children's.
    #[test]
    fn masked_parent_draws_over_a_child_drawn_in_part() {
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        lod.masked_force = true;
        let parent = TileKey { level: 3, x: -1, z: 0 };
        let children = parent.children();
        let grand = children[1].children();
        let needed: FxHashSet<_> = [parent]
            .into_iter()
            .chain(children)
            .chain(grand)
            .collect();
        // Child 1 isn't made; one of its children was drawn last frame (a group kept as drawn under it, holes and all).
        lod.ready
            .extend([parent, grand[0]].into_iter().map(|k| (k, ReadyTile::default())));
        lod.frontier = [grand[0]].into_iter().collect();
        let mut shown = Vec::new();
        assert!(lod.cover(parent, &needed, &mut shown));
        assert_eq!(shown, [grand[0]]);
        let pass = std::mem::take(lod.mask_pass.get_mut().unwrap());
        // No quadrant is the children's: the parent draws all four, child 1's tile kept over it.
        assert_eq!(pass.get(&parent), Some(&0));

        // Child 1 made: it is masked over the three of its quadrants its child doesn't draw, so its quadrant is whole.
        lod.ready.insert(children[1], ReadyTile::default());
        shown.clear();
        assert!(lod.cover(parent, &needed, &mut shown));
        assert_eq!(shown, [grand[0]]);
        let pass = std::mem::take(lod.mask_pass.get_mut().unwrap());
        assert_eq!(pass.get(&children[1]), Some(&0b0001));
        assert_eq!(pass.get(&parent), Some(&0b0010));
    }

    #[test]
    fn coverage_waits_for_complete_children() {
        let mut lod = Lod::new(unbounded().0, PathBuf::new(), None);
        let parent = TileKey { level: 3, x: -1, z: 0 };
        let children = parent.children();
        let needed = [parent].into_iter().chain(children).collect();
        lod.ready.extend(
            [parent, children[0]]
                .into_iter()
                .map(|k| (k, ReadyTile::default())),
        );
        let mut shown = Vec::new();
        lod.cover(parent, &needed, &mut shown);
        assert_eq!(shown, [parent]);
        lod.ready
            .extend(children.into_iter().map(|k| (k, ReadyTile::default())));
        shown.clear();
        lod.cover(parent, &needed, &mut shown);
        assert_eq!(shown, children);
        lod.ready.remove(&parent);
        shown.clear();
        lod.cover(parent, &[parent].into_iter().collect(), &mut shown);
        assert_eq!(shown, children);

        let fine: FxHashSet<_> = children.into_iter().flat_map(TileKey::children).collect();
        lod.ready.clear();
        lod.ready.insert(parent, ReadyTile::default());
        lod.ready
            .extend(fine.iter().map(|&key| (key, ReadyTile::default())));
        shown.clear();
        lod.cover(parent, &needed.union(&fine).copied().collect(), &mut shown);
        assert_eq!(shown.into_iter().collect::<FxHashSet<_>>(), fine);
        let coarse: FxHashSet<_> = [parent].into_iter().collect();
        lod.frontier = coarse.clone();
        let start = Instant::now();
        lod.change_frontier(fine.clone(), start);
        let middle = start + LOD_FADE / 4;
        let draw = |lod: &Lod, now| {
            let mut out = Vec::new();
            lod.draw_frontier(now, &mut out);
            assert_eq!(out.len(), fine.len() + 1);
            out.into_iter().collect::<FxHashMap<_, _>>()
        };
        let before = draw(&lod, middle);
        assert_eq!(before[&parent], -0.75);
        assert!(fine.iter().all(|k| before[k] == 0.25));
        lod.change_frontier(coarse, middle);
        assert_eq!(draw(&lod, middle), before);

        // chiacraft (lod-coarsen, 12-07, `core:lod_coarsen_fade`): finer tiles covering only part
        // of the coarser one that takes over still fade out over it (ftc10's horizon trees).
        let part: FxHashSet<_> = children.into_iter().skip(1).collect();
        // The real pick sets max_level from the view before changing frontier.
        // With the constructor's level 1, the ancestor walk misses our L3 parent.
        lod.max_level = parent.level;
        lod.transitions.clear();
        lod.frontier = part.clone();
        lod.ready.extend(part.iter().map(|&k| (k, ReadyTile::default())));
        lod.change_frontier([parent].into_iter().collect(), start);
        // Coarsening reverses refinement. At a quarter of the fade, the
        // parent covers a quarter of the pixels and the fine tiles three quarters.
        // world.wgsl::lod_fade_visible compares these complementary thresholds.
        for quarter in 1..4 {
            let mut out = Vec::new();
            lod.draw_frontier(start + (LOD_FADE / 4) * quarter, &mut out);
            let out: FxHashMap<_, _> = out.into_iter().collect();
            let progress = quarter as f32 / 4.0;
            assert_eq!(out.len(), part.len() + 1);
            assert_eq!(out[&parent], -progress);
            assert!(part.iter().all(|k| out[k] == 1.0 - progress));
        }
    }

    #[test]
    fn saved_tile_inputs_follow_the_sampling_border() {
        // chiacraft: the border rule holds for levels 0 and 1; coarser tiles read only their
        // samples' columns (bbda9c2df), checked after.
        let key = TileKey { level: 1, x: -1, z: 1 };
        let (o, size, b) = (key.origin(), key.size(), sample_margin(1, 1));
        let (lo, hi) = (o - IVec2::splat(b), o + IVec2::splat(size + b - 1));
        let mut saved = SavedColumns::default();
        let col = |x, z, light| LodColumn {
            x,
            z,
            y: 40,
            top: 1,
            under: 2,
            light,
            spans: Vec::new(),
            removed_scatter: Vec::new(),
            plant: 0,
            water: 0,
            water_y: 0,
        };
        let inside = [(lo.x, lo.y), (hi.x, hi.y), (lo.x + 5, hi.y)];
        let outside = [(lo.x - 1, lo.y), (hi.x + 1, hi.y), (lo.x, hi.y + 1)];
        for (x, z) in inside.into_iter().chain(outside) {
            saved.set([(IVec2::new(x, z), Some(&col(x, z, 0)))]);
        }
        let (cols, id) = tile_columns(key, Some(&saved), 1, None);
        assert_eq!(cols.len(), 3);
        for p in inside {
            assert!(cols.contains_key(&IVec2::new(p.0, p.1)));
        }
        saved.set([(IVec2::new(hi.x + 1, hi.y), None)]);
        assert_eq!(id, tile_columns(key, Some(&saved), 1, None).1);
        saved.set([(IVec2::new(hi.x, hi.y), Some(&col(hi.x, hi.y, 10)))]);
        assert_ne!(id, tile_columns(key, Some(&saved), 1, None).1);

        // A coarse tile: the column at a sample, not one beside it.
        let coarse = TileKey { level: 2, x: -1, z: 1 };
        let step = 1 << coarse.level;
        let at = coarse.origin() + IVec2::splat(-BORDER * step + step / 2);
        let mut saved = SavedColumns::default();
        for p in [at, at + IVec2::new(1, 0)] {
            saved.set([(p, Some(&col(p.x, p.y, 0)))]);
        }
        let (cols, _) = tile_columns(coarse, Some(&saved), 1, None);
        assert_eq!(cols.keys().copied().collect::<Vec<_>>(), vec![at]);
    }

    #[test]
    fn scaled_faces_preserve_sub_block_bounds() {
        for level in [0, 1, 5, 6, 10, 19, MAX_LEVEL] {
            let key = TileKey { level, x: -1, z: 1 };
            let scale = key.scale();
            let width = key.size();
            let r = quad(3, 0, 80, 0, (width, 1, width), 9, 3, 2, 255, 0, scale);
            assert_eq!(r[3] & lod_face::POS_MASK, (width / scale - 1) as u32);
            let at = width - 1;
            let r = quad(3, at, 80, at, (1, 1, 1), 9, 3, 2, 255, 0, scale);
            assert_eq!(r[0] & lod_face::POS_MASK, (at / scale) as u32);
            assert_eq!((r[0] >> lod_face::DIR_SHIFT) & face::DIR_MASK, 3);
            let (min, max) = scaled_edges(at, at, scale, [0, 3, 0], [16, 13, 16]);
            assert!(max[0] > min[0] && max[2] > min[2]);
            let r = lod_box(r, min, max, false);
            assert_eq!((r[0] >> lod_face::EXTRUDE_SHIFT) & 1, 0);
            assert_eq!((r[2] >> lod_face::HALF_SHIFT) & lod_face::EDGE_MASK, 3);
        }
    }
}
