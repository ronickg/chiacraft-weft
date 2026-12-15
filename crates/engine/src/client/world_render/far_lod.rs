//! The coarsest unedited tiles. Only the tile jobs cross to the GPU. The
//! compute pass generates compact faces and the indirect draws that use them.

use glam::IVec3;
use rustc_hash::{FxHashMap, FxHashSet};
use weft_render::*;

use crate::client::lod::TileKey;
use crate::gpu_layout::terrain::{binding, far_lod as layout};

// chiacraft (far-tree-cover #9): with the tree layer after the samples (`layout::TILE`).
pub(in crate::client) const TILE_WORDS: u32 = layout::TILE;
pub(super) const TILE_BYTES: u64 = TILE_WORDS as u64 * 4;
/// chiacraft (gpu-land tiles, `core:terrain_check`): a tile buffer's word after its own, set when
/// one of its samples' GPU landform differs from its CPU-made height (`terrain.wgsl` `lod_far`).
const CHECK_BYTES: u64 = 16;

/// chiacraft (far-slab, 12-07, CPU offload #4): a slot's bytes in a page, the tile's rounded up
/// to the largest storage offset alignment Vulkan allows, so the compute binds its own range.
const SLOT_BYTES: u64 = TILE_BYTES.next_multiple_of(256);
const _: () = assert!(SLOT_BYTES >= TILE_BYTES + CHECK_BYTES);
/// Slots a page: one buffer made for this many tiles (~2.3 MB).
const PAGE_SLOTS: u32 = 32;
/// A range record a tile made this frame: lowest, highest, how far its groves reach out, made.
const RANGE_WORDS: u64 = 4;

/// chiacraft (far-slab): `core:far_slab`, GPU-made far tiles kept in slots of shared pages and
/// drawn with one bind a page and a frustum test by their height range; off: a buffer a tile,
/// bound a tile and every tile drawn (upstream). Read when a tile is placed, and each draw.
pub(in crate::client) fn slab_on() -> bool {
    crate::config::try_by_name("core:far_slab").is_none_or(|id| crate::config::get(id) != 0.0)
}

/// Where a far tile's words are: its own buffer (`page` `u32::MAX`) or slot `index` of a page.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Slot {
    buffer: BufferId,
    page: u32,
    index: u32,
}

impl Slot {
    fn own(buffer: BufferId) -> Self {
        Self { buffer, page: u32::MAX, index: 0 }
    }

    fn at(self) -> u64 {
        if self.page == u32::MAX { 0 } else { u64::from(self.index) * SLOT_BYTES }
    }

    fn base_words(self) -> u32 {
        (self.at() / 4) as u32
    }
}

struct Page {
    buffer: BufferId,
    free: Vec<u32>,
    /// Slots holding a tile or waiting out the frames that may still draw one.
    used: u32,
}

/// The frustum test's camera: `projection_planes` of the view, and the camera's cube and its
/// place in it (`WorldRenderer::draw`'s `cam_cube`, `cam_frac`).
pub(in crate::client) struct FarCull {
    pub planes: [glam::Vec4; 4],
    pub cam_cube: IVec3,
    pub cam_frac: glam::Vec3,
}

