//! Rain and snow the way vanilla draws them: a strip standing in each column around the camera,
//! turned toward it only about the vertical, with its picture scrolling down. Nothing is simulated:
//! the columns are looked up a few times a second, the strips are one instanced draw.

use glam::{DVec3, IVec3};
use weft_render::*;

use crate::assets::{Assets, decode_png};
use crate::content::content;
use crate::gpu_layout::GpuWeather;

use super::Camera;
use super::world::ClientWorld;

/// Columns this far from the camera have a strip (vanilla's fancy graphics).
const RADIUS: i32 = 10;
/// A strip goes this far up and down from the camera.
const REACH: i32 = 10;
/// Seconds between looking the columns up again, unless the camera moved to another column.
const REFRESH: f32 = 0.25;

/// A column with rain or snow in it.
#[derive(Clone, Copy)]
struct Column {
    x: i32,
    z: i32,
    bottom: i32,
    top: i32,
    /// What falls there (`registry::PrecipitationDef`).
    kind: u16,
    light: u32,
    air: [u32; 4],
    /// A number of its own: which part of the picture, how fast.
    seed: u32,
}

pub struct Weather {
    pipe: Option<PipelineId>,
    /// Each precipitation's texture and its index.
    pictures: Vec<Option<(TextureId, u32)>>,
    columns: Vec<Column>,
    // Only packs that understand the extra strip kinds may receive them.
    runoff: bool,
    /// The camera's column and how long ago they were looked up.
    built: Option<(IVec3, f32)>,
    instances: Vec<(BufferId, u32)>,
    gpu: Vec<GpuWeather>,
}

impl Weather {
    pub fn new(gpu: &mut dyn Backend, assets: &Assets) -> Weather {
        let mut w = Weather { pipe: None, pictures: Vec::new(), columns: Vec::new(), runoff: false, built: None, instances: Vec::new(), gpu: Vec::new() };
        w.reload(gpu, assets);
        w
    }

    pub fn reload(&mut self, gpu: &mut dyn Backend, assets: &Assets) {
        let made = crate::packs::compose(assets, "weather.wgsl", &[])
            .map_err(|e| e.0)
            .and_then(|(shader, _)| gpu.create_pipeline(&desc(&shader)).map_err(|e| e.0));
        match made {
            Ok(pipe) => {
                self.runoff = crate::packs::pack_uses("weather.wgsl", "fn runoff_drop(");
                self.built = None;
                if let Some(old) = self.pipe.replace(pipe) {
                    gpu.destroy_pipeline(old);
                }
            }
            Err(e) => log::error!("weather shader: {e}"),
        }
        self.drop_pictures(gpu);
        let names: Vec<&str> = content()
            .game
            .precipitations
            .iter()
            .map(|p| p.texture.as_str())
            .collect();
        self.pictures = names
            .into_iter()
            .map(|name| {
                let img = assets
                    .read(name, "textures", "png")
                    .and_then(|b| decode_png(&b));
                if img.is_none() {
                    log::error!("weather: no picture {name}");
                }
                img.map(|img| {
                    let texture = gpu.create_texture(
                        &TextureDesc { width: img.width, height: img.height, mips: 1, format: Format::Rgba8Srgb, render_target: false },
                        name,
                    );
                    gpu.write_texture(texture, 0, &img.rgba);
                    (texture, gpu.texture_index(texture))
                })
            })
            .collect();
    }

    fn drop_pictures(&mut self, gpu: &mut dyn Backend) {
        for (t, _) in self.pictures.iter_mut().filter_map(|p| p.take()) {
            gpu.destroy_texture(t);
        }
    }

    pub fn destroy(&mut self, gpu: &mut dyn Backend) {
        if let Some(p) = self.pipe.take() {
            gpu.destroy_pipeline(p);
        }
        self.drop_pictures(gpu);
        for (b, _) in self.instances.drain(..) {
            gpu.destroy_buffer(b);
        }
    }

