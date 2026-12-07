//! Ray tracing's scene (`core:rt_shadows`, where the GPU has ray queries): a bottom-level
//! acceleration structure per meshed cube (its faces and its free quads apart, so a ray can skip
//! the plants) and per distant terrain tile, built from the records already on the GPU by a small
//! compute pass (`rt_expand.wgsl`) and kept until the mesh changes; and a top-level one over them
//! all, made again each frame about the camera.
//!
//! Each BLAS has up to two geometries: the opaque records, and the see-through ones (cutout, then
//! translucent). All its records are also copied into `records`, so a ray's hit can look up its
//! texel (a leaf's holes, a pane's colour), light and facing (a reflection's hit). A TLAS
//! instance's custom index picks its row of the frame's instance table: x the copy's first word
//! (`u32::MAX`: none), y the record where the translucent ones start, z the kind (0 faces, 1 quads,
//! 2 distant terrain, 3 posed mobs), w the records before the see-through geometry's (its primitive
//! `p` is record `w + p / 2`).
//!
//! chiacraft (pt-resume): under the path tracer the mobs posed the frame before go in too, one
//! BLAS per frame slot built again each frame (`mob_frame`, `models::RtBoxes`).

use super::*;
use rustc_hash::FxHashSet;
use std::collections::VecDeque;

/// Records expanded per frame at most, and BLASes built: a world loading spreads its builds over
/// frames (a frame of a full load at 32 chunks would otherwise build thousands at once).
const FRAME_RECORDS: u32 = 1 << 19;
const FRAME_BUILDS: usize = 384;
/// Bytes for the records' copies (16-byte units): about 32 million faces' worth (spot C at view 32
/// held about 7 million records).
const RECORDS_BYTES: u64 = 512 << 20;
const UNIT: u64 = 16;
const NONE: u32 = u32::MAX;
/// TLAS instance masks: a cube's faces, its free quads (plants, models), distant terrain.
pub const MASK_FACES: u8 = 1;
pub const MASK_QUADS: u8 = 2;
pub const MASK_LOD: u8 = 4;
/// chiacraft (pt-resume): the posed mobs (`RtScene::mobs`), under the path tracer only.
pub const MASK_MOBS: u8 = 8;
/// Blocks from the eye past which no traced ray reaches (packs trace within a few hundred blocks,
/// `rt_sun`'s rays end at 768): distant tiles further off stay out of the TLAS.
const RAY_REACH: f32 = 1100.0;
const KIND_FACES: u32 = 0;
const KIND_QUADS: u32 = 1;
const KIND_LOD: u32 = 2;
const KIND_MOBS: u32 = 3;

/// `rt_expand.wgsl`'s push constants.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Job {
    src: u32,
    count: u32,
    dst: u32,
    kind: u32,
    copy: u32,
    copy_from: u32,
    /// Distant tiles: their horizontal scale's exponent (`lod_draw_data`'s).
    scale: u32,
    pad: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Item {
    Faces(IVec3),
    Quads(IVec3),
    Lod(super::super::lod::TileKey),
}

/// chiacraft (pt-resume): a frame slot's mobs (`RtScene::mobs`): its BLAS (built again each frame,
/// `create_blas_dynamic`), the faces it was made for, the corners' buffer (written by the CPU) and
/// its records' place in `records` (a unit a face).
struct MobSlot {
    accel: AccelId,
    faces: u32,
    corners: BufferId,
    copy: u32,
}

struct Built {
    accel: AccelId,
    /// Its see-through records' copy in `records`: first unit and units.
    copy: Option<(u32, u32)>,
    /// Its row of the instance table.
    info: [u32; 4],
}

pub(super) struct RtScene {
    expand: PipelineId,
    tlas: AccelId,
    /// (0 1 2)(0 2 3) for this many records.
    index: (BufferId, u32),
    /// Per frame slot: the corners the frame's expansions write, bytes.
    scratch: Vec<(BufferId, u64)>,
    pub records: BufferId,
    free: FreeList,
    full_warned: bool,
    built: FxHashMap<Item, Built>,
    /// What to build: changed meshes first (they cast already), then new ones.
    urgent: VecDeque<Item>,
    queue: VecDeque<Item>,
    queued: FxHashSet<Item>,
    /// Copies to free once no frame in flight reads them: (frame they went in, first unit, units).
    later: Vec<(u64, u32, u32)>,
    frame_no: u64,
    /// Per frame slot: the instance table.
    table: Vec<(BufferId, u32)>,
    instances: Vec<TlasInstance>,
    rows: Vec<[u32; 4]>,
    /// Of the last frame: BLASes built, records expanded, TLAS instances.
    pub last: (u32, u32, u32),
    /// The frame slot of the last `rt_frame`, whose instance table the draws bind.
    slot: usize,
    /// Since the last log line (every 5 s while anything was built): BLASes built, records.
    since: (Option<std::time::Instant>, u32, u64),
    /// The TLAS is made again only when what it holds changed (`version`): a BLAS built or
    /// dropped, the camera into another cube (its space is the camera's cube's, the shader adding
    /// the camera's place in it), the distant tiles drawn or the cubes' mask, a BLAS moved by
    /// compaction. Each frame slot's TLAS and table are made again once per version.
    dirty: bool,
    seen: Option<(IVec3, Vec<super::super::lod::TileKey>, u32, u64)>,
    version: u64,
    slot_version: Vec<u64>,
    /// chiacraft (pt-resume): per frame slot, the mobs' BLAS (`mob_frame`), and whether the slot's
    /// last instance table held them.
    mobs: Vec<Option<MobSlot>>,
    mob_shown: Vec<bool>,
    mob_warned: bool,
}

/// `core:rt_shadows`, or off where the engine's configs are not loaded.
pub fn rt_setting() -> bool {
    let on = |name: &str| crate::config::by_name(name).is_some_and(|id| crate::config::get(id) > 0.5);
    on("core:rt_shadows") || on("core:rt_reflections") || on("core:path_traced")
}

/// chiacraft: `core:path_traced` (its own switch, off by default), or off where the engine's configs are
/// not loaded: the path tracer's shader is compiled and its pipelines made only while it is on.
pub fn pt_setting() -> bool {
    crate::config::by_name("core:path_traced").is_some_and(|id| crate::config::get(id) > 0.5)
}

/// The path tracer's shader (`pathtrace.wgsl` in the shader pack, with the world's traced
/// prelude, which must be set), or None without one.
pub(super) fn pt_shader(assets: &crate::assets::Assets) -> Option<Shader> {
    match crate::packs::world_side_shader(assets, "pathtrace.wgsl", crate::gpu_layout::PT_DECLS)? {
        Ok(s) => Some(s),
        Err(e) => {
            log::error!("path tracer: {}", e.0);
            None
        }
    }
}

/// The path tracer's compute entries: the trace, then the radiance cache.
pub(super) const PT_COMPUTES: [(&str, &str); 2] = [("path trace", "cs_trace"), ("radiance cache", "cs_cache")];

/// The path tracer's draws: the composite (the world's image, then the light for the denoisers:
/// diffuse in the motion slot, specular) and the finish. With their extra color images.
pub(super) fn pt_descs(shader: &Shader) -> [(PipelineDesc<'_>, &'static [Format]); 2] {
    let desc = |label, fragment, motion| PipelineDesc {
        label,
        shader,
        vertex: "vs_pt",
        fragment: Some(fragment),
        color: Some(crate::post::world_format()),
        depth: None,
        blend: Blend::None,
        cull_back: false,
        topology: Topology::Triangles,
        motion,
    };
    [(desc("path trace composite", "fs_pt", true), &[Format::Rgba16Float]), (desc("path trace finish", "fs_pt_finish", false), &[])]
}

/// The path tracer's pipelines (`pt_shader`): its compute, and the composite drawing its pixels
/// over the world's image.
pub(super) fn pt_pipelines(gpu: &mut dyn Backend, assets: &crate::assets::Assets) -> Option<[PipelineId; 4]> {
    let shader = pt_shader(assets)?;
    let [(composite, extra), (finish, _)] = pt_descs(&shader);
    let cs = gpu
        .create_compute(&ComputeDesc { label: PT_COMPUTES[0].0, shader: &shader, entry: PT_COMPUTES[0].1 })
        .map_err(|e| log::error!("path tracer: {}", e.0))
        .ok()?;
    let fs = gpu
        .create_pipeline_mrt(&composite, extra)
        .map_err(|e| log::error!("path tracer composite: {}", e.0))
        .ok();
    let resolve = gpu
        .create_compute(&ComputeDesc { label: PT_COMPUTES[1].0, shader: &shader, entry: PT_COMPUTES[1].1 })
        .map_err(|e| log::error!("path tracer cache: {}", e.0))
        .ok();
    let finish = gpu
        .create_pipeline(&finish)
        .map_err(|e| log::error!("path tracer finish: {}", e.0))
        .ok();
    match (fs, resolve, finish) {
        (Some(fs), Some(resolve), Some(finish)) => Some([cs, fs, resolve, finish]),
        (fs, resolve, finish) => {
            for p in [Some(cs), fs, resolve, finish].into_iter().flatten() {
                gpu.destroy_pipeline(p);
            }
            None
        }
    }
}

