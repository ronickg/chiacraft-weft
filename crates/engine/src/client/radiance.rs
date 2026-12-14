//! Small world-space radiance cascades for raster packs. Work from immutable client cubes,
//! independently of the server light solver and the GPU's ray-query support. Only complete
//! volumes cross back to the render thread, with the origin they were actually built for.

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
    pub scene: [f32; 4],
}

struct Worker {
    side: i32,
    legacy: bool,
    assets: Arc<Assets>,
    jobs: Sender<Snapshot>,
    results: Receiver<(IVec3, Vec<u8>)>,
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
}

struct Snapshot {
    origin: IVec3,
    cubes: Vec<(IVec3, Arc<Cube>, u32)>,
    reuse: bool,
    sources: Vec<(IVec3, [u8; 3])>,
}

impl Worker {
    fn new(assets: Arc<Assets>, reach: i32) -> std::io::Result<Self> {
        // Older external packs hard-code the 576 x 288 layout.
        let legacy = !crate::packs::pack_uses("world.wgsl", "cascade_emitter");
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
                let shells = std::array::from_fn(|i| Shell::new(i, grid));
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
                    let mut atlas = solve(&volume.cells, &shells, side);
                    for (i, emission) in restore.into_iter().rev() {
                        volume.cells[i].emission = emission;
                    }
                    previous = reuse.then_some(volume);
                    if legacy {
                        atlas.truncate(12 * side.pow(3) as usize * 4);
                    }
                    log::debug!("radiance cascades at {origin:?} built in {:?}", start.elapsed());
                    if output.send((origin, atlas)).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self { side, legacy, assets, jobs, results, busy: false, checked: None, last: None })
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
        let mut key = Key { origin, stamps: Vec::new(), glow: world.glow.epoch, bodies: epoch };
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
        if self.last.as_ref() == Some(&key) {
            return;
        }
        let mut sources = world.glow.sources().to_vec();
        sources.extend(bodies.iter().filter_map(|(&p, &v)| {
            let local = p - origin + IVec3::splat(PAD);
            (local.min_element() >= 0 && local.max_element() < side + 2 * PAD).then_some((p, v))
        }));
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
        self.shown = None;
        self.scene = [0.0; 4];
    }

    pub fn destroy(&mut self, gpu: &mut dyn Backend) {
        self.invalidate();
        if let Some((texture, _)) = self.atlas.take() {
            gpu.destroy_texture(texture);
        }
    }

    pub fn frame(&mut self, gpu: &mut dyn Backend, reach: i32, cam: DVec3, world: &ClientWorld, assets: &Arc<Assets>) {
        if reach == 0 {
            self.destroy(gpu);
            return;
        }
        if self.failed {
            return;
        }
        if self
            .worker
            .as_ref()
            .is_some_and(|w| !Arc::ptr_eq(&w.assets, assets) || (!w.legacy && w.side != side_for(reach)))
        {
            self.invalidate();
        }
        if self.worker.is_none() {
            // A dimension change can invalidate the worker without access to the GPU.
            // The next world may use a different resolution or shader layout.
            self.destroy(gpu);
            match Worker::new(assets.clone(), reach) {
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
            Ok((origin, bytes)) => {
                worker.busy = false;
                if bytes.is_empty() {
                    self.shown = None;
                } else {
                    let (texture, _) = *self.atlas.get_or_insert_with(|| {
                        let t = gpu.create_texture(
                            &TextureDesc {
                                width: (side * side) as u32,
                                height: side as u32 * if worker.legacy { 12 } else { LAYERS as u32 },
                                mips: 1,
                                format: Format::Rgba8Unorm,
                                render_target: false,
                            },
                            "radiance cascades",
                        );
                        (t, gpu.texture_index(t))
                    });
                    gpu.write_texture(texture, 0, &bytes);
                    self.shown = Some(origin);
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

struct Field {
    side: i32,
    step: i32,
    stride: usize,
    values: Vec<Light>,
}

// Store the coarser shell already reduced to the finer shell's angular bins. Angular
// averaging and spatial interpolation commute. Each spatial tap then needs only one read.
impl Field {
    fn neighbors(&self, p: IVec3) -> [(usize, f32); 8] {
        let q = ((p - IVec3::splat(self.step / 2)).as_vec3() / self.step as f32).clamp(Vec3::ZERO, Vec3::splat((self.side - 1) as f32));
        let lo = q.floor().as_ivec3().min(IVec3::splat(self.side - 2));
        let f = q - lo.as_vec3();
        std::array::from_fn(|i| {
            let d = IVec3::new((i & 1) as i32, ((i >> 1) & 1) as i32, (i >> 2) as i32);
            let w = Vec3::select(d.cmpeq(IVec3::ONE), f, Vec3::ONE - f);
            (offset(lo + d, self.side) as usize * self.stride, w.x * w.y * w.z)
        })
    }
}

// Only probes within a one-cell halo of geometry can be sampled by a face.
// Mark all eight interpolation parents recursively so the retained probes see
// exactly the same far intervals as in a dense solve.
fn solve(cells: &[Cell], shells: &[Shell; 3], size: i32) -> Vec<u8> {
    let grid = size + 2 * PAD;
    let mut active: [Vec<bool>; 3] = std::array::from_fn(|level| vec![false; (size >> level).pow(3) as usize]);
    let mut any = false;
    for z in 0..size {
        for y in 0..size {
            for x in 0..size {
                let p = IVec3::new(x, y, z);
                let index = offset(p + IVec3::splat(PAD), grid);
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
        return Vec::new();
    }
    for level in 0..2 {
        let step = 1 << level;
        let side = size / step;
        let parent = Field { side: side / 2, step: 2 * step, stride: 1, values: Vec::new() };
        for k in 0..side.pow(3) {
            if !active[level][k as usize] {
                continue;
            }
            let p = IVec3::new(k % side, k / side % side, k / (side * side)) * step + IVec3::splat(step / 2);
            for (i, _) in parent.neighbors(p) {
                active[level + 1][i] = true;
            }
        }
    }
    let mut atlas = vec![0; LAYERS * size.pow(3) as usize * 4];
    let mut far: Option<Field> = None;
    for (level, shell) in shells.iter().enumerate().rev() {
        let step = shell.step;
        let side = size / step;
        let stride = shell.weights.len();
        // Only the two outer shells need storage. Project the innermost directly into the atlas.
        let count = side.pow(3) as usize;
        let mut values = if step > 1 { vec![Light::default(); count * stride] } else { Vec::new() };
        let mut merged = vec![Light::default(); shell.rays.len()];
        for i in 0..count {
            let k = i as i32;
            let p = IVec3::new(k % side, k / side % side, k / (side * side)) * step + IVec3::splat(step / 2);
            let origin = offset(p + IVec3::splat(PAD), grid);
            // Material masks also cover solid cells, which have no irradiance probes.
            if step == 1 && cells[origin as usize].emission.max_element() > 0.0 {
                encode(&mut atlas, size, p, 12, Vec3::ONE);
            }
            if !active[level][i] {
                continue;
            }
            let taps = far.as_ref().map(|f| f.neighbors(p));
            for (j, ray) in shell.rays.iter().enumerate() {
                let (mut light, through) = interval(cells, origin, ray);
                // L[a,c) = L[a,b) + T[a,b) * L[b,c). Beyond the last shell is black.
                if through > 0.0
                    && let (Some(field), Some(taps)) = (&far, &taps)
                {
                    for &(base, w) in taps {
                        light.add(field.values[base + j], through * w);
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
                for (bin, light) in corner_bounce(cells, origin, grid, &incident).into_iter().enumerate() {
                    encode(&mut atlas, size, p, bin, light.sky);
                    encode(&mut atlas, size, p, bin + 6, light.lamps);
                }
            }
        }
        far = Some(Field { side, step, stride, values });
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
