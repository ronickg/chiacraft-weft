//! What a pack's look works out once a frame (chiacraft's sky, `fs_frame_look`): a row of a few
//! texels the sky draws before the world, which every shader then reads (`Scene::frame_look`)
//! instead of working the same values out again for every pixel. chiacraft's palette by the hour
//! (sky, sun, fill light) was worked out in up to ten places per pixel, and the Mac's world pass
//! spilled registers (Tester's trace, 11-05: 480 bytes, the pass 77% fragment).

use std::hash::{Hash, Hasher};

use weft_render::*;

use crate::gpu_layout::bind;

/// The target's size: a first row of texels the pack fills as it needs, and below it room for a
/// sky-view picture (chiacraft's physical sky: 128 x 64).
const TEXELS: u32 = 128;
const ROWS: u32 = 65;
/// The parts' target (`fs_frame_look_parts`, drawn first): a small grid the pack fills one texel a
/// thread, so the frame's look sums values it would otherwise work out one after another in one
/// texel (chiacraft: its nine looks' sky, clouds and fog, `fs_frame_look`'s texel 4).
const PART_TEXELS: u32 = 16;
const PART_ROWS: u32 = 8;

#[derive(Default)]
pub struct FrameLook {
    pipe: Option<PipelineId>,
    target: Option<(TextureId, u32)>,
    parts_pipe: Option<PipelineId>,
    parts_target: Option<(TextureId, u32)>,
    /// The parts' bindless index + 1 this frame (0: none), for the scene (`Scene::sky_map.y`).
    pub parts: f32,
    /// What the scene gets this frame (`Scene::frame_look`): x the row's bindless index + 1 (0:
    /// none, each shader works the values out itself), yzw unused.
    pub scene: [f32; 4],
    /// Its pass, for the app to run before the world.
    pub passes: CommandList,
    /// sky-on-change: what the look's entries read (`set_shader`); None: all of the scene and the
    /// sky's objects.
    reads: Option<Reads>,
    /// This frame's buffers and clouds' entry (`frame`), for `record`; None: no pass this frame.
    args: Option<(BufferId, BufferId, Option<u32>)>,
    /// This frame's hash of what the look reads besides the scene (`frame`).
    extra: u64,
    /// What the scene read held, and the extra, when the row was last drawn whole, and last frame.
    drawn: (Vec<u32>, u64),
    prev: (Vec<u32>, u64),
    /// Frames since the row was last drawn whole; whole draws still owed after the inputs stood
    /// (`SETTLE`); a target or shader new (draw whole).
    age: u32,
    settle: u32,
    fresh: bool,
}

/// What the frame look's entries read of the scene, member by member (`struct_reads`), with how far
/// each may move before it is drawn again at once (`SLOW`), and whether they read the sky's objects.
struct Reads {
    ranges: Vec<Member>,
    objects: bool,
}

struct Member {
    bytes: std::ops::Range<usize>,
    /// How far each of its 4-byte words may move (`SLOW`); None: any change draws at once.
    step: Option<Vec<f32>>,
}

/// While what the look reads moves, it is drawn whole every this many frames (a jump at once).
const EVERY: u32 = 4;
/// After it stood still, drawn whole this many frames more: the row's averages settle over frames
/// (texels 10 and 11 are read back next frame), as they did when it was drawn every frame.
const SETTLE: u32 = 16;
/// Drawn whole at least this often, whatever (a texture it reads could have changed unseen).
const REFRESH: u32 = 240;