/// The G-buffer pipelines' descriptions (`gb_pipelines`), with their extra color image; empty
/// without the pack's `fs_gb_opaque`.
pub(super) fn gb_descs(shader: &Shader) -> Vec<(PipelineDesc<'_>, &'static [Format])> {
    if !crate::packs::pack_uses("world.wgsl", "fs_gb_opaque") {
        return Vec::new();
    }
    [
        ("faces G-buffer", "vs_face", "fs_gb_opaque"),
        ("faces cutout G-buffer", "vs_face", "fs_gb_cutout"),
        ("quads G-buffer", "vs_quad", "fs_gb_opaque"),
        ("quads cutout G-buffer", "vs_quad", "fs_gb_cutout"),
    ]
    .into_iter()
    .map(|(label, vs, fs)| {
        let desc = PipelineDesc {
            label,
            shader,
            vertex: vs,
            fragment: Some(fs),
            color: Some(Format::Rgba8Srgb),
            depth: Some(DepthState { write: false, compare: Compare::Equal }),
            blend: Blend::None,
            cull_back: true,
            topology: Topology::Triangles,
            motion: true,
        };
        (desc, &[Format::Rgba8Srgb][..])
    })
    .collect()
}

/// The path tracer's G-buffer pipelines from the world shader (its `fs_gb_opaque`, `fs_gb_cutout`):
/// faces opaque, faces cutout, quads opaque, quads cutout, each drawing where the world's depth is
/// its own (Equal, no write) into the albedo (Rgba8 sRGB), normal (Rgba16F, the motion slot) and
/// spec (Rgba8 sRGB) images. None without those entries.
pub(super) fn gb_pipelines(gpu: &mut dyn Backend, shader: &Shader) -> Option<[PipelineId; 4]> {
    let descs = gb_descs(shader);
    if descs.is_empty() {
        return None;
    }
    let mut made = Vec::with_capacity(4);
    for (desc, extra) in &descs {
        match gpu.create_pipeline_mrt(desc, extra) {
            Ok(p) => made.push(p),
            Err(e) => {
                log::error!("path tracer G-buffer: {}", e.0);
                for p in made {
                    gpu.destroy_pipeline(p);
                }
                return None;
            }
        }
    }
    made.try_into().ok()
}

/// The depth prepass pipelines' descriptions (`pre_pipelines`); empty without the pack's
/// `fs_cutout_depth`.
pub(super) fn pre_descs(shader: &Shader) -> Vec<PipelineDesc<'_>> {
    if !crate::packs::pack_uses("world.wgsl", "fs_cutout_depth") {
        return Vec::new();
    }
    let lay = Some(DepthState { write: true, compare: Compare::GreaterEqual });
    let equal = Some(DepthState { write: false, compare: Compare::Equal });
    [
        ("faces depth", "vs_face", None, lay, false),
        ("faces cutout depth", "vs_face", Some("fs_cutout_depth"), lay, false),
        ("quads depth", "vs_quad", None, lay, false),
        ("quads cutout depth", "vs_quad", Some("fs_cutout_depth"), lay, false),
        ("faces opaque on depth", "vs_face", Some("fs_opaque"), equal, true),
        ("faces cutout on depth", "vs_face", Some("fs_cutout"), equal, true),
        ("quads opaque on depth", "vs_quad", Some("fs_opaque"), equal, true),
        ("quads cutout on depth", "vs_quad", Some("fs_cutout"), equal, true),
    ]
    .into_iter()
    .map(|(label, vs, fs, depth, color)| PipelineDesc {
        label,
        shader,
        vertex: vs,
        fragment: fs,
        color: color.then(crate::post::world_format),
        depth,
        blend: Blend::None,
        cull_back: true,
        topology: Topology::Triangles,
        motion: color && crate::post::motion(),
    })
    .collect()
}

/// The opaque depth prepass's pipelines (`WorldRenderer::pre_pipes`): depth alone for faces opaque,
/// faces cutout (`fs_cutout_depth`, cut as `fs_cutout` cuts), quads opaque, quads cutout; then
/// `fs_opaque` and `fs_cutout` for the same, tested Equal and writing no depth. The same vertex
/// entries as the world's pass, so the depths match exactly (as the G-buffer's Equal already
/// relies on). None without the pack's `fs_cutout_depth`.
pub(super) fn pre_pipelines(gpu: &mut dyn Backend, shader: &Shader) -> Option<[PipelineId; 8]> {
    let descs = pre_descs(shader);
    if descs.is_empty() {
        return None;
    }
    let mut made = Vec::with_capacity(8);
    for desc in &descs {
        match gpu.create_pipeline(desc) {
            Ok(p) => made.push(p),
            Err(e) => {
                log::error!("depth prepass: {}", e.0);
                for p in made {
                    gpu.destroy_pipeline(p);
                }
                return None;
            }
        }
    }
    made.try_into().ok()
}

/// chiacraft (turn-stutter, 12-06): `pre_pipelines`' first four (depth alone for faces, faces cutout,
/// quads, quads cutout), made with or without tracing: a split cull's near cubes (`second_phase`).
/// None without the pack's `fs_cutout_depth`.
pub(super) fn near_pipelines(gpu: &mut dyn Backend, shader: &Shader) -> Option<[PipelineId; 4]> {
    let mut made = Vec::with_capacity(4);
    for desc in pre_descs(shader).iter().take(4) {
        match gpu.create_pipeline(desc) {
            Ok(p) => made.push(p),
            Err(e) => {
                log::error!("split cull's near depth: {}", e.0);
                for p in made {
                    gpu.destroy_pipeline(p);
                }
                return None;
            }
        }
    }
    made.try_into().ok()
}

/// The light-giving blocks for the path tracer (`pathtrace.wgsl`'s `pt_lights`, binding 37): a hash
/// table from a cube's coordinate to the lights that reach into it, then the lists. Words: [0] the
/// table's slots (a power of two), [1] the lights listed; then 4 a slot (x, y, z, start | count <<
/// 20; x `i32::MIN` empty); then the lights, each its place from the cube's corner plus 16 (6 bits
/// an axis, the light may be in a cube next to it), its light per channel (4 bits each) and bit 30
/// when it is a small light (an entity's: a torch's flame), not a whole glowing block; then
/// (chiacraft) each listed light's strength in quarters (`Mesh::lights`, bits 0-3), bit 4 when it is
/// a flame's (living fire: it flickers), and its texture
/// plus 1 (bits 8-31, 0 none: the pack tints the traced light by it), a word each in the same
/// order, at [1] words past the lights' start.
///
/// A cube's list holds only lights whose level is left above 0 somewhere in it (the lightmap's
/// falloff, a level a block), strongest there first, at most `LIGHTS_PER_CUBE`: drawing among all
/// the lights of the 27 cubes round found none in reach. Dim glowing plants and lava made some 60
/// a cube, 1600 round each pixel, and a torch was all but never drawn (w50, w52).
pub struct RtLights {
    buffer: BufferId,
    words: u64,
    /// The frame it was last made (made again at most every `LIGHTS_EVERY` frames).
    made: u64,
    /// (chiacraft) The `core:pt_lamp_reach` it was made with (made again when that changes).
    reach: f32,
}

const LIGHTS_EVERY: u64 = 15;

