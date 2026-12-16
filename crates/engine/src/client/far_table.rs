//! chiacraft (far-gpu-table, 12-08, R4 of `reports/cpu-offload-status-2026-12-07.md`): the settled far
//! tiles kept on the GPU, their draws made there each frame (`far_cull.wgsl`), as the cubes' are by
//! `CubeTable` and `occlusion.wgsl`'s `cull`. `core:far_gpu_table` (on by default since 12-08): on, a far tile done
//! fading (its fade 2) whose camera-free facts are in the table is drawn from it, and the CPU's far loop
//! (`WorldRenderer::draw`'s `tile`) walks only the rest (fading, morphing, new or changed tiles).
//! `core:far_gpu_table_check` (debug): both run, the GPU's records not drawn, and the per-bucket record
//! and quad counts of the tiles the table holds are compared and logged (`far table check`).
//!
//! What a place keeps doesn't change with the camera: the tile's box, level, page and first quad, its
//! quad counts by part and side, whether it is behind nearer far land, and its cover scan. Everything that
//! does (the frustum, in the cubes' mask or past them, the ground kind, covered now, the sides seen) is
//! the shader's, from `FarParams` and `occlusion.wgsl`'s `View`.

use rustc_hash::FxHashMap;
use weft_render::{Backend, BufferId, Cmd, CommandList, PipelineId, usage};

use super::lod::{Counts, TileKey};
use crate::gpu_layout::{FAR_BUCKETS, FAR_ENTRY_BEHIND, FAR_ENTRY_COVER, FAR_ENTRY_FREE, FAR_SUMS_BUCKETS, FarEntry, FarParams};

/// A place's size on the GPU.
const ENTRY_BYTES: u64 = size_of::<FarEntry>() as u64;

/// The most draws one tile writes into a bucket of each slot (`far_cull.wgsl` `slot_of`): its ground's
/// runs over 12 groups (at most 6) and, in kind 3, its plants; forest one; see-through runs over 6 (3).
// The shader limits the open bucket to eight extra disjoint holes.
// The end bucket only splits ALWAYS (at most three runs) outside near cubes.
const RUNS: [u32; FAR_BUCKETS as usize] = [7, 14, 6, 1, 3];

/// Upload-only acceleration data. The bounds alone do not change the disk
/// format, RT geometry, cover scan, shadows or the near transition mesh.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Clusters {
    stride: u32,
    quantization: u32,
    bounds: [[u32; 3]; 16],
    pub forest_bounds: [u32; 4],
}

/// Bound forest_vertex for every yaw and pitch. Right and up are orthogonal,
/// so the corner can reach sqrt(2) * sqrt(3) half-extents on any axis.
/// Round outwards and keep the original tile path for unrepresentable boxes.
pub fn forest_bounds(key: TileKey, forest: &[[u32; 4]]) -> Option<[u32; 4]> {
    if forest.is_empty() {
        return None;
    }
    let scale = 2.0_f32.powi(key.level.saturating_sub(crate::gpu_layout::lod_draw::PACKED_LEVEL) as i32);
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for &[xz, y, r, _] in forest {
        let radius = f32::from_bits(r);
        let half = (y >> 16) as f32 * 0.5;
        if !radius.is_finite() || radius <= 0.0 || half == 0.0 {
            return None;
        }
        let center = [(xz & 65535) as f32 * scale, y as i16 as f32 + half - 0.125, (xz >> 16) as f32 * scale];
        for (axis, extent) in [radius, half, radius].into_iter().enumerate() {
            lo[axis] = lo[axis].min(center[axis] - 2.5 * extent);
            hi[axis] = hi[axis].max(center[axis] + 2.5 * extent);
        }
    }
    let mut packed = [0, 0, 0, 1];
    for a in 0..3 {
        let low = i16::try_from(lo[a].floor() as i32).ok()?;
        let high = i16::try_from(hi[a].ceil() as i32).ok()?;
        packed[a] = low as u16 as u32 | (high as u16 as u32) << 16;
    }
    Some(packed)
}

const MIN_CLUSTER_FACES: usize = 512;