/// The scene's members that move a little every frame while playing, with how far each component
/// may go before the look is drawn again at once; between, it is drawn every `EVERY` frames.
/// Members not listed are exact: any change draws it at once (pack options, the weather's cover,
/// lightning, snow, ...). Steps are small next to what a value does in a few frames: the sun moves
/// 0.18° in 0.6 s; the eye's sky light eases over 1.5 s (`eye_sky`, 0.01 a step), the wind over
/// 4 s. What the shaders read of each was listed by shadercheck2 `SHADERCHECK_READS` (12-05).
const SLOW: &[(&str, [f32; 4])] = &[
    // The shaders' clock (w): drives the clouds' drift.
    ("params", [0.0, 0.0, 0.0, f32::INFINITY]),
    // Ticks (z), smooth: the hour.
    ("light", [0.0, 0.0, f32::INFINITY, 0.0]),
    ("sun", [0.003, 0.003, 0.003, 0.003]),
    // The wind (xy, eased), the mist (z) and the thunder (w).
    ("weather", [0.05, 0.05, 0.005, 0.01]),
    // Where the eye is (xyz, blocks; a wrap past 8192 is a jump), the moon's light (w).
    ("eye", [2.0, 2.0, 2.0, 0.01]),
    // The sun's shadow maps' light: moved by whole texels as the eye moves, turned in the sun's steps.
    ("shadow_view_proj", [0.003, 0.003, 0.003, 0.003]),
    ("shadow_far_view_proj", [0.003, 0.003, 0.003, 0.003]),
    // The clouds' underside over the eye (z, blocks).
    ("clouds", [0.0, 0.0, 2.0, 0.0]),
    // Where the eye stands in the cloud cells (xy, a cell's fraction, drifting; zw the cell, exact).
    ("cloud_cells", [0.2, 0.2, 0.0, 0.0]),
    // This frame's soft clouds' trace (x, an index that swaps every frame: the same clouds).
    ("soft_clouds", [f32::INFINITY, 0.0, 0.0, 0.0]),
    // The sky event's time base (w, ticks).
    ("sky_event", [0.0, 0.0, 0.0, f32::INFINITY]),
    // The eye's sky light (y).
    ("frame_look", [0.0, 0.01, 0.0, 0.0]),
    // How far into a cave the eye is (z, eased over 1-3 s).
    ("cloud_shadow", [0.0, 0.0, 0.01, 0.0]),
];

impl FrameLook {
    /// The pipeline from the sky's `shader` anew (a reload), none if the pack has no `fs_frame_look`.
    pub fn set_shader(&mut self, gpu: &mut dyn Backend, shader: &Shader) {
        if let Some(p) = self.pipe.take() {
            gpu.destroy_pipeline(p);
        }
        if let Some(p) = self.parts_pipe.take() {
            gpu.destroy_pipeline(p);
        }
        if !shader
            .module
            .entry_points
            .iter()
            .any(|e| e.name == "fs_frame_look")
        {
            return;
        }
        // What the look reads (sky-on-change, `keep`): worked out from the shader itself, so a pack
        // change that reads more of the scene is kept honest without a list to update.
        let entries = ["fs_frame_look", "fs_frame_look_parts"];
        self.reads = struct_reads(&shader.module, &entries, "scene").map(|members| Reads {
            ranges: members
                .into_iter()
                .map(|(name, part, bytes)| {
                    // A vec4's lone component takes its own step; else word k of the member takes k % 4.
                    let words = bytes.len() / 4;
                    let step = SLOW.iter().find(|s| s.0 == name).map(|s| {
                        (0..words)
                            .map(|k| s.1[if words == 1 { part.unwrap_or(0) as usize % 4 } else { k % 4 }])
                            .collect()
                    });
                    Member { step, bytes }
                })
                .collect(),
            objects: globals_used(&shader.module, &entries)
                .iter()
                .any(|g| g == "sky"),
        });
        match &self.reads {
            Some(r) => log::debug!(
                "frame look reads {} scene bytes{}",
                r.ranges.iter().map(|m| m.bytes.len()).sum::<usize>(),
                if r.objects { " and the sky's objects" } else { "" }
            ),
            None => log::debug!("frame look reads all of the scene"),
        }
        self.fresh = true;
        match gpu.create_pipeline(&super::sky::half_float_pass("frame look", shader, "fs_frame_look")) {
            Ok(p) => self.pipe = Some(p),
            Err(e) => log::error!("frame look shader: {}", e.0),
        }
        if shader
            .module
            .entry_points
            .iter()
            .any(|e| e.name == "fs_frame_look_parts")
        {
            match gpu.create_pipeline(&super::sky::half_float_pass("frame look parts", shader, "fs_frame_look_parts")) {
                Ok(p) => self.parts_pipe = Some(p),
                Err(e) => log::error!("frame look parts shader: {}", e.0),
            }
        }
    }

