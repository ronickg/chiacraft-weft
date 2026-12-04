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
//!
//! A redraw costing more than `MID_PART_SECS` of the frame thread is drawn into a second map a
//! share a frame (`WorldRenderer::draw_shadow`'s `part`), as the far map's is (act-cost, 12-03: at
//! view 64 its whole redraws, every 32 blocks flown and every few frames while terrain streams in,
//! owned 9 ms of p95); the world samples the map it has, with the light that one was drawn with,
//! until the last share swaps them.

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
/// A redraw over this much of the frame thread goes over several frames, about this much each.
pub const MID_PART_SECS: f32 = 0.004;
pub const MID_PARTS_MAX: u32 = 8;

/// A map being drawn a share a frame: its light about its anchor, the anchor, and the share.
#[derive(Clone, Copy)]
struct Pending {
    anchored: Mat4,
    anchor: DVec3,
    part: u32,
    parts: u32,
    /// What its shares so far took the frame thread (seconds).
    cost: f32,
}

/// This frame's share to draw (`Client::render_mid_shadows`): into `target`, with the light about
/// its anchor `anchored` at `anchor`, share `part` of `parts` (cleared on the first).
#[derive(Clone, Copy)]
pub struct MidJob {
    pub target: TextureId,
    pub anchored: Mat4,
    pub anchor: DVec3,
    pub part: u32,
    pub parts: u32,
}

#[derive(Default)]
pub struct ShadowMid {
    /// The map the world samples, and its bindless index.
    pub map: Option<TextureId>,
    pub index: u32,
    /// Its size in texels as made.
    pub size: u32,
    /// The light seen from the camera the world samples `map` with, and whether it holds this
    /// frame's (`scene.shadow_mid.z`).
    pub light: Option<Mat4>,
    /// What the latest redraw was planned for (the light about its anchor and the terrain epoch).
    drawn: Option<([f32; 16], u64)>,
    age: u32,
    /// The light about its anchor and the anchor `map` was drawn with.
    front: Option<(Mat4, DVec3)>,
    /// The second map a redraw over several frames goes into, and its index.
    back: Option<(TextureId, u32)>,
    pending: Option<Pending>,
    /// What the last whole redraw took the frame thread (seconds), for the next one's shares.
    last_cost: f32,
    /// This frame's share, taken by `Client::render_mid_shadows`.
    pub job: Option<MidJob>,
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
        if let Some((t, _)) = self.back.take() {
            gpu.destroy_texture(t);
        }
        self.drawn = None;
        self.light = None;
        self.front = None;
        self.pending = None;
        self.job = None;
    }

    pub fn destroy(&mut self, gpu: &mut dyn Backend) {
        self.drop_map(gpu);
        for b in self.bufs.drain(..) {
            gpu.destroy_buffer(b);
        }
    }

    /// This frame's light (`dir`, the far map's settled steps), about the camera at `cam`; the map
    /// made when on, freed when off; this frame's share of a redraw, if one is due or under way
    /// (`terrain_epoch` the world renderer's). `light_box` the engine's (whole texels across the
    /// light).
    pub fn prepare(
        &mut self,
        gpu: &mut dyn Backend,
        dir: Vec3,
        cam: DVec3,
        terrain_epoch: u64,
        light_box: impl Fn(Vec3, DVec3, f32, f32, u32) -> Mat4,
    ) {
        self.light = None;
        self.job = None;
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
        let anchored = light_box(dir, anchor, MID_REACH, MID_DEPTH, size);
        self.plan(gpu, anchored, anchor, terrain_epoch);
        let (held, at) = self.front.unwrap_or((anchored, anchor));
        self.light = Some(held * Mat4::from_translation((cam - at).as_vec3()));
    }

    /// Whether the map is drawn again (the light about its anchor moved, or terrain changed some
    /// frames ago), and this frame's share of it: whole the first time or when it is cheap, else
    /// into the second map a share a frame, the maps swapping the frame its last share is drawn
    /// (the shadow passes come before the world's).
    fn plan(&mut self, gpu: &mut dyn Backend, anchored: Mat4, anchor: DVec3, terrain_epoch: u64) {
        let Some(front) = self.map else { return };
        if self.pending.is_none() {
            self.age = self.age.saturating_add(1);
            let drawn = (anchored.to_cols_array(), terrain_epoch);
            let light_moved = self.drawn.is_none_or(|d| d.0 != drawn.0);
            let terrain_moved = self.drawn.is_some_and(|d| d.1 != drawn.1);
            if !light_moved && (!terrain_moved || self.age < MID_TERRAIN_WAIT) {
                return;
            }
            self.drawn = Some(drawn);
            self.age = 0;
            let parts = match (self.front, self.last_cost) {
                (Some(_), cost) => ((cost / MID_PART_SECS).ceil() as u32).clamp(1, MID_PARTS_MAX),
                (None, _) => 1,
            };
            self.pending = Some(Pending { anchored, anchor, part: 0, parts, cost: 0.0 });
        }
        let p = self.pending.expect("planned above");
        let target = if p.parts == 1 {
            // Whole, into the map the world samples: drawn before the world's pass, so this
            // frame already samples it with this light.
            self.front = Some((p.anchored, p.anchor));
            front
        } else {
            let size = self.size;
            self.back
                .get_or_insert_with(|| {
                    let t = gpu.create_texture(
                        &weft_render::TextureDesc {
                            width: size,
                            height: size,
                            mips: 1,
                            format: weft_render::Format::Depth32,
                            render_target: true,
                        },
                        "mid shadow map (drawn over frames)",
                    );
                    (t, gpu.texture_index(t))
                })
                .0
        };
        self.job = Some(MidJob { target, anchored: p.anchored, anchor: p.anchor, part: p.part, parts: p.parts });
    }

    /// This frame's share was drawn, taking `secs` of the frame thread. After the last share of a
    /// redraw over frames the maps swap, with their lights, for the next frame's world (its scene
    /// was written before the share).
    pub fn share_drawn(&mut self, secs: f32) {
        let Some(p) = self.pending.as_mut() else { return };
        p.cost += secs;
        p.part += 1;
        if p.part < p.parts {
            return;
        }
        let p = self.pending.take().expect("checked above");
        self.last_cost = p.cost;
        if p.parts > 1 {
            if let (Some(front), Some((b, bi))) = (self.map, self.back.take()) {
                self.back = Some((front, self.index));
                (self.map, self.index) = (Some(b), bi);
                self.front = Some((p.anchored, p.anchor));
            }
        }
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