    /// The columns open to the sky around `eye`, each from what stops it to the top of its strip.
    fn look_up(&mut self, eye: IVec3, world: &ClientWorld) {
        let c = content();
        self.columns.clear();
        // chiacraft: the Minecraft look (`app::api::mc_look`) has vanilla's whole square of columns,
        // the camera's own and its neighbours too: the drops there are vanilla's wide near streaks
        // (mc1202 r3, rain: ours thin without them).
        let mc = crate::app::api::mc_look();
        let plain = crate::app::api::plain();
        for dz in -RADIUS..=RADIUS {
            for dx in -RADIUS..=RADIUS {
                // The pack fades nearby drops in the shader and needs close
                // columns for the small splashes at the player's feet.
                let inner = if plain { 9 } else if self.runoff { 0 } else { 1 };
                if !mc && !(inner..=RADIUS * RADIUS).contains(&(dx * dx + dz * dz)) {
                    continue;
                }
                let (x, z) = (eye.x + dx, eye.z + dz);
                let top = eye.y + REACH;
                // A roof over it, or nothing loaded there.
                if world
                    .light_loaded(IVec3::new(x, top, z))
                    .is_none_or(|l| weft_abi::light::sky(l) < 15)
                {
                    continue;
                }
                let floor = (eye.y - REACH..top).rev().find(|&y| {
                    let s = world
                        .block_or_air(IVec3::new(x, y, z))
                        .unwrap_or(crate::content::AIR);
                    c.states[s as usize].flags & (weft_abi::block_flags::SOLID | weft_abi::block_flags::LIQUID) != 0
                });
                let bottom = floor.map_or(eye.y - REACH, |y| y + 1);
                if bottom >= top {
                    continue;
                }
                let cell = IVec3::new(x, bottom, z);
                // Not this biome's weather (a mod's rain by place).
                if !world.rains_at(cell) {
                    continue;
                }
                let biome = world
                    .cube(cell >> 4i32)
                    .map_or(0, |cube| cube.biome((x & 15) as usize, (z & 15) as usize));
                let mut kind = c
                    .biome_precipitation
                    .get(biome as usize)
                    .copied()
                    .unwrap_or(0);
                // Wherever a mod's weather says it snows now (`set_air`), snow.
                if world.air_at(cell).3 & weft_abi::air_flags::SNOWING != 0
                    && let Some(&snow) = c
                        .game
                        .catalog
                        .ids(weft_abi::entry_kind::PRECIPITATION)
                        .get("core:snow")
                {
                    kind = snow as u16;
                }
                let seed = (x.wrapping_mul(3121) ^ z.wrapping_mul(45238971)) as u32;
                // chiacraft (new-settings): `core:weather_density`, the same columns left out
                // each frame (by their own hash), so the rain thins without flicker.
                let keep = crate::settings::weather_density();
                if keep < 1.0 && (seed.wrapping_mul(0x85EB_CA6B) >> 24) as f64 >= keep * 256.0 {
                    continue;
                }
                let light = world.light(cell);
                // Only resample on a column refresh. A lantern on the ground
                // should not light the entire line of rain above it.
                let air = if plain {
                    [light, light, light, 0]
                } else {
                    let sample = |dy: i32| world.light(IVec3::new(x, (bottom + dy).min(top), z));
                    let base = match floor {
                        None => 0,
                        Some(_) if weft_abi::light::sky(light) == 15
                            && world.block_or_air(cell - IVec3::Y).is_some_and(|s| {
                                c.states[s as usize].flags & weft_abi::block_flags::OPAQUE != 0
                            }) => 1,
                        Some(_) => 2,
                    };
                    [sample(4), sample(8), sample(16), base]
                };
                let col = Column { x, z, bottom, top, kind, light, air, seed: seed.wrapping_mul(0x9E37_79B1) >> 8 };
                // Keep the drip directly over the camera even when regular
                // rain skips the eye column.
                if mc || dx != 0 || dz != 0 {
                    self.columns.push(col);
                }
                if self.runoff && !plain && floor.is_some() && weft_abi::light::sky(light) == 15
                    && c.game.precipitations.get(kind as usize).is_some_and(|p| p.name == "core:rain")
                {
                    self.runoff_at(world, col);
                }
            }
        }
    }