    /// Everything, at shutdown.
    pub fn destroy(&mut self, gpu: &mut dyn Backend) {
        if let Some(p) = self.pipe.take() {
            gpu.destroy_pipeline(p);
        }
        if let Some(p) = self.parts_pipe.take() {
            gpu.destroy_pipeline(p);
        }
        for t in [self.target.take(), self.parts_target.take()]
            .into_iter()
            .flatten()
        {
            gpu.destroy_texture(t.0);
        }
    }

    /// Readies this frame's pass with the sky's buffers (`objects`, `scene`), drawn with the soft
    /// clouds' entry (`clouds`) when there is one, so the pack can take them into its averages.
    /// `sky` is the sky's objects as the buffer holds them this frame (what the look may read of
    /// them, for `keep`). Recorded whole; `keep` may then draw only the sky's view.
    pub fn frame(&mut self, gpu: &mut dyn Backend, objects: BufferId, scene: BufferId, clouds: Option<u32>, sky: &[u8]) {
        self.passes.clear();
        self.args = None;
        if self.pipe.is_none() {
            self.scene = [0.0; 4];
            self.parts = 0.0;
            return;
        }
        // The parts first, when the pack has them: the look's pass reads them.
        self.parts = 0.0;
        if self.parts_pipe.is_some() {
            let fresh = &mut self.fresh;
            let (_, index) = *self.parts_target.get_or_insert_with(|| {
                *fresh = true;
                let t = gpu.create_texture(
                    &TextureDesc { width: PART_TEXELS, height: PART_ROWS, mips: 1, format: Format::Rgba16Float, render_target: true },
                    "frame look parts",
                );
                (t, gpu.texture_index(t))
            });
            self.parts = index as f32 + 1.0;
        }
        let fresh = &mut self.fresh;
        let (_, index) = *self.target.get_or_insert_with(|| {
            *fresh = true;
            let t = gpu.create_texture(
                &TextureDesc { width: TEXELS, height: ROWS, mips: 1, format: Format::Rgba16Float, render_target: true },
                "frame look",
            );
            (t, gpu.texture_index(t))
        });
        self.scene = [index as f32 + 1.0, 0.0, if clouds.is_some() { 1.0 } else { 0.0 }, 0.0];
        self.args = Some((objects, scene, clouds));
        // What else the look reads than the scene: the sky's objects (when it reads them at all)
        // and which entry it is drawn with.
        let mut h = rustc_hash::FxHasher::default();
        if self.reads.as_ref().is_none_or(|r| r.objects) {
            sky.hash(&mut h);
        }
        clouds.hash(&mut h);
        self.extra = h.finish();
        self.record(true);
    }