#[derive(Default)]
pub(in crate::client) struct FarLod {
    pipes: Option<[PipelineId; 2]>,
    /// chiacraft (far-tree-cover #9, 12-07): the tiles' groves (`vs_forest_far`, `fs_forest`).
    trees: Option<PipelineId>,
    tiles: FxHashMap<TileKey, Slot>,
    /// chiacraft: with its CPU-made features' heights (`terrain_gpu::tile_custom`).
    /// Tiles to make: key, slot, CPU-made heights, the level word's flags (`add`: bit 8 the CPU
    /// writes its groves, bit 9 they aren't in yet).
    build: Vec<(TileKey, Slot, Vec<i32>, i32)>,
    retired: Vec<BufferId>,
    jobs: Vec<(BufferId, u32)>,
    description: Option<BufferId>,
    /// chiacraft (gpu-land tiles, `core:terrain_check`): tiles made with check words, and how
    /// many more frames before theirs can be read.
    checks: Vec<(TileKey, Slot, usize)>,
    /// chiacraft (far-tree-cover, 12-07): tiles whose groves the CPU writes (`set_trees`), and
    /// groves that came before their tile.
    cpu_trees: FxHashSet<TileKey>,
    early_trees: FxHashMap<TileKey, Vec<[u32; 4]>>,
    /// chiacraft (far-slab, 12-07): the pages and the slots let go, with the frames left before
    /// they are free (a frame in flight may still draw them).
    pages: Vec<Option<Page>>,
    retired_slots: Vec<(u32, u32, usize)>,
    /// Per frame slot: the range records its frame's tiles wrote (`usage::READBACK`), and whose.
    range_out: Vec<(BufferId, u32)>,
    range_wait: Vec<Vec<(TileKey, Slot)>>,
    /// Each tile's height range (lowest, highest, how far its groves reach past its sides), from
    /// the GPU's records and the CPU's groves (`cpu_tree_box`), for the frustum test.
    ranges: FxHashMap<TileKey, [i32; 3]>,
    cpu_tree_box: FxHashMap<TileKey, [i32; 3]>,
    /// Counts since the last `far slab:` line (`load` debug, every 10 s): pages made, tiles drawn
    /// and culled, draws of a tile without its range yet.
    stats: std::cell::Cell<[u64; 4]>,
    stats_at: Option<std::time::Instant>,
    /// chiacraft (far-tree-cover, 12-07): tiles made before their groves came (shown at the cap),
    /// with their CPU-made heights: made again with their groves' floor when the groves come
    /// (ftc19own1: a capped hill kept its bare, shaded floor for 85 s, pink-brown at detail 1).
    waiting: FxHashMap<TileKey, Vec<i32>>,
}

/// chiacraft (far-tree-cover, 12-07): a far job's level word flags (`terrain.wgsl` `lod_far`).
const CPU_TREES: i32 = 1 << 8;
const GROVES_WAIT: i32 = 1 << 9;

impl FarLod {
    pub fn reload(&mut self, gpu: &mut dyn Backend, shader: &Shader) {
        if let Some(old) = self.pipes.take() {
            for p in old {
                gpu.destroy_pipeline(p);
            }
        }
        if let Some(old) = self.trees.take() {
            gpu.destroy_pipeline(old);
        }
        if ["vs_lod_far", "fs_lod_far", "fs_lod_far_water"]
            .iter()
            .any(|&entry| !shader.module.entry_points.iter().any(|e| e.name == entry))
            || crate::app::api::launch_options().contains_key("legacy-lod")
        {
            return;
        }
        let mut make = |label, fragment, write, blend| {
            gpu.create_pipeline(&PipelineDesc {
                label,
                shader,
                vertex: "vs_lod_far",
                fragment: Some(fragment),
                color: Some(crate::post::world_format()),
                depth: Some(DepthState { write, compare: Compare::GreaterEqual }),
                blend,
                cull_back: true,
                topology: Topology::Triangles,
                motion: crate::post::motion(),
            })
        };
        match make("far lod ground", "fs_lod_far", true, Blend::None) {
            Ok(land) => match make("far lod water", "fs_lod_far_water", false, Blend::Alpha) {
                Ok(water) => self.pipes = Some([land, water]),
                Err(e) => {
                    log::warn!("far LOD water: {e}");
                    gpu.destroy_pipeline(land);
                }
            },
            Err(e) => log::warn!("far LOD ground: {e}"),
        }
        if self.pipes.is_some()
            && ["vs_forest_far", "fs_forest"]
                .iter()
                .all(|&entry| shader.module.entry_points.iter().any(|e| e.name == entry))
        {
            match gpu.create_pipeline(&PipelineDesc {
                label: "far lod trees",
                shader,
                vertex: "vs_forest_far",
                fragment: Some("fs_forest"),
                color: Some(crate::post::world_format()),
                depth: Some(DepthState { write: true, compare: Compare::GreaterEqual }),
                blend: Blend::None,
                cull_back: false,
                topology: Topology::Triangles,
                motion: crate::post::motion(),
            }) {
                Ok(p) => self.trees = Some(p),
                Err(e) => log::warn!("far LOD trees: {e}"),
            }
        }
    }

    pub fn enabled(&self) -> bool {
        self.pipes.is_some()
    }

