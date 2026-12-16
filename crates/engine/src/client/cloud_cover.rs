//! The soft clouds' cover over the land, from above (chiacraft's sky, cloud-cost 12-05): each cumulus
//! layer's 2D cover around the eye, which the pack's sky fills once a frame (`fs_cloud_cover`, drawn
//! with the clouds' own sky entry, so it reads their wind) before anything that traces the clouds.
//! The trace, the sky map, the frame look and the shadow map then read one bilinear tap per cover
//! instead of working out each layer's value noise again at every step and its light taps (five a
//! step), and the same noise past the map's edge (`Scene::upscale.y`).

use weft_render::*;

use crate::gpu_layout::bind;

/// Texels each way.
pub const SIZE: u32 = 512;

#[derive(Default)]
pub struct CloudCover {
    cover: CloudField,
    light: CloudField,
    pub passes: CommandList,
}

impl CloudCover {
    pub fn set_shader(&mut self, gpu: &mut dyn Backend, shader: &Shader) {
        self.cover.set_shader(gpu, shader, "fs_cloud_cover");
        self.light.set_shader(gpu, shader, "fs_cloud_light_volume");
    }

    pub fn destroy(&mut self, gpu: &mut dyn Backend) {
        self.light.destroy(gpu);
        self.cover.destroy(gpu);
    }

    pub fn indices(&self) -> [f32; 2] {
        [self.cover.index, self.light.index]
    }

    pub fn frame(&mut self, gpu: &mut dyn Backend, objects: BufferId, scene: BufferId, clouds: Option<u32>, eye_y: f32, rain: f32) {
        self.passes.clear();
        self.cover.record(gpu, &mut self.passes, objects, scene, clouds);
        // The pack reuses the light volume with wider spacing below the deck
        // in rain. Keep dry ground free of this pass. Match bc_light_strength's fades.
        let deck = (190.0..410.0).contains(&eye_y);
        let storm = rain > 0.35 && (-64.0..210.0).contains(&eye_y);
        let light = clouds.filter(|_| (deck || storm) && self.cover.index > 0.0);
        self.light.record(gpu, &mut self.passes, objects, scene, light);
    }
}

#[derive(Default)]
struct CloudField {
    pipe: Option<PipelineId>,
    target: Option<(TextureId, u32)>,
    index: f32,
}

impl CloudField {
    fn set_shader(&mut self, gpu: &mut dyn Backend, shader: &Shader, entry: &'static str) {
        if let Some(p) = self.pipe.take() {
            gpu.destroy_pipeline(p);
        }
        if !shader.module.entry_points.iter().any(|e| e.name == entry) {
            return;
        }
        match gpu.create_pipeline(&super::sky::half_float_pass(entry, shader, entry)) {
            Ok(p) => self.pipe = Some(p),
            Err(e) => log::error!("{entry} shader: {}", e.0),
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

    fn record(&mut self, gpu: &mut dyn Backend, passes: &mut CommandList, objects: BufferId, scene: BufferId, clouds: Option<u32>) {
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
        passes
            .push(Cmd::BeginPass { motion: None, color: Some((Target::Texture(t), Some([0.0; 4]))), depth: None });
        passes.pipeline(pipe);
        passes.bind(bind::sky::OBJECTS, objects);
        passes.bind(bind::sky::SCENE, scene);
        passes
            .push(Cmd::Draw { vertices: 3, instances: 1, first_vertex: 0, first_instance: clouds });
        passes.push(Cmd::EndPass);
    }
}