    /// The pass: whole (`full`), or only the sky's view below the first row, the row and the parts
    /// kept from the last whole one (`keep`).
    fn record(&mut self, full: bool) {
        self.passes.clear();
        let (Some(pipe), Some((objects, scene, clouds)), Some((t, _))) = (self.pipe, self.args, self.target) else {
            return;
        };
        let probes = crate::settings::gpu_probe_split();
        let draw = Cmd::Draw { vertices: 3, instances: 1, first_vertex: 0, first_instance: clouds.unwrap_or(0) };
        if let (Some(parts_pipe), Some((pt, _))) = (self.parts_pipe, self.parts_target) {
            if !full {
                // Kept: the same probes, empty, so a bench line keeps its parts.
                if probes {
                    for name in ["flp_air", "flp_clouds", "flp_fog"] {
                        crate::diag::probe(&mut self.passes, name);
                    }
                }
            } else if probes {
                // With `core:gpu_probe_split` (12-05): each kind of part its own pass and time, scissored to
                // its rows (`fs_frame_look_parts`: the air's march 4-6, the clouds 1, the fog 2-3).
                for (i, (y, h, name)) in [(4, 3, "flp_air"), (1, 1, "flp_clouds"), (2, 2, "flp_fog")]
                    .into_iter()
                    .enumerate()
                {
                    let clear = (i == 0).then_some([0.0; 4]);
                    self.passes
                        .push(Cmd::BeginPass { motion: None, color: Some((Target::Texture(pt), clear)), depth: None });
                    self.passes.pipeline(parts_pipe);
                    self.passes.bind(bind::sky::OBJECTS, objects);
                    self.passes.bind(bind::sky::SCENE, scene);
                    self.passes
                        .push(Cmd::Scissor { x: 0, y, w: PART_TEXELS, h });
                    self.passes.push(draw);
                    self.passes.push(Cmd::EndPass);
                    crate::diag::probe(&mut self.passes, name);
                }
            } else {
                self.passes
                    .push(Cmd::BeginPass { motion: None, color: Some((Target::Texture(pt), Some([0.0; 4]))), depth: None });
                self.passes.pipeline(parts_pipe);
                self.passes.bind(bind::sky::OBJECTS, objects);
                self.passes.bind(bind::sky::SCENE, scene);
                self.passes.push(draw);
                self.passes.push(Cmd::EndPass);
            }
            crate::diag::probe(&mut self.passes, "fl_parts");
        }
        let groups = [(0, 4, "flr_0_3"), (4, 1, "flr_4"), (5, 1, "flr_5"), (6, 4, "flr_6_9"), (10, 2, "flr_10_11")];
        if !full {
            // Kept: the first row stays as last drawn; the sky's view below it is drawn anew (it
            // follows the sun and the clouds every frame, and costs little: pw1d 0.05 ms).
            if probes {
                for (_, _, name) in groups {
                    crate::diag::probe(&mut self.passes, name);
                }
                crate::diag::probe(&mut self.passes, "fl_row0");
            }
            self.passes
                .push(Cmd::BeginPass { motion: None, color: Some((Target::Texture(t), None)), depth: None });
            self.passes.pipeline(pipe);
            self.passes.bind(bind::sky::OBJECTS, objects);
            self.passes.bind(bind::sky::SCENE, scene);
            self.passes
                .push(Cmd::Scissor { x: 0, y: 1, w: TEXELS, h: ROWS - 1 });
            self.passes.push(draw);
            self.passes.push(Cmd::EndPass);
            return;
        }
        // With `core:gpu_probe_split` the first row (the palette) and the sky's view below it are drawn
        // as two passes, so each has its own time (`fl_row0`, then the app's `frame_look`).
        self.passes
            .push(Cmd::BeginPass { motion: None, color: Some((Target::Texture(t), Some([0.0; 4]))), depth: None });
        self.passes.pipeline(pipe);
        self.passes.bind(bind::sky::OBJECTS, objects);
        self.passes.bind(bind::sky::SCENE, scene);
        if probes {
            // Each group of the palette's texels its own pass and time (12-05; `fs_frame_look`'s
            // cases: 0-3 the palette, 4 the land's sky light, 5 the sky straight down, 6-9 debug
            // views, 10-11 the averages kept), then `fl_row0` the rest of the row.
            for (i, (x, w, name)) in groups.into_iter().enumerate() {
                if i > 0 {
                    self.passes
                        .push(Cmd::BeginPass { motion: None, color: Some((Target::Texture(t), None)), depth: None });
                    self.passes.pipeline(pipe);
                    self.passes.bind(bind::sky::OBJECTS, objects);
                    self.passes.bind(bind::sky::SCENE, scene);
                }
                self.passes.push(Cmd::Scissor { x, y: 0, w, h: 1 });
                self.passes.push(draw);
                self.passes.push(Cmd::EndPass);
                crate::diag::probe(&mut self.passes, name);
            }
            self.passes
                .push(Cmd::BeginPass { motion: None, color: Some((Target::Texture(t), None)), depth: None });
            self.passes.pipeline(pipe);
            self.passes.bind(bind::sky::OBJECTS, objects);
            self.passes.bind(bind::sky::SCENE, scene);
            self.passes
                .push(Cmd::Scissor { x: 12, y: 0, w: TEXELS - 12, h: 1 });
        }
        self.passes.push(draw);
        self.passes.push(Cmd::EndPass);
        if probes {
            crate::diag::probe(&mut self.passes, "fl_row0");
            self.passes
                .push(Cmd::BeginPass { motion: None, color: Some((Target::Texture(t), None)), depth: None });
            self.passes.pipeline(pipe);
            self.passes.bind(bind::sky::OBJECTS, objects);
            self.passes.bind(bind::sky::SCENE, scene);
            self.passes
                .push(Cmd::Scissor { x: 0, y: 1, w: TEXELS, h: ROWS - 1 });
            self.passes.push(draw);
            self.passes.push(Cmd::EndPass);
        }
    }