/// Stable linear-time scatter into an 8x8 Morton grid within each side.
/// Identical cell keys retain mesher order. Keep side offsets, the entire
/// non-ALWAYS tail and the CPU tile (cache and occluder input) intact.
pub fn spatial_land(key: TileKey, land: &[[u32; 4]], sides: &[u32; 6]) -> Option<Vec<[u32; 4]>> {
    use crate::gpu_layout::{lod_draw, lod_face as l};
    let count = sides.iter().map(|&n| n as usize).sum::<usize>();
    if count < MIN_CLUSTER_FACES || count > land.len() {
        return None;
    }
    let scale = 1i32 << key.level.saturating_sub(lod_draw::PACKED_LEVEL);
    let pad = if key.level == 0 { l::DETAIL_PAD as i32 } else { 0 };
    let size = key.size();
    let spread = |v: u32| {
        let p = ((((v & l::POS_MASK) as i32 - pad) * scale * 8) / size).clamp(0, 7) as usize;
        (p & 1) | ((p & 2) << 1) | ((p & 4) << 2)
    };
    let mut ordered = Vec::with_capacity(land.len());
    ordered.resize(count, [0; 4]);
    let mut keys = Vec::new();
    let mut start = 0;
    for &n in sides {
        let end = start + n as usize;
        let src = &land[start..end];
        let mut cursor = [0usize; 64];
        keys.clear();
        for q in src {
            let bin = spread(q[0]) | (spread(q[0] >> l::Z_SHIFT) << 1);
            cursor[bin] += 1;
            keys.push(bin as u8);
        }
        let mut next = start;
        for slot in &mut cursor {
            let len = *slot;
            *slot = next;
            next += len;
        }
        for (&bin, &face) in keys.iter().zip(src) {
            let at = &mut cursor[bin as usize];
            ordered[*at] = face;
            *at += 1;
        }
        start = end;
    }
    ordered.extend_from_slice(&land[count..]);
    Some(ordered)
}

/// Bound contiguous ranges of ALWAYS quads. The mesher already orders
/// faces by side and row. Small tiles stay on the single-box path.
pub fn clusters(key: TileKey, faces: &[[u32; 4]]) -> Option<Clusters> {
    use crate::gpu_layout::{lod_draw, lod_face as l};

    if faces.len() < MIN_CLUSTER_FACES {
        return None;
    }
    let scale = 1i32 << key.level.saturating_sub(lod_draw::PACKED_LEVEL);
    let pad = if key.level == 0 { l::DETAIL_PAD as i32 } else { 0 };
    let detailed = crate::config::try_by_name("core:far_cluster_detail").is_some_and(|id| crate::config::get(id) > 0.5);
    let mut result = Clusters::default();
    let groups = if faces.len() >= 2048 { 16 } else { 8 };
    let groups = if detailed { groups * 2 } else { groups };
    let stride = faces.len().div_ceil(groups);
    result.stride = stride as u32;
    if detailed {
        let mut boxes = [([0; 3], [0; 3]); 32];
        let boxes = &mut boxes[..faces.len().div_ceil(stride)];
        for (bounds, group) in boxes.iter_mut().zip(faces.chunks(stride)) {
            *bounds = cluster_bounds::<true>(group, scale, pad)?;
        }
        // Two boxes per existing three-word record. Each axis holds two
        // (low byte, high byte) intervals. Always round away from geometry.
        // A nonzero vertical step distinguishes the packed representation.
        let bottom = boxes.iter().map(|b| b.0[1]).min()?;
        let top = boxes.iter().map(|b| b.1[1]).max()?;
        let sy = ((top - bottom + 254) / 255).max(1);
        let sx = (key.size() / 128).max(1);
        let origin = [-32 * sx, bottom, -32 * sx];
        result.quantization = (sy as u32) << 16 | i16::try_from(bottom).ok()? as u16 as u32;
        for (j, &(lo, hi)) in boxes.iter().enumerate() {
            for (a, step) in [sx, sy, sx].into_iter().enumerate() {
                let low = (lo[a] - origin[a]).div_euclid(step);
                let high = (hi[a] - origin[a] + step - 1).div_euclid(step);
                let pair = u32::from(u8::try_from(low).ok()?) | u32::from(u8::try_from(high).ok()?) << 8;
                result.bounds[j / 2][a] |= pair << (16 * (j % 2));
            }
        }
        return Some(result);
    }
    // Keep the default path single-pass without scratch storage or per-face mode checks.
    for (bounds, group) in result.bounds.iter_mut().zip(faces.chunks(stride)) {
        let (lo, hi) = cluster_bounds::<false>(group, scale, pad)?;
        for a in 0..3 {
            let low = i16::try_from(lo[a]).ok()?;
            let high = i16::try_from(hi[a]).ok()?;
            bounds[a] = low as u16 as u32 | (high as u16 as u32) << 16;
        }
    }
    Some(result)
}