    // Start at the first rain hit, never underneath another roof. An
    // eave needs free space underneath and a clear lip beside it. A
    // canopy drains through its leaves down to the first open cell.
    fn runoff_at(&mut self, world: &ClientWorld, col: Column) {
        use weft_abi::block_flags::{LIQUID, OPAQUE, SOLID};
        let c = content();
        let leaves = c.components.id("leaves");
        let is_leaf = |s: u32| {
            leaves.is_some_and(|tag| c.components.has(crate::components::BLOCK, s, tag)) || c.block_of(s).name.ends_with("_leaves")
        };
        let clear = |p| world.block_or_air(p).is_some_and(|s| c.states[s as usize].flags & (SOLID | LIQUID) == 0);
        let mut source = IVec3::new(col.x, col.bottom - 1, col.z);
        let Some(state) = world.block_or_air(source) else { return };
        let leaf = is_leaf(state);
        if !leaf && c.states[state as usize].flags & OPAQUE == 0 {
            return;
        }
        let opaque = |p| world.block_or_air(p).is_some_and(|s| c.states[s as usize].flags & OPAQUE != 0);
        // Walk a continuous canopy, never through a trunk or wall.
        if leaf {
            for _ in 0..9 {
                if !world.block_or_air(source - IVec3::Y).is_some_and(is_leaf) {
                    break;
                }
                source -= IVec3::Y;
            }
        }
        let mut emit = |at: IVec3, mode: u32| {
            let mut bottom = at.y;
            while bottom > at.y - REACH && clear(IVec3::new(at.x, bottom - 1, at.z)) {
                bottom -= 1;
            }
            if bottom == at.y {
                return;
            }
            let light = |dy: i32| world.light(IVec3::new(at.x, (bottom + dy).min(at.y - 1), at.z));
            self.columns.push(Column {
                x: at.x, z: at.z, bottom, top: at.y, kind: col.kind,
                light: light(0), air: [light(4), light(8), light(16), mode],
                seed: col.seed ^ mode.wrapping_mul(0x92d68ca3),
            });
        };
        // air.w 3..6: runoff over +X, -X, +Z, -Z. 7: a leaf underside.
        if leaf {
            emit(source, 7);
        } else {
            for (i, dir) in [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z].into_iter().enumerate() {
                if !clear(source + dir) || !opaque(source - dir) {
                    continue;
                }
                // A gable can be several blocks deep. Follow its exposed
                // face down to the lip, stopping at any ledge or wall.
                let mut lip = source;
                while lip.y > source.y - REACH && opaque(lip - IVec3::Y) && clear(lip - IVec3::Y + dir) {
                    lip -= IVec3::Y;
                }
                if clear(lip - IVec3::Y) {
                    emit(lip + dir, 3 + i as u32);
                }
            }
        }
    }