/// chiacraft: `core:pt_plain`, the path tracer lighting with vanilla's math (the pack's
/// `pathtrace.wgsl`): 1 on.
fn pt_plain() -> u32 {
    u32::from(crate::config::by_name("core:pt_plain").map_or(0.0, crate::config::get) > 0.5)
}
/// chiacraft: `core:pt_emissive`, the traced block lights' strength (stage 2 of the Remix match):
/// 0 the lightmap's block light, shadowed.
fn pt_emissive() -> f32 {
    crate::config::by_name("core:pt_emissive").map_or(1.0, crate::config::get) as f32
}
/// chiacraft: stage 2's parts for `PtArgs::flags`: bit 0 the lamps light the bounce's surface too
/// (`core:pt_bounce_lights`), bit 1 the lamps' draws reused over frames and neighbours
/// (`core:pt_restir`), bit 2 the bounce's surface fills its own cell of the radiance cache from a
/// ray of its own (`core:pt_cache_fill` 1, one pixel in 16), bit 3 from one pixel in 4 (2), bit 4
/// a reused lamp the surface can't see kept at weight 0 (`core:pt_restir_vis`), bit 5 last frame's
/// reservoirs read where the surface was then (`core:pt_restir_motion`), bit 6 a near reservoir's
/// draws counted only where the chosen lamp is seen from it (`core:pt_restir_bias`), 7 each draw
/// of the lamps' light capped at its most (`core:pt_nee_sample_cap`; else fireflies only), 8 and 9
/// the reuse from near pixels and from last frame's own (`core:pt_restir_spatial`, `_temporal`), 10
/// reservoirs zeroed and counted by one test, the ray to the lamp's middle (`core:pt_restir_vis_det`), 11
/// a reservoir's draws counted only where the chosen lamp is in its cube's list (`core:pt_restir_lists`),
/// 12 each draw capped near the lightmap's block light (`core:pt_nee_near_cap`), 13 the lamps'
/// levels raised (`core:pt_lamp_reach` above 1: lit past the lightmap's reach, no caps near it).
fn pt_flags() -> u32 {
    let level = |k: &str| crate::config::by_name(k).map_or(1.0, crate::config::get);
    let on = |k: &str| u32::from(level(k) > 0.5);
    on("core:pt_bounce_lights")
        | on("core:pt_restir") << 1
        | on("core:pt_cache_fill") << 2
        | u32::from(level("core:pt_cache_fill") > 1.5) << 3
        | on("core:pt_restir_vis") << 4
        | on("core:pt_restir_motion") << 5
        | on("core:pt_restir_bias") << 6
        | on("core:pt_nee_sample_cap") << 7
        | on("core:pt_restir_spatial") << 8
        | on("core:pt_restir_temporal") << 9
        | on("core:pt_restir_vis_det") << 10
        | on("core:pt_restir_lists") << 11
        | on("core:pt_nee_near_cap") << 12
        | u32::from(pt_lamp_reach() > 1.0) << 13
}
/// chiacraft (rt-accuracy): `core:pt_probe`, frames to average the path tracer's own output over
/// (`pt_out`: per pixel the diffuse light, the specular light and the air's light, linear, before
/// the denoiser, the air's transmittance and the tone curve) into a file beside the shots,
/// `pt_probe_<n>.bin`; 0 off. The setting goes back to 0 when the file is written. For the
/// physical-correctness scenes (`notes/RT_ACCURACY.md`): a scene's numbers, not a picture's.
fn pt_probe_frames() -> u32 {
    crate::config::by_name("core:pt_probe")
        .map_or(0.0, crate::config::get)
        .max(0.0) as u32
}
/// Whether `pt_out` is made readable by the CPU (once a probe asked, for the rest of the run).
static PT_OUT_READBACK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// A probe's sums: the size, the frames to skip (buffers made or resized since: not yet written),
/// the frames summed, the sums (12 a pixel), and how many files were written this run.
struct PtProbe {
    size: (u32, u32),
    skip: u32,
    frames: u32,
    sum: Vec<f64>,
    files: u32,
}
static PT_PROBE: std::sync::Mutex<PtProbe> = std::sync::Mutex::new(PtProbe { size: (0, 0), skip: 0, frames: 0, sum: Vec::new(), files: 0 });
fn pt_probe_restart() {
    let mut p = PT_PROBE.lock().unwrap_or_else(|e| e.into_inner());
    p.frames = 0;
    p.sum.clear();
    p.skip = 4;
}
/// One frame's `pt_out` (`bytes`, 48 a pixel) into the probe; the file once `core:pt_probe` frames
/// are in. `in_flight`: frames before a new buffer holds a finished trace.
fn pt_probe_take(bytes: &[u8], size: (u32, u32), in_flight: u32, debug: u32) {
    let want = pt_probe_frames();
    let mut p = PT_PROBE.lock().unwrap_or_else(|e| e.into_inner());
    let floats = size.0 as usize * size.1 as usize * 12;
    if p.size != size || p.sum.len() != floats {
        p.size = size;
        p.sum = vec![0.0; floats];
        p.frames = 0;
        p.skip = p.skip.max(in_flight + 1);
    }
    if p.skip > 0 {
        p.skip -= 1;
        return;
    }
    if bytes.len() < floats * 4 {
        return;
    }
    for (s, c) in p.sum.iter_mut().zip(bytes.chunks_exact(4)) {
        let v = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        if v.is_finite() {
            *s += v as f64;
        }
    }
    p.frames += 1;
    if p.frames < want {
        return;
    }
    let dir = crate::app::api::launch_options()
        .get("shot-dir")
        .map_or_else(|| std::path::PathBuf::from("."), std::path::PathBuf::from);
    let path = dir.join(format!("pt_probe_{}.bin", p.files));
    let k = 1.0 / p.frames as f64;
    let mut out = Vec::with_capacity(24 + floats * 4);
    out.extend_from_slice(b"PTPROBE1");
    for w in [size.0, size.1, p.frames, debug] {
        out.extend_from_slice(&w.to_le_bytes());
    }
    for s in &p.sum {
        out.extend_from_slice(&((s * k) as f32).to_le_bytes());
    }
    match std::fs::write(&path, &out) {
        Ok(()) => log::info!("pt probe written: {} ({}x{}, {} frames, debug {debug})", path.display(), size.0, size.1, p.frames),
        Err(e) => log::error!("pt probe {}: {e}", path.display()),
    }
    p.files += 1;
    p.frames = 0;
    p.sum.iter_mut().for_each(|s| *s = 0.0);
    if let Some(id) = crate::config::by_name("core:pt_probe") {
        crate::config::set(id, 0.0);
    }
}

/// chiacraft: what the radiance cache's light depends on among the settings: the tracer's flags,
/// the lamps' reach and emission, and the pack's options (its look), hashed.
fn pt_cache_key() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = rustc_hash::FxHasher::default();
    pt_flags().hash(&mut h);
    pt_lamp_reach().to_bits().hash(&mut h);
    pt_emissive().to_bits().hash(&mut h);
    for name in crate::packs::pack_options() {
        crate::config::by_name(&name)
            .map_or(0.0, crate::config::get)
            .to_bits()
            .hash(&mut h);
    }
    h.finish()
}
/// chiacraft: `core:pt_lamp_reach`, the traced lamps' levels times this (1 as made).
fn pt_lamp_reach() -> f32 {
    (crate::config::by_name("core:pt_lamp_reach").map_or(1.0, crate::config::get) as f32).clamp(1.0, 3.0)
}
const LIGHTS_PER_CUBE: usize = 48;
const LIGHTS_MAX: usize = 1 << 20;

/// The table's hash of a cube coordinate (`pt_light_find` in `pathtrace.wgsl`: the same).
fn light_hash(c: IVec3) -> u32 {
    (c.x as u32).wrapping_mul(73856093) ^ (c.y as u32).wrapping_mul(19349663) ^ (c.z as u32).wrapping_mul(83492791)
}

/// A light word's levels (bits 12-23) times `k`, the brightest at most 15, the others scaled alike.
fn raise_levels(w: u32, k: f32) -> u32 {
    if k <= 1.0 {
        return w;
    }
    let lv = [(w >> 12) & 15, (w >> 16) & 15, (w >> 20) & 15];
    let top = lv.iter().copied().max().unwrap_or(0);
    if top == 0 {
        return w;
    }
    let f = (top as f32 * k).min(15.0) / top as f32;
    let up = lv.map(|v| ((v as f32 * f).round() as u32).min(15));
    (w & !0xFFF000) | up[0] << 12 | up[1] << 16 | up[2] << 20
}

/// The table's words for `lights` (see `RtLights`): each cube's own lights and its neighbours'
/// that reach into it.
fn light_words(lights: &FxHashMap<IVec3, Vec<u64>>, reach: f32) -> Vec<u32> {
    // Every cube a light may reach: those with lights and the 26 round each.
    let mut targets: rustc_hash::FxHashSet<IVec3> = rustc_hash::FxHashSet::default();
    for &c in lights.keys() {
        for d in 0..27 {
            targets.insert(c + IVec3::new(d % 3 - 1, d / 3 % 3 - 1, d / 9 - 1));
        }
    }
    // Every light's block, to tell a light in a field (a lava pit, a glowstone wall: two or more
    // of its six neighbours glowing too, bit 31 of its listed word) from one alone. The tracer
    // caps a field's summed light near the lightmap's, as each light is matched to it as if alone.
    let at = |c: IVec3, w: u32| c * 16 + IVec3::new((w & 15) as i32, (w >> 4 & 15) as i32, (w >> 8 & 15) as i32);
    let mut blocks: rustc_hash::FxHashSet<IVec3> = rustc_hash::FxHashSet::default();
    for (&c, l) in lights {
        for &w in l {
            blocks.insert(at(c, w as u32));
        }
    }
    let field = |p: IVec3| {
        [IVec3::X, IVec3::NEG_X, IVec3::Y, IVec3::NEG_Y, IVec3::Z, IVec3::NEG_Z]
            .iter()
            .filter(|&&d| blocks.contains(&(p + d)))
            .count()
            >= 2
    };
    let mut lists: Vec<(IVec3, Vec<(u32, u32)>)> = Vec::new();
    let mut near: Vec<(i32, u32, u32)> = Vec::new();
    for &t in &targets {
        near.clear();
        let lo = t * 16;
        let hi = lo + IVec3::splat(15);
        for d in 0..27 {
            let n = t + IVec3::new(d % 3 - 1, d / 3 % 3 - 1, d / 9 - 1);
            let Some(l) = lights.get(&n) else { continue };
            for &w64 in l {
                // (chiacraft) The light's texture plus 1 (`Mesh::lights`' high word), 0 none.
                let (w, tex) = (w64 as u32, (w64 >> 32) as u32);
                // (chiacraft) `core:pt_lamp_reach`: the levels raised, the brightest to 15 at most,
                // the others in proportion (the hue kept).
                let w = raise_levels(w, reach);
                let p = at(n, w);
                let e = ((w >> 12) & 15).max((w >> 16) & 15).max((w >> 20) & 15) as i32;
                // Its level left at the cube's nearest block, by straight distance: the tracer's
                // lamps reach round (`pt_nee_fade`), so one listed by the lightmap's axis-wise
                // reach went missing from cubes its light still reached diagonally.
                let gap = ((lo - p).max(IVec3::ZERO) + (p - hi).max(IVec3::ZERO)).as_vec3();
                let level = e - gap.length().ceil() as i32;
                if level > 0 {
                    let o = (p - lo + IVec3::splat(16)).as_uvec3();
                    let word = o.x | o.y << 6 | o.z << 12 | (w >> 12 & 0xFFF) << 18 | (w >> 24 & 1) << 30 | u32::from(field(p)) << 31;
                    // (chiacraft, living fire) Bit 4 of the second word: a flame's light, which
                    // flickers (`Mesh::lights` bit 29).
                    near.push((level, word, (w >> 25 & 15) | (w >> 29 & 1) << 4 | tex.min(0xFF_FFFF) << 8));
                }
            }
        }
        if near.is_empty() {
            continue;
        }
        // Lights alone first, then a field's (bit 31), each by its level: a field's lights are
        // capped near the lightmap as a whole, so a few of them stand for it, but a lamp left
        // out goes dark in the whole cube. A 10 x 7 lava pit's 70 level-15 lights crowded the
        // ceiling glowstone out of some cubes' 48 and not others, its light ending in a hard
        // line on the floor at a cube's edge (s2s lava_glow).
        // (chiacraft) Ties by the word (the light's place), so the same lights make the 48 in every
        // run: by the meshes' order, which follows the chunks' loading, a run kept other ones
        // (d30: the storeroom at reach 3, the same settings and build, luma 33.6 to 62.6 by run).
        near.sort_unstable_by_key(|n| (n.1 >> 31, std::cmp::Reverse(n.0), n.1, n.2));
        near.truncate(LIGHTS_PER_CUBE);
        lists.push((t, near.iter().map(|n| (n.1, n.2)).collect()));
    }
    let slots = (lists.len() * 2).next_power_of_two().max(1024);
    let mut table = vec![0u32; slots * 4];
    for i in 0..slots {
        table[i * 4] = i32::MIN as u32;
    }
    let mut out: Vec<u32> = Vec::new();
    let mut strengths: Vec<u32> = Vec::new();
    for (c, l) in &lists {
        if out.len() + l.len() > LIGHTS_MAX {
            break;
        }
        let start = out.len() as u32;
        out.extend(l.iter().map(|w| w.0));
        strengths.extend(l.iter().map(|w| w.1));
        let mut i = light_hash(*c) as usize & (slots - 1);
        while table[i * 4] != i32::MIN as u32 {
            i = (i + 1) & (slots - 1);
        }
        table[i * 4..i * 4 + 4].copy_from_slice(&[c.x as u32, c.y as u32, c.z as u32, start | (l.len() as u32) << 20]);
    }
    let mut words = Vec::with_capacity(2 + table.len() + out.len() * 2);
    words.push(slots as u32);
    words.push(out.len() as u32);
    words.extend_from_slice(&table);
    words.extend_from_slice(&out);
    words.extend_from_slice(&strengths);
    words
}

