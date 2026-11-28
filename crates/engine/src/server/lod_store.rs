//! chiacraft (lod-ab, 11-28): saved far columns kept compact, in blocks of 64 x 64 columns (the
//! unit of Distant Horizons' sections and of our level-0 tiles).
//!
//! Upstream the client kept each column as its own `LodColumn` behind an `Arc` in a `BTreeMap`:
//! some 145 bytes a column with its spans' own allocation, 7.7 GB for an imported world's 53
//! million columns (lu29; the server keeps only the regions near players). Here a column is one
//! 20-byte record and its spans 12 bytes each in its block's one list; a column is made a `LodColumn`
//! again only when a tile asks for it. Blocks are shared (`Arc`), so a tile job's copy of the
//! store costs a block list, and a change copies only the blocks it touches.

use std::sync::Arc;

use glam::IVec2;
use rustc_hash::FxHashMap;

use super::lod_tops::{LodColumn, Span};

const SHIFT: i32 = 6;
const SIDE: i32 = 1 << SHIFT;
const COLUMNS: usize = (SIDE * SIDE) as usize;

/// One column, its spans `spans[at..at + len]` of its block.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Record {
    top: u32,
    under: u32,
    light: u32,
    y: i16,
    /// A block holds at most 4,096 columns of `MAX_SPANS` spans: fits.
    at: u16,
    len: u8,
    /// Its `removed_scatter` is in the block's `scatter` (rare: a felled grove's sites).
    scatter: bool,
}

/// A span with heights as i16 (distant tiles keep heights as i16 too).
#[derive(Clone, Copy, PartialEq, Eq)]
struct Packed {
    bottom: i16,
    top: i16,
    block: u32,
    light: u32,
}

/// The saved columns of 64 x 64.
#[derive(Clone, Default)]
struct Block {
    /// Per column (z * 64 + x), 1 + its record's index, 0 for none.
    index: Vec<u16>,
    records: Vec<Record>,
    spans: Vec<Packed>,
    scatter: FxHashMap<u16, Vec<u32>>,
}

fn clamp16(v: i32) -> i16 {
    v.clamp(i16::MIN as i32, i16::MAX as i32) as i16
}

impl Block {
    fn get(&self, i: usize, x: i32, z: i32) -> Option<LodColumn> {
        let r = *self.records.get((*self.index.get(i)?).checked_sub(1)? as usize)?;
        let spans = self.spans[r.at as usize..r.at as usize + r.len as usize]
            .iter()
            .map(|s| Span { bottom: s.bottom as i32, top: s.top as i32, block: s.block, light: s.light })
            .collect();
        let removed_scatter = if r.scatter { self.scatter.get(&(i as u16)).cloned().unwrap_or_default() } else { Vec::new() };
        Some(LodColumn { x, z, y: r.y as i32, top: r.top, under: r.under, light: r.light, spans, removed_scatter })
    }

    fn has(&self, i: usize) -> bool {
        self.index.get(i).is_some_and(|&v| v != 0)
    }

    /// Made again from its columns as they are after `changes` (None: gone).
    fn rebuilt(&self, origin: IVec2, changes: &FxHashMap<usize, Option<&LodColumn>>) -> Block {
        let mut out = Block { index: vec![0; COLUMNS], ..Block::default() };
        for i in 0..COLUMNS {
            let (x, z) = (origin.x + (i as i32 % SIDE), origin.y + (i as i32 / SIDE));
            let col = match changes.get(&i) {
                Some(new) => new.cloned(),
                None => self.get(i, x, z),
            };
            let Some(col) = col else { continue };
            let at = out.spans.len();
            out.spans.extend(
                col.spans
                    .iter()
                    .take(u8::MAX as usize)
                    .map(|s| Packed { bottom: clamp16(s.bottom), top: clamp16(s.top), block: s.block, light: s.light }),
            );
            let scatter = !col.removed_scatter.is_empty();
            if scatter {
                out.scatter.insert(i as u16, col.removed_scatter);
            }
            out.records.push(Record {
                y: clamp16(col.y),
                top: col.top,
                under: col.under,
                light: col.light,
                at: at as u16,
                len: (out.spans.len() - at) as u8,
                scatter,
            });
            out.index[i] = out.records.len() as u16;
        }
        out.records.shrink_to_fit();
        out.spans.shrink_to_fit();
        out
    }

    fn bytes(&self) -> usize {
        self.index.capacity() * 2
            + self.records.capacity() * size_of::<Record>()
            + self.spans.capacity() * size_of::<Packed>()
            + self.scatter.values().map(|v| v.capacity() * 4 + 32).sum::<usize>()
    }
}

/// Every saved far column of a dimension, compact.
#[derive(Clone, Default)]
pub struct ColumnStore {
    blocks: FxHashMap<IVec2, Arc<Block>>,
    len: usize,
}

fn split(x: i32, z: i32) -> (IVec2, usize) {
    (IVec2::new(x >> SHIFT, z >> SHIFT), ((z & (SIDE - 1)) * SIDE + (x & (SIDE - 1))) as usize)
}

impl ColumnStore {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The column at `x`, `z`, made a `LodColumn` again.
    pub fn get(&self, x: i32, z: i32) -> Option<LodColumn> {
        let (b, i) = split(x, z);
        self.blocks.get(&b)?.get(i, x, z)
    }

    pub fn contains(&self, x: i32, z: i32) -> bool {
        let (b, i) = split(x, z);
        self.blocks.get(&b).is_some_and(|block| block.has(i))
    }