    /// `ticks`: elapsed game ticks, with the fraction of one.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(
        &mut self,
        gpu: &mut dyn Backend,
        list: &mut CommandList,
        frame: &FrameInfo,
        cam: &Camera,
        scene: BufferId,
        world: &ClientWorld,
        field: crate::weather::WeatherField,
        ticks: f64,
        dt: f32,
        intensity: f32,
    ) {
        let Some(pipe) = self.pipe else { return };
        let content = content();
        if intensity <= 0.0 {
            self.built = None;
            return;
        }
        // The Minecraft look: vanilla's rain doesn't stop at the clouds.
        let ceiling = field
            .clouds
            .filter(|_| (field.forced.is_none() || field.front.is_some()) && !crate::app::api::mc_look())
            .map_or(f64::INFINITY, |cloud| {
                cloud.height + crate::config::by_name("core:cloud_height").map_or(0.0, crate::config::get) as f64
            });
        let eye = cam.pos.floor().as_ivec3();
        match &mut self.built {
            Some((was, since)) if *was == eye && *since + dt < REFRESH => *since += dt,
            _ => {
                self.look_up(eye, world);
                self.built = Some((eye, 0.0));
            }
        }
        let gust = [(-0.23 - 0.09 * (ticks * 0.027).sin()) as f32, (0.13 + 0.11 * (ticks * 0.016).sin()) as f32];
        self.gpu.clear();
        for c in &self.columns {
            // These strips span only the listener's immediate surroundings.
            // Use the same envelope as the rain sound, including its tail.
            let top_y = (c.top as f64).min(ceiling);
            if top_y <= c.bottom as f64 {
                continue;
            }
            let Some(Some((_, picture))) = self.pictures.get(c.kind as usize) else { continue };
            let p = &content.game.precipitations[c.kind as usize];
            let rain = p.name == "core:rain";
            let random = (c.seed & 255) as f64 / 255.0;
            let rel = DVec3::new(c.x as f64 + 0.5, 0.0, c.z as f64 + 0.5) - DVec3::new(cam.pos.x, 0.0, cam.pos.z);
            // The Minecraft look: vanilla's fade, out to the square's corners (none past 1.41).
            if c.air[3] >= 3 && top_y < c.top as f64 {
                continue;
            }
            let dist = (rel.length() as f32 / RADIUS as f32).min(if crate::app::api::mc_look() { 2.0f32.sqrt() } else { 1.0 });
            // Rain falls quickly, three times vanilla's speed, each column a little differently;
            // what is much slower (snow) drifts sideways as it comes down.
            let speed = p.speed as f64;
            let (slide, fall_rate) = if speed < 0.5 {
                ((ticks * 0.01 * (random - 0.5)).rem_euclid(1.0) as f32, (1.0 / 512.0 + random / 2048.0) * speed / 0.1)
            } else if rain && crate::app::api::plain() {
                // Vanilla's own speed (`LevelRenderer.renderSnowAndRain`, (3 + random) / 32 a tick).
                (0.0, (3.0 + random) / 32.0)
            } else {
                (0.0, (3.0 + random) * 3.0 / 32.0 * speed)
            };
            // chiacraft: the plain look (no shader pack, `api::plain`) draws vanilla's rain, every
            // column, at full strength, the whole picture across (its four thin streaks a block, as
            // vanilla's), in its picture's own colour and straight down; the soft grey leaning rain
            // is the shader pack's.
            let vanilla = rain && crate::app::api::plain();
            let alpha = ((1.0 - dist * dist) * 0.5 + 0.5) * intensity * if rain && !vanilla { 0.34 } else { 1.0 };
            let (bottom, top) = ((c.bottom as f64 - cam.pos.y) as f32, (top_y - cam.pos.y) as f32);
            self.gpu.push(GpuWeather {
                place: [rel.x as f32, bottom, rel.z as f32, top],
                // A quarter of the picture across, four blocks of it up.
                uv: [
                    if vanilla { 0.0 } else { ((c.seed >> 8) & 3) as f32 * 0.25 + slide },
                    // Anchor both the texture and the drop mask in world Y. Clipping the
                    // strip to the camera's reach or to a roof must not change their phase.
                    (-top_y * 0.25 - ticks * fall_rate).rem_euclid(1024.0) as f32,
                    (top_y - c.bottom as f64) as f32 * 0.25,
                    alpha,
                ],
                // The wind leans the paths in world space. Stagger the 16-block
                // repeat per column so its seam doesn't line up across the view.
                wind: if vanilla {
                    [0.0, 0.0, (-top_y / 16.0 + random).rem_euclid(1.0) as f32, -1.0]
                } else if rain {
                    [gust[0], gust[1], (-top_y / 16.0 + random).rem_euclid(1.0) as f32, 1.0]
                } else {
                    [0.0; 4]
                },
                data: [*picture, c.light, c.seed, if vanilla { 255 } else { (p.density * 255.0) as u32 }],
                air: c.air,
            });
        }
        if self.gpu.is_empty() {
            return;
        }
        let n = self.gpu.len() as u32;
        let stride = size_of::<GpuWeather>() as u64;
        let buf = crate::gpu_layout::frame_buffer(gpu, &mut self.instances, frame.slot, n, stride, usage::STORAGE, "weather");
        gpu.mapped(buf)[..self.gpu.len() * stride as usize].copy_from_slice(bytemuck::cast_slice(&self.gpu));
        list.pipeline(pipe);
        list.bind(crate::gpu_layout::bind::weather::COLUMNS, buf);
        list.bind(crate::gpu_layout::bind::weather::SCENE, scene);
        list.push(Cmd::Draw { vertices: 6, instances: n, first_vertex: 0, first_instance: 0 });
    }
}

/// The rain and snow's pipeline from the weather shader.
fn desc(shader: &Shader) -> PipelineDesc<'_> {
    PipelineDesc {
        label: "weather",
        shader,
        vertex: "vs",
        fragment: Some("fs"),
        color: Some(crate::post::world_format()),
        depth: Some(DepthState { write: false, compare: Compare::GreaterEqual }),
        // Precipitation blends RGB over the world. Preserve the signed
        // reflection mask beneath it. Coverage for TAA is in motion.w.
        blend: Blend::AlphaOver,
        cull_back: false,
        topology: Topology::Triangles,
        motion: crate::post::motion(),
    }
}

/// chiacraft: the weather shader composed for `warm_descs` (`Weather::reload` makes it too).
pub(crate) fn warm_shader(assets: &Assets) -> Option<Shader> {
    crate::packs::compose(assets, "weather.wgsl", &[])
        .ok()
        .map(|(s, _)| s)
}

/// chiacraft: the pipeline `Weather::reload` makes, warmed before a shader pack goes in.
pub(crate) fn warm_descs(shader: &Shader) -> Vec<PipelineDesc<'_>> {
    vec![desc(shader)]
}
