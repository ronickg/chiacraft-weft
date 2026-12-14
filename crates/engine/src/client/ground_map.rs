//! The ground's height about the camera, for shader packs (`Scene::ground_map`, `core:ground_map`):
//! a picture 256 cells each way, 4 blocks a cell (1024 blocks), each cell the top of the ground
//! under the open sky, leaves and other see-through blocks left out, so a pack knows where the
//! land lies under a forest's crowns (chiacraft's mist banks fill valleys and forest floors up to
//! under the crowns, as Bliss's do; held to the sea's height alone, the mist lay over the lakes
//! only, or over the crowns all in the sun, and the canopy's shade never fell on it: the look's
//! live sweeps, 11-24).
//!
//! A cell is the lowest of four columns in it, so a trunk (an opaque log) does not stand up as a
//! spike. Texels: r and g the height's top block + 1, plus 2048, high byte first; b 255 where the
//! top is a liquid; a 255 where it is known (0: its cubes are not here, or nothing solid). It is
//! built on the CPU two rows of cubes a frame and uploaded when a pass ends (the last pass shown
//! meanwhile); a camera 64 blocks from the middle starts a pass about itself.

use glam::{DVec3, IVec3};
use weft_render::{Backend, Format, TextureDesc, TextureId};

use super::world::ClientWorld;
use crate::content::content;

/// Cells each way.
const SIDE: usize = 256;
/// Blocks a cell covers each way.
const CELL: usize = 4;
/// Cubes (16 blocks) the map covers each way.
const CUBES: i32 = (SIDE * CELL / 16) as i32;
/// Rows of cubes built a frame (the whole in 32 frames).
const ROWS_A_FRAME: i32 = 2;
/// How far the camera may move from the map's middle before it is rebuilt about it (cubes).
const RECENTRE: i32 = 4;
/// Cubes scanned over and under the camera's.
const SCAN_OVER: i32 = 12;
const SCAN_UNDER: i32 = 24;
/// Added to heights so they stay positive in 16 bits.
const OFFSET: i32 = 2048;

#[derive(Default)]
pub struct GroundMap {
    texture: Option<(TextureId, u32)>,
    /// The pass being built, and its corner (cubes, x and z) and dimension.
    texels: Vec<u8>,
    building: Option<(u32, IVec3)>,
    /// The next row of cubes to build.
    next: i32,
    /// The corner of the map last uploaded (the one the scene points at).
    shown: Option<IVec3>,
    /// What the scene gets (`Scene::ground_map`): x the bindless index + 1 (0: none), y the blocks
    /// a cell covers, z and w the map's corner x and z from the camera (blocks).
    pub scene: [f32; 4],
}

impl GroundMap {
    pub fn destroy(&mut self, gpu: &mut dyn Backend) {
        if let Some((t, _)) = self.texture.take() {
            gpu.destroy_texture(t);
        }
        self.building = None;
        self.shown = None;
        self.scene = [0.0; 4];
    }