    /// A tile to make. `cpu_trees`: its groves come from the CPU (`lod::Forest::far_records`,
    /// `set_trees`), none till then, and `lod_far` leaves its trees region alone.
    pub fn add(&mut self, gpu: &mut dyn Backend, key: TileKey, custom: Vec<i32>, cpu_trees: bool) -> bool {
        // chiacraft (gpu-land tiles): read back too under `core:terrain_check` (its check word),
        // in a buffer of its own (a page is not read back).
        let check = crate::client::terrain_gpu::checking() && crate::client::terrain_gpu::gpu_land_tiles_on();
        let slot = if slab_on() && !check {
            let Some(slot) = self.take_slot(gpu) else { return false };
            slot
        } else {
            let (bytes, extra) = if check { (TILE_BYTES + CHECK_BYTES, usage::READBACK) } else { (TILE_BYTES, 0) };
            let Some(buffer) = gpu.try_create_buffer(bytes, usage::STORAGE | usage::INDIRECT | extra, "far LOD tile") else { return false };
            Slot::own(buffer)
        };
        if let Some(old) = self.tiles.insert(key, slot) {
            self.retire(old);
        }
        self.ranges.remove(&key);
        self.cpu_tree_box.remove(&key);
        self.waiting.remove(&key);
        let mut flags = 0;
        if cpu_trees {
            self.cpu_trees.insert(key);
            flags = CPU_TREES;
            match self.early_trees.remove(&key) {
                Some(trees) => self.write_trees(gpu, key, slot, &trees),
                // Shown at the cap: canopy colour till they come (`set_trees`), never bare ground.
                None => {
                    self.write_trees(gpu, key, slot, &[]);
                    flags |= GROVES_WAIT;
                    self.waiting.insert(key, custom.clone());
                }
            }
        } else {
            self.cpu_trees.remove(&key);
        }
        self.build.push((key, slot, custom, flags));
        true
    }

    /// chiacraft (far-slab): a free slot, the lowest page first (so the high ones empty and go,
    /// `collect`); a new page when none is free.
    fn take_slot(&mut self, gpu: &mut dyn Backend) -> Option<Slot> {
        if !self.pages.iter().flatten().any(|p| !p.free.is_empty()) {
            self.grow(gpu)?;
        }
        let (n, page) = self
            .pages
            .iter_mut()
            .enumerate()
            .find_map(|(n, p)| p.as_mut().filter(|p| !p.free.is_empty()).map(|p| (n, p)))?;
        let index = page.free.pop()?;
        page.used += 1;
        Some(Slot { buffer: page.buffer, page: n as u32, index })
    }

    fn grow(&mut self, gpu: &mut dyn Backend) -> Option<()> {
        let buffer = gpu.try_create_buffer(SLOT_BYTES * u64::from(PAGE_SLOTS), usage::STORAGE | usage::INDIRECT, "far LOD tiles")?;
        // Popped from the end: slot 0 first.
        let page = Page { buffer, free: (0..PAGE_SLOTS).rev().collect(), used: 0 };
        match self.pages.iter().position(Option::is_none) {
            Some(n) => self.pages[n] = Some(page),
            None => self.pages.push(Some(page)),
        }
        let mut st = self.stats.get();
        st[0] += 1;
        self.stats.set(st);
        log::debug!(target: "load", "far slab: page made, {} pages", self.pages.iter().flatten().count());
        Some(())
    }

    fn retire(&mut self, old: Slot) {
        if old.page == u32::MAX {
            self.retired.push(old.buffer);
        } else {
            self.retired_slots.push((old.page, old.index, 0));
        }
    }

    pub fn bytes_except(&self, key: TileKey) -> usize {
        (self.tiles.len() - usize::from(self.tiles.contains_key(&key))) * TILE_BYTES as usize
    }

    /// chiacraft (lod-ab): every far tile's bytes.
    pub fn bytes(&self) -> usize {
        self.tiles.len() * TILE_BYTES as usize
    }

    /// chiacraft (far-tree-cover, 12-07): tile `key`'s groves as the CPU made them (atlases as
    /// texture indices), into its trees region; kept for it if it isn't here yet.
    pub fn set_trees(&mut self, gpu: &mut dyn Backend, key: TileKey, trees: Vec<[u32; 4]>) {
        match self.tiles.get(&key) {
            Some(&slot) if self.cpu_trees.contains(&key) => {
                self.write_trees(gpu, key, slot, &trees);
                // Its ground again, with the floor under its groves, drawn from the same frame.
                if let Some(custom) = self.waiting.remove(&key) {
                    match self.build.iter_mut().find(|b| b.0 == key && b.1 == slot) {
                        Some(b) => b.3 &= !GROVES_WAIT,
                        None => self.build.push((key, slot, custom, CPU_TREES)),
                    }
                }
            }
            Some(_) => {}
            // Its ground is on its way (the caller checked the tile is wanted); kept till `add`,
            // dropped by `remove`. Bounded all the same over a long flight.
            None => {
                if self.early_trees.len() >= 1024 {
                    self.early_trees.clear();
                }
                self.early_trees.insert(key, trees);
            }
        }
    }

