//! Backend-neutral rendering interface. Only crates under `backends/` talk to a graphics API.
//!
//! Model: no vertex buffers (shaders pull from storage buffers), all sampled textures live in a
//! global bindless table (group 0), per-draw buffers are group 1, small per-draw data may go
//! through push constants (`var<immediate>`). Shaders are WGSL, prefixed with [`PRELUDE`].

pub mod crumb;
mod shader;

pub use shader::{BufferKind, Shader, ShaderError};

use raw_window_handle::{HasDisplayHandle, HasWindowHandle};

/// Handles to a backend's objects: indices into a list with free slots reused.
///
/// (chiacraft) A freed slot is reused only once [`Slab::QUARANTINE`] others were freed after it
/// (first freed, first reused): a handle something still held past its object's end then finds an
/// empty slot ("stale render handle", with the buffer's name in Vulkan) instead of another object
/// of another size. Reused at once, a reload's freed buffers were taken by its new ones straight
/// away, and a pass still binding an old one read a new one past its end: ERROR_DEVICE_LOST on the
/// 5090 (material-maps' seamC_warmA, remix-gap row 50).
pub struct Slab<T> {
    pub items: Vec<Option<T>>,
    free: std::collections::VecDeque<u32>,
}

impl<T> Default for Slab<T> {
    fn default() -> Self {
        Slab { items: Vec::new(), free: std::collections::VecDeque::new() }
    }
}