    /// Whether any column in `x0..x0 + w` by `z0..z0 + h` is saved.
    pub fn any_in(&self, x0: i32, z0: i32, w: i32, h: i32) -> bool {
        let (bx0, bz0, bx1, bz1) = (x0 >> SHIFT, z0 >> SHIFT, (x0 + w - 1) >> SHIFT, (z0 + h - 1) >> SHIFT);
        for bz in bz0..=bz1 {
            for bx in bx0..=bx1 {
                let Some(block) = self.blocks.get(&IVec2::new(bx, bz)) else { continue };
                if block.records.is_empty() {
                    continue;
                }
                let o = IVec2::new(bx << SHIFT, bz << SHIFT);
                let (lx0, lz0) = ((x0 - o.x).max(0), (z0 - o.y).max(0));
                let (lx1, lz1) = ((x0 + w - o.x).min(SIDE), (z0 + h - o.y).min(SIDE));
                if lx0 == 0 && lz0 == 0 && lx1 == SIDE && lz1 == SIDE {
                    return true;
                }
                for lz in lz0..lz1 {
                    if (lx0..lx1).any(|lx| block.has((lz * SIDE + lx) as usize)) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Every saved column in `x0..=x1` by `z0..=z1`.
    pub fn each_in(&self, x0: i32, z0: i32, x1: i32, z1: i32, mut f: impl FnMut(LodColumn)) {
        for bz in (z0 >> SHIFT)..=(z1 >> SHIFT) {
            for bx in (x0 >> SHIFT)..=(x1 >> SHIFT) {
                let Some(block) = self.blocks.get(&IVec2::new(bx, bz)) else { continue };
                let o = IVec2::new(bx << SHIFT, bz << SHIFT);
                for lz in (z0 - o.y).max(0)..=(z1 - o.y).min(SIDE - 1) {
                    for lx in (x0 - o.x).max(0)..=(x1 - o.x).min(SIDE - 1) {
                        if let Some(col) = block.get((lz * SIDE + lx) as usize, o.x + lx, o.y + lz) {
                            f(col);
                        }
                    }
                }
            }
        }
    }

    /// Sets the columns given (`None`: gone), each block they touch made again once. Returns
    /// which of them changed.
    pub fn set<'a>(&mut self, cols: impl IntoIterator<Item = (IVec2, Option<&'a LodColumn>)>) -> Vec<IVec2> {
        let mut by_block: FxHashMap<IVec2, FxHashMap<usize, Option<&LodColumn>>> = FxHashMap::default();
        let mut changed = Vec::new();
        for (p, col) in cols {
            let (b, i) = split(p.x, p.y);
            let old = self.blocks.get(&b).and_then(|block| block.get(i, p.x, p.y));
            if old.as_ref() == col {
                continue;
            }
            changed.push(p);
            by_block.entry(b).or_default().insert(i, col);
        }
        for (b, changes) in by_block {
            let origin = b * SIDE;
            let old = self.blocks.get(&b).map_or_else(Block::default, |block| (**block).clone());
            let old = if old.index.is_empty() { Block { index: vec![0; COLUMNS], ..old } } else { old };
            let before = old.records.len();
            let new = old.rebuilt(origin, &changes);
            self.len = self.len + new.records.len() - before;
            if new.records.is_empty() {
                self.blocks.remove(&b);
            } else {
                self.blocks.insert(b, Arc::new(new));
            }
        }
        changed
    }

    /// Blocks, columns, spans and bytes held (the lod memory log).
    pub fn stats(&self) -> (usize, usize, usize, usize) {
        let spans = self.blocks.values().map(|b| b.spans.len()).sum();
        let bytes = self.blocks.values().map(|b| b.bytes() + 48).sum::<usize>() + self.blocks.capacity() * 24;
        (self.blocks.len(), self.len, spans, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(x: i32, z: i32, y: i32, spans: &[(i32, i32, u32)]) -> LodColumn {
        LodColumn {
            x,
            z,
            y,
            top: 1,
            under: 2,
            light: 3,
            spans: spans.iter().map(|&(bottom, top, block)| Span { bottom, top, block, light: 0 }).collect(),
            removed_scatter: Vec::new(),
        }
    }

    #[test]
    fn columns_come_back_as_set_and_changes_are_reported() {
        let mut store = ColumnStore::default();
        let a = col(-1, 70, 64, &[(65, 70, 9)]);
        let b = LodColumn { removed_scatter: vec![4, 7], ..col(130, -5, 12, &[]) };
        let changed = store.set([(IVec2::new(-1, 70), Some(&a)), (IVec2::new(130, -5), Some(&b))]);
        assert_eq!(changed.len(), 2);
        assert_eq!(store.len(), 2);
        assert_eq!(store.get(-1, 70).as_ref(), Some(&a));
        assert_eq!(store.get(130, -5).as_ref(), Some(&b));
        assert_eq!(store.get(0, 70), None);
        assert!(store.set([(IVec2::new(-1, 70), Some(&a))]).is_empty(), "the same again is no change");
        assert!(store.any_in(-64, 64, 64, 64));
        assert!(!store.any_in(0, 0, 64, 64));
        let mut seen = Vec::new();
        store.each_in(-10, 0, 200, 100, |c| seen.push((c.x, c.z)));
        assert_eq!(seen, [(-1, 70)]);
        store.set([(IVec2::new(-1, 70), None)]);
        assert_eq!(store.len(), 1);
        assert_eq!(store.get(-1, 70), None);
    }
}