    /// chiacraft (TP1 remake swap, 12-11): groves for the tile's next `add`, kept aside even while the tile is
    /// here (`set_trees` would write them into the slot shown now).
    pub fn set_next_trees(&mut self, key: TileKey, trees: Vec<[u32; 4]>) {
        if self.early_trees.len() >= 1024 {
            self.early_trees.clear();
        }
        self.early_trees.insert(key, trees);
    }

    /// chiacraft (far-tree-cover, 12-07): a tile's trees region, its draw's args then the groves;
    /// chiacraft (far-slab): and how high, low and wide out they reach (as `lod_far`'s).
    fn write_trees(&mut self, gpu: &mut dyn Backend, key: TileKey, slot: Slot, trees: &[[u32; 4]]) {
        let n = trees.len().min(layout::TREES as usize);
        let mut words = Vec::with_capacity(4 + n * 4);
        words.extend_from_slice(&[n as u32 * 6, 1, 0, 0]);
        words.extend(trees[..n].iter().flatten());
        gpu.write_buffer(slot.buffer, slot.at() + u64::from(layout::TREES_AT) * 4, bytemuck::cast_slice(&words));
        let mut reach = [i32::MAX, i32::MIN, 0];
        for t in &trees[..n] {
            let half = ((t[1] >> 16) & 255) as f32 * 0.5;
            let out = (1.75 * half.max(f32::from_bits(t[2]))).ceil() as i32;
            let middle = i32::from(t[1] as u16 as i16) + half as i32;
            reach = [reach[0].min(middle - out - 1), reach[1].max(middle + out + 1), reach[2].max(out)];
        }
        if n > 0 {
            self.cpu_tree_box.insert(key, reach);
        } else {
            self.cpu_tree_box.remove(&key);
        }
    }

    pub fn remove(&mut self, key: TileKey) {
        self.cpu_trees.remove(&key);
        self.early_trees.remove(&key);
        self.ranges.remove(&key);
        self.cpu_tree_box.remove(&key);
        self.waiting.remove(&key);
        if let Some(old) = self.tiles.remove(&key) {
            self.retire(old);
        }
    }

    /// chiacraft (rf1, `core:lod_desc_early`): the far description is on the GPU already.
    pub fn has_description(&self) -> bool {
        self.description.is_some()
    }

    /// chiacraft (rf1): tiles wait to be made (`prepare` would dispatch).
    pub fn has_build(&self) -> bool {
        !self.build.is_empty()
    }

    pub fn invalidate_description(&mut self, gpu: &mut dyn Backend) {
        if let Some(old) = self.description.take() {
            gpu.destroy_buffer(old);
        }
    }

    pub fn collect(&mut self, gpu: &mut dyn Backend) {
        for old in self.retired.drain(..) {
            gpu.destroy_buffer(old);
        }
        // chiacraft (far-slab): a slot let go is free once no frame in flight can draw it.
        let wait = gpu.frames_in_flight() + 1;
        let pages = &mut self.pages;
        self.retired_slots.retain_mut(|(page, index, frames)| {
            *frames += 1;
            if *frames <= wait {
                return true;
            }
            if let Some(Some(p)) = pages.get_mut(*page as usize) {
                p.free.push(*index);
                p.used -= 1;
            }
            false
        });
        // An empty page goes when the others have a page's worth free; a quiet frame (nothing to
        // make) adds one ahead when fewer than a quarter page is free.
        let free: usize = self.pages.iter().flatten().map(|p| p.free.len()).sum();
        if let Some(n) = self
            .pages
            .iter()
            .rposition(|p| p.as_ref().is_some_and(|p| p.used == 0))
            .filter(|_| free >= 2 * PAGE_SLOTS as usize)
        {
            if let Some(p) = self.pages[n].take() {
                gpu.destroy_buffer(p.buffer);
            }
            while self.pages.last().is_some_and(Option::is_none) {
                self.pages.pop();
            }
        } else if self.build.is_empty() && !self.pages.is_empty() && free < PAGE_SLOTS as usize / 4 && slab_on() {
            let _ = self.grow(gpu);
        }
        self.log_stats();
    }