fn cluster_bounds<const PLANES: bool>(group: &[[u32; 4]], scale: i32, pad: i32) -> Option<([i32; 3], [i32; 3])> {
    use crate::gpu_layout::lod_face as l;

    let wide = (1 << l::SIZE_BITS) - 1;
    let mut lo = [i32::MAX; 3];
    let mut hi = [i32::MIN; 3];
    for &[w, _, h, d] in group {
        // Partial faces include their entire cell and any extrusion along the row.
        let x = ((w & l::POS_MASK) as i32 - pad) * scale;
        let z = (((w >> l::Z_SHIFT) & l::POS_MASK) as i32 - pad) * scale;
        let y = h as i16 as i32;
        let height = ((h >> l::HALF_SHIFT) & l::HEIGHT_MASK) as i32;
        let (dx, dy, dz) = if w >> l::PARTIAL_SHIFT == 0 {
            (1 + (d & wide) as i32, height, 1 + ((d >> l::DEPTH_SHIFT) & wide) as i32)
        } else {
            // Directional plants have a different layout and can face the eye.
            if (d >> l::COVER_SHIFT) & 1 != 0 && (w >> l::TINT_SHIFT) & 15 == l::PLANT {
                return None;
            }
            let run = ((d >> l::BOX_RUN_SHIFT) & l::BOX_RUN_MASK) as i32;
            let dy = if (w >> l::EXTRUDE_SHIFT) & 1 != 0 { height } else { 2 };
            (1 + run, dy, 1 + run)
        };
        let mut low = [x, y, z];
        let mut high = [x + dx * scale, y + dy, z + dz * scale];
        if PLANES && w >> l::PARTIAL_SHIFT == 0 {
            // Only the face plane is drawn. A tall cliff's top need not
            // include its foot. Keep the shader's bias and motion guard.
            let dir = ((w >> l::DIR_SHIFT) & crate::gpu_layout::face::DIR_MASK) as usize;
            let axis = dir / 2;
            if axis >= 3 {
                return None;
            }
            if dir & 1 == 0 {
                high[axis] = low[axis];
            } else {
                low[axis] = high[axis];
            }
        }
        for (axis, v) in low.into_iter().enumerate() {
            lo[axis] = lo[axis].min(v);
            hi[axis] = hi[axis].max(high[axis]);
        }
    }
    Some((lo, hi))
}

/// A bucket's (kind, layer) by its slot in a page.
pub const SLOTS: [(u8, u8); FAR_BUCKETS as usize] = [(3, 0), (6, 0), (7, 0), (3, 1), (3, 2)];

/// What a far tile's place keeps: its camera-free facts, made by the far loop's code.
#[derive(Clone, Copy, PartialEq)]
pub struct FarFacts {
    /// Lowest block corner x and z, heights y0 and y1.
    pub org: [i32; 4],
    pub size: i32,
    pub spill: i32,
    pub level: u32,
    pub page: u32,
    pub offset: u32,
    pub behind: bool,
    /// `Cover::Covered(first, last, margin)` with every fade settled, else None.
    pub cover: Option<([i32; 2], [i32; 2], i32)>,
    pub counts: Counts,
    pub clusters: Clusters,
    /// Its records' `origin.w`: `lod_draw_data(level, 2.0)`.
    pub data: i32,
}

impl FarFacts {
    fn entry(&self) -> FarEntry {
        let (cover, margin, cf) = match self.cover {
            Some((f, l, m)) => ([f[0], f[1], l[0], l[1]], m, FAR_ENTRY_COVER),
            None => ([0; 4], 0, 0),
        };
        FarEntry {
            org: self.org,
            size: self.size,
            spill: self.spill,
            level: self.level,
            page: self.page,
            offset: self.offset,
            flags: cf | if self.behind { FAR_ENTRY_BEHIND } else { 0 },
            margin,
            data: self.data,
            cover,
            counts: self.counts,
            cluster_stride: self.clusters.stride,
            // Keep the original FarEntry ABI and persisted tile key. Only
            // packed, GPU-only bounds use the reserved quantization word.
            pad: self.clusters.quantization,
            clusters: self.clusters.bounds,
            forest_bounds: self.clusters.forest_bounds,
        }
    }
}

/// What `cull` wrote: draws (20 bytes each) and their origins (16), one of each for all frames in flight
/// (they run in order on the GPU), and how many records they hold.
struct Out {
    draws: BufferId,
    origins: BufferId,
    capacity: u32,
    mesh: bool,
}

/// Per frame slot: what the CPU's loop counted for the tiles the table held that frame (check mode), and
/// whether that slot's GPU sums are this table's (its buffers weren't made anew since).
#[derive(Default)]
struct Expect {
    per_bucket: Vec<(u32, u32)>,
    held: u32,
    /// Held tiles on a frustum plane's edge (a near tie of the CPU's and the shader's float tests).
    edge: u32,
}

#[derive(Clone, Copy, Default)]
enum Change {
    #[default]
    Clean,
    Flags(u32), // GPU value before this frame's first visibility change
    Full,
}

