//! Small world-space radiance cascades for raster packs. Work from immutable client cubes,
//! independently of the server light solver and the GPU's ray-query support. Only complete
//! volumes cross back to the render thread, with the origin they were actually built for.

mod compute;

use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, TryRecvError, bounded};
use glam::{DVec3, IVec3, Vec3};
use rustc_hash::FxHashMap;
use weft_render::{Backend, Format, TextureDesc, TextureId};

use super::world::ClientWorld;
use crate::assets::Assets;
use crate::content::content;
use crate::world::{Cube, DIRS, cube_of, local_index};

// Three guard cells cover the two-block snap and the face sample offset.
// Align to four cells so a change in reach never moves the coarse lattice.
fn side_for(reach: i32) -> i32 {
    24 + 8 * ((reach.clamp(9, 33) - 9 + 2) / 4)
}
const RADII: [i32; 4] = [0, 2, 6, 14];
const PAD: i32 = RADII[3] + 1;

const PERIOD: Duration = Duration::from_millis(125);

// The final layer stores material emission separately from filtered incident light.
const LAYERS: usize = 13;

#[derive(Default)]
pub(super) struct Cascades {
    worker: Option<Worker>,
    atlas: Option<(TextureId, u32)>,
    shown: Option<IVec3>,
    failed: bool,
    compute: Option<compute::Solver>,
    gpu_unavailable: bool,
    pub scene: [f32; 4],
}

struct Worker {
    side: i32,
    legacy: bool,
    assets: Arc<Assets>,
    jobs: Sender<Snapshot>,
    results: Receiver<(IVec3, Solution, u128)>,
    gpu: bool,
    busy: bool,
    checked: Option<Instant>,
    last: Option<Key>,
}

#[derive(PartialEq)]
struct Key {
    origin: IVec3,
    stamps: Vec<Option<u32>>,
    glow: u64,
    bodies: u64,
    sources: Vec<(IVec3, [u8; 3])>,
}

enum Solution {
    Empty,
    Cpu(Vec<u8>),
    Gpu(compute::Inputs),
}

struct Snapshot {
    origin: IVec3,
    cubes: Vec<(IVec3, Arc<Cube>, u32)>,
    reuse: bool,
    sources: Vec<(IVec3, [u8; 3])>,
}

