//! The soft clouds' cover over the land, from above (chiacraft's sky, cloud-cost 12-05): each cumulus
//! layer's 2D cover around the eye, which the pack's sky fills once a frame (`fs_cloud_cover`, drawn
//! with the clouds' own sky entry, so it reads their wind) before anything that traces the clouds.
//! The trace, the sky map, the frame look and the shadow map then read one bilinear tap per cover
//! instead of working out each layer's value noise again at every step and its light taps (five a
//! step), and the same noise past the map's edge (`Scene::upscale.y`).

use weft_render::*;

use crate::gpu_layout::bind;

/// Texels each way.
pub const SIZE: u32 = 1024;

#[derive(Default)]
pub struct CloudCover {
    pipe: Option<PipelineId>,
    target: Option<(TextureId, u32)>,
    /// The map's bindless index + 1 this frame (`Scene::upscale.y`; 0: none).
    pub index: f32,
    /// Its pass, for the app to run before anything that reads it.
    pub passes: CommandList,
}

impl CloudCover {
    /// The pipeline from the sky's `shader` anew (a reload), none if the pack has no cloud cover.
    pub fn set_shader(&mut self, gpu: &mut dyn Backend, shader: &Shader) {
        if let Some(p) = self.pipe.take() {
            gpu.destroy_pipeline(p);
        }
        if !shader
            .module
            .entry_points
            .iter()
            .any(|e| e.name == "fs_cloud_cover")
        {
            return;
        }
        match gpu.create_pipeline(&super::sky::half_float_pass("cloud cover", shader, "fs_cloud_cover")) {
            Ok(p) => self.pipe = Some(p),
            Err(e) => log::error!("cloud cover shader: {}", e.0),
        }
    }

    /// Everything, at shutdown.
    pub fn destroy(&mut self, gpu: &mut dyn Backend) {
        if let Some(p) = self.pipe.take() {
            gpu.destroy_pipeline(p);
        }
        if let Some((t, _)) = self.target.take() {
            gpu.destroy_texture(t);
        }
    }

    /// Records this frame's pass with the sky's buffers (`objects`, `scene`) and the soft clouds'
    /// entry (`clouds`, none without them).
    pub fn frame(&mut self, gpu: &mut dyn Backend, objects: BufferId, scene: BufferId, clouds: Option<u32>) {
        self.passes.clear();
        let (Some(pipe), Some(clouds)) = (self.pipe, clouds) else {
            self.index = 0.0;
            return;
        };
        let (t, index) = *self.target.get_or_insert_with(|| {
            let t = gpu.create_texture(
                &TextureDesc { width: SIZE, height: SIZE, mips: 1, format: Format::Rgba16Float, render_target: true },
                "cloud cover",
            );
            (t, gpu.texture_index(t))
        });
        self.index = index as f32 + 1.0;
        self.passes
            .push(Cmd::BeginPass { motion: None, color: Some((Target::Texture(t), Some([0.0; 4]))), depth: None });
        self.passes.pipeline(pipe);
        self.passes.bind(bind::sky::OBJECTS, objects);
        self.passes.bind(bind::sky::SCENE, scene);
        self.passes
            .push(Cmd::Draw { vertices: 3, instances: 1, first_vertex: 0, first_instance: clouds });
        self.passes.push(Cmd::EndPass);
    }
}