#[derive(Default)]
pub struct FarTable {
    entries: Vec<FarEntry>,
    facts: Vec<Option<(TileKey, FarFacts)>>,
    slot_of: FxHashMap<TileKey, u32>,
    free: Vec<u32>,
    dirty: Vec<u32>,
    changes: Vec<Change>,
    pub(super) upload_stats: [u64; 4],
    buffer: Option<(BufferId, u32)>,
    /// Places by page, for each bucket's room.
    per_page: Vec<u32>,
    /// This frame's places, in `lod_draw`'s order.
    active: Vec<u32>,
    /// chiacraft (no-draw-count cap): per page how many places became
    /// drawable (newly held, or no longer behind nearer far land) this frame and in the last few (`grown`): a
    /// capped bucket gets room for all their runs, since its last-time count can't know them (`growth`).
    grow_now: Vec<u32>,
    grown: std::collections::VecDeque<Vec<u32>>,
    actives: Vec<(BufferId, u32)>,
    params: Vec<(BufferId, u32)>,
    buckets: Vec<(BufferId, u32)>,
    sums: Vec<(BufferId, u32)>,
    out: Option<Out>,
    /// Per bucket what its slot's culling wrote last time (`CubeTable::seen`'s use, for a GPU without
    /// draw counts), and each bucket's first record and room this frame.
    pub seen: Vec<Option<u32>>,
    /// What capped draws left out (`core:debug_no_draw_count`'s reading, `world_render::CapMiss`).
    pub(crate) cap_miss: super::world_render::CapMiss,
    groups: Vec<(u32, u32, u32)>,
    layout_capacity: Option<u32>,
    expect: Vec<Option<Expect>>,
    /// The last frame's GPU sums read back: drawn quads by level, by ground kind, behind nearer far land.
    pub drawn_level: [u64; 8],
    pub drawn_kind: [u64; 3],
    pub horizon_quads: u64,
    check_logged: Option<std::time::Instant>,
}

impl FarTable {
    /// The first selection gives us a size estimate before any slots exist. Growing
    /// these parallel arrays later can copy several MiB during a single promotion.
    /// Reserve capacity only. Slots are still created and uploaded on demand.
    pub(super) fn reserve_initial(&mut self, slots: usize) {
        if self.entries.capacity() == 0 {
            self.entries.reserve_exact(slots);
            self.facts.reserve_exact(slots);
            self.changes.reserve_exact(slots);
            self.dirty.reserve_exact(slots);
            self.slot_of.reserve(slots);
        }
    }

    /// How many tiles it holds.
    pub fn len(&self) -> usize {
        self.slot_of.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slot_of.is_empty()
    }

    /// Forgets every tile (a setting the facts were made under changed, or the far view started over).
    pub fn clear(&mut self) {
        let keys: Vec<TileKey> = self.slot_of.keys().copied().collect();
        for k in keys {
            self.remove(k);
        }
    }