    fn log_stats(&mut self) {
        if self.stats_at.is_some_and(|t| t.elapsed().as_secs() < 10) || !log::log_enabled!(target: "load", log::Level::Debug) {
            return;
        }
        self.stats_at = Some(std::time::Instant::now());
        let [made, drawn, culled, unknown] = self.stats.take();
        let pages = self.pages.iter().flatten().count();
        let own = self.tiles.values().filter(|s| s.page == u32::MAX).count();
        log::debug!(
            target: "load",
            "far slab: {} tiles ({own} in own buffers), {pages} pages ({} MB), {made} pages made; draws {drawn}, culled {culled}, {unknown} without a range yet (since the last line)",
            self.tiles.len(),
            (pages as u64 * SLOT_BYTES * u64::from(PAGE_SLOTS)) >> 20,
        );
    }

    pub fn prepare(
        &mut self,
        gpu: &mut dyn Backend,
        early: &mut CommandList,
        slot: usize,
        compute: PipelineId,
        palette: usize,
        custom: usize,
        land: bool,
        description: impl FnOnce() -> Vec<i32>,
    ) {
        self.read_checks(gpu);
        self.read_ranges(gpu, slot);
        self.build
            .retain(|(key, at, ..)| self.tiles.get(key) == Some(at));
        if self.build.is_empty() {
            return;
        }
        // chiacraft (far-slab): where this frame's tiles leave their height range, read when this
        // frame slot comes round (`read_ranges`). `lod_far` always writes there: without it, the
        // tiles wait.
        let Some(ranges) = self.range_buffer(gpu, slot, self.build.len()) else { return };
        let desc = *self.description.get_or_insert_with(|| {
            let words = description();
            let desc = gpu.create_buffer((words.len() * 4) as u64, usage::STORAGE, "far LOD terrain and colors");
            gpu.write_buffer(desc, 0, bytemuck::cast_slice(&words));
            desc
        });
        // chiacraft: a job's four words, then its samples' CPU-made heights per such feature;
        // chiacraft (gpu-land tiles): then a word per sample with where its group's land tables
        // start, the tables after all the jobs (`terrain_gpu::place_job`).
        let mode = crate::client::terrain_gpu::land_mode(land);
        let land_words = if mode != 0 { layout::SAMPLES as usize } else { 0 };
        let stride = 4 + custom * layout::SAMPLES as usize + land_words;
        let mut all = vec![0i32; self.build.len() * stride];
        for (i, (key, _, heights, flags)) in self.build.iter().enumerate() {
            let o = key.origin();
            let r = i * stride;
            // chiacraft (far-tree-cover, 12-07): the level word's bit 8, the CPU wrote the groves;
            // bit 9, they aren't in yet; chiacraft (far-slab): bits 16-31, its range record + 1 (`read_ranges`).
            let range = if i + 1 < 1 << 15 { (i as i32 + 1) << 16 } else { 0 };
            let level = key.level as i32 | flags | range;
            // chiacraft (farwater-depth): the palette word's top bit asks for flat water (`core:far_water_depth` off).
            let flat = if crate::client::lod::water_depth() { 0 } else { i32::MIN };
            all[r..r + 4].copy_from_slice(&[o.x, o.y, level, palette as i32 | flat]);
            crate::client::terrain_gpu::place_job(&mut all, r + 4, stride - 4, land_words, heights);
        }
        let jobs = crate::gpu_layout::frame_buffer(gpu, &mut self.jobs, slot, all.len() as u32, 4, usage::STORAGE, "far LOD jobs");
        {
            let words: &mut [i32] = bytemuck::cast_slice_mut(gpu.mapped(jobs));
            words[..all.len()].copy_from_slice(&all);
        }
        early.pipeline(compute);
        early.bind(binding::DESC, desc);
        early.bind(binding::JOBS, jobs);
        early.bind(binding::RANGE, ranges);
        log::debug!(target: "load", "far lod dispatch {} tiles", self.build.len());
        let check = mode == 3;
        for (index, (key, at, ..)) in self.build.drain(..).enumerate() {
            if index + 1 < 1 << 15 {
                self.range_wait[slot].push((key, at));
            }
            if check && at.page == u32::MAX {
                let buffer = at.buffer;
                early.push(Cmd::FillBuffer { buffer, offset: TILE_BYTES, size: CHECK_BYTES, value: 0 });
                early.push(Cmd::Barrier);
                self.checks.push((key, at, gpu.frames_in_flight() + 1));
                early.pipeline(compute);
                early.bind(binding::DESC, desc);
                early.bind(binding::JOBS, jobs);
                early.bind(binding::RANGE, ranges);
            }
            if at.page == u32::MAX {
                early.bind(binding::OUT, at.buffer);
            } else {
                // The whole slot: a check word (`core:terrain_check` turned on since it was
                // placed) lands in its padding, not the next tile.
                early.bind_range(binding::OUT, at.buffer, at.at(), SLOT_BYTES);
            }
            early.push_constants(&[index as u32, custom as u32, mode]);
            early.push(Cmd::Dispatch { x: 1, y: 1, z: 1 });
        }
        early.push(Cmd::Barrier);
    }

