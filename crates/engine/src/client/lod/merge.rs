//! chiacraft: saved columns merged per level, so a coarse tile's cell stands for every saved
//! column in it, not only the one at its middle (`tile_columns`, `core:lod_merge`).
//!
//! Upstream took, at levels 2 and up, the one saved column at each cell's middle and drew its
//! spans one block wide: a castle 300 blocks off came out as posts where the middles happened to
//! fall on a wall, and a far forest as the trunks the middles hit (lod-ab, 11-27, hills pose).
//! A cell of level L is made from its four of level L - 1, as Distant Horizons and Voxy do
//! (read for the method, our own code): the parts of the height where any of them has a block
//! are kept, each part taking the block most of the four have there with air never winning, so a
//! one-block wall or a canopy stays solid however far it is. Over `MAX_SPANS` a column closes
//! its smallest gaps. Cells are made when a tile first asks and kept, and those over a changed
//! column are made again. The cell keeps its middle column's ground: only what stands on it is
//! merged.
//!
//! chiacraft (lod-ab step 2, `core:lod_crowns`): trees. Each merged span also keeps what share of
//! its cell's area it covers (`Cover`), and the vote knows leaves and trunks: a slice with leaves
//! in it is leaves, a trunk under a crown goes, a lone trunk covering little of its cell goes,
//! and a crown covering little of its cell goes. From `FILL_LEVEL` (cells 8+ blocks wide) a crown
//! reaches down to the ground. Before, a one-block trunk counted whole at every level, so at
//! level 4 it stood 16 blocks wide (the imported world's bare brown pillars, fi1), and its crown
//! a flat slab beside it.

use std::sync::{Arc, Mutex};

use rustc_hash::FxHashMap;

use crate::server::lod_tops::{LodColumn, Span, brighter};

use super::SavedColumns;

/// Spans a merged column keeps (Distant Horizons' default keeps 4 to 6 at these levels, its
/// high setting 8 to 16).
const MAX_SPANS: usize = 8;

/// How much of a column's height a part must fill, its blocks' volumes summed over the parts
/// (a full block 1), to be kept: a wall one column in four stays, a torch, lantern or vine alone
/// does not stand for a whole cell (lu19: lanterns on a castle's walls as dark whole cells).
const MIN_FILL: f32 = 0.25;

/// chiacraft (lod-ab step 2): what share of its cell's area each span covers, 255 the whole
/// cell, per span of a merged column (level-0 columns: all of it).
pub(super) type Cover = [u8; MAX_SPANS];

/// A crown slice covering less of its cell than this goes (`core:lod_crowns`): the gaps between
/// crowns stay open. 1/16, so a lone 5-wide crown still stands in a 16-wide cell (25/256).
const CROWN_COVER: u16 = 255 / 16;

/// A trunk with no crown over it covering less of its cell than this goes (`core:lod_crowns`).
const LONE_TRUNK: u16 = 255 / 8;

/// From this level (cells 8 blocks wide) a crown reaches down to the ground, a mound from afar;
/// below it the crown sits at its own height, its trunk gone, and the ground shows between
/// crowns (the Manager, 12-03: level 2 at 500-700 blocks turned into hedges filled down).
const FILL_LEVEL: u32 = 3;

/// What a block is to the crowns rule.
const OTHER: u8 = 0;
const LEAVES: u8 = 1;
const TRUNK: u8 = 2;

/// chiacraft: per state, what share of its block it fills (`fills`) and whether it is leaves or
/// a trunk (`kinds`).
#[derive(Default)]
pub(super) struct Parts {
    pub fill: Vec<f32>,
    pub kind: Vec<u8>,
}

impl Parts {
    pub(super) fn new(c: &crate::content::Content) -> Self {
        Parts { fill: fills(c), kind: kinds(c) }
    }

    fn share(&self, b: u32) -> f32 {
        self.fill.get(b as usize).copied().unwrap_or(1.0)
    }

    fn kind(&self, b: u32) -> u8 {
        self.kind.get(b as usize).copied().unwrap_or(OTHER)
    }
}

/// Each state's kind: leaves (tagged `leaves` or named `_leaves`), a trunk (as the server's far
/// ground has it, `lod_tops::trunk`) or other.
fn kinds(c: &crate::content::Content) -> Vec<u8> {
    let leaves = c.components.id("leaves");
    (0..c.states.len() as u32)
        .map(|s| {
            if leaves.is_some_and(|tag| c.components.has(crate::components::BLOCK, s, tag)) || c.block_of(s).name.ends_with("_leaves") {
                LEAVES
            } else if crate::server::lod_tops::trunk(c, s) {
                TRUNK
            } else {
                OTHER
            }
        })
        .collect()
}

