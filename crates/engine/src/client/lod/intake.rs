//! chiacraft (rf1, 12-11, `core:lod_column_intake`): the saved far columns the server sends
//! (`ToClient::LodColumns`) made into the store on a thread of their own.
//!
//! On the frame, each step of `Client::take_lod_columns` made a store block again, packed it and wrote
//! it to the swap (`ColumnStore::set`, the pager's locks shared with the tile jobs paging blocks back
//! in), and the budget was checked only between steps: frames of 13-31 ms every second of an imported
//! world's intake (tfallCAPn1 186-205 s, 20,609 blocks). Here one thread owns the store and takes the
//! messages in order, a store block a step as before; every few ms of work and at each message's end it
//! hands the frame a copy of the store (`Arc`, the blocks shared) with what each slice changed. The
//! frame only takes those (`Lod::columns_from_intake`): it swaps the copy in, stamps the blocks' change
//! versions and does the bookkeeping, never a block's rebuild, a disk write or a pager sweep.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use glam::IVec2;

use super::SavedColumns;
use crate::server::lod_store::block_of;
use crate::server::lod_tops::LodColumn;

/// A message of saved columns, as `Client::lod_inbox` holds it: dimension, a whole list, part of a
/// whole list, its columns.
pub(crate) struct Message {
    pub dim: u32,
    pub all: bool,
    pub part: bool,
    pub cols: Vec<LodColumn>,
}

/// What one slice (a store block's columns, or a few) changed, in order.
pub(crate) struct Slice {
    pub dim: u32,
    /// Its message's first slice: `all` and `part` as the message says (the rest add).
    pub first: bool,
    pub all: bool,
    pub part: bool,
    /// The store began again with it (a whole list, or another dimension).
    pub reset: bool,
    /// Columns that changed (`ColumnStore::set`).
    pub changed: Vec<IVec2>,
    /// The store blocks it made again (stamped with their change version by the frame).
    pub blocks: Vec<IVec2>,
    /// The block columns it covers.
    pub area: Option<(IVec2, IVec2)>,
    pub columns: usize,
    /// Its message's last slice: the import regions its columns are of, in order.
    pub regions: Option<Vec<IVec2>>,
}

/// Slices done since the last hand-over, and the store after them.
pub(crate) struct Done {
    pub slices: Vec<Slice>,
    pub store: Arc<SavedColumns>,
}

pub(crate) struct Intake {
    tx: Sender<Message>,
    rx: Receiver<Done>,
    /// Messages sent and not yet handed back whole.
    open: usize,
}

/// At least a slice, then on to the end of the store block it ends in (`take_lod_columns`).
const SLICE: usize = 1 << 10;
/// Work between two hand-overs: each copies the store's block list (~20k entries on an imported world).
const HAND_OVER: Duration = Duration::from_millis(6);

impl Intake {
    pub(crate) fn new(import_region: i32, memory: Option<usize>) -> Option<Intake> {
        let (tx, jobs) = std::sync::mpsc::channel::<Message>();
        let (done, rx) = std::sync::mpsc::channel::<Done>();
        std::thread::Builder::new()
            .name("far columns intake".into())
            .spawn(move || run(&jobs, &done, import_region, memory))
            .map_err(|e| log::warn!("far columns intake: no thread ({e}); taken on the frame"))
            .ok()?;
        Some(Intake { tx, rx, open: 0 })
    }

    pub(crate) fn send(&mut self, message: Message) {
        self.open += 1;
        let _ = self.tx.send(message);
    }

    /// The next hand-over, if one is ready.
    pub(crate) fn take(&mut self) -> Option<Done> {
        let done = self.rx.try_recv().ok()?;
        self.open = self.open.saturating_sub(done.slices.iter().filter(|s| s.regions.is_some()).count());
        Some(done)
    }

    /// Messages still being taken in.
    pub(crate) fn busy(&self) -> bool {
        self.open > 0
    }
}

fn run(jobs: &Receiver<Message>, done: &Sender<Done>, import_region: i32, memory: Option<usize>) {
    let mut store = SavedColumns::default();
    let mut dim = None;
    let mut slices = Vec::new();
    let mut since = Instant::now();
    let block = |c: &LodColumn| block_of(c.x, c.z);
    while let Ok(mut m) = jobs.recv() {
        // Ordered by the store's blocks (the server sends whole lists so already): one rebuild a block.
        if !m.cols.is_sorted_by_key(|c| (block(c).y, block(c).x)) {
            m.cols.sort_by_key(|c| (block(c).y, block(c).x));
        }
        let mut regions = Vec::new();
        for c in &m.cols {
            let r = IVec2::new(c.x, c.z).div_euclid(IVec2::splat(import_region));
            if regions.last() != Some(&r) {
                regions.push(r);
            }
        }
        let mut taken = 0;
        loop {
            let first = taken == 0;
            let mut end = (taken + SLICE).min(m.cols.len());
            while end < m.cols.len() && block(&m.cols[end]) == block(&m.cols[end - 1]) {
                end += 1;
            }
            let reset = first && (m.all || dim != Some(m.dim));
            if reset {
                // chiacraft (lod-ab, step 2): paged to a swap file past `core:lod_memory` MB.
                store = memory.map_or_else(SavedColumns::default, SavedColumns::paged);
                dim = Some(m.dim);
            }
            let slice = &m.cols[taken..end];
            // A block left with no column kept empty (version 0 here): the frame stamps it with the rest,
            // so merged cells over it go stale by it (`core:lod_merge_versions`).
            let changed = store.set_at(
                slice
                    .iter()
                    .map(|c| (IVec2::new(c.x, c.z), (c.top != u32::MAX).then_some(c))),
                Some(0),
            );
            let mut blocks: Vec<IVec2> = changed.iter().map(|p| block_of(p.x, p.y)).collect();
            blocks.sort_unstable_by_key(|b| (b.y, b.x));
            blocks.dedup();
            let area = slice.iter().fold(None, |a: Option<(IVec2, IVec2)>, c| {
                let p = IVec2::new(c.x, c.z);
                Some(a.map_or((p, p), |(lo, hi)| (lo.min(p), hi.max(p))))
            });
            let last = end >= m.cols.len();
            slices.push(Slice {
                dim: m.dim,
                first,
                all: m.all,
                part: m.part,
                reset,
                changed,
                blocks,
                area,
                columns: slice.len(),
                regions: last.then(|| std::mem::take(&mut regions)),
            });
            taken = end;
            if last || since.elapsed() >= HAND_OVER {
                let out = Done { slices: std::mem::take(&mut slices), store: Arc::new(store.clone()) };
                if done.send(out).is_err() {
                    return;
                }
                since = Instant::now();
            }
            if last {
                break;
            }
        }
    }
}
