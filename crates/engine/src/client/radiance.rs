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

const SIDE: i32 = 24;
const RADII: [i32; 4] = [0, 2, 6, 14];
const PAD: i32 = RADII[3] + 1;
const GRID: i32 = SIDE + 2 * PAD;
const PERIOD: Duration = Duration::from_millis(125);

// Y slices across, six face normals down, first reflected sky then local lights.
const WIDTH: usize = (SIDE * SIDE) as usize;
const HEIGHT: usize = 12 * SIDE as usize;

#[derive(Default)]
pub(super) struct Cascades {
    worker: Option<Worker>,
    atlas: Option<(TextureId, u32)>,
    shown: Option<IVec3>,
    failed: bool,
    pub scene: [f32; 4],
}

struct Worker {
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
    cubes: Vec<(IVec3, Arc<Cube>)>,
    sources: Vec<(IVec3, [u8; 3])>,
}

impl Worker {
    fn new(assets: Arc<Assets>) -> std::io::Result<Self> {
        let (jobs, input) = bounded::<Snapshot>(1);
        let (output, results) = bounded(1);
        let materials = assets.clone();
        std::thread::Builder::new()
            .name("radiance cascades".into())
            .spawn(move || {
                let mut colors = FxHashMap::default();
                let shells = [Shell::new(0), Shell::new(1), Shell::new(2)];
                while let Ok(snapshot) = input.recv() {
                    let start = Instant::now();
                    let origin = snapshot.origin;
                    let cells = snapshot.voxels(&materials, &mut colors);
                    let atlas = solve(&cells, &shells);
                    log::debug!("radiance cascades at {origin:?} built in {:?}", start.elapsed());
                    if output.send((origin, atlas)).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self { assets, jobs, results, busy: false, checked: None, last: None })
    }

    fn request(&mut self, cam: DVec3, world: &ClientWorld) {
        if self.busy || self.checked.is_some_and(|t| t.elapsed() < PERIOD) {
            return;
        }
        self.checked = Some(Instant::now());
        // Snap by the coarsest spacing, so even distant rays stay fixed while walking.
        let origin = (cam / 4.0).round().as_ivec3() * 4 - IVec3::splat(SIDE / 2);
        let lo = cube_of(origin - IVec3::splat(PAD));
        let hi = cube_of(origin + IVec3::splat(SIDE + PAD - 1));
        let (bodies, epoch) = world.body_glow();
        let mut key = Key { origin, stamps: Vec::new(), glow: world.glow.epoch, bodies: epoch };
        let mut cubes = Vec::new();
        for z in lo.z..=hi.z {
            for y in lo.y..=hi.y {
                for x in lo.x..=hi.x {
                    let p = IVec3::new(x, y, z);
                    key.stamps.push(world.cube_stamped(p).map(|(cube, stamp)| {
                        cubes.push((p, cube.clone()));
                        stamp
                    }));
                }
            }
        }
        if cubes.is_empty() || self.last.as_ref() == Some(&key) {
            return;
        }
        let mut sources = world.glow.sources().to_vec();
        sources.extend(bodies.iter().filter_map(|(&p, &v)| {
            let local = p - origin + IVec3::splat(PAD);
            (local.min_element() >= 0 && local.max_element() < GRID).then_some((p, v))
        }));
        self.last = Some(key);
        // Exactly one job outstanding. A closed channel is handled by frame on the next poll.
        self.busy = self
            .jobs
            .try_send(Snapshot { origin, cubes, sources })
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

    pub fn frame(&mut self, gpu: &mut dyn Backend, on: bool, cam: DVec3, world: &ClientWorld, assets: &Arc<Assets>) {
        if !on {
            self.destroy(gpu);
            return;
        }
        if self.failed {
            return;
        }
        if self
            .worker
            .as_ref()
            .is_some_and(|w| !Arc::ptr_eq(&w.assets, assets))
        {
            self.invalidate();
        }
        if self.worker.is_none() {
            match Worker::new(assets.clone()) {
                Ok(w) => self.worker = Some(w),
                Err(e) => {
                    self.failed = true;
                    log::warn!("could not start radiance cascades: {e}");
                    return;
                }
            }
        }
        let worker = self.worker.as_mut().unwrap();
        match worker.results.try_recv() {
            Ok((origin, bytes)) => {
                worker.busy = false;
                let (texture, _) = *self.atlas.get_or_insert_with(|| {
                    let t = gpu.create_texture(
                        &TextureDesc {
                            width: WIDTH as u32,
                            height: HEIGHT as u32,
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
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.destroy(gpu);
                self.failed = true;
                return;
            }
        }
        worker.request(cam, world);
        self.scene = [0.0; 4];
        if let (Some(origin), Some((_, index))) = (self.shown, self.atlas) {
            let rel = (origin.as_dvec3() - cam).as_vec3();
            if (rel + Vec3::splat(SIDE as f32 * 0.5)).abs().max_element() < 8.0 {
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
}

fn offset(p: IVec3, width: i32) -> i32 {
    p.x + width * (p.y + width * p.z)
}

fn levels(rgb: [u8; 3]) -> Vec3 {
    Vec3::from_array(rgb.map(|v| (v as f32 / 15.0).powi(2)))
}

impl Snapshot {
    fn voxels(self, assets: &Assets, colors: &mut FxHashMap<u32, Vec3>) -> Vec<Cell> {
        let c = content();
        let corner = self.origin - IVec3::splat(PAD);
        // Unloaded cells terminate a ray without emitting or reflecting light.
        let mut cells = vec![Cell { opacity: 15, ..Cell::default() }; GRID.pow(3) as usize];
        for (pos, cube) in self.cubes {
            let base = pos * 16 - corner;
            let lo = base.max(IVec3::ZERO);
            let hi = (base + IVec3::splat(16)).min(IVec3::splat(GRID));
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
                        cells[offset(p, GRID) as usize] =
                            Cell { albedo, emission: levels(mat.light), light: cube.light(i), opacity: mat.opacity };
                    }
                }
            }
        }
        for (world, rgb) in self.sources {
            let p = world - corner;
            if p.min_element() >= 0 && p.max_element() < GRID {
                let cell = &mut cells[offset(p, GRID) as usize];
                cell.emission = cell.emission.max(levels(rgb));
            }
        }
        cells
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
    fn new(level: usize) -> Self {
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
                    rays.push(crossings(dir, RADII[level] as f32, RADII[level + 1] as f32));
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
fn crossings(dir: Vec3, start: f32, end: f32) -> Vec<Crossing> {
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
            path.push(Crossing { at: offset(p, GRID), from: offset(prev, GRID), length });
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

fn solve(cells: &[Cell], shells: &[Shell; 3]) -> Vec<u8> {
    let mut atlas = vec![0; WIDTH * HEIGHT * 4];
    let mut far: Option<Field> = None;
    for shell in shells.iter().rev() {
        let step = shell.step;
        let side = SIDE / step;
        let stride = shell.weights.len();
        // Only the two outer shells need storage. Project the innermost directly into the atlas.
        let count = side.pow(3) as usize;
        let mut values = if step > 1 { vec![Light::default(); count * stride] } else { Vec::new() };
        let mut merged = vec![Light::default(); shell.rays.len()];
        for i in 0..count {
            let k = i as i32;
            let p = IVec3::new(k % side, k / side % side, k / (side * side)) * step + IVec3::splat(step / 2);
            let origin = offset(p + IVec3::splat(PAD), GRID);
            // A coarse probe may sit in rock: its interval still begins several blocks away.
            if step == 1 && cells[origin as usize].opacity >= 15 {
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
            for (bin, samples) in shell.weights.iter().enumerate() {
                let mut out = Light::default();
                for &(j, w) in samples {
                    out.add(merged[j], w);
                }
                if step == 1 {
                    encode(&mut atlas, p, bin, out.sky);
                    encode(&mut atlas, p, bin + 6, out.lamps);
                } else {
                    values[i * stride + bin] = out;
                }
            }
        }
        far = Some(Field { side, step, stride, values });
    }
    atlas
}

// Store square-root RGB for dark gradients. Alpha excludes missing and solid probes
// when the pack filters each slice. The atlas starts with all channels zero.
fn encode(atlas: &mut [u8], p: IVec3, layer: usize, light: Vec3) {
    let x = (p.x + SIDE * p.y) as usize;
    let y = p.z as usize + SIDE as usize * layer;
    let i = 4 * (x + WIDTH * y);
    let rgb = light.to_array().map(|v| (v.sqrt() * 255.0).round() as u8);
    atlas[i..i + 3].copy_from_slice(&rgb);
    atlas[i + 3] = 255;
}