impl<T> Slab<T> {
    /// Freed slots kept empty before one is reused.
    pub const QUARANTINE: usize = 1024;
    pub fn insert(&mut self, v: T) -> u32 {
        if self.free.len() > Self::QUARANTINE
            && let Some(i) = self.free.pop_front()
        {
            self.items[i as usize] = Some(v);
            i
        } else {
            self.items.push(Some(v));
            self.items.len() as u32 - 1
        }
    }
    pub fn remove(&mut self, i: u32) -> Option<T> {
        let v = self.items.get_mut(i as usize)?.take();
        if v.is_some() {
            self.free.push_back(i);
        }
        v
    }
    /// The object at `i`, if it is still there.
    pub fn try_get(&self, i: u32) -> Option<&T> {
        self.items.get(i as usize)?.as_ref()
    }
    pub fn get(&self, i: u32) -> &T {
        self.items[i as usize]
            .as_ref()
            .expect("stale render handle")
    }
    pub fn get_mut(&mut self, i: u32) -> &mut T {
        self.items[i as usize]
            .as_mut()
            .expect("stale render handle")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BufferId(pub u32);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextureId(pub u32);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PipelineId(pub u32);
/// A ray-tracing acceleration structure ([`Backend::ray_query`]): a bottom-level one over
/// triangles ([`Backend::create_blas`]) or a top-level one over instances of those
/// ([`Backend::create_tlas`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AccelId(pub u32);

/// Global WGSL declarations every shader can use. Texture handles index into these arrays.
/// The `mipped` samplers clamp too: textures are never tiled, and wrapping would blend the edge
/// texels of a face with the opposite edge (seams between overlays and cutout blocks).
pub const PRELUDE: &str = r#"enable wgpu_binding_array;
@group(0) @binding(0) var textures: binding_array<texture_2d<f32>, 65536>;
@group(0) @binding(1) var nearest_clamp: sampler;
@group(0) @binding(2) var linear_clamp: sampler;
@group(0) @binding(3) var nearest_mipped: sampler;
@group(0) @binding(4) var linear_mipped: sampler;
"#;

/// For GPUs without draws whose count a shader wrote: copies `max` draw records of `stride` words
/// to `dst`, zeroing those at or past the count, so a plain indirect draw of `max` does the same.
pub const DRAW_COMPACTION: &str = r#"
struct Args { src: u32, count: u32, max: u32, dst: u32, stride: u32 }
@group(1) @binding(0) var<storage, read> src: array<u32>;
@group(1) @binding(1) var<storage, read> counts: array<u32>;
@group(1) @binding(2) var<storage, read_write> dst: array<u32>;
var<immediate> a: Args;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= a.max {
        return;
    }
    let live = i < counts[a.count];
    for (var w = 0u; w < a.stride; w++) {
        dst[a.dst + i * a.stride + w] = select(0u, src[a.src + i * a.stride + w], live);
    }
}
"#;

/// A draw whose count a shader wrote, on a GPU without those: its records are copied by
/// `DRAW_COMPACTION` to `at` in a buffer of compacted ones, `args` being the shader's immediates.
pub struct CountDraw {
    pub buffer: BufferId,
    pub count_buffer: BufferId,
    pub max: u32,
    pub at: u64,
    pub args: [u32; 5],
}

/// chiacraft: the pipeline a backend is compiling now (its label), empty between: a crash report
/// names it when the driver's compiler faults (`weft_engine::diag`; a fault on the Windows main
/// thread after the pack's pipelines warmed, 11-26). Per thread, with its set (`crumb`).
pub fn compiling(label: &str) {
    if label.is_empty() {
        crumb::done();
    } else {
        crumb::compiling(label, None);
    }
}

/// The pipeline this thread is compiling, if any (never waits: a crash may hold a lock).
pub fn compiling_now() -> Option<String> {
    crumb::here().map(|c| c.to_string())
}

/// The count draws of the pass starting at `cmds[0]`, one after another, and the bytes they take.
pub fn count_draws(cmds: &[Cmd]) -> (Vec<CountDraw>, u64) {
    let mut at = 0;
    let draws = cmds
        .iter()
        .take_while(|c| !matches!(c, Cmd::EndPass))
        .filter_map(|c| {
            let (buffer, offset, count_buffer, count_offset, max, stride) = match *c {
                Cmd::DrawIndexedIndirectCount { buffer, offset, count_buffer, count_offset, max } => {
                    (buffer, offset, count_buffer, count_offset, max, size_of::<DrawIndexedArgs>() as u64)
                }
                Cmd::DrawIndirectCount { buffer, offset, count_buffer, count_offset, max } => {
                    (buffer, offset, count_buffer, count_offset, max, size_of::<DrawArgs>() as u64)
                }
                _ => return None,
            };
            let args = [(offset / 4) as u32, (count_offset / 4) as u32, max, (at / 4) as u32, (stride / 4) as u32];
            let draw = CountDraw { buffer, count_buffer, max, at, args };
            at += max as u64 * stride;
            Some(draw)
        })
        .collect();
    (draws, at)
}

/// Every texture of every kind is its own entry (blocks, items, particles, skins, GUI, each
/// animation frame): big packs have thousands; face records keep 16-bit indices.
pub const MAX_TEXTURES: u32 = 65536;

pub mod usage {
    pub const STORAGE: u32 = 1;
    pub const INDIRECT: u32 = 2;
    pub const UNIFORM: u32 = 4;
    /// Persistently mapped and written directly by the CPU. The caller must not overwrite a range the
    /// GPU may still read (use one range per frame in flight).
    pub const HOST: u32 = 8;
    pub const INDEX: u32 = 16;
    /// Written by the GPU and read by the CPU through `mapped`, once the frame that wrote it is
    /// done (the next time its frame slot comes round).
    pub const READBACK: u32 = 32;
    /// Read by acceleration structure builds ([`BlasGeometry`]). Only with [`Backend::ray_query`].
    pub const ACCEL_INPUT: u32 = 64;
}

/// One set of triangles of a bottom-level acceleration structure.
#[derive(Clone, Copy, Debug)]
pub struct BlasGeometry {
    /// Positions, three `f32` each, `vertex_stride` bytes apart from `vertex_offset`
    /// (a buffer made with [`usage::ACCEL_INPUT`]); `vertices` of them.
    pub vertices: BufferId,
    pub vertex_offset: u64,
    pub vertex_stride: u32,
    pub vertex_count: u32,
    /// 32-bit indices, three a triangle, into those positions, from `index_offset`.
    pub indices: BufferId,
    pub index_offset: u64,
    pub triangles: u32,
    /// false: a ray query hands each hit to the shader as a candidate, to accept or pass through
    /// (see-through texels); true: every hit counts.
    pub opaque: bool,
}

/// One instance of a bottom-level acceleration structure in a top-level one.
#[derive(Clone, Copy, Debug)]
pub struct TlasInstance {
    /// Row-major 3x4, from the BLAS's space to the TLAS's.
    pub transform: [[f32; 4]; 3],
    /// What a hit reports as `instance_custom_data` (24 bits).
    pub custom: u32,
    /// A ray skips it unless its cull mask shares a bit with this.
    pub mask: u8,
    /// Every hit on it counts, its see-through geometry's too, without asking the shader.
    pub opaque: bool,
    pub blas: AccelId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Rgba8Srgb,
    Rgba8Unorm,
    R8Unorm,
    Rgba16Float,
    Rg16Float,
    Depth32,
    /// Whatever the presentation surface uses.
    Surface,
}

impl Format {
    pub fn bytes_per_pixel(self) -> u32 {
        match self {
            Format::R8Unorm => 1,
            Format::Rgba16Float => 8,
            _ => 4,
        }
    }
}

#[derive(Clone, Debug)]
pub struct TextureDesc {
    pub width: u32,
    pub height: u32,
    pub mips: u32,
    pub format: Format,
    pub render_target: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    None,
    Alpha,
    Premultiplied,
    Additive,
    /// As `Alpha` on the colour, the image's own alpha kept (as `Additive` keeps it): for what is
    /// laid over the world and is not a surface, so it leaves the world image's alpha (the water
    /// and mirror mask the effects read) as the surface under it wrote it. Blended particles: with
    /// `Alpha` their alpha read as water where a floor lay behind them, and the reflections
    /// mirrored the ceiling into the smoke (a dark band over a campfire, living fire 12-04).
    AlphaOver,
    /// chiacraft (phone cutout split, 12-06): the colour attachment left as it is (write mask 0):
    /// a depth-only draw inside a pass with colour.
    NoColor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compare {
    Always,
    Greater,
    GreaterEqual,
    Less,
    LessEqual,
    /// Only where the depth is already this fragment's (a second pass over a depth pre-pass).
    Equal,
}

#[derive(Clone, Copy, Debug)]
pub struct DepthState {
    pub write: bool,
    pub compare: Compare,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topology {
    Triangles,
    Lines,
}

pub struct PipelineDesc<'a> {
    pub label: &'a str,
    pub shader: &'a Shader,
    pub vertex: &'a str,
    pub fragment: Option<&'a str>,
    pub color: Option<Format>,
    pub depth: Option<DepthState>,
    pub blend: Blend,
    pub cull_back: bool,
    pub topology: Topology,
    /// Drawn in a pass with a motion image as well ([`Cmd::BeginPass`]'s `motion`,
    /// [`MOTION_FORMAT`]): the fragment entry writes it at `@location(1)` if it has that output,
    /// and leaves it as it is (write mask 0) if not, so shaders without motion keep working.
    pub motion: bool,
}

/// The motion image's format (`PipelineDesc::motion`): xy where the pixel was last frame minus
/// where it is now, in UV (0..1 across the image, y down), z the depth of the surface that wrote
/// it (reverse Z), w the share of the pixel that is not to be gathered over frames (reactive).
pub const MOTION_FORMAT: Format = Format::Rgba16Float;

/// The reserved fs_taa entry writes history length and speed at location 1.
/// All other motion attachments retain depth and reactive coverage too.
pub const TAA_COUNT_FORMAT: Format = Format::Rg16Float;
impl PipelineDesc<'_> {
    pub fn secondary_format(&self) -> Option<Format> {
        self.motion
            .then_some(if self.fragment == Some("fs_taa") { TAA_COUNT_FORMAT } else { MOTION_FORMAT })
    }
}

pub struct ComputeDesc<'a> {
    pub label: &'a str,
    pub shader: &'a Shader,
    pub entry: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Surface,
    Texture(TextureId),
}