impl RtLights {
    pub(super) fn destroy(self, gpu: &mut dyn Backend) {
        gpu.destroy_buffer(self.buffer);
    }
}

impl RtScene {
    /// The expansion's pipeline (`expand_pipeline`), made with the world's other pipelines.
    pub(super) fn expand_pipeline(gpu: &mut dyn Backend, assets: &crate::assets::Assets) -> Option<PipelineId> {
        if !gpu.ray_query() {
            return None;
        }
        let shader = crate::packs::engine_shader(assets, "rt_expand.wgsl", &crate::gpu_layout::rt_expand_prelude())
            .map_err(|e| log::error!("rt_expand.wgsl: {}", e.0))
            .ok()?;
        gpu.create_compute(&ComputeDesc { label: "rt expand", shader: &shader, entry: "cs_expand" })
            .map_err(|e| log::error!("rt expand: {}", e.0))
            .ok()
    }

    pub(super) fn new(gpu: &mut dyn Backend, expand: PipelineId) -> RtScene {
        let records = gpu.create_buffer(RECORDS_BYTES, usage::STORAGE, "rt records");
        let mut free = FreeList::default();
        free.add(0, (RECORDS_BYTES / UNIT) as u32);
        RtScene {
            expand,
            tlas: gpu.create_tlas(4096, "scene TLAS"),
            index: (gpu.create_buffer(16, usage::STORAGE, "rt index"), 0),
            scratch: Vec::new(),
            records,
            free,
            full_warned: false,
            built: FxHashMap::default(),
            urgent: VecDeque::new(),
            queue: VecDeque::new(),
            queued: FxHashSet::default(),
            later: Vec::new(),
            frame_no: 0,
            table: Vec::new(),
            instances: Vec::new(),
            rows: Vec::new(),
            last: (0, 0, 0),
            slot: 0,
            since: (None, 0, 0),
            dirty: true,
            seen: None,
            version: 0,
            mobs: Vec::new(),
            mob_shown: Vec::new(),
            mob_warned: false,
            slot_version: Vec::new(),
        }
    }

    /// The see-through records' copies and the last frame's instance table.
    pub(super) fn tables(&self) -> Option<(BufferId, BufferId)> {
        Some((self.records, self.table.get(self.slot)?.0))
    }

    pub(super) fn tlas(&self) -> AccelId {
        self.tlas
    }

    pub(super) fn destroy(mut self, gpu: &mut dyn Backend) {
        for (_, b) in self.built.drain() {
            gpu.destroy_accel(b.accel);
        }
        gpu.destroy_accel(self.tlas);
        for m in self.mobs.drain(..).flatten() {
            gpu.destroy_accel(m.accel);
            gpu.destroy_buffer(m.corners);
        }
        for b in [self.index.0, self.records]
            .into_iter()
            .chain(self.scratch.drain(..).map(|s| s.0))
            .chain(self.table.drain(..).map(|t| t.0))
        {
            gpu.destroy_buffer(b);
        }
    }

    fn want(&mut self, item: Item) {
        if self.queued.insert(item) {
            if self.built.contains_key(&item) {
                self.urgent.push_back(item);
            } else {
                self.queue.push_back(item);
            }
        }
    }

    /// A cube's mesh changed or went: built again, or dropped, at the next frame (until then the
    /// old one still casts, so an edit never leaves a frame without its shadow).
    pub(super) fn mesh_changed(&mut self, key: MeshKey) {
        if key.0 != 0 {
            return;
        }
        self.want(Item::Faces(key.1));
        self.want(Item::Quads(key.1));
    }

    pub(super) fn lod_changed(&mut self, key: super::super::lod::TileKey) {
        self.want(Item::Lod(key));
    }

    fn drop_item(&mut self, gpu: &mut dyn Backend, item: Item) {
        if let Some(b) = self.built.remove(&item) {
            self.dirty = true;
            gpu.destroy_accel(b.accel);
            if let Some((start, len)) = b.copy {
                self.later.push((self.frame_no, start, len));
            }
        }
    }

    /// chiacraft (pt-resume): the posed mobs of the last frame (`EntityRenderer::rt_mobs`) into this
    /// slot's BLAS, built this frame: their instance and its row of the table, or None. Posed a
    /// frame before, about the camera then (`RtBoxes::from`): the instance moves them to this
    /// frame's TLAS space (the camera's cube), so only their own motion lags a frame.
    fn mob_frame(
        &mut self,
        gpu: &mut dyn Backend,
        list: &mut CommandList,
        slot: usize,
        mobs: &crate::client::models::RtBoxes,
        cam_cube: IVec3,
    ) -> Option<(TlasInstance, [u32; 4])> {
        let n = mobs.records.len() as u32;
        if n == 0 || mobs.corners.len() != mobs.records.len() * 4 {
            return None;
        }
        self.mobs.resize_with(gpu.frames_in_flight(), || None);
        if self.mobs[slot].as_ref().is_none_or(|m| m.faces < n) {
            let faces = n.next_power_of_two().max(1024);
            let Some(copy) = self.alloc_copy(faces) else {
                if !self.mob_warned {
                    self.mob_warned = true;
                    log::warn!("ray-traced records full: no room for the mobs");
                }
                return None;
            };
            if let Some(old) = self.mobs[slot].take() {
                gpu.destroy_accel(old.accel);
                gpu.destroy_buffer(old.corners);
                self.later.push((self.frame_no, old.copy, old.faces));
            }
            self.ensure_index(gpu, faces);
            let corners = gpu.create_buffer(faces as u64 * 48, usage::STORAGE | usage::ACCEL_INPUT | usage::HOST, "rt mob corners");
            let accel = gpu.create_blas_dynamic(&[self.mob_geometry(corners, faces)], "mob BLAS");
            self.mobs[slot] = Some(MobSlot { accel, faces, corners, copy });
        }
        let m = self.mobs[slot].as_ref()?;
        gpu.mapped(m.corners)[..n as usize * 48].copy_from_slice(bytemuck::cast_slice(&mobs.corners));
        gpu.write_buffer(self.records, m.copy as u64 * UNIT, bytemuck::cast_slice(&mobs.records));
        gpu.set_blas_geometries(m.accel, &[self.mob_geometry(m.corners, n)]);
        list.push(Cmd::BuildBlas(m.accel));
        let at = (mobs.from - (cam_cube * 16).as_dvec3()).as_vec3();
        let instance = TlasInstance {
            transform: [[1.0, 0.0, 0.0, at.x], [0.0, 1.0, 0.0, at.y], [0.0, 0.0, 1.0, at.z]],
            custom: 0,
            mask: MASK_MOBS,
            opaque: true,
            blas: m.accel,
        };
        Some((instance, [m.copy * 4, n, KIND_MOBS, n]))
    }

    fn mob_geometry(&self, corners: BufferId, faces: u32) -> BlasGeometry {
        BlasGeometry {
            vertices: corners,
            vertex_offset: 0,
            vertex_stride: 12,
            vertex_count: faces * 4,
            indices: self.index.0,
            index_offset: 0,
            triangles: faces * 2,
            opaque: true,
        }
    }

    fn ensure_index(&mut self, gpu: &mut dyn Backend, records: u32) {
        if self.index.1 >= records {
            return;
        }
        let n = records.next_power_of_two().max(4096);
        gpu.destroy_buffer(self.index.0);
        let b = gpu.create_buffer(n as u64 * 24, usage::STORAGE | usage::ACCEL_INPUT, "rt index");
        let idx: Vec<u32> = (0..n)
            .flat_map(|q| {
                let v = q * 4;
                [v, v + 1, v + 2, v, v + 2, v + 3]
            })
            .collect();
        gpu.write_buffer(b, 0, bytemuck::cast_slice(&idx));
        self.index = (b, n);
    }

    fn ensure_scratch(&mut self, gpu: &mut dyn Backend, slot: usize, bytes: u64) -> BufferId {
        while self.scratch.len() < gpu.frames_in_flight() {
            let size = FRAME_RECORDS as u64 * 48;
            self.scratch
                .push((gpu.create_buffer(size, usage::STORAGE | usage::ACCEL_INPUT, "rt corners"), size));
        }
        if self.scratch[slot].1 < bytes {
            gpu.destroy_buffer(self.scratch[slot].0);
            let size = bytes.next_power_of_two();
            self.scratch[slot] = (gpu.create_buffer(size, usage::STORAGE | usage::ACCEL_INPUT, "rt corners"), size);
        }
        self.scratch[slot].0
    }