    /// sky-on-change (12-05): once this frame's `scene` is whole, keeps the first row and the parts
    /// as last drawn when what they read (`Reads`) has not changed since; while it changes slowly,
    /// draws them every `EVERY` frames; on a jump at once. Bad Optimizations' rule (recompute what
    /// is derived only when its inputs change; reports/render-mods-study.md #1): the pass was
    /// 0.7 ms a frame clear and 2.0 ms in rain on the 3060 laptop at Medium (lap7), for values that
    /// move by a few thousandths a frame. Rows 1-64 (the sky's view) are drawn every frame still.
    pub fn keep(&mut self, scene: &crate::gpu_layout::Scene) {
        if self.args.is_none() {
            return;
        }
        let bytes = bytemuck::bytes_of(scene);
        let now: Vec<u32> = match &self.reads {
            Some(r) => r
                .ranges
                .iter()
                .flat_map(|m| {
                    bytemuck::cast_slice::<u8, u32>(&bytes[m.bytes.clone()])
                        .iter()
                        .copied()
                })
                .collect(),
            None => bytemuck::cast_slice::<u8, u32>(bytes).to_vec(),
        };
        let moving = now != self.prev.0 || self.extra != self.prev.1;
        if moving {
            self.settle = SETTLE;
        }
        // Past a member's step (`SLOW`, exact for the rest), or anything else than the scene.
        let jump = self.fresh || self.extra != self.drawn.1 || self.drawn.0.len() != now.len() || self.jumped(&now);
        let stale = now != self.drawn.0 || self.extra != self.drawn.1;
        let draw = !crate::settings::frame_look_keep()
            || jump
            || (stale && self.age + 1 >= EVERY)
            || (!moving && self.settle > 0)
            || self.age + 1 >= REFRESH;
        if draw {
            if !moving {
                self.settle = self.settle.saturating_sub(1);
            }
            self.age = 0;
            self.fresh = false;
            self.drawn = (now.clone(), self.extra);
        } else {
            self.age += 1;
            self.record(false);
        }
        self.prev = (now, self.extra);
        // Readied again by next frame's `frame` (none on a frame with no sky to see).
        self.args = None;
    }

    /// Whether a member read moved more than its step (`SLOW`) since the look was last drawn; any
    /// change for the members with none.
    fn jumped(&self, now: &[u32]) -> bool {
        let Some(reads) = &self.reads else {
            return now != self.drawn.0;
        };
        let mut at = 0;
        for m in &reads.ranges {
            let n = m.bytes.len() / 4;
            let (a, b) = (&self.drawn.0[at..at + n], &now[at..at + n]);
            at += n;
            if a == b {
                continue;
            }
            let Some(step) = &m.step else {
                return true;
            };
            if a.iter().zip(b).zip(step).any(|((x, y), s)| {
                let d = (f32::from_bits(*x) - f32::from_bits(*y)).abs();
                d.is_nan() || d > *s
            }) {
                return true;
            }
        }
        false
    }
}