#[derive(Clone, Copy, Debug)]
pub enum Cmd {
    BeginPass {
        color: Option<(Target, Option<[f32; 4]>)>,
        depth: Option<(TextureId, Option<f32>)>,
        /// A second color image, at `@location(1)` ([`PipelineDesc::secondary_format`]); every pipeline drawn in
        /// the pass must be made with `PipelineDesc::motion`.
        motion: Option<(TextureId, Option<[f32; 4]>)>,
    },
    EndPass,
    SetPipeline(PipelineId),
    BindBuffer {
        binding: u32,
        buffer: BufferId,
        offset: u64,
        size: u64,
    },
    /// Range inside [`CommandList::data`].
    PushConstants {
        start: u32,
        len: u32,
    },
    Scissor {
        x: i32,
        y: i32,
        w: u32,
        h: u32,
    },
    Draw {
        vertices: u32,
        instances: u32,
        first_vertex: u32,
        first_instance: u32,
    },
    DrawIndirect {
        buffer: BufferId,
        offset: u64,
        count: u32,
    },
    /// 32-bit indices for the following indexed draws.
    IndexBuffer(BufferId),
    /// `count` [`DrawIndexedArgs`] records.
    DrawIndexedIndirect {
        buffer: BufferId,
        offset: u64,
        count: u32,
    },
    /// Up to `max` [`DrawIndexedArgs`] records, how many a shader wrote at `count_offset`.
    DrawIndexedIndirectCount {
        buffer: BufferId,
        offset: u64,
        count_buffer: BufferId,
        count_offset: u64,
        max: u32,
    },
    /// VK_EXT_mesh_shader only. Native 12-byte dispatches, no count emulation.
    DrawMeshIndirectCount {
        buffer: BufferId,
        offset: u64,
        count_buffer: BufferId,
        count_offset: u64,
        max: u32,
    },
    DrawIndirectCount {
        buffer: BufferId,
        offset: u64,
        count_buffer: BufferId,
        count_offset: u64,
        max: u32,
    },
    Dispatch {
        x: u32,
        y: u32,
        z: u32,
    },
    /// Makes shader writes visible to later commands. Only needed between compute and its consumers.
    Barrier,
    /// Sets `size` bytes of `buffer` from `offset` to the 32-bit `value`, on the GPU. Outside a
    /// pass; offset and size multiples of 4. Ordered with later commands by a [`Cmd::Barrier`].
    FillBuffer {
        buffer: BufferId,
        offset: u64,
        size: u64,
        value: u32,
    },
    /// Copies a depth texture to the start of a buffer, 32-bit floats row by row. Outside a pass.
    CopyDepthToBuffer {
        depth: TextureId,
        buffer: BufferId,
        offset: u64,
    },
    /// GPU timestamp, see [`Backend::gpu_times`].
    Mark,
    /// A GPU timestamp like [`Cmd::Mark`] (a backend handles both alike), named for a bench's
    /// finer split (`core:gpu_probes`): the time up to it is that name's.
    Probe(&'static str),
    /// Up to three more color images for the [`Cmd::BeginPass`] that follows at once, at
    /// `@location(2)` on, after its motion image (each with its clear, as `motion`); their
    /// pipelines are made by [`Backend::create_pipeline_mrt`]. The path tracer's G-buffer.
    PassExtras([Option<(TextureId, Option<[f32; 4]>)>; 3]),
    /// Builds a BLAS made by [`Backend::create_blas`] from its inputs as they are now (written
    /// before, ordered by a [`Cmd::Barrier`] when a shader wrote them). Outside a pass. What reads
    /// it after (a TLAS build, a shader) waits for it.
    BuildBlas(AccelId),
    /// Builds a TLAS from the instances [`Backend::set_tlas_instances`] gave it this frame.
    /// Outside a pass, after the builds of the BLASes it holds; shaders after it see it.
    BuildTlas(AccelId),
    /// A TLAS for the current pipeline's group 1 `binding` (a `var x: acceleration_structure`).
    BindAccel {
        binding: u32,
        accel: AccelId,
    },
    /// The backend's temporal upscaler ([`Backend::upscaler`]: DLSS through NVIDIA's Streamline
    /// on Windows) makes `output` from this frame's jittered world. Outside a pass. Inputs are
    /// read as textures; `output` comes from [`Backend::create_upscale_target`]. The guides
    /// (Ray Reconstruction's) are `NO_TEXTURE` when not given. Pipelines and bindings are gone
    /// after it: set them again.
    Upscale {
        color: TextureId,
        depth: TextureId,
        motion: TextureId,
        output: TextureId,
        /// xyz the surface's normal (camera space), w its roughness.
        normals: TextureId,
        /// The diffuse albedo, linear.
        albedo: TextureId,
        /// The specular albedo, linear.
        specular: TextureId,
        /// How far the specular rays went (blocks, in r): the path tracer's, else `NO_TEXTURE`.
        hit_distance: TextureId,
        /// An [`UpscaleParams`] at this offset in [`CommandList::data`].
        start: u32,
    },
}

/// A texture that is not there (an [`Cmd::Upscale`] guide not given).
pub const NO_TEXTURE: TextureId = TextureId(u32::MAX);

/// How much of the screen a temporal upscaler draws the world at ([`Cmd::Upscale`]). The numbers
/// are the `core:dlss` setting's. Ray Reconstruction is a flag beside it
/// ([`UpscaleParams::reconstruct`]), at the same sizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum UpscaleMode {
    Off = 0,
    /// Anti-aliasing at the screen's size (DLAA).
    Native = 1,
    /// From about 2/3 of the screen each way.
    Quality = 2,
    /// From about 0.58.
    Balanced = 3,
    /// From half.
    Performance = 4,
    /// From a third.
    UltraPerformance = 5,
}