impl Worker {
    fn new(assets: Arc<Assets>, reach: i32, gpu: bool, legacy: bool) -> std::io::Result<Self> {
        // Older external packs hard-code the 576 x 288 layout.
        let side = if legacy { 24 } else { side_for(reach) };
        let grid = side + 2 * PAD;
        let (jobs, input) = bounded::<Snapshot>(1);
        let (output, results) = bounded(1);
        let materials = assets.clone();
        std::thread::Builder::new()
            .name("radiance cascades".into())
            .spawn(move || {
                let mut colors = FxHashMap::default();
                let mut previous = None;
                let shells = (!gpu).then(|| std::array::from_fn(|i| Shell::new(i, grid)));
                while let Ok(mut snapshot) = input.recv() {
                    let start = Instant::now();
                    let origin = snapshot.origin;
                    let sources = std::mem::take(&mut snapshot.sources);
                    let reuse = snapshot.reuse;
                    let mut volume = snapshot.voxels(&materials, &mut colors, grid, previous.as_ref());
                    // Dynamic light must never end up in the static cache, even
                    // when several sources occupy the same cell.
                    let mut restore = Vec::with_capacity(sources.len());
                    for (world, rgb) in sources {
                        let p = world - volume.corner;
                        if p.min_element() >= 0 && p.max_element() < grid {
                            let i = offset(p, grid) as usize;
                            let cell = &mut volume.cells[i];
                            restore.push((i, cell.emission));
                            cell.emission = cell.emission.max(levels(rgb));
                        }
                    }
                    let result = match Plan::build(&volume.cells, side) {
                        None => Solution::Empty,
                        Some(plan) if gpu => Solution::Gpu(compute::Inputs::pack(&volume.cells, &plan)),
                        Some(plan) => {
                            let mut atlas = solve(&volume.cells, shells.as_ref().unwrap(), side, &plan);
                            if legacy {
                                atlas.truncate(12 * side.pow(3) as usize * 4);
                            }
                            Solution::Cpu(atlas)
                        }
                    };
                    for (i, emission) in restore.into_iter().rev() {
                        volume.cells[i].emission = emission;
                    }
                    previous = reuse.then_some(volume);
                    let elapsed = start.elapsed().as_micros();
                    log::debug!("radiance cascades at {origin:?} prepared in {elapsed} us");
                    if output.send((origin, result, elapsed)).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self { side, legacy, assets, jobs, results, gpu, busy: false, checked: None, last: None })
    }

    fn request(&mut self, cam: DVec3, world: &ClientWorld) {
        if self.busy || self.checked.is_some_and(|t| t.elapsed() < PERIOD) {
            return;
        }
        self.checked = Some(Instant::now());
        // Snap by the coarsest spacing, so even distant rays stay fixed while walking.
        let side = self.side;
        let origin = (cam / 4.0).round().as_ivec3() * 4 - IVec3::splat(side / 2);
        let lo = cube_of(origin - IVec3::splat(PAD));
        let hi = cube_of(origin + IVec3::splat(side + PAD - 1));
        let (bodies, epoch) = world.body_glow();
        let mut key = Key { origin, stamps: Vec::new(), glow: world.glow.epoch, bodies: epoch, sources: Vec::new() };
        let mut cubes = Vec::new();
        let mut surface = false;
        let first = cube_of(origin);
        let last = cube_of(origin + IVec3::splat(side - 1));
        for z in lo.z..=hi.z {
            for y in lo.y..=hi.y {
                for x in lo.x..=hi.x {
                    let p = IVec3::new(x, y, z);
                    key.stamps.push(world.cube_stamped(p).map(|(cube, stamp)| {
                        // Outer cubes can contribute light but cannot receive it here.
                        if p.cmpge(first).all() && p.cmple(last).all() && cube.uniform_state() != Some(crate::content::AIR) {
                            surface = true;
                        }
                        cubes.push((p, cube.clone(), stamp));
                        stamp
                    }));
                }
            }
        }
        if !surface {
            self.last = None;
            return;
        }
        let unchanged = self
            .last
            .as_ref()
            .is_some_and(|last| last.origin == origin && last.stamps == key.stamps);
        if unchanged
            && self
                .last
                .as_ref()
                .is_some_and(|last| (last.glow, last.bodies) == (key.glow, epoch))
        {
            return;
        }
        // The worker clips to exactly this padded volume. Epochs are global,
        // so a moving source outside it need not invalidate an unchanged job.
        key.sources.extend(
            world
                .glow
                .sources()
                .iter()
                .copied()
                .chain(bodies.iter().map(|(&p, &rgb)| (p, rgb)))
                .filter(|(p, _)| {
                    let local = *p - origin + IVec3::splat(PAD);
                    local.min_element() >= 0 && local.max_element() < side + 2 * PAD
                }),
        );
        key.sources
            .sort_unstable_by_key(|(p, rgb)| (p.to_array(), *rgb));
        if unchanged
            && self
                .last
                .as_ref()
                .is_some_and(|last| last.sources == key.sources)
        {
            self.last = Some(key);
            return;
        }
        let sources = key.sources.clone();
        let reuse = crate::config::try_by_name("core:rc_reuse_cells").is_some_and(|id| crate::config::get(id) > 0.5);
        self.last = Some(key);
        // Exactly one job outstanding. A closed channel is handled by frame on the next poll.
        self.busy = self
            .jobs
            .try_send(Snapshot { origin, cubes, sources, reuse })
            .is_ok();
    }
}

impl Cascades {
    pub fn invalidate(&mut self) {
        // Dropping the channels also discards any pending result from the previous dimension.
        self.worker = None;
        self.failed = false;
        self.gpu_unavailable = false;
        self.shown = None;
        self.scene = [0.0; 4];
    }

    pub fn destroy(&mut self, gpu: &mut dyn Backend) {
        self.invalidate();
        if let Some(solver) = self.compute.take() {
            solver.destroy(gpu);
        }
        if let Some((texture, _)) = self.atlas.take() {
            gpu.destroy_texture(texture);
        }
    }

    pub fn frame(&mut self, gpu: &mut dyn Backend, early: &mut weft_render::CommandList, reach: i32, cam: DVec3, world: &ClientWorld, assets: &Arc<Assets>) {
        if reach == 0 {
            self.destroy(gpu);
            return;
        }
        if self.failed {
            return;
        }
        let requested = crate::config::try_by_name("core:rc_gpu").is_some_and(|id| crate::config::get(id) > 0.5);
        // pack_uses reads WGSL from disk. Cache the layout for this asset generation.
        let legacy = self.worker.as_ref().filter(|w| Arc::ptr_eq(&w.assets, assets))
            .map_or_else(|| !crate::packs::pack_uses("world.wgsl", "cascade_emitter"), |w| w.legacy);
        let want_gpu = requested && !legacy && !self.gpu_unavailable;
        if self.worker.as_ref().is_none_or(|w| {
            !Arc::ptr_eq(&w.assets, assets) || (!legacy && w.side != side_for(reach)) || w.gpu != want_gpu
        }) {
            // Rebuild the worker and atlas together. A GPU atlas is a render target.
            let unavailable = self.gpu_unavailable && requested;
            self.destroy(gpu);
            self.gpu_unavailable = unavailable;
            if want_gpu {
                match compute::Solver::new(gpu, side_for(reach)) {
                    Ok(solver) => self.compute = Some(solver),
                    Err(e) => {
                        log::warn!("RC compute unavailable, using CPU: {e}");
                        self.gpu_unavailable = true;
                    }
                }
            }
            match Worker::new(assets.clone(), reach, self.compute.is_some(), legacy) {
                Ok(w) => self.worker = Some(w),
                Err(e) => {
                    self.failed = true;
                    log::warn!("could not start radiance cascades: {e}");
                    return;
                }
            }
        }
        let worker = self.worker.as_mut().unwrap();
        let side = worker.side;
        match worker.results.try_recv() {
            Ok((origin, result, worker_us)) => {
                worker.busy = false;
                let center = origin.as_dvec3() + DVec3::splat(side as f64 * 0.5);
                // Never upload a volume which this camera already cannot bind.
                // Forget the request too, so returning to it can trigger a rebuild.
                if (center - cam).abs().max_element() >= 8.0 {
                    worker.last = None;
                    log::info!(target: "frame", "RCSTALE1 worker_us={worker_us}");
                } else if matches!(result, Solution::Empty) {
                    self.shown = None;
                } else {
                    let start = Instant::now();
                    let (texture, _) = *self.atlas.get_or_insert_with(|| {
                        let t = gpu.create_texture(
                            &TextureDesc {
                                width: (side * side) as u32,
                                height: side as u32 * if worker.legacy { 12 } else { LAYERS as u32 },
                                mips: 1,
                                format: Format::Rgba8Unorm,
                                render_target: worker.gpu,
                            },
                            "radiance cascades",
                        );
                        (t, gpu.texture_index(t))
                    });
                    let bytes = match result {
                        Solution::Cpu(bytes) => {
                            gpu.write_texture(texture, 0, &bytes);
                            bytes.len()
                        }
                        Solution::Gpu(input) => {
                            let Some(bytes) = self
                                .compute
                                .as_mut()
                                .unwrap()
                                .record(gpu, early, texture, input)
                            else {
                                log::warn!("RC buffers unavailable, falling back to CPU");
                                self.destroy(gpu);
                                self.gpu_unavailable = true;
                                return;
                            };
                            bytes
                        }
                        Solution::Empty => unreachable!(),
                    };
                    self.shown = Some(origin);
                    let solver = if worker.gpu { "gpu" } else { "cpu" };
                    log::info!(target: "frame", "RCSOLVE1 solver={solver} side={side} worker_us={worker_us} host_us={} bytes={bytes}", start.elapsed().as_micros());
                }
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.destroy(gpu);
                self.failed = true;
                return;
            }
        }
        worker.request(cam, world);
        if worker.last.is_none() {
            self.shown = None;
        }
        self.scene = [0.0; 4];
        if let (Some(origin), Some((_, index))) = (self.shown, self.atlas) {
            let rel = (origin.as_dvec3() - cam).as_vec3();
            if (rel + Vec3::splat(side as f32 * 0.5)).abs().max_element() < 8.0 {
                self.scene = [index as f32 + 1.0, rel.x, rel.y, rel.z];
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Cell {
    albedo: Vec3,
    emission: Vec3,
    light: u32,
    opacity: u8,
    surface: bool,
}

fn offset(p: IVec3, width: i32) -> i32 {
    p.x + width * (p.y + width * p.z)
}

fn levels(rgb: [u8; 3]) -> Vec3 {
    Vec3::from_array(rgb.map(|v| (v as f32 / 15.0).powi(2)))
}

// Owned by one worker (one dimension, grid size and material set).
// Reuse voxel inputs only. Every ray and merge still sees current light.
struct Volume {
    corner: IVec3,
    stamps: FxHashMap<IVec3, u32>,
    cells: Vec<Cell>,
}

impl Snapshot {
    fn voxels(self, assets: &Assets, colors: &mut FxHashMap<u32, Vec3>, grid: i32, previous: Option<&Volume>) -> Volume {
        let c = content();
        let corner = self.origin - IVec3::splat(PAD);
        // Unloaded cells terminate a ray without emitting or reflecting light.
        let mut cells = vec![Cell { opacity: 15, ..Cell::default() }; grid.pow(3) as usize];
        let mut stamps = FxHashMap::default();
        let mut reused = 0;
        for (pos, cube, stamp) in self.cubes {
            stamps.insert(pos, stamp);
            let base = pos * 16 - corner;
            let lo = base.max(IVec3::ZERO);
            let hi = (base + IVec3::splat(16)).min(IVec3::splat(grid));
            // Only copy when every requested voxel lay inside the old
            // padded volume. Resample newly exposed boundary cubes in full.
            if let Some(old) = previous.filter(|old| self.reuse && old.stamps.get(&pos) == Some(&stamp)) {
                let delta = corner - old.corner;
                if (lo + delta).min_element() >= 0 && (hi + delta).max_element() <= grid {
                    let len = (hi.x - lo.x) as usize;
                    for z in lo.z..hi.z {
                        for y in lo.y..hi.y {
                            let p = IVec3::new(lo.x, y, z);
                            let dst = offset(p, grid) as usize;
                            let src = offset(p + delta, grid) as usize;
                            cells[dst..dst + len].copy_from_slice(&old.cells[src..src + len]);
                        }
                    }
                    reused += 1;
                    continue;
                }
            }
            for z in lo.z..hi.z {
                for y in lo.y..hi.y {
                    for x in lo.x..hi.x {
                        let p = IVec3::new(x, y, z);
                        let i = local_index(p - base);
                        let mat = cube.light_material(c, i);
                        let albedo = if mat.dark() {
                            let state = cube.get(i);
                            *colors
                                .entry(state)
                                .or_insert_with(|| super::sky::average_color(assets, state).powf(2.2))
                        } else {
                            Vec3::ZERO
                        };
                        cells[offset(p, grid) as usize] = Cell {
                            albedo,
                            emission: levels(mat.light),
                            light: cube.light(i),
                            opacity: mat.opacity,
                            surface: cube.get(i) != crate::content::AIR,
                        };
                    }
                }
            }
        }
        log::debug!("radiance inputs: {reused} of {} cubes reused", stamps.len());
        Volume { corner, stamps, cells }
    }
}

// Cubemap bins. Each parent covers a 2x2 patch of the next level on the same face.
// All probes lie at voxel centers, so a direction's voxel crossings can be reused everywhere.
struct Crossing {
    at: i32,
    from: i32,
    length: f32,
}

struct Shell {
    step: i32,
    rays: Vec<Vec<Crossing>>,
    weights: Vec<Vec<(usize, f32)>>,
}

impl Shell {
    fn new(level: usize, grid: i32) -> Self {
        let step = 1 << level;
        let bins = 2 * step;
        let mut rays = Vec::new();
        let mut weights = vec![Vec::new(); (6 * step * step) as usize];
        for (face, normal) in DIRS.iter().enumerate() {
            for y in 0..bins {
                for x in 0..bins {
                    let mut d = normal.as_vec3();
                    d[(face / 2 + 1) % 3] = (2 * x + 1 - bins) as f32 / bins as f32;
                    d[(face / 2 + 2) % 3] = (2 * y + 1 - bins) as f32 / bins as f32;
                    let dir = d.normalize();
                    // Approximate solid angle of a cubemap texel. Reduce to the next
                    // finer angular bins, or to six cosine-weighted faces at the finest level.
                    let weight = d.length().recip().powi(3);
                    let i = rays.len();
                    if level == 0 {
                        for (bin, n) in DIRS.iter().enumerate() {
                            let cosine = n.as_vec3().dot(dir);
                            if cosine > 0.0 {
                                weights[bin].push((i, cosine * weight));
                            }
                        }
                    } else {
                        let parent = (face as i32 * step * step + y / 2 * step + x / 2) as usize;
                        weights[parent].push((i, weight));
                    }
                    rays.push(crossings(grid, dir, RADII[level] as f32, RADII[level + 1] as f32));
                }
            }
        }
        for bin in &mut weights {
            let sum: f32 = bin.iter().map(|&(_, w)| w).sum();
            for (_, w) in bin {
                *w /= sum;
            }
        }
        Self { step, rays, weights }
    }
}

// DDA clipped to [start, end). At edges/corners cross all tied planes together.
// The preceding cell supplies incident light on the side of a wall facing the probe.
fn crossings(grid: i32, dir: Vec3, start: f32, end: f32) -> Vec<Crossing> {
    let mut path = Vec::new();
    let delta = dir.abs().recip();
    let mut next = delta * 0.5;
    let mut p = IVec3::ZERO;
    let mut prev = p;
    let mut t = 0.0_f32;
    while t < end {
        let exit = next.min_element();
        let length = exit.min(end) - t.max(start);
        if length > 0.0 {
            path.push(Crossing { at: offset(p, grid), from: offset(prev, grid), length });
        }
        prev = p;
        for axis in 0..3 {
            if next[axis] <= exit + 1e-5 {
                p[axis] += dir[axis].signum() as i32;
                next[axis] += delta[axis];
            }
        }
        t = exit;
    }
    path
}

// Separate coefficients so daylight and exposure can change every frame without a new solve.
#[derive(Default, Clone, Copy)]
struct Light {
    sky: Vec3,
    lamps: Vec3,
}

impl Light {
    fn add(&mut self, light: Light, w: f32) {
        self.sky += light.sky * w;
        self.lamps += light.lamps * w;
    }
}

fn interval(cells: &[Cell], origin: i32, ray: &[Crossing]) -> (Light, f32) {
    let mut light = Light::default();
    let mut through = 1.0;
    for hit in ray {
        let cell = &cells[(origin + hit.at) as usize];
        if cell.opacity >= 15 {
            let [sky, r, g, b] = cells[(origin + hit.from) as usize].light.to_le_bytes();
            // A single diffuse reflection seeded by the lightmap just outside the surface.
            light.sky += cell.albedo * (through * (sky as f32 / 15.0).powi(4));
            light.lamps += (cell.emission + cell.albedo * levels([r, g, b]) * 0.25) * through;
            return (light, 0.0);
        }
        // Torches, flames and entity lights can occupy transparent cells. Integrate only
        // the path inside this shell, even for a cell straddling the boundary.
        light.lamps += cell.emission * (through * hit.length);
        if cell.opacity != 0 {
            through *= (1.0 - cell.opacity as f32 / 15.0).powf(hit.length);
        }
    }
    (light, through)
}

// One local diffuse exchange between faces bordering the same air voxel.
// Use the untouched first pass for every wall, so neither iteration order
// nor the previous frame can feed energy back into the grid. Only perpendicular
// directions see the shared corner. Four white neighbours can return at most
// half of a uniform field, before absorption and the lamp emission discount.
fn corner_bounce(cells: &[Cell], origin: i32, grid: i32, incident: &[Light; 6]) -> [Light; 6] {
    let mut out = *incident;
    for (face, normal) in DIRS.iter().enumerate() {
        let wall = &cells[(origin + offset(*normal, grid)) as usize];
        if wall.opacity < 15 || wall.albedo.max_element() <= 0.0 || wall.emission.max_element() > 0.0 {
            continue;
        }
        // The normal pointing from the wall back into the air is the
        // opposite face. The lamp field includes direct emitters already
        // present in the lightmap, so discount that component.
        let incoming = incident[face ^ 1];
        let reflected = Light {
            sky: incoming.sky * wall.albedo,
            lamps: incoming.lamps * wall.albedo * 0.5,
        };
        for (bin, light) in out.iter_mut().enumerate() {
            if bin / 2 != face / 2 {
                light.add(reflected, 0.125);
            }
        }
    }
    out
}

struct Lattice {
    side: i32,
    step: i32,
}

// Store the coarser shell already reduced to the finer shell's angular bins. Angular
// averaging and spatial interpolation commute. Each spatial tap then needs only one read.
impl Lattice {
    fn neighbors(&self, p: IVec3) -> [(usize, f32); 8] {
        let q = ((p - IVec3::splat(self.step / 2)).as_vec3() / self.step as f32).clamp(Vec3::ZERO, Vec3::splat((self.side - 1) as f32));
        let lo = q.floor().as_ivec3().min(IVec3::splat(self.side - 2));
        let f = q - lo.as_vec3();
        std::array::from_fn(|i| {
            let d = IVec3::new((i & 1) as i32, ((i >> 1) & 1) as i32, (i >> 2) as i32);
            let w = Vec3::select(d.cmpeq(IVec3::ONE), f, Vec3::ONE - f);
            (offset(lo + d, self.side) as usize, w.x * w.y * w.z)
        })
    }
}

// Compact indices into the coarser field. Both solvers use precisely the
// same visibility decisions, interpolation weights and voxel origins.
struct Probe {
    cell: usize,
    voxel: usize,
    taps: [(usize, f32); 8],
}

struct Plan {
    levels: [Vec<Probe>; 3],
    emitters: Vec<usize>,
}

fn coord(i: usize, side: i32) -> IVec3 {
    let k = i as i32;
    IVec3::new(k % side, k / side % side, k / (side * side))
}

// The trilinear gather must not interpolate through a solid wall. Walk
// voxel centers to the parent (at most three blocks on any axis). Tied
// planes cross together, as in crossings(). This is a visibility guard,
// not a replacement for the directional transmittance along the ray.
fn open_link(cells: &[Cell], grid: i32, a: IVec3, b: IVec3) -> bool {
    let delta = b - a;
    let n = delta.abs();
    let sign = delta.signum();
    let mut p = a;
    let mut crossed = IVec3::ZERO;
    // Compare next half-cell crossings by cross multiplication. Step
    // tied axes together so edge-only contact does not close the link.
    while p != b {
        let mut best = 0;
        for axis in 1..3 {
            if (2 * crossed[axis] + 1) * n[best] < (2 * crossed[best] + 1) * n[axis] {
                best = axis;
            }
        }
        let t = 2 * crossed[best] + 1;
        for axis in 0..3 {
            if (2 * crossed[axis] + 1) * n[best] == t * n[axis] {
                p[axis] += sign[axis];
                crossed[axis] += 1;
            }
        }
        if cells[offset(p + IVec3::splat(PAD), grid) as usize].opacity >= 15 {
            return false;
        }
    }
    true
}

impl Plan {
    fn build(cells: &[Cell], size: i32) -> Option<Self> {
        let grid = size + 2 * PAD;
        let mut emitters = Vec::new();
        let mut active: [Vec<bool>; 3] = std::array::from_fn(|level| vec![false; (size >> level).pow(3) as usize]);
        let mut any = false;
        for z in 0..size {
            for y in 0..size {
                for x in 0..size {
                    let p = IVec3::new(x, y, z);
                    let index = offset(p + IVec3::splat(PAD), grid);
                    if cells[index as usize].emission.max_element() > 0.0 {
                        emitters.push(offset(p, size) as usize);
                    }
                    if cells[index as usize].opacity >= 15 {
                        continue;
                    }
                    let near = (-1..=1).any(|dz| {
                        (-1..=1).any(|dy| {
                            let i = (index + grid * (dy + grid * dz)) as usize;
                            cells[i - 1].surface || cells[i].surface || cells[i + 1].surface
                        })
                    });
                    if !near {
                        continue;
                    }
                    any = true;
                    active[0][offset(p, size) as usize] = true;
                }
            }
        }
        if !any {
            return None;
        }
        let mut levels: [Vec<Probe>; 3] = std::array::from_fn(|_| Vec::new());
        for level in 0..3 {
            let step = 1 << level;
            let side = size / step;
            let parent = Lattice { side: side / 2, step: 2 * step };
            for i in 0..active[level].len() {
                if !active[level][i] {
                    continue;
                }
                let p = coord(i, side) * step + IVec3::splat(step / 2);
                let mut taps = [(0, 0.0); 8];
                if level < 2 {
                    let mut total = 0.0;
                    for (tap, (k, w)) in taps.iter_mut().zip(parent.neighbors(p)) {
                        let q = coord(k, parent.side) * parent.step + IVec3::splat(step);
                        if w > 0.0 && open_link(cells, grid, p, q) {
                            *tap = (k, w);
                            total += w;
                            active[level + 1][k] = true;
                        }
                    }
                    if total > 0.0 {
                        for (_, w) in &mut taps {
                            *w /= total;
                        }
                    }
                }
                levels[level].push(Probe { cell: offset(p + IVec3::splat(PAD), grid) as usize, voxel: i, taps });
            }
            if level > 0 {
                let mut compact = vec![0; active[level].len()];
                for (index, probe) in levels[level].iter().enumerate() {
                    compact[probe.voxel] = index;
                }
                for child in &mut levels[level - 1] {
                    for (index, _) in &mut child.taps {
                        *index = compact[*index];
                    }
                }
            }
        }
        Some(Self { levels, emitters })
    }
}

fn solve(cells: &[Cell], shells: &[Shell; 3], size: i32, plan: &Plan) -> Vec<u8> {
    let grid = size + 2 * PAD;
    let mut atlas = vec![0; LAYERS * size.pow(3) as usize * 4];
    for &i in &plan.emitters {
        encode(&mut atlas, size, coord(i, size), 12, Vec3::ONE);
    }
    let mut far = Vec::new();
    for (level, shell) in shells.iter().enumerate().rev() {
        let step = shell.step;
        let stride = shell.weights.len();
        let probes = &plan.levels[level];
        let mut values = if step > 1 { vec![Light::default(); probes.len() * stride] } else { Vec::new() };
        let mut merged = vec![Light::default(); shell.rays.len()];
        for (i, probe) in probes.iter().enumerate() {
            let origin = probe.cell as i32;
            for (j, ray) in shell.rays.iter().enumerate() {
                let (mut light, through) = interval(cells, origin, ray);
                // L[a,c) = L[a,b) + T[a,b) * L[b,c). Beyond the last shell is black.
                if through > 0.0 && !far.is_empty() {
                    for &(index, w) in &probe.taps {
                        if w > 0.0 {
                            light.add(far[index * shell.rays.len() + j], through * w);
                        }
                    }
                }
                merged[j] = light;
            }
            let mut incident = [Light::default(); 6];
            for (bin, samples) in shell.weights.iter().enumerate() {
                let mut out = Light::default();
                for &(j, w) in samples {
                    out.add(merged[j], w);
                }
                if step == 1 {
                    incident[bin] = out;
                } else {
                    values[i * stride + bin] = out;
                }
            }
            if step == 1 {
                let p = coord(probe.voxel, size);
                for (bin, light) in corner_bounce(cells, origin, grid, &incident).into_iter().enumerate() {
                    encode(&mut atlas, size, p, bin, light.sky);
                    encode(&mut atlas, size, p, bin + 6, light.lamps);
                }
            }
        }
        far = values;
    }
    atlas
}

// Store square-root RGB for dark gradients. Alpha excludes missing and solid probes
// when the pack filters each slice. The atlas starts with all channels zero.
fn encode(atlas: &mut [u8], side: i32, p: IVec3, layer: usize, light: Vec3) {
    let x = (p.x + side * p.y) as usize;
    let y = p.z as usize + side as usize * layer;
    let i = 4 * (x + (side * side) as usize * y);
    let rgb = light.to_array().map(|v| (v.sqrt() * 255.0).round() as u8);
    atlas[i..i + 3].copy_from_slice(&rgb);
    atlas[i + 3] = 255;
}
