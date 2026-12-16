//! Optional compute backend. Both paths use the same world snapshot, sparse
//! probe topology, interval crossings and normalized angular quadrature.
use super::{Cell, FxHashMap, PAD, Plan, Shell};
use weft_render::{
    Backend, Blend, BufferId, Cmd, CommandList, ComputeDesc, Format, PipelineDesc, PipelineId,
    Shader, Target, TextureId, Topology, usage,
};

pub(super) struct Inputs {
    voxels: Vec<u32>,
    probes: Vec<u32>,
    ranges: [(u32, u32); 3],
}

impl Inputs {
    pub(super) fn pack(cells: &[Cell], plan: &Plan) -> Self {
        // Light varies per voxel. Intern the remaining material values without
        // quantizing linear albedo or the transient emission of moving lights.
        let mut voxels = vec![0; cells.len() * 2];
        let mut palette = FxHashMap::default();
        let mut last = None;
        for (i, c) in cells.iter().enumerate() {
            let key = [
                c.opacity as u32,
                c.albedo.x.to_bits(), c.albedo.y.to_bits(), c.albedo.z.to_bits(),
                c.emission.x.to_bits(), c.emission.y.to_bits(), c.emission.z.to_bits(),
            ];
            let index = match last {
                Some((k, id)) if k == key => id,
                _ => *palette.entry(key).or_insert_with(|| {
                    let id = voxels.len() as u32;
                    voxels.extend(key);
                    id
                }),
            };
            last = Some((key, index));
            voxels[2 * i] = c.light;
            voxels[2 * i + 1] = index;
        }
        let mut probes = Vec::with_capacity(plan.levels.iter().map(|v| v.len() * 18).sum());
        let ranges = std::array::from_fn(|level| {
            let start = probes.len() as u32;
            for p in &plan.levels[level] {
                probes.extend([p.cell as u32, p.voxel as u32]);
                for (index, weight) in p.taps {
                    probes.extend([index as u32, weight.to_bits()]);
                }
            }
            (start, plan.levels[level].len() as u32)
        });
        Self { voxels, probes, ranges }
    }
}

pub(super) struct Solver {
    side: u32,
    solve: PipelineId,
    blit: PipelineId,
    tables: Vec<u32>,
    // Ray table, bin table, incoming ray count and reduced bin count.
    shells: [[u32; 4]; 3],
    buffers: [Option<(BufferId, u64)>; 6],
    previous: Option<Inputs>,
}

// Compare actual packed values, including palette indices. A length change
// (in particular, any buffer growth) always uploads the whole active range.
fn upload_words(gpu: &mut dyn Backend, buffer: BufferId, old: &[u32], words: &[u32]) -> usize {
    const PAGE: usize = 1024;
    let mut runs = [(0usize, 0usize); 16];
    let mut count = 0;
    if words.len() == old.len() {
        for (i, (a, b)) in old.chunks(PAGE).zip(words.chunks(PAGE)).enumerate() {
            if a == b {
                continue;
            }
            let start = i * PAGE;
            if count > 0 && runs[count - 1].1 == start {
                runs[count - 1].1 += b.len();
            } else if count == runs.len() {
                gpu.write_buffer(buffer, 0, bytemuck::cast_slice(words));
                return words.len();
            } else {
                runs[count] = (start, start + b.len());
                count += 1;
            }
        }
    } else if !words.is_empty() {
        runs[0] = (0, words.len());
        count = 1;
    }
    let mut sent = 0;
    for &(start, end) in &runs[..count] {
        gpu.write_buffer(buffer, start as u64 * 4, bytemuck::cast_slice(&words[start..end]));
        sent += end - start;
    }
    sent
}

impl Solver {
    pub(super) fn new(gpu: &mut dyn Backend, side: i32) -> Result<Self, String> {
        let cs = Shader::from_wgsl("rc solve", include_str!("solve.wgsl")).map_err(|e| e.0)?;
        let fs = Shader::from_wgsl("rc atlas", include_str!("atlas.wgsl")).map_err(|e| e.0)?;
        let solve = gpu.create_compute(&ComputeDesc {
            label: "rc solve", shader: &cs, entry: "solve",
        }).map_err(|e| e.0)?;
        let blit = gpu.create_pipeline(&PipelineDesc {
            label: "rc atlas", shader: &fs, vertex: "vs", fragment: Some("fs"),
            color: Some(Format::Rgba8Unorm), depth: None, blend: Blend::None,
            cull_back: false, topology: Topology::Triangles, motion: false,
        }).map_err(|e| {
            gpu.destroy_pipeline(solve);
            e.0
        })?;
        let mut tables = Vec::new();
        let shells = std::array::from_fn(|level| {
            let shell = Shell::new(level, side + 2 * PAD);
            let rays = tables.len();
            let bins = rays + shell.rays.len() * 2;
            tables.resize(bins + shell.weights.len() * 2, 0);
            for (i, ray) in shell.rays.iter().enumerate() {
                tables[rays + i * 2] = tables.len() as u32;
                tables[rays + i * 2 + 1] = ray.len() as u32;
                for hit in ray {
                    tables.extend([hit.at as u32, hit.from as u32, hit.length.to_bits()]);
                }
            }
            for (i, weights) in shell.weights.iter().enumerate() {
                tables[bins + i * 2] = tables.len() as u32;
                tables[bins + i * 2 + 1] = weights.len() as u32;
                for &(index, weight) in weights {
                    tables.extend([index as u32, weight.to_bits()]);
                }
            }
            [rays as u32, bins as u32, shell.rays.len() as u32, shell.weights.len() as u32]
        });
        Ok(Self { side: side as u32, solve, blit, shells, tables, buffers: [None; 6], previous: None })
    }