impl UpscaleMode {
    pub const ALL: [UpscaleMode; 6] = [
        UpscaleMode::Off,
        UpscaleMode::Native,
        UpscaleMode::Quality,
        UpscaleMode::Balanced,
        UpscaleMode::Performance,
        UpscaleMode::UltraPerformance,
    ];

    pub fn from_number(n: u32) -> UpscaleMode {
        Self::ALL
            .get(n as usize)
            .copied()
            .unwrap_or(UpscaleMode::Off)
    }

    /// The share of the screen each way the world is drawn at, NVIDIA's numbers; a backend that
    /// knows better says so in [`Backend::upscale_render_size`].
    pub fn scale(self) -> f32 {
        match self {
            UpscaleMode::Quality => 2.0 / 3.0,
            UpscaleMode::Balanced => 0.58,
            UpscaleMode::Performance => 0.5,
            UpscaleMode::UltraPerformance => 1.0 / 3.0,
            _ => 1.0,
        }
    }

    /// For logs, config key suffixes (`core:dlss_model_<name>`) and the Video menu's words.
    pub fn name(self) -> &'static str {
        match self {
            UpscaleMode::Off => "off",
            UpscaleMode::Native => "dlaa",
            UpscaleMode::Quality => "quality",
            UpscaleMode::Balanced => "balanced",
            UpscaleMode::Performance => "performance",
            UpscaleMode::UltraPerformance => "ultra_performance",
        }
    }
}

/// One of the upscaler's own models ([`UpscalerInfo::models`]): its number as the upscaler takes
/// it (0 its default) and a short key for the Video menu's words (`video.base.value.model_<key>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpscaleModel {
    pub id: u32,
    pub key: &'static str,
}

/// What [`Cmd::Upscale`] needs besides the images, in [`CommandList::data`]. Matrices are glam's
/// (column-major, column vectors), camera-relative (the camera at the origin), without the jitter.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct UpscaleParams {
    /// [`UpscaleMode`] as its number.
    pub mode: u32,
    /// 1: no last frame to gather from (a teleport, a resize, a new world).
    pub reset: u32,
    /// 1: the colour is linear HDR (`core:hdr_world`), 0 linear 0..1.
    pub hdr: u32,
    /// 1: Ray Reconstruction (with the guides), at `mode`'s sizes.
    pub reconstruct: u32,
    /// The world's size (the inputs') and the output's.
    pub render: [u32; 2],
    pub output: [u32; 2],
    /// This frame's jitter in pixels of the world, x right, y down.
    pub jitter: [f32; 2],
    /// What turns the motion image's xy into -1..1 (1, 1 for ours, which are in UV).
    pub mv_scale: [f32; 2],
    /// DLSS 5's strength, 0..1.
    pub intensity: f32,
    /// Vertical field of view (radians), width over height, the near plane (blocks); the far
    /// plane is infinitely far (reverse Z).
    pub fov_y: f32,
    pub aspect: f32,
    pub near: f32,
    pub view_to_clip: [f32; 16],
    pub clip_to_view: [f32; 16],
    pub clip_to_prev_clip: [f32; 16],
    pub prev_clip_to_clip: [f32; 16],
    pub world_to_view: [f32; 16],
    pub view_to_world: [f32; 16],
    /// The camera's right, up and forward in the world, w unused.
    pub right: [f32; 4],
    pub up: [f32; 4],
    pub forward: [f32; 4],
    /// The model for this mode ([`UpscaleModel::id`], 0 the upscaler's default), and Ray
    /// Reconstruction's.
    pub model: u32,
    pub rr_model: u32,
    /// 1: DLSS 5's neural rendering over the result, at `intensity`.
    pub neural: u32,
    /// Generated frames between drawn ones (frame generation, later): 0 none.
    pub frame_gen: u32,
}

/// The temporal upscaler a backend has ([`Backend::upscaler`]), and what of it runs here: the
/// Video menu shows only that.
#[derive(Clone, Debug, Default)]
pub struct UpscalerInfo {
    /// For logs and the debug screen, e.g. "DLSS 310.4 (Streamline 2.14.16)"; empty with none.
    pub name: String,
    /// Which [`UpscaleMode`]s it runs, a bit per mode number.
    pub modes: u32,
    /// Ray Reconstruction.
    pub reconstruct: bool,
    /// DLSS 5's neural rendering.
    pub neural: bool,
    /// The most frames it generates between drawn ones (frame generation): 0 none.
    pub frame_gen: u32,
    /// Why frame generation doesn't run here, as a short code the Video menu words
    /// (`no_plugin`, `gpu`, `not_wired`, `linux`; empty when it runs or there is no upscaler).
    pub frame_gen_why: String,
    /// NVIDIA Reflex's low-latency mode ([`Backend::set_low_latency`]).
    pub low_latency: bool,
    /// Its models for the modes, and Ray Reconstruction's, the default first.
    pub models: Vec<UpscaleModel>,
    pub rr_models: Vec<UpscaleModel>,
}

/// Where the frame is, for NVIDIA Reflex's latency markers ([`Backend::latency_mark`]): the game's
/// own work before drawing (input and the update). The backend marks its submit and present itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LatencyMark {
    /// The frame starts: Reflex may sleep here first, so input is read as late as it can be.
    SimulationStart,
    /// The update is done; drawing starts.
    SimulationEnd,
}

impl UpscalerInfo {
    pub fn has(&self, mode: UpscaleMode) -> bool {
        mode != UpscaleMode::Off && self.modes & (1 << mode as u32) != 0
    }