    /// Readies this frame's map: `on` from `core:ground_map` (a pack that reads it). The texture
    /// keeps the last whole pass while the next is built, so a camera on the move never waits.
    pub fn frame(&mut self, gpu: &mut dyn Backend, on: bool, cam: DVec3, world: &ClientWorld) {
        if !on
            || !content()
                .dims
                .get(world.dim as usize)
                .is_some_and(|d| d.sky_light)
        {
            self.destroy(gpu);
            return;
        }
        let texture = *self.texture.get_or_insert_with(|| {
            let t = gpu.create_texture(
                &TextureDesc { width: SIDE as u32, height: SIDE as u32, mips: 1, format: Format::Rgba8Unorm, render_target: false },
                "ground map",
            );
            (t, gpu.texture_index(t))
        });
        self.texels.resize(SIDE * SIDE * 4, 0);
        let centre = cam.floor().as_ivec3() >> 4i32;
        let wanted = IVec3::new(centre.x - CUBES / 2, 0, centre.z - CUBES / 2);
        let restart = match self.building {
            Some((dim, e)) => dim != world.dim || (e.x - wanted.x).abs() >= RECENTRE || (e.z - wanted.z).abs() >= RECENTRE,
            None => true,
        };
        if restart {
            if self.building.is_some_and(|(dim, _)| dim != world.dim) {
                self.shown = None;
            }
            self.building = Some((world.dim, wanted));
            self.texels.fill(0);
            self.next = 0;
        }
        let edge = self.building.map_or(wanted, |b| b.1);
        let to = (self.next + ROWS_A_FRAME).min(CUBES);
        self.build_rows(world, edge, centre.y, self.next, to);
        self.next = to;
        if to >= CUBES {
            gpu.write_texture(texture.0, 0, &self.texels);
            self.shown = Some(edge);
            self.next = 0;
        }
        self.scene = match self.shown {
            Some(shown) => {
                let corner = DVec3::new(shown.x as f64 * 16.0, 0.0, shown.z as f64 * 16.0) - cam;
                [texture.1 as f32 + 1.0, CELL as f32, corner.x as f32, corner.z as f32]
            }
            None => [0.0; 4],
        };
    }

    /// Rebuilds the rows of cubes `from..to` (along z) of the map at `edge`, the camera in cube
    /// row `eye`.
    fn build_rows(&mut self, world: &ClientWorld, edge: IVec3, eye: i32, from: i32, to: i32) {
        let content = content();
        let dim = &content.dims[world.dim as usize];
        // From 192 blocks over the camera to 384 under it, within the dimension's: a dimension
        // without bounds has them at i32::MIN and MAX, and walking them every column froze the game
        // (lv3, 11-24). Ground higher up reads as that top; mist inside the rock is never seen.
        let (lo, hi) = (dim.min_cube_y.max(eye.saturating_sub(SCAN_UNDER)), dim.max_cube_y.min(eye.saturating_add(SCAN_OVER)));
        let flags = |state: u32| content.states[state as usize].flags;
        use weft_abi::block_flags::{LIQUID, OPAQUE};
        const ACROSS: usize = 16 / CELL;
        for cz in from..to {
            for cx in 0..CUBES {
                // Each cell: the lowest of its four columns' tops (`None`: not found yet).
                let mut tops = [[None::<(i32, bool)>; 4]; ACROSS * ACROSS];
                let mut left = ACROSS * ACROSS * 4;
                let mut known = false;
                for y in (lo..=hi).rev() {
                    let Some(cube) = world.cube(IVec3::new(edge.x + cx, y, edge.z + cz)) else { continue };
                    known = true;
                    if cube
                        .uniform_state()
                        .is_some_and(|s| flags(s) & (OPAQUE | LIQUID) == 0)
                    {
                        continue;
                    }
                    for (c, cell) in tops.iter_mut().enumerate() {
                        let (gx, gz) = (c % ACROSS, c / ACROSS);
                        for (k, top) in cell.iter_mut().enumerate() {
                            if top.is_some() {
                                continue;
                            }
                            // The four columns: a cell's corners, one block in.
                            let x = gx * CELL + [0, CELL - 1][k % 2];
                            let z = gz * CELL + [0, CELL - 1][k / 2];
                            let hit = (0..16).rev().find_map(|by| {
                                let f = flags(cube.get(crate::world::cube::index(x, by, z)));
                                (f & (OPAQUE | LIQUID) != 0).then_some((by as i32, f & LIQUID != 0))
                            });
                            if let Some((by, liquid)) = hit {
                                *top = Some((y * 16 + by + 1, liquid));
                                left -= 1;
                            }
                        }
                    }
                    if left == 0 {
                        break;
                    }
                }
                for (c, cell) in tops.iter().enumerate() {
                    let (gx, gz) = (c % ACROSS, c / ACROSS);
                    let px = cx as usize * ACROSS + gx;
                    let pz = cz as usize * ACROSS + gz;
                    let at = (pz * SIDE + px) * 4;
                    let low = cell.iter().flatten().min_by_key(|t| t.0);
                    self.texels[at..at + 4].copy_from_slice(&match low {
                        Some(&(h, liquid)) if known => {
                            let v = (h + OFFSET).clamp(0, 65535) as u16;
                            [(v >> 8) as u8, v as u8, if liquid { 255 } else { 0 }, 255]
                        }
                        _ => [0; 4],
                    });
                }
            }
        }
    }
}