    fn alloc_copy(&mut self, units: u32) -> Option<u32> {
        let &(len, start) = self.free.by_len.range((units, 0)..).next()?;
        self.free.take(start, len);
        if len > units {
            self.free.add(start + units, len - units);
        }
        Some(start)
    }

    fn free_copy(&mut self, start: u32, len: u32) {
        let free = &mut self.free;
        let (mut start, mut len) = (start, len);
        if let Some((&s, &l)) = free
            .by_start
            .range(..start)
            .next_back()
            .filter(|(s, l)| **s + **l == start)
        {
            free.take(s, l);
            (start, len) = (s, l + len);
        }
        if let Some(&l) = free.by_start.get(&(start + len)) {
            free.take(start + len, l);
            len += l;
        }
        free.add(start, len);
    }
}

/// One BLAS to build this frame: what to expand and its geometries' record counts.
struct Plan {
    item: Item,
    page: BufferId,
    src: u32,
    kind: u32,
    /// Opaque records, then see-through ones (cutout, then translucent from `translucent`).
    opaque: u32,
    clear: u32,
    translucent: u32,
    /// Distant tiles: `Job::scale`.
    scale: u32,
}

impl WorldRenderer {
    /// Ray tracing's scene on or off (`core:rt_shadows` where the GPU has ray queries). Turned
    /// on, every mesh and distant tile held is queued for its BLAS, and the world shader is
    /// composed again to trace (`rt_reload`); turned off, the scene stays until the shader that
    /// binds it is gone.
    pub fn set_rt(&mut self, gpu: &mut dyn Backend, on: bool) {
        let on = on && self.rt_expand.is_some();
        if on && !self.rt_wanted {
            self.pt_wait = Some(std::time::Instant::now());
        }
        self.rt_wanted = on;
        // chiacraft: or path tracing switched with the traced shader in use (its pipelines are
        // made only while `core:path_traced` is on: `pt_compiled`).
        if (on && self.rt_pack) != self.rt_compiled || (on && self.rt_compiled && pt_setting() != self.pt_compiled) {
            self.rt_reload = true;
        }
        if !on {
            if !self.rt_compiled
                && let Some(rt) = self.rt.take()
            {
                rt.destroy(gpu);
                log::info!("ray-traced scene off");
            }
            return;
        }
        let (None, Some(expand)) = (&self.rt, self.rt_expand) else { return };
        let mut rt = RtScene::new(gpu, expand);
        let keys: Vec<MeshKey> = self
            .table_only
            .keys()
            .copied()
            .chain(self.meshes.keys().copied())
            .collect();
        for k in keys {
            rt.mesh_changed(k);
        }
        for &k in self.lod.keys() {
            rt.lod_changed(k);
        }
        log::info!("ray-traced scene on");
        self.rt = Some(rt);
    }

    /// Path traced lighting (`core:path_traced`): after the world's pass and its G-buffer
    /// (`gbuffer_pass`), before the effects, the path tracer lights each terrain pixel again
    /// (`pathtrace.wgsl`) into a buffer, and its composite draws them over the world's image `target`
    /// (the world's size `size`, its depth `depth`) and writes their light into `pt_images` for the
    /// denoisers. With `denoised` the composite leaves the light out of `target` (what lies under it,
    /// the air's share, is written): a denoiser adds it. Nothing without the traced scene, the pack's
    /// path tracer and the G-buffer. `debug`: 0 the picture, 1 albedo, 2 normals, 3 direct light,
    /// 4 the bounce, 5 the specular light, 6 the radiance cache, 7 the picture with a line where
    /// tracing ends. Whether it traced.
    #[allow(clippy::too_many_arguments)]
    pub fn path_trace(
        &mut self,
        gpu: &mut dyn Backend,
        list: &mut CommandList,
        slot: usize,
        depth: TextureId,
        target: Target,
        size: (u32, u32),
        debug: u32,
        denoised: bool,
    ) -> bool {
        let (Some([cs, fs, resolve, _]), true, Some(page), Some((albedo, normal, spec, gb_size))) =
            (self.pt_pipes, self.rt_traced() || self.rt_reflects() || self.rt.is_some(), self.faces.any_buffer(), self.gb_images)
        else {
            return false;
        };
        if !self.rt_compiled || self.buffers.is_none() || gb_size != size {
            return false;
        }
        if let Some(t) = self.pt_wait.take() {
            log::info!("path tracer drawing, {:.1} s after the traced scene was switched on", t.elapsed().as_secs_f32());
        }
        let n = size.0 * size.1;
        // On the GPU only, one a frame slot, grown to the world's size: three texels a pixel.
        // (chiacraft, rt-accuracy: read back by the CPU too once `core:pt_probe` asks, `pt_probe`.)
        const STRIDE: u64 = 48;
        let probing = pt_probe_frames() > 0;
        if probing && !PT_OUT_READBACK.swap(true, std::sync::atomic::Ordering::Relaxed) {
            // Made again readable: the old ones are dropped below as too small.
            self.pt_out.iter_mut().for_each(|o| o.1 = 0);
        }
        let out_usage =
            if PT_OUT_READBACK.load(std::sync::atomic::Ordering::Relaxed) { usage::STORAGE | usage::READBACK } else { usage::STORAGE };
        while self.pt_out.len() < gpu.frames_in_flight() {
            self.pt_out
                .push((gpu.create_buffer(STRIDE, out_usage, "path traced"), 1));
        }
        if self.pt_out[slot].1 < n {
            gpu.destroy_buffer(self.pt_out[slot].0);
            self.pt_out[slot] = (gpu.create_buffer(n as u64 * STRIDE, out_usage, "path traced"), n);
            pt_probe_restart();
        }
        if probing {
            // This slot's buffer holds the trace of its last frame, finished now that the slot is
            // round again, and is written anew only by the dispatch recorded below.
            let in_flight = gpu.frames_in_flight() as u32;
            let words = gpu.mapped(self.pt_out[slot].0);
            pt_probe_take(&words[..(n as usize * STRIDE as usize).min(words.len())], size, in_flight, debug);
        }
        if self.pt_images.is_none_or(|p| p.2 != size) {
            if let Some((a, b, _)) = self.pt_images.take() {
                gpu.destroy_texture(a);
                gpu.destroy_texture(b);
            }
            let make = |gpu: &mut dyn Backend, label| {
                gpu.create_texture(
                    &TextureDesc { width: size.0, height: size.1, mips: 1, format: Format::Rgba16Float, render_target: true },
                    label,
                )
            };
            self.pt_images = Some((make(gpu, "path traced diffuse"), make(gpu, "path traced specular"), size));
        }
        let (diffuse, specular, _) = self.pt_images.unwrap();
        use crate::gpu_layout::{PT_CACHE, PT_CACHE_BYTES, pt_bind};
        let lights = self.pt_lights_buffer(gpu, self.rt_frame_no());
        // (chiacraft) Zeroed again whenever a setting the light depends on changes (the tracer's
        // flags, the lamps' reach, the pack's options): its cells hold light found under the old
        // settings and feed it back through every bounce, so an A/B within a run carried the last
        // setting's light (d32: the storeroom at reach 1 read 42.6-47.0 twenty seconds after reach 3,
        // 26.8 in a run that never left 1). Not on every setting (`config::generation`): Reflex's
        // latency is put twice a second, and the cache never filled (d33).
        let generation = pt_cache_key();
        let cache = match self.pt_cache {
            Some(c) if generation != self.pt_cache_gen => {
                log::debug!("radiance cache zeroed: settings changed (generation {generation})");
                list.push(Cmd::FillBuffer { buffer: c, offset: 0, size: PT_CACHE_BYTES, value: 0 });
                list.push(Cmd::Barrier);
                self.pt_cache_gen = generation;
                c
            }
            Some(c) => c,
            None => {
                self.pt_cache_gen = generation;
                let c = gpu.create_buffer(PT_CACHE_BYTES, usage::STORAGE, "radiance cache");
                list.push(Cmd::FillBuffer { buffer: c, offset: 0, size: PT_CACHE_BYTES, value: 0 });
                list.push(Cmd::Barrier);
                self.pt_cache = Some(c);
                c
            }
        };
        // The lamps' reservoirs (16 bytes a pixel, two taking turns), made zeroed (0: none).
        if self.pt_res.is_none_or(|r| r.1 < n) {
            if let Some((r, _)) = self.pt_res.take() {
                r.into_iter().for_each(|b| gpu.destroy_buffer(b));
            }
            let bytes = n as u64 * 16;
            let r = [0, 1].map(|_| gpu.create_buffer(bytes, usage::STORAGE, "path traced reservoirs"));
            for b in r {
                list.push(Cmd::FillBuffer { buffer: b, offset: 0, size: bytes, value: 0 });
            }
            list.push(Cmd::Barrier);
            self.pt_res = Some((r, n));
        }
        let res = self.pt_res.unwrap().0;
        let turn = (self.rt_frame_no() & 1) as usize;
        let out = self.pt_out[slot].0;
        let args = crate::gpu_layout::PtArgs {
            size: [size.0, size.1],
            depth: gpu.texture_index(depth),
            debug,
            albedo: gpu.texture_index(albedo),
            normal: gpu.texture_index(normal),
            spec: gpu.texture_index(spec),
            mode: u32::from(denoised && debug == 0),
            light: 0,
            plain: pt_plain(),
            emissive: pt_emissive(),
            flags: pt_flags(),
        };
        let origins = page;
        self.bind_run(list, cs, page, origins);
        list.bind(pt_bind::OUT, out);
        list.bind(pt_bind::CACHE, cache);
        list.bind(pt_bind::LIGHTS, lights);
        list.bind(pt_bind::RES, res[turn]);
        list.bind(pt_bind::RES_PREV, res[1 - turn]);
        list.push_constants(&args);
        list.push(Cmd::Dispatch { x: size.0.div_ceil(8), y: size.1.div_ceil(8), z: 1 });
        crate::diag::probe(list, "pt_trace");
        list.push(Cmd::Barrier);
        // The cache takes in what the paths left in it (read by the next frame's).
        self.bind_run(list, resolve, page, origins);
        list.bind(pt_bind::CACHE, cache);
        list.push_constants(&args);
        list.push(Cmd::Dispatch { x: PT_CACHE / 64, y: 1, z: 1 });
        crate::diag::probe(list, "pt_cache");
        list.push(Cmd::Barrier);
        let none = [0.0; 4];
        list.push(Cmd::PassExtras([Some((specular, Some(none))), None, None]));
        list.push(Cmd::BeginPass { color: Some((target, None)), depth: None, motion: Some((diffuse, Some(none))) });
        self.bind_run(list, fs, page, origins);
        list.bind(pt_bind::IN, out);
        list.push_constants(&args);
        list.draw(3, 1);
        list.push(Cmd::EndPass);
        crate::diag::probe(list, "pt_composite");
        true
    }

