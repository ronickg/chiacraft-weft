//! A pack's screen-space shade worked out before the world (chiacraft's sky, Bliss's SSAO): at half
//! the world's size each way, `fs_screen_shade` over last frame's solid world (`Scene::behind`,
//! seen through last frame's camera, `taa_prev_inv`), then `fs_screen_shade_blur`, a filter that
//! keeps to each surface by depth. The world's surfaces then read the filtered image where they
//! stood last frame (`Scene::screen_shade`), as Bliss's lighting reads its SSAO after its own
//! half-size pass and denoiser; worked out per pixel as it was lit, with no filter before the
//! lighting's steep curve, it left a fine weave on the forest floor (Look, lksp_ssao1-6, 11-26).
//!
//! Both passes are drawn with the sky's `vs_clouds`, like the mist's volume (`froxels`).

use weft_render::*;

use crate::gpu_layout::bind;

struct Targets {
    /// Each half-size pixel's shade and depth, then the same filtered.
    raw: TextureId,
    filtered: TextureId,
    index: [u32; 2],
    size: (u32, u32),
}

#[derive(Default)]
pub struct ScreenShade {
    /// The shade and filter pipelines, when the pack's sky has both entries.
    pipes: Option<(PipelineId, PipelineId)>,
    targets: Option<Targets>,
    /// What the scene gets this frame (`Scene::screen_shade`): x the filtered image's bindless
    /// index + 1 (0: none), y the raw one's index, zw its size.
    pub scene: [f32; 4],
    /// The two passes, for the app to run before the world.
    pub passes: CommandList,
}

impl ScreenShade {
    /// The pipelines from the sky's `shader` anew (a reload), none if the pack has no such shade.
    pub fn set_shader(&mut self, gpu: &mut dyn Backend, shader: &Shader) {
        if let Some((a, b)) = self.pipes.take() {
            gpu.destroy_pipeline(a);
            gpu.destroy_pipeline(b);
        }
        let has = |name: &str| shader.module.entry_points.iter().any(|e| e.name == name);
        if !has("fs_screen_shade") || !has("fs_screen_shade_blur") {
            return;
        }
        let mut pipe = |label, fragment| {
            gpu.create_pipeline(&PipelineDesc {
                label,
                shader,
                vertex: "vs_clouds",
                fragment: Some(fragment),
                color: Some(Format::Rgba16Float),
                depth: None,
                blend: Blend::None,
                cull_back: false,
                topology: Topology::Triangles,
                motion: false,
            })
            .map_err(|e| e.0)
        };
        match (pipe("screen shade", "fs_screen_shade"), pipe("screen shade blur", "fs_screen_shade_blur")) {
            (Ok(a), Ok(b)) => self.pipes = Some((a, b)),
            (a, b) => {
                for p in [a.as_ref().ok(), b.as_ref().ok()].into_iter().flatten() {
                    gpu.destroy_pipeline(*p);
                }
                if let Err(e) = a.and(b) {
                    log::error!("screen shade shader: {e}");
                }
            }
        }
    }

    /// Everything, at shutdown.
    pub fn destroy(&mut self, gpu: &mut dyn Backend) {
        if let Some((a, b)) = self.pipes.take() {
            gpu.destroy_pipeline(a);
            gpu.destroy_pipeline(b);
        }
        if let Some(t) = self.targets.take() {
            gpu.destroy_texture(t.raw);
            gpu.destroy_texture(t.filtered);
        }
    }

    /// Readies this frame for a world `w` × `h` pixels and records its passes with the sky's
    /// buffers (`objects`, `scene`). The pack's entries leave the shade open (1) where its setting
    /// is off or last frame's world is not to hand.
    pub fn frame(&mut self, gpu: &mut dyn Backend, w: u32, h: u32, objects: BufferId, scene: BufferId) {
        self.passes.clear();
        let Some((shade_pipe, blur_pipe)) = self.pipes else {
            self.scene = [0.0; 4];
            return;
        };
        let size = (w.div_ceil(2).max(1), h.div_ceil(2).max(1));
        if self.targets.as_ref().is_none_or(|t| t.size != size) {
            if let Some(old) = self.targets.take() {
                // The GPU frees them once no frame in flight still draws with them.
                gpu.destroy_texture(old.raw);
                gpu.destroy_texture(old.filtered);
            }
            let desc = TextureDesc {
                width: size.0,
                height: size.1,
                mips: 1,
                format: Format::Rgba16Float,
                render_target: true,
            };
            let raw = gpu.create_texture(&desc, "screen shade");
            let filtered = gpu.create_texture(&desc, "screen shade filtered");
            let index = [gpu.texture_index(raw), gpu.texture_index(filtered)];
            self.targets = Some(Targets { raw, filtered, index, size });
        }
        let t = self.targets.as_ref().unwrap();
        self.scene = [t.index[1] as f32 + 1.0, t.index[0] as f32, size.0 as f32, size.1 as f32];
        for (target, pipe) in [(t.raw, shade_pipe), (t.filtered, blur_pipe)] {
            self.passes.push(Cmd::BeginPass {
                motion: None,
                color: Some((Target::Texture(target), Some([1.0, 0.0, 0.0, 1.0]))),
                depth: None,
            });
            self.passes.pipeline(pipe);
            self.passes.bind(bind::sky::OBJECTS, objects);
            self.passes.bind(bind::sky::SCENE, scene);
            self.passes
                .push(Cmd::Draw { vertices: 3, instances: 1, first_vertex: 0, first_instance: 0 });
            self.passes.push(Cmd::EndPass);
        }
    }
}