    /// chiacraft (far-slab, 12-07): frame slot `slot`'s range buffer, room for `n` tiles (made or
    /// grown here, after `read_ranges` took what the last frame in it wrote). None if it can't be.
    fn range_buffer(&mut self, gpu: &mut dyn Backend, slot: usize, n: usize) -> Option<BufferId> {
        let frames = gpu.frames_in_flight().max(slot + 1);
        if self.range_wait.len() < frames {
            self.range_wait.resize_with(frames, Vec::new);
        }
        let n = n.clamp(32, 1 << 15) as u32;
        while self.range_out.len() <= slot {
            let b = gpu.try_create_buffer(RANGE_WORDS * 4 * 32, usage::STORAGE | usage::READBACK, "far LOD ranges")?;
            self.range_out.push((b, 32));
        }
        if self.range_out[slot].1 < n {
            let cap = n.next_power_of_two();
            let b = gpu.try_create_buffer(RANGE_WORDS * 4 * u64::from(cap), usage::STORAGE | usage::READBACK, "far LOD ranges")?;
            gpu.destroy_buffer(std::mem::replace(&mut self.range_out[slot], (b, cap)).0);
        }
        let b = self.range_out[slot].0;
        // Unwritten records (a tile past the cap, a job that failed) read as not made.
        gpu.mapped(b).fill(0);
        Some(b)
    }

    /// chiacraft (far-slab): the ranges the last frame in this slot wrote, for tiles still in the
    /// slot they were made in.
    fn read_ranges(&mut self, gpu: &mut dyn Backend, slot: usize) {
        let Some(wait) = self.range_wait.get_mut(slot) else { return };
        if wait.is_empty() {
            return;
        }
        let Some(&(buffer, _)) = self.range_out.get(slot) else {
            wait.clear();
            return;
        };
        let bytes = gpu.mapped(buffer);
        let word = |i: usize| {
            bytes
                .get(i * 4..i * 4 + 4)
                .map_or(0, |b| i32::from_le_bytes(b.try_into().unwrap()))
        };
        for (i, (key, at)) in wait.drain(..).enumerate() {
            let r = i * RANGE_WORDS as usize;
            if word(r + 3) == 1 && self.tiles.get(&key) == Some(&at) {
                self.ranges.insert(key, [word(r), word(r + 1), word(r + 2)]);
            }
        }
    }

    /// chiacraft (gpu-land tiles, `core:terrain_check`): the check words of tiles whose frame is
    /// done, counted (`terrain_gpu::count_tile_checks`).
    fn read_checks(&mut self, gpu: &mut dyn Backend) {
        if self.checks.is_empty() {
            return;
        }
        let (mut n, mut differ) = (0, 0);
        let tiles = &self.tiles;
        self.checks.retain_mut(|(key, at, wait)| {
            if *wait > 0 {
                *wait -= 1;
                return true;
            }
            if tiles.get(key) == Some(at) {
                let bytes = gpu.mapped(at.buffer);
                let at = TILE_BYTES as usize;
                if bytes.len() >= at + 16 {
                    n += 1;
                    let w: [i32; 4] = std::array::from_fn(|i| i32::from_le_bytes(bytes[at + i * 4..at + i * 4 + 4].try_into().unwrap()));
                    if w[0] != 0 {
                        differ += 1;
                        crate::client::terrain_gpu::log_tile_diff("far", key.origin(), key.level, true, [w[1], w[2], w[3]]);
                    }
                }
            }
            false
        });
        if n > 0 {
            crate::client::terrain_gpu::count_tile_checks("far", differ, n);
        }
    }