/// chiacraft (lod-ab step 2): `core:lod_crowns`, on unless set off (0: trees merged as any block).
pub(super) fn crowns_on() -> bool {
    crate::config::try_by_name("core:lod_crowns").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// What share of its block each state fills, from its model's boxes (flat ones none): its volume,
/// or what it covers seen from the side if more. A far cell is seen from the side, and a fence
/// post or a pane covers far more of that than it fills (lu27: a ship's rails and a pier's posts
/// voted out). A lantern or a torch still doesn't reach `MIN_FILL` alone.
pub(super) fn fills(c: &crate::content::Content) -> Vec<f32> {
    c.states
        .iter()
        .map(|st| {
            let boxes = || {
                st.boxes
                    .iter()
                    .filter(|b| !b.flat)
                    .map(|b| [0, 1, 2].map(|a| (b.max[a] - b.min[a]).clamp(0.0, 1.0)))
            };
            let volume: f32 = boxes().map(|[x, y, z]| x * y * z).sum();
            let side: f32 = boxes().map(|[x, y, z]| (y * z).max(x * y)).sum();
            volume.max(side).min(1.0)
        })
        .collect()
}

/// Levels from which cells are kept: a level-1 cell is four columns, quicker made again than kept
/// (kept, it alone held a quarter of the saved columns' memory again: lu17, +4.8 GB on 208k).
const KEPT: u32 = 2;

/// Levels from which a cell with no saved column is kept as such. Below it an empty cell is found
/// again from the saved columns (a row lookup per block of its side), not kept: kept, the empty
/// cells all around an imported world were most of the merge's memory (lu29: 29M slots, 4.4M of
/// them with a column, 1.4 GB).
const EMPTY_KEPT: u32 = 9;

/// Whether any column of the cell `cx`, `cz` of `level` is saved.
fn any_saved(saved: &SavedColumns, level: u32, cx: i32, cz: i32) -> bool {
    let s = 1 << level;
    saved.any_in(cx * s, cz * s, s, s)
}

enum Entry {
    /// Made from the columns as they were then, with what each span covers, and (rf1) the columns
    /// version it was made at (`core:lod_merge_versions`: made again once a block under it changed later).
    Made(Option<Arc<LodColumn>>, Cover, u64),
    /// A column under it changed at this version: made again by a job that saw it.
    Stale(u64),
}

/// Locks the cells are split over, so tiles made at once on every core seldom wait.
const SHARDS: usize = 64;

type Cells = FxHashMap<(i32, i32), Entry>;
type Shard = Mutex<Cells>;

/// The merged cells of every level, kept between tiles.
pub(super) struct Merged {
    cells: Box<[Shard; SHARDS]>,
    /// chiacraft (rf1, 12-11, `core:lod_merge_versions`, set by `Lod` each frame): a cell is stale when a
    /// store block under it changed after it was made (`ColumnStore::changed_at`), so a change marks no
    /// cell (`forget`, `forget_area` unused). Before, every change wrote a `Stale` entry into the shards
    /// for every cell over it, on the frame: ~7M of them over an imported world's intake, the shards'
    /// growth (a ~10 MB rehash each) in 25-32 ms frames (tfallCAPn1 186-205 s); and `forget_area` missed
    /// the crown cells (`CROWNS_BIT`), which kept a crowns cell over a later slice as it was.
    versions: std::sync::atomic::AtomicBool,
}

impl Default for Merged {
    fn default() -> Self {
        Merged { cells: Box::new(std::array::from_fn(|_| Mutex::default())), versions: std::sync::atomic::AtomicBool::new(false) }
    }
}

/// chiacraft (rf1, `core:lod_merge_versions`): whether a store block under the cell `cx`, `cz` of `level`
/// changed after version `at` (a cell of level 7 or less lies over at most 2 x 2 blocks).
fn changed_after(saved: &SavedColumns, level: u32, cx: i32, cz: i32, at: u64) -> bool {
    let side = crate::server::lod_store::BLOCK_SIDE;
    let (x0, z0) = (cx << level, cz << level);
    let (x1, z1) = (((cx + 1) << level) - 1, ((cz + 1) << level) - 1);
    for bz in blocks_over(z0, z1, side) {
        for bx in blocks_over(x0, x1, side) {
            if saved.changed_at(glam::IVec2::new(bx, bz)) > at {
                return true;
            }
        }
    }
    false
}

fn blocks_over(a: i32, b: i32, side: i32) -> std::ops::RangeInclusive<i32> {
    a.div_euclid(side)..=b.div_euclid(side)
}

// For a fixed (x,z) the 32 possible shifts and two crown modes permute the
// 64 shards. Thus a shard only needs to store (x,z), saving eight bytes per
// bucket including alignment. Never truncate coordinates or world versions.
fn shard(cells: &[Shard; SHARDS], key: (u32, i32, i32)) -> std::sync::MutexGuard<'_, Cells> {
    const _: () = assert!(SHARDS == 64 && CROWNS_BIT >= 5);
    let (l, x, z) = key;
    let layer = (l & 31) | ((l >> CROWNS_BIT) << 5);
    debug_assert_eq!(l & !(31 | (1 << CROWNS_BIT)), 0);
    let h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (z as u32).wrapping_mul(0x85EB_CA77);
    cells[((h >> 26) ^ layer) as usize].lock().unwrap()
}

impl Merged {
    /// chiacraft (lod-ab diagnostic): cells kept, those with a column, their spans, and about
    /// how many bytes all that holds.
    pub(super) fn stats(&self) -> (usize, usize, usize, usize) {
        let (mut cells, mut columns, mut spans, mut scatter) = (0, 0, 0, 0);
        for shard in self.cells.iter() {
            let shard = shard.lock().unwrap();
            cells += shard.capacity();
            for entry in shard.values() {
                if let Entry::Made(Some(col), _, _) = entry {
                    columns += 1;
                    spans += col.spans.capacity();
                    scatter += col.removed_scatter.capacity();
                }
            }
        }
        let entry = size_of::<((i32, i32), Entry)>() + 1;
        let bytes = cells * entry + columns * (size_of::<LodColumn>() + 16) + spans * size_of::<Span>() + scatter * 4;
        (cells, columns, spans, bytes)
    }