    /// The image a denoiser writes its denoised light into (diffuse x albedo + specular x
    /// specular albedo, the air's transmittance already in; 0 where untraced) when `path_trace`
    /// ran `denoised`: Rgba16F at the world's `size`, made here. `pt_finish` then puts it in.
    pub fn pt_light(&mut self, gpu: &mut dyn Backend, size: (u32, u32)) -> TextureId {
        if self.pt_light_image.is_none_or(|l| l.1 != size) {
            if let Some((t, _)) = self.pt_light_image.take() {
                gpu.destroy_texture(t);
            }
            let t = gpu.create_texture(
                &TextureDesc { width: size.0, height: size.1, mips: 1, format: Format::Rgba16Float, render_target: true },
                "path traced light",
            );
            self.pt_light_image = Some((t, size));
        }
        self.pt_light_image.unwrap().0
    }

    /// After a denoiser wrote `pt_light` (a `denoised` `path_trace` this frame, slot `slot`): each
    /// traced pixel of the world's image `target` becomes the air's light plus the denoised light,
    /// finished as the world's pass finishes its pixels (the pack's `display`: the night's blue).
    pub fn pt_finish(&mut self, gpu: &mut dyn Backend, list: &mut CommandList, slot: usize, target: Target, size: (u32, u32)) {
        let (Some([_, _, _, finish]), Some(page), Some((light, lsize))) = (self.pt_pipes, self.faces.any_buffer(), self.pt_light_image)
        else {
            return;
        };
        if lsize != size || self.pt_out.len() <= slot || self.buffers.is_none() {
            return;
        }
        let args = crate::gpu_layout::PtArgs {
            size: [size.0, size.1],
            depth: 0,
            debug: 0,
            albedo: 0,
            normal: 0,
            spec: 0,
            mode: 1,
            light: gpu.texture_index(light),
            plain: pt_plain(),
            emissive: pt_emissive(),
            flags: pt_flags(),
        };
        list.push(Cmd::BeginPass { color: Some((target, None)), depth: None, motion: None });
        self.bind_run(list, finish, page, page);
        list.bind(crate::gpu_layout::pt_bind::IN, self.pt_out[slot].0);
        list.push_constants(&args);
        list.draw(3, 1);
        list.push(Cmd::EndPass);
    }

    /// The path tracer's G-buffer (`core:path_traced`): after the world's pass, its opaque and cutout
    /// terrain drawn again where its depth (`depth`, the world's size `size`) is theirs, into the
    /// albedo, normal and spec images (`gb_images`, made at that size). Nothing without the traced
    /// world shader's G-buffer pipelines.
    pub fn gbuffer_pass(&mut self, gpu: &mut dyn Backend, list: &mut CommandList, depth: TextureId, size: (u32, u32)) {
        let Some(pipes) = self.gb_pipes else { return };
        if self.buffers.is_none() || self.gb_draws.is_empty() && self.translucent == 0 {
            return;
        }
        if self.gb_images.is_none_or(|g| g.3 != size) {
            if let Some((a, b, c, _)) = self.gb_images.take() {
                for t in [a, b, c] {
                    gpu.destroy_texture(t);
                }
            }
            let make = |gpu: &mut dyn Backend, format, label| {
                gpu.create_texture(&TextureDesc { width: size.0, height: size.1, mips: 1, format, render_target: true }, label)
            };
            self.gb_images = Some((
                make(gpu, Format::Rgba8Srgb, "G-buffer albedo"),
                make(gpu, Format::Rgba16Float, "G-buffer normal"),
                make(gpu, Format::Rgba8Srgb, "G-buffer spec"),
                size,
            ));
        }
        let (albedo, normal, spec, _) = self.gb_images.unwrap();
        let none = [0.0; 4];
        list.push(Cmd::PassExtras([Some((spec, Some(none))), None, None]));
        list.push(Cmd::BeginPass {
            color: Some((Target::Texture(albedo), Some(none))),
            depth: Some((depth, None)),
            motion: Some((normal, Some(none))),
        });
        let pipe = |kind: u8, layer: u8| {
            let quads = matches!(kind, 1 | 5);
            pipes[usize::from(quads) * 2 + usize::from(layer == 1)]
        };
        let Some((_, obuf, ibuf, ..)) = self.buffers else { return };
        // The table's draws, as `draw` made them this frame.
        if let Some(o) = self.table.out.as_ref() {
            let (draws, origins, slot) = (o.draws, o.origins, self.gb_draws_slot);
            for &(kind, layer, page, id, base, n) in &self.gb_draws {
                let buf = if matches!(kind, 1 | 5) { self.quads.buffer(page) } else { self.faces.buffer(page) };
                self.bind_run(list, pipe(kind, layer), buf, origins);
                list.push(Cmd::DrawIndexedIndirectCount {
                    buffer: draws,
                    offset: base as u64 * 20,
                    count_buffer: self.table.buckets[slot].0,
                    count_offset: id as u64 * 8,
                    max: n,
                });
            }
        }
        // Every opaque and cutout run the CPU made (structures, the nearest cubes): the plain ones
        // `draw` puts first and the rest before the translucent ones. With only the first, the
        // storeroom's gold and birch blocks had no G-buffer and came out black (pt1_rtxd_pt).
        for &(kind, layer, page, start, count) in &self.runs[..self.translucent.min(self.runs.len())] {
            if layer >= 2 || !matches!(kind, 0 | 1 | 4 | 5) {
                continue;
            }
            let buf = if matches!(kind, 1 | 5) { self.quads.buffer(page) } else { self.faces.buffer(page) };
            self.bind_run(list, pipe(kind, layer), buf, obuf);
            list.push(Cmd::DrawIndexedIndirect { buffer: ibuf, offset: start as u64 * 20, count });
        }
        list.push(Cmd::EndPass);
    }

    /// The opaque depth prepass, before the world's pass (`prepass_now`, decided by this frame's
    /// `draw`): the opaque and cutout cubes' depth alone into `depth` (cleared here), so the world's
    /// pass shades each of their pixels once (`equal_pipe`). With traced shadows every fragment
    /// shaded and then hidden cost its rays (11-25: the 3060's world pass). The same draws as the
    /// world's (`gb_draws`, the CPU's runs before `translucent`); the fading and distant ones are
    /// left to the world's pass. Returns whether it ran (the world's pass then keeps this depth).
    ///
    /// chiacraft (farcost, 12-04): distant terrain's ground too, with or without the cubes
    /// (`lod_pre_now`, `core:lod_prepass`): its pixels are then shaded once each (`lod_equal_pipe`).
    pub fn depth_prepass(&self, list: &mut CommandList, depth: TextureId) -> bool {
        let Some((_, obuf, ibuf, ..)) = self.buffers else { return false };
        let cubes = self.pre_pipes.filter(|_| self.prepass_now);
        let lod = self.lod_depth_pipes.filter(|_| self.lod_pre_now);
        if cubes.is_none() && lod.is_none() {
            return false;
        }
        list.push(Cmd::BeginPass { color: None, depth: Some((depth, Some(0.0))), motion: None });
        if let Some(p) = cubes {
            self.cube_depth(list, p, obuf, ibuf);
            crate::diag::probe(list, "pre_cubes");
        }
        if let Some(p) = lod {
            // chiacraft (prepass-cost, 12-05): each ground kind's share (`core:gpu_probes`); the runs
            // come sorted by kind (`lod`'s sort), so the marks keep the draw order.
            let mut last = None;
            for &(kind, layer, page, start, count) in &self.runs[..self.translucent.min(self.runs.len())] {
                let Some(k) = super::lod_depth_slot(kind).filter(|&k| layer == 0 && self.lod_pre_kinds & (1 << k) != 0) else { continue };
                if let Some(l) = last.filter(|&l| l != k) {
                    crate::diag::probe(list, PRE_LOD_PROBES[l]);
                }
                last = Some(k);
                self.bind_run(list, p[k], self.pipe_of(kind, layer, page).1, obuf);
                list.push(Cmd::DrawIndexedIndirect { buffer: ibuf, offset: start as u64 * 20, count });
            }
            if let Some(l) = last {
                crate::diag::probe(list, PRE_LOD_PROBES[l]);
            }
        }
        list.push(Cmd::EndPass);
        true
    }

