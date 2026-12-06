//! What a pack's look works out once a frame (chiacraft's sky, `fs_frame_look`): a row of a few
//! texels the sky draws before the world, which every shader then reads (`Scene::frame_look`)
//! instead of working the same values out again for every pixel. chiacraft's palette by the hour
//! (sky, sun, fill light) was worked out in up to ten places per pixel, and the Mac's world pass
//! spilled registers (Tester's trace, 11-05: 480 bytes, the pass 77% fragment).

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
}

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

    /// Records this frame's pass with the sky's buffers (`objects`, `scene`), drawn with the soft
    /// clouds' entry (`clouds`) when there is one, so the pack can take them into its averages.
    pub fn frame(&mut self, gpu: &mut dyn Backend, objects: BufferId, scene: BufferId, clouds: Option<u32>) {
        self.passes.clear();
        let Some(pipe) = self.pipe else {
            self.scene = [0.0; 4];
            self.parts = 0.0;
            return;
        };
        // The parts first, when the pack has them: the look's pass reads them.
        self.parts = 0.0;
        if let Some(parts_pipe) = self.parts_pipe {
            let (t, index) = *self.parts_target.get_or_insert_with(|| {
                let t = gpu.create_texture(
                    &TextureDesc { width: PART_TEXELS, height: PART_ROWS, mips: 1, format: Format::Rgba16Float, render_target: true },
                    "frame look parts",
                );
                (t, gpu.texture_index(t))
            });
            self.parts = index as f32 + 1.0;
            self.passes
                .push(Cmd::BeginPass { motion: None, color: Some((Target::Texture(t), Some([0.0; 4]))), depth: None });
            let draw = Cmd::Draw { vertices: 3, instances: 1, first_vertex: 0, first_instance: clouds.unwrap_or(0) };
            if crate::settings::gpu_probes() {
                // With `core:gpu_probes` (12-05): each kind of part its own pass and time, scissored to
                // its rows (`fs_frame_look_parts`: the air's march 4-6, the clouds 1, the fog 2-3).
                for (i, (y, h, name)) in [(4, 3, "flp_air"), (1, 1, "flp_clouds"), (2, 2, "flp_fog")]
                    .into_iter()
                    .enumerate()
                {
                    if i > 0 {
                        self.passes
                            .push(Cmd::BeginPass { motion: None, color: Some((Target::Texture(t), None)), depth: None });
                    }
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
                self.passes.pipeline(parts_pipe);
                self.passes.bind(bind::sky::OBJECTS, objects);
                self.passes.bind(bind::sky::SCENE, scene);
                self.passes.push(draw);
                self.passes.push(Cmd::EndPass);
            }
            crate::diag::probe(&mut self.passes, "fl_parts");
        }
        let (t, index) = *self.target.get_or_insert_with(|| {
            let t = gpu.create_texture(
                &TextureDesc { width: TEXELS, height: ROWS, mips: 1, format: Format::Rgba16Float, render_target: true },
                "frame look",
            );
            (t, gpu.texture_index(t))
        });
        self.scene = [index as f32 + 1.0, 0.0, if clouds.is_some() { 1.0 } else { 0.0 }, 0.0];
        // With `core:gpu_probes` the first row (the palette) and the sky's view below it are drawn
        // as two passes, so each has its own time (`fl_row0`, then the app's `frame_look`).
        let split = crate::settings::gpu_probes();
        let draw = Cmd::Draw { vertices: 3, instances: 1, first_vertex: 0, first_instance: clouds.unwrap_or(0) };
        self.passes
            .push(Cmd::BeginPass { motion: None, color: Some((Target::Texture(t), Some([0.0; 4]))), depth: None });
        self.passes.pipeline(pipe);
        self.passes.bind(bind::sky::OBJECTS, objects);
        self.passes.bind(bind::sky::SCENE, scene);
        if split {
            // Each group of the palette's texels its own pass and time (12-05; `fs_frame_look`'s
            // cases: 0-3 the palette, 4 the land's sky light, 5 the sky straight down, 6-9 debug
            // views, 10-11 the averages kept), then `fl_row0` the rest of the row.
            for (i, (x, w, name)) in [(0, 4, "flr_0_3"), (4, 1, "flr_4"), (5, 1, "flr_5"), (6, 4, "flr_6_9"), (10, 2, "flr_10_11")]
                .into_iter()
                .enumerate()
            {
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
        if split {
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
}