    pub fn draw(
        &self,
        list: &mut CommandList,
        draw: &[(TileKey, f32)],
        camera: IVec3,
        cull: Option<&FarCull>,
        water: bool,
        bind: impl FnOnce(&mut CommandList, PipelineId, BufferId),
    ) {
        let Some(pipes) = self.pipes else { return };
        self.draw_with(list, draw, camera, cull, u64::from(water) * 16, pipes[water as usize], bind);
    }

    /// chiacraft (far-tree-cover #9, 12-07): the tiles' groves (`terrain.wgsl` `far_trees`), after
    /// their ground; none drawn where a tile made none (its draw counts 0).
    pub fn draw_trees(
        &self,
        list: &mut CommandList,
        draw: &[(TileKey, f32)],
        camera: IVec3,
        cull: Option<&FarCull>,
        bind: impl FnOnce(&mut CommandList, PipelineId, BufferId),
    ) {
        let Some(pipe) = self.trees else { return };
        if self.pipes.is_none() {
            return;
        }
        self.draw_with(list, draw, camera, cull, u64::from(layout::TREES_AT) * 4, pipe, bind);
    }

    /// chiacraft (far-slab, 12-07): whether tile `key` may be in view: its box from its height
    /// range (and its groves' reach) touches the inside of the frustum's four side planes. A tile
    /// whose range is not back yet is drawn.
    fn in_view(&self, key: TileKey, cull: &FarCull) -> Option<bool> {
        let gpu = self.ranges.get(&key);
        let cpu = self.cpu_tree_box.get(&key);
        let [lo, hi, out] = match (gpu, cpu) {
            (None, _) => return None,
            (Some(&g), None) => g,
            (Some(&g), Some(&c)) => [g[0].min(c[0]), g[1].max(c[1]), g[2].max(c[2])],
        };
        // Its border skirts hang up to a step (at most 256) under its edge (`far_wall`).
        let lo = lo - (1 << key.level.min(8)) - 1;
        let o = key.origin();
        let cam = cull.cam_cube * 16;
        let size = key.size();
        let min = glam::Vec3::new((o.x - out - cam.x) as f32, (lo - cam.y) as f32, (o.y - out - cam.z) as f32) - cull.cam_frac;
        let max =
            glam::Vec3::new((o.x + size + out - cam.x) as f32, (hi - cam.y) as f32, (o.y + size + out - cam.z) as f32) - cull.cam_frac;
        let center = (min + max) * 0.5;
        let half = (max - min) * 0.5;
        Some(
            cull.planes
                .iter()
                .all(|plane| plane.dot(center.extend(1.0)) + plane.truncate().abs().dot(half) >= 0.0),
        )
    }

    /// The tiles in `draw` with `pipe`, their indirect args at `args` in their slot. chiacraft
    /// (far-slab): a page bound once for all its tiles, each told its slot by `base`; with `cull`,
    /// those out of view left out.
    #[allow(clippy::too_many_arguments)]
    fn draw_with(
        &self,
        list: &mut CommandList,
        draw: &[(TileKey, f32)],
        camera: IVec3,
        cull: Option<&FarCull>,
        args: u64,
        pipe: PipelineId,
        bind: impl FnOnce(&mut CommandList, PipelineId, BufferId),
    ) {
        let Some(first) = self.tiles.values().next() else { return };
        let mut order: Vec<(Slot, TileKey, f32)> = Vec::with_capacity(draw.len());
        let mut st = self.stats.get();
        for &(key, fade) in draw {
            let Some(&slot) = self.tiles.get(&key) else { continue };
            if let Some(cull) = cull {
                match self.in_view(key, cull) {
                    Some(false) => {
                        st[2] += 1;
                        continue;
                    }
                    None => st[3] += 1,
                    Some(true) => {}
                }
            }
            order.push((slot, key, fade));
        }
        st[1] += order.len() as u64;
        self.stats.set(st);
        if order.is_empty() {
            return;
        }
        // A page's tiles together (stable: their order kept within it).
        order.sort_by_key(|o| o.0.page);
        use crate::gpu_layout::bind::world as b;
        bind(list, pipe, first.buffer);
        let mut bound = first.buffer;
        for (slot, key, fade) in order {
            if slot.buffer != bound || slot.page == u32::MAX {
                list.bind(b::RECORDS, slot.buffer);
                bound = slot.buffer;
            }
            let o = key.origin();
            let cube = IVec3::new(o.x / 16, 0, o.y / 16) - camera;
            list.push_constants(&[cube.x, cube.y, cube.z, 1 << key.level, fade.to_bits() as i32, slot.base_words() as i32, 0, 0]);
            list.push(Cmd::DrawIndirect { buffer: slot.buffer, offset: slot.at() + args, count: 1 });
        }
    }

    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    pub fn destroy(&mut self, gpu: &mut dyn Backend) {
        self.collect(gpu);
        self.invalidate_description(gpu);
        for (_, slot) in self.tiles.drain() {
            if slot.page == u32::MAX {
                gpu.destroy_buffer(slot.buffer);
            }
        }
        for page in self.pages.drain(..).flatten() {
            gpu.destroy_buffer(page.buffer);
        }
        self.retired_slots.clear();
        self.build.clear();
        self.checks.clear();
        self.ranges.clear();
        self.cpu_tree_box.clear();
        for wait in &mut self.range_wait {
            wait.clear();
        }
        for (buffer, _) in self.jobs.drain(..).chain(self.range_out.drain(..)) {
            gpu.destroy_buffer(buffer);
        }
        if let Some(pipes) = self.pipes.take() {
            for pipe in pipes {
                gpu.destroy_pipeline(pipe);
            }
        }
        if let Some(pipe) = self.trees.take() {
            gpu.destroy_pipeline(pipe);
        }
    }
}