    /// The opaque and cutout cubes' depth of `depth_prepass`.
    fn cube_depth(&self, list: &mut CommandList, p: [PipelineId; 8], obuf: BufferId, ibuf: BufferId) {
        let pipe = |kind: u8, layer: u8| p[kind as usize * 2 + layer as usize];
        if let Some(o) = self.table.out.as_ref() {
            let (draws, origins, slot) = (o.draws, o.origins, self.gb_draws_slot);
            for &(kind, layer, page, id, base, n) in &self.gb_draws {
                if kind >= 2 {
                    continue;
                }
                let buf = if kind == 1 { self.quads.buffer(page) } else { self.faces.buffer(page) };
                self.bind_run(list, pipe(kind, layer), buf, origins);
                list.push(Cmd::DrawIndexedIndirectCount {
                    buffer: draws,
                    offset: base as u64 * 20,
                    count_buffer: self.table.buckets[slot].0,
                    count_offset: id as u64 * 8,
                    max: n,
                });
            }
        }
        for &(kind, layer, page, start, count) in &self.runs[..self.translucent.min(self.runs.len())] {
            if layer >= 2 || kind >= 2 {
                continue;
            }
            let buf = if kind == 1 { self.quads.buffer(page) } else { self.faces.buffer(page) };
            self.bind_run(list, pipe(kind, layer), buf, obuf);
            list.push(Cmd::DrawIndexedIndirect { buffer: ibuf, offset: start as u64 * 20, count });
        }
    }

    /// chiacraft (turn-stutter, 12-06): a split cull's second phase (`Second`, `core:two_phase_cull`),
    /// before the world's pass: the near cubes its first phase found lay their depth into `depth`
    /// (cleared here), the occlusion pyramid is made of it, and the CPU's draws are tested and the
    /// cubes culled against this frame's own depth. The world's pass then clears the depth and draws
    /// what this left, as any frame. Returns whether it ran.
    pub fn second_phase(&mut self, gpu: &mut dyn Backend, list: &mut CommandList, depth: TextureId, size: [u32; 2]) -> bool {
        let Some(s) = self.second.take() else { return false };
        let near = self.table.near_buckets.get(s.slot).map(|b| b.0);
        let mut laid = false;
        if let (Some(p), Some(o), Some(count_buffer)) = (self.near_pipes, self.table.out.as_ref(), near) {
            let (draws, origins) = (o.draws, o.origins);
            list.push(Cmd::BeginPass { color: None, depth: Some((depth, Some(0.0))), motion: None });
            for &(kind, layer, page, id, base, n) in &self.gb_draws {
                if kind >= 2 || layer >= 2 {
                    continue;
                }
                let buf = if kind == 1 { self.quads.buffer(page) } else { self.faces.buffer(page) };
                self.bind_run(list, p[kind as usize * 2 + layer as usize], buf, origins);
                list.push(Cmd::DrawIndexedIndirectCount { buffer: draws, offset: base as u64 * 20, count_buffer, count_offset: id as u64 * 8, max: n });
            }
            list.push(Cmd::EndPass);
            laid = true;
        }
        crate::diag::probe(list, "near_depth");
        // The view says the pyramid's size of the last frame: at a new size this frame has no test.
        let tested = laid && self.occlusion.depth_size().0 == size && self.occlusion.make_pyramid(gpu, list, depth, size).is_some();
        if !tested {
            let at = std::mem::offset_of!(crate::gpu_layout::OcclusionView, hiz);
            gpu.mapped(s.view)[at..at + 4].copy_from_slice(&0u32.to_ne_bytes());
        } else if let Some((_, obuf, ibuf, ..)) = self.buffers.filter(|_| s.cpu > 0) {
            self.occlusion.test(list, s.view, obuf, ibuf, s.cpu);
        }
        if let Some(pipe) = self.occlusion.cull_pipe() {
            let depths = self.occlusion.depths();
            self.table.cull(gpu, list, s.slot, pipe, s.view, depths, false);
        }
        crate::diag::probe(list, "second_cull");
        true
    }

    /// Frames the ray-traced scene has been kept (`Scene::rt.y`, for noise that moves every frame).
    /// The path tracer's light table, made again when the cubes' lights changed (at most every
    /// `LIGHTS_EVERY` frames), its buffer grown as needed.
    fn pt_lights_buffer(&mut self, gpu: &mut dyn Backend, frame: u64) -> BufferId {
        let stale = self
            .pt_lights
            .as_ref()
            .is_none_or(|l| (self.lights_dirty && frame >= l.made + LIGHTS_EVERY) || l.reach != pt_lamp_reach());
        let reach = pt_lamp_reach();
        if stale {
            let words = if self.body_lights.is_empty() {
                light_words(&self.cube_lights, reach)
            } else {
                let mut all = self.cube_lights.clone();
                for (&c, l) in &self.body_lights {
                    all.entry(c).or_default().extend_from_slice(l);
                }
                light_words(&all, reach)
            };
            let n = words.len() as u64;
            log::debug!("path traced lights: {} cubes with lights, {} listed, frame {frame}", self.cube_lights.len(), words[1]);
            if self.pt_lights.as_ref().is_none_or(|l| l.words < n) {
                if let Some(l) = self.pt_lights.take() {
                    l.destroy(gpu);
                }
                let cap = n.next_power_of_two();
                self.pt_lights = Some(RtLights {
                    buffer: gpu.create_buffer(cap * 4, usage::STORAGE, "path traced lights"),
                    words: cap,
                    made: 0,
                    reach: 1.0,
                });
            }
            let l = self.pt_lights.as_mut().unwrap();
            gpu.write_buffer(l.buffer, 0, bytemuck::cast_slice(&words));
            l.made = frame;
            l.reach = reach;
            self.lights_dirty = false;
        }
        self.pt_lights.as_ref().unwrap().buffer
    }

    pub fn rt_frame_no(&self) -> u64 {
        self.rt.as_ref().map_or(0, |r| r.frame_no)
    }

    /// Whether the world's shader traces its sun shadows this frame (`Scene::rt`): composed with
    /// the scene, and a shader pack whose `world.wgsl` calls `rt_sun`. Then the near shadow map
    /// isn't drawn.
    pub fn rt_traced(&self) -> bool {
        self.rt_compiled && self.rt.is_some() && self.rt_modes.0
    }

    /// Whether the path tracer can run (`path_trace`): the traced scene, its pipelines and the
    /// G-buffer's. The world's shader then leaves the rays it would redo to it (`Scene::rt.x` 2).
    pub fn pt_ready(&self) -> bool {
        self.rt_traced() && self.pt_pipes.is_some() && self.gb_pipes.is_some()
    }

    /// Whether the world's shader traces its reflections this frame (`Scene::rt.w`).
    pub fn rt_reflects(&self) -> bool {
        self.rt_compiled && self.rt.is_some() && self.rt_modes.1
    }

    /// What the scene is for (`core:rt_shadows`, `core:rt_reflections`): shadows, reflections.
    pub fn set_rt_modes(&mut self, shadows: bool, reflections: bool) {
        self.rt_modes = (shadows, reflections);
    }

    /// Of the last frame: BLASes built, records expanded, TLAS instances (diagnostics).
    pub fn rt_stats(&self) -> Option<(u32, u32, u32)> {
        self.rt.as_ref().map(|r| r.last)
    }

    fn mesh_of(&self, key: MeshKey) -> Option<&GpuMesh> {
        if let Some((m, _)) = self.table_only.get(&key) {
            return Some(m);
        }
        let i = *self.meshes.get(&key)?;
        self.regions
            .get(&region_of(key))
            .and_then(|l| l.get(i))
            .map(|e| &e.1)
    }

    /// What a queued item is now: its plan, or None when it has nothing to cast (gone, empty).
    fn rt_plan(&self, item: Item) -> Option<Plan> {
        match item {
            Item::Faces(pos) => {
                let m = self.mesh_of((0, pos))?;
                let a = m.faces?;
                let n = m.face_counts.map(|l| l.iter().sum::<u32>());
                Some(Plan {
                    item,
                    page: self.faces.buffer(a.page),
                    src: a.offset,
                    kind: KIND_FACES,
                    opaque: n[0],
                    clear: n[1] + n[2],
                    translucent: n[1],
                    scale: 0,
                })
            }
            Item::Quads(pos) => {
                let m = self.mesh_of((0, pos))?;
                let a = m.quads?;
                let n = m.quad_counts;
                Some(Plan {
                    item,
                    page: self.quads.buffer(a.page),
                    src: a.offset,
                    kind: KIND_QUADS,
                    opaque: n[0],
                    clear: n[1] + n[2],
                    translucent: n[1],
                    scale: 0,
                })
            }
            // chiacraft (pt-resume): upstream's distant tiles, their ground (`ALWAYS`, first in the
            // tile) only: the skirts beside a neighbor as high stand where cubes are (which rays see
            // themselves), plants are cards whose holes the hit can't read, and forests are
            // impostors, not faces. The coarsest tiles made on the GPU (`far_lod`) lie past any ray.
            Item::Lod(key) => {
                let &(a, counts, _, _) = self.lod.get(&key)?;
                let n = counts[super::super::lod::ALWAYS].iter().sum::<u32>();
                Some(Plan {
                    item,
                    page: self.faces.buffer(a.page),
                    src: a.offset,
                    kind: KIND_LOD,
                    // All of it see-through to a ray: where cubes stand in its columns the tile
                    // isn't there (`Lod::mask`), which the ray's shader decides.
                    opaque: 0,
                    clear: n,
                    translucent: n,
                    scale: key
                        .level
                        .saturating_sub(crate::gpu_layout::lod_draw::PACKED_LEVEL),
                })
            }
        }
    }