    /// The tiles it holds.
    pub fn keys(&self) -> impl Iterator<Item = TileKey> + '_ {
        self.slot_of.keys().copied()
    }

    /// The facts kept for `key`, if any.
    pub fn facts(&self, key: TileKey) -> Option<&FarFacts> {
        let &slot = self.slot_of.get(&key)?;
        self.facts[slot as usize].as_ref().map(|f| &f.1)
    }

    /// The place `key` has, if any.
    pub fn slot(&self, key: TileKey) -> Option<u32> {
        self.slot_of.get(&key).copied()
    }

    // A slot can be released, reused and hidden before the next cull.
    // Publish its final state once, with replacement taking precedence.
    fn mark_full(&mut self, slot: u32) {
        let change = &mut self.changes[slot as usize];
        if matches!(*change, Change::Clean) {
            self.dirty.push(slot);
        }
        *change = Change::Full;
    }

    /// Keeps `facts` for `key`: a new place, or the old one written again if they differ.
    pub fn put(&mut self, key: TileKey, facts: FarFacts) -> u32 {
        if let Some(&slot) = self.slot_of.get(&key) {
            let old = self.facts[slot as usize].as_ref().map(|f| f.1);
            if old != Some(facts) {
                if let Some(o) = old {
                    self.page_count(o.page, -1);
                }
                self.page_count(facts.page, 1);
                self.facts[slot as usize] = Some((key, facts));
                self.entries[slot as usize] = facts.entry();
                self.mark_full(slot);
            }
            return slot;
        }
        let slot = self.free.pop().unwrap_or_else(|| {
            self.entries
                .push(FarEntry { flags: FAR_ENTRY_FREE, ..bytemuck::Zeroable::zeroed() });
            self.facts.push(None);
            self.changes.push(Change::Clean);
            self.entries.len() as u32 - 1
        });
        self.page_count(facts.page, 1);
        self.facts[slot as usize] = Some((key, facts));
        self.entries[slot as usize] = facts.entry();
        self.slot_of.insert(key, slot);
        self.mark_full(slot);
        slot
    }

    /// Lets `key`'s place go (the tile was removed or made again, its cover asked again).
    pub fn remove(&mut self, key: TileKey) {
        let Some(slot) = self.slot_of.remove(&key) else { return };
        if let Some((_, f)) = self.facts[slot as usize].take() {
            self.page_count(f.page, -1);
        }
        self.entries[slot as usize].flags = FAR_ENTRY_FREE;
        self.mark_full(slot);
        self.free.push(slot);
    }

    /// Sets whether `key` is behind nearer far land (the horizon cull's set changed).
    pub fn set_behind(&mut self, key: TileKey, behind: bool) {
        let Some(&slot) = self.slot_of.get(&key) else { return };
        if let Some((_, f)) = &mut self.facts[slot as usize]
            && f.behind != behind
        {
            f.behind = behind;
            let page = f.page;
            let i = slot as usize;
            let entry = &mut self.entries[i];
            if matches!(self.changes[i], Change::Clean) {
                self.changes[i] = Change::Flags(entry.flags);
                self.dirty.push(slot);
            }
            entry.flags ^= FAR_ENTRY_BEHIND;
            if !behind {
                self.grow(page);
            }
        }
    }

    fn grow(&mut self, page: u32) {
        let p = page as usize;
        if self.grow_now.len() <= p {
            self.grow_now.resize(p + 1, 0);
        }
        self.grow_now[p] += 1;
    }

    /// chiacraft (no-draw-count cap): the most records `bucket` can have gained since its slot's count was
    /// written: every run of each place that became drawable in its page over the last frames.
    pub fn growth(&self, bucket: u32) -> u32 {
        let (page, slot) = ((bucket / FAR_BUCKETS) as usize, (bucket % FAR_BUCKETS) as usize);
        let tiles: u32 = self
            .grown
            .iter()
            .map(|g| g.get(page).copied().unwrap_or(0))
            .sum();
        tiles.saturating_mul(RUNS[slot])
    }

    fn page_count(&mut self, page: u32, by: i32) {
        let p = page as usize;
        if self.per_page.len() <= p {
            self.per_page.resize(p + 1, 0);
        }
        self.layout_capacity = None;
        self.per_page[p] = self.per_page[p].saturating_add_signed(by);
    }

    /// Take the ordered draw list and return the old allocation to the caller.
    /// The previous implementation cleared every active bit before checking
    /// membership, so every slot counted toward the conservative growth cap.
    /// Keep that bound even for reused slots and sudden changes of view.
    pub fn swap_active(&mut self, slots: &mut Vec<u32>, track_growth: bool) {
        std::mem::swap(&mut self.active, slots);
        // Native indirect counts never use the CPU estimate. When switching
        // back to capped draws, the first frame already counts every active tile.
        if !track_growth {
            return;
        }
        for i in 0..self.active.len() {
            if let Some((_, facts)) = &self.facts[self.active[i] as usize] {
                self.grow(facts.page);
            }
        }
    }

    /// How many places are drawn from the table this frame.
    pub fn active_len(&self) -> usize {
        self.active.len()
    }

    /// A bucket's id: `page * FAR_BUCKETS + slot`.
    pub fn bucket(page: u32, kind: u8, layer: u8) -> Option<u32> {
        SLOTS
            .iter()
            .position(|&s| s == (kind, layer))
            .map(|s| page * FAR_BUCKETS + s as u32)
    }

    fn upload(&mut self, gpu: &mut dyn Backend) {
        let n = self.entries.len() as u32;
        if self.buffer.is_none_or(|b| b.1 < n.max(1)) {
            // chiacraft (rf2, 12-11): each GPU call timed for a slow record's line, the grow logged with
            // `core:stall_watchdog`.
            let t = std::time::Instant::now();
            let old = self.buffer.map(|b| b.1);
            let span = crate::diag::span("far table/grow: destroy");
            if let Some((b, _)) = self.buffer.take() {
                gpu.destroy_buffer(b);
            }
            drop(span);
            // Match the initial CPU reservation so crossing a power of two doesn't
            // force us to re-upload every live entry. Subsequent growth is unchanged.
            let initial = self.entries.capacity().min(16_384) as u32;
            let cap = n.max(1024).max(initial).next_power_of_two();
            let span = crate::diag::span("far table/grow: create");
            let b = gpu.create_buffer(cap as u64 * ENTRY_BYTES, usage::STORAGE, "far table");
            drop(span);
            let span = crate::diag::span("far table/grow: write");
            if n > 0 {
                gpu.write_buffer(b, 0, bytemuck::cast_slice(&self.entries));
            }
            drop(span);
            if crate::diag::watchdog_on() {
                log::info!(
                    target: "load",
                    "far table grow: {} -> {cap} places ({} KB), {n} written, {:.2} ms",
                    old.map_or("none".into(), |o| o.to_string()),
                    (cap as u64 * ENTRY_BYTES) >> 10,
                    t.elapsed().as_secs_f64() * 1000.0
                );
            }
            self.buffer = Some((b, cap));
            for slot in self.dirty.drain(..) {
                self.changes[slot as usize] = Change::Clean;
            }
            self.upload_stats = [t.elapsed().as_micros() as u64, u64::from(n > 0), n as u64 * ENTRY_BYTES, 0];
            return;
        }
        let t = std::time::Instant::now();
        let _span = crate::diag::span("far table/writes");
        let (mut writes, mut bytes) = (0u32, 0u64);
        let Some((buffer, _)) = self.buffer else { return };
        let mut flags_only = 0;
        // A horizon change needs only the flags word. Keep full entries
        // together for contiguous copies. Never defer a newly visible tile.
        self.dirty.retain(|&slot| {
            let i = slot as usize;
            match std::mem::take(&mut self.changes[i]) {
                Change::Full => true,
                Change::Flags(old) if old != self.entries[i].flags => {
                    let offset = slot as u64 * ENTRY_BYTES + std::mem::offset_of!(FarEntry, flags) as u64;
                    gpu.write_buffer(buffer, offset, bytemuck::bytes_of(&self.entries[i].flags));
                    flags_only += 1;
                    false
                }
                _ => false,
            }
        });
        self.dirty.sort_unstable();
        for group in self.dirty.chunk_by(|a, b| *b == *a + 1) {
            let first = group[0] as usize;
            let run = &self.entries[first..first + group.len()];
            gpu.write_buffer(buffer, first as u64 * ENTRY_BYTES, bytemuck::cast_slice(run));
            writes += 1;
            bytes += run.len() as u64 * ENTRY_BYTES;
        }
        self.dirty.clear();
        bytes += flags_only * 4;
        let elapsed = t.elapsed();
        self.upload_stats = [elapsed.as_micros() as u64, writes as u64 + flags_only, bytes, flags_only];
        let ms = elapsed.as_secs_f64() * 1000.0;
        if crate::diag::watchdog_on() && (ms >= 5.0 || bytes >= 1 << 20) {
            log::info!(target: "load", "far table writes: {writes} ranges, {flags_only} flags, {} KB, {ms:.2} ms", bytes >> 10);
        }
    }

    /// The buckets' first records and room: each page's places times the most runs a tile writes there.
    fn layout(&mut self) -> u32 {
        if let Some(needed) = self.layout_capacity {
            return needed;
        }
        self.groups.clear();
        let mut base = 0;
        for &n in &self.per_page {
            for runs in RUNS {
                let room = n * runs;
                self.groups.push((base, room, 0));
                base += room;
            }
        }
        self.layout_capacity = Some(base.max(1));
        base.max(1)
    }

    /// Uploads what changed and dispatches `far_cull` for this frame's places (`set_active`), reading back
    /// first what this frame slot's last culling counted. `params.count` and `params.pages` are set here.
    #[allow(clippy::too_many_arguments)]
    pub fn cull(
        &mut self,
        gpu: &mut dyn Backend,
        list: &mut CommandList,
        slot: usize,
        pipe: PipelineId,
        view: BufferId,
        depths: Option<BufferId>,
        mut params: FarParams,
    ) {
        let span = crate::diag::span("far table/upload");
        self.upload(gpu);
        drop(span);
        // This frame's growth joins the last frames' (as many as are in flight, and this one): a slot's count is
        // that many frames old.
        self.grown.push_back(std::mem::take(&mut self.grow_now));
        while self.grown.len() > gpu.frames_in_flight() + 1 {
            self.grown.pop_front();
        }
        let needed = self.layout();
        let mesh = gpu.mesh_draw_count();
        if self.out.as_ref().is_none_or(|o| o.capacity < needed || o.mesh != mesh) {
            let _span = crate::diag::span("far table/grow out");
            if crate::diag::watchdog_on() {
                log::info!(
                    target: "load",
                    "far table out grow: {} -> {} records",
                    self.out.as_ref().map_or("none".into(), |o| o.capacity.to_string()),
                    needed.next_power_of_two().max(4096)
                );
            }
            if let Some(o) = self.out.take() {
                gpu.destroy_buffer(o.draws);
                gpu.destroy_buffer(o.origins);
            }
            let capacity = needed.next_power_of_two().max(4096);
            self.out = Some(Out {
                mesh,
                draws: gpu.create_buffer(capacity as u64 * if mesh { 32 } else { 20 }, usage::INDIRECT | usage::STORAGE, "far table draws"),
                origins: gpu.create_buffer(capacity as u64 * if mesh { 32 } else { 16 }, usage::STORAGE, "far table origins"),
                capacity,
            });
        }
        let Some((out_draws, out_origins)) = self.out.as_ref().map(|o| (o.draws, o.origins)) else { return };
        let nb = self.groups.len();
        let frame_bufs = crate::diag::span("far table/frame buffers");
        let before = self.buckets.get(slot).map(|b| b.0);
        let buckets = crate::gpu_layout::frame_buffer(
            gpu,
            &mut self.buckets,
            slot,
            nb.max(1) as u32,
            8,
            usage::STORAGE | usage::INDIRECT,
            "far table buckets",
        );
        let sums_words = FAR_SUMS_BUCKETS + 2 * nb as u32;
        let before_sums = self.sums.get(slot).map(|b| b.0);
        let sums = crate::gpu_layout::frame_buffer(gpu, &mut self.sums, slot, sums_words, 4, usage::STORAGE, "far table sums");
        // What this slot's culling wrote last time (its frame is done on the GPU by now).
        {
            let same = before == Some(buckets);
            let words: &mut [u32] = bytemuck::cast_slice_mut(gpu.mapped(buckets));
            self.seen.resize(nb, None);
            self.cap_miss
                .check(slot, same.then(|| (0..nb).map(|id| words[id * 2])));
            for (id, seen) in self.seen.iter_mut().enumerate() {
                *seen = same.then(|| words[id * 2]);
            }
            for (id, g) in self.groups.iter().enumerate() {
                words[id * 2] = 0;
                words[id * 2 + 1] = g.0;
            }
        }
        {
            let same = before_sums == Some(sums);
            self.expect
                .resize_with(gpu.frames_in_flight().max(slot + 1), || None);
            let expect = self.expect[slot].take();
            let words: &mut [u32] = bytemuck::cast_slice_mut(gpu.mapped(sums));
            if same {
                self.drawn_level = std::array::from_fn(|l| words[l] as u64);
                self.drawn_kind = std::array::from_fn(|k| words[8 + k] as u64);
                self.horizon_quads = words[11] as u64;
                if crate::settings::gpu_probes() {
                    log::info!(target: "frame", "FARVIS1 candidates={:?} submitted={:?} eligible={} rejected={}",
                        &words[..8], &words[14..22], words[12], words[13]);
                    let triangles = words[14..22].iter().map(|&n| u64::from(n) * 2).sum::<u64>();
                    log::info!(target: "frame", "FARGEOM1 slot={slot} triangles={triangles} forest={} outside={} mesh_groups={} mesh_quads={}",
                        words[22], words[23], words[24], words[25]);
                }
                if let Some(e) = expect {
                    self.compare(&e, words);
                }
            }
            words[..sums_words as usize].fill(0);
        }
        let actives = crate::gpu_layout::frame_buffer(
            gpu,
            &mut self.actives,
            slot,
            self.active.len().max(1) as u32,
            4,
            usage::STORAGE,
            "far table active",
        );
        gpu.mapped(actives)[..self.active.len() * 4].copy_from_slice(bytemuck::cast_slice(&self.active));
        params.count = self.active.len() as u32;
        params.pages = self.per_page.len() as u32;
        params.pad[0] = self.mesh_capacity().unwrap_or(0);
        let pbuf = crate::gpu_layout::frame_buffer(
            gpu,
            &mut self.params,
            slot,
            1,
            size_of::<FarParams>() as u64,
            usage::STORAGE,
            "far table params",
        );
        gpu.mapped(pbuf)[..size_of::<FarParams>()].copy_from_slice(bytemuck::bytes_of(&params));
        drop(frame_bufs);
        let Some((table, _)) = self.buffer else { return };
        use crate::gpu_layout::bind::far_cull as b;
        // Drawn by count draws (`DrawIndexedIndirectCount`), which a backend without them compacts
        // (`render::count_draws`), as the cube table's (`world_render::INDIRECT_COUNT`).
        list.push(Cmd::Barrier);
        list.pipeline(pipe);
        list.bind(b::VIEW, view);
        list.bind(b::FAR, pbuf);
        list.bind(b::TABLE, table);
        list.bind(b::PLACES, actives);
        list.bind(b::BUCKETS, buckets);
        list.bind(b::OUT_DRAWS, out_draws);
        list.bind(b::OUT_ORIGINS, out_origins);
        list.bind(b::SUMS, sums);
        // Bound whether the shader reads it or not: by one written anyway (a buffer read in one binding
        // can't be written in another).
        list.bind(b::DEPTHS, depths.unwrap_or(sums));
        list.push(Cmd::Dispatch { x: (self.active.len() as u32).div_ceil(64).max(1), y: 1, z: 1 });
        list.push(Cmd::Barrier);
    }

    // The tail arrays share the indexed buffers. No extra descriptor slots.
    pub fn mesh_capacity(&self) -> Option<u32> {
        self.out.as_ref().filter(|o| o.mesh).map(|o| o.capacity)
    }

    /// The buckets with room, as draws: (kind, layer, page, bucket, first record, room).
    pub fn groups(&self) -> impl Iterator<Item = (u8, u8, u32, u32, u32, u32)> + '_ {
        self.groups
            .iter()
            .enumerate()
            .filter(|(_, g)| g.1 > 0)
            .map(|(id, g)| {
                let (kind, layer) = SLOTS[id % FAR_BUCKETS as usize];
                (kind, layer, (id / FAR_BUCKETS as usize) as u32, id as u32, g.0, g.1)
            })
    }

    /// The draws and origins `cull` writes, and the buckets' counts for this slot (8 bytes each: count,
    /// first record), for count draws.
    pub fn out(&self, slot: usize) -> Option<(BufferId, BufferId, BufferId)> {
        let o = self.out.as_ref()?;
        Some((o.draws, o.origins, self.buckets.get(slot)?.0))
    }

    /// chiacraft (`core:far_gpu_table_check`): what the CPU's far loop counted this frame for the tiles the
    /// table held, per bucket (records, quads), compared with the GPU's when this slot comes round again.
    pub fn expect(&mut self, slot: usize, per_bucket: Vec<(u32, u32)>, held: u32, edge: u32) {
        if self.expect.len() <= slot {
            self.expect.resize_with(slot + 1, || None);
        }
        self.expect[slot] = Some(Expect { per_bucket, held, edge });
    }

    fn compare(&mut self, e: &Expect, words: &[u32]) {
        let nb = self.groups.len().max(e.per_bucket.len());
        let mut diffs = Vec::new();
        let (mut cpu_q, mut gpu_q) = (0u64, 0u64);
        // With `far_cull.wgsl`'s frustum margin the GPU may keep a tile the CPU drops, never the reverse:
        // a bucket the GPU has less in is the case that could show as a hole.
        let mut below = 0u32;
        for id in 0..nb {
            let cpu = e.per_bucket.get(id).copied().unwrap_or((0, 0));
            let at = FAR_SUMS_BUCKETS as usize + 2 * id;
            let gpu = (words.get(at).copied().unwrap_or(0), words.get(at + 1).copied().unwrap_or(0));
            cpu_q += cpu.1 as u64;
            gpu_q += gpu.1 as u64;
            if cpu != gpu {
                below += u32::from(gpu.0 < cpu.0 || gpu.1 < cpu.1);
                let (kind, layer) = SLOTS[id % FAR_BUCKETS as usize];
                diffs.push(format!("p{} k{kind} l{layer}: cpu {}/{} gpu {}/{}", id / FAR_BUCKETS as usize, cpu.0, cpu.1, gpu.0, gpu.1));
            }
        }
        let due = self
            .check_logged
            .is_none_or(|t| t.elapsed().as_secs_f32() >= 1.0);
        if !diffs.is_empty() || due {
            self.check_logged = Some(std::time::Instant::now());
            log::info!(
                target: "lod",
                "far table check: {} tiles held ({} on a frustum edge), {} buckets differ (records/quads; {below} with the GPU below the CPU), quads cpu {cpu_q} gpu {gpu_q}{}{}",
                e.held,
                e.edge,
                diffs.len(),
                if diffs.is_empty() { "" } else { ": " },
                diffs.iter().take(8).cloned().collect::<Vec<_>>().join(", "),
            );
        }
    }

    pub fn destroy(&mut self, gpu: &mut dyn Backend) {
        if let Some((b, _)) = self.buffer.take() {
            gpu.destroy_buffer(b);
        }
        if let Some(o) = self.out.take() {
            gpu.destroy_buffer(o.draws);
            gpu.destroy_buffer(o.origins);
        }
        for (b, _) in self
            .actives
            .drain(..)
            .chain(self.params.drain(..))
            .chain(self.buckets.drain(..))
            .chain(self.sums.drain(..))
        {
            gpu.destroy_buffer(b);
        }
    }
}