#[cfg(test)]
mod tests {
    /// chiacraft (terrain-wins): far faces carry their biome at bits 13-20 (the pack's far snow), so
    /// every reader of the face word masks the direction and the writer keeps the biome under 255.
    #[test]
    fn far_face_biome_bits() {
        let terrain = include_str!("../../../assets/shaders/terrain.wgsl");
        assert!(terrain.contains("(select(0u, biome + 1u, biome < 255u) << 13u)"));
        assert!(terrain.contains("bitcast<i32>(outp[FAR_LOD_SCRATCH + i * 3u] << 16u) >> 16u"));
        let engine = include_str!("../../../assets/shaders/world.wgsl");
        let pack = include_str!("../../../../../mods/base/shaderpack/world.wgsl");
        for src in [engine, pack] {
            // The engine's vs_lod_far only calls far_vertex (upstream's far tiles), which reads the face.
            let start = src
                .find("fn far_vertex")
                .or_else(|| src.find("fn vs_lod_far"))
                .unwrap();
            let far = &src[start..];
            let far = &far[..far.find("\n}\n").unwrap()];
            assert!(far.contains("let dir = (face >> 10u) & 7u;"));
        }
        assert!(pack.contains("out.slot = ((face >> 13u) & 255u) << 16u;"));
    }

    /// chiacraft (fartops): the vertex shaders slope a ground top through its corners' samples,
    /// read as `lod_far` wrote them (y in the low 16 bits of a sample's first word, the top one
    /// above it), and the tops are the first `CELLS`^2 records, one a cell in order.
    #[test]
    fn far_slope_reads_the_samples() {
        use crate::gpu_layout::{far_tile, terrain::far_lod};
        assert_eq!((far_tile::CELLS, far_tile::SIDE, far_tile::SCRATCH), (far_lod::CELLS, far_lod::SIDE, far_lod::SCRATCH));
        let terrain = include_str!("../../../assets/shaders/terrain.wgsl");
        assert!(terrain.contains("far_face(FAR_LOD_HEADER + k * FAR_LOD_WORDS, x, z, 3u, h, h, color, a.biome);"));
        assert!(terrain.contains("let i = (z + 1u) * stride + x + 1u;"));
        assert!(terrain.contains("let ya = a.y + 1;"));
        let prelude = crate::gpu_layout::prelude("world.wgsl", "");
        assert!(prelude.contains("let i = (z + 1u) * FAR_TILE_SIDE + x + 1u;"));
        assert!(prelude.contains("bitcast<i32>(records[base + FAR_TILE_SCRATCH + i * 3u] << 16u) >> 16u) + 1.0"));
        let engine = include_str!("../../../assets/shaders/world.wgsl");
        let pack = include_str!("../../../../../mods/base/shaderpack/world.wgsl");
        for src in [engine, pack] {
            assert!(src.contains("if far_sloped(vi / 6u, dir) {") || src.contains("let sloped = far_sloped(vi / 6u, dir);"));
            assert!(src.contains("let at = far_draw.base + 8u + (vi / 6u) * 3u;"));
        }
    }
}