    /// The frame's part of the ray-traced scene, before anything traces: the BLASes of meshes
    /// queued (within the frame's budget), then the TLAS about the camera.
    /// `mobs`: the posed mobs (`EntityRenderer::rt_mobs`), under the path tracer (chiacraft, pt-resume).
    pub fn rt_frame(
        &mut self,
        gpu: &mut dyn Backend,
        list: &mut CommandList,
        slot: usize,
        cam: &Camera,
        mobs: Option<&crate::client::models::RtBoxes>,
    ) {
        let Some(mut rt) = self.rt.take() else { return };
        rt.frame_no += 1;
        rt.slot = slot;
        let frames = gpu.frames_in_flight() as u64;
        let (done, keep): (Vec<_>, Vec<_>) = rt.later.drain(..).partition(|l| l.0 + frames < rt.frame_no);
        rt.later = keep;
        for (_, start, len) in done {
            rt.free_copy(start, len);
        }

        // Which to build this frame.
        let mut plans: Vec<Plan> = Vec::new();
        let mut records = 0u32;
        while plans.len() < FRAME_BUILDS {
            let Some(item) = rt.urgent.pop_front().or_else(|| rt.queue.pop_front()) else { break };
            match self.rt_plan(item) {
                Some(p) if p.opaque + p.clear > 0 => {
                    let n = p.opaque + p.clear;
                    if !plans.is_empty() && records + n > FRAME_RECORDS {
                        rt.urgent.push_front(item);
                        break;
                    }
                    rt.queued.remove(&item);
                    records += n;
                    plans.push(p);
                }
                _ => {
                    rt.queued.remove(&item);
                    rt.drop_item(gpu, item);
                }
            }
        }

        if !plans.is_empty() {
            let max = plans
                .iter()
                .map(|p| p.opaque.max(p.clear))
                .max()
                .unwrap_or(0);
            rt.ensure_index(gpu, max);
            let scratch = rt.ensure_scratch(gpu, slot, records as u64 * 48);
            let mut at = 0u32;
            let mut builds = Vec::with_capacity(plans.len());
            for p in &plans {
                let words = if p.kind == KIND_QUADS { 8 } else { 4 };
                // The records' copy, for the hits' lookups. Out of room, see-through ones cast as
                // if solid and reflections see nothing there.
                let units = (p.opaque + p.clear) * words / 4;
                let copy = rt.alloc_copy(units).map(|s| (s, units));
                if copy.is_none() && !rt.full_warned {
                    rt.full_warned = true;
                    log::warn!("ray-traced records full ({} MB): more leaves and glass cast as solid", RECORDS_BYTES >> 20);
                }
                let job = Job {
                    src: p.src,
                    count: p.opaque + p.clear,
                    dst: at * 4,
                    kind: p.kind,
                    copy: copy.map_or(NONE, |c| c.0 * 4),
                    copy_from: 0,
                    scale: p.scale,
                    pad: 0,
                };
                list.pipeline(rt.expand);
                list.bind(0, p.page);
                list.bind(1, scratch);
                list.bind(2, rt.records);
                list.push_constants(&job);
                let groups = job.count.div_ceil(64);
                list.push(Cmd::Dispatch { x: groups.min(65535), y: groups.div_ceil(65535), z: 1 });
                let geometry = |first: u32, n: u32, opaque: bool| BlasGeometry {
                    vertices: scratch,
                    vertex_offset: (at + first) as u64 * 48,
                    vertex_stride: 12,
                    vertex_count: n * 4,
                    indices: rt.index.0,
                    index_offset: 0,
                    triangles: n * 2,
                    opaque,
                };
                let mut geometries = Vec::with_capacity(2);
                if p.opaque > 0 {
                    geometries.push(geometry(0, p.opaque, true));
                }
                if p.clear > 0 {
                    // Distant terrain is see-through to rays only for its hidden columns; without a
                    // copy, cutout and translucent records cast as solid.
                    geometries.push(geometry(p.opaque, p.clear, copy.is_none() && p.kind != KIND_LOD));
                }
                let accel = gpu.create_blas(&geometries, "BLAS");
                builds.push(accel);
                at += p.opaque + p.clear;
                let info = [copy.map_or(NONE, |c| c.0 * 4), p.opaque + p.translucent, p.kind, p.opaque];
                // The old one goes once this one is in (the frames in flight still hold it).
                rt.drop_item(gpu, p.item);
                rt.built.insert(p.item, Built { accel, copy, info });
                rt.dirty = true;
            }
            list.push(Cmd::Barrier);
            for a in builds {
                list.push(Cmd::BuildBlas(a));
            }
        }
        rt.last = (plans.len() as u32, records, 0);

        // The TLAS, in the space of the camera's cube (the shader adds the camera's place in it):
        // whole cubes and the distant tiles drawn now, made again only when something changed.
        let cam_cube: IVec3 = cam.pos.floor().as_ivec3() >> 4i32;
        let seen = (cam_cube, self.lod_draw.iter().map(|d| d.0).collect::<Vec<_>>(), self.lod_half, gpu.accel_generation());
        if rt.dirty || rt.seen.as_ref() != Some(&seen) {
            rt.dirty = false;
            rt.version += 1;
            let lod_draw: FxHashSet<super::super::lod::TileKey> = self.lod_draw.iter().map(|d| d.0).collect();
            let half = self.lod_half as i32;
            rt.instances.clear();
            rt.rows.clear();
            for (item, b) in &rt.built {
                let (origin, mask, opaque) = match *item {
                    Item::Faces(p) => ((p - cam_cube) * 16, MASK_FACES, false),
                    Item::Quads(p) => ((p - cam_cube) * 16, MASK_QUADS, false),
                    Item::Lod(k) => {
                        if !lod_draw.contains(&k) {
                            continue;
                        }
                        let o = k.origin();
                        // Wholly outside the cubes' mask (`Lod::mask`), no column of it is left to
                        // cubes: every hit counts, without asking the shader.
                        let (lo, hi) = (o.div_euclid(glam::IVec2::splat(16)), (o + k.size() - 1).div_euclid(glam::IVec2::splat(16)));
                        let cxz = glam::IVec2::new(cam_cube.x, cam_cube.z);
                        let (c0, c1) = (cxz - half, cxz + half);
                        let outside = hi.x < c0.x || lo.x > c1.x || hi.y < c0.y || lo.y > c1.y;
                        // Wholly inside the mask, where cubes stand in every column, it never casts;
                        // beyond any ray's reach (a pack traces from within a few hundred blocks, rays
                        // of 768) it can't either. Both only cost the TLAS and the rays' walk.
                        let inside = lo.x >= c0.x && hi.x <= c1.x && lo.y >= c0.y && hi.y <= c1.y;
                        let near = (glam::IVec2::new(o.x, o.y) + k.size() / 2 - cxz * 16)
                            .as_vec2()
                            .length()
                            - k.size() as f32 * 0.71;
                        if inside || near > RAY_REACH {
                            continue;
                        }
                        // The finest tiles' records start `DETAIL_PAD` before the tile (`vs_lod`).
                        let pad = if k.level == 0 { crate::gpu_layout::lod_face::DETAIL_PAD as i32 } else { 0 };
                        (IVec3::new(o.x - pad, 0, o.y - pad) - cam_cube * 16, MASK_LOD, outside)
                    }
                };
                let origin = origin.as_vec3();
                let custom = rt.rows.len() as u32;
                rt.rows.push(b.info);
                rt.instances.push(TlasInstance {
                    transform: [[1.0, 0.0, 0.0, origin.x], [0.0, 1.0, 0.0, origin.y], [0.0, 0.0, 1.0, origin.z]],
                    custom,
                    mask,
                    opaque,
                    blas: b.accel,
                });
            }
            rt.seen = Some(seen);
        }
        rt.slot_version.resize(gpu.frames_in_flight(), 0);
        rt.mob_shown.resize(gpu.frames_in_flight(), false);
        // chiacraft (pt-resume): the mobs move, so a slot with them (or that had them) is made
        // again each frame, their instance last.
        let mob = mobs.and_then(|m| rt.mob_frame(gpu, list, slot, m, cam_cube));
        if rt.slot_version[slot] != rt.version || mob.is_some() || rt.mob_shown[slot] {
            rt.slot_version[slot] = rt.version;
            rt.mob_shown[slot] = mob.is_some();
            if let Some((mut instance, row)) = mob {
                instance.custom = rt.rows.len() as u32;
                rt.rows.push(row);
                rt.instances.push(instance);
            }
            let n = rt.rows.len().max(1) as u32;
            let table = crate::gpu_layout::frame_buffer(gpu, &mut rt.table, slot, n, 16, usage::STORAGE, "rt instances");
            gpu.mapped(table)[..rt.rows.len() * 16].copy_from_slice(bytemuck::cast_slice(&rt.rows));
            gpu.set_tlas_instances(rt.tlas, &rt.instances);
            list.push(Cmd::BuildTlas(rt.tlas));
            if mob.is_some() {
                rt.rows.pop();
                rt.instances.pop();
            }
        }
        rt.last.2 = rt.instances.len() as u32;
        rt.since.1 += rt.last.0;
        rt.since.2 += rt.last.1 as u64;
        let now = std::time::Instant::now();
        let since = *rt.since.0.get_or_insert(now);
        if now - since >= std::time::Duration::from_secs(5) {
            if rt.since.1 > 0 {
                log::info!(
                    "ray-traced scene: {} BLAS ({} built, {} records in {:.1} s), {} queued, {} TLAS instances, {:.0} MB",
                    rt.built.len(),
                    rt.since.1,
                    rt.since.2,
                    (now - since).as_secs_f32(),
                    rt.urgent.len() + rt.queue.len(),
                    rt.last.2,
                    gpu.accel_memory() as f64 / 1048576.0
                );
            }
            rt.since = (Some(now), 0, 0);
        }
        self.rt = Some(rt);
    }
}

/// chiacraft (prepass-cost, 12-05): the depth prepass's probes (`core:gpu_probes`) for distant
/// terrain's ground kinds 3, 6 and 7 (`lod_depth_slot`): the tiles in the cubes' mask, those wholly
/// outside it, those toward where it ends.
const PRE_LOD_PROBES: [&str; 3] = ["pre_lod_mask", "pre_lod_open", "pre_lod_end"];