    /// The model numbers as bits (`core:gpu_dlss_models`).
    pub fn model_bits(models: &[UpscaleModel]) -> u32 {
        models.iter().fold(0, |b, m| b | 1 << m.id.min(31))
    }
}

/// Layout of one indexed indirect draw, matches every API we care about.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct DrawIndexedArgs {
    pub indices: u32,
    pub instances: u32,
    pub first_index: u32,
    pub vertex_offset: i32,
    pub first_instance: u32,
}

/// Layout of one non-indexed indirect draw, matches every API we care about.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct DrawArgs {
    pub vertices: u32,
    pub instances: u32,
    pub first_vertex: u32,
    pub first_instance: u32,
}

/// Names and frame number travel with the query slot until the GPU finishes.
#[derive(Default)]
pub struct GpuMarkers {
    id: u64,
    labels: Vec<Option<&'static str>>,
}

impl GpuMarkers {
    pub fn begin(&mut self, id: u64) {
        self.id = id;
        self.labels.clear();
    }

    pub fn record(&mut self, cmd: &Cmd) {
        self.labels.push(match cmd {
            Cmd::Probe(name) => Some(*name),
            Cmd::Mark => None,
            _ => unreachable!(),
        });
    }
}

/// Host elapsed times for reclaiming a submission slot. These intervals can
/// overlap GPU work. A zero previous_id means the prior query was unavailable.
pub struct SlotTiming {
    pub slot: usize,
    pub previous_id: u64,
    pub fence_us: u128,
    pub stage_us: u128,
    pub reset_us: u128,
    pub retire_us: u128,
    pub early_writes: usize,
}

/// Non-overlapping intervals between marks. Probes subdivide these intervals.
#[derive(Default)]
pub struct GpuProfile {
    pub id: u64,
    pub parts: Vec<f32>,
    pub probes: Vec<(&'static str, f32)>,
}

impl GpuProfile {
    pub fn clear(&mut self) {
        self.id = 0;
        self.parts.clear();
        self.probes.clear();
    }

    pub fn resolve(&mut self, markers: &GpuMarkers, ticks: &[u64], milliseconds: f64) {
        self.clear();
        // Start, uploads, every marker, end. Reject overflow or an incomplete read.
        if ticks.len() != markers.labels.len() + 3 || ticks.windows(2).any(|w| w[1] < w[0]) {
            return;
        }
        self.id = markers.id;
        let delta = |i: usize| ((ticks[i + 1] - ticks[i]) as f64 * milliseconds) as f32;
        self.parts.push(delta(0));
        let mut sum = 0.0;
        for (i, label) in markers.labels.iter().enumerate() {
            let ms = delta(i + 1);
            sum += ms;
            if let Some(name) = label {
                self.probes.push((*name, ms));
            } else {
                self.parts.push(sum);
                sum = 0.0;
            }
        }
        self.parts.push(sum + delta(ticks.len() - 2));
    }
}

#[derive(Default)]
pub struct CommandList {
    pub frame_id: u64,
    pub cmds: Vec<Cmd>,
    pub data: Vec<u8>,
}

impl CommandList {
    pub fn clear(&mut self) {
        self.frame_id = 0;
        self.cmds.clear();
        self.data.clear();
    }

    /// Moves `other`'s commands to the end of this list.
    pub fn append(&mut self, other: &mut CommandList) {
        let base = self.data.len() as u32;
        self.cmds.extend(other.cmds.drain(..).map(|c| match c {
            Cmd::PushConstants { start, len } => Cmd::PushConstants { start: start + base, len },
            c => c,
        }));
        self.data.append(&mut other.data);
    }

    pub fn push(&mut self, cmd: Cmd) {
        self.cmds.push(cmd);
    }

    pub fn push_constants<T: bytemuck::Pod>(&mut self, value: &T) {
        let start = self.data.len() as u32;
        self.data.extend_from_slice(bytemuck::bytes_of(value));
        self.cmds
            .push(Cmd::PushConstants { start, len: size_of::<T>() as u32 });
    }

    pub fn pipeline(&mut self, p: PipelineId) {
        self.cmds.push(Cmd::SetPipeline(p));
    }

    pub fn bind(&mut self, binding: u32, buffer: BufferId) {
        self.cmds
            .push(Cmd::BindBuffer { binding, buffer, offset: 0, size: u64::MAX });
    }

    pub fn bind_range(&mut self, binding: u32, buffer: BufferId, offset: u64, size: u64) {
        self.cmds
            .push(Cmd::BindBuffer { binding, buffer, offset, size });
    }