/// The functions `entries` reach: their own and every one they call, once each.
fn reached(module: &naga::Module, entries: &[&str]) -> Vec<naga::Handle<naga::Function>> {
    fn calls(block: &naga::Block, out: &mut Vec<naga::Handle<naga::Function>>) {
        for s in block.iter() {
            match s {
                naga::Statement::Call { function, .. } => out.push(*function),
                naga::Statement::Block(b) => calls(b, out),
                naga::Statement::If { accept, reject, .. } => {
                    calls(accept, out);
                    calls(reject, out);
                }
                naga::Statement::Switch { cases, .. } => cases.iter().for_each(|c| calls(&c.body, out)),
                naga::Statement::Loop { body, continuing, .. } => {
                    calls(body, out);
                    calls(continuing, out);
                }
                _ => {}
            }
        }
    }
    let mut seen = Vec::new();
    let mut todo = Vec::new();
    for ep in module
        .entry_points
        .iter()
        .filter(|e| entries.contains(&e.name.as_str()))
    {
        calls(&ep.function.body, &mut todo);
    }
    while let Some(f) = todo.pop() {
        if !seen.contains(&f) {
            seen.push(f);
            calls(&module.functions[f].body, &mut todo);
        }
    }
    seen
}

/// A part of a struct read: its member's name, the component, its byte range (`struct_reads`).
pub type StructRead = (String, Option<u32>, std::ops::Range<usize>);

/// What `entries` read of the struct global `global` (chiacraft's `scene`), through every function
/// they call: each part read, by its member's name, the component (a vector's x y z w, a matrix's
/// column, an array's element; None: the member whole) and its byte range. None when one reads the
/// struct some other way than by a member (whole, or passed on), or the module has no such struct:
/// then all of it counts.
pub fn struct_reads(module: &naga::Module, entries: &[&str], global: &str) -> Option<Vec<StructRead>> {
    let (g, var) = module
        .global_variables
        .iter()
        .find(|(_, v)| v.name.as_deref() == Some(global))?;
    let naga::TypeInner::Struct { ref members, .. } = module.types[var.ty].inner else {
        return None;
    };
    let ctx = module.to_ctx();
    // A member's part `i`: its offset in the member and its size, when it has parts.
    let part = |ty: naga::Handle<naga::Type>, i: u32| -> Option<(usize, usize)> {
        match module.types[ty].inner {
            naga::TypeInner::Vector { scalar, .. } => Some((i as usize * scalar.width as usize, scalar.width as usize)),
            naga::TypeInner::Matrix { rows, scalar, .. } => {
                let rows = if rows == naga::VectorSize::Tri { 4 } else { rows as usize };
                let stride = rows * scalar.width as usize;
                Some((i as usize * stride, stride))
            }
            naga::TypeInner::Array { stride, .. } => Some((i as usize * stride as usize, stride as usize)),
            naga::TypeInner::Struct { members: ref m, .. } => {
                let m = m.get(i as usize)?;
                Some((m.offset as usize, module.types[m.ty].inner.size(ctx) as usize))
            }
            _ => None,
        }
    };
    // Per member: None not read, Some(None) read whole, Some(Some(parts)) only those parts.
    let mut read: Vec<Option<Option<Vec<u32>>>> = vec![None; members.len()];
    let functions = reached(module, entries)
        .into_iter()
        .map(|h| &module.functions[h])
        .chain(
            module
                .entry_points
                .iter()
                .filter(|e| entries.contains(&e.name.as_str()))
                .map(|e| &e.function),
        );
    for f in functions {
        let is_global = |h: naga::Handle<naga::Expression>| matches!(f.expressions[h], naga::Expression::GlobalVariable(x) if x == g);
        // The member each expression points at, when it is `scene.<member>`.
        let member_of = |h: naga::Handle<naga::Expression>| match f.expressions[h] {
            naga::Expression::AccessIndex { base, index } if is_global(base) => Some(index as usize),
            _ => None,
        };
        let mut passed = false;
        for (_, e) in f.expressions.iter() {
            match *e {
                naga::Expression::Load { pointer } if is_global(pointer) => return None,
                naga::Expression::Access { base, .. } if is_global(base) => return None,
                naga::Expression::AccessIndex { base, index } => {
                    if let Some(m) = member_of(base) {
                        // A part of a member (`scene.frame.x`): that part, unless the member is read whole.
                        if part(members[m].ty, index).is_some() {
                            match &mut read[m] {
                                None => read[m] = Some(Some(vec![index])),
                                Some(Some(parts)) => parts.push(index),
                                Some(None) => {}
                            }
                        } else {
                            read[m] = Some(None);
                        }
                    }
                }
                // The member whole: loaded (`scene.sun.xyz`), or indexed by a value.
                naga::Expression::Load { pointer } => {
                    if let Some(m) = member_of(pointer) {
                        read[m] = Some(None);
                    }
                }
                naga::Expression::Access { base, .. } => {
                    if let Some(m) = member_of(base) {
                        read[m] = Some(None);
                    }
                }
                _ => {}
            }
        }
        // The struct or a member passed on to a function (a pointer argument): can't tell what it reads.
        fn args(block: &naga::Block, f: &mut dyn FnMut(&[naga::Handle<naga::Expression>])) {
            for s in block.iter() {
                match s {
                    naga::Statement::Call { arguments, .. } => f(arguments),
                    naga::Statement::Block(b) => args(b, f),
                    naga::Statement::If { accept, reject, .. } => {
                        args(accept, f);
                        args(reject, f);
                    }
                    naga::Statement::Switch { cases, .. } => cases.iter().for_each(|c| args(&c.body, f)),
                    naga::Statement::Loop { body, continuing, .. } => {
                        args(body, f);
                        args(continuing, f);
                    }
                    _ => {}
                }
            }
        }
        args(&f.body, &mut |a| passed |= a.iter().any(|&h| is_global(h) || member_of(h).is_some()));
        if passed {
            return None;
        }
    }
    let mut out = Vec::new();
    for (m, r) in members.iter().zip(read) {
        let name = m.name.clone().unwrap_or_default();
        let at = m.offset as usize;
        match r {
            None => {}
            Some(None) => out.push((name, None, at..at + module.types[m.ty].inner.size(ctx) as usize)),
            Some(Some(mut parts)) => {
                parts.sort();
                parts.dedup();
                for i in parts {
                    let (o, n) = part(m.ty, i)?;
                    out.push((name.clone(), Some(i), at + o..at + o + n));
                }
            }
        }
    }
    Some(out)
}

