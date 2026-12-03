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
    /// Made from the columns as they were then.
    Made(Option<Arc<LodColumn>>),
    /// A column under it changed at this version: made again by a job that saw it.
    Stale(u64),
}

/// Locks the cells are split over, so tiles made at once on every core seldom wait.
const SHARDS: usize = 64;

type Shard = Mutex<FxHashMap<(u32, i32, i32), Entry>>;

/// The merged cells of every level, kept between tiles.
pub(super) struct Merged {
    cells: Box<[Shard; SHARDS]>,
}

impl Default for Merged {
    fn default() -> Self {
        Merged { cells: Box::new(std::array::from_fn(|_| Mutex::default())) }
    }
}

fn shard(cells: &[Shard; SHARDS], key: (u32, i32, i32)) -> std::sync::MutexGuard<'_, FxHashMap<(u32, i32, i32), Entry>> {
    let (l, x, z) = key;
    let h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (z as u32).wrapping_mul(0x85EB_CA77) ^ l.wrapping_mul(0xC2B2_AE3D);
    cells[(h >> 26) as usize % SHARDS].lock().unwrap()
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
                if let Entry::Made(Some(col)) = entry {
                    columns += 1;
                    spans += col.spans.capacity();
                    scatter += col.removed_scatter.capacity();
                }
            }
        }
        let entry = size_of::<((u32, i32, i32), Entry)>() + 1;
        let bytes = cells * entry + columns * (size_of::<LodColumn>() + 16) + spans * size_of::<Span>() + scatter * 4;
        (cells, columns, spans, bytes)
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
                    shard(&self.cells, key).insert(key, Entry::Stale(version));
                }
            }
        }
    }

    /// The column at `x`, `z` changed at `version`: every cell over it is made again.
    pub(super) fn forget(&self, x: i32, z: i32, version: u64, max_level: u32) {
        for level in KEPT..=max_level {
            let key = (level, x >> level, z >> level);
            shard(&self.cells, key).insert(key, Entry::Stale(version));
        }
    }

    /// The cell `cx`, `cz` of `level` (cells of 2^level blocks) from `saved` at `version`.
    pub(super) fn get(&self, saved: &SavedColumns, fill: &[f32], version: u64, level: u32, cx: i32, cz: i32) -> Option<Arc<LodColumn>> {
        if level == 0 {
            return saved.get(cx, cz).map(Arc::new);
        }
        let key = (level, cx, cz);
        if level >= KEPT
            && let Some(Entry::Made(col)) = shard(&self.cells, key).get(&key)
        {
            return col.clone();
        }
        if level < EMPTY_KEPT && !any_saved(saved, level, cx, cz) {
            return None;
        }
        let mut middle = None;
        let mut children: Vec<Arc<LodColumn>> = Vec::with_capacity(4);
        for k in 0..4 {
            if let Some(child) = self.get(saved, fill, version, level - 1, cx * 2 + (k & 1), cz * 2 + (k >> 1)) {
                if k == 3 {
                    middle = Some(children.len());
                }
                children.push(child);
            }
        }
        let s = 1 << level;
        let col = (!children.is_empty()).then(|| Arc::new(merge(&children, middle, fill, cx * s + s / 2, cz * s + s / 2)));
        if level < KEPT || col.is_none() && level < EMPTY_KEPT {
            return col;
        }
        let mut cells = shard(&self.cells, key);
        match cells.get(&key) {
            // Changed after this job's columns were taken: left for a job that has the change.
            Some(Entry::Stale(v)) if *v > version => {}
            _ => {
                cells.insert(key, Entry::Made(col.clone()));
            }
        }
        col
    }
}

/// One column for the cell at `x`, `z` from those of its parts that are saved; `middle` is the
/// part at the cell's middle, whose ground the cell keeps.
pub(super) fn merge(children: &[Arc<LodColumn>], middle: Option<usize>, fill: &[f32], x: i32, z: i32) -> LodColumn {
    // The ground: the middle column's, as the one-column draw has it, so the land's height and
    // its top block stay as they were (the highest part's raised whole cells into steps and
    // stood them over the blocks near the player: lu17). Only the builds on it are merged.
    let ground = middle
        .map(|i| &children[i])
        .filter(|c| c.top != 0)
        .or_else(|| children.iter().filter(|c| c.top != 0).max_by_key(|c| c.y));
    let (y, top, under, light) = match ground {
        Some(g) => (g.y, g.top, g.under, g.light),
        None => (0, 0, 0, children[0].light),
    };
    // Bare ground (most cells): nothing to merge, nothing to allocate.
    if children
        .iter()
        .all(|c| c.spans.is_empty() && c.removed_scatter.is_empty())
    {
        return LodColumn { x, z, y, top, under, light, spans: Vec::new(), removed_scatter: Vec::new() };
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
    for w in cuts.windows(2) {
        let (lo, hi) = (w[0], w[1] - 1);
        let mut here = [Span { bottom: 0, top: 0, block: 0, light: 0 }; 4];
        let mut n = 0;
        for c in children {
            if let Some(s) = c
                .spans
                .iter()
                .find(|s| s.bottom <= lo && s.top >= lo && s.block != 0)
            {
                here[n] = *s;
                n += 1;
            }
        }
        let here = &here[..n];
        let share = |b: u32| fill.get(b as usize).copied().unwrap_or(1.0);
        if here.iter().map(|s| share(s.block)).sum::<f32>() < MIN_FILL {
            continue;
        }
        let Some(block) = vote(here.iter().map(|s| s.block), share) else { continue };
        // The brightest of the parts that have it: a cell shows its outside, and an inside part's
        // dark light on a whole cell's face drew a castle's walls in dark patches (lu17).
        let light = here
            .iter()
            .filter(|s| s.block == block)
            .fold(0, |l, s| brighter(l, s.light));
        match spans.last_mut() {
            Some(last) if last.top + 1 == lo && last.block == block && last.light == light => last.top = hi,
            _ => spans.push(Span { bottom: lo, top: hi, block, light }),
        }
    }
    // Too many: the smallest gap between two closes, the upper one's block standing for both.
    while spans.len() > MAX_SPANS {
        let i = (0..spans.len() - 1)
            .min_by_key(|&i| (spans[i + 1].bottom - spans[i].top, spans[i].top - spans[i].bottom))
            .unwrap_or(0);
        let upper = spans.remove(i + 1);
        spans[i] = Span { bottom: spans[i].bottom, ..upper };
    }
    let mut removed_scatter: Vec<u32> = children
        .iter()
        .flat_map(|c| c.removed_scatter.iter().copied())
        .collect();
    removed_scatter.sort_unstable();
    removed_scatter.dedup();
    LodColumn { x, z, y, top, under, light, spans, removed_scatter }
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

#[cfg(test)]
mod tests {
    use super::*;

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
        let cell = merged.get(&saved, &[], 0, 2, 0, 0).unwrap();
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
        assert!(merged.get(&saved, &[], 4, 2, 0, 0).is_some());
        assert!(matches!(shard(&merged.cells, (2, 0, 0)).get(&(2, 0, 0)), Some(Entry::Stale(5))));
        merged.get(&saved, &[], 5, 2, 0, 0);
        assert!(matches!(shard(&merged.cells, (2, 0, 0)).get(&(2, 0, 0)), Some(Entry::Made(Some(_)))));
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
}