    pub fn draw(&mut self, vertices: u32, instances: u32) {
        self.cmds
            .push(Cmd::Draw { vertices, instances, first_vertex: 0, first_instance: 0 });
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FrameInfo {
    pub width: u32,
    pub height: u32,
    /// Index of the frame-in-flight slot, for callers that keep per-frame host buffers.
    pub slot: usize,
}

pub struct Capture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// chiacraft: one presented frame of a streamed capture (`Backend::stream_frame`), read straight
/// from the backend's readback buffer. The buffer goes back to the backend's ring when this is
/// dropped, so a writer thread reads it without a copy on the render thread.
pub struct FrameGrab {
    pub width: u32,
    pub height: u32,
    /// Bytes from one row to the next.
    pub stride: u32,
    /// Blue, green, red, alpha (the usual swapchain order) rather than red first.
    pub bgra: bool,
    /// What `stream_frame` was given for it (the capture's frame index).
    pub tag: u64,
    data: GrabData,
    release: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

enum GrabData {
    Mapped(*const u8, usize),
    Owned(Vec<u8>),
}

// The mapped memory stays put and unused by the backend until `release` is set (on drop).
unsafe impl Send for FrameGrab {}

impl FrameGrab {
    /// A frame read from mapped memory the backend keeps for it until `release` is set.
    ///
    /// # Safety
    /// `ptr..ptr+len` stays valid and unwritten until `release` is set to true.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn mapped(
        width: u32,
        height: u32,
        stride: u32,
        bgra: bool,
        tag: u64,
        ptr: *const u8,
        len: usize,
        release: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Self {
        FrameGrab { width, height, stride, bgra, tag, data: GrabData::Mapped(ptr, len), release: Some(release) }
    }

    /// A frame in memory of its own (a backend without mapped readback).
    pub fn owned(width: u32, height: u32, stride: u32, bgra: bool, tag: u64, bytes: Vec<u8>) -> Self {
        FrameGrab { width, height, stride, bgra, tag, data: GrabData::Owned(bytes), release: None }
    }

    pub fn bytes(&self) -> &[u8] {
        match &self.data {
            GrabData::Mapped(p, n) => unsafe { std::slice::from_raw_parts(*p, *n) },
            GrabData::Owned(v) => v,
        }
    }
}

impl Drop for FrameGrab {
    fn drop(&mut self) {
        if let Some(r) = &self.release {
            r.store(true, std::sync::atomic::Ordering::Release);
        }
    }
}

#[derive(Debug)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

pub trait Window: HasWindowHandle + HasDisplayHandle {}
impl<T: HasWindowHandle + HasDisplayHandle> Window for T {}

pub struct BackendDesc<'a> {
    pub window: &'a dyn Window,
    pub width: u32,
    pub height: u32,
    pub vsync: bool,
    pub debug: bool,
    /// Where compiled shaders may be kept between runs: a phone's driver takes most of a minute
    /// over the terrain shader.
    pub cache: Option<&'a std::path::Path>,
    /// A stand-in upscaler that only scales the picture up (`Backend::upscaler`), for checking
    /// everything around one where there is none (`core:upscale_standin`).
    pub upscale_standin: bool,
    /// chiacraft (new-settings, 12-05): the filtered mipped sampler's anisotropy (1 none; 8 before
    /// it was a setting), clamped to what the GPU takes.
    pub anisotropy: f32,
    /// chiacraft (new-settings, 12-05): the most mip levels the filtered mipped sampler (the block
    /// textures') reads below full size; None all of them.
    pub mip_levels: Option<f32>,
    /// chiacraft (a22-fixes, 12-05): every sampler in the form Arm's Mali keeps compact (the same
    /// address mode on U, V and W, no anisotropy, LOD bias and min 0, max LOD unclamped):
    /// `core:compact_samplers`, on on phones.
    pub compact_samplers: bool,
    /// chiacraft (a22-fixes): the block page (block textures in one array, `Paged::blocks`) where
    /// textures are paged: `core:block_page`, off (the Galaxy A22 drew ~276 ms frames with it, 12-04).
    pub block_page: bool,
    /// chiacraft (a22-fixes): surface pre-rotation (`core:pre_rotate`): 0 off, 1 on (a phone held
    /// sideways gets a swapchain the screen's own way round, the game drawing turned into it), 2
    /// on with 90° and 270° swapped, 3 a check on any machine (drawn upside down, captures turned
    /// back). The Vulkan backend only.
    pub pre_rotate: u32,
    /// chiacraft (phone-passes 12-06): the swapchain's images (`core:swapchain_images`): 0 the
    /// surface's least + 1, else that many within what the surface allows. The Vulkan backend only.
    pub swapchain_images: u32,
    /// chiacraft (host-alloc, 12-07): count the Vulkan driver's own CPU memory through allocation
    /// callbacks and log it every 5 s (`core:vk_host_alloc`, a diagnostic). The Vulkan backend only.
    pub host_alloc_report: bool,
}

/// chiacraft (first-compile-4): `Backend::warm_prep`'s handle.
pub trait WarmPrep: Send + Sync {
    /// What warming pipelines of `shader`'s `entries` needs that can be made on any thread (the
    /// Vulkan backend: their SPIR-V and the compile memory guesses), made and kept for the warm.
    /// An entry the shader lacks is passed over.
    fn prep(&self, shader: &Shader, entries: &[&str]);
}

pub trait Backend: Send {
    fn name(&self) -> &str;
    /// The GPU in use, for diagnostics.
    fn device_name(&self) -> &str {
        ""
    }
    /// chiacraft: the driver's version number, 0 where not known (the shader pack's crash marker,
    /// so a driver update tries the pack again).
    fn driver_version(&self) -> u32 {
        0
    }
    /// What kind of GPU it is: 0 not known, 1 integrated, 2 discrete, 3 another (virtual, CPU).
    /// The base game picks its first quality preset by it (Research round 19, 7).
    fn device_class(&self) -> u32 {
        0
    }
    /// Its own memory (the largest device-local heap), MB; 0 not known.
    fn device_memory_mb(&self) -> u64 {
        0
    }
    fn frames_in_flight(&self) -> usize;
    fn surface_size(&self) -> (u32, u32);
    fn resize(&mut self, width: u32, height: u32);
    fn set_vsync(&mut self, vsync: bool);
    /// The window's surface went away (an Android app sent to the background), or came back with
    /// `Some`: no frames begin in between. Only phones do this, and only Vulkan runs there.
    fn set_surface(&mut self, _window: Option<&dyn Window>) {}

    fn create_buffer(&mut self, size: u64, usage: u32, label: &str) -> BufferId;
    /// upstream Weft: a buffer, or none where the device is out of memory (distant terrain's
    /// bounded pools).
    fn try_create_buffer(&mut self, size: u64, usage: u32, label: &str) -> Option<BufferId> {
        Some(self.create_buffer(size, usage, label))
    }
    /// Only valid for `usage::HOST` buffers.
    fn mapped(&mut self, buffer: BufferId) -> &mut [u8];
    /// Copied on the GPU timeline at the start of the next submitted frame, before any pass.
    fn write_buffer(&mut self, buffer: BufferId, offset: u64, data: &[u8]);
    fn destroy_buffer(&mut self, buffer: BufferId);

    /// Returns the texture and its bindless index (into `textures`).
    fn create_texture(&mut self, desc: &TextureDesc, label: &str) -> TextureId;
    /// `data` holds one mip level, tightly packed.
    fn write_texture(&mut self, texture: TextureId, mip: u32, data: &[u8]);
    fn texture_index(&self, texture: TextureId) -> u32;
    fn destroy_texture(&mut self, texture: TextureId);

    fn create_pipeline(&mut self, desc: &PipelineDesc) -> Result<PipelineId, Error>;
    /// A pipeline drawing into `extra` color images as well, at `@location(2)` on (after the
    /// motion image, which it must have: `desc.motion`), in a pass begun after a
    /// [`Cmd::PassExtras`] naming them. Without such targets (the default), `create_pipeline`.
    fn create_pipeline_mrt(&mut self, desc: &PipelineDesc, extra: &[Format]) -> Result<PipelineId, Error> {
        let _ = extra;
        self.create_pipeline(desc)
    }
    fn create_compute(&mut self, desc: &ComputeDesc) -> Result<PipelineId, Error>;
    /// Compiles `descs` into the kept shaders, in parallel where the backend can, and keeps no
    /// pipeline: a `create_pipeline` of one of them later finds the driver's compiled code. A
    /// shader pack's world shader took 40 s and more on Metal (MoltenVK) one pipeline at a time.
    /// Without a cache of its own a backend does nothing.
    fn warm_pipelines(&mut self, _descs: &[PipelineDesc]) {}
    /// chiacraft: the next `warm_pipelines_behind` batches quiet (`Some`): on about a quarter of
    /// the cores (2 at least), each thread starting with the hook (below-normal priority), for
    /// warms while a world is played. `None`: as before. Where the backend can't, nothing.
    fn set_warm_quiet(&mut self, _quiet: Option<fn()>) {}
    /// chiacraft: pipelines made where asked for since the last call: how many, and seconds spent
    /// preparing them (shader modules) and having the driver build them. Zeros where not counted.
    fn take_make_stats(&mut self) -> (u32, f32, f32) {
        (0, 0.0, 0.0)
    }
    /// chiacraft (first-compile-4): a handle that does a warm's preparing ahead on any thread
    /// (`WarmPrep`), so the `warm_pipelines_behind` after it finds that done; None where the
    /// backend has nothing to do ahead.
    fn warm_prep(&self) -> Option<std::sync::Arc<dyn WarmPrep>> {
        None
    }
    /// `warm_pipelines` on other threads: returns at once with a ticket for `warming` (a
    /// `create_pipeline` of one meanwhile compiles it alone, as without warming). Where the
    /// backend can't, the same as `warm_pipelines`.
    fn warm_pipelines_behind(&mut self, descs: &[PipelineDesc]) -> u64 {
        self.warm_pipelines(descs);
        0
    }
    /// `warm_pipelines_behind` (or, not `behind`, `warm_pipelines`) for pipelines of which some draw
    /// into extra color images (`create_pipeline_mrt`): `extras[i]` for `descs[i]`, none where empty
    /// or missing. A backend without extra images warms them as plain ones.
    fn warm_pipelines_with(&mut self, descs: &[PipelineDesc], extras: &[&[Format]], behind: bool) -> u64 {
        let _ = extras;
        if behind {
            self.warm_pipelines_behind(descs)
        } else {
            self.warm_pipelines(descs);
            0
        }
    }
    /// Whether the batch `warm_pipelines_behind` gave `ticket` for is still compiling; call it
    /// now and then (each frame), which also keeps every finished batch.
    fn warming(&mut self, _ticket: u64) -> bool {
        false
    }
    /// The batch `warm_pipelines_behind` gave `ticket` for starts no further pipeline (those it is
    /// at finish, and what they compiled is kept): it was for a shader no longer wanted.
    fn cancel_warm(&mut self, _ticket: u64) {}
    /// chiacraft: how far the batch `warm_pipelines_behind` gave `ticket` for has come: pipelines
    /// compiled, of how many (the corner note's count, `hud::LOOK_PROGRESS`). None when it is not
    /// warming or the backend can't say.
    fn warm_progress(&self, _ticket: u64) -> Option<(usize, usize)> {
        None
    }
    /// chiacraft: forgets every compiled pipeline kept for this GPU (the cache in memory and its
    /// file), so what is made or warmed next compiles from the shader again: the player's
    /// "Recompile shaders" (a wrong look from a bad cache). Pipelines in use stay.
    fn reset_pipeline_cache(&mut self) {}
    /// Compiles `desc` on another thread into the kept shaders (`BackendDesc::cache`), so that
    /// `create_compute` of it later takes no time: a phone's driver needs most of a minute over a
    /// big shader. Without a cache of its own a backend compiles nothing ahead.
    fn precompile(&mut self, _desc: &ComputeDesc) {}
    /// Whether what `precompile` started is still compiling.
    fn compiling(&self) -> bool {
        false
    }
    fn destroy_pipeline(&mut self, pipeline: PipelineId);

    /// Waits for the staging slot before a budgeted batch of uploads.
    fn prepare_uploads(&mut self);

    /// Prefer direct staging when available. Backends that queue early writes
    /// can defer an outstanding slot wait until they actually need the slot.
    fn prepare_stream_uploads(&mut self) {
        self.prepare_uploads();
    }
    /// `None` when the surface cannot be drawn to right now (minimized).
    fn begin_frame(&mut self) -> Option<FrameInfo>;
    /// Submits the frame. Returns whether it was presented.
    fn end_frame(&mut self, cmds: &CommandList) -> bool;
    /// The next `end_frame` copies the surface image back to the CPU.
    fn request_capture(&mut self);
    /// Stalls until the requested capture is ready. Debug and screenshots only.
    fn take_capture(&mut self) -> Option<Capture>;
    /// chiacraft: streamed capture (video). `slots` readback buffers in a ring, 0 frees them.
    /// Returns false if this backend cannot stream.
    fn set_stream(&mut self, _slots: u32) -> bool {
        false
    }
    /// chiacraft: the next `end_frame` copies the presented image into a free buffer of the ring,
    /// without waiting for anything; with none free the frame is skipped (`stream_skipped`). The
    /// grab carries `tag`. Asked again before an `end_frame`, the later tag wins.
    fn stream_frame(&mut self, _tag: u64) {}
    /// chiacraft: whether a buffer of the ring is free for `stream_frame` now.
    fn stream_ready(&mut self) -> bool {
        false
    }
    /// chiacraft: the oldest streamed frame the GPU has finished, never waiting for one.
    fn poll_stream(&mut self) -> Option<FrameGrab> {
        None
    }
    /// chiacraft: frames `stream_frame` asked for that found no free buffer.
    fn stream_skipped(&self) -> u64 {
        0
    }
    /// GPU milliseconds of the last finished frame, split at [`Cmd::Mark`]s: uploads, then one
    /// entry per mark, then the rest of the frame. Empty if the backend cannot measure.
    fn gpu_times(&self) -> &[f32] {
        self.gpu_profile().map_or(&[], |p| p.parts.as_slice())
    }
    fn gpu_profile(&self) -> Option<&GpuProfile> {
        None
    }
    fn take_slot_timing(&mut self) -> Option<SlotTiming> {
        None
    }
    /// The temporal upscaler [`Cmd::Upscale`] runs, if any (none by default: the engine's own
    /// temporal anti-aliasing then).
    fn upscaler(&self) -> UpscalerInfo {
        UpscalerInfo::default()
    }
    /// A latency marker (NVIDIA Reflex); nothing where the backend has no Reflex.
    fn latency_mark(&mut self, mark: LatencyMark) {
        let _ = mark;
    }
    /// Reflex's low-latency mode: 0 off, 1 on, 2 on with boost (the GPU kept clocked up).
    fn set_low_latency(&mut self, mode: u32) {
        let _ = mode;
    }
    /// The PC latency Reflex measured lately, from the frame's start to the GPU done with it (ms).
    fn latency_ms(&self) -> Option<f32> {
        None
    }
    /// The size to draw the world at for `mode` (with Ray Reconstruction: `reconstruct`) with the
    /// screen at `output`.
    fn upscale_render_size(&mut self, mode: UpscaleMode, reconstruct: bool, output: (u32, u32)) -> (u32, u32) {
        let _ = reconstruct;
        let s = mode.scale();
        (((output.0 as f32 * s).round() as u32).max(1), ((output.1 as f32 * s).round() as u32).max(1))
    }
    /// An image [`Cmd::Upscale`] can write its result to (Rgba16Float, read as a texture after).
    fn create_upscale_target(&mut self, width: u32, height: u32, label: &str) -> TextureId {
        self.create_texture(&TextureDesc { width, height, mips: 1, format: Format::Rgba16Float, render_target: true }, label)
    }

    /// Native mesh dispatches with draw indices and GPU-generated counts.
    fn mesh_draw_count(&self) -> bool {
        false
    }

    /// chiacraft: whether a count draw ([`Cmd::DrawIndexedIndirectCount`]) reads its count on the
    /// GPU in one call. False where the backend issues each of its `max` records itself (Vulkan
    /// without `drawIndirectCount` and multi-draw, as on a Mali-G57): every record is a draw, the
    /// empty ones too, so the caller had better pass a `max` near the count.
    fn draw_count(&self) -> bool {
        true
    }
    /// Whether shaders can trace rays (`enable wgpu_ray_query;`) through acceleration structures:
    /// a desktop GPU with Vulkan's ray queries. Without it the calls below must not be made.
    fn ray_query(&self) -> bool {
        false
    }
    /// A bottom-level acceleration structure over `geometries`, built by the next
    /// [`Cmd::BuildBlas`] naming it (its inputs must hold until that frame is done), then compacted
    /// on its own. Built once: to change it, make another.
    fn create_blas(&mut self, _geometries: &[BlasGeometry], _label: &str) -> AccelId {
        panic!("no ray tracing on this backend")
    }
    /// chiacraft (pt-resume): a bottom-level acceleration structure built again each time its
    /// geometry is set (`set_blas_geometries`), for what moves (the posed mobs): made for at most
    /// `max`'s triangles a geometry, built for speed over tracing and never compacted (it would
    /// move). Use one per frame slot: a build must not overwrite one a frame in flight traces.
    fn create_blas_dynamic(&mut self, _max: &[BlasGeometry], _label: &str) -> AccelId {
        panic!("no ray tracing on this backend")
    }
    /// A dynamic BLAS's geometry for its next [`Cmd::BuildBlas`]: as many geometries as it was
    /// made with, each with at most the triangles it was made for.
    fn set_blas_geometries(&mut self, _blas: AccelId, _geometries: &[BlasGeometry]) {}
    /// A top-level acceleration structure for up to `max_instances` (it grows past them).
    fn create_tlas(&mut self, _max_instances: u32, _label: &str) -> AccelId {
        panic!("no ray tracing on this backend")
    }
    /// This frame's instances of `tlas`, built by its [`Cmd::BuildTlas`].
    fn set_tlas_instances(&mut self, _tlas: AccelId, _instances: &[TlasInstance]) {}
    /// Once the GPU is done with it.
    fn destroy_accel(&mut self, _accel: AccelId) {}
    /// Memory held by acceleration structures, bytes (diagnostics).
    fn accel_memory(&self) -> u64 {
        0
    }
    /// Goes up whenever a BLAS moves in memory (compaction): a TLAS built before must be built
    /// again before it is used once more.
    fn accel_generation(&self) -> u64 {
        0
    }
    fn wait_idle(&mut self);
}