    /// chiacraft (rf1): `core:lod_merge_versions` as it is now (`Lod`, each frame).
    pub(super) fn set_versions(&self, on: bool) {
        self.versions.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// chiacraft (rf1): whether cells go stale by their blocks' versions (no per-cell marks).
    pub(super) fn versions(&self) -> bool {
        self.versions.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Everything again (a new dimension or a whole new set of columns).
    pub(super) fn clear(&self) {
        // chiacraft (v64-speed): taken out under the locks and freed on a thread of its own: at
        // view 64 the cells held ~1 GB (7 million, 12 million spans) and freeing them stalled
        // the frame thread 842 ms.
        let old: Vec<_> = self
            .cells
            .iter()
            .map(|cells| std::mem::take(&mut *cells.lock().unwrap()))
            .collect();
        if old.iter().map(|m| m.len()).sum::<usize>() > 4096 {
            std::thread::spawn(move || drop(old));
        }
    }

    /// chiacraft (v64-speed): the columns in `lo..=hi` changed at `version`: every cell over them
    /// is made again (`forget` for an area, a few hundred cells for a store block).
    pub(super) fn forget_area(&self, lo: glam::IVec2, hi: glam::IVec2, version: u64, max_level: u32) {
        for level in KEPT..=max_level {
            for cz in (lo.y >> level)..=(hi.y >> level) {
                for cx in (lo.x >> level)..=(hi.x >> level) {
                    let key = (level, cx, cz);
                    shard(&self.cells, key).insert((key.1, key.2), Entry::Stale(version));
                }
            }
        }
    }

    /// The column at `x`, `z` changed at `version`: every cell over it is made again.
    pub(super) fn forget(&self, x: i32, z: i32, version: u64, max_level: u32) {
        for level in KEPT..=max_level {
            for crowns in [false, true] {
                let key = (level | u32::from(crowns) << CROWNS_BIT, x >> level, z >> level);
                shard(&self.cells, key).insert((key.1, key.2), Entry::Stale(version));
            }
        }
    }

    /// The cell `cx`, `cz` of `level` (cells of 2^level blocks) from `saved` at `version`, with
    /// trees merged as `crowns` says (`core:lod_crowns`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn get(
        &self,
        saved: &SavedColumns,
        parts: &Parts,
        version: u64,
        level: u32,
        cx: i32,
        cz: i32,
        crowns: bool,
    ) -> Option<Arc<LodColumn>> {
        self.cell(saved, parts, version, level, cx, cz, crowns)
            .map(|(col, _)| col)
    }

    /// `get` with what each span covers (none: a saved column, all of it).
    #[allow(clippy::too_many_arguments)]
    fn cell(
        &self,
        saved: &SavedColumns,
        parts: &Parts,
        version: u64,
        level: u32,
        cx: i32,
        cz: i32,
        crowns: bool,
    ) -> Option<(Arc<LodColumn>, Option<Cover>)> {
        // tile-key: skip (no tile's words change: the same cells, kept memory; `build.rs` `code_lines`)
        if crate::reuse::on() {
            return self.cell_reuse(saved, parts, version, level, cx, cz, crowns);
        }
        // tile-key: end skip
        if level == 0 {
            return saved.get(cx, cz).map(|c| (Arc::new(c), None));
        }
        // Cells made with and without the crowns rule are kept apart: a job still running with
        // the setting's old value never leaves its cells for the new one.
        let key = (level | u32::from(crowns) << CROWNS_BIT, cx, cz);
        let versions = self.versions();
        if level >= KEPT {
            let kept = match shard(&self.cells, key).get(&(key.1, key.2)) {
                Some(Entry::Made(col, cover, at)) => Some((col.clone(), *cover, *at)),
                _ => None,
            };
            // chiacraft (rf1, `core:lod_merge_versions`): a cell made before a block under it changed is made again.
            if let Some((col, cover, at)) = kept
                && !(versions && changed_after(saved, level, cx, cz, at))
            {
                return col.map(|c| (c, Some(cover)));
            }
        }
        if level < EMPTY_KEPT && !any_saved(saved, level, cx, cz) {
            return None;
        }
        let mut middle = None;
        let mut children: Vec<Arc<LodColumn>> = Vec::with_capacity(4);
        let mut covers: Vec<Option<Cover>> = Vec::with_capacity(4);
        for k in 0..4 {
            if let Some((child, cover)) = self.cell(saved, parts, version, level - 1, cx * 2 + (k & 1), cz * 2 + (k >> 1), crowns) {
                if k == 3 {
                    middle = Some(children.len());
                }
                children.push(child);
                covers.push(cover);
            }
        }
        let s = 1 << level;
        let made = (!children.is_empty()).then(|| {
            let (col, cover) = merge_cells(&children, &covers, middle, parts, level, crowns, cx * s + s / 2, cz * s + s / 2);
            (Arc::new(col), cover)
        });
        if level < KEPT || made.is_none() && level < EMPTY_KEPT {
            return made.map(|(c, cover)| (c, Some(cover)));
        }
        let mut cells = shard(&self.cells, key);
        match cells.get(&(key.1, key.2)) {
            // Changed after this job's columns were taken: left for a job that has the change.
            Some(Entry::Stale(v)) if *v > version => {}
            // chiacraft (rf1): one made from later columns stays.
            Some(Entry::Made(_, _, at)) if versions && *at > version => {}
            _ => {
                let (col, cover) = made
                    .clone()
                    .map_or((None, [0; MAX_SPANS]), |(c, cover)| (Some(c), cover));
                cells.insert((key.1, key.2), Entry::Made(col, cover, version));
            }
        }
        made.map(|(c, cover)| (c, Some(cover)))
    }
}

/// The bit of a kept cell's level that says it was made with `core:lod_crowns`.
const CROWNS_BIT: u32 = 8;

/// One column for the cell at `x`, `z` from those of its parts that are saved; `middle` is the
/// part at the cell's middle, whose ground the cell keeps. Trees merged as any block (the merge
/// before `core:lod_crowns`), for the tests.
#[cfg(test)]
pub(super) fn merge(children: &[Arc<LodColumn>], middle: Option<usize>, fill: &[f32], x: i32, z: i32) -> LodColumn {
    let parts = Parts { fill: fill.to_vec(), kind: Vec::new() };
    merge_cells(children, &vec![None; children.len()], middle, &parts, 1, false, x, z).0
}

/// One column for the cell of `level` at `x`, `z` from those of its parts that are saved, each
/// with what its spans cover (`covers`, none: all); `middle` is the part at the cell's middle,
/// whose ground the cell keeps. With `crowns`, trees as `core:lod_crowns` has them.
#[allow(clippy::too_many_arguments)]
fn merge_cells(
    children: &[Arc<LodColumn>],
    covers: &[Option<Cover>],
    middle: Option<usize>,
    parts: &Parts,
    level: u32,
    crowns: bool,
    x: i32,
    z: i32,
) -> (LodColumn, Cover) {
    // The ground: the middle column's, as the one-column draw has it, so the land's height and
    // its top block stay as they were (the highest part's raised whole cells into steps and
    // stood them over the blocks near the player: lu17). Only the builds on it are merged.
    let ground = middle
        .map(|i| &children[i])
        .filter(|c| c.top != 0)
        .or_else(|| children.iter().filter(|c| c.top != 0).max_by_key(|c| c.y));
    // chiacraft (farwater-beds, 12-06): the ground's water (an imported lake over its bed) with it.
    let (y, top, under, light, plant, water, water_y) = match ground {
        Some(g) => (g.y, g.top, g.under, g.light, g.plant, g.water, g.water_y),
        None => (0, 0, 0, children[0].light, 0, 0, 0),
    };
    // chiacraft (far-cover): the ground's plant is laid on the merged cell's top (`top_y`), so only
    // where that top is the block it grew on (a slope's higher grass, not a neighbour's crown: hv65,
    // dropping it wherever a part rose over it lost most of a terraced hill's).
    let top_block = |c: &LodColumn| {
        c.spans
            .iter()
            .filter(|s| s.top > c.y)
            .max_by_key(|s| s.top)
            .map_or(c.top, |s| s.block)
    };
    let plant = match (ground, children.iter().max_by_key(|c| c.top_y())) {
        (Some(g), Some(high)) if plant != 0 && top_block(high) != top_block(g) => crate::server::lod_tops::NO_PLANT,
        _ => plant,
    };
    // Bare ground (most cells): nothing to merge, nothing to allocate.
    if children
        .iter()
        .all(|c| c.spans.is_empty() && c.removed_scatter.is_empty())
    {
        return (
            LodColumn { x, z, y, top, under, light, spans: Vec::new(), removed_scatter: Vec::new(), plant, water, water_y },
            [0; MAX_SPANS],
        );
    }
    // Every height where a part's span starts or ends cuts the column; with a ground, only what
    // stands over it is kept.
    let mut cuts: Vec<i32> = children
        .iter()
        .flat_map(|c| c.spans.iter().flat_map(|s| [s.bottom, s.top + 1]))
        .filter(|&v| top == 0 || v > y)
        .collect();
    if top != 0
        && children
            .iter()
            .any(|c| c.spans.iter().any(|s| s.bottom <= y && s.top > y))
    {
        cuts.push(y + 1);
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut spans: Vec<Span> = Vec::new();
    // What share of the cell each span covers, 255 all of it.
    let mut cover: Vec<u16> = Vec::new();
    for w in cuts.windows(2) {
        let (lo, hi) = (w[0], w[1] - 1);
        let mut here = [Span { bottom: 0, top: 0, block: 0, light: 0 }; 4];
        let mut covered = [0u16; 4];
        let mut n = 0;
        for (k, c) in children.iter().enumerate() {
            if let Some(i) = c
                .spans
                .iter()
                .position(|s| s.bottom <= lo && s.top >= lo && s.block != 0)
            {
                here[n] = c.spans[i];
                covered[n] = covers[k].map_or(255, |cv| u16::from(cv[i.min(MAX_SPANS - 1)]));
                n += 1;
            }
        }
        let (here, covered) = (&here[..n], &covered[..n]);
        let share = |b: u32| parts.share(b);
        if here.iter().map(|s| share(s.block)).sum::<f32>() < MIN_FILL {
            continue;
        }
        let Some(mut block) = vote(here.iter().map(|s| s.block), share) else { continue };
        if crowns {
            // A crown hides the trunk in it: a slice with leaves in it is leaves.
            if parts.kind(block) == TRUNK
                && let Some(leaf) = here.iter().find(|s| parts.kind(s.block) == LEAVES)
            {
                block = leaf.block;
            }
        }
        // What it covers: the parts of its kind (any leaves for leaves, any trunk for a trunk),
        // a quarter of the cell each.
        let kind = parts.kind(block);
        let same = |b: u32| if crowns && kind != OTHER { parts.kind(b) == kind } else { b == block };
        let covers_here: u16 = here
            .iter()
            .zip(covered)
            .filter(|(s, _)| same(s.block))
            .map(|(_, &c)| c)
            .sum::<u16>()
            / 4;
        if crowns && kind == LEAVES && covers_here < CROWN_COVER {
            continue;
        }
        // The brightest of the parts that have it: a cell shows its outside, and an inside part's
        // dark light on a whole cell's face drew a castle's walls in dark patches (lu17).
        let light = here
            .iter()
            .filter(|s| s.block == block)
            .fold(0, |l, s| brighter(l, s.light));
        match spans.last_mut() {
            Some(last) if last.top + 1 == lo && last.block == block && last.light == light => {
                last.top = hi;
                let c = cover.last_mut().unwrap();
                *c = (*c).max(covers_here);
            }
            _ => {
                spans.push(Span { bottom: lo, top: hi, block, light });
                cover.push(covers_here);
            }
        }
    }
    if crowns {
        crown(&mut spans, &mut cover, parts, level, (top != 0).then_some(y));
    }
    // Too many: the smallest gap between two closes, the upper one's block standing for both.
    while spans.len() > MAX_SPANS {
        let i = (0..spans.len() - 1)
            .min_by_key(|&i| (spans[i + 1].bottom - spans[i].top, spans[i].top - spans[i].bottom))
            .unwrap_or(0);
        let upper = spans.remove(i + 1);
        spans[i] = Span { bottom: spans[i].bottom, ..upper };
        let c = cover.remove(i + 1);
        cover[i] = cover[i].max(c);
    }
    let mut removed_scatter: Vec<u32> = children
        .iter()
        .flat_map(|c| c.removed_scatter.iter().copied())
        .collect();
    removed_scatter.sort_unstable();
    removed_scatter.dedup();
    let mut kept = [0u8; MAX_SPANS];
    for (k, c) in cover.iter().enumerate() {
        kept[k] = (*c).min(255) as u8;
    }
    (LodColumn { x, z, y, top, under, light, spans, removed_scatter, plant, water, water_y }, kept)
}

/// chiacraft (lod-ab step 2, `core:lod_crowns`): a merged column's trees. A trunk with a crown
/// over it goes; one with none goes if it covers under `LONE_TRUNK` of the cell. From
/// `FILL_LEVEL`, the lowest crown reaches down to what stands under it, or to the `ground`.
fn crown(spans: &mut Vec<Span>, cover: &mut Vec<u16>, parts: &Parts, level: u32, ground: Option<i32>) {
    let mut k = 0;
    while k < spans.len() {
        let trunk = parts.kind(spans[k].block) == TRUNK;
        let under_crown = spans[k + 1..].iter().any(|s| parts.kind(s.block) == LEAVES);
        if trunk && (under_crown || cover[k] < LONE_TRUNK) {
            spans.remove(k);
            cover.remove(k);
        } else {
            k += 1;
        }
    }
    if level < FILL_LEVEL {
        return;
    }
    let Some(f) = spans.iter().position(|s| parts.kind(s.block) == LEAVES) else { return };
    let floor = if f > 0 { spans[f - 1].top } else { ground.unwrap_or(spans[f].bottom - 1) };
    spans[f].bottom = spans[f].bottom.min(floor + 1);
}

/// The block that fills most of them (each part counted by how much of its block it fills, so a
/// vine or torch loses to the leaves or wall beside it), the first of them on a tie; none if all
/// are air.
fn vote(blocks: impl Iterator<Item = u32>, share: impl Fn(u32) -> f32) -> Option<u32> {
    let mut counts: Vec<(u32, f32)> = Vec::with_capacity(4);
    for b in blocks.filter(|&b| b != 0) {
        match counts.iter_mut().find(|(k, _)| *k == b) {
            Some((_, n)) => *n += share(b),
            None => counts.push((b, share(b))),
        }
    }
    let mut best: Option<(u32, f32)> = None;
    for &(b, n) in &counts {
        if best.is_none_or(|(_, m)| n > m) {
            best = Some((b, n));
        }
    }
    best.map(|(b, _)| b)
}

// tile-key: skip (no tile's words change: `cell` and `merge_cells` into kept memory; `build.rs` `code_lines`)
// chiacraft (rf2, 12-11, `core:alloc_reuse`): `Merged::cell` without its small allocations. RF9's
// churn probe: a quarter of the bytes freed in 20x flight were this, ~50 small things made and freed
// for each level-2 cell not kept (16 saved columns cloned into Arcs with new span lists, the level-1
// cells' children, covers, cuts, votes, spans and Arcs). Here the levels not kept (below `KEPT`) are
// read and merged into this thread's kept columns, their lists refilled in place; children and votes
// sit on the stack; an Arc (an exact copy) is made only for a cell kept or handed out. The cells are
// the same as `cell`'s (the test `cell_reuse_matches_cell`); this block is outside the tile key, so a
// change to the merge goes into both.

/// A cell's column: one kept in `cells` (shared), or one of this thread's kept columns.
enum Child {
    Kept(Arc<LodColumn>),
    Own(LodColumn),
}

impl Child {
    fn col(&self) -> &LodColumn {
        match self {
            Child::Kept(c) => c,
            Child::Own(c) => c,
        }
    }
}

/// This thread's kept columns and working lists.
#[derive(Default)]
struct Scratch {
    cols: Vec<LodColumn>,
    cuts: Vec<i32>,
    cover: Vec<u16>,
    bounds: [crate::reuse::Bound; 2],
}

/// Kept columns at most (the recursion holds four a level below `KEPT`, and the one it makes).
const SCRATCH_COLS: usize = 32;
/// A kept column's lists past this are let go (a saved column's spans are a few; merged, 8).
const SCRATCH_SPANS: usize = 64;

thread_local! {
    static SCRATCH: std::cell::RefCell<Scratch> = std::cell::RefCell::new(Scratch::default());
}

fn scratch_col() -> LodColumn {
    SCRATCH
        .with(|s| s.try_borrow_mut().ok().and_then(|mut s| s.cols.pop()))
        .unwrap_or_else(|| LodColumn {
            x: 0,
            z: 0,
            y: 0,
            top: 0,
            under: 0,
            light: 0,
            spans: Vec::new(),
            removed_scatter: Vec::new(),
            plant: 0,
            water: 0,
            water_y: 0,
        })
}

fn give_back(child: Child) {
    if let Child::Own(mut c) = child {
        if c.spans.capacity() > SCRATCH_SPANS || c.removed_scatter.capacity() > SCRATCH_SPANS {
            return;
        }
        c.spans.clear();
        c.removed_scatter.clear();
        SCRATCH.with(|s| {
            if let Ok(mut s) = s.try_borrow_mut()
                && s.cols.len() < SCRATCH_COLS
            {
                s.cols.push(c);
            }
        });
    }
}

/// An exact copy for a cell kept or handed out (no room over its lists, as a new one would have).
fn exact(c: &LodColumn) -> Arc<LodColumn> {
    Arc::new(c.clone())
}

impl Merged {
    #[allow(clippy::too_many_arguments)]
    fn cell_reuse(
        &self,
        saved: &SavedColumns,
        parts: &Parts,
        version: u64,
        level: u32,
        cx: i32,
        cz: i32,
        crowns: bool,
    ) -> Option<(Arc<LodColumn>, Option<Cover>)> {
        let (child, cover) = self.cell_in(saved, parts, version, level, cx, cz, crowns)?;
        let col = match &child {
            Child::Kept(c) => c.clone(),
            Child::Own(c) => exact(c),
        };
        give_back(child);
        Some((col, cover))
    }

    #[allow(clippy::too_many_arguments)]
    fn cell_in(
        &self,
        saved: &SavedColumns,
        parts: &Parts,
        version: u64,
        level: u32,
        cx: i32,
        cz: i32,
        crowns: bool,
    ) -> Option<(Child, Option<Cover>)> {
        if level == 0 {
            let mut c = scratch_col();
            if saved.get_into(cx, cz, &mut c) {
                return Some((Child::Own(c), None));
            }
            give_back(Child::Own(c));
            return None;
        }
        let key = (level | u32::from(crowns) << CROWNS_BIT, cx, cz);
        let versions = self.versions();
        if level >= KEPT {
            let kept = match shard(&self.cells, key).get(&(key.1, key.2)) {
                Some(Entry::Made(col, cover, at)) => Some((col.clone(), *cover, *at)),
                _ => None,
            };
            // chiacraft (rf1, `core:lod_merge_versions`): a cell made before a block under it changed is made again.
            if let Some((col, cover, at)) = kept
                && !(versions && changed_after(saved, level, cx, cz, at))
            {
                return col.map(|c| (Child::Kept(c), Some(cover)));
            }
        }
        if level < EMPTY_KEPT && !any_saved(saved, level, cx, cz) {
            return None;
        }
        let mut middle = None;
        let mut children: [Option<Child>; 4] = [None, None, None, None];
        let mut covers: [Option<Cover>; 4] = [None; 4];
        let mut n = 0;
        for k in 0..4 {
            if let Some((child, cover)) = self.cell_in(saved, parts, version, level - 1, cx * 2 + (k & 1), cz * 2 + (k >> 1), crowns) {
                if k == 3 {
                    middle = Some(n);
                }
                children[n] = Some(child);
                covers[n] = cover;
                n += 1;
            }
        }
        let s = 1 << level;
        let made = (n > 0).then(|| -> Option<_> {
            let first = children[0].as_ref().map(Child::col)?;
            let refs: [&LodColumn; 4] = std::array::from_fn(|k| children[k].as_ref().map_or(first, Child::col));
            let mut out = scratch_col();
            let cover = merge_into(&refs[..n], &covers[..n], middle, parts, level, crowns, cx * s + s / 2, cz * s + s / 2, &mut out);
            Some((out, cover))
        })
        .flatten();
        for c in children.into_iter().flatten() {
            give_back(c);
        }
        if level < KEPT || made.is_none() && level < EMPTY_KEPT {
            return made.map(|(c, cover)| (Child::Own(c), Some(cover)));
        }
        let made = made.map(|(c, cover)| {
            let kept = exact(&c);
            give_back(Child::Own(c));
            (kept, cover)
        });
        let mut cells = shard(&self.cells, key);
        match cells.get(&(key.1, key.2)) {
            // Changed after this job's columns were taken: left for a job that has the change.
            Some(Entry::Stale(v)) if *v > version => {}
            // chiacraft (rf1): one made from later columns stays.
            Some(Entry::Made(_, _, at)) if versions && *at > version => {}
            _ => {
                let (col, cover) = made
                    .clone()
                    .map_or((None, [0; MAX_SPANS]), |(c, cover)| (Some(c), cover));
                cells.insert((key.1, key.2), Entry::Made(col, cover, version));
            }
        }
        made.map(|(c, cover)| (Child::Kept(c), Some(cover)))
    }
}

/// `merge_cells` into `out` (its lists refilled), with its working lists kept on this thread and
/// its votes on the stack: the same column and covers.
#[allow(clippy::too_many_arguments)]
fn merge_into(
    children: &[&LodColumn],
    covers: &[Option<Cover>],
    middle: Option<usize>,
    parts: &Parts,
    level: u32,
    crowns: bool,
    x: i32,
    z: i32,
    out: &mut LodColumn,
) -> Cover {
    let ground = middle
        .map(|i| children[i])
        .filter(|c| c.top != 0)
        .or_else(|| children.iter().copied().filter(|c| c.top != 0).max_by_key(|c| c.y));
    let (y, top, under, light, plant, water, water_y) = match ground {
        Some(g) => (g.y, g.top, g.under, g.light, g.plant, g.water, g.water_y),
        None => (0, 0, 0, children[0].light, 0, 0, 0),
    };
    let top_block = |c: &LodColumn| {
        c.spans
            .iter()
            .filter(|s| s.top > c.y)
            .max_by_key(|s| s.top)
            .map_or(c.top, |s| s.block)
    };
    let plant = match (ground, children.iter().max_by_key(|c| c.top_y())) {
        (Some(g), Some(high)) if plant != 0 && top_block(high) != top_block(g) => crate::server::lod_tops::NO_PLANT,
        _ => plant,
    };
    (out.x, out.z, out.y, out.top, out.under, out.light, out.plant, out.water, out.water_y) = (x, z, y, top, under, light, plant, water, water_y);
    out.spans.clear();
    out.removed_scatter.clear();
    if children
        .iter()
        .all(|c| c.spans.is_empty() && c.removed_scatter.is_empty())
    {
        return [0; MAX_SPANS];
    }
    let (mut cuts, mut cover, mut bounds) = SCRATCH
        .with(|s| {
            s.try_borrow_mut()
                .ok()
                .map(|mut s| (std::mem::take(&mut s.cuts), std::mem::take(&mut s.cover), s.bounds))
        })
        .unwrap_or_default();
    cuts.clear();
    cover.clear();
    cuts.extend(
        children
            .iter()
            .flat_map(|c| c.spans.iter().flat_map(|s| [s.bottom, s.top + 1]))
            .filter(|&v| top == 0 || v > y),
    );
    if top != 0
        && children
            .iter()
            .any(|c| c.spans.iter().any(|s| s.bottom <= y && s.top > y))
    {
        cuts.push(y + 1);
    }
    cuts.sort_unstable();
    cuts.dedup();
    let spans = &mut out.spans;
    for w in cuts.windows(2) {
        let (lo, hi) = (w[0], w[1] - 1);
        let mut here = [Span { bottom: 0, top: 0, block: 0, light: 0 }; 4];
        let mut covered = [0u16; 4];
        let mut n = 0;
        for (k, c) in children.iter().enumerate() {
            if let Some(i) = c
                .spans
                .iter()
                .position(|s| s.bottom <= lo && s.top >= lo && s.block != 0)
            {
                here[n] = c.spans[i];
                covered[n] = covers[k].map_or(255, |cv| u16::from(cv[i.min(MAX_SPANS - 1)]));
                n += 1;
            }
        }
        let (here, covered) = (&here[..n], &covered[..n]);
        let share = |b: u32| parts.share(b);
        if here.iter().map(|s| share(s.block)).sum::<f32>() < MIN_FILL {
            continue;
        }
        let Some(mut block) = vote_small(here.iter().map(|s| s.block), share) else { continue };
        if crowns
            && parts.kind(block) == TRUNK
            && let Some(leaf) = here.iter().find(|s| parts.kind(s.block) == LEAVES)
        {
            block = leaf.block;
        }
        let kind = parts.kind(block);
        let same = |b: u32| if crowns && kind != OTHER { parts.kind(b) == kind } else { b == block };
        let covers_here: u16 = here
            .iter()
            .zip(covered)
            .filter(|(s, _)| same(s.block))
            .map(|(_, &c)| c)
            .sum::<u16>()
            / 4;
        if crowns && kind == LEAVES && covers_here < CROWN_COVER {
            continue;
        }
        let light = here
            .iter()
            .filter(|s| s.block == block)
            .fold(0, |l, s| brighter(l, s.light));
        match spans.last_mut() {
            Some(last) if last.top + 1 == lo && last.block == block && last.light == light => {
                last.top = hi;
                let c = cover.last_mut().unwrap();
                *c = (*c).max(covers_here);
            }
            _ => {
                spans.push(Span { bottom: lo, top: hi, block, light });
                cover.push(covers_here);
            }
        }
    }
    if crowns {
        crown(spans, &mut cover, parts, level, (top != 0).then_some(y));
    }
    while spans.len() > MAX_SPANS {
        let i = (0..spans.len() - 1)
            .min_by_key(|&i| (spans[i + 1].bottom - spans[i].top, spans[i].top - spans[i].bottom))
            .unwrap_or(0);
        let upper = spans.remove(i + 1);
        spans[i] = Span { bottom: spans[i].bottom, ..upper };
        let c = cover.remove(i + 1);
        cover[i] = cover[i].max(c);
    }
    out.removed_scatter
        .extend(children.iter().flat_map(|c| c.removed_scatter.iter().copied()));
    out.removed_scatter.sort_unstable();
    out.removed_scatter.dedup();
    let mut kept = [0u8; MAX_SPANS];
    for (k, c) in cover.iter().enumerate() {
        kept[k] = (*c).min(255) as u8;
    }
    let (used_cuts, used_cover) = (cuts.len(), cover.len());
    let [bc, bv] = &mut bounds;
    bc.settle(&mut cuts, used_cuts);
    bv.settle(&mut cover, used_cover);
    SCRATCH.with(|s| {
        if let Ok(mut s) = s.try_borrow_mut() {
            (s.cuts, s.cover, s.bounds) = (cuts, cover, bounds);
        }
    });
    kept
}

/// `vote` with its counts on the stack (four parts at most, so four blocks).
fn vote_small(blocks: impl Iterator<Item = u32>, share: impl Fn(u32) -> f32) -> Option<u32> {
    let mut counts = [(0u32, 0f32); 4];
    let mut n = 0;
    for b in blocks.filter(|&b| b != 0) {
        match counts[..n].iter_mut().find(|(k, _)| *k == b) {
            Some((_, c)) => *c += share(b),
            None => {
                counts[n] = (b, share(b));
                n += 1;
            }
        }
    }
    let mut best: Option<(u32, f32)> = None;
    for &(b, c) in &counts[..n] {
        if best.is_none_or(|(_, m)| c > m) {
            best = Some((b, c));
        }
    }
    best.map(|(b, _)| b)
}
// tile-key: end skip

#[cfg(test)]
mod tests {
    use super::*;

    /// chiacraft (rf2, `core:alloc_reuse`): the kept-memory path makes every cell and cover as
    /// `cell` does, crowns or not, at levels 0 to 5, kept cells and all.
    #[test]
    fn cell_reuse_matches_cell() {
        // A small hash for made-up columns: ground, walls, trees (blocks 1-9; 7 leaves, 8 a trunk).
        let h = |a: i32, b: i32, k: u32| -> u32 {
            let mut v = (a as u32).wrapping_mul(0x9E37_79B1) ^ (b as u32).wrapping_mul(0x85EB_CA77) ^ k.wrapping_mul(0xC2B2_AE3D);
            v ^= v >> 15;
            v = v.wrapping_mul(0x2C1B_3C6D);
            v ^ (v >> 12)
        };
        let mut saved = SavedColumns::default();
        let mut cols = Vec::new();
        for x in 0..32 {
            for z in 0..32 {
                if h(x, z, 0) % 5 == 0 {
                    continue;
                }
                let y = 60 + (h(x, z, 1) % 8) as i32;
                let mut spans = Vec::new();
                let mut at = y + 1;
                for k in 0..(h(x, z, 2) % 5) {
                    let bottom = at + (h(x, z, 3 + k) % 3) as i32;
                    let top = bottom + (h(x, z, 9 + k) % 6) as i32;
                    let block = 1 + h(x, z, 20 + k) % 9;
                    spans.push(Span { bottom, top, block, light: h(x, z, 30 + k) % 16 });
                    at = top + 1;
                }
                let removed_scatter = if h(x, z, 40) % 17 == 0 { vec![h(x, z, 41) % 50, 3] } else { Vec::new() };
                let top = if h(x, z, 42) % 9 == 0 { 0 } else { 1 + h(x, z, 43) % 4 };
                cols.push(LodColumn {
                    x,
                    z,
                    y,
                    top,
                    under: 2,
                    light: h(x, z, 44) % 16,
                    spans,
                    removed_scatter,
                    plant: h(x, z, 45) % 3,
                    water: h(x, z, 46) % 2,
                    water_y: y + 2,
                });
            }
        }
        saved.set(cols.iter().map(|c| (glam::IVec2::new(c.x, c.z), Some(c))));
        let mut kind = vec![OTHER; 10];
        (kind[7], kind[8]) = (LEAVES, TRUNK);
        let parts = Parts { fill: (0..10).map(|b| if b == 5 { 0.1 } else { 1.0 }).collect(), kind };
        let (plain, kept) = (Merged::default(), Merged::default());
        for crowns in [false, true] {
            // Twice: the second time from the kept cells.
            for _ in 0..2 {
                for level in 0..=5u32 {
                    let n = 32 >> level;
                    for cz in -1..=n {
                        for cx in -1..=n {
                            let a = plain.cell(&saved, &parts, 0, level, cx, cz, crowns);
                            let b = kept.cell_reuse(&saved, &parts, 0, level, cx, cz, crowns);
                            assert_eq!(
                                a.as_ref().map(|(c, cv)| (&**c, cv)),
                                b.as_ref().map(|(c, cv)| (&**c, cv)),
                                "level {level} cell {cx} {cz} crowns {crowns}"
                            );
                        }
                    }
                }
            }
        }
    }

    fn col(x: i32, z: i32, y: i32, spans: &[(i32, i32, u32)]) -> Arc<LodColumn> {
        Arc::new(LodColumn {
            x,
            z,
            y,
            top: 1,
            under: 2,
            light: 0,
            spans: spans
                .iter()
                .map(|&(bottom, top, block)| Span { bottom, top, block, light: 0 })
                .collect(),
            removed_scatter: Vec::new(),
            plant: 0,
            water: 0,
            water_y: 0,
        })
    }

    fn put(saved: &mut SavedColumns, c: Arc<LodColumn>) {
        saved.set([(glam::IVec2::new(c.x, c.z), Some(&*c))]);
    }

    #[test]
    fn a_thin_wall_survives_every_level() {
        // One column of sixteen has a wall from 65 to 80: the level-2 cell over them keeps it.
        let mut saved = SavedColumns::default();
        for x in 0..4 {
            for z in 0..4 {
                let wall: &[(i32, i32, u32)] = if x == 1 && z == 2 { &[(65, 80, 7)] } else { &[] };
                put(&mut saved, col(x, z, 64, wall));
            }
        }
        let merged = Merged::default();
        let cell = merged
            .get(&saved, &Parts::default(), 0, 2, 0, 0, false)
            .unwrap();
        assert_eq!(cell.spans, vec![Span { bottom: 65, top: 80, block: 7, light: 0 }]);
        assert_eq!((cell.x, cell.z, cell.y), (2, 2, 64));
    }

    #[test]
    fn the_most_common_block_wins_and_air_never_does() {
        let a = col(0, 0, 64, &[(65, 70, 5)]);
        let b = col(1, 0, 64, &[(65, 70, 6)]);
        let c = col(0, 1, 64, &[(65, 70, 6)]);
        let d = col(1, 1, 64, &[]);
        let m = merge(&[a, b, c, d], Some(3), &[], 1, 1);
        assert_eq!(m.spans, vec![Span { bottom: 65, top: 70, block: 6, light: 0 }]);
    }

    #[test]
    fn too_many_spans_close_the_smallest_gaps() {
        let spans: Vec<(i32, i32, u32)> = (0..12).map(|k| (70 + k * 3, 70 + k * 3, 9)).collect();
        let m = merge(&[col(0, 0, 64, &spans)], Some(0), &[], 0, 0);
        assert!(m.spans.len() <= MAX_SPANS);
        assert_eq!((m.spans[0].bottom, m.spans.last().unwrap().top), (70, 70 + 11 * 3));
    }

    #[test]
    fn a_change_after_a_job_took_its_columns_is_not_lost() {
        let mut saved = SavedColumns::default();
        put(&mut saved, col(0, 0, 64, &[(65, 66, 3)]));
        let merged = Merged::default();
        merged.forget(0, 0, 5, 4);
        // A job with columns from version 4 makes the cell but does not keep it.
        assert!(
            merged
                .get(&saved, &Parts::default(), 4, 2, 0, 0, false)
                .is_some()
        );
        assert!(matches!(shard(&merged.cells, (2, 0, 0)).get(&(0, 0)), Some(Entry::Stale(5))));
        merged.get(&saved, &Parts::default(), 5, 2, 0, 0, false);
        assert!(matches!(shard(&merged.cells, (2, 0, 0)).get(&(0, 0)), Some(Entry::Made(Some(_), _, _))));
    }

    /// chiacraft (rf1, `core:lod_merge_versions`): a kept cell, crowns and not, is made again once a block
    /// under it changed later, with nothing marked in the cells; and a block left empty keeps its stamp.
    #[test]
    fn a_block_changed_later_makes_its_cells_again_crowns_too() {
        let mut saved = SavedColumns::default();
        saved.set_at([(glam::IVec2::new(0, 0), Some(&*col(0, 0, 64, &[(65, 66, 3)])))], Some(1));
        let merged = Merged::default();
        merged.set_versions(true);
        for crowns in [false, true] {
            let a = merged.get(&saved, &Parts::default(), 1, 2, 0, 0, crowns).unwrap();
            assert_eq!(a.spans[0].block, 3);
        }
        // The column changes at version 2: no mark written, both cells made again from it.
        saved.set_at([(glam::IVec2::new(0, 0), Some(&*col(0, 0, 64, &[(65, 66, 4)])))], Some(2));
        for crowns in [false, true] {
            let b = merged.get(&saved, &Parts::default(), 2, 2, 0, 0, crowns).unwrap();
            assert_eq!(b.spans[0].block, 4, "crowns {crowns}");
        }
        // A job still on version 1 makes it from its older columns but never replaces the newer cell.
        let mut old = SavedColumns::default();
        old.set_at([(glam::IVec2::new(0, 0), Some(&*col(0, 0, 64, &[(65, 66, 3)])))], Some(1));
        merged.get(&old, &Parts::default(), 1, 2, 0, 0, false);
        assert!(matches!(shard(&merged.cells, (2, 0, 0)).get(&(0, 0)), Some(Entry::Made(_, _, 2))));
        // The column gone at version 3: the block stays, empty, and the cell is none.
        saved.set_at([(glam::IVec2::new(0, 0), None)], Some(3));
        assert_eq!(saved.changed_at(glam::IVec2::ZERO), 3);
        assert!(merged.get(&saved, &Parts::default(), 3, 2, 0, 0, false).is_none());
    }

    #[test]
    fn a_torch_alone_is_not_a_cell_and_a_vine_loses_to_leaves() {
        // Block 4 a torch (a twentieth of its block), 5 a vine (flat), 6 leaves.
        let fill = [0.0, 1.0, 1.0, 1.0, 0.05, 0.0, 1.0];
        let torch =
            merge(&[col(0, 0, 64, &[(65, 65, 4)]), col(1, 0, 64, &[]), col(0, 1, 64, &[]), col(1, 1, 64, &[])], Some(3), &fill, 1, 1);
        assert!(torch.spans.is_empty());
        let a = col(0, 0, 64, &[(70, 72, 5)]);
        let b = col(1, 0, 64, &[(70, 72, 5)]);
        let c = col(0, 1, 64, &[(70, 72, 6)]);
        let canopy = merge(&[a, b, c, col(1, 1, 64, &[])], Some(3), &fill, 1, 1);
        assert_eq!(canopy.spans, vec![Span { bottom: 70, top: 72, block: 6, light: 0 }]);
    }

    /// Block 3 a log, 6 leaves, 7 stone.
    fn trees() -> Parts {
        Parts { fill: vec![], kind: vec![OTHER, OTHER, OTHER, TRUNK, OTHER, OTHER, LEAVES, OTHER] }
    }

    /// A 16x16 patch: one oak (trunk 65-70 at 5,5, a 5x5 crown 69-72 round it) and, apart, one
    /// lone log column (dead tree, 65-68 at 13,13).
    fn grove() -> SavedColumns {
        let mut saved = SavedColumns::default();
        for x in 0..16 {
            for z in 0..16 {
                let mut spans: Vec<(i32, i32, u32)> = Vec::new();
                if (x, z) == (5, 5) {
                    spans.push((65, 70, 3));
                    spans.push((71, 72, 6));
                } else if (3..=7).contains(&x) && (3..=7).contains(&z) {
                    spans.push((69, 72, 6));
                }
                if (x, z) == (13, 13) {
                    spans.push((65, 68, 3));
                }
                put(&mut saved, col(x, z, 64, &spans));
            }
        }
        saved
    }

    #[test]
    fn crowns_hide_their_trunks_and_lone_trunks_go() {
        let saved = grove();
        let merged = Merged::default();
        // Level 2 (4 wide): the cell holding the trunk shows only the crown at its own height.
        let cell = merged.get(&saved, &trees(), 0, 2, 1, 1, true).unwrap();
        assert!(cell.spans.iter().all(|s| s.block == 6 && s.bottom >= 69), "{:?}", cell.spans);
        // The lone log, 1/16 of its level-2 cell, goes.
        assert!(
            merged
                .get(&saved, &trees(), 0, 2, 3, 3, true)
                .is_none_or(|c| c.spans.is_empty())
        );
        // Without the rule the trunk stands as before.
        let before = merged.get(&saved, &trees(), 0, 2, 1, 1, false).unwrap();
        assert!(before.spans.iter().any(|s| s.block == 3));
    }

    #[test]
    fn coarse_crowns_reach_the_ground() {
        let saved = grove();
        let merged = Merged::default();
        // Level 3 (8 wide): the crown, 25 of 64 columns, comes down to the ground.
        let cell = merged.get(&saved, &trees(), 0, 3, 0, 0, true).unwrap();
        assert_eq!(cell.spans.len(), 1, "{:?}", cell.spans);
        assert_eq!((cell.spans[0].bottom, cell.spans[0].top, cell.spans[0].block), (65, 72, 6));
        // Level 4 (16 wide): 25 of 256 columns, still over `CROWN_COVER`, stays a crown.
        let cell = merged.get(&saved, &trees(), 0, 4, 0, 0, true).unwrap();
        assert!(cell.spans.iter().any(|s| s.block == 6) && cell.spans.iter().all(|s| s.block != 3), "{:?}", cell.spans);
    }

    #[test]
    fn a_stone_wall_is_not_a_tree() {
        // The crowns rule leaves other blocks as the merge had them: one column in sixteen.
        let mut saved = SavedColumns::default();
        for x in 0..4 {
            for z in 0..4 {
                let wall: &[(i32, i32, u32)] = if x == 1 && z == 2 { &[(65, 80, 7)] } else { &[] };
                put(&mut saved, col(x, z, 64, wall));
            }
        }
        let cell = Merged::default()
            .get(&saved, &trees(), 0, 2, 0, 0, true)
            .unwrap();
        assert_eq!(cell.spans, vec![Span { bottom: 65, top: 80, block: 7, light: 0 }]);
    }
}