/// chiacraft (far-gpu-table): `core:far_gpu_table` (on): settled far tiles drawn from the GPU's table.
pub fn far_gpu_table() -> bool {
    crate::config::try_by_name("core:far_gpu_table").is_some_and(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (far-gpu-table): `core:far_gpu_table_check` (off, debug): both paths, the GPU's not drawn,
/// their counts compared in the log.
pub fn far_gpu_table_check() -> bool {
    crate::config::try_by_name("core:far_gpu_table_check").is_some_and(|id| crate::config::get(id) != 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(page: u32) -> FarFacts {
        FarFacts {
            org: [0, 0, 60, 70],
            size: 32,
            spill: 1,
            level: 0,
            page,
            offset: 0,
            behind: false,
            cover: None,
            counts: [[1; 6]; 5],
            clusters: Clusters::default(),
            data: 0,
        }
    }

    #[test]
    fn places_are_reused_and_pages_counted() {
        let mut t = FarTable::default();
        let (a, b) = (TileKey { level: 0, x: 0, z: 0 }, TileKey { level: 0, x: 1, z: 0 });
        let sa = t.put(a, facts(0));
        t.put(b, facts(2));
        assert_eq!(t.per_page, vec![1, 0, 1]);
        t.remove(a);
        assert_eq!(t.per_page[0], 0);
        assert_eq!(t.put(TileKey { level: 1, x: 0, z: 0 }, facts(0)), sa);
        assert_eq!(t.layout(), 2 * RUNS.iter().sum::<u32>());
        assert_eq!(FarTable::bucket(2, 3, 2), Some(2 * FAR_BUCKETS + 4));
        assert_eq!(FarTable::bucket(0, 5, 0), None);
    }
}
