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

#[derive(Default)]
pub(in crate::client) struct FarLod {
    pipes: Option<[PipelineId; 2]>,
    /// chiacraft (far-tree-cover #9, 12-07): the tiles' groves (`vs_forest_far`, `fs_forest`).
    trees: Option<PipelineId>,
    tiles: FxHashMap<TileKey, BufferId>,
    /// chiacraft: with its CPU-made features' heights (`terrain_gpu::tile_custom`).
    /// Tiles to make: key, buffer, CPU-made heights, the level word's flags (`add`: bit 8 the CPU
    /// writes its groves, bit 9 they aren't in yet).
    build: Vec<(TileKey, BufferId, Vec<i32>, i32)>,
    retired: Vec<BufferId>,
    jobs: Vec<(BufferId, u32)>,
    description: Option<BufferId>,
    /// chiacraft (gpu-land tiles, `core:terrain_check`): tiles made with check words, and how
    /// many more frames before theirs can be read.
    checks: Vec<(TileKey, BufferId, usize)>,
    /// chiacraft (far-tree-cover, 12-07): tiles whose groves the CPU writes (`set_trees`), and
    /// groves that came before their tile.
    cpu_trees: FxHashSet<TileKey>,
    early_trees: FxHashMap<TileKey, Vec<[u32; 4]>>,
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
        if self.pipes.is_some() && ["vs_forest_far", "fs_forest"].iter().all(|&entry| shader.module.entry_points.iter().any(|e| e.name == entry)) {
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
        // chiacraft (gpu-land tiles): read back too under `core:terrain_check` (its check word).
        let check = crate::client::terrain_gpu::checking() && crate::client::terrain_gpu::gpu_land_tiles_on();
        let (bytes, extra) = if check { (TILE_BYTES + CHECK_BYTES, usage::READBACK) } else { (TILE_BYTES, 0) };
        let Some(buffer) = gpu.try_create_buffer(bytes, usage::STORAGE | usage::INDIRECT | extra, "far LOD tile") else { return false };
        if let Some(old) = self.tiles.insert(key, buffer) {
            self.retired.push(old);
        }
        self.waiting.remove(&key);
        let mut flags = 0;
        if cpu_trees {
            self.cpu_trees.insert(key);
            flags = CPU_TREES;
            match self.early_trees.remove(&key) {
                Some(trees) => write_trees(gpu, buffer, &trees),
                // Shown at the cap: canopy colour till they come (`set_trees`), never bare ground.
                None => {
                    write_trees(gpu, buffer, &[]);
                    flags |= GROVES_WAIT;
                    self.waiting.insert(key, custom.clone());
                }
            }
        } else {
            self.cpu_trees.remove(&key);
        }
        self.build.push((key, buffer, custom, flags));
        true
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
            Some(&buffer) if self.cpu_trees.contains(&key) => {
                write_trees(gpu, buffer, &trees);
                // Its ground again, with the floor under its groves, drawn from the same frame.
                if let Some(custom) = self.waiting.remove(&key) {
                    match self.build.iter_mut().find(|b| b.0 == key && b.1 == buffer) {
                        Some(b) => b.3 &= !GROVES_WAIT,
                        None => self.build.push((key, buffer, custom, CPU_TREES)),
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

    pub fn remove(&mut self, key: TileKey) {
        self.cpu_trees.remove(&key);
        self.early_trees.remove(&key);
        self.waiting.remove(&key);
        if let Some(old) = self.tiles.remove(&key) {
            self.retired.push(old);
        }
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
        self.build
            .retain(|(key, buffer, ..)| self.tiles.get(key) == Some(buffer));
        if self.build.is_empty() {
            return;
        }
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
            // bit 9, they aren't in yet.
            let level = key.level as i32 | flags;
            all[r..r + 4].copy_from_slice(&[o.x, o.y, level, palette as i32]);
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
        log::debug!(target: "load", "far lod dispatch {} tiles", self.build.len());
        let check = mode == 3;
        for (index, (key, buffer, ..)) in self.build.drain(..).enumerate() {
            if check {
                early.push(Cmd::FillBuffer { buffer, offset: TILE_BYTES, size: CHECK_BYTES, value: 0 });
                early.push(Cmd::Barrier);
                self.checks.push((key, buffer, gpu.frames_in_flight() + 1));
                early.pipeline(compute);
                early.bind(binding::DESC, desc);
                early.bind(binding::JOBS, jobs);
            }
            early.bind(binding::OUT, buffer);
            early.push_constants(&[index as u32, custom as u32, mode]);
            early.push(Cmd::Dispatch { x: 1, y: 1, z: 1 });
        }
        early.push(Cmd::Barrier);
    }

    /// chiacraft (gpu-land tiles, `core:terrain_check`): the check words of tiles whose frame is
    /// done, counted (`terrain_gpu::count_tile_checks`).
    fn read_checks(&mut self, gpu: &mut dyn Backend) {
        if self.checks.is_empty() {
            return;
        }
        let (mut n, mut differ) = (0, 0);
        let tiles = &self.tiles;
        self.checks.retain_mut(|(key, buffer, wait)| {
            if *wait > 0 {
                *wait -= 1;
                return true;
            }
            if tiles.get(key) == Some(buffer) {
                let bytes = gpu.mapped(*buffer);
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
        water: bool,
        bind: impl FnOnce(&mut CommandList, PipelineId, BufferId),
    ) {
        let Some(pipes) = self.pipes else { return };
        self.draw_with(list, draw, camera, water, pipes[water as usize], bind);
    }

    /// chiacraft (far-tree-cover #9, 12-07): the tiles' groves (`terrain.wgsl` `far_trees`), after
    /// their ground; none drawn where a tile made none (its draw counts 0).
    pub fn draw_trees(
        &self,
        list: &mut CommandList,
        draw: &[(TileKey, f32)],
        camera: IVec3,
        bind: impl FnOnce(&mut CommandList, PipelineId, BufferId),
    ) {
        let Some(pipe) = self.trees else { return };
        if self.pipes.is_none() {
            return;
        }
        let Some(&buffer) = self.tiles.values().next() else { return };
        use crate::gpu_layout::bind::world as b;
        bind(list, pipe, buffer);
        for &(key, fade) in draw {
            let Some(&buffer) = self.tiles.get(&key) else { continue };
            let o = key.origin();
            let cube = IVec3::new(o.x / 16, 0, o.y / 16) - camera;
            list.bind(b::RECORDS, buffer);
            list.push_constants(&[cube.x, cube.y, cube.z, 1 << key.level, fade.to_bits() as i32, 0, 0, 0]);
            list.push(Cmd::DrawIndirect { buffer, offset: u64::from(layout::TREES_AT) * 4, count: 1 });
        }
    }

    pub fn draw_with(
        &self,
        list: &mut CommandList,
        draw: &[(TileKey, f32)],
        camera: IVec3,
        water: bool,
        pipe: PipelineId,
        bind: impl FnOnce(&mut CommandList, PipelineId, BufferId),
    ) {
        let Some(&buffer) = self.tiles.values().next() else { return };
        use crate::gpu_layout::bind::world as b;
        bind(list, pipe, buffer);
        for &(key, fade) in draw {
            let Some(&buffer) = self.tiles.get(&key) else { continue };
            let o = key.origin();
            let cube = IVec3::new(o.x / 16, 0, o.y / 16) - camera;
            list.bind(b::RECORDS, buffer);
            list.push_constants(&[cube.x, cube.y, cube.z, 1 << key.level, fade.to_bits() as i32, 0, 0, 0]);
            list.push(Cmd::DrawIndirect { buffer, offset: u64::from(water) * 16, count: 1 });
        }
    }

    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    pub fn destroy(&mut self, gpu: &mut dyn Backend) {
        self.collect(gpu);
        self.invalidate_description(gpu);
        for (_, buffer) in self.tiles.drain() {
            gpu.destroy_buffer(buffer);
        }
        for (buffer, _) in self.jobs.drain(..) {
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
        assert!(prelude.contains("bitcast<i32>(records[FAR_TILE_SCRATCH + i * 3u] << 16u) >> 16u) + 1.0"));
        let engine = include_str!("../../../assets/shaders/world.wgsl");
        let pack = include_str!("../../../../../mods/base/shaderpack/world.wgsl");
        for src in [engine, pack] {
            assert!(src.contains("if far_sloped(vi / 6u, dir) {") || src.contains("let sloped = far_sloped(vi / 6u, dir);"));
            assert!(src.contains("let at = 8u + (vi / 6u) * 3u;"));
        }
    }
}

/// chiacraft (far-tree-cover, 12-07): a tile's trees region, its draw's args then the groves.
fn write_trees(gpu: &mut dyn Backend, buffer: BufferId, trees: &[[u32; 4]]) {
    let n = trees.len().min(layout::TREES as usize);
    let mut words = Vec::with_capacity(4 + n * 4);
    words.extend_from_slice(&[n as u32 * 6, 1, 0, 0]);
    words.extend(trees[..n].iter().flatten());
    gpu.write_buffer(buffer, u64::from(layout::TREES_AT) * 4, bytemuck::cast_slice(&words));
}
