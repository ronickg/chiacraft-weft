//! A pack's sky and clouds over every direction, drawn once a frame before the world (chiacraft's
//! Bliss path, as Bliss's sky map, method only): `fs_sky_map` into a small panorama (256 × 128,
//! longitude across, the zenith at the top), which what mirrors the sky reads where the screen
//! does not show it (water and glass, the screen's reflections, `post/reflect.wgsl`): off-screen
//! reflections had no clouds (gap table #16, 11-26).
//!
//! Drawn with the sky's `vs_clouds`, like the screen shade (`screen_shade`).

use weft_render::*;

use crate::gpu_layout::bind;

const SIZE: (u32, u32) = (256, 128);

#[derive(Default)]
pub struct SkyMap {
    /// The pipeline, when the pack's sky has `fs_sky_map`.
    pipe: Option<PipelineId>,
    target: Option<(TextureId, u32)>,
    /// What the scene gets this frame (`Scene::sky_map`): x the panorama's bindless index + 1
    /// (0: none), zw its size.
    pub scene: [f32; 4],
    /// The pass, for the app to run before the world.
    pub passes: CommandList,
}

impl SkyMap {
    /// The pipeline from the sky's `shader` anew (a reload), none if the pack draws no sky map.
    pub fn set_shader(&mut self, gpu: &mut dyn Backend, shader: &Shader) {
        if let Some(p) = self.pipe.take() {
            gpu.destroy_pipeline(p);
        }
        if !shader
            .module
            .entry_points
            .iter()
            .any(|e| e.name == "fs_sky_map")
        {
            return;
        }
        match gpu.create_pipeline(&PipelineDesc {
            label: "sky map",
            shader,
            vertex: "vs_clouds",
            fragment: Some("fs_sky_map"),
            color: Some(Format::Rgba16Float),
            depth: None,
            blend: Blend::None,
            cull_back: false,
            topology: Topology::Triangles,
            motion: false,
        }) {
            Ok(p) => self.pipe = Some(p),
            Err(e) => log::error!("sky map shader: {}", e.0),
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

    /// Records this frame's pass with the sky's buffers (`objects`, `scene`).
    pub fn frame(&mut self, gpu: &mut dyn Backend, objects: BufferId, scene: BufferId) {
        self.passes.clear();
        let Some(pipe) = self.pipe else {
            self.scene = [0.0; 4];
            return;
        };
        let (target, index) = *self.target.get_or_insert_with(|| {
            let t = gpu.create_texture(
                &TextureDesc { width: SIZE.0, height: SIZE.1, mips: 1, format: Format::Rgba16Float, render_target: true },
                "sky map",
            );
            (t, gpu.texture_index(t))
        });
        self.scene = [index as f32 + 1.0, 0.0, SIZE.0 as f32, SIZE.1 as f32];
        self.passes
            .push(Cmd::BeginPass { motion: None, color: Some((Target::Texture(target), Some([0.0, 0.0, 0.0, 1.0]))), depth: None });
        self.passes.pipeline(pipe);
        self.passes.bind(bind::sky::OBJECTS, objects);
        self.passes.bind(bind::sky::SCENE, scene);
        self.passes
            .push(Cmd::Draw { vertices: 3, instances: 1, first_vertex: 0, first_instance: 0 });
        self.passes.push(Cmd::EndPass);
    }
}