/// A 2 km wide field of local weather, aligned to the saved terrain grid.
/// Red encodes dust (+) or mist (-), green precipitation, blue the storm deck and alpha terrain height. Keep the
/// transition history in world cells so a moving camera does not drag it.
#[derive(Default)]
pub(super) struct StormMap {
    texture: Option<(TextureId, u32)>,
    history: Vec<(glam::IVec2, glam::Vec3)>,
    origin: Option<(u32, glam::IVec2)>,
    elapsed: f32,
    active: bool,
    wet: bool,
    /// Bounds of charged cells in blocks from the map corner, padded
    /// for bilinear filtering. Empty bounds skip the extra cloud slab.
    pub charged: [f32; 4],
    pub scene: [f32; 4],
}

impl StormMap {
    pub fn destroy(&mut self, gpu: &mut dyn Backend) {
        if let Some((t, _)) = self.texture.take() {
            gpu.destroy_texture(t);
        }
        *self = Self::default();
    }

    pub fn frame(
        &mut self,
        gpu: &mut dyn Backend,
        on: bool,
        cam: DVec3,
        world: &ClientWorld,
        lod: &super::lod::Lod,
        field: crate::weather::WeatherField,
        sun: [f32; 4],
        dt: f32,
    ) {
        use glam::{DVec2, IVec2, Vec3};
        const N: i32 = 32;
        const STEP: i32 = crate::server::lod_store::BLOCK_SIDE;
        const WIDTH: i32 = STEP * N;
        const CELL_COUNT: usize = (N * N) as usize;
        if !on || !content().dims[world.dim as usize].has_weather() {
            self.destroy(gpu);
            return;
        }
        let eye = cam.floor().as_ivec3();
        let origin = IVec2::new(eye.x, eye.z).div_euclid(IVec2::splat(STEP)) - IVec2::splat(N / 2);
        let fresh = self.origin.is_none_or(|(dim, _)| dim != world.dim);
        self.elapsed += dt;
        if self.elapsed >= 0.1 || self.origin != Some((world.dim, origin)) {
            let mut bytes = [0u8; CELL_COUNT * 4];
            // A global change of preset still needs a front to gather and disperse.
            // Dust stays responsive to the smaller, wind-driven biome patches.
            let dust_k = 1.0 - (-self.elapsed / 4.0).exp();
            let lag = if field.front.is_some() { 1.5 } else { 12.0 };
            let rain_k = 1.0 - (-self.elapsed / lag).exp();
            // Follow the actual sun, including the seasonal tilt. The
            // mod supplies the local humidity-dependent morning fog.
            let morning = super::smoothstep(0.0, 0.25, sun[0])
                * super::smoothstep(-0.38, -0.08, sun[1])
                * (1.0 - super::smoothstep(0.12, 0.48, sun[1]));
            let blend = Vec3::new(dust_k, rain_k, rain_k);
            self.wet = false;
            self.charged = [WIDTH as f32, WIDTH as f32, 0.0, 0.0];
            self.history.resize(CELL_COUNT, (IVec2::MAX, Vec3::ZERO));
            self.active = false;
            let defs = &content().game.weathers;
            for i in 0..CELL_COUNT {
                let cell = origin + IVec2::new(i as i32 % N, i as i32 / N);
                let p = cell * STEP + IVec2::splat(STEP / 2);
                let sample = lod.weather_sample(world.dim, cell);
                let biome = world.biome_at(IVec3::new(p.x, eye.y, p.y)).or_else(|| sample.map(|s| s.0));
                let air = biome.and_then(|b| world.air.0.binary_search_by_key(&u32::from(b), |a| a.0).ok());
                let h = sample.map_or(63, |s| s.1.clamp(0, 510));
                let banks = air.map_or(0.0, |j| {
                    let a = world.air.0[j];
                    if a.4 & weft_abi::air_flags::DUST != 0 {
                        return a.1;
                    }
                    // Calm lowlands and water retain a thin inversion.
                    // Exposed slopes and windy biomes clear first.
                    let calm = 1.0 - super::smoothstep(3.5, 7.0, a.2);
                    let basin = 1.0 - super::smoothstep(70.0, 165.0, h as f32);
                    -morning * calm * basin * (a.1 * 10.0).clamp(0.0, 1.0)
                });
                let wet = world.rain_in.as_ref().is_none_or(|ids| biome.is_some_and(|b| ids.binary_search(&u32::from(b)).is_ok()));
                let xz = DVec2::new(p.x as f64, p.y as f64);
                let w = &defs[field.forced.unwrap_or_else(|| field.at(xz)) as usize];
                let (rain, deck) = if wet && w.falls() {
                    let strength = w.look.falls;
                    if let Some(front) = field.front {
                        let f = front.sample(xz);
                        let charge = if w.lightning() { 0.4 * f.core } else { 0.0 };
                        (strength * f.rain, strength * (0.6 * f.deck + charge))
                    } else {
                        (strength, if w.lightning() { strength } else { 0.0 })
                    }
                } else {
                    (0.0, 0.0)
                };
                let target = Vec3::new(banks * (1.0 - rain), rain, deck);
                let slot = (cell.y.rem_euclid(N) * N + cell.x.rem_euclid(N)) as usize;
                let (key, previous) = self.history[slot];
                let value = if fresh || key != cell { target } else { previous + (target - previous) * blend };
                self.history[slot] = (cell, value);
                let rgb = (value.clamp(Vec3::ZERO, Vec3::ONE) * 255.0).round().as_uvec3();
                // Exact zero at byte 128. Linear filtering also softens
                // the boundary between dry and humid biomes.
                let bank = (128.0 + 127.0 * value.x.clamp(-1.0, 1.0)).round() as u8;
                self.wet |= rgb.y != 0 || rgb.z != 0;
                // 153 / 255 is the highest uncharged shelf (bc_coverage).
                if rgb.z > 153 {
                    let q = ((cell - origin) * STEP).as_vec2();
                    self.charged[0] = self.charged[0].min(q.x - STEP as f32);
                    self.charged[1] = self.charged[1].min(q.y - STEP as f32);
                    self.charged[2] = self.charged[2].max(q.x + 2.0 * STEP as f32);
                    self.charged[3] = self.charged[3].max(q.y + 2.0 * STEP as f32);
                }
                self.active |= bank != 128 || self.wet;
                bytes[i * 4..i * 4 + 4].copy_from_slice(&[bank, rgb.y as u8, rgb.z as u8, (h / 2) as u8]);
            }
            if self.active {
                let (tex, _) = *self.texture.get_or_insert_with(|| {
                    let t = gpu.create_texture(
                        &TextureDesc { width: N as u32, height: N as u32, mips: 1, format: Format::Rgba8Unorm, render_target: false },
                        "storm map",
                    );
                    (t, gpu.texture_index(t))
                });
                gpu.write_texture(tex, 0, &bytes);
            }
            self.origin = Some((world.dim, origin));
            self.elapsed = 0.0;
        }
        self.scene = match self.texture {
            Some((_, index)) if self.active => [
                index as f32 + 1.0,
                // Dust and morning mist alone do not change cloud shadows.
                if self.wet { WIDTH as f32 } else { -(WIDTH as f32) },
                (origin.x as f64 * STEP as f64 - cam.x) as f32,
                (origin.y as f64 * STEP as f64 - cam.z) as f32,
            ],
            _ => [0.0; 4],
        };
    }
}
