//! chiacraft (shadow-mid, 12-03): a third sun-shadow cascade between the near map and the far one.
//!
//! The near map (Bliss's bent 128 blocks) ends where the forest floor a few hundred blocks off
//! begins; past it the pack read the far map, whose texel at its 2000 blocks is a block wide: its
//! edges came out a block soft, smeared light streaks under the crowns (hv1202 r16). This map
//! covers `MID_REACH` blocks to each side at `core:shadow_mid_size` texels (2048: 0.39 blocks a
//! texel; 4096: 0.2), cubes only (they reach farther than it), and is kept between frames as the
//! far map is: anchored to a place snapped to `MID_ANCHOR` blocks and moved across the light in
//! whole texels (`light_box`), so walking never moves its texels in the world and it is drawn
//! again only when the anchor or the sun's step moves, or terrain changed (after a few frames).
//! On by default (Ronald, 12-03: "On at 2048"; off on a phone). `core:shadow_mid` 0: no map, nothing drawn,
//! the pack reads the far map as before.

use glam::{DVec3, Mat4, Vec3};
use weft_render::{Backend, BufferId, TextureId};

/// Blocks to each side.
pub const MID_REACH: f32 = 400.0;
/// Its depth along the light (blocks): the far map's 1200 for 400.
pub const MID_DEPTH: f32 = 1200.0;
/// Its anchor snaps to this many blocks (as the far map's): 400 to each side cover the camera
/// wherever it stands in the cell.
pub const MID_ANCHOR: f64 = 32.0;
/// Frames terrain that changed waits before the map is drawn again (as the far map's).
pub const MID_TERRAIN_WAIT: u32 = 10;
/// `draw_shadow`'s cascade slot for its buffers (0 near, 1 far, 2 the near tint).
pub const MID_CASCADE: usize = 3;

#[derive(Default)]
pub struct ShadowMid {
    pub map: Option<TextureId>,
    pub index: u32,
    /// Its size in texels as made.
    pub size: u32,
    /// The light seen from the camera, and whether it holds this frame's (`scene.shadow_mid.z`).
    pub light: Option<Mat4>,
    /// The light about its anchor; what the map holds (that light and the terrain epoch).
    anchored: Mat4,
    drawn: Option<([f32; 16], u64)>,
    age: u32,
    pub bufs: Vec<BufferId>,
}

fn setting(name: &str, default: f64) -> f64 {
    crate::config::by_name(name).map_or(default, crate::config::get)
}

impl ShadowMid {
    pub fn on() -> bool {
        setting("core:shadow_mid", 1.0) > 0.5
    }

    fn wanted_size() -> u32 {
        match setting("core:shadow_mid_size", 2048.0) as u32 {
            0..=1535 => 1024,
            1536..=3071 => 2048,
            _ => 4096,
        }
    }

    /// Frees the map (off, or a new size).
    pub fn drop_map(&mut self, gpu: &mut dyn Backend) {
        if let Some(t) = self.map.take() {
            gpu.destroy_texture(t);
        }
        self.drawn = None;
        self.light = None;
    }

    pub fn destroy(&mut self, gpu: &mut dyn Backend) {
        self.drop_map(gpu);
        for b in self.bufs.drain(..) {
            gpu.destroy_buffer(b);
        }
    }

    /// This frame's light (`dir`, the far map's settled steps), about the camera at `cam`; the map
    /// made when on, freed when off. `light_box` the engine's (whole texels across the light).
    pub fn prepare(
        &mut self,
        gpu: &mut dyn Backend,
        dir: Vec3,
        cam: DVec3,
        light_box: impl Fn(Vec3, DVec3, f32, f32, u32) -> Mat4,
    ) {
        self.light = None;
        if !Self::on() {
            self.drop_map(gpu);
            return;
        }
        let size = Self::wanted_size();
        if size != self.size {
            self.drop_map(gpu);
            self.size = size;
        }
        if self.map.is_none() {
            let t = gpu.create_texture(
                &weft_render::TextureDesc { width: size, height: size, mips: 1, format: weft_render::Format::Depth32, render_target: true },
                "mid shadow map",
            );
            self.index = gpu.texture_index(t);
            self.map = Some(t);
            self.drawn = None;
        }
        let anchor = ((cam / MID_ANCHOR).floor() + 0.5) * MID_ANCHOR;
        self.anchored = light_box(dir, anchor, MID_REACH, MID_DEPTH, size);
        self.light = Some(self.anchored * Mat4::from_translation((cam - anchor).as_vec3()));
    }

    /// Whether the map must be drawn this frame (light about its anchor moved, or terrain changed
    /// some frames ago); marks it drawn when so.
    pub fn needs_draw(&mut self, terrain_epoch: u64) -> bool {
        self.age = self.age.saturating_add(1);
        let drawn = (self.anchored.to_cols_array(), terrain_epoch);
        let light_moved = self.drawn.is_none_or(|d| d.0 != drawn.0);
        let terrain_moved = self.drawn.is_some_and(|d| d.1 != drawn.1);
        if !light_moved && (!terrain_moved || self.age < MID_TERRAIN_WAIT) {
            return false;
        }
        self.drawn = Some(drawn);
        self.age = 0;
        true
    }

    /// `scene.shadow_mid`: x its bindless index, y its size, z 1 when it holds shadows, w the
    /// blocks a texel covers; zeros when off (the pack then reads the far map as before).
    pub fn scene_info(&self) -> [f32; 4] {
        match (self.map, self.light) {
            (Some(_), Some(_)) => [self.index as f32, self.size as f32, 1.0, 2.0 * MID_REACH / self.size as f32],
            _ => [0.0; 4],
        }
    }

    pub fn scene_light(&self) -> [[f32; 4]; 4] {
        self.light.unwrap_or(Mat4::IDENTITY).to_cols_array_2d()
    }
}