/// The globals `entries` use (by name), through every function they call: what else than the scene
/// their result can depend on.
pub fn globals_used(module: &naga::Module, entries: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let functions = reached(module, entries)
        .into_iter()
        .map(|h| &module.functions[h])
        .chain(
            module
                .entry_points
                .iter()
                .filter(|e| entries.contains(&e.name.as_str()))
                .map(|e| &e.function),
        );
    for f in functions {
        for (_, e) in f.expressions.iter() {
            if let naga::Expression::GlobalVariable(g) = *e {
                let name = module.global_variables[g].name.clone().unwrap_or_default();
                if !out.contains(&name) {
                    out.push(name);
                }
            }
        }
    }
    out.sort();
    out
}

/// The functions `entries` reach that load or sample a texture (by name): which pictures their
/// result can depend on.
pub fn texture_readers(module: &naga::Module, entries: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = reached(module, entries)
        .into_iter()
        .map(|h| &module.functions[h])
        .chain(
            module
                .entry_points
                .iter()
                .filter(|e| entries.contains(&e.name.as_str()))
                .map(|e| &e.function),
        )
        .filter(|f| {
            f.expressions
                .iter()
                .any(|(_, e)| matches!(e, naga::Expression::ImageLoad { .. } | naga::Expression::ImageSample { .. }))
        })
        .map(|f| f.name.clone().unwrap_or_default())
        .collect();
    out.sort();
    out
}