    pub(super) fn destroy(self, gpu: &mut dyn Backend) {
        for (id, _) in self.buffers.into_iter().flatten() {
            gpu.destroy_buffer(id);
        }
        gpu.destroy_pipeline(self.solve);
        gpu.destroy_pipeline(self.blit);
    }

    pub(super) fn record(&mut self, gpu: &mut dyn Backend, list: &mut CommandList, texture: TextureId, input: Inputs) -> Option<usize> {
        let grid = self.side + 2 * PAD as u32;
        let atlas_bytes = 12 * self.side.pow(3) as u64 * 4;
        let sizes = [
            input.voxels.len() as u64 * 4, self.tables.len() as u64 * 4, input.probes.len() as u64 * 4,
            input.ranges[2].1 as u64 * self.shells[2][3] as u64 * 32,
            input.ranges[1].1 as u64 * self.shells[1][3] as u64 * 32, atlas_bytes,
        ];
        // Reserve everything before recording any commands so a failed
        // allocation can drop back to CPU without leaving dangling commands.
        for (slot, size) in self.buffers.iter_mut().zip(sizes) {
            if slot.is_some_and(|(_, cap)| cap >= size) {
                continue;
            }
            let cap = size.max(32).next_power_of_two();
            if cap > 128 << 20 {
                return None;
            }
            let id = gpu.try_create_buffer(cap, usage::STORAGE, "radiance cascades")?;
            if let Some((old, _)) = slot.replace((id, cap)) {
                gpu.destroy_buffer(old);
            }
        }
        let [voxels, lut, probes, outer, middle, atlas] = self.buffers.map(|v| v.unwrap().0);
        let (old_voxels, old_probes) = self
            .previous
            .as_ref()
            .map_or((&[][..], &[][..]), |p| (&p.voxels[..], &p.probes[..]));
        let mut sent_words = upload_words(gpu, voxels, old_voxels, &input.voxels);
        sent_words += upload_words(gpu, probes, old_probes, &input.probes);
        if !self.tables.is_empty() {
            gpu.write_buffer(lut, 0, bytemuck::cast_slice(&self.tables));
            sent_words += self.tables.len();
            self.tables = Vec::new();
        }
        let profile = crate::settings::gpu_probes();
        if profile {
            list.push(Cmd::Probe("rc_start"));
        }
        list.push(Cmd::Barrier);
        list.push(Cmd::FillBuffer { buffer: atlas, offset: 0, size: atlas_bytes, value: 0 });
        list.push(Cmd::Barrier);
        for level in (0..3).rev() {
            let (start, count) = input.ranges[level];
            if count == 0 {
                continue;
            }
            let [rays, bins, n, m] = self.shells[level];
            let (parent, dest) = [(middle, atlas), (outer, middle), (middle, outer)][level];
            list.pipeline(self.solve);
            list.bind(0, voxels);
            list.bind(1, lut);
            list.bind(2, probes);
            list.bind(3, parent);
            list.bind(4, dest);
            list.push_constants(&[grid, self.side, rays, bins, n, m, start, count]);
            list.push(Cmd::Dispatch { x: count.min(8192), y: count.div_ceil(8192), z: 1 });
            list.push(Cmd::Barrier);
        }
        list.push(Cmd::BeginPass {
            color: Some((Target::Texture(texture), Some([0.0; 4]))), depth: None, motion: None,
        });
        list.pipeline(self.blit);
        list.bind(0, atlas);
        list.bind(1, voxels);
        list.push_constants(&[self.side, grid, PAD as u32, 0]);
        list.draw(3, 1);
        list.push(Cmd::EndPass);
        if profile {
            list.push(Cmd::Probe("rc_solve"));
        }
        self.previous = Some(input);
        Some(sent_words * 4)
    }
}
