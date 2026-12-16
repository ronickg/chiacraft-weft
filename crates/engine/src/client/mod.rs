mod acoustics;
pub mod camera;
pub mod cloud_cover;
pub mod cloud_shadow;
pub mod ctm;
pub mod cube_times;
pub mod data_textures;
pub mod entity_render;
pub mod environment;
pub mod far_table;
pub mod flames;
pub mod frame_look;
pub mod froxels;
pub mod gizmo;
pub mod glow;
pub mod ground_map;
mod lightning;
pub mod lod;
pub mod looks;
pub mod mesher;
pub mod models;
pub mod modui;
pub mod particles;
pub mod phase_b;
mod radiance;
mod receive;
pub mod screen_shade;
pub mod sky;
pub mod sky_map;
pub mod soft_clouds;
pub mod stack_look;
mod streaming;
mod structure_effects;
pub mod terrain;
pub mod terrain_gpu;
pub mod textures;
pub(crate) mod wake;
pub mod weather;
pub mod wires;
pub mod world;
pub mod world_render;

use std::time::Instant;

use crate::gpu_layout::Scene;
use glam::{DVec3, IVec3, Vec2, Vec3};
use rustc_hash::{FxHashMap, FxHashSet};
use weft_abi::{ItemStack, block_flags as bf, entry_kind as ek};
use weft_render::{Backend, BufferId, CommandList, FrameInfo};

use crate::content::content;
use crate::input::Input;
use crate::net::{self, ClientConn, ToClient, ToServer};
use crate::physics::{self, Hit};
use crate::ui::text::{Arg, Msg};
use crate::world::{GameMode, Pose};
use entity_render::EntityRenderer;
use textures::GameTextures;
use world::ClientWorld;
use world_render::{Camera, WorldRenderer};

/// The snow line when there is none (`snow_line`): blocks above the sea, over any mountain.
const SNOW_LINE_NONE: f32 = 400.0;

pub struct LocalPlayer {
    pub pos: DVec3,
    pub vel: DVec3,
    /// Position at the previous physics tick.
    pub prev: DVec3,
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
    /// Touched the ground at any physics step since the last move sent: a quick re-jump can
    /// leave the ground before the next send, and the server would add up the falls.
    pub landed: bool,
    /// Jumped at any physics step since the last move sent.
    pub jumped: bool,
    pub flying: bool,
    /// Spectator: moves through blocks.
    pub noclip: bool,
    /// Flying speed multiplier, changed with the scroll wheel in spectator mode.
    pub fly_speed: f32,
    pub in_liquid: bool,
    /// On a ladder.
    pub climbing: bool,
    /// Physics steps until the next jump while the key stays held (vanilla's 10 ticks), so a
    /// two-block gap cannot be used to bounce at full speed.
    pub jump_cooldown: u32,
    /// Smoothed eye height (lower while sneaking) and field of view multiplier (wider while
    /// sprinting or flying).
    pub eye: f64,
    pub fov_mul: f32,
    /// The `fov` attribute (a bow drawn), eased the same way.
    pub zoom: f32,
    /// Lower box and eyes. Stays on under a low ceiling until there is room for more.
    pub pose: Pose,
    /// A pose a mod holds it in, where it fits, and with a facing it stays put that way (a bed).
    pub forced: Option<(Pose, Option<f32>)>,
    /// Actually sprinting, after the conditions: moving forward, not sneaking, not wading.
    pub sprinting: bool,
    /// Holding the use button on an item that takes time.
    pub using: bool,
    /// By liquid: whether sprinting swims in it (`comp::SWIMS_IN` of its kind and what it wears).
    pub swims_in: Vec<bool>,
    pub can_sprint: bool,
    /// The solid body it rides.
    pub support: Option<u64>,
    /// Its box standing (width, height, eye): the player kind's, or what a mod gave it.
    pub size: weft_abi::EntitySize,
    /// Riding a body: its id and the position relative to it at the previous and the last
    /// step. Drawn on the body as shown, so a rider and its deck never drift apart.
    pub riding: Option<(u64, DVec3, DVec3)>,
    /// Walking speed and jump multipliers, and what the rest of its attributes say of how it
    /// moves, from the server.
    pub speed_mul: f64,
    pub jump_mul: f64,
    pub moves: physics::Moves,
    /// Blocks a second it climbs walls (`attribute::WALL_CLIMB_SPEED`) and its glider's air
    /// (`GLIDE_SPEED` over 0 glides), from the server, per tick.
    pub climb: f64,
    pub glide: physics::Glide,
    /// Held on to a wall at the last step, gliding at the last step: the poses for them.
    pub on_wall: bool,
    pub gliding: bool,
    /// The rope it hangs on (`attribute::ROPE_LENGTH`), how much of it is let out now (pulled in
    /// with jump, let out with sneak), the anchor that length is for, and hanging off the ground on
    /// it at the last step.
    pub rope: Option<physics::Rope>,
    pub rope_len: f64,
    pub rope_for: Option<DVec3>,
    pub on_rope: bool,
}

pub struct ClientEntity {
    pub kind: u32,
    pub hidden_mode: bool,
    helm: Option<IVec3>,
    /// What it rides and in which seat: it is drawn there.
    pub vehicle: Option<(u64, u8)>,
    pub pos: DVec3,
    pub target: DVec3,
    pub yaw: f32,
    pub target_yaw: f32,
    pub pitch: f32,
    pub target_pitch: f32,
    pub item: ItemStack,
    pub health: f32,
    pub hurt: f32,
    pub worn: Vec<ItemStack>,
    /// What it wears drawn by its own looks (`abi::comp::WORN_LOOK`), in `worn`'s order; empty
    /// for an item's own texture.
    pub worn_looks: Vec<String>,
    pub held: ItemStack,
    /// That stack's own look (`abi::comp::LOOK`).
    pub held_look: Option<String>,
    pub off_held: ItemStack,
    /// Into using what it holds, 0..1 (seconds for what is used until let go, `endless_use`),
    /// and whether with the other hand.
    pub using: Option<(f32, bool)>,
    /// Ticks using it takes.
    pub use_ticks: f32,
    /// A projectile stuck in an entity (`Client::hold_stuck`).
    pub stuck: Option<Stuck>,
    /// How far into sneaking, 0..1: the pose fades in and out.
    pub crouched: f32,
    /// Actions a mod has play as another for now: which, as what.
    pub swaps: Vec<(String, String)>,
    /// Its swing is the other hand's.
    pub swing_off: bool,
    /// Accumulated walk distance and current swing amplitude, for limb animation.
    pub walk: f32,
    /// Blocks actually walked, which limbs at full swing fall behind of.
    pub walked: f32,
    pub swing: f32,
    pub age: f32,
    pub burning: bool,
    /// Seconds since it died: it falls over and turns red, then disappears in a puff.
    pub dying: Option<f32>,
    /// Walk distance at which its next step sounds.
    pub next_step: f32,
    /// Seconds until what it mines knocks again.
    pub knock: f32,
    /// Action the server started: name, age it started at, looping.
    pub action: Option<(String, f32, bool)>,
    /// How a player holds itself: its box and how the model stands.
    pub pose: Pose,
    pub sprinting: bool,
    /// Where the body faces as drawn, easing to `body_target`: where it faces by the server's
    /// ticks (`physics::turn_body`), as the server has it.
    pub body_yaw: f32,
    pub body_target: f32,
    /// Its clocks in the server's ticks (`Client::anim_tick`), so every client poses it alike:
    /// the tick it came, its swing, its use and its death started, and its crouching turned
    /// (tick, how far into the pose then, crouching).
    pub born: f64,
    pub swing_at: Option<f64>,
    pub use_at: f64,
    pub died_at: f64,
    pub crouch_at: (f64, f32, bool),
    /// Its walk distance and limb swing by the server's ticks, which `walk` and `swing` ease to.
    pub walk_target: f32,
    pub swing_target: f32,
    /// Arm swing progress 0..1 while swinging.
    pub arm_swing: Option<f32>,
    /// Every effect on it, its level and the tick it ends (`ClientWorld::ticks`).
    pub effects: Vec<crate::world::OnEffect>,
    /// The items its kind shows (`registry::SHOWN`), 0 empty.
    pub shown: Vec<ItemStack>,
    /// Solid bodies: where the server had them at its last ticks (tick, position), oldest
    /// first; they are shown `INTERP_TICKS` behind the server (`pose`).
    pub track: std::collections::VecDeque<(f64, DVec3, glam::DQuat)>,
    pub target_rotation: glam::DQuat,
    /// A picked up item flying to who took it: where it started, the taker, seconds so far.
    pub pulled: Option<(DVec3, u64, f32)>,
    /// Its own box (width, height, eye) and the kind it looks like, when a mod set them.
    pub size: Option<weft_abi::EntitySize>,
    pub look: Option<u32>,
    /// How big it is against its kind (`Host::set_entity_scale`): model and box.
    pub scale: f32,
    surface_pos: DVec3,
    /// The solid body it stands on (0: the world), and its position relative to that body:
    /// shown and as the server last had it. Riders are drawn where the body is drawn.
    pub frame: u64,
    pub rel: DVec3,
    pub rel_target: Option<DVec3>,
    /// A moving structure's blocks, in its own coordinates (meshed like the world's).
    pub structure: Option<Box<ClientWorld>>,
    /// The world's light on a moving structure, by its cubes, as the server worked it out.
    pub world_light: rustc_hash::FxHashMap<IVec3, u32>,
    /// How a moving structure leans (chiacraft, `ToClient::BodyLean`): only drawn, never
    /// collided with or picked, while it does.
    pub lean: Option<Lean>,
    pub dry_boxes: Vec<(IVec3, IVec3)>,
}

/// A moving structure leaning (chiacraft, a falling tree): turned about `pivot` (its own
/// coordinates) from `from` to `to` over `secs`, `t` of them gone.
#[derive(Clone, Copy, Debug)]
pub struct Lean {
    pub pivot: Vec3,
    pub from: glam::Quat,
    pub to: glam::Quat,
    pub secs: f32,
    pub t: f32,
}

impl Lean {
    /// The rotation shown now.
    pub fn now(&self) -> glam::Quat {
        if self.secs <= 0.0 { self.to } else { self.from.slerp(self.to, (self.t / self.secs).min(1.0)) }
    }
}

/// Where a projectile sits in an entity: in its box turned with its body as the server has it,
/// and on the bone of its model the arrow's line went into as this client shows it.
#[derive(Clone, Copy)]
pub struct Stuck {
    pub host: u64,
    pub at: DVec3,
    pub yaw: f32,
    pub pitch: f32,
    /// The model, its bone, and its place and way in that bone's pixels, looked for once the
    /// host is shown at the tick it went in (`seen_at`): every client finds the same bone.
    pub bone: Option<(u32, usize, glam::Vec3, glam::Vec3)>,
    pub looked: bool,
    pub seen_at: f64,
    /// Its place and way in the host's frame as last placed, and the host then (place, body yaw):
    /// last frame's bones were posed there.
    pub placed: Option<(DVec3, DVec3)>,
    pub last: Option<(DVec3, f32)>,
    /// The server is done with it as its host died: it stays for the host's death animation.
    pub leaving: bool,
}

/// A picked up item reaches the taker's feet in three ticks (vanilla's pickup animation).
const PULL_SECS: f32 = 0.15;
/// chiacraft (pt-resume): blocks from the camera within which posed mobs go into the path tracer's
/// scene: its bounces reach 96 (`pathtrace.wgsl`), its reflections further, mobs past that are specks.
const RT_MOB_REACH: f32 = 128.0;

/// Seconds an entity flashes red after a hit (vanilla's 10 ticks).
const HURT_FLASH: f32 = 0.5;

impl LocalPlayer {
    /// Its box now (crouching lowers it).
    pub fn dims(&self) -> physics::Dims {
        physics::posed(self.size, self.pose)
    }
}

/// One step on a mount: steering it when the seat says so and the kind knows how
/// (`EntityKind::steer`), then sitting where the seat is.
#[allow(clippy::too_many_arguments)]
fn ride_step(
    entities: &FxHashMap<u64, ClientEntity>,
    player: &mut LocalPlayer,
    drive: &mut Drive,
    conn: &mut ClientConn,
    keys: &crate::input::Keys,
    block: &impl physics::Cells,
    gravity: f64,
    bodies: &[physics::Body],
    mount: u64,
    seat: u8,
) -> Option<(DVec3, f32)> {
    let c = content();
    let m = entities.get(&mount)?;
    let k = &c.game.entities[m.kind as usize];
    let steers = k.seats.get(seat as usize).is_some_and(|s| s.steers);
    let mut moved = None;
    if let (true, Some((owner, cb))) = (steers, k.steer) {
        let d = m.dims();
        let mut args = weft_abi::SteerArgs {
            keys: keys.ctx(),
            yaw: player.yaw,
            pitch: player.pitch,
            mount: weft_abi::EntityState {
                kind: m.kind,
                flags: k.flags,
                pos: m.pos.to_array().into(),
                vel: (drive.vel * crate::world::TPS as f64).to_array().into(),
                yaw: m.yaw,
                pitch: m.pitch,
                on_ground: drive.on_ground as u32,
                size: weft_abi::EntitySize { width: d.half_width as f32 * 2.0, height: d.height as f32, eye: d.eye as f32 },
                ..weft_abi::EntityState::DEFAULT
            },
            out: weft_abi::Steer::DEFAULT,
        };
        crate::host::invoke(owner, cb, &mut args);
        let s = args.out;
        let yaw = if s.yaw.is_finite() { s.yaw } else { m.yaw };
        let tick = crate::world::TICK;
        let target = k.speed as f64 * s.speed.max(0.0) as f64 * tick;
        let wish = crate::world::turned(DVec3::new(s.strafe as f64, 0.0, s.forward as f64), yaw);
        let ctl = physics::Control {
            wish,
            // As a mob walks: this much a tick keeps it at its speed on plain ground.
            ground: target * (1.0 - 0.6 * 0.91),
            air: 0.02,
            liquid: physics::SWIM,
            jump: if s.jump > 0.0 { s.jump as f64 * tick } else { 0.0 },
            swim: k.is(crate::tag_bits::entity::SWIMS),
            ..Default::default()
        };
        let flies = s.flies != 0;
        if flies {
            drive.vel.y = s.rise as f64 * tick;
        }
        let frame = physics::Frame {
            half_width: d.half_width,
            height: d.height,
            gravity: if flies || k.is(crate::tag_bits::entity::NO_GRAVITY) { 0.0 } else { physics::gravity_per_tick(gravity) },
            moves: physics::Moves::default(),
        };
        let mut pos = m.pos;
        let r = physics::walk(c, block, bodies, mount, &mut pos, &mut drive.vel, drive.on_ground, &ctl, &frame);
        drive.on_ground = r.on_ground;
        conn.send(ToServer::MountMove { pos, yaw, vel: drive.vel * crate::world::TPS as f64, on_ground: r.on_ground, flies });
        moved = Some((pos, yaw));
    }
    let (pos, yaw) = moved.unwrap_or((m.pos, m.yaw));
    let place = bodies
        .iter()
        .find(|b| b.id == mount)
        .and_then(|b| b.blocks.map(|(_, place)| place));
    // A mount `scale` times its kind's size (chiacraft) has its seats as far out.
    if let Some(at) = physics::seat_at(c, m.kind, pos, yaw, seat, place, m.helm).map(|at| scaled_seat(at, pos, m.scale, m.helm)) {
        (player.pos, player.vel, player.on_ground) = (at, DVec3::ZERO, false);
    }
    moved
}

/// The mount the local player steers, as its client moves it.
#[derive(Default)]
struct Drive {
    /// Blocks per tick.
    vel: DVec3,
    on_ground: bool,
    jump_held: u32,
}

/// A seat at `at` of a mount at `pos`, moved out with the mount's `scale` (chiacraft): a seat on
/// a body's helm stays where it is.
fn scaled_seat(at: DVec3, pos: DVec3, scale: f32, helm: Option<IVec3>) -> DVec3 {
    if helm.is_some() { at } else { pos + (at - pos) * scale as f64 }
}

fn parse_swaps(bytes: &[u8]) -> Vec<(String, String)> {
    String::from_utf8_lossy(bytes)
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

/// A pose comes and goes in about a tenth of a second.
fn fade_pose(now: f32, on: bool, dt: f32) -> f32 {
    (now + if on { dt } else { -dt } / 0.1).clamp(0.0, 1.0)
}

impl ClientEntity {
    pub fn displayed(&self) -> impl Iterator<Item = ItemStack> + '_ {
        [self.held, self.off_held, self.item]
            .into_iter()
            .chain(self.worn.iter().copied())
            .chain(self.shown.iter().copied())
            .filter(|s| !s.is_empty())
    }

    /// The shader effect drawn on it at tick `now`: of several, the latest that `drawn` says has a
    /// shader.
    pub fn shader_effect(&self, now: u64, drawn: impl Fn(u32) -> bool) -> Option<(u32, f32)> {
        self.effects
            .iter()
            .filter(|f| f.until > now && drawn(f.id))
            .last()
            .map(|f| (f.id, 1.0))
    }

    pub fn new(kind: u32, pos: DVec3, yaw: f32, pitch: f32) -> ClientEntity {
        ClientEntity {
            kind,
            hidden_mode: false,
            helm: None,
            pos,
            target: pos,
            yaw,
            target_yaw: yaw,
            body_yaw: yaw,
            body_target: yaw,
            born: 0.0,
            swing_at: None,
            use_at: 0.0,
            died_at: 0.0,
            crouch_at: (0.0, 0.0, false),
            walk_target: 0.0,
            swing_target: 0.0,
            arm_swing: None,
            effects: Vec::new(),
            shown: Vec::new(),
            pitch,
            target_pitch: pitch,
            item: ItemStack::EMPTY,
            // Arrives as a component right after: no hurt flash for the first.
            health: f32::NAN,
            hurt: 0.0,
            worn: Vec::new(),
            worn_looks: Vec::new(),
            held: ItemStack::EMPTY,
            off_held: ItemStack::EMPTY,
            using: None,
            use_ticks: 0.0,
            stuck: None,
            crouched: 0.0,
            swaps: Vec::new(),
            swing_off: false,
            walk: 0.0,
            walked: 0.0,
            swing: 0.0,
            age: 0.0,
            burning: false,
            dying: None,
            vehicle: None,
            next_step: 0.0,
            knock: 0.0,
            action: None,
            pose: Pose::STAND,
            sprinting: false,
            track: Default::default(),
            target_rotation: glam::DQuat::IDENTITY,
            pulled: None,
            size: None,
            look: None,
            surface_pos: pos,
            frame: 0,
            rel: DVec3::ZERO,
            rel_target: None,
            structure: None,
            world_light: Default::default(),
            held_look: None,
            scale: 1.0,
            lean: None,
            dry_boxes: Vec::new(),
        }
    }

    /// Something that can be bumped into or hit, like the server's `Entity::is_body`: what isn't
    /// a thing to hit never gets here, and the dead lie there only to be seen.
    pub fn is_body(&self) -> bool {
        let projectile = content()
            .game
            .entities
            .get(self.kind as usize)
            .is_some_and(|k| k.projectile.is_some());
        self.item.is_empty() && self.dying.is_none() && !projectile
    }

    /// What its kind's client tick gets (`client` filled in by the caller).
    pub fn args(&self, id: u64, dt: f32) -> weft_abi::ClientEntityArgs {
        weft_abi::ClientEntityArgs {
            client: std::ptr::null_mut(),
            entity: id,
            kind: self.kind,
            pos: self.pos.to_array().into(),
            yaw: self.yaw,
            walked: self.walked,
            dying: self.dying.unwrap_or(-1.0),
            age: self.age,
            dt,
        }
    }

    /// Its box, like the server's `Entity::dims`.
    pub fn dims(&self) -> physics::Dims {
        let s = self
            .size
            .unwrap_or(content().game.entities[self.kind as usize].size());
        let k = self.scale;
        physics::posed(weft_abi::EntitySize { width: s.width * k, height: s.height * k, eye: s.eye * k }, self.pose)
    }

    /// How it stands for what hits it (`hitbox`), as drawn.
    pub fn hit_body(&self) -> crate::hitbox::Body {
        crate::hitbox::Body {
            pos: self.pos,
            body_yaw: self.body_yaw,
            yaw: self.yaw,
            pitch: self.pitch,
            posture: self.posture(),
            size: self
                .size
                .unwrap_or(content().game.entities[self.kind as usize].size()),
            scale: self.size.map_or(1.0, |s| {
                (s.height
                    / content().game.entities[self.kind as usize]
                        .size()
                        .height
                        .max(1e-3)) as f64
            }),
        }
    }

    pub fn posture(&self) -> crate::model::Posture {
        crate::model::Posture {
            pose: self.pose,
            riding: self.vehicle.is_some(),
            age: self.age,
            walk: self.walk,
            stride: self.swing,
            crouched: self.crouched,
        }
    }

    /// The kind whose model, texture and animations draw it.
    pub fn look(&self) -> u32 {
        self.look.unwrap_or(self.kind)
    }

    /// Where a solid body was at server tick `tick` (fractional): between the two positions
    /// around it; past the newest one it goes on as it last moved for at most a tick (the
    /// server sends bodies every tick, so a stop shows as two equal positions, no overshoot).
    pub fn pose(&self, tick: f64) -> DVec3 {
        self.place_at(tick).position()
    }

    pub fn place_at(&self, tick: f64) -> physics::Transform {
        use physics::Transform;
        let n = self.track.len();
        let Some(&(last_t, last, rot)) = self.track.back() else {
            return Transform::rotated(self.target, self.target_rotation);
        };
        if tick >= last_t {
            return match n {
                1 => Transform::rotated(last, rot),
                _ => {
                    let (pt, prev, _) = self.track[n - 2];
                    let p = last + (last - prev) / (last_t - pt).max(1.0) * (tick - last_t).min(1.0);
                    Transform::rotated(p, rot)
                }
            };
        }
        let mut before = self.track[0];
        for &(t, p, r) in &self.track {
            if tick < t {
                return if t > before.0 {
                    let time = ((tick - before.0) / (t - before.0)).max(0.0);
                    let rot = if r == before.2 { r } else { before.2.slerp(r, time) };
                    Transform::rotated(before.1.lerp(p, time), rot)
                } else {
                    Transform::rotated(p, r)
                };
            }
            before = (t, p, r);
        }
        Transform::rotated(last, rot)
    }

    /// `pose` for physics, which takes only what the server has said. It runs a step ahead of what
    /// is drawn, past the newest position half the time; going on as last moved from there, it
    /// overshoots every stop, and shoves whoever is next to where the body stops.
    pub fn known(&self, tick: f64) -> physics::Transform {
        self.place_at(self.track.back().map_or(tick, |t| tick.min(t.0)))
    }
}

/// The camera a frame was drawn with, without the jitter (`Client::frame_camera`): what the
/// backend's upscaler is told (`weft_render::UpscaleParams`).
#[derive(Clone, Copy, Debug)]
pub struct FrameCamera {
    /// Camera-relative world to view (the camera at the origin), and view to clip.
    pub view: glam::Mat4,
    pub proj: glam::Mat4,
    /// Takes this frame's camera-relative positions to last frame's clip space (`Scene::taa_prev`).
    pub prev: glam::Mat4,
    /// No last frame to go from.
    pub fresh: bool,
    pub fov_y: f32,
    pub aspect: f32,
}

impl FrameCamera {
    /// `weft_render::UpscaleParams`'s camera part; `Post::apply` fills in the rest.
    pub fn upscale_params(&self) -> weft_render::UpscaleParams {
        let view_proj = self.proj * self.view;
        let clip_to_prev = self.prev * view_proj.inverse();
        let to_world = self.view.inverse();
        let axis = |v: glam::Vec3| {
            to_world
                .transform_vector3(v)
                .normalize_or_zero()
                .extend(0.0)
                .to_array()
        };
        weft_render::UpscaleParams {
            reset: self.fresh as u32,
            fov_y: self.fov_y,
            aspect: self.aspect,
            near: 0.05,
            view_to_clip: self.proj.to_cols_array(),
            clip_to_view: self.proj.inverse().to_cols_array(),
            clip_to_prev_clip: clip_to_prev.to_cols_array(),
            prev_clip_to_clip: clip_to_prev.inverse().to_cols_array(),
            world_to_view: self.view.to_cols_array(),
            view_to_world: to_world.to_cols_array(),
            right: axis(glam::Vec3::X),
            up: axis(glam::Vec3::Y),
            // The camera looks down its -z.
            forward: axis(-glam::Vec3::Z),
            ..Default::default()
        }
    }
}

pub struct ClientMenu {
    pub kind: u32,
    pub window: u32,
    /// The entity it belongs to, 0 for none.
    pub owner: u64,
    /// The block state it was opened on (0: none) and the own name of what it belongs to.
    pub block: u32,
    pub name: String,
    pub slots: Vec<ItemStack>,
    pub cursor: ItemStack,
    pub drag_targets: Vec<crate::net::DragSlot>,
    confirmed_slots: Vec<ItemStack>,
    confirmed_cursor: ItemStack,
    confirmed_targets: Vec<crate::net::DragSlot>,
    prediction_limits: Vec<u32>,
    pending: std::collections::VecDeque<PendingMenuAction>,
    click_sequence: u32,
}

struct PendingMenuAction {
    sequence: u32,
    action: MenuAction,
}

enum MenuAction {
    Click { slot: u32, button: u8, shift: bool },
    Drag { slots: Vec<u32>, button: u8 },
}

impl PendingMenuAction {
    fn message(&self, window: u32) -> ToServer {
        let sequence = self.sequence;
        match &self.action {
            MenuAction::Click { slot, button, shift } => ToServer::Click { window, sequence, slot: *slot, button: *button, shift: *shift },
            MenuAction::Drag { slots, button } => ToServer::Drag { window, sequence, slots: slots.clone(), button: *button },
        }
    }
}

pub struct DragPreview {
    pub cursor: ItemStack,
    pub slots: FxHashMap<u32, ItemStack>,
}

impl ClientMenu {
    fn new(kind: u32, window: u32, owner: u64, block: u32, name: String, slots: Vec<ItemStack>, prediction_limits: Vec<u32>) -> Self {
        Self {
            kind,
            window,
            owner,
            block,
            name,
            confirmed_slots: slots.clone(),
            slots,
            cursor: ItemStack::EMPTY,
            drag_targets: Vec::new(),
            confirmed_cursor: ItemStack::EMPTY,
            confirmed_targets: Vec::new(),
            prediction_limits,
            pending: Default::default(),
            click_sequence: 0,
        }
    }

    fn replay_clicks(&mut self) {
        let c = content();
        self.slots.clone_from(&self.confirmed_slots);
        self.cursor = self.confirmed_cursor;
        self.drag_targets.clone_from(&self.confirmed_targets);
        let def = &c.game.menus[self.kind as usize];
        let grid = if def.on_change.is_none() && def.on_take.is_none() && def.on_tick.is_none() {
            crate::server::menu::grid_of(c, self.kind)
        } else {
            None
        };
        let stack = |slots: &[ItemStack], i: u32| slots.get(i as usize).copied().unwrap_or_default();
        for pending in &self.pending {
            if c.item_fluid.contains_key(&self.cursor.item) {
                break;
            }
            let (slot, button) = match &pending.action {
                MenuAction::Click { slot, button, shift: false } if *button <= 1 || *button == crate::server::menu::PICK_SAME => {
                    (*slot, *button)
                }
                MenuAction::Drag { slots, button } => {
                    if slots
                        .iter()
                        .any(|&s| self.prediction_limits.get(s as usize).copied().unwrap_or(0) == 0)
                    {
                        break;
                    }
                    self.drag_targets = self.predicted_drag_targets(c);
                    let preview = self.drag_preview(*button, slots);
                    self.cursor = preview.cursor;
                    for (slot, stack) in preview.slots {
                        self.slots[slot as usize] = stack;
                    }
                    if let Some(grid) = &grid {
                        self.slots[grid.out as usize] = crate::server::menu::craft_runs(c, grid, |i| stack(&self.slots, i))
                            .map_or(ItemStack::EMPTY, |(r, ..)| r.result());
                    }
                    continue;
                }
                _ => break,
            };
            let at = slot as usize;
            let limit = self.prediction_limits.get(at).copied().unwrap_or(0);
            if button <= 1 && slot == u32::MAX {
                if button == 0 || self.cursor.count <= 1 {
                    self.cursor = ItemStack::EMPTY;
                } else {
                    self.cursor.count -= 1;
                }
                continue;
            }
            if let Some(grid) = grid.as_ref().filter(|g| g.out == slot && button <= 1) {
                use crate::server::menu::{craft_runs, per_run};
                let Some((recipe, cells, _)) = craft_runs(c, grid, |i| stack(&self.slots, i)) else { continue };
                if !recipe.extras.pools.is_empty() {
                    break;
                }
                let result = recipe.result();
                let Some(cursor) = crate::stack::take_result(self.cursor, result, result.count, c.max_stack(&result)) else { continue };
                let ingredients: Option<Vec<_>> = cells
                    .iter()
                    .enumerate()
                    .filter_map(|(i, k)| {
                        k.map(|k| {
                            let i = grid.first as usize + i;
                            let (left, back) = crate::registry::use_ingredient(c, self.slots[i], recipe.uses[k], per_run(recipe, k), 1);
                            if back.is_empty() {
                                Some((i, left))
                            } else if left.is_empty() && c.max_stack(&back) >= back.count {
                                Some((i, back))
                            } else {
                                None
                            }
                        })
                    })
                    .collect();
                let Some(ingredients) = ingredients else { break };
                for (i, left) in ingredients {
                    self.slots[i] = left;
                }
                self.cursor = cursor;
                self.slots[at] = craft_runs(c, grid, |i| stack(&self.slots, i)).map_or(ItemStack::EMPTY, |(r, ..)| r.result());
                continue;
            }
            if limit == 0 {
                break;
            }
            let current = self.slots[at];
            let change = if button == crate::server::menu::PICK_SAME {
                let n = crate::stack::pick_same_count(self.cursor, current, c.max_stack(&current));
                (n > 0).then(|| {
                    (
                        ItemStack { count: self.cursor.count + n, ..self.cursor },
                        if n == current.count { ItemStack::EMPTY } else { ItemStack { count: current.count - n, ..current } },
                    )
                })
            } else {
                crate::stack::cursor_click(self.cursor, current, button, c.max_stack(&self.cursor).min(limit))
            };
            if let Some((cursor, stack)) = change {
                self.cursor = cursor;
                self.slots[at] = stack;
                if let Some(grid) = grid
                    .as_ref()
                    .filter(|g| (g.first..g.first + g.len).contains(&slot))
                {
                    self.slots[grid.out as usize] =
                        crate::server::menu::craft_runs(c, grid, |i| self.slots.get(i as usize).copied().unwrap_or_default())
                            .map_or(ItemStack::EMPTY, |(r, ..)| r.result());
                }
            }
        }
        if self.cursor != self.confirmed_cursor || self.slots != self.confirmed_slots {
            self.drag_targets = self.predicted_drag_targets(c);
        } else {
            self.drag_targets.clone_from(&self.confirmed_targets);
        }
    }

    fn predicted_drag_targets(&self, c: &crate::content::Content) -> Vec<crate::net::DragSlot> {
        self.slots
            .iter()
            .zip(&self.prediction_limits)
            .enumerate()
            .map(|(slot, (stack, &limit))| {
                let room = if self.cursor.is_empty() || c.item_fluid.contains_key(&self.cursor.item) {
                    0
                } else {
                    crate::stack::room_in(*stack, self.cursor, limit.min(c.max_stack(&self.cursor)))
                };
                crate::net::DragSlot { slot: slot as u32, room }
            })
            .collect()
    }

    pub fn drag_preview(&self, button: u8, slots: &[u32]) -> DragPreview {
        let room = |slot: u32| {
            let i = slot as usize;
            self.drag_targets
                .get(i)
                .zip(self.slots.get(i))
                .map_or(0, |(target, _)| target.room)
        };
        let (valid, share) = crate::stack::drag_slots(slots, self.cursor.count, button, room);
        let mut preview = DragPreview { cursor: self.cursor, slots: FxHashMap::default() };
        for slot in valid {
            let original = self.slots[slot as usize].count;
            let target = &self.drag_targets[slot as usize];
            let stack = preview
                .slots
                .entry(target.slot)
                .or_insert(ItemStack { count: original, ..self.cursor });
            let limit = original.saturating_add(target.room);
            let take = share.min(limit.saturating_sub(stack.count));
            stack.count += take;
            preview.cursor.count -= take;
        }
        preview
    }
}

pub enum ClientEvent {
    ControllerEdit,
    OpenMenu,
    CloseMenu,
}

/// Player physics runs at vanilla's tick rate; the camera is interpolated between ticks.
const STEP: f64 = crate::world::TICK;
/// How far behind the newest server tick bodies are shown (Sable, under Create: Aeronautics,
/// uses 1.5): late moves still find two positions to show between.
const INTERP_TICKS: f64 = 1.5;

/// While loading, a frame takes finished terrain and uploads meshes for what is left of this
/// after the rest of the last frame (half each), at least `MIN_BUDGET` each: loading goes as
/// fast as the frame allows, down to about 60 frames a second.
const FRAME_TARGET: f64 = 0.016;

/// chiacraft (lod-flight, 12-07, review #19): the display's refresh rate in mHz as the app last read it
/// (`set_refresh`); 0 unknown.
static REFRESH_MHZ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// chiacraft (lod-flight, 12-07, review #19): the app's reading of the display's refresh rate, mHz.
pub fn set_refresh(mhz: Option<u32>) {
    let mhz = mhz.unwrap_or(0);
    if REFRESH_MHZ.swap(mhz, std::sync::atomic::Ordering::Relaxed) != mhz {
        log::info!("display refresh {:.1} Hz (loading budgets' frame: {:.1} ms)", mhz as f64 / 1000.0, frame_target() * 1000.0);
    }
}

/// chiacraft (lod-flight, 12-07, review #19): `core:frame_target_auto` (on): the frame the loading budgets
/// fit into is one frame at the fps cap, uncapped one refresh of the display, else `FRAME_TARGET`. A fixed
/// 16 ms let a 4 ms frame (5090) take 5 ms each for taking terrain and uploads (12 ms in a backlog).
fn frame_target() -> f64 {
    if crate::config::by_name("core:frame_target_auto").is_some_and(|id| crate::config::get(id) == 0.0) {
        return FRAME_TARGET;
    }
    let cap = crate::settings::fps_limit();
    let refresh = REFRESH_MHZ.load(std::sync::atomic::Ordering::Relaxed);
    let hz = if cap > 0 {
        cap as f64
    } else if refresh > 0 {
        refresh as f64 / 1000.0
    } else {
        return FRAME_TARGET;
    };
    (1.0 / hz).clamp(0.002, FRAME_TARGET)
}
const MIN_BUDGET: f64 = 0.002;
const MAX_BUDGET: f64 = 0.005;
/// chiacraft (v64-speed): with more meshes than this waiting, uploads take this share of the rest
/// of a frame, up to `UPLOAD_MAX`: only a frame far over the target gets more than `MAX_BUDGET`.
const UPLOAD_BACKLOG: usize = 512;
/// chiacraft (near-order, review #3): with more meshes than this waiting, uploads go nearest the lead first.
const UPLOAD_SORT_OVER: usize = 256;
const UPLOAD_SHARE: f64 = 0.2;
const UPLOAD_MAX: f64 = 0.012;

/// chiacraft (lod-flight, 12-07, review #1): `core:lod_upload_floor_ms` (1): the far tiles' upload time a
/// frame that the near uploads can't take. With more than `UPLOAD_BACKLOG` near meshes waiting those may
/// take `UPLOAD_MAX`, leaving the far tiles nothing: one upload a frame (the far loop checks after one),
/// just when the cube front lags at 20x and the far tiles cover the holes.
/// chiacraft (NU1, 12-11): `core:near_stage_first` (off until proven), read live: the staging slot is
/// made ready before the near uploads, so their writes are staged once (`upload_meshes`).
fn near_stage_first() -> bool {
    crate::config::try_by_name("core:near_stage_first").is_some_and(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (NU1): `core:near_remesh_budget`, read live: near re-meshes of cubes
/// already drawn go to the front of the budgeted uploads (`upload_meshes`).
fn near_remesh_budget() -> bool {
    crate::config::try_by_name("core:near_remesh_budget").is_some_and(|id| crate::config::get(id) != 0.0)
}

/// chiacraft (NU1): `core:near_probe` (off), read live: a "near uploads" line for each near part past 5 ms.
fn near_probe() -> bool {
    crate::config::try_by_name("core:near_probe").is_some_and(|id| crate::config::get(id) != 0.0)
}

fn lod_upload_floor() -> std::time::Duration {
    let ms = crate::config::by_name("core:lod_upload_floor_ms").map_or(1.0, crate::config::get);
    std::time::Duration::from_secs_f64(ms.max(0.0) / 1000.0)
}

pub(crate) struct ClientBlock {
    pub view: crate::net::BlockView,
    pub shown: Vec<ItemStack>,
    animation_target: f32,
    animation_pose: Option<f32>,
}

pub struct Client {
    conn: ClientConn,
    skin: Option<crate::net::Skin>,
    pub world: ClientWorld,
    pub(crate) local_music: crate::audio::LocalMusic,
    pub render: WorldRenderer,
    pub entity_render: EntityRenderer,
    pub player: LocalPlayer,
    pub joined: bool,
    /// The world is available before the player can act. Kept through the welcome
    /// so the app can hand off the loading screen on that frame.
    pub(crate) preparing_since: Option<Instant>,
    /// chiacraft (join-speed): near shown, distant terrain ready, time limit, each marked once.
    pub(crate) join_marks: [bool; 4],
    /// chiacraft (join-speed): saved far columns taken while joining: columns, messages, seconds.
    pub(crate) join_lod_columns: (usize, usize, f64),
    /// chiacraft (join-speed): the last frame's interval less its CPU work, in ms (app.rs), and
    /// what the saved far columns took of it, so the next frame's share is what was left over.
    pub(crate) lod_frame_spare_ms: f32,
    lod_spent_ms: f32,
    /// When the world was entered, until the far view is first complete (logged then).
    far_fill: Option<Instant>,
    far_fill_logged: bool,
    /// chiacraft (join-speed): saved far columns received and not yet taken (`take_lod_columns`):
    /// dimension, all, part, the columns, how many of them taken.
    /// chiacraft (region-landing, 12-12): with each message when it came and when its first slice was
    /// taken, for the `lod region in` debug line.
    #[allow(clippy::type_complexity)]
    pub(crate) lod_inbox: std::collections::VecDeque<(u32, bool, bool, Vec<crate::server::lod_tops::LodColumn>, usize, Instant, Option<Instant>)>,
    ready_sent: bool,
    /// chiacraft (ci-entry-1202): the entry progress last told the server, and when.
    entry_told: (u32, Option<Instant>),
    /// chiacraft (load-priority, diagnostics): when the last teleport arrived, until the 5x5
    /// columns around the player show their ground (`load` log line).
    landing: Option<Instant>,
    pub player_id: u64,
    /// The local player as an entity: what the server says of it (health, actions, look) and
    /// what its own animation works out, brought up to date each frame (`sync_me`).
    pub me: ClientEntity,
    /// The mount the player steers: its velocity and footing.
    drive: Drive,
    /// Per action: ticks held, and held before being let go this tick (`input::Keys`).
    pub key_ticks: Vec<(u32, u32)>,
    accum: f64,
    tick_accum: f64,
    /// Seconds of physics steps taken, the clock solid bodies are shown by.
    body_clock: f64,
    /// Client clock (`body_clock`) less server time (ticks x `STEP`): maps the client's clock
    /// onto the server's timeline bodies are shown on. It follows `offset_target` (arrival
    /// times, averaged) by stretching time at most 5%, so that timeline only ever goes on
    /// evenly: following each arrival's jitter would step bodies back and forth.
    tick_offset: Option<f64>,
    offset_target: f64,
    /// Structures whose cubes are uploaded for drawing.
    drawn_frames: FxHashSet<u64>,
    landings: FxHashMap<u64, receive::Landing>,
    start: Instant,
    /// How fast the time of day runs (`ToClient::Time`): the sky between the server's seconds.
    day_rate: f32,
    since_time: f64,
    /// Ticks a second the server runs at.
    tick_rate: f64,
    /// Particle kind per block state shown around the player (`ambient`), `u32::MAX` none.
    ambient_kinds: Option<Vec<(Vec<u32>, Option<u32>)>>,
    /// (chiacraft) Each state's far particle kinds (`abi::comp::AMBIENT_FAR`), None until read;
    /// empty when no state has any.
    far_kinds: Option<Vec<Vec<u32>>>,
    /// chiacraft (act-cost): the drawn blocks with far particles, by world cube, kept as cubes'
    /// lights come and go (`WorldRenderer::take_light_changes`); None until made, or while there
    /// are none to show. Reading every light in view each tick cost 2-7 ms at view 64.
    far_emitters: Option<FxHashMap<IVec3, Vec<IVec3>>>,
    /// The frame's `Scene`, one buffer per frame in flight.
    scene_bufs: Vec<BufferId>,
    /// Sun shadows (`sun_shadows` packs): the shadow map, the shadow pass's scene per frame, and
    /// this frame's light matrix with whether the map holds it.
    shadow_map: Option<weft_render::TextureId>,
    shadow_bufs: Vec<BufferId>,
    shadow: (glam::Mat4, bool),
    shadow_index: u32,
    /// The near cascade's tint maps (`WorldRenderer::has_shadow_tint`): the light the nearest
    /// see-through block lets through (Rgba8Unorm, white where none) and that block's depth, with
    /// their bindless indices; drawn after the near map with the same light.
    shadow_tint: Option<([weft_render::TextureId; 2], [u32; 2])>,
    /// The far cascade: map, light, scene buffers and bindless index, as the near one's.
    shadow_far_map: Option<weft_render::TextureId>,
    /// The ground's height about the camera for packs (`core:ground_map`, chiacraft's mist).
    ground_map: ground_map::GroundMap,
    storms: ground_map::StormMap,
    radiance: radiance::Cascades,
    /// Mods' data textures for the pack (`Scene::pack_data`).
    data_textures: data_textures::DataTextures,
    shadow_far: (glam::Mat4, bool),
    shadow_far_bufs: Vec<BufferId>,
    shadow_far_index: u32,
    /// What the far map holds: its light about its anchor and the terrain's `terrain_epoch` when it
    /// was drawn. It is drawn again only when either moved (`render_shadows`).
    shadow_far_drawn: Option<([f32; 16], u64)>,
    /// The far map's light about its anchor (`prepare_shadows`): a place in the world snapped to
    /// `FAR_ANCHOR`, so walking does not move it; `shadow_far` is it seen from the camera.
    shadow_far_anchored: glam::Mat4,
    /// Frames since the far map was last drawn (terrain that changed waits a little).
    shadow_far_age: u32,
    /// chiacraft (v64-speed): when the far map was last drawn for terrain and what drawing it cost
    /// the frame thread: loading terrain waits at least FAR_TERRAIN_SHARE times that.
    shadow_far_cost: (Option<std::time::Instant>, f32),
    /// chiacraft (v64-speed): a far map drawn over several frames into the second map
    /// (`shadow_far_back`), a share a frame, while the world samples the first with the light it
    /// was drawn with (`shadow_far_front`); swapped when the last share is drawn. A big view's map
    /// drawn whole (100 ms of records at view 64) made a hitch each time a flying player crossed
    /// a `FAR_ANCHOR` cell.
    shadow_far_pending: Option<FarPending>,
    /// The second far map and its bindless index, made the first time a redraw is split.
    shadow_far_back: Option<(weft_render::TextureId, u32)>,
    /// What the far map sampled holds: its light about its anchor, and the anchor.
    shadow_far_front: Option<(glam::Mat4, glam::DVec3)>,
    /// This frame's share of the far map (`prepare_shadows` plans it, `render_far_shadows` draws).
    shadow_far_job: Option<FarJob>,
    /// The maps' size in texels (`core:shadow_size`), as they were made.
    shadow_size: u32,
    /// The far shadow map's reach to each side (blocks, `core:shadow_far`; 400 as made).
    shadow_far_reach: f32,
    /// chiacraft (lod-ab, 11-28): whether the far map holds the distant trees
    /// (`core:shadow_far_trees`, `WorldRenderer::forest_shadows`), as last drawn.
    shadow_far_trees: bool,
    /// chiacraft (lod-ab, 11-28): far map redraws since the last log line (light moved, terrain
    /// changed) and when that line was written: logged every 10 s while it is drawn.
    shadow_far_redraws: ([u32; 2], Option<std::time::Instant>),
    /// chiacraft (`core:shadow_mid`): the mid cascade between the near map and the far one.
    shadow_mid: crate::chiacraft::shadow_mid::ShadowMid,
    pub target: Option<Hit>,
    pub target_entity: Option<u64>,
    pub selected: usize,
    pub disconnected: Option<String>,
    /// Why the world refused this player or sent them away (`ToClient::Refused`), to show in
    /// their language.
    pub refused: Option<crate::ui::text::Msg>,
    /// Seconds until holding a button repeats its action. A new press never waits.
    break_delay: f32,
    last_break: Option<(u64, IVec3, crate::world::placement::Part)>,
    melee_recovery: f32,
    use_delay: f32,
    /// chiacraft (ci-old-1202): a use happened last frame (`use_repeats`).
    used_last_frame: bool,
    /// chiacraft (ci-flaky-1202): a block broke last frame (`break_waits`).
    broke_last_frame: bool,
    /// Each action as the server last heard of it (`send_keys`).
    keys_down: Vec<bool>,
    helm_pilot: Option<crate::controller::Pilot>,
    grabbed_body: Option<u64>,
    grab_turn: Vec2,
    pub(crate) controller_edit: Option<(u64, u8, crate::controller::Settings)>,
    pub view_radius: i32,
    /// Makes the world in view from the seed (`terrain`); the server's cubes go through it.
    pub terrain: terrain::TerrainHandle,
    pub gpu_terrain: terrain_gpu::GpuTerrain,
    stream_uploads: streaming::Uploads,
    stream_settle: streaming::SettleStats,
    /// Distant terrain beyond the view.
    pub(crate) lod: lod::Lod,
    seed: u64,
    /// Resets sent to the terrain thread: batches of an older one are dropped.
    terrain_resets: u64,
    terrain_view: (IVec3, i32),
    /// The rest of a batch from the terrain thread cut at the frame's budget.
    terrain_left: Option<receive::PendingTerrain>,
    /// Time each of taking terrain and uploading meshes may take this frame (`FRAME_TARGET`),
    /// and how long they took in the last one.
    budget: std::time::Duration,
    /// chiacraft (v64-speed): the uploads' own, `budget` or more while many meshes wait on slow
    /// frames (`UPLOAD_SHARE`).
    upload_budget: std::time::Duration,
    spent: f64,
    /// The rest of a frame (seconds), smoothed.
    rest: f64,
    /// Finished meshes not uploaded yet (the frame's budget ran out).
    meshes: std::collections::VecDeque<world::MeshResult>,
    /// chiacraft (lod-redesign part G, `core:ho_column`): first meshes held by column until every
    /// cube of the column here has one (`column_uploads`), and since when the column waits.
    col_wait: FxHashMap<glam::IVec2, (Instant, Vec<world::MeshResult>)>,
    /// Empty buffers only. Cap both the number and size retained after a burst.
    col_spare: Vec<Vec<world::MeshResult>>,
    /// chiacraft (part G): what `column_uploads` did since its last log line.
    col_stats: ColStats,
    pub fov: f32,
    /// Share of the widening by sprinting and flying that shows (`core:fov_effects`).
    pub fov_effects: f32,
    /// The view bobs walking (`core:camera_bob`); off, only the hand does.
    pub camera_bob: bool,
    /// Brightness setting, 0 moody .. 1 bright.
    pub brightness: f32,
    pub entities: FxHashMap<u64, ClientEntity>,
    pub(crate) showing_blocks: FxHashMap<u64, ClientBlock>,
    pub inventory: Vec<ItemStack>,
    pub max_health: f32,
    pub mode: GameMode,
    /// When jump was last pressed, for double-tap flight toggling.
    /// How sneak, sprint and flight are being asked for.
    /// The server ended the sprint; `update` switches the key off.
    sprint_stopped: bool,
    /// 0 first person, 1 third person from behind, 2 from the front.
    pub cameras: camera::Cameras,
    /// F1: no hand and no block outline.
    pub hide_gui: bool,
    pub(crate) by_face_placement: bool,
    placement_preview: Option<(u64, IVec3, crate::world::placement::Part)>,
    /// Show your own body in first person instead of just the hand.
    pub first_person_model: bool,
    /// Arm swing progress 0..1 while swinging.
    hand_swing: Option<f32>,
    /// That swing is the other hand's.
    hand_swing_off: bool,
    using_off: bool,
    /// The stack the hand shows: a new one only comes up after the old one went down.
    hand_stack: ItemStack,
    /// How far the hand is up, 0..1.
    hand_height: f32,
    /// Seconds since the last swing or change of items, and what was in hand then, as the server
    /// judges a hit by.
    swing_since: f32,
    swing_held: ItemStack,
    /// This player's attributes, by id, as the server says.
    /// The night vision attribute, eased over half a second (`Scene::light`).
    night_vision: f32,
    pub(crate) attributes: Vec<f32>,
    /// What the server refused to have mined; the button let go or another block lifts it.
    refused_break: Option<(u64, IVec3)>,
    /// Where the hand's view is, easing after the camera: pitch, yaw.
    hand_view: (f32, f32),
    /// Vanilla's bobbing state: distance walked (x0.6) and the smoothed amplitude.
    walk_dist: f32,
    bob: f32,
    last_smooth: DVec3,
    /// What that was relative to: the body it rode, if any.
    last_frame: Option<u64>,
    /// How long the move since `last_smooth` took.
    moved_over: f32,
    /// Held item and when it became held: its name shows above the hotbar for a moment.
    pub held_name: (ItemStack, Instant),
    /// Names of the players online, for completion.
    pub players: Vec<String>,
    pub player_list: Vec<crate::net::PlayerListEntry>,
    pub server_commands: Vec<crate::commands::CommandDef>,
    pub player_list_revision: u64,
    /// Lines this player sent, oldest first (chat history).
    pub sent: Vec<String>,
    /// Mouse button and slots of a drag in progress in a menu.
    pub drag: Option<(u8, Vec<u32>)>,
    /// Slots shift-clicked by sweeping over them with shift and the left button held.
    pub sweep: Vec<u32>,
    /// Slots swept over with the left button still held after picking a stack up: what they
    /// have of it joins the cursor.
    pub picking: Vec<u32>,
    /// The last slot pressed and when, for double clicks.
    pub last_click: Option<(u32, u8, Instant)>,
    pub particles: particles::Particles,
    pub wires: wires::Wires,
    pub weather_render: weather::Weather,
    pub wake_render: wake::Wakes,
    pub sky: sky::Sky,
    /// Scratch: taken items and where they fly to this frame.
    pulls: Vec<(u64, DVec3)>,
    /// Scratch: solid bodies and where they are drawn this frame.
    frames: Vec<(u64, physics::Transform)>,
    /// Commands recorded early but drawn after the opaque ones: translucent blocks and blended
    /// particles, then cracks, gizmo fills and the hand.
    late: CommandList,
    hand_late: CommandList,
    /// What is drawn over the path tracer's composite (`over_pt`): the blended particles, the
    /// weather, the hand and the overlays, none of which write the depth its test reads.
    over_pt: CommandList,
    /// chiacraft (look-bugs, 12-02): the bindless index + 1 of the path tracer's diffuse light image
    /// (`WorldRenderer::pt_images`, each traced pixel's light / albedo) when the last frame traced,
    /// else 0: `Scene::dlss` y, for the models, which the tracer leaves out, to take the light it
    /// found round them.
    pt_diffuse: f32,
    /// The world's copy for what is seen through (`gpu_layout::Scene::behind`), set by the app each
    /// frame. What is drawn after the opaque world goes into `render`'s `after` list, which the app
    /// puts after the occlusion's depth (and after the copy, with it on).
    pub behind: [f32; 4],
    /// Last frame's projection and view without the jitter, where its camera stood and the
    /// shaders' clock then, for temporal anti-aliasing's `Scene::taa_prev` and `taa`, and its
    /// jitter (NDC), for `Scene::taa_prev_inv`.
    taa_last: Option<(glam::Mat4, DVec3, f32, glam::Vec2)>,
    /// Temporal anti-aliasing's count image this frame, bindless index + 1 (`Scene::taa_frame`),
    /// set by the app before `render` (`post::Post::taa_out`).
    pub taa_out: u32,
    /// The last frame's exposure texel, bindless index + 1 (`Scene::frame_look.w`), set by the app
    /// before `render` (`post::Post::exposure_last`).
    pub exposure_last: u32,
    /// The motion image this frame, bindless index + 1 (`Scene::taa_frame.z`), set by the app
    /// before `render` (`post::Post::motion_index`).
    pub motion_out: u32,
    /// The camera the last frame was drawn with, for the backend's upscaler (`upscale_camera`).
    pub frame_camera: Option<FrameCamera>,
    world_extent: (u32, u32),
    /// Seconds until the next dust piece from the block being hit.
    hit_dust: f32,
    /// Sounds to play this frame (from the server and from here).
    pub sounds: Vec<crate::audio::Play>,
    soundscape: acoustics::Soundscape,
    rng: weft_noise::Rng,
    pub dead: bool,
    /// A server override and the weather at the camera.
    weather_override: Option<u16>,
    front: Option<crate::weather::FrontTrack>,
    pub weather_id: u16,
    /// The fog (0..1) and the wind (m/s, x and z, where it blows to) where the player is, eased
    /// over a few seconds (`ToClient::Air`).
    fog: f32,
    wind: Vec2,
    /// Accumulated displacement keeps weather noise continuous as gusts turn.
    weather_drift: glam::DVec2,
    /// Snow lying where the player is (0..1), and how much of what falls there is snow and how
    /// much dust blows, all eased (`air_flags`).
    snow_cover: f32,
    snowing: f32,
    /// Fraction of local precipitation that is snow, independent of
    /// how hard it falls. Used for sound, leaf drips and wet surfaces.
    snow_fraction: f32,
    dust: f32,
    /// How strong an aurora is where the player is (a mod's air, `air_flags::AURORA_SHIFT`).
    aurora: f32,
    /// How closed the canopy is where the player is (a mod's air, `air_flags::CANOPY_SHIFT`).
    canopy: f32,
    /// The sky light where the eye is, 0..1 (its level / 15), eased over a couple of seconds
    /// (`Scene::frame_look.y`): a pack dims what the open sky lights by it in a cave or under cover,
    /// as Bliss does with Iris's `eyeBrightnessSmooth`.
    eye_sky: f32,
    /// Seconds the eye has had no sky light at all (its level 0), and how much it is in a cave,
    /// 0..1 (`Scene::cloud_shadow.z`): after ten seconds in the dark it eases in over three seconds
    /// and out over one once any sky light reaches the eye (Bliss's OLD_CAVE_DETECTION, which kills
    /// its fog in caves and adds a cave fog; method only).
    dark_for: f32,
    cave: f32,
    /// Bliss's noise texture for comparison runs only (`--bliss-noise <png>`, from a local
    /// reference copy, never in git or shipped): tried once; its bindless index + 1, 0 none.
    bliss_noise: (bool, f32),
    /// How wet the ground is where the player is, 0..1 (`weather_effects`, `Scene::canopy.y`).
    wet: f32,
    /// Suspended droplets disperse much faster than standing water dries.
    spray: f32,
    /// How far puddles have grown where the player is, 0..1 (`weather_effects`, `Scene::canopy.z`):
    /// over minutes of rain, drying slower than the ground after.
    puddles: f32,
    /// Where rain turns to snow up a mountain where the player is, blocks above the sea (a mod's
    /// air, `air_flags::SNOWLINE_SHIFT`; `SNOW_LINE_NONE` for none), eased (`Scene::canopy.w`).
    snow_line: f32,
    /// What happens in the sky (`weft_abi::sky_event`, chiacraft), how strongly, and when it began
    /// (`shaders::time`).
    sky_event: (u32, f32, f32),
    /// What is falling from the sky: where it lands, and when (`shaders::time`).
    sky_landing: Option<(DVec3, f32)>,
    /// The weather's look as it is by now, going over to the weather's own (`weather_effects`).
    look: weft_abi::WeatherLook,
    /// How far the weather's sky has come in where the player is, 0..1 (`weather_effects`): it
    /// gathers over `GLOOM_SECS` before anything falls.
    gloom: f32,
    /// Last wet sky, retained while the rain clears. A clear preset has no
    /// precipitation strength to fade from.
    wet_sky: weft_abi::WeatherLook,
    pub environment: environment::Environment,
    frame_dt: f32,
    lightning: lightning::LightningEffects,
    /// Lightning strikes reported to mods. Sound is emitted by the discharge itself.
    lightnings: u32,
    /// The last strike for packs (`Scene::lightning`, chiacraft; set by upstream's strikes,
    /// `ToClient::Lightning`): seconds since it began (real time, so tests'
    /// pinned shader clock still shows it), a random number of its own, and which way it lies from
    /// the camera (radians, clockwise from -z).
    lightning_seen: (f32, f32, f32),
    /// Holding the use button on an item that takes time: ticks held, ticks in all.
    using: Option<(f32, f32)>,
    /// Who else is mining what, and how far along.
    others_mining: Vec<crate::net::Crack>,
    /// What the server was last told this player mines.
    told_mining: Option<(u64, IVec3, crate::world::placement::Part)>,
    /// What the server says this player may do (`abi::permission`).
    pub permission: u32,
    /// chiacraft: the world runs in this process, so this player is its owner (for offering the
    /// owner's moderation commands, `server::OWNER_MODERATION`; the server decides).
    pub local_host: bool,
    /// Seconds since it died, while it is.
    dead_for: Option<f32>,
    pub components: FxHashMap<u32, Vec<u8>>,
    pub menu: Option<ClientMenu>,
    pending_menu: u32,
    next_menu_request: u32,
    pub events: Vec<ClientEvent>,
    /// Mod channel messages waiting for their client handler.
    pub packets: Vec<(u32, Vec<u8>)>,
    /// Components of other entities the server shares.
    pub entity_components: FxHashMap<(u64, u32), Vec<u8>>,
    /// Formatted when drawn, in the language shown then.
    pub chat: Vec<(crate::net::Shown, Instant)>,
    /// Text on the screen other than the chat, some of it possibly over by now.
    pub shown: Vec<(crate::net::Shown, Instant)>,
    /// Goes up with every change to `chat` and `shown`, for the HUD to notice.
    pub shown_changes: u32,
    /// Answers to commands run from code, by their id, until read.
    pub command_replies: rustc_hash::FxHashMap<u32, Vec<Msg>>,
    pub next_command: u32,
    pub gizmos: gizmo::Gizmos,
    /// This frame's gizmo shapes, from `collect_gizmos`.
    pub gizmo_lines: Vec<gizmo::Line>,
    pub gizmo_fills: Vec<gizmo::Fill>,
    pub gizmo_tint: Option<u32>,
    pub gizmo_labels: Vec<gizmo::Label>,
    /// The block being broken (frame, block as in `Hit`) and how far.
    pub breaking: Option<(u64, IVec3, f32)>,
    /// Which of what is in that cell.
    breaking_part: crate::world::placement::Part,
    /// Hotbar contents last frame, so the HUD knows when to redraw.
    pub hotbar: Vec<u32>,
}

/// The player's position, sent at most once a frame ahead of an action: the server judges actions
/// by where the player looks, which it otherwise hears only 20 times a second.
struct LookOnce(Option<ToServer>);

impl LookOnce {
    fn send(&mut self, conn: &mut ClientConn) {
        if let Some(m) = self.0.take() {
            conn.send(m);
        }
    }
}

impl Client {
    fn space(&self, frame: u64) -> Option<&ClientWorld> {
        if frame == 0 { Some(&self.world) } else { self.entities.get(&frame)?.structure.as_deref() }
    }

    fn space_mut(&mut self, frame: u64) -> Option<&mut ClientWorld> {
        if frame == 0 { Some(&mut self.world) } else { self.entities.get_mut(&frame)?.structure.as_deref_mut() }
    }

    pub(crate) fn music_source_position(&self, source: weft_abi::MusicSource) -> Option<DVec3> {
        if source.dimension != self.world.dim {
            return None;
        }
        let p = crate::world::ivec(source.pos);
        let center = p.as_dvec3() + DVec3::splat(0.5);
        (self.space(source.frame)?.block_or_air(p)? == source.state).then(|| self.frame_place(source.frame).to_world(center))
    }

    pub fn toggle_gizmo(&mut self, group: &str) -> bool {
        let on = self.gizmos.toggle(group);
        self.send(ToServer::Gizmos(self.gizmos.enabled.clone()));
        on
    }

    /// `/gizmo [group]`: lists groups or switches one; mods' groups are `modid:name`.
    pub fn gizmo_command(&mut self, group: &str) -> Vec<Msg> {
        let text = |s: &str| Arg::Text(s.to_string());
        if group.is_empty() {
            let mut out = vec![Msg::new("command.gizmo.groups", Vec::new())];
            out.extend(
                gizmo::BUILTIN
                    .iter()
                    .map(|g| Msg::new("command.gizmo.group", vec![text(g), Arg::Key(format!("gizmo.{g}"))])),
            );
            out.push(match self.gizmos.enabled.is_empty() {
                true => Msg::new("command.gizmo.none_on", Vec::new()),
                false => Msg::new("command.gizmo.on_list", vec![text(&self.gizmos.enabled.join(", "))]),
            });
            return out;
        }
        let on = self.toggle_gizmo(group);
        vec![Msg::new(if on { "command.gizmo.on" } else { "command.gizmo.off" }, vec![text(group)])]
    }

    /// Builds the gizmo lines and labels for this frame; labels behind opaque blocks are left out.
    pub fn collect_gizmos(&mut self) {
        let mut g = std::mem::take(&mut self.gizmos);
        let (lines, fills, mut labels, tint) = g.collect(self);
        self.gizmos = g;
        let c = content();
        let eye = self.render_camera().pos;
        let opaque = |p: IVec3| {
            self.world
                .block_or_air(p)
                .map(|s| if c.states[s as usize].flags & bf::OPAQUE != 0 { s } else { crate::content::AIR })
        };
        labels.retain(|(pos, ..)| {
            let d = *pos - eye;
            let len = d.length();
            len < 24.0 && (len < 0.2 || physics::raycast(c, &opaque, eye, d / len, len - 0.1, weft_abi::ray::BLOCKS).is_none())
        });
        (self.gizmo_lines, self.gizmo_fills, self.gizmo_labels) = (lines, fills, labels);
        self.gizmo_tint = tint;
    }

    /// Shows a line in the chat as if the server had sent it.
    pub fn chat_line(&mut self, line: Msg) {
        self.show(crate::net::Shown::chat(line));
    }

    /// Puts text on the screen. The chat keeps what is over as its history.
    pub fn show(&mut self, s: crate::net::Shown) {
        let now = Instant::now();
        let s = s.settled();
        self.shown_changes += 1;
        let in_chat = s.place == weft_abi::show_place::CHAT && s.at.is_none();
        let list = if in_chat { &mut self.chat } else { &mut self.shown };
        let replaced = (!s.look().stacks || !s.id.is_empty())
            .then(|| {
                list.iter()
                    .position(|(o, _)| o.place == s.place && o.id == s.id)
            })
            .flatten();
        match replaced {
            Some(i) if s.clears() => drop(list.remove(i)),
            Some(i) => list[i] = (s, now),
            None if s.clears() => {}
            None => list.push((s, now)),
        }
        if in_chat {
            let extra = list.len().saturating_sub(100);
            list.drain(..extra);
        } else {
            // Not by alpha: that is 0 too at the start of a fade in.
            list.retain(|(o, at)| now.duration_since(*at).as_secs_f32() < o.times.iter().sum::<f32>());
        }
    }

    pub fn set_skin_model(&mut self, slim: bool) {
        if let Some(skin) = &mut self.skin
            && skin.slim != slim
        {
            skin.slim = slim;
            self.conn.send(ToServer::Skin(skin.clone()));
        }
    }

    /// The local server can start sending the spawn before its renderer is ready.
    pub(super) fn send_join(
        conn: &mut ClientConn,
        name: String,
        key: String,
        view: i32,
        skin: Option<&net::Skin>,
        avatar: Option<net::AvatarData>,
    ) {
        let account = chiacraft_account::current()
            .and_then(|s| s.vouch_line(&key))
            .unwrap_or_default();
        let did = chiacraft_account::current()
            .and_then(|s| s.did_proof())
            .unwrap_or_default();
        log::info!("joining as '{name}'");
        conn.send(ToServer::Join { name, key, account, did });
        conn.send(ToServer::View(view as u32));
        if let Some(skin) = skin {
            conn.send(ToServer::Skin(skin.clone()));
        }
        if let Some(avatar) = avatar {
            conn.send(ToServer::Avatar(avatar));
        }
    }

    pub fn new(
        gpu: &mut dyn Backend,
        assets: &crate::assets::Assets,
        textures: &GameTextures,
        cache_dir: &std::path::Path,
        conn: ClientConn,
        view_radius: i32,
        skin: Option<crate::net::Skin>,
    ) -> Result<Client, String> {
        let c = content();
        // chiacraft (joinclient, 12-05): each part's time on the join's timeline (lfs_b8: Client::new
        // took 4.6 s of the laptop's join, 2.0 s of it "world shader ready", 2.5 s unlogged).
        let mark = |what: &str| crate::chiacraft::join_timeline::mark(what);
        let render = WorldRenderer::new(gpu, c, textures, assets)?;
        mark("client: world renderer");
        // chiacraft (joinclient, 12-05): each marked (together 0.6-1.1 s of the laptop's join).
        let entity_render = EntityRenderer::new(gpu, assets)?;
        mark("client: entities");
        let particles = particles::Particles::new(gpu, assets);
        mark("client: particles");
        let wires = wires::Wires::new(gpu, assets);
        let weather_render = weather::Weather::new(gpu, assets);
        mark("client: wires, weather");
        let sky = sky::Sky::new(gpu, assets);
        mark("client: sky");
        let (gpu_tx, gpu_rx) = crossbeam_channel::unbounded();
        let gpu_on = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let gpu_terrain = terrain_gpu::GpuTerrain::new(gpu, assets, gpu_rx, gpu_on.clone());
        mark("client: GPU terrain");
        Ok(Client {
            weather_render,
            wake_render: wake::Wakes::new(gpu, assets),
            frame_dt: 0.0,
            conn,
            skin,
            world: ClientWorld::new(0),
            local_music: crate::audio::LocalMusic::default(),
            render,
            entity_render,
            player: LocalPlayer {
                pos: DVec3::new(0.0, 80.0, 0.0),
                vel: DVec3::ZERO,
                prev: DVec3::new(0.0, 80.0, 0.0),
                yaw: 0.0,
                pitch: 0.0,
                on_ground: false,
                landed: false,
                jumped: false,
                jump_cooldown: 0,
                eye: 1.62,
                fov_mul: 1.0,
                zoom: 1.0,
                pose: Pose::STAND,
                forced: None,
                sprinting: false,
                using: false,
                swims_in: Vec::new(),
                can_sprint: true,
                support: None,
                size: c.game.entities[c.game.player_kind as usize].size(),
                riding: None,
                flying: false,
                noclip: false,
                fly_speed: 1.0,
                in_liquid: false,
                climbing: false,
                speed_mul: 1.0,
                jump_mul: 1.0,
                moves: physics::Moves::default(),
                climb: 0.0,
                glide: physics::Glide::default(),
                on_wall: false,
                gliding: false,
                rope: None,
                rope_len: 0.0,
                rope_for: None,
                on_rope: false,
            },
            joined: false,
            preparing_since: None,
            join_marks: [false; 4],
            join_lod_columns: (0, 0, 0.0),
            lod_frame_spare_ms: 0.0,
            lod_spent_ms: 0.0,
            far_fill: None,
            far_fill_logged: false,
            lod_inbox: Default::default(),
            ready_sent: false,
            entry_told: (0, None),
            landing: None,
            player_id: 0,
            sprint_stopped: false,
            me: ClientEntity::new(content().game.player_kind, DVec3::ZERO, 0.0, 0.0),
            drive: Drive::default(),
            key_ticks: Vec::new(),
            accum: 0.0,
            tick_accum: 0.0,
            body_clock: 0.0,
            tick_offset: None,
            offset_target: 0.0,
            drawn_frames: FxHashSet::default(),
            landings: FxHashMap::default(),
            start: Instant::now(),
            day_rate: 1.0,
            since_time: 0.0,
            tick_rate: crate::world::TPS as f64,
            ambient_kinds: None,
            far_kinds: None,
            far_emitters: None,
            scene_bufs: Vec::new(),
            shadow_map: None,
            shadow_bufs: Vec::new(),
            shadow: (glam::Mat4::IDENTITY, false),
            shadow_index: 0,
            shadow_tint: None,
            shadow_far_map: None,
            ground_map: Default::default(),
            storms: Default::default(),
            radiance: Default::default(),
            data_textures: Default::default(),
            shadow_far: (glam::Mat4::IDENTITY, false),
            shadow_far_bufs: Vec::new(),
            shadow_far_index: 0,
            shadow_far_drawn: None,
            shadow_far_anchored: glam::Mat4::IDENTITY,
            shadow_far_pending: None,
            shadow_far_back: None,
            shadow_far_front: None,
            shadow_far_job: None,
            shadow_far_age: 0,
            shadow_far_cost: (None, 0.0),
            shadow_size: 2048,
            shadow_far_reach: FAR_REACH,
            shadow_far_trees: false,
            shadow_far_redraws: ([0; 2], None),
            shadow_mid: Default::default(),
            target: None,
            target_entity: None,
            selected: 0,
            disconnected: None,
            refused: None,
            break_delay: 0.0,
            last_break: None,
            melee_recovery: 0.0,
            use_delay: 0.0,
            used_last_frame: false,
            broke_last_frame: false,
            keys_down: Vec::new(),
            helm_pilot: None,
            grabbed_body: None,
            grab_turn: Vec2::ZERO,
            controller_edit: None,
            view_radius,
            terrain: terrain::spawn(gpu_tx, gpu_on.clone()),
            lod: lod::Lod::new(gpu_terrain.lod_tx.clone(), cache_dir.join("lod"), gpu_terrain.lod_shader),
            gpu_terrain,
            stream_uploads: Default::default(),
            stream_settle: Default::default(),
            seed: 0,
            terrain_resets: 0,
            terrain_view: (IVec3::MAX, 0),
            meshes: std::collections::VecDeque::new(),
            col_wait: FxHashMap::default(),
            col_spare: Vec::new(),
            col_stats: ColStats::default(),
            terrain_left: None,
            budget: std::time::Duration::from_secs_f64(MIN_BUDGET),
            upload_budget: std::time::Duration::from_secs_f64(MIN_BUDGET),
            spent: 0.0,
            rest: 0.0,
            fov: 70.0,
            fov_effects: 1.0,
            camera_bob: true,
            brightness: 0.5,
            entities: FxHashMap::default(),
            showing_blocks: FxHashMap::default(),
            inventory: vec![ItemStack::EMPTY; content().game.player_layout.slots as usize],
            max_health: 20.0,
            particles,
            wires,
            sky,
            pulls: Vec::new(),
            frames: Vec::new(),
            late: CommandList::default(),
            hand_late: CommandList::default(),
            over_pt: CommandList::default(),
            pt_diffuse: 0.0,
            behind: [0.0; 4],
            taa_last: None,
            taa_out: 0,
            exposure_last: 0,
            motion_out: 0,
            frame_camera: None,
            world_extent: (0, 0),
            hit_dust: 0.0,
            sounds: Vec::new(),
            soundscape: acoustics::Soundscape::default(),
            rng: weft_noise::Rng(0x9E37_79B9_7F4A_7C15),
            drag: None,
            sweep: Vec::new(),
            picking: Vec::new(),
            last_click: None,
            players: Vec::new(),
            player_list: Vec::new(),
            server_commands: Vec::new(),
            player_list_revision: 0,
            sent: Vec::new(),
            held_name: (ItemStack::EMPTY, Instant::now()),
            mode: GameMode::SURVIVAL,
            cameras: camera::Cameras::default(),
            hide_gui: false,
            by_face_placement: false,
            placement_preview: None,
            first_person_model: true,
            hand_swing: None,
            hand_swing_off: false,
            using_off: false,
            hand_stack: ItemStack::default(),
            hand_height: 1.0,
            swing_since: 1000.0,
            swing_held: ItemStack::default(),
            night_vision: 0.0,
            attributes: content()
                .game
                .attributes
                .iter()
                .map(|a| a.default as f32)
                .collect(),
            refused_break: None,
            hand_view: (0.0, 0.0),
            walk_dist: 0.0,
            bob: 0.0,
            last_smooth: DVec3::ZERO,
            last_frame: None,
            moved_over: 0.0,
            dead: false,
            permission: 0,
            local_host: false,
            fog: 0.0,
            wind: Vec2::ZERO,
            weather_drift: glam::DVec2::ZERO,
            snow_cover: 0.0,
            snowing: 0.0,
            snow_fraction: 0.0,
            dust: 0.0,
            aurora: 0.0,
            canopy: 0.0,
            eye_sky: 1.0,
            dark_for: 0.0,
            cave: 0.0,
            bliss_noise: (false, 0.0),
            wet: 0.0,
            spray: 0.0,
            puddles: 0.0,
            snow_line: SNOW_LINE_NONE,
            sky_event: (0, 0.0, 0.0),
            sky_landing: None,
            weather_override: None,
            front: None,
            weather_id: 0,
            look: Default::default(),
            gloom: 0.0,
            wet_sky: Default::default(),
            environment: Default::default(),
            lightning: lightning::LightningEffects::default(),
            lightnings: 0,
            lightning_seen: (1.0e4, 0.0, 0.0),
            using: None,
            others_mining: Vec::new(),
            told_mining: None,
            dead_for: None,
            components: FxHashMap::default(),
            menu: None,
            pending_menu: 0,
            next_menu_request: 0,
            events: Vec::new(),
            packets: Vec::new(),
            entity_components: FxHashMap::default(),
            chat: Vec::new(),
            shown: Vec::new(),
            shown_changes: 0,
            command_replies: Default::default(),
            next_command: 0,
            gizmos: Default::default(),
            gizmo_lines: Vec::new(),
            gizmo_fills: Vec::new(),
            gizmo_tint: None,
            gizmo_labels: Vec::new(),
            breaking: None,
            breaking_part: Default::default(),
            hotbar: vec![0; 9],
        })
    }

    pub fn send(&mut self, m: ToServer) {
        self.conn.send(m);
    }

    pub fn click_menu(&mut self, slot: u32, button: u8, shift: bool) {
        self.menu_action(MenuAction::Click { slot, button, shift });
    }

    pub fn drag_menu(&mut self, slots: Vec<u32>, button: u8) {
        self.menu_action(MenuAction::Drag { slots, button });
    }

    fn menu_action(&mut self, action: MenuAction) {
        let Some(menu) = &mut self.menu else { return };
        menu.click_sequence += 1;
        let pending = PendingMenuAction { sequence: menu.click_sequence, action };
        if menu.window != 0 {
            self.conn.send(pending.message(menu.window));
        }
        menu.pending.push_back(pending);
        menu.replay_clicks();
    }

    pub fn leave(&mut self) {
        self.conn.send(ToServer::Leave);
    }

    fn has_world(&self) -> bool {
        self.joined || self.preparing_since.is_some()
    }

    /// chiacraft (ci-entry-1202): how far the world entry has come: cubes received, columns near
    /// the player shown, and the distant terrain ready. Grows while a slow machine loads.
    fn entry_progress(&self) -> u32 {
        let at = crate::world::cube_of(self.player.pos.floor().as_ivec3());
        let shown = (-2..=2)
            .flat_map(|x| (-2..=2).map(move |z| glam::IVec2::new(at.x + x, at.z + z)))
            .filter(|&c| self.world.column_shown(c, self.seed, false))
            .count();
        self.world.len() as u32 + shown as u32 + self.lod_ready_for_entry() as u32
    }

    /// While preparing to enter, tells the server the entry still grows, at most every 2 s.
    /// chiacraft (load-priority, diagnostics): logs how long after a teleport the ground around
    /// the player shows (the 5x5 columns `entry_progress` counts at a join).
    fn watch_landing(&mut self) {
        let Some(t) = self.landing else { return };
        let at = crate::world::cube_of(self.player.pos.floor().as_ivec3());
        let shown = (-2..=2)
            .flat_map(|x| (-2..=2).map(move |z| glam::IVec2::new(at.x + x, at.z + z)))
            .all(|c| self.world.column_shown(c, self.seed, false));
        if shown {
            log::info!(target: "load", "teleport: ground shows after {:.2} s", t.elapsed().as_secs_f32());
            self.landing = None;
        } else if t.elapsed().as_secs() >= 600 {
            self.landing = None;
        }
    }

    fn tell_entry_progress(&mut self) {
        if self.joined || self.ready_sent || self.preparing_since.is_none() {
            return;
        }
        if self
            .entry_told
            .1
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(2))
        {
            return;
        }
        let progress = self.entry_progress();
        if progress > self.entry_told.0 {
            self.conn.send(ToServer::Loading(progress));
            self.entry_told = (progress, Some(Instant::now()));
        }
    }

    pub(crate) fn ready_to_join(&mut self) {
        if !self.ready_sent {
            self.conn.send(ToServer::Ready);
            self.ready_sent = true;
            log::debug!(target: "load", "client ready to enter the prepared world");
            crate::chiacraft::join_timeline::mark("client ready sent");
        }
    }

    /// The player's health, full until the server has said.
    pub fn health(&self) -> f32 {
        if self.me.health.is_nan() { self.max_health } else { self.me.health }
    }

    pub fn attribute(&self, id: u32) -> f32 {
        self.attributes.get(id as usize).copied().unwrap_or(1.0)
    }

    /// The attribute says it may fly.
    pub fn can_fly(&self) -> bool {
        self.attributes
            .get(crate::registry::attr::CAN_FLY as usize)
            .is_some_and(|&v| v >= 1.0)
    }

    /// How much walking shakes the view now.
    pub fn bob(&self) -> f32 {
        self.bob
    }

    /// How charged the next swing is, 0..1, as the server will judge it.
    pub fn swing_strength(&self) -> f32 {
        crate::content::swing_charge(
            content(),
            self.me.kind,
            &self.swing_held,
            self.swing_since * self.tick_rate as f32,
            self.attribute(crate::registry::attr::ATTACK_SPEED),
        )
    }

    pub fn held(&self) -> ItemStack {
        crate::content::in_main_hand(content(), self.me.kind, &self.inventory, self.selected as u32)
    }

    /// What the main hand shows: from the eyes the old stack, until the hand has gone down with it.
    pub fn shown_held(&self) -> ItemStack {
        if self.camera_has(crate::tag_bits::camera::HAND) { self.hand_stack } else { self.held() }
    }

    pub fn blocked_hand_slot(&self, slot: usize) -> bool {
        let c = content();
        slot < c.game.entities[self.me.kind as usize].hand_slots as usize
            && self
                .inventory
                .get(slot)
                .is_some_and(|s| crate::content::hand_blocked(c, self.me.kind, &self.inventory, s.item))
    }

    pub fn off_held(&self) -> ItemStack {
        crate::content::in_off_hand(content(), self.me.kind, &self.inventory)
    }

    /// chiacraft (lod-redesign part G, 12-09, `core:ho_column`): the columns whose first meshes are
    /// all here (every cube of the column this client has, `ClientWorld::column_unshown`), or that
    /// waited `core:ho_column_ms`, are uploaded whole this frame, past the upload budget, nearest
    /// first, at most `core:ho_column_cap` columns and `core:ho_column_frame_ms` a frame (0: all). So a tree's ground, trunk and
    /// crown cubes appear in one frame, not one by one as the budget let them (family (f), near
    /// build-up). Off: what waits goes back to the budgeted queue.
    fn column_uploads(&mut self, gpu: &mut dyn Backend, textures: &GameTextures, center: IVec3, byte_cap: usize) {
        if self.col_wait.is_empty() {
            self.col_stats.log();
            return;
        }
        if !world::ho_column() {
            for (_, (_, rs)) in self.col_wait.drain() {
                self.meshes.extend(rs);
            }
            return;
        }
        let wait = std::time::Duration::from_millis(
            crate::config::try_by_name("core:ho_column_ms").map_or(250.0, |id| crate::config::get(id).max(0.0)) as u64,
        );
        let cap = crate::config::try_by_name("core:ho_column_cap").map_or(0.0, |id| crate::config::get(id).max(0.0)) as usize;
        // chiacraft (lod-redesign, 12-10): at most this long a frame (0: no limit); a column started goes up whole, the
        // rest wait for the next frame, nearest first still (HCCbw f429: 47 columns at once, 8.9 ms, a repeated frame).
        let budget = std::time::Duration::from_secs_f64(
            crate::config::try_by_name("core:ho_column_frame_ms").map_or(2.0, |id| crate::config::get(id).max(0.0)) / 1000.0,
        );
        let now = Instant::now();
        let world = &self.world;
        let mut heights = Vec::new();
        let mut due: Vec<(i64, glam::IVec2, bool)> = self
            .col_wait
            .iter_mut()
            .filter_map(|(&col, (since, rs))| {
                rs.retain(|r| world.current(r) && !world.shown(r.pos));
                // x/z are fixed by the queue key. Only count distinct heights
                // when the column could actually be complete.
                let needed = world.column_unshown(col) as usize;
                let whole = rs.len() >= needed && (needed <= 1 || {
                    heights.clear();
                    heights.extend(rs.iter().map(|r| r.pos.y));
                    heights.sort_unstable();
                    heights.dedup();
                    heights.len() >= needed
                });
                let late = now.duration_since(*since) >= wait;
                (rs.is_empty() || whole || late).then(|| {
                    let d = (col - glam::IVec2::new(center.x, center.z))
                        .abs()
                        .max_element() as i64;
                    (d, col, whole || rs.is_empty())
                })
            })
            .collect();
        due.sort_unstable_by_key(|d| d.0);
        let cycles = if !due.is_empty() && crate::app::api::launch_options().contains_key("frame-trace") {
            streaming::thread_cycles()
        } else {
            None
        };
        let t = Instant::now();
        let mut columns = 0usize;
        for (_, col, whole) in due {
            if cap > 0 && columns >= cap || !budget.is_zero() && columns > 0 && t.elapsed() >= budget {
                break;
            }
            // Keep each handoff atomic. Permit the first whole column even
            // if it exceeds the byte cap, otherwise it can block forever.
            let bytes = self.col_wait.get(&col).map_or(0, |(_, rs)| rs.iter().map(streaming::mesh_bytes).sum::<usize>());
            if columns > 0 && self.stream_uploads.mesh_bytes + bytes > byte_cap {
                self.stream_uploads.limited = true;
                break;
            }
            let Some((since, mut rs)) = self.col_wait.remove(&col) else { continue };
            self.stream_uploads.mesh_bytes += bytes;
            if !rs.is_empty() {
                columns += 1;
                self.col_stats.note(now.duration_since(since), whole, rs.len());
            }
            for r in rs.drain(..) {
                if self.world.current(&r) && !self.world.shown(r.pos) {
                    self.render.upload_cube(gpu, textures, &r);
                    self.world.mark_shown(r.pos);
                }
            }
            if self.col_spare.len() < 256 && rs.capacity() <= 32 {
                self.col_spare.push(rs);
            }
        }
        let us = t.elapsed().as_micros();
        self.stream_uploads.mesh_us += us;
        self.stream_uploads.column_us += us;
        if let Some(start) = cycles
            && let Some(end) = streaming::thread_cycles()
        {
            *self.stream_uploads.column_cycles.get_or_insert(0) += end.saturating_sub(start);
        }
        self.col_stats
            .frame(columns, t.elapsed(), self.col_wait.len());
        self.col_stats.log();
    }

    /// Starts the terrain over for dimension `dim` (joined, or moved to another dimension).
    fn reset_terrain(&mut self, dim: u32, fwd: &mut Vec<terrain::In>) {
        self.grabbed_body = None;
        self.grab_turn = Vec2::ZERO;
        self.world.clear();
        self.radiance.invalidate();
        self.wires.clear();
        self.meshes.clear();
        self.col_wait.clear();
        self.col_spare.clear();
        self.landings.clear();
        self.weather_override = None;
        self.front = None;
        self.weather_drift = glam::DVec2::ZERO;
        self.spray = 0.0;
        self.wet = 0.0;
        self.puddles = 0.0;
        self.snowing = 0.0;
        self.snow_fraction = 0.0;
        self.snow_line = SNOW_LINE_NONE;
        self.snow_cover = 0.0;
        self.fog = 0.0;
        self.dust = 0.0;
        self.wind = Vec2::ZERO;
        self.world.rain_in = None;
        self.lightning.clear();
        self.lightning_seen = (1.0e4, 0.0, 0.0);
        self.gloom = 0.0;
        self.look = Default::default();
        self.wet_sky = Default::default();
        self.sounds.clear();
        self.soundscape = acoustics::Soundscape::default();
        self.world.dim = dim;
        self.terrain_resets += 1;
        self.terrain_view = (IVec3::MAX, 0);
        // chiacraft (cube-ground, 12-08): the server's `LodFar` for `dim` follows; no guesses till it
        // comes (`core:import_wait_ms`).
        lod::forget_import(dim);
        fwd.push(terrain::In::Reset { dim, seed: self.seed });
    }

    /// Distant terrain: tiles shown, made, their quads, asked for and not back.
    pub fn lod_stats(&self) -> (usize, usize, usize, usize) {
        let (made, quads) = self.render.lod_counts();
        (self.render.lod_draw.len(), made, quads, self.lod.pending())
    }

    /// Light around the player made again from nothing, as far as the view reaches.
    pub fn relight(&mut self) {
        let center = crate::world::cube_of(self.player.pos.floor().as_ivec3());
        let _ = self
            .terrain
            .tx
            .send(terrain::In::Relight { center, reach: self.view_radius + 2 });
    }

    /// Meshes still to come or to upload.
    pub fn pending_meshes(&self) -> usize {
        self.world.pending_meshes() + self.meshes.len()
    }

    /// chiacraft (ci-snow-load): meshes still to come or to upload of cubes never drawn: a
    /// world's first load (`Running::load_state`); drawn cubes meshed again don't hold it.
    pub fn first_meshes_pending(&self) -> usize {
        self.world.first_meshes_pending()
            + self
                .meshes
                .iter()
                .filter(|m| !self.world.shown(m.pos))
                .count()
    }

    /// chiacraft (v64-speed): whether any of `first_meshes_pending` is left, stopping at the first
    /// one: counting them all went through every mesh waiting to be taken in (2.26 million, most
    /// made again since, at view 64) on every check, several a frame (`Running::load_state`).
    pub fn any_first_meshes_pending(&self) -> bool {
        self.world.any_first_meshes_pending() || self.meshes.iter().any(|m| !self.world.shown(m.pos))
    }

    /// chiacraft: meshes made and not yet taken in, for the slow-load log.
    pub fn meshes_waiting(&self) -> usize {
        self.meshes.len()
    }

    /// The key that swaps what is in the two hands.
    fn swap_hands(&mut self, input: &Input) {
        if input.captured && !self.mode.has(crate::tag_bits::game_mode::NO_INTERACT) && self.pressed_without_helm(input, "core:swap_hands")
        {
            self.conn.send(ToServer::SwapHands);
        }
    }

    pub fn close_menu(&mut self) {
        self.drag = None;
        self.sweep.clear();
        self.picking.clear();
        if let Some(menu) = self.menu.take().filter(|m| m.window != 0) {
            self.conn.send(ToServer::CloseMenu(menu.window));
        }
    }

    pub fn update(&mut self, gpu: &mut dyn Backend, textures: &GameTextures, input: &mut Input, dt: f64) {
        // The server ended the sprint (no food, say): a toggle or a double tap has to be pressed again.
        if std::mem::take(&mut self.sprint_stopped) {
            input.stop("core:sprint");
        }
        let m = self.camera_mode();
        use crate::input::context as k;
        input.muted = if m.has(crate::tag_bits::camera::DETACHED) { k::MOVEMENT | k::RIDING } else { 0 }
            | if m.has(crate::tag_bits::camera::NO_INTERACT) { k::HANDS } else { 0 };
        let input = &*input;
        crate::diag::end_parts();
        let p = crate::diag::part("messages and terrain");
        let was_joined = self.joined;
        self.take_messages(dt);
        self.tell_entry_progress();
        self.watch_landing();
        drop(p);
        // chiacraft (lod-flight, 12-07): the update's steps between the named parts are parts
        // too, so a slow frame names all of its update.
        let p = crate::diag::part("controls and effects");
        self.world.log_light_census();
        // The frame that receives the welcome may include time spent loading.
        let dt = if !was_joined && self.joined { 0.0 } else { dt };
        self.read_look(input);
        self.read_controls(input);
        self.fly_speed(input);
        self.select_slot(input);
        self.ease_camera(input, dt);
        let moved = self.animate_player(input, dt);
        self.frame_dt = dt as f32;
        self.weather_effects(dt as f32);
        self.lightning.advance();
        // Night vision comes and goes over about half a second, not at once.
        let night = self
            .attribute(crate::registry::attr::NIGHT_VISION)
            .clamp(0.0, 1.0);
        self.night_vision += (night - self.night_vision) * (dt as f32 * 4.0).min(1.0);
        self.sync_me();
        let all = self.pressed_without_helm(input, "core:drop_all");
        if (all || self.pressed_without_helm(input, "core:drop")) && !self.mode.has(crate::tag_bits::game_mode::NO_INTERACT) {
            self.conn.send(ToServer::Drop { all });
        }
        if self.pressed_without_helm(input, "core:inventory") && input.captured {
            self.conn.send(ToServer::OpenInventory);
        }
        drop(p);
        let p = crate::diag::part("physics, camera, act");
        let moved_for = self.step_physics(input, dt);
        // Where the camera goes by: placed before the physics step, the body would trail it by
        // part of a tick and catch up on each tick.
        let pos = self.smooth_pos();
        (self.me.pos, self.me.target) = (pos, pos);
        self.update_camera(input, dt as f32);
        let look = self.aim(input);
        self.act(input, dt, look);
        self.send_move(dt);
        drop(p);
        let p = crate::diag::part("entities");
        self.animate_entities(dt);
        drop(p);
        let p = crate::diag::part("motion, chipping");
        if moved_for != 0.0 {
            self.motion_effects(moved_for);
        }
        self.chip_block(dt);
        drop(p);
        let p = crate::diag::part("particles");
        self.particles.update(dt as f32);
        drop(p);
        // Its steps go by how far it walks on the ground (`entity_effects`).
        if self.player.on_ground && !self.player.flying && !self.mode.has(crate::tag_bits::game_mode::HIDDEN) {
            self.me.walked += moved;
        }
        self.me.hurt = (self.me.hurt - dt as f32).max(0.0);
        self.dead_for = self.dead.then(|| self.dead_for.unwrap_or(0.0) + dt as f32);
        self.hotbar = self.inventory[..content().game.player_layout.hotbar as usize]
            .iter()
            .map(|s| if s.is_empty() { 0 } else { s.item | (s.count.min(255) << 24) })
            .collect();

        self.upload_meshes(gpu, textures);
    }

    fn take_messages(&mut self, dt: f64) {
        // Smoothed: from one frame alone, a quick frame gave the next a long budget, which made
        // it slow, and so on.
        self.rest += (dt - self.spent - self.rest) * 0.1;
        let budget = ((frame_target() - self.rest) / 2.0).clamp(MIN_BUDGET, MAX_BUDGET);
        self.budget = std::time::Duration::from_secs_f64(budget);
        // chiacraft (v64-speed): frames far over the target (a view of 64 loading draws at 3-11 fps)
        // left the uploads their 2 ms floor, 2 % of a frame, while tens of thousands of finished
        // meshes waited: with many waiting they take a share of the frame's rest instead, so the
        // view fills in a fraction of the time and a frame grows by that share at most.
        let upload = if self.meshes.len() > UPLOAD_BACKLOG { budget.max(self.rest * UPLOAD_SHARE).min(UPLOAD_MAX) } else { budget };
        self.upload_budget = std::time::Duration::from_secs_f64(upload);
        let t = Instant::now();
        self.receive();
        self.spent = t.elapsed().as_secs_f64();
        if let Some(o) = &mut self.tick_offset {
            *o += (self.offset_target - *o).clamp(-0.05 * dt, 0.05 * dt);
        }
    }

    fn read_look(&mut self, input: &Input) {
        if input.captured && input.muted & crate::input::context::MOVEMENT == 0 {
            let sens = 0.0022 * input.sensitivity;
            let look = input.mouse_delta.y * sens * if input.invert_y { -1.0 } else { 1.0 };
            if self.grabbed_body.is_some() && content().body_grab_tool(self.held(), self.mode) && self.held_without_helm(input, "core:use")
            {
                self.grab_turn += Vec2::new(input.mouse_delta.x * sens, look);
                return;
            }
            self.player.yaw -= input.mouse_delta.x * sens;
            self.player.pitch = (self.player.pitch - look).clamp(-1.55, 1.55);
        }
    }

    /// Flying goes on and off where the game mode lets it; on a mount the dismount key gets off.
    fn read_controls(&mut self, input: &Input) {
        let active = self
            .helm_pilot
            .as_mut()
            .filter(|p| self.me.vehicle == Some((p.mount, 0)));
        let world = input.captured && !self.dead;
        let exit = active.as_ref().and_then(|p| p.profile.exit);
        let dismount = exit.map_or_else(|| input.pressed("core:dismount"), |key| input.pressed_key(key));
        if self.me.vehicle.is_some() && world && dismount {
            self.conn.send(ToServer::Dismount);
        }
        if let Some(p) = active {
            let mut held = 0;
            let mut pulses = 0;
            if world && !dismount {
                for (i, bind) in p.profile.output.iter().enumerate() {
                    if let Some(bind) = bind.filter(|b| input.active_key(b.key)) {
                        held |= 1 << i;
                        if matches!(bind.key, crate::input::Key::Wheel(_)) {
                            pulses |= 1 << i;
                        }
                    }
                }
            }
            if held != p.held || pulses != 0 {
                p.held = held;
                self.conn
                    .send(ToServer::HelmHeld { mount: p.mount, controller: p.controller, held });
            }
        }
        if self.can_fly() && input.captured && self.pressed_without_helm(input, "core:fly") {
            self.player.flying = !self.player.flying;
        }
    }

    fn pressed_without_helm(&self, input: &Input, action: &str) -> bool {
        self.action_without_helm(input, action, true)
    }

    fn held_without_helm(&self, input: &Input, action: &str) -> bool {
        self.action_without_helm(input, action, false)
    }

    fn action_without_helm(&self, input: &Input, action: &str, pressed: bool) -> bool {
        let pilot = self.active_helm_pilot();
        input.read_except(action, pressed, false, |key| {
            pilot.is_some_and(|p| p.profile.exit == Some(key) || p.profile.output.iter().flatten().any(|b| b.key == key))
        }) != 0.0
    }

    pub(crate) fn active_helm_pilot(&self) -> Option<&crate::controller::Pilot> {
        self.helm_pilot
            .as_ref()
            .filter(|p| self.me.vehicle == Some((p.mount, 0)))
    }

    /// How fast a spectator flies.
    fn fly_speed(&mut self, input: &Input) {
        let by = if input.pressed("core:fly_faster") {
            1.25
        } else if input.pressed("core:fly_slower") {
            0.8
        } else {
            return;
        };
        if input.captured && self.mode.has(crate::tag_bits::game_mode::NO_INTERACT) {
            self.player.fly_speed = (self.player.fly_speed * by).clamp(0.1, 10.0);
        }
    }

    fn select_slot(&mut self, input: &Input) {
        if self.mode.has(crate::tag_bits::game_mode::NO_INTERACT) {
            return;
        }
        let old = self.selected;
        // In a screen the number keys belong to it (swapping slots with the hotbar).
        if input.captured {
            for (i, action) in crate::input::HOTBAR
                .into_iter()
                .enumerate()
                .take(content().game.player_layout.hotbar as usize)
            {
                if input.pressed(action) {
                    self.selected = i;
                }
            }
        }
        let step =
            self.pressed_without_helm(input, "core:hotbar_next") as i32 - self.pressed_without_helm(input, "core:hotbar_prev") as i32;
        if input.captured && step != 0 {
            self.selected = (self.selected as i32 + step).rem_euclid(content().game.player_layout.hotbar.max(1) as i32) as usize;
        }
        if old != self.selected {
            self.conn.send(ToServer::Select(self.selected as u32));
        }
        let held = self
            .inventory
            .get(self.selected)
            .copied()
            .unwrap_or_default();
        if (held.item, held.data) != (self.held_name.0.item, self.held_name.0.data) || old != self.selected {
            self.held_name = (held, Instant::now());
        }
    }

    /// Eye and view widen or drop over a few frames like vanilla, not in one jump.
    fn ease_camera(&mut self, input: &Input, dt: f64) {
        let k = (dt * 12.0).min(1.0);
        let eye_target = self.player.dims().eye;
        self.player.eye += (eye_target - self.player.eye) * k;
        // Running as it does, not the key held: no wider view too hungry to sprint.
        let wider = if self.player.flying { 0.1 } else { 0.0 } + if self.player.sprinting { 0.15 } else { 0.0 };
        let fov_target = 1.0 + wider * self.fov_effects;
        self.player.fov_mul += (fov_target - self.player.fov_mul) * k as f32;
        self.player.zoom += (self.attribute(crate::registry::attr::FOV) - self.player.zoom) * k as f32;
        self.camera_keys(input);
    }

    /// The player's body, the camera's bob and the hand in first person. Returns how far it
    /// walked.
    fn animate_player(&mut self, input: &Input, dt: f64) -> f32 {
        let (moved, speed) = self.animate_walk(dt);
        self.animate_bob(moved, speed, dt);
        self.animate_hand(input, dt);
        moved
    }

    /// Walking (limbs, turning, steps) is motion in the frame of what the player stands on.
    /// Returns how far it walked and how fast.
    fn animate_walk(&mut self, dt: f64) -> (f32, f32) {
        let t = (self.accum / STEP).clamp(0.0, 1.0);
        // Walking is how its place changes on what it stands on, not how that goes.
        let (now, frame) = match self.player.riding {
            Some((b, before, rel)) => (before.lerp(rel, t), Some(b)),
            None => (self.smooth_pos(), None),
        };
        // Getting on or off isn't a step.
        let walked_by = if frame == self.last_frame { now - self.last_smooth } else { DVec3::ZERO };
        let moved = walked_by.with_y(0.0).length().min(2.0) as f32;
        (self.last_smooth, self.last_frame) = (now, frame);
        let k = (dt * 15.0).min(1.0) as f32;
        let body = self.me.body_yaw + angle_diff(self.me.body_target, self.me.body_yaw) * k;
        self.me.body_yaw = self.player.yaw - angle_diff(self.player.yaw, body);
        // That move is the last frame's: physics runs after this. By this frame's time, uneven frames
        // made the speed jump up and down and the bob settle far too low.
        let speed = moved / std::mem::replace(&mut self.moved_over, dt as f32).max(1e-4);
        // Limbs swing with horizontal speed in the air too, like vanilla.
        crate::model::walk_limbs(&mut self.me.walk, &mut self.me.swing, speed, dt as f32);
        self.me.crouched = fade_pose(self.me.crouched, self.player.pose == Pose::CROUCH, dt as f32);
        (moved, speed)
    }

    fn animate_bob(&mut self, moved: f32, speed: f32, dt: f64) {
        // Vanilla's: swimming doesn't bob, even touching the bottom.
        let walking = self.player.on_ground && !self.player.flying && self.player.pose.def().bob && !self.dead;
        // Vanilla: amplitude follows the per-tick speed capped at 0.1, eased by 0.4 per tick.
        self.walk_dist += moved * 0.6;
        let target = if walking { (speed * crate::world::TICK as f32).min(0.1) } else { 0.0 };
        self.bob += (target - self.bob) * (1.0 - 0.6f32.powf(dt as f32 * crate::world::TPS as f32));
        // It eases forever otherwise, and a still picture should be still.
        if target == 0.0 && self.bob < 1e-5 {
            self.bob = 0.0;
        }
    }

    /// Swings, the held item going down and coming up when it changes, and the hand lagging
    /// behind the view.
    fn animate_hand(&mut self, input: &Input, dt: f64) {
        let spectator = self.mode.has(crate::tag_bits::game_mode::NO_INTERACT);
        advance_swing(&mut self.hand_swing, dt as f32);
        self.swap_hands(input);
        // A use swings only when the server says it did something (`ToClient::Swing`).
        if input.captured
            && !spectator
            && (self.pressed_without_helm(input, "core:attack")
                || (self.held_without_helm(input, "core:attack") && self.breaking.is_some()))
        {
            self.swing_arm();
        }
        // Vanilla's 0.4 per tick: the old item goes down, the new one comes up. More of the same
        // item (a count or damage change) is not a change.
        let held = self.held();
        let same = crate::content::same_in_hand(held, self.hand_stack);
        self.swing_since += dt as f32;
        if !crate::content::same_in_hand(held, self.swing_held) {
            self.swing_since = 0.0;
        }
        self.swing_held = held;
        self.player.using = self.using.is_some();
        let step = dt as f32 * 0.4 * crate::world::TPS as f32;
        // The hand dips after a swing and comes back up as it charges (vanilla's strength cubed).
        let up = if same { self.swing_strength().powi(3) } else { 0.0 };
        self.hand_height += (up - self.hand_height).clamp(-step, step);
        if same || self.hand_height < 0.1 {
            self.hand_stack = held;
        }
        let k_lag = 1.0 - 0.5f32.powf(dt as f32 * crate::world::TPS as f32);
        self.hand_view.0 += (self.player.pitch - self.hand_view.0) * k_lag;
        self.hand_view.1 += angle_diff(self.player.yaw, self.hand_view.1) * k_lag;
        // Both ease forever otherwise, and a still picture should be still.
        if (self.player.pitch - self.hand_view.0).abs() < 1e-5 {
            self.hand_view.0 = self.player.pitch;
        }
        if angle_diff(self.player.yaw, self.hand_view.1).abs() < 1e-5 {
            self.hand_view.1 = self.player.yaw;
        }
    }

    fn step_physics(&mut self, input: &Input, dt: f64) -> f64 {
        let c = content();
        let world = &self.world;
        let block = world::SeenCells { world, air_if_missing: false };
        // Walking waits for the ground under the player to arrive; flying goes on, taking cubes
        // that are not here yet for air (the next ones are usually on their way).
        let flying = self.player.flying || self.player.noclip;
        let ready = self.joined
            && !self.dead
            && (flying
                || world
                    .block_or_air(self.player.pos.floor().as_ivec3())
                    .is_some());
        // The clock bodies are predicted by runs on while the player waits, or they would stop.
        let mut ambient_steps = 0;
        if self.joined {
            let air_if_missing = world::SeenCells { world, air_if_missing: true };
            self.accum += dt.min(0.25);
            while self.accum >= STEP {
                self.accum -= STEP;
                self.since_time = (self.since_time + STEP * self.tick_rate).min(crate::world::TPS as f64);
                ambient_steps += 1;
                // A rider is where it is on its body: if moves arrived late and the body's past
                // changed, the rider moves with it, not over the deck.
                if let Some(e) = self.player.riding.and_then(|(b, _, now)| {
                    self.entities
                        .get(&b)
                        .map(|e| e.known(self.body_tick(self.body_clock)).to_world(now))
                }) {
                    self.player.pos = e;
                }
                self.player.prev = self.player.pos;
                input.count_ticks(&mut self.key_ticks);
                let flying = self.player.flying || self.player.noclip;
                let gravity = c.dims[world.dim as usize].gravity as f64;
                // Solid bodies at this step (predicted like the server moves them) and soft
                // ones nudging the player aside.
                self.body_clock += STEP;
                let at = self.body_tick(self.body_clock);
                // Bodies move by the server's ticks, this step by its own clock.
                let step_ticks = STEP * self.tick_rate;
                let mut bodies = Vec::new();
                let mut dry = Vec::new();
                let mut push = DVec3::ZERO;
                for (&id, e) in &self.entities {
                    let k = &c.game.entities[e.kind as usize];
                    if !e.is_body() {
                        continue;
                    }
                    // A leaning body (chiacraft) is only drawn.
                    if k.is(crate::tag_bits::entity::SOLID) && e.lean.is_some() {
                        continue;
                    }
                    if k.is(crate::tag_bits::entity::SOLID) {
                        let (now, before) = (e.known(at), e.known(at - step_ticks));
                        if !e.dry_boxes.is_empty() {
                            dry.push((now, e.dry_boxes.as_slice()));
                        }
                        let physics::Dims { half_width: hw, height: h, .. } = e.dims();
                        let built = e.structure.as_deref().map(|s| s as &dyn physics::Blocks);
                        bodies.extend(physics::Body::of(id, k, now, (hw, h), before, built));
                    } else if k.is(crate::tag_bits::entity::PUSHABLE) {
                        let d = self.player.pos - e.pos;
                        let (theirs, mine) = (e.dims(), self.player.dims());
                        let reach = theirs.half_width + mine.half_width;
                        if d.x.abs() < reach && d.z.abs() < reach && d.y < theirs.height && -d.y < mine.height {
                            push += physics::nudge(d);
                        }
                    }
                }
                if !ready {
                    continue;
                }
                // On a mount the seat carries it; in one that steers its keys move the mount.
                if let Some((mount, seat)) = self.me.vehicle {
                    let moved = ride_step(
                        &self.entities,
                        &mut self.player,
                        &mut self.drive,
                        &mut self.conn,
                        &crate::input::Keys { input, ticks: &self.key_ticks, raw: false },
                        &block,
                        gravity,
                        &bodies,
                        mount,
                        seat,
                    );
                    drop(bodies);
                    if let (Some((pos, yaw)), Some(e)) = (moved, self.entities.get_mut(&mount)) {
                        (e.pos, e.target, e.yaw, e.target_yaw) = (pos, pos, yaw, yaw);
                    }
                    self.me.body_target = physics::turn_body(self.me.body_target, self.player.yaw, DVec3::ZERO);
                    continue;
                }
                if !flying {
                    self.player.vel += push;
                }
                // Out of any block it overlaps, before moving: movement doesn't clip against what
                // the box is already inside (`physics::push_out`). From where it was too, so the
                // eyes don't pass through the block on the way (`smooth_pos`).
                // The same cells the move goes by: flying takes cubes not here yet for air.
                if !self.player.noclip {
                    let d = self.player.dims();
                    let out = if flying {
                        physics::push_out(c, &air_if_missing, self.player.pos, d.half_width, d.height)
                    } else {
                        physics::push_out(c, &block, self.player.pos, d.half_width, d.height)
                    };
                    if let Some(out) = out {
                        (self.player.pos, self.player.prev) = (out, out);
                    }
                }
                if flying {
                    let seen = physics::ObservedCells { cells: air_if_missing, dry: &dry, bodies: &bodies };
                    step_player(&mut self.player, input, &seen, gravity, &bodies);
                } else {
                    let seen = physics::ObservedCells { cells: block, dry: &dry, bodies: &bodies };
                    step_player(&mut self.player, input, &seen, gravity, &bodies);
                }
                let entities = &self.entities;
                let p = &self.player;
                self.player.riding = p.support.and_then(|b| {
                    entities
                        .get(&b)
                        .map(|e| (b, e.known(at - step_ticks).to_local(p.prev), e.known(at).to_local(p.pos)))
                });
                // The body turns by the tick, as the server turns it from these moves.
                let walked = self
                    .player
                    .riding
                    .map_or(self.player.pos - self.player.prev, |(_, before, now)| now - before);
                self.me.body_target = physics::turn_body(self.me.body_target, self.player.yaw, walked);
                if crate::log::on(crate::log::Channel::Physics, log::Level::Trace) {
                    let p = &self.player;
                    let feet = p.pos.floor().as_ivec3() - glam::IVec3::Y;
                    log::trace!(
                        target: "physics",
                        "pos {:.4} {:.4} {:.4} vel {:.4} {:.4} {:.4} ground {} liquid {} crouch {} fly {} below {}",
                        p.pos.x, p.pos.y, p.pos.z, p.vel.x, p.vel.y, p.vel.z, p.on_ground, p.in_liquid, p.pose == Pose::CROUCH, p.flying,
                        world.block_or_air(feet).map_or("unloaded".to_string(), |s| c.state_name(s))
                    );
                }
            }
        }
        for _ in 0..ambient_steps {
            self.ambient();
        }
        f64::from(ambient_steps) * STEP
    }

    /// What the crosshair is on. Returns where the eye looks.
    fn aim(&mut self, input: &Input) -> DVec3 {
        let c = content();
        let spectator = self.mode.has(crate::tag_bits::game_mode::NO_INTERACT);
        // From the eye as drawn, the moment structures are drawn at too, so a block on a
        // structure the player rides stays the one aimed at.
        let from = if self.camera_has(crate::tag_bits::camera::AIM) { self.cameras.shown } else { self.camera() };
        let (eye, look) = (from.pos, from.forward().as_dvec3());
        use crate::registry::attr::{BLOCK_REACH, ENTITY_REACH};
        let reach = self.attribute(BLOCK_REACH) as f64;
        self.target = if spectator { None } else { self.raycast(eye, look, reach) };
        // chiacraft (G1): the block aimed at is read as it really is (breaking, picking, its hit
        // sound): its cube's buried ores go in first, if they still wait (`phase_b`).
        if let Some(h) = self.target.filter(|h| h.frame == 0) {
            let cube = crate::world::cube_of(h.block);
            if let Some(cells) = phase_b::force(cube) {
                self.world.swap(cube, &cells);
            }
        }
        // Vanilla's: whichever comes first along the look is all that is aimed at.
        let block_dist = self.target.map_or(f64::INFINITY, |h| h.dist);
        self.target_entity =
            if spectator { None } else { self.pick_entity(eye, look, block_dist.min(self.attribute(ENTITY_REACH) as f64)) };
        if self.target_entity.is_some() {
            self.target = None;
        }
        if input.captured && !spectator && self.pressed_without_helm(input, "core:pick") {
            // In creative a mob gives its egg, there being no other way to get what stands there.
            let egg = || {
                self.target_entity
                    .filter(|_| self.mode.has(crate::tag_bits::game_mode::NO_COSTS))
                    .and_then(|e| c.spawn_egg_of(self.entities.get(&e)?.kind))
            };
            if let Some(item) = self.target.and_then(|h| c.pick_item(h.state)).or_else(egg) {
                let hotbar = &self.inventory[..content().game.player_layout.hotbar as usize];
                // Already in the hotbar: select it. Otherwise creative fills an empty slot first.
                let slot = hotbar
                    .iter()
                    .position(|s| s.item == item && !s.is_empty())
                    .or_else(|| {
                        (self.mode.has(crate::tag_bits::game_mode::NO_COSTS) && !hotbar[self.selected].is_empty())
                            .then(|| hotbar.iter().position(|s| s.is_empty()))
                            .flatten()
                    });
                if let Some(i) = slot.filter(|&i| i != self.selected) {
                    self.selected = i;
                    self.conn.send(ToServer::Select(i as u32));
                }
                if !hotbar.iter().any(|s| s.item == item && !s.is_empty()) {
                    self.conn.send(ToServer::Pick { item });
                }
            }
        }
        look
    }

    fn move_message(&self, landed: bool, jumped: bool) -> ToServer {
        // On the ground the next physics step already has gravity queued.
        let vel = if self.player.on_ground { self.player.vel.with_y(0.0) } else { self.player.vel };
        ToServer::Move {
            jumped,
            frame: self.player.riding.map(|(b, _, now)| (b, now)),
            pos: self.player.pos,
            vel: vel * crate::world::TPS as f64,
            yaw: self.player.yaw,
            pitch: self.player.pitch,
            on_ground: landed || self.player.on_ground || self.player.flying,
            pose: self.player.pose,
            sprint: self.player.sprinting,
            flying: self.player.flying,
        }
    }

    /// The server hears every action go down and up (`event::KEY`), what the world has of the
    /// input: none while a screen has it.
    fn send_keys(&mut self, input: &Input, send_look: &mut LookOnce) {
        let keys = &content().game.keys;
        self.keys_down.resize(keys.len(), false);
        let (mut down, mut up) = (Vec::new(), Vec::new());
        let world = input.captured && !self.dead;
        for (i, k) in keys.iter().enumerate() {
            let now = world && input.held(&k.name);
            if now != self.keys_down[i] {
                self.keys_down[i] = now;
                if now { down.push(i as u32) } else { up.push(i as u32) }
            } else if !now && world && input.pressed(&k.name) {
                // Down and up within a frame (a wheel notch, a tap): both still count.
                down.push(i as u32);
                up.push(i as u32);
            }
        }
        if self.joined && !(down.is_empty() && up.is_empty()) {
            if up.iter().any(|&key| keys[key as usize].name == "core:use") {
                send_look.send(&mut self.conn);
            }
            self.conn.send(ToServer::Keys { down, up });
        }
    }

    fn act(&mut self, input: &Input, dt: f64, look: DVec3) {
        self.placement_preview = None;
        self.break_delay -= dt as f32;
        // Only for the frame right after a break (`break_waits`), wherever this one looks.
        let broke_last_frame = std::mem::take(&mut self.broke_last_frame);
        self.melee_recovery -= dt as f32 * self.tick_rate as f32;
        self.use_delay -= dt as f32;
        // The server judges actions by where the player looks, which it only hears 20 times a
        // second: a turn made just before a click must arrive first.
        let mut send_look = LookOnce(
            self.joined
                .then(|| self.move_message(self.player.landed, false)),
        );
        self.send_keys(input, &mut send_look);
        let grab_tool = content().body_grab_tool(self.held(), self.mode);
        if self.grabbed_body.is_some() && (!grab_tool || !input.captured || self.dead) {
            self.grabbed_body = None;
            self.grab_turn = Vec2::ZERO;
            self.conn.send(ToServer::ReleaseBody);
        }
        if !input.captured || self.dead {
            self.breaking = None;
            return;
        }
        if self.pressed_without_helm(input, crate::input::PLACEMENT_MODE) {
            self.by_face_placement = !self.by_face_placement;
        }
        if grab_tool {
            self.breaking = None;
            if self.pressed_without_helm(input, "core:attack") {
                send_look.send(&mut self.conn);
                self.conn.send(ToServer::GrabBody);
            }
            return;
        }
        if !self.hide_gui {
            self.placement_preview = self.target.and_then(|hit| {
                let at = self.hit_point(&hit, hit.block);
                let (p, part) = self.placement_target(&hit, at, look.as_vec3().to_array(), input.held("core:sneak"))?;
                self.can_preview_placement(hit.frame, p, part)
                    .then_some((hit.frame, p, part))
            });
        }
        self.attack(input, dt, &mut send_look, broke_last_frame);
        self.use_held(input, dt, look, &mut send_look);
    }

    fn attack(&mut self, input: &Input, dt: f64, send_look: &mut LookOnce, broke_last_frame: bool) {
        let c = content();
        let target = self.target;
        self.refused_break = self
            .refused_break
            .filter(|&r| self.held_without_helm(input, "core:attack") && target.is_some_and(|h| (h.frame, h.origin) == r));
        let keeps = (self.mode.has(crate::tag_bits::game_mode::INSTANT_BREAK) && c.no_creative_break(self.held().item))
            || self.mode.has(crate::tag_bits::game_mode::NO_BREAK);
        let refused = keeps || self.refused_break.is_some();
        let item_attack = c
            .items
            .get(self.held().item as usize)
            .is_some_and(|item| item.on_attack.is_some());
        if item_attack {
            if self.pressed_without_helm(input, "core:attack") {
                send_look.send(&mut self.conn);
                self.conn.send(ToServer::Attack(crate::net::ITEM_ATTACK));
            }
            self.breaking = None;
        } else if self.held_without_helm(input, "core:attack") {
            if let Some(id) = self.target_entity {
                // A hit is a press, as often as you like; holding hits nothing. How much it
                // does depends on how charged the swing was.
                if self.pressed_without_helm(input, "core:attack") {
                    send_look.send(&mut self.conn);
                    self.melee_recovery =
                        crate::content::melee_recovery(c, self.me.kind, &self.held(), self.attribute(crate::registry::attr::ATTACK_SPEED))
                            as f32;
                    self.conn.send(ToServer::Attack(id));
                    self.conn.send(ToServer::Swing);
                    self.swing_since = 0.0;
                }
                self.breaking = None;
            } else if refused || self.melee_recovery > 0.0 {
                self.breaking = None;
            } else if let Some(hit) = self.target {
                use crate::registry::attr as a;
                let speed = self.attribute(a::MINING_SPEED)
                    * if self.eye_liquid().is_some() { self.attribute(a::SUBMERGED_MINING_SPEED) } else { 1.0 }
                    * if self.player.on_ground { 1.0 } else { self.attribute(a::AIRBORNE_MINING_SPEED) };
                let creative = self.mode.has(crate::tag_bits::game_mode::INSTANT_BREAK);
                let rate = c.mining_rate(hit.state, &self.held(), speed, creative);
                let target = (hit.frame, hit.origin, hit.part());
                let done = match self.breaking {
                    Some((f, p, v)) if (f, p) == (hit.frame, hit.origin) && self.breaking_part == hit.part() => v,
                    _ => 0.0,
                };
                self.breaking_part = hit.part();
                let progress = if rate >= 1.0 { 1.0 } else { done + dt as f32 * self.tick_rate as f32 * rate };
                let waiting = break_waits(
                    self.break_delay,
                    self.last_break == Some(target),
                    creative,
                    self.pressed_without_helm(input, "core:attack"),
                    broke_last_frame,
                );
                if progress >= 1.0 && !waiting {
                    send_look.send(&mut self.conn);
                    let at = self.hit_point(&hit, hit.origin);
                    self.conn
                        .send(ToServer::Break { pos: hit.origin, part: hit.part(), face: hit.face, hit: at, frame: hit.frame });
                    let after = c.states[hit.state as usize]
                        .piece_hit((glam::Vec3::from_array(at) - hit.part().shift().as_vec3()).to_array(), hit.face)
                        .map_or(crate::content::AIR, |p| p.left);
                    if let Some(space) = self.space_mut(hit.frame)
                        && space.layout(hit.origin).offsets.is_empty()
                        && space.layout(hit.origin).covers.is_empty()
                        && c.states[hit.state as usize].cells.is_empty()
                    {
                        space.replace_part(hit.origin, hit.state, after);
                    }
                    self.breaking = None;
                    self.last_break = Some(target);
                    self.break_delay = 0.25;
                    self.broke_last_frame = true;
                    self.swing_arm();
                } else if rate < 1.0 {
                    self.breaking = Some((hit.frame, hit.origin, progress.min(1.0)));
                } else {
                    // Instant breaks (creative, grass) show no cracks while the next waits.
                    self.breaking = None;
                }
            } else {
                self.breaking = None;
            }
        } else {
            self.breaking = None;
        }
        // Hitting nothing still spends the swing.
        if !item_attack && self.pressed_without_helm(input, "core:attack") && self.target_entity.is_none() && self.target.is_none() {
            self.conn.send(ToServer::Swing);
            self.swing_since = 0.0;
        }
        // The server times mining too, and shows the cracks to the others.
        let mining = self.breaking.map(|(f, p, _)| (f, p, self.breaking_part));
        if mining != self.told_mining {
            self.told_mining = mining;
            if mining.is_some() {
                send_look.send(&mut self.conn);
            }
            self.conn.send(match mining {
                Some((frame, pos, part)) => ToServer::StartBreak { pos, part, frame },
                None => ToServer::StopBreak,
            });
        }
    }

    /// Where the crosshair is on what it hit, from the corner of `cell`.
    fn hit_point(&self, hit: &crate::physics::Hit, cell: IVec3) -> [f32; 3] {
        let at = self
            .frame_place(hit.frame)
            .to_local(self.camera().pos + self.camera().forward().as_dvec3() * hit.dist);
        (at - cell.as_dvec3()).as_vec3().to_array()
    }

    /// Whether the ground around the player is drawn, columns `reach` cubes about: what a
    /// picture of the world is needed for no longer (the rest comes in from far away, as it does
    /// anyway).
    pub fn near_shown(&self, reach: i32) -> bool {
        let at = crate::world::cube_of(self.player.pos.floor().as_ivec3());
        let view = crate::world::View::around(at, self.view_radius, 0);
        self.has_world()
            && (-reach..=reach).all(|x| {
                (-reach..=reach).all(|z| {
                    let column = at + IVec3::new(x, 0, z);
                    !view.column(column)
                        || self
                            .world
                            .column_shown(glam::IVec2::new(column.x, column.z), self.seed, false)
                })
            })
    }

    pub(crate) fn lod_ready_for_entry(&self) -> bool {
        self.lod.ready_for_entry(self.world.dim, self.seed)
    }

    fn placement_target(&self, hit: &Hit, at: [f32; 3], look: [f32; 3], sneak: bool) -> Option<(IVec3, crate::world::placement::Part)> {
        let c = content();
        let held = self.held();
        let state = c
            .items
            .get(held.item as usize)
            .and_then(|i| i.block)
            .filter(|_| !held.is_empty() && !self.mode.has(crate::tag_bits::game_mode::NO_PLACE))?;
        // A block that takes the click itself goes first.
        let clicked = c.block_of(hit.state);
        if clicked.usable() && (!sneak || clicked.sneak_use == weft_abi::sneak_use::ALWAYS) {
            return None;
        }
        let replaceable = |s: u32| c.states[s as usize].flags & bf::REPLACEABLE != 0;
        let space = self.space(hit.frame)?;
        let main = space.block_or_air(hit.block)?;
        let replacing = space
            .layout(hit.block)
            .parts(main)
            .all(|v| replaceable(v.state));
        let transform = self.frame_place(hit.frame);
        let look = transform
            .vector_to_local(glam::Vec3::from_array(look).as_dvec3())
            .as_vec3()
            .to_array();
        let (p, part, _) = physics::placement(
            c,
            state,
            hit.block,
            hit.part().in_cell(hit.block - hit.origin),
            hit.face,
            at,
            look,
            replacing,
            self.by_face_placement,
        )?;
        Some((p, part))
    }

    fn can_preview_placement(&self, frame: u64, p: IVec3, part: crate::world::placement::Part) -> bool {
        use crate::content::{Then, When};
        let c = content();
        let Some(space) = self.space(frame) else { return false };
        let st = &c.states[part.state as usize];
        let def = c.block_of(part.state);
        if !std::iter::once(IVec3::ZERO)
            .chain(part.footprint(c).iter().copied())
            .all(|d| {
                space.block_or_air(p + d).is_some_and(|main| {
                    space.layout(p + d).parts(main).all(|other| {
                        c.may_share(part.state, other.state)
                            || !part.in_cell(d).overlaps(other, c)
                            || (def.cb.merge.is_some()
                                && other.owner(p + d).0 == p
                                && other.offset == part.in_cell(d).offset
                                && c.states[other.state as usize].block == st.block)
                            || (c.states[other.state as usize].flags & bf::REPLACEABLE != 0
                                && c.states[other.state as usize].block != st.block)
                    })
                })
            })
        {
            return false;
        }
        let ask = crate::conditions::Ask {
            pos: p.as_dvec3() + DVec3::splat(0.5),
            state: part.state,
            placement: Some((p, part)),
            own_frame: true,
            ..Default::default()
        };
        frame != 0
            || !st.rules.iter().any(|r| {
                matches!(r.when, When::Neighbor(_))
                    && matches!(r.then, Then::Break | Then::Shed(_))
                    && r.cond
                        .is_none_or(|id| crate::conditions::on_client(Some(self), id, &ask))
            })
    }

    /// Predict only a simple replacement. The server always sends back the real cell.
    fn predict_place(&mut self, hit: &Hit, at: [f32; 3], look: [f32; 3], sneak: bool) -> Option<IVec3> {
        use crate::content::{AIR, Then, When};
        let c = content();
        let (p, part) = self.placement_target(hit, at, look, sneak)?;
        let space = self.space(hit.frame)?;
        let replaceable = |s: u32| c.states[s as usize].flags & bf::REPLACEABLE != 0;
        let transform = self.frame_place(hit.frame);
        if part.offset != IVec3::ZERO || !space.layout(p).covers.is_empty() || !space.layout(p).offsets.is_empty() {
            return None;
        }
        let chosen = part.state;
        let st = &c.states[chosen as usize];
        let held_up = st
            .rules
            .iter()
            .any(|r| matches!(r.when, When::Neighbor(_)) && matches!(r.then, Then::Break | Then::Shed(_)));
        if !st.cells.is_empty() || held_up {
            return None;
        }
        space.cube(crate::world::cube_of(p))?;
        if std::iter::once(space.block_or_air(p)?)
            .chain(space.extras(p).iter().copied())
            .any(|s| s != AIR && (!replaceable(s) || c.states[s as usize].liquid.is_some() || c.states[s as usize].block == st.block))
        {
            return None;
        }
        let mut shape = Vec::new();
        physics::boxes(c, chosen, &mut shape);
        let d = self.player.dims();
        let me = physics::Aabb::around(self.player.pos, d.half_width, d.height);
        let at = p.as_dvec3();
        if shape.iter().any(|b| {
            transform
                .box_to_world(physics::Aabb { min: at + DVec3::new(b[0], b[1], b[2]), max: at + DVec3::new(b[3], b[4], b[5]) })
                .intersects(&me)
        }) {
            return None;
        }
        let space = self.space_mut(hit.frame)?;
        space.set_block(p, chosen);
        space.set_layout(p, Default::default());
        Some(p)
    }

    fn preview_crafting_menu(&mut self, block: u32) -> u32 {
        if self.menu.is_some() || self.pending_menu != 0 {
            return 0;
        }
        let c = content();
        let Some(kind) = c.block_of(block).opens else { return 0 };
        let Some((slots, limits)) = crate::server::menu::preview(c, kind, self.player_id, &self.inventory) else { return 0 };
        self.next_menu_request = self.next_menu_request.wrapping_add(1).max(1);
        self.pending_menu = self.next_menu_request;
        self.menu = Some(ClientMenu::new(kind, 0, 0, block, String::new(), slots, limits));
        self.events.push(ClientEvent::OpenMenu);
        self.pending_menu
    }

    fn use_held(&mut self, input: &Input, dt: f64, look: DVec3, send_look: &mut LookOnce) {
        if let Some((held, _)) = &mut self.using {
            *held += dt as f32 * self.tick_rate as f32;
            // The server hears the button go up with the other keys (`send_keys`).
            if !self.held_without_helm(input, "core:use") {
                self.using = None;
            }
        } else if use_repeats(
            self.pressed_without_helm(input, "core:use"),
            self.held_without_helm(input, "core:use"),
            self.use_delay,
            std::mem::take(&mut self.used_last_frame),
        ) {
            self.used_last_frame = true;
            send_look.send(&mut self.conn);
            if let Some(id) = self.target_entity {
                self.conn.send(ToServer::Interact(id));
            } else if let Some(hit) = self.target {
                let sneak = input.held("core:sneak");
                let at = self.hit_point(&hit, hit.block);
                let look = look.as_vec3().to_array();
                let placed = self.predict_place(&hit, at, look, sneak);
                let menu_request = if !sneak && placed.is_none() { self.preview_crafting_menu(hit.state) } else { 0 };
                self.conn.send(ToServer::Use {
                    pos: hit.block,
                    part: hit.part().in_cell(hit.block - hit.origin),
                    face: hit.face,
                    look,
                    hit: at,
                    sneak,
                    by_face: self.by_face_placement,
                    frame: hit.frame,
                    placed,
                    menu_request,
                });
            } else {
                self.conn.send(ToServer::UseItem);
            }
            self.use_delay = 0.2;
        }
    }

    fn send_move(&mut self, dt: f64) {
        self.tick_accum += dt;
        if self.tick_accum >= STEP {
            // Keeps the fraction, so moves go out 20 times a second at any frame rate.
            self.tick_accum = (self.tick_accum - STEP).min(STEP);
            if self.joined && !self.dead {
                let landed = std::mem::replace(&mut self.player.landed, false);
                let jumped = std::mem::replace(&mut self.player.jumped, false);
                self.conn.send(self.move_message(landed, jumped));
                if self.grab_turn != Vec2::ZERO {
                    self.conn
                        .send(ToServer::TurnGrab(std::mem::take(&mut self.grab_turn).to_array()));
                }
            }
        }
    }

    fn animate_entities(&mut self, dt: f64) {
        let c = content();
        let k = (dt * 15.0).min(1.0);
        // Solid bodies show where the physics has them, one step behind like the player.
        let shown = self.body_clock - STEP + self.accum;
        let mut pulls = std::mem::take(&mut self.pulls);
        pulls.clear();
        pulls.extend(self.entities.iter().filter_map(|(&id, e)| {
            let (_, by, _) = e.pulled?;
            let to = if by == self.player_id { self.smooth_pos() } else { self.entities.get(&by).map_or(e.pos, |t| t.pos) };
            Some((id, to))
        }));
        for &(id, to) in &pulls {
            let Some(e) = self.entities.get_mut(&id) else { continue };
            let Some((from, _, t)) = &mut e.pulled else { continue };
            *t += dt as f32;
            e.pos = from.lerp(to, (*t / PULL_SECS).min(1.0) as f64);
            e.target = e.pos;
            if *t >= PULL_SECS {
                self.entities.remove(&id);
            }
        }
        self.pulls = pulls;
        // Bodies first: riders are drawn relative to where their body is drawn.
        let mut frames = std::mem::take(&mut self.frames);
        frames.clear();
        let at = self.body_tick(shown);
        frames.extend(
            self.entities
                .iter()
                .filter(|(_, e)| c.game.entities[e.kind as usize].is(crate::tag_bits::entity::SOLID))
                .map(|(&id, e)| (id, e.place_at(at))),
        );
        // A crowd's worth on all cores: nothing here depends on another entity.
        let mut moving: Vec<&mut ClientEntity> = self
            .entities
            .values_mut()
            .filter(|e| e.pulled.is_none())
            .collect();
        let frames_ref = &frames;
        let step = |e: &mut &mut ClientEntity| {
            let frames = frames_ref;
            let before = e.pos;
            let body = e
                .rel_target
                .and_then(|t| frames.iter().find(|f| f.0 == e.frame).map(|f| (f.1, t)));
            let mut walked = None;
            e.pos = if c.game.entities[e.kind as usize].is(crate::tag_bits::entity::SOLID) {
                e.pose(at)
            } else if let Some((at, rel_target)) = body {
                let rel_before = e.rel;
                e.rel = e.rel.lerp(rel_target, k);
                walked = Some(e.rel - rel_before);
                at.to_world(e.rel)
            } else {
                e.pos.lerp(e.target, k)
            };
            if let Some(l) = &mut e.lean {
                l.t += dt as f32;
            }
            let mut dyaw = e.target_yaw - e.yaw;
            if dyaw.abs() > std::f32::consts::PI {
                dyaw = (dyaw + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
            }
            e.yaw += dyaw * k as f32;
            e.pitch += (e.target_pitch - e.pitch) * k as f32;
            // A projectile is all one piece pointing where it flies.
            e.body_yaw = if c.game.entities[e.kind as usize].projectile.is_some() {
                e.yaw
            } else {
                let body = e.body_yaw + angle_diff(e.body_target, e.body_yaw) * k as f32;
                e.yaw - angle_diff(e.yaw, body)
            };
            // Clips go by the server's ticks as shown: every client poses it alike at a tick.
            let since = |t: f64| ((at - t).max(0.0) / crate::world::TPS as f64) as f32;
            e.age = since(e.born);
            e.arm_swing = e.swing_at.map(|t| since(t) / 0.3).filter(|&p| p < 1.0);
            let speed = (walked.unwrap_or(e.pos - before).with_y(0.0).length() / dt.max(1e-4)) as f32;
            e.walked += speed * dt as f32;
            e.walk += (e.walk_target - e.walk) * k as f32;
            e.swing += (e.swing_target - e.swing) * k as f32;
            let (turned, from, crouching) = e.crouch_at;
            e.crouched = (from + if crouching { 1.0 } else { -1.0 } * since(turned) / 0.1).clamp(0.0, 1.0);
            if let Some((p, _)) = &mut e.using {
                let secs = since(e.use_at);
                *p = if endless_use(e.use_ticks) { secs } else { (secs * crate::world::TPS as f32 / e.use_ticks.max(1.0)).min(1.0) };
            }
            e.hurt = (e.hurt - dt as f32).max(0.0);
            if let Some(d) = &mut e.dying {
                *d = since(e.died_at);
                e.hurt = HURT_FLASH;
                e.burning = false;
            }
        };
        if moving.len() >= 512 {
            use rayon::prelude::*;
            moving.par_iter_mut().with_min_len(128).for_each(step);
        } else {
            moving.iter_mut().for_each(step);
        }
        self.frames = frames;
        self.seat_riders();
        self.hold_stuck();
    }

    /// Projectiles stuck in an entity, on the bone of its model they went into as drawn: they
    /// go with the arm or the body, keep up however fast it goes, fall over with it when it dies
    /// and go when it does. Bones are last frame's, taken over by where the host is now.
    fn hold_stuck(&mut self) {
        let stuck: Vec<u64> = self
            .entities
            .iter()
            .filter(|e| e.1.stuck.is_some())
            .map(|e| *e.0)
            .collect();
        let now = self.anim_tick();
        let models = &self.entity_render.models;
        let dir = |yaw: f32, pitch: f32| {
            let ((sy, cy), (sp, cp)) = ((yaw as f64).sin_cos(), (pitch as f64).sin_cos());
            DVec3::new(-sy * cp, sp, -cy * cp)
        };
        for id in stuck {
            let Some(mut st) = self.entities.get(&id).and_then(|e| e.stuck) else { continue };
            let host = if st.host == self.player_id {
                Some((self.me.pos, self.me.body_yaw))
            } else {
                self.entities.get(&st.host).map(|h| (h.pos, h.body_yaw))
            };
            let Some((pos, body)) = host else {
                if st.leaving {
                    self.entities.remove(&id);
                }
                continue;
            };
            if let Some((last_pos, last_body)) = st.last {
                // Once: the bone its line goes into first, else the one the whole body goes with.
                if !st.looked && now >= st.seen_at && models.posed(st.host) {
                    let (p, d) = (last_pos + turn_y(st.at, last_body), dir(last_body + st.yaw, st.pitch));
                    st.bone = match models.ray_bones(st.host, p - d, d, 2.0) {
                        // Its tip a little way in: it is drawn about its middle, the tip 0.225 ahead.
                        Some((kind, part, t)) => models
                            .to_bone(st.host, kind, part, p - d + d * (t - 0.125), d)
                            .map(|b| (kind, part, b.0, b.1)),
                        None => models.main_bone(st.host).and_then(|(kind, part)| {
                            models
                                .to_bone(st.host, kind, part, p, d)
                                .map(|b| (kind, part, b.0, b.1))
                        }),
                    };
                    st.looked = true;
                }
                if let Some((wp, wd)) = st
                    .bone
                    .and_then(|(kind, part, p, d)| models.from_bone(st.host, kind, part, p, d))
                {
                    st.placed = Some((turn_y(wp - last_pos, -last_body), turn_y(wd, -last_body)));
                }
            }
            st.last = Some((pos, body));
            let Some(e) = self.entities.get_mut(&id) else { continue };
            if st.pitch.is_nan() {
                st.pitch = e.target_pitch;
            }
            let (p, d) = st.placed.unwrap_or((st.at, dir(st.yaw, st.pitch)));
            e.stuck = Some(st);
            let (p, d) = (pos + turn_y(p, body), turn_y(d, body));
            (e.pos, e.target) = (p, p);
            let yaw = (-d.x).atan2(-d.z) as f32;
            (e.yaw, e.target_yaw, e.body_yaw) = (yaw, yaw, yaw);
            (e.pitch, e.target_pitch) = (d.y.clamp(-1.0, 1.0).asin() as f32, e.target_pitch);
        }
    }

    /// Riders where their seats are on their mounts as drawn this frame, mounts first.
    fn seat_riders(&mut self) {
        let c = content();
        let tick = self.anim_tick();
        let riders: Vec<u64> = self
            .entities
            .iter()
            .filter(|e| e.1.vehicle.is_some())
            .map(|e| *e.0)
            .collect();
        for _ in 0..4 {
            for &id in &riders {
                let Some((mount, seat)) = self.entities.get(&id).and_then(|e| e.vehicle) else { continue };
                let Some(at) = self.entities.get(&mount).and_then(|m| {
                    physics::seat_at(c, m.kind, m.pos, m.yaw, seat, Some(m.place_at(tick)), m.helm)
                        .map(|at| scaled_seat(at, m.pos, m.scale, m.helm))
                }) else {
                    continue;
                };
                if let Some(e) = self.entities.get_mut(&id) {
                    e.pos = at;
                }
            }
        }
    }

    /// Hitting a block chips pieces off the face being hit, one per tick like vanilla.
    fn chip_block(&mut self, dt: f64) {
        let c = content();
        self.hit_dust -= dt as f32;
        if let (Some((frame, pos, _)), Some(hit)) = (self.breaking, self.target) {
            if self.hit_dust <= 0.0 && (hit.frame, hit.origin) == (frame, pos) {
                self.hit_dust = 0.05;
                let kind = c.states[hit.state as usize].effects[crate::content::block_event::HIT].particle;
                if kind != u32::MAX {
                    let normal = crate::world::DIRS[hit.face as usize].as_vec3();
                    let at = self
                        .frame_place(frame)
                        .to_world(pos.as_dvec3() + DVec3::splat(0.5) + (normal * 0.55).as_dvec3());
                    let spread = (glam::Vec3::splat(0.45) * (glam::Vec3::ONE - normal.abs())).to_array();
                    let velocity = [0.0, 2.0, 0.0];
                    self.particles.spawn(
                        &weft_abi::ParticleBurst {
                            kind,
                            pos: at.to_array().into(),
                            spread: spread.into(),
                            velocity: velocity.into(),
                            speed: 0.72,
                            count: 1,
                            block: hit.state,
                            ..weft_abi::ParticleBurst::DEFAULT
                        },
                        &self.world,
                    );
                }
            }
        }
    }

    /// Every block state's textures, loaded once while the world comes in after joining: a mesh
    /// loading its own mid-play decoded with the frame waiting (15-35 ms frames in a new biome,
    /// budgeted uploads overrunning to 30 ms; perf review #9). About 0.2 ms a texture, decoded in
    /// parallel. A pack's own looks still load when first drawn.
    fn preload_block_textures(&mut self, gpu: &mut dyn Backend, textures: &GameTextures) {
        // A pack reload replaces the texture table even during join. The distant
        // terrain builder waits on this table's preload, so use the same flag here.
        if !self.joined || textures.preloaded() {
            return;
        }
        let t = Instant::now();
        // All of them, not only the blocks': items, entities, particles, the GUI and connected
        // tiles otherwise loaded inside a mesh upload when first shown (about 80 at a join).
        let n = textures.load_all(gpu);
        log::info!(target: "load", "textures preloaded: {n} in {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    }

    fn radiance_reach(&self, pt: bool) -> i32 {
        if self.render.uses_radiance
            && self.has_world()
            && shadow_setting("core:radiance_cascades", 0.0) > 0.5
            && !(pt && shadow_setting("core:path_traced", 0.0) > 0.5)
        {
            shadow_setting("core:radiance_distance", 17.0) as i32
        } else {
            0
        }
    }

    pub(crate) fn trace_streaming(&self, id: u64) {
        // Same submission ID as STREAM1. A requested probe volume can be
        // unavailable while its worker catches up with the camera.
        let pt = self.render.pt_ready();
        log::info!(target: "frame",
            "GRAPHICS1 {id} width={} height={} view={} lod={} cap={} vsync={} pack={} plain={} rt={} reflect={} pt={} rc={} reach={} bound={} fg={} dlss={}",
            self.world_extent.0, self.world_extent.1, self.view_radius,
            shadow_setting("core:lod_distance", 0.0) as i32,
            crate::settings::fps_limit(), crate::settings::vsync() as u8,
            crate::packs::in_use() as u8, crate::app::api::plain() as u8,
            self.render.rt_traced() as u8, self.render.rt_reflects() as u8,
            (pt && shadow_setting("core:path_traced", 0.0) > 0.5) as u8,
            (shadow_setting("core:radiance_cascades", 0.0) > 0.5) as u8,
            self.radiance_reach(pt), (self.radiance.scene[0] > 0.0) as u8,
            shadow_setting("core:frame_gen", 0.0) as i32, shadow_setting("core:dlss", 0.0) as i32,
        );
        let cover = self.lod.trace_cover(&self.render_camera(), self.view_radius);
        self.gpu_terrain.admission.trace(
            id, &self.stream_uploads, &self.stream_settle, self.meshes.len(), self.col_wait.len(), cover, self.render.far_upload_stats(),
            self.render.far_promote_stats(),
        );
    }

    fn upload_meshes(&mut self, gpu: &mut dyn Backend, textures: &GameTextures) {
        self.stream_uploads = Default::default();
        let paced = streaming::setting("core:stream_uploads", 1.0) != 0.0;
        let mesh_cap = if paced {
            let cap = streaming::setting("core:stream_mesh_kib", 2048.0) as usize * 1024;
            // Smooth bursts at chunk boundaries. Only constrain optional work
            // in fast motion with a short queue. First meshes nearby and edits
            // still go immediately, and a started column always goes up whole.
            if lod::ahead::velocity().length_squared() > 64.0 * 64.0
                && self.meshes.len() < UPLOAD_BACKLOG
                && self.col_wait.len() < 32
            {
                cap.min(1024 * 1024)
            } else {
                cap
            }
        } else {
            usize::MAX
        };
        let p = crate::diag::part("textures and tint tiles");
        self.preload_block_textures(gpu, textures);
        cube_times::tick();
        let center: IVec3 = (self.player.pos.floor().as_ivec3()) >> 4;
        // Wide enough for every column the server keeps sent (view radius + 2).
        let reach = self.view_radius + 3;
        if self.render.set_tint_tiles(gpu, (reach * 2 + 1) as u32) {
            self.world.retint_all();
        }
        if std::mem::take(&mut self.world.tints_changed) {
            self.render.set_biome_table(gpu, self.world.biome_tints());
        }
        drop(p);
        let p = crate::diag::part("view and glow");
        if self.has_world() && self.terrain_view != (center, self.view_radius) {
            self.terrain_view = (center, self.view_radius);
            let _ = self
                .terrain
                .tx
                .send(terrain::In::View { center, radius: self.view_radius });
        }
        self.update_glow(crate::content::content());
        drop(p);
        // Start the terrain jobs before updating the visibility data on the render thread.
        // Enough jobs that meshing keeps up at 50 frames per second too (results are taken once
        // a frame), not only at hundreds.
        let p = crate::diag::part("schedule meshing");
        self.world
            .schedule_meshing(center, crate::meshing().current_num_threads() * 512);
        drop(p);
        let p = crate::diag::part("solid cells");
        self.render.update_solid(gpu, &self.world, center);
        drop(p);
        let p = crate::diag::part("eye and lights");
        self.world.set_eye(center.y);
        let (bodies, epoch) = self.world.body_glow();
        let entities = self.world.glow.sources();
        self.render
            .set_body_lights(bodies.iter().chain(entities.iter().map(|(p, l)| (p, l))), epoch + self.world.glow.epoch);
        drop(p);
        // Edits and what is around the player go right away.
        let p = crate::diag::part("near mesh processing");
        let began = Instant::now();
        let (mut now, later) = self.world.take_meshes_paced(center, paced);
        let took = began.elapsed();
        let batched = self.world.took_batched;
        self.stream_uploads.collect_us = took.as_micros();
        self.stream_uploads.waiting = self.world.waiting_meshes();
        // chiacraft (NU1, 12-11, `core:near_remesh_budget`): a cube near the player already drawn keeps
        // its old mesh until its new one is uploaded, so its re-mesh can wait for the budget, at the
        // front of the queue (the next frame's first, unless far more wait). Batches (edits, shown
        // whole) and first meshes (a hole until uploaded) still go now.
        let mut ahead = Vec::new();
        if near_remesh_budget() && now.len() > batched {
            let ring = now.split_off(batched);
            for r in ring {
                if self.world.shown(r.pos) {
                    ahead.push(r);
                } else {
                    now.push(r);
                }
            }
        }
        // chiacraft (NU1, `core:near_stage_first`): the slot's staging made ready first, as the budgeted
        // uploads below do. Before it, each write is copied into a Vec of its own (the Vulkan
        // backend's `early` list) and staged again at the wait: two copies and a fresh allocation per
        // layer. During paced streaming use direct staging only when ready.
        if !now.is_empty() && near_stage_first() {
            let _p = crate::diag::part("prepare uploads (near)");
            let start = Instant::now();
            if paced {
                gpu.prepare_stream_uploads();
            } else {
                gpu.prepare_uploads();
            }
            self.stream_uploads.prepare_us += start.elapsed().as_micros();
        }
        let probe = near_probe();
        let (n, mut faces, mut quads, mut fresh) = (now.len(), 0usize, 0usize, 0usize);
        let uploading = Instant::now();
        for result in now {
            if probe {
                faces += result.mesh.faces.iter().map(Vec::len).sum::<usize>();
                quads += result.mesh.quads.iter().map(Vec::len).sum::<usize>();
                fresh += usize::from(!self.world.shown(result.pos));
            }
            self.render.upload_cube(gpu, textures, &result);
            self.world.mark_shown(result.pos);
        }
        let (uploaded, sent) = (uploading.elapsed(), ahead.len());
        self.stream_uploads.near_upload_us = uploaded.as_micros();
        self.stream_uploads.near_count = n;
        self.stream_uploads.remesh_count = sent;
        let routing = crate::diag::part("near mesh routing");
        for r in ahead.into_iter().rev() {
            self.meshes.push_front(r);
        }
        if world::ho_column() {
            // chiacraft (lod-redesign part G): a cube's first mesh waits with its column's.
            for r in later {
                if self.world.shown(r.pos) {
                    self.meshes.push_back(r);
                } else {
                    let col = glam::IVec2::new(r.pos.x, r.pos.z);
                    self.col_wait
                        .entry(col)
                        .or_insert_with(|| (Instant::now(), self.col_spare.pop().unwrap_or_default()))
                        .1
                        .push(r);
                }
            }
        } else {
            self.meshes.extend(later);
        }
        drop(routing);
        // chiacraft (NU1, `core:near_probe`): a near part past 5 ms says what it held.
        let ms = began.elapsed().as_secs_f32() * 1000.0;
        self.stream_uploads.near_us = began.elapsed().as_micros();
        if probe && ms > 5.0 {
            log::debug!(
                target: "frame",
                "near uploads {ms:.1} ms: {n} meshes now ({} from batches, {fresh} first meshes), {faces} faces and {quads} quads ({:.1} MB), take {:.1} ms, upload {:.1} ms, {sent} re-meshes sent to the budget",
                batched.min(n),
                (faces * 16 + quads * 32) as f64 / 1048576.0,
                took.as_secs_f32() * 1000.0,
                uploaded.as_secs_f32() * 1000.0,
            );
        }
        drop(p);
        let p = crate::diag::part("uploads by column");
        self.column_uploads(gpu, textures, center, mesh_cap);
        drop(p);
        let p = crate::diag::part("pit log");
        // chiacraft (lod-ab, 12-01, `core:pit_log`): the sky rectangles at view 32. Every 6th frame,
        // the exposed top cubes within 24 columns (the 20x rectangles were 10-15 columns ahead): marked drawn but with no mesh, or none of it in
        // the cube table, is a gap the CPU made; all there means the GPU's draws lose it.
        static GAP_FRAME: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if GAP_FRAME.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 6 == 0 && world::ClientWorld::pit_log() {
            let tops = self.world.exposed_tops(center, 24);
            let d = |p: IVec3| (p.x - center.x).abs().max((p.z - center.z).abs());
            let (mut none, mut empty, mut untabled, mut dry, mut unlisted, mut holes) = (Vec::new(), 0, 0, Vec::new(), 0, Vec::new());
            let (mut wet, mut absent) = (0, 0);
            for &(p, liquid, gap) in &tops {
                wet += liquid as u32;
                absent += gap;
                if gap > 0 {
                    holes.push((p, gap));
                }
                match self.render.cube_mesh(p) {
                    None => none.push(p),
                    Some((s, w, t, listed)) => {
                        if s + w == 0 {
                            empty += 1;
                        } else if t == 0 {
                            untabled += 1;
                        }
                        if liquid && w == 0 {
                            dry.push(p);
                        }
                        if w > 0 && !listed {
                            unlisted += 1;
                        }
                    }
                }
            }
            if !none.is_empty() || untabled > 0 || empty > 0 || !dry.is_empty() || unlisted > 0 || !holes.is_empty() {
                let at = |v: &[IVec3]| {
                    v.iter()
                        .take(6)
                        .map(|p| format!("{} {} {} (d {})", p.x, p.y, p.z, d(*p)))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let gaps = holes
                    .iter()
                    .take(6)
                    .map(|(p, n)| format!("{} {} {} (d {}) {n}", p.x, p.y, p.z, d(*p)))
                    .collect::<Vec<_>>()
                    .join(", ");
                log::info!(
                    "drawgap: cam {} {} {}: {} exposed tops ({} with liquid), {} no mesh, {} empty, {} not in table, {} liquid with no water faces, {} water not listed for draw, {} cubes absent under {} tops; no mesh at {}; dry at {}; absent under {}",
                    center.x,
                    center.y,
                    center.z,
                    tops.len(),
                    wet,
                    none.len(),
                    empty,
                    untabled,
                    dry.len(),
                    unlisted,
                    absent,
                    holes.len(),
                    at(&none),
                    at(&dry),
                    gaps
                );
            } else if GAP_FRAME.load(std::sync::atomic::Ordering::Relaxed) % 600 == 1 {
                // Proof the audit ran: a line every 100 audits with nothing wrong.
                log::info!(
                    "drawgap: cam {} {} {}: {} exposed tops ({} with liquid), all drawn",
                    center.x,
                    center.y,
                    center.z,
                    tops.len(),
                    wet
                );
            }
        }
        drop(p);
        let _p = crate::diag::part("uploads (budget)");
        // Uploads too, oldest first; the rest wait for the next frame (dropped if their cube
        // changed or left meanwhile).
        if !self.meshes.is_empty() {
            let _p = crate::diag::part("prepare uploads");
            let t = Instant::now();
            if paced {
                gpu.prepare_stream_uploads();
            } else {
                gpu.prepare_uploads();
            }
            self.stream_uploads.prepare_us += t.elapsed().as_micros();
            // chiacraft (lod-ab): a long wait for the GPU, with the GPU parts of the last frame it
            // finished (`GPU_PARTS` order) and their total, on the frame channel.
            let ms = t.elapsed().as_secs_f32() * 1000.0;
            if ms > 10.0 {
                let g = gpu.gpu_times();
                log::debug!(target: "frame", "slow prepare uploads {ms:.1} ms: last GPU frame {:.1} ms ({})", g.iter().sum::<f32>(), g.iter().map(|v| format!("{v:.1}")).collect::<Vec<_>>().join(" "));
            }
        }
        // The tint buffer is consumed at draw time. Reuse the mesh queue's
        // prepared staging slot instead of allocating a temporary copy for
        // every early tint write. No extra fence wait on tint-only frames.
        let p = crate::diag::part("tints");
        let tints_start = Instant::now();
        let renderer = &mut self.render;
        self.world.take_tints(
            glam::IVec2::new(center.x, center.z),
            reach,
            paced,
            &mut self.stream_uploads,
            |update, stats| match update {
                world::TintUpdate::Clear(cols) => renderer.clear_tints(gpu, cols, stats),
                world::TintUpdate::Blend(col, tints) => {
                    let bytes = renderer.upload_tints(gpu, col, tints, paced);
                    stats.bytes += bytes;
                    stats.skipped += usize::from(bytes == 0);
                }
            },
        );
        self.stream_uploads.read_us = tints_start.elapsed().as_micros().saturating_sub(self.stream_uploads.write_ns / 1000);
        drop(p);
        // chiacraft (near-order, LOD code review #3, `core:mesh_lead_order`): with more than a few
        // hundred waiting, nearest the stretch from the camera to the lead point first (the finish
        // queue's score), not oldest first: at speed the oldest are often behind the camera.
        if self.meshes.len() > UPLOAD_SORT_OVER && world::mesh_lead_order() {
            let points = lod::ahead::points();
            self.meshes
                .make_contiguous()
                .sort_by_cached_key(|r| terrain_gpu::cube_score(r.pos, points));
        }
        let start = Instant::now();
        // Columns and optional remeshes share this frame's allocation. Make
        // progress in both queues even when one whole column used the budget.
        let mut remaining = self.upload_budget;
        if paced {
            let used = self.stream_uploads.mesh_us + self.stream_uploads.read_us + self.stream_uploads.write_ns / 1000;
            remaining = remaining.saturating_sub(std::time::Duration::from_micros(used as u64));
        }
        let mut uploaded_one = false;
        while start.elapsed() < remaining || (!uploaded_one && start.elapsed() < self.upload_budget) {
            let Some(r) = self.meshes.pop_front() else { break };
            if self.world.current(&r) {
                let bytes = streaming::mesh_bytes(&r);
                if uploaded_one && self.stream_uploads.mesh_bytes + bytes > mesh_cap {
                    self.meshes.push_front(r);
                    self.stream_uploads.limited = true;
                    break;
                }
                self.stream_uploads.mesh_bytes += bytes;
                self.render.upload_cube(gpu, textures, &r);
                self.world.mark_shown(r.pos);
                uploaded_one = true;
            }
        }
        self.stream_uploads.mesh_us += start.elapsed().as_micros();
        self.spent += start.elapsed().as_secs_f64();
        for (&id, entity) in &mut self.entities {
            let Some(space) = entity.structure.as_mut() else { continue };
            space.schedule_meshing(IVec3::ZERO, 64);
            let (now, later) = space.take_meshes(IVec3::ZERO);
            for result in now.into_iter().chain(later) {
                self.render
                    .upload(gpu, textures, (id, result.pos), &result.mesh);
            }
            for pos in space.removed.drain(..) {
                self.render.remove((id, pos));
            }
            self.drawn_frames.insert(id);
        }
        self.finish_landings();
        let entities = &self.entities;
        let gone: Vec<u64> = self
            .drawn_frames
            .iter()
            .copied()
            .filter(|id| !entities.get(id).is_some_and(|e| e.structure.is_some()))
            .collect();
        for id in gone {
            self.render.remove_frame(id);
            self.drawn_frames.remove(&id);
        }
        self.render.set_textures(gpu, textures);
    }

    fn chance(&mut self) -> f32 {
        self.rng.float()
    }

    /// Swirls of its effects' colors rising around an entity, a few a second as vanilla's; the
    /// local player's only where its body shows.
    fn effect_swirls(&mut self, id: u64, pos: DVec3, dims: physics::Dims, dt: f32) {
        let c = content();
        let me = id == self.player_id;
        if me && !self.camera_has(crate::tag_bits::camera::BODY) {
            return;
        }
        let now = self.ticks();
        let e = if me { Some(&self.me) } else { self.entities.get(&id) };
        let colors: Vec<u32> = e
            .into_iter()
            .flat_map(|e| &e.effects)
            .filter(|f| f.until > now)
            .filter_map(|f| {
                c.game
                    .entity_effects
                    .get(f.id as usize)
                    .and_then(|d| d.color)
            })
            .collect();
        let Some(kind) = c
            .game
            .catalog
            .find(ek::PARTICLE, weft_abi::particle::EFFECT)
        else {
            return;
        };
        if colors.is_empty() || self.chance() >= dt * 8.0 {
            return;
        }
        let rgb = colors[(self.chance() * colors.len() as f32) as usize % colors.len()];
        let (hw, h) = (dims.half_width as f32, dims.height as f32);
        self.particles.spawn(
            &weft_abi::ParticleBurst {
                kind,
                pos: (pos + DVec3::Y * (dims.height * 0.5)).to_array().into(),
                count: 1,
                spread: [hw, h * 0.5, hw].into(),
                velocity: [0.0, 0.3, 0.0].into(),
                color: rgb,
                ..weft_abi::ParticleBurst::DEFAULT
            },
            &self.world,
        );
    }

    fn sprint_dust(&mut self, pos: DVec3, vel: DVec3, half_width: f32, dt: f32) {
        let c = content();
        let under = self
            .world
            .block_or_air((pos - DVec3::Y * 0.2).floor().as_ivec3())
            .unwrap_or(0);
        let kind = c.states[under as usize].effects[crate::content::block_event::SPRINT].particle;
        if kind == u32::MAX || under == 0 || c.states[under as usize].liquid.is_some() || self.chance() >= dt * crate::world::TPS as f32 {
            return;
        }
        let mut noise = || self.rng.float() * 0.8 - 0.4;
        let aim = glam::Vec3::new(-4.0 * vel.x as f32 + noise(), 1.5 + noise(), -4.0 * vel.z as f32 + noise());
        let speed = (self.chance() + self.chance() + 1.0) / 3.0 * 3.6;
        let velocity = (aim.normalize_or_zero() * speed + glam::Vec3::Y * 2.0).to_array();
        self.particles.spawn(
            &weft_abi::ParticleBurst {
                kind,
                block: under,
                pos: (pos + DVec3::Y * 0.1).to_array().into(),
                count: 1,
                spread: [half_width, 0.0, half_width].into(),
                velocity: velocity.into(),
                ..weft_abi::ParticleBurst::DEFAULT
            },
            &self.world,
        );
    }

    fn overlays(&self, _textures: &GameTextures) -> Vec<sky::Overlay> {
        if !self.camera_has(crate::tag_bits::camera::EFFECTS) {
            return Vec::new();
        }
        self.environment
            .overlays
            .iter()
            .filter(|o| !self.hide_gui || o.show_without_hud)
            .cloned()
            .collect()
    }

    /// Like vanilla's block display ticks: random blocks around the player that name a particle
    /// (`abi::comp::AMBIENT_PARTICLE`) show one, each about every three seconds, and liquids
    /// with `abi::comp::DRIP` drip through the ceiling under them. The server has no part in it.
    fn ambient(&mut self) {
        const TRIES: usize = 667;
        let c = content();
        let kinds = self.ambient_kinds.get_or_insert_with(|| {
            let (ambient, drip) = (c.components.id(weft_abi::comp::AMBIENT_PARTICLE), c.components.id(weft_abi::comp::DRIP));
            let named = |s: u32, comp: Option<u32>| {
                comp.and_then(|id| c.components.text(crate::components::BLOCK, s, id))
                    .map_or(Vec::new(), |names| {
                        names
                            .split(',')
                            .filter_map(|n| c.game.catalog.find(ek::PARTICLE, n))
                            .collect()
                    })
            };
            (0..c.states.len() as u32)
                .map(|s| (named(s, ambient), named(s, drip).first().copied()))
                .collect()
        });
        let center = self.player.pos.floor().as_ivec3();
        let mut bursts: Vec<weft_abi::ParticleBurst> = Vec::new();
        for _ in 0..TRIES {
            let r = self.rng.next();
            let p = center + IVec3::new((r % 33) as i32 - 16, ((r >> 8) % 33) as i32 - 16, ((r >> 16) % 33) as i32 - 16);
            let state = self.world.block(p);
            let Some((own, drip)) = kinds.get(state as usize) else { continue };
            for &kind in own {
                let info = &c.states[state as usize];
                let tip = info
                    .boxes
                    .iter()
                    .find(|b| b.tilt.degrees != 0.0 && b.tilt.axis[1].abs() < 0.5)
                    .and_then(|b| mesher::box_face(b, 3))
                    .map(|(corners, _)| {
                        corners
                            .into_iter()
                            .map(|p| DVec3::from_array(p.map(f64::from)))
                            .sum::<DVec3>()
                            * 0.25
                    });
                let pos = (p.as_dvec3() + tip.map_or(DVec3::new(0.5, 0.7, 0.5), |tip| tip + DVec3::Y * 0.03)).to_array();
                bursts.push(weft_abi::ParticleBurst {
                    kind,
                    pos: pos.into(),
                    spread: [0.1, 0.1, 0.1].into(),
                    speed: 0.1,
                    count: 1,
                    ..weft_abi::ParticleBurst::DEFAULT
                });
            }
            // Through a ceiling: a solid block under the liquid, air under that.
            if let Some(kind) = drip.filter(|_| (r >> 24) % 8 == 0) {
                let (below, air) = (self.world.block(p - IVec3::Y), self.world.block(p - IVec3::Y * 2));
                // A cube not here yet reads `u32::MAX`: no drip (it indexed past the states and
                // crashed by a tarn's water near the top of what had arrived).
                if c.states.get(below as usize).is_some_and(|s| s.solid()) && air == 0 {
                    let pos = [p.x as f64 + 0.5, p.y as f64 - 1.05, p.z as f64 + 0.5];
                    bursts.push(weft_abi::ParticleBurst {
                        kind,
                        pos: pos.into(),
                        spread: [0.4, 0.0, 0.4].into(),
                        count: 1,
                        ..weft_abi::ParticleBurst::DEFAULT
                    });
                }
            }
        }
        self.far_ambient(&mut bursts);
        for b in bursts {
            self.particles.spawn(&b, &self.world);
        }
    }

    /// (chiacraft) Far particles (`abi::comp::AMBIENT_FAR`): over every light-giving block drawn
    /// whose state names some, as vanilla's campfire does each tick (a chance of 0.11 of two or
    /// three puffs, from the block's middle out to a third of a block, up to two blocks high,
    /// rising 0.07 a tick), at any distance it is drawn (`addAlwaysVisibleParticle`), up to
    /// `core:far_particles` blocks.
    fn far_ambient(&mut self, bursts: &mut Vec<weft_abi::ParticleBurst>) {
        let c = content();
        let kinds = self.far_kinds.get_or_insert_with(|| {
            let Some(id) = c.components.id(weft_abi::comp::AMBIENT_FAR) else { return Vec::new() };
            let all: Vec<Vec<u32>> = (0..c.states.len() as u32)
                .map(|s| {
                    c.components
                        .text(crate::components::BLOCK, s, id)
                        .map_or(Vec::new(), |names| {
                            names
                                .split(',')
                                .filter_map(|n| c.game.catalog.find(ek::PARTICLE, n))
                                .collect()
                        })
                })
                .collect();
            if all.iter().all(Vec::is_empty) { Vec::new() } else { all }
        });
        let changed = self.render.take_light_changes();
        let reach = crate::settings::far_particles();
        if kinds.is_empty() || reach <= 0.0 {
            self.far_emitters = None;
            return;
        }
        // chiacraft (act-cost): only the cubes whose lights changed are read again (a mesh's
        // lights change whenever its blocks do); the state is still read each tick below.
        let (render, world) = (&self.render, &self.world);
        let emitters_of = |cube: IVec3| -> Vec<IVec3> {
            render
                .lit_blocks(cube)
                .filter(|&p| {
                    kinds
                        .get(world.block(p) as usize)
                        .is_some_and(|k| !k.is_empty())
                })
                .collect()
        };
        match &mut self.far_emitters {
            Some(all) => {
                for cube in changed {
                    let found = emitters_of(cube);
                    if found.is_empty() {
                        all.remove(&cube);
                    } else {
                        all.insert(cube, found);
                    }
                }
            }
            none => {
                *none = Some(
                    render
                        .lit_cubes()
                        .map(|cube| (cube, emitters_of(cube)))
                        .filter(|(_, found)| !found.is_empty())
                        .collect(),
                );
            }
        }
        let Some(emitters) = &self.far_emitters else { return };
        let (eye, reach2) = (self.player.pos, reach * reach);
        for &p in emitters.values().flatten() {
            if (p.as_dvec3() - eye).length_squared() > reach2 {
                continue;
            }
            let Some(own) = kinds
                .get(self.world.block(p) as usize)
                .filter(|k| !k.is_empty())
            else {
                continue;
            };
            let r = self.rng.next();
            if (r % 1000) >= 110 {
                continue;
            }
            for &kind in own {
                bursts.push(weft_abi::ParticleBurst {
                    kind,
                    pos: [p.x as f64 + 0.5, p.y as f64 + 1.0, p.z as f64 + 0.5].into(),
                    spread: [0.33, 1.0, 0.33].into(),
                    velocity: [0.0, 1.4, 0.0].into(),
                    speed: 0.02,
                    count: 2 + ((r >> 16) & 1) as u32,
                    ..weft_abi::ParticleBurst::DEFAULT
                });
            }
        }
    }

    /// The engine's cosmetics of one entity, the local player's too: steps by distance walked,
    /// the knock of what it mines, a sprint's dust, bubbles from its eyes under a liquid, idle
    /// noises about every twelve seconds (vanilla's ambient timer), and a puff of smoke when its
    /// death animation ends (vanilla's 20 poof particles).
    pub fn entity_effects(&mut self, a: &weft_abi::ClientEntityArgs) {
        use crate::audio::Play;
        use crate::content::block_event;
        use crate::registry::entity_event;
        let c = content();
        let k = &c.game.entities[a.kind as usize];
        let pos = crate::world::dvec(a.pos);
        if a.dying >= 1.0 {
            let kind = k.effects[entity_event::DEATH].particle;
            if kind != u32::MAX {
                let crate::physics::Dims { half_width: hw, height: h, .. } = physics::posed(k.size(), Pose::STAND);
                let (w, h) = (hw as f32, h as f32 * 0.5);
                let at = (pos + DVec3::Y * h as f64).to_array();
                self.particles.spawn(
                    &weft_abi::ParticleBurst {
                        kind,
                        pos: at.into(),
                        spread: [w, h, w].into(),
                        velocity: [0.0, 0.4, 0.0].into(),
                        speed: 0.8,
                        count: 20,
                        ..weft_abi::ParticleBurst::DEFAULT
                    },
                    &self.world,
                );
            }
            return;
        }
        if a.dying >= 0.0 {
            return;
        }
        let me = a.entity == self.player_id;
        // What it mines knocks every four ticks, as vanilla's does.
        let mining = if me {
            self.target
                .filter(|h| {
                    self.breaking
                        .is_some_and(|(f, p, _)| (f, p) == (h.frame, h.origin))
                })
                .map(|h| {
                    (
                        self.frame_place(h.frame)
                            .to_world(h.origin.as_dvec3() + DVec3::splat(0.5)),
                        h.state,
                    )
                })
        } else {
            self.others_mining
                .iter()
                .find(|m| m.0 == a.entity)
                .map(|m| (m.1.as_dvec3() + DVec3::splat(0.5), self.world.block_or_air(m.1).unwrap_or(0)))
        };
        let Some(e) = (if me { Some(&mut self.me) } else { self.entities.get_mut(&a.entity) }) else { return };
        let mut sounds = Vec::new();
        if a.walked > e.next_step {
            // Vanilla: a step every 1/0.6 blocks walked, the first as it sets off.
            e.next_step = a.walked + 1.6;
            let sound = if k.effects[entity_event::STEP].sound != u32::MAX {
                k.effects[entity_event::STEP].sound
            } else {
                self.world
                    .block_or_air((pos - DVec3::Y * 0.2).floor().as_ivec3())
                    .map_or(u32::MAX, |s| c.states[s as usize].effects[block_event::STEP].sound)
            };
            sounds.push(Play { sound, pos: Some(pos), volume: 0.25, pitch: 0.0 });
        }
        e.knock -= a.dt;
        if let Some((at, state)) = mining.filter(|_| e.knock <= 0.0) {
            e.knock = 0.2;
            sounds.push(Play { sound: c.states[state as usize].effects[block_event::HIT].sound, pos: Some(at), volume: 0.4, pitch: 0.0 });
        }
        let (sprinting, body_yaw, dims) = (e.sprinting, e.body_yaw, e.dims());
        self.sounds
            .extend(sounds.into_iter().filter(|p| p.sound != u32::MAX));
        if sprinting {
            // Vanilla's sprint, about 0.28 blocks a tick, the way the body faces.
            let (sin, cos) = (body_yaw as f64).sin_cos();
            self.sprint_dust(pos, DVec3::new(-sin, 0.0, -cos) * 0.28, dims.half_width as f32, a.dt);
        }
        self.effect_swirls(a.entity, pos, dims, a.dt);
        // Bubbles from the eyes under a liquid that has them.
        let eye = pos + DVec3::Y * dims.eye;
        let bubble = k
            .is(crate::tag_bits::entity::BREATH_BUBBLES)
            .then(|| self.visible_liquid(eye))
            .flatten()
            .and_then(|l| {
                let state = c.liquids[l as usize].first_state;
                let id = c.components.id(weft_abi::comp::BUBBLE)?;
                c.game
                    .catalog
                    .find(ek::PARTICLE, c.components.text(crate::components::BLOCK, state, id)?)
            });
        if let Some(kind) = bubble.filter(|_| self.chance() < a.dt * 1.5) {
            self.particles.spawn(
                &weft_abi::ParticleBurst {
                    kind,
                    pos: eye.to_array().into(),
                    count: 2,
                    spread: [0.2, 0.1, 0.2].into(),
                    speed: 0.5,
                    ..weft_abi::ParticleBurst::DEFAULT
                },
                &self.world,
            );
        }
        if k.effects[entity_event::AMBIENT].sound != u32::MAX && self.chance() < a.dt / 12.0 {
            self.sounds
                .push(Play { sound: k.effects[entity_event::AMBIENT].sound, pos: Some(eye), volume: 1.0, pitch: 0.0 });
        }
    }

    /// What the ears need from the camera this frame.
    pub fn listener(&self) -> crate::audio::Listener {
        let c = content();
        let cam = self.render_camera();
        crate::audio::Listener {
            pos: cam.pos,
            yaw: cam.yaw,
            pitch: cam.pitch,
            acoustics: crate::audio::Acoustics {
                cutoff: self.environment.values.lowpass,
                reverb: self.environment.values.reverb,
                volume: self.environment.values.volume,
                feedback: if self.soundscape.reverb > 0.005 { self.soundscape.feedback } else { 0.85 },
                damping: if self.soundscape.reverb > 0.005 { self.soundscape.damping } else { 0.60 },
            },
            dim: self.world.dim,
            holds: c
                .game
                .music
                .iter()
                .filter_map(|m| m.when)
                .filter(|&id| {
                    crate::conditions::on_client(Some(self), id, &crate::conditions::Ask { pos: self.player.pos, ..Default::default() })
                })
                .collect(),
            rain: self.look.falls,
            biome_dist: self.biome_distances(cam.pos),
        }
    }

    fn biome_distances(&self, pos: DVec3) -> Vec<(u32, f32)> {
        type Cache = Option<(IVec3, std::time::Instant, Vec<(u32, f32)>)>;
        thread_local!(static CACHE: std::cell::RefCell<Cache> = const { std::cell::RefCell::new(None) });
        let at = pos.floor().as_ivec3();
        CACHE.with_borrow_mut(|cache| {
            if let Some((block, when, found)) = cache
                && *block == at
                && when.elapsed() < std::time::Duration::from_secs(2)
            {
                return found.clone();
            }
            let found = self.sample_biomes(at);
            *cache = Some((at, std::time::Instant::now(), found.clone()));
            found
        })
    }

    fn sample_biomes(&self, at: IVec3) -> Vec<(u32, f32)> {
        const BIOME_SAMPLE_GAP: f32 = 4.0;
        let reach = (content().game.music.iter())
            .filter(|m| m.ambient > 0.0 && !m.biomes.is_empty())
            .map(|m| m.biome_fade)
            .fold(0.0, f32::max);
        let mut found: Vec<(u32, f32)> = Vec::new();
        let mut note = |biome: Option<u16>, distance: f32| {
            let Some(biome) = biome.map(u32::from) else { return };
            match found.iter_mut().find(|f| f.0 == biome) {
                Some(f) => f.1 = f.1.min(distance),
                None => found.push((biome, distance)),
            }
        };
        note(self.world.biome_at(at), 0.0);
        let mut ring = BIOME_SAMPLE_GAP;
        while ring <= reach {
            let n = ((std::f32::consts::TAU * ring / BIOME_SAMPLE_GAP).ceil() as usize).max(8);
            for k in 0..n {
                let angle = k as f32 / n as f32 * std::f32::consts::TAU;
                let offset = IVec3::new((angle.cos() * ring).round() as i32, 0, (angle.sin() * ring).round() as i32);
                note(self.world.biome_at(at + offset), ring);
            }
            ring += BIOME_SAMPLE_GAP;
        }
        found
    }

    pub(crate) fn play_audio(
        &mut self,
        audio: &mut crate::audio::Audio,
        assets: &crate::assets::Assets,
        listener: DVec3,
        other: impl IntoIterator<Item = crate::audio::Play>,
    ) {
        let liquids = world::LiquidSampler { world: &self.world, entities: &self.entities, tick: self.anim_tick() };
        self.soundscape
            .play(liquids, listener, audio, assets, self.sounds.drain(..).chain(other));
    }

    pub(crate) fn source_filter(&self, source: DVec3, listener: DVec3) -> crate::audio::SourceFilter {
        let liquids = self.liquid_sampler();
        liquids
            .at_source(source, listener)
            .map_or_else(Default::default, |liquid| crate::audio::SourceFilter::from_liquid(liquid, liquids.at(listener)))
    }

    pub(crate) fn discard_audio(&mut self) {
        self.sounds.clear();
        self.soundscape.discard_pending();
    }

    /// No sky light at the camera: a cave, or under a roof.
    pub fn enclosed(&self) -> bool {
        let c = content();
        let eye = self.camera().pos.floor().as_ivec3();
        crate::world::light::enclosed(&c.dims[self.world.dim as usize], self.world.light(eye))
    }

    fn pick_entity(&self, eye: DVec3, dir: DVec3, max: f64) -> Option<u64> {
        let mut best: Option<(f64, u64)> = None;
        let mut scratch = crate::hitbox::Scratch::default();
        for (&id, e) in &self.entities {
            // Structures are aimed at by their blocks.
            if !e.is_body() || id == self.player_id || e.structure.is_some() {
                continue;
            }
            // The parts of its hitbox, what the server hits too.
            let parts = content().game.entities[e.kind as usize].hitboxes.as_ref();
            if let Some((_, t, ..)) = crate::hitbox::ray_entity(parts, &e.hit_body(), eye, dir, max, &mut scratch) {
                if best.is_none_or(|(bt, _)| t < bt) {
                    best = Some((t, id));
                }
            }
        }
        best.map(|b| b.1)
    }

    /// Copies an engine field component into the entity (or the own player) that shows it.
    fn engine_field(&mut self, id: u64, comp: u32, bytes: &[u8]) {
        use crate::net::codec::Wire;
        let c = content();
        // SYNC: `held_look` and `worn_looks` (chiacraft: `registry::HELD_LOOK`, `WORN_LOOKS`) are ours
        // in `registry::FieldComps`; the registry's merge has to keep them there.
        let crate::registry::FieldComps {
            health,
            burning,
            worn,
            shape,
            held,
            off_held,
            using,
            swaps,
            looping,
            effect,
            forced,
            riding,
            helm,
            controller: _,
            stuck,
            game_mode,
            permission,
            attributes,
            shown,
            ground,
            held_look,
            worn_looks,
            // Only in its slot.
            trash: _,
        } = c.game.fields;
        if Some(comp) == c.components.id(weft_abi::environment::COMPONENT) {
            let layers: Vec<weft_abi::environment::EnvironmentLayer> = weft_abi::data::from_bytes(bytes).unwrap_or_default();
            if layers.is_empty() {
                self.environment.remote.remove(&id);
            } else {
                self.environment.remote.insert(id, layers);
            }
        }
        if let Some(block) = self.showing_blocks.get_mut(&id) {
            if comp == shown {
                block.shown = Vec::<ItemStack>::from_bytes(bytes).unwrap_or_default();
            } else if Some(comp) == c.components.id(weft_abi::comp::block::ANIMATION_PROGRESS) {
                block.animation_target = f32::from_bytes(bytes)
                    .filter(|v| v.is_finite())
                    .unwrap_or_default()
                    .clamp(0.0, 1.0);
            }
            return;
        }
        let now = self.ticks();
        let arriving = self.arriving_tick();
        let hp = (comp == health)
            .then(|| crate::net::HealthField::from_bytes(bytes))
            .flatten();
        let shaped = (comp == shape)
            .then(|| crate::net::ShapeField::from_bytes(bytes))
            .flatten();
        if [held, off_held, worn, shown, ground, shape, held_look, worn_looks].contains(&comp) {
            self.entity_render.changed_items.insert(id);
        }
        let mine = id == self.player_id;
        let other = self.entities.get_mut(&id);
        let Some(e) = (if mine { Some(&mut self.me) } else { other }) else { return };
        if let Some(hp) = &hp {
            // Lower health out of a lower maximum, or on joining, isn't a hit.
            if hp.current < e.health && (!mine || (hp.maximum >= self.max_health && e.health > 0.0)) {
                e.hurt = HURT_FLASH;
            }
            e.health = hp.current;
        } else if comp == helm {
            e.helm = IVec3::from_bytes(bytes);
        } else if comp == riding {
            let seat = crate::net::RidingField::from_bytes(bytes).map(|r| (r.mount, r.seat as u8));
            if mine && seat.is_some() && e.vehicle != seat {
                self.player.riding = None;
                self.player.support = None;
            }
            e.vehicle = seat;
        } else if comp == stuck {
            e.stuck = crate::net::StuckField::from_bytes(bytes).map(|s| Stuck {
                host: s.host,
                at: glam::Vec3::from_array(s.at).as_dvec3(),
                yaw: s.yaw,
                pitch: f32::NAN,
                bone: None,
                looked: false,
                seen_at: arriving,
                placed: None,
                last: None,
                leaving: false,
            });
        } else if comp == burning {
            e.burning = bytes.first().is_some_and(|&b| b != 0);
        } else if comp == worn {
            e.worn = Vec::<ItemStack>::get(&mut crate::net::codec::R(bytes)).unwrap_or_default();
        } else if comp == worn_looks {
            e.worn_looks = String::from_utf8_lossy(bytes)
                .split('\n')
                .map(str::to_string)
                .collect();
        } else if comp == shown {
            e.shown = Vec::<ItemStack>::get(&mut crate::net::codec::R(bytes)).unwrap_or_default();
        } else if comp == ground {
            e.item = ItemStack::get(&mut crate::net::codec::R(bytes)).unwrap_or_default();
        } else if comp == held {
            e.held = ItemStack::get(&mut crate::net::codec::R(bytes)).unwrap_or_default();
        } else if comp == held_look {
            e.held_look = std::str::from_utf8(bytes)
                .ok()
                .filter(|l| !l.is_empty())
                .map(str::to_string);
        } else if comp == swaps {
            e.swaps = parse_swaps(bytes);
        } else if comp == looping {
            // For who wasn't around when it started; those who were have it from `PlayAction`.
            let name = String::from_utf8_lossy(bytes);
            if !name.is_empty() && e.action.as_ref().is_none_or(|a| a.0 != name) {
                e.action = Some((name.into_owned(), ((arriving - e.born).max(0.0) / crate::world::TPS as f64) as f32, true));
            }
        } else if comp == off_held {
            e.off_held = ItemStack::get(&mut crate::net::codec::R(bytes)).unwrap_or_default();
        } else if comp == using {
            let v = crate::net::UsingField::from_bytes(bytes).unwrap_or_default();
            let ticks = v.ticks as f32;
            if v.ticks != 0 && (e.using.is_none() || e.use_ticks != ticks) {
                e.use_at = arriving;
            }
            e.use_ticks = ticks;
            e.using = (v.ticks != 0).then(|| (e.using.map_or(0.0, |u| u.0), v.offhand));
        } else if let Some(shaped) = &shaped {
            // Its scale (chiacraft, `Host::set_entity_scale`): 0 or less is its kind's size.
            (e.size, e.look, e.scale) = (shaped.size(), shaped.look(), if shaped.scale > 0.0 { shaped.scale } else { 1.0 });
        } else if comp == effect {
            e.effects = crate::world::effects_on(Some(bytes), now).collect();
        }
        if !mine {
            return;
        }
        // What the local player's own movement and screens go by.
        if comp == forced {
            self.player.forced =
                crate::net::ForcedPoseField::from_bytes(bytes).map(|f| (Pose::from_id(f.pose), (!f.yaw.is_nan()).then_some(f.yaw)));
        } else if let Some(hp) = hp {
            self.max_health = hp.maximum;
            if hp.current > 0.0 {
                self.dead = false;
            }
        } else if let Some(shaped) = shaped {
            self.player.size = shaped
                .size()
                .unwrap_or(c.game.entities[c.game.player_kind as usize].size());
        } else if comp == game_mode {
            let mode = crate::world::GameMode(u32::from_bytes(bytes).unwrap_or(0) as u16);
            let always = crate::tag_bits::game_mode::ALWAYS_FLY;
            let was_always = self.mode.has(always);
            self.mode = mode;
            // Flight that comes with the mode starts here. Flight a mode allows (CAN_FLY) arrives
            // with the attributes a tick later, which also end it when the new mode takes it away:
            // ended here, it undid flying started between the two (chiacraft, Weft bug).
            if mode.has(always) {
                self.player.flying = true;
            } else if was_always && !self.can_fly() {
                self.player.flying = false;
            }
            self.player.noclip = mode.has(crate::tag_bits::game_mode::NOCLIP);
            self.player.fly_speed = 1.0;
        } else if comp == permission {
            self.permission = u32::from_bytes(bytes).unwrap_or(0);
        } else if comp == attributes {
            use crate::registry::attr as a;
            let could = self.can_fly();
            for (dst, v) in self
                .attributes
                .iter_mut()
                .zip(Vec::<f32>::from_bytes(bytes).unwrap_or_default())
            {
                *dst = v;
            }
            self.player.speed_mul = self.attributes[a::MOVEMENT_SPEED as usize] as f64;
            self.player.jump_mul = self.attributes[a::JUMP_STRENGTH as usize] as f64;
            self.player.can_sprint = self.attributes[a::CAN_SPRINT as usize] >= 1.0;
            self.player.moves = physics::Moves::of(|a| self.attributes[a as usize] as f64);
            self.our_moves();
            // Flight goes with what allowed it (a mode, a ring), which comes a tick after the mode;
            // a mod's flight without it stays.
            if could && !self.can_fly() && !self.mode.has(crate::tag_bits::game_mode::ALWAYS_FLY) {
                self.player.flying = false;
            }
        }
    }

    /// What our attributes say of how the player moves (chiacraft: wall climbing, the glider, the
    /// grappling rope), found by name as the registry gives them ids after the engine's.
    fn our_moves(&mut self) {
        use weft_abi::attribute as a;
        let c = content();
        let raw = |name: &str| {
            c.game
                .attributes
                .iter()
                .position(|d| d.name == name)
                .and_then(|i| self.attributes.get(i))
                .map_or(0.0, |&v| v as f64)
        };
        // Blocks a second to blocks a tick.
        let at = |name: &str| raw(name) / crate::world::TPS as f64;
        // Wall climbing has its own name (`WALL_CLIMB_SPEED`): "core:climb_speed" is upstream's
        // ladder multiplier, 1 unless a mod changes it.
        self.player.climb = at(a::WALL_CLIMB_SPEED);
        self.player.glide = physics::Glide {
            speed: at(a::GLIDE_SPEED),
            sink: at(a::GLIDE_SINK),
            wind: DVec3::new(at(a::WIND_X), at(a::LIFT), at(a::WIND_Z)),
        };
        self.player.rope = (raw(a::ROPE_LENGTH) > 0.0).then(|| physics::Rope {
            anchor: DVec3::new(raw(a::ROPE_X), raw(a::ROPE_Y), raw(a::ROPE_Z)),
            length: raw(a::ROPE_LENGTH),
            reel: at(a::ROPE_REEL),
        });
    }

    /// The worn looks of what the local player wears (`abi::comp::WORN_LOOK`), in `worn`'s order.
    pub fn worn_looks(&self) -> Vec<String> {
        let c = content();
        let w = &c.game.player_layout.worn;
        self.inventory
            .get(w.start as usize..w.end as usize)
            .unwrap_or_default()
            .iter()
            .filter(|s| c.worn(s).is_some())
            .map(|s| crate::stack::worn_look(s).unwrap_or("").to_string())
            .collect()
    }

    /// Items the local player wears.
    pub fn worn(&self) -> Vec<u32> {
        let c = content();
        let w = &c.game.player_layout.worn;
        let slots = self
            .inventory
            .get(w.start as usize..w.end as usize)
            .unwrap_or_default();
        slots
            .iter()
            .filter(|s| c.worn(s).is_some())
            .map(|s| s.item)
            .collect()
    }

    /// The light every entity gives off (`glow`): the player's from what it holds and wears,
    /// others' from what they show.
    fn update_glow(&mut self, c: &crate::content::Content) {
        let (now, light) = (self.ticks(), c.ids.light.unwrap_or(u32::MAX));
        let mut sources = Vec::new();
        let mine = (!self.mode.has(crate::tag_bits::game_mode::HIDDEN) && !self.dead).then_some((&self.player_id, &self.me));
        let all = mine.into_iter().chain(self.entities.iter());
        let hidden = |e: &ClientEntity| {
            e.effects.iter().any(|f| {
                f.until > now
                    && c.game
                        .entity_effects
                        .get(f.id as usize)
                        .is_some_and(|d| d.hides)
            })
        };
        for (id, e) in all.filter(|e| e.1.dying.is_none() && !hidden(e.1)) {
            let stored = if *id == self.player_id { self.components.get(&light) } else { self.entity_components.get(&(*id, light)) }
                .map(Vec::as_slice);
            let pos = if *id == self.player_id { self.player.pos } else { e.pos };
            sources.push(glow::entity_glow(c, e, now, pos, e.body_yaw, stored));
        }
        for (&id, block) in &self.showing_blocks {
            let own = self
                .entity_components
                .get(&(id, light))
                .and_then(|b| b.as_slice().try_into().ok())
                .unwrap_or([0; 3]);
            let color = block
                .shown
                .iter()
                .map(|s| c.stack_light(s))
                .fold(own, glow::brightest);
            sources.push((
                self.frame_place(block.view.frame)
                    .to_world(block.view.local),
                color,
            ));
        }
        let eye = self.player.pos;
        self.world.set_glow(c, eye, sources);
    }

    /// Wire of the world and of bodies, before the frame's passes.
    pub fn update_wires(&mut self, gpu: &mut dyn weft_render::Backend, textures: &textures::GameTextures) {
        self.wires.update(gpu, 0, &mut self.world, textures);
        for (&id, e) in &mut self.entities {
            if let Some(s) = e.structure.as_deref_mut() {
                self.wires.update(gpu, id, s, textures);
            }
        }
        let entities = &self.entities;
        self.wires
            .keep_frames(gpu, |id| entities.get(&id).is_some_and(|e| e.structure.is_some()));
    }

    /// Where `frame`'s space is drawn: a structure's pose, the world as it is at 0.
    pub fn frame_place(&self, frame: u64) -> physics::Transform {
        self.entities
            .get(&frame)
            .filter(|_| frame != 0)
            .map_or(physics::Transform::default(), |e| e.place_at(self.anim_tick()))
    }

    /// The block looked at: the world's or a structure's, whichever the ray enters first.
    fn raycast(&self, eye: DVec3, look: DVec3, reach: f64) -> Option<Hit> {
        self.raycast_blocks(eye, look, reach, weft_abi::ray::BLOCKS)
    }

    fn raycast_blocks(&self, eye: DVec3, look: DVec3, reach: f64, flags: u32) -> Option<Hit> {
        let world = &self.world;
        let now = self.body_tick(self.body_clock - STEP + self.accum);
        let structures: Vec<(u64, physics::Transform, &dyn physics::Blocks)> = self
            .entities
            .iter()
            .filter(|(_, e)| e.lean.is_none())
            .filter_map(|(&id, e)| {
                e.structure
                    .as_deref()
                    .map(|s| (id, e.place_at(now), s as &dyn physics::Blocks))
            })
            .collect();
        physics::pick(content(), &world::SeenCells { world, air_if_missing: false }, &structures, eye, look, reach, flags)
    }

    pub fn player_tag_anchor(&self, id: u64) -> Option<DVec3> {
        let e = self.entities.get(&id)?;
        let c = content();
        if e.hidden_mode
            || e.dying.is_some()
            || e.effects.iter().any(|f| {
                f.until > self.ticks()
                    && c.game
                        .entity_effects
                        .get(f.id as usize)
                        .is_some_and(|d| d.hides)
            })
        {
            return None;
        }
        Some(e.pos + DVec3::Y * (e.dims().height + 0.28))
    }

    pub fn player_tag_visible(&self, eye: DVec3, pos: DVec3) -> bool {
        let delta = pos - eye;
        let distance = delta.length();
        distance > 0.1
            && self
                .raycast_blocks(eye, delta / distance, distance, weft_abi::ray::BLOCKS | weft_abi::ray::SOLID)
                .is_none()
    }

    /// Server tick (fractional) bodies are shown at when the client clock reads `clock`.
    /// The server's tick its entities are shown at now, with its fraction: their clips' clock.
    pub fn anim_tick(&self) -> f64 {
        self.body_tick(self.body_clock - STEP + self.accum)
    }

    /// The server's tick of what arrives now: it is shown `INTERP_TICKS` later.
    pub fn arriving_tick(&self) -> f64 {
        self.anim_tick() + INTERP_TICKS
    }

    fn body_tick(&self, clock: f64) -> f64 {
        (clock - self.tick_offset.unwrap_or(clock)) * self.tick_rate - INTERP_TICKS
    }

    /// Position drawn this frame, between the last two physics ticks; on a body, on the body as
    /// it is shown now.
    pub fn smooth_pos(&self) -> DVec3 {
        if let Some((id, seat)) = self.me.vehicle
            && let Some(mount) = self.entities.get(&id).filter(|m| m.structure.is_some())
            && let Some(at) =
                physics::seat_at(content(), mount.kind, mount.pos, mount.yaw, seat, Some(mount.place_at(self.anim_tick())), mount.helm)
        {
            return at;
        }
        let t = (self.accum / STEP).clamp(0.0, 1.0);
        if let Some((b, before, now)) = self.player.riding {
            if let Some(e) = self.entities.get(&b) {
                return e.place_at(self.anim_tick()).to_world(before.lerp(now, t));
            }
        }
        self.player.prev.lerp(self.player.pos, t)
    }

    /// From inside a liquid everything looks closer, vanilla's 60 degrees for 70.
    fn inside_fov(&self) -> f32 {
        if self.eye_liquid().is_some() { 6.0 / 7.0 } else { 1.0 }
    }

    /// Where the player's eyes are and look; what the camera mode starts from.
    pub fn camera(&self) -> Camera {
        // From inside a liquid everything looks closer, vanilla's 60 degrees for 70.
        let inside = self.inside_fov();
        // Lying on its back the head is behind the middle of the body (on a bed's pillow).
        let pillow = match self.player.forced {
            Some((pose, Some(yaw))) if pose.def().tilt == weft_abi::pose_tilt::ON_BACK => {
                DVec3::new(yaw.sin() as f64, 0.0, yaw.cos() as f64) * 0.75
            }
            _ => DVec3::ZERO,
        };
        Camera {
            pos: self.smooth_pos() + DVec3::Y * self.player.eye + pillow,
            yaw: self.player.yaw,
            pitch: self.player.pitch,
            fov: self.fov * self.player.fov_mul * self.player.zoom * inside,
            bob: (Vec3::ZERO, 0.0, 0.0),
        }
    }

    /// The liquid the eyes are in.
    fn eye_liquid(&self) -> Option<u16> {
        self.visible_liquid(self.smooth_pos() + DVec3::Y * self.player.eye)
    }

    fn visible_liquid(&self, point: DVec3) -> Option<u16> {
        self.liquid_sampler().at(point)
    }

    fn liquid_sampler(&self) -> world::LiquidSampler<'_> {
        world::LiquidSampler { world: &self.world, entities: &self.entities, tick: self.anim_tick() }
    }

    /// With the view not bobbing walking (`core:camera_bob` off) where it would, the bob the hand
    /// is drawn with all the same: the camera's, plus walking's.
    fn hand_bob(&self) -> Option<(Vec3, f32, f32)> {
        let bobs = self.camera_has(crate::tag_bits::camera::EFFECTS) || self.camera_has(crate::tag_bits::camera::BOB);
        if self.camera_bob || !bobs {
            return None;
        }
        let shown = self.render_camera();
        let (with, without) = (self.bobbed(shown, true).bob, self.bobbed(shown, false).bob);
        Some((shown.bob.0 + with.0 - without.0, shown.bob.1 + with.1 - without.1, shown.bob.2 + with.2 - without.2))
    }

    /// The camera with view bobbing, for drawing (aiming uses the steady one); `walking`: with the
    /// bob of walking, not only a hurt's jolt and an action's kick.
    fn bobbed(&self, mut cam: Camera, walking: bool) -> Camera {
        use std::f32::consts::PI;
        let (f, g) = (-self.walk_dist * PI, if walking { self.bob } else { 0.0 });
        // Vanilla's bobHurt: a jolt to the side when hit, and falling over when dead.
        let hit = (self.me.hurt / HURT_FLASH).clamp(0.0, 1.0);
        let jolt = (hit.powi(4) * PI).sin() * 14.0;
        let fallen = self
            .dead_for
            .map_or(0.0, |t| 40.0 - 8000.0 / ((t * crate::world::TPS as f32).min(20.0) + 200.0));
        let (kick, roll, pitch) = self.entity_render.camera_kick;
        cam.bob = (
            Vec3::new(f.sin() * g * 0.5, -(f.cos() * g).abs(), 0.0) + kick,
            (f.sin() * g * 3.0 - jolt + fallen).to_radians() + roll,
            ((f - 0.2).cos() * g).abs().to_radians() * 5.0 + pitch,
        );
        cam
    }

    /// Vanilla's swing: starts over once past halfway, which is the quick arm of holding a block
    /// being mined.
    fn swing_arm(&mut self) {
        restart_swing(&mut self.hand_swing);
        self.hand_swing_off = false;
    }

    /// The camera drawn from, as its mode put it this frame (`camera::Cameras`).
    pub fn render_camera(&self) -> Camera {
        self.cameras.shown
    }

    /// The local player as an entity.
    /// Brings `me` up to what prediction, the inventory and the hand say this frame.
    fn sync_me(&mut self) {
        let worn = crate::content::equipped(content(), self.me.kind, &self.inventory).to_vec();
        let worn_looks: Vec<String> = worn
            .iter()
            .map(|s| crate::stack::worn_look(s).unwrap_or("").to_string())
            .collect();
        let (held, off_held) = (self.shown_held(), self.off_held());
        let held_look = crate::stack::layers(&held).map(str::to_string);
        let into = |(held, all): (f32, f32)| if endless_use(all) { held / self.tick_rate as f32 } else { held / all.max(1.0) };
        let using = self.using.map(|u| (into(u), self.using_off));
        let me = &mut self.me;
        me.use_ticks = self.using.map_or(0.0, |u| u.1);
        (me.yaw, me.target_yaw, me.pitch) = (self.player.yaw, self.player.yaw, self.player.pitch);
        (me.worn, me.held, me.off_held, me.using) = (worn, held, off_held, using);
        (me.worn_looks, me.held_look) = (worn_looks, held_look);
        (me.arm_swing, me.swing_off, me.pose) = (self.hand_swing, self.hand_swing_off, self.player.pose);
        me.sprinting = self.player.sprinting && self.player.on_ground;
        me.age = self.start.elapsed().as_secs_f32();
        self.player.swims_in = crate::content::swims_in(content(), self.me.kind, &self.me.worn);
    }

    /// Columns distant terrain takes from saved cubes.
    pub fn lod_columns(&self) -> usize {
        self.lod.columns_len()
    }

    pub fn set_view_distance(&mut self, r: i32) {
        self.view_radius = r;
        self.send(ToServer::View(r as u32));
    }

    pub fn destroy(&mut self, gpu: &mut dyn Backend) {
        // SYNC: upstream saves its distant terrain's view here (`lod.save_view`); our far terrain
        // (`lod.rs`, ours) keeps none.
        if let Some(t) = self.shadow_map.take() {
            gpu.destroy_texture(t);
        }
        if let Some(t) = self.shadow_far_map.take() {
            gpu.destroy_texture(t);
        }
        if let Some((t, _)) = self.shadow_far_back.take() {
            gpu.destroy_texture(t);
        }
        self.forget_far_map();
        if let Some((ts, _)) = self.shadow_tint.take() {
            for t in ts {
                gpu.destroy_texture(t);
            }
        }
        self.ground_map.destroy(gpu);
        self.storms.destroy(gpu);
        self.radiance.destroy(gpu);
        self.shadow_mid.destroy(gpu);
        self.data_textures.destroy(gpu);
        self.shadow_far_drawn = None;
        for b in self.shadow_far_bufs.drain(..) {
            gpu.destroy_buffer(b);
        }
        for b in self.shadow_bufs.drain(..) {
            gpu.destroy_buffer(b);
        }
        for b in self.scene_bufs.drain(..) {
            gpu.destroy_buffer(b);
        }
        self.render.destroy(gpu);
        self.entity_render.destroy(gpu);
        self.particles.destroy(gpu);
        self.wires.destroy(gpu);
        self.weather_render.destroy(gpu);
        self.wake_render.destroy(gpu);
        self.sky.destroy(gpu);
        self.gpu_terrain.destroy(gpu);
    }

    /// Simulation daylight used by conditions and prediction, independent of perception overrides.
    pub fn daylight(&self) -> f32 {
        content().dims[self.world.dim as usize].daylight(self.world.time) * (1.0 - self.look.darkness)
    }

    /// Blend the weather at the camera and play its ambient sound.
    fn weather_effects(&mut self, dt: f32) {
        let camera = self.camera().pos;
        let field = self.weather_field(self.ticks() as f64);
        let at = camera.floor().as_ivec3();
        let front = field.front.map(|f| f.sample(glam::DVec2::new(camera.x, camera.z)));
        let here = self.world.rains_at(at);
        let local = field.at_pos(camera);
        self.weather_id = if here { local } else { 0 };
        // The shelf cloud can arrive while the ground is still dry.
        let preset = if front.is_some() { field.forced.unwrap_or(0) } else { local };
        let weather = &content().game.weathers[preset as usize];
        // Where the player stands: the weather only in some biomes, when a mod says where
        // (chiacraft); clear elsewhere. Asked at nine places round the player a stretch apart,
        // so across a border into rain the sky and the rain come in over a few chunks.
        let mut wet = 0;
        for dx in -1..=1 {
            for dz in -1..=1 {
                if self
                    .world
                    .rains_at(at + IVec3::new(dx * WEATHER_REACH, 0, dz * WEATHER_REACH))
                {
                    wet += 1;
                }
            }
        }
        let share = wet as f32 / 9.0;
        // The sky gathers first: clouds and gray over GLOOM_SECS (and clears as slowly); what
        // falls comes once it is more than half there, over FALLS_SECS, and stops first. Both
        // went from nothing to all in five seconds, the moment the spell began (Ronald, 11-06:
        // "it like change in 2 seconds from clear to rain").
        // Under `--test`, upstream's five seconds: its checks wait for the weather's look, and
        // ninety took minutes at CI's frame rates (the client counts a quarter second a frame).
        // chiacraft: under `--mc-121` (the vanilla comparison) and the Minecraft look too, as vanilla's
        // rain level (0.01 a tick).
        let quick = crate::app::api::launch_options().contains_key("test") || crate::app::api::mc_121_look();
        // A travelling front already has broad spatial ramps. A second
        // 90-second fade would leave rain behind a moving camera.
        let (gather, fall_time) = if quick {
            (5.0, 5.0)
        } else if front.is_some() {
            (4.0, 2.0)
        } else {
            (GLOOM_SECS, FALLS_SECS)
        };
        // rains_at is biome eligibility, including when the sky is clear.
        // A dry day must not pre-charge the next rain front.
        let raining = weather.falls() && weather.look.falls > 0.0;
        if raining {
            self.wet_sky = weather.look;
        }
        let target = if raining { share * front.as_ref().map_or(1.0, |f| f.deck) } else { 0.0 };
        self.gloom += (target - self.gloom).clamp(-dt / gather, dt / gather);
        let none = if raining { weft_abi::WeatherLook::default() } else { weather.look };
        let to = self.wet_sky;
        let sky = |clear: f32, rain: f32| clear + (rain - clear) * smoothstep(0.0, 1.0, self.gloom);
        let falls_to = match front.as_ref() {
            Some(f) if here && raining && local != 0 => to.falls * f.rain,
            Some(_) => 0.0,
            None => to.falls * target * smoothstep(0.55, 0.9, self.gloom),
        };
        let step = dt / 5.0;
        let go = |v: &mut f32, t: f32, step: f32| *v += (t - *v).clamp(-step, step);
        let l = &mut self.look;
        go(&mut l.falls, falls_to, dt / fall_time);
        go(&mut l.sky_gray, sky(none.sky_gray, to.sky_gray), step);
        go(&mut l.sky_cover, sky(none.sky_cover, to.sky_cover), step);
        go(&mut l.fog_gray, sky(none.fog_gray, to.fog_gray), step);
        go(&mut l.cloud_gray, sky(none.cloud_gray, to.cloud_gray), step);
        go(&mut l.cloud_dark, sky(none.cloud_dark, to.cloud_dark), step);
        go(&mut l.darkness, sky(none.darkness, to.darkness), step);
        self.lightning_seen.0 = (self.lightning_seen.0 + dt).min(1.0e4);
        // The air where the player is: fog rolls in over a few seconds (the weather itself changes
        // it slowly), the wind turns in seconds.
        let (fog, speed, cover, flags) = self.world.air_at(at);
        // A weak front used to vanish in a fraction of the full eight
        // seconds. Ease the last part too, with a finite tail for CALM.
        let air = |v: f32, target: f32, seconds: f32| {
            let limit = dt / seconds;
            let delta = target - v;
            let k = if quick { 1.0 } else { 1.0 - (-dt / 2.5).exp() };
            if delta.abs() < 0.0005 { target } else { v + (delta * k).clamp(-limit, limit) }
        };
        self.fog = air(self.fog, fog, 8.0);
        self.snow_cover += (cover - self.snow_cover).clamp(-dt / 20.0, dt / 20.0);
        let on = |f: u32| if flags & f != 0 { 1.0 } else { 0.0 };
        let snow = on(weft_abi::air_flags::SNOWING) * front.as_ref().map_or(1.0, |_| self.rain());
        self.snowing = air(self.snowing, snow, 5.0);
        self.dust = air(self.dust, on(weft_abi::air_flags::DUST), 5.0);
        let aurora = ((flags >> weft_abi::air_flags::AURORA_SHIFT) & 255) as f32 / 255.0;
        self.aurora += (aurora - self.aurora).clamp(-dt / 20.0, dt / 20.0);
        let canopy = ((flags >> weft_abi::air_flags::CANOPY_SHIFT) & 255) as f32 / 255.0;
        self.canopy += (canopy - self.canopy).clamp(-dt / 10.0, dt / 10.0);
        let eye = self.camera().pos.floor().as_ivec3();
        let sky = self
            .world
            .light_loaded(eye)
            .map_or(self.eye_sky, |l| weft_abi::light::sky(l) as f32 / 15.0);
        self.eye_sky += (sky - self.eye_sky) * (1.0 - (-dt / 1.5).exp());
        self.dark_for = if sky < 0.01 { self.dark_for + dt } else { 0.0 };
        let in_cave = if self.dark_for > 10.0 { 1.0 } else { 0.0 };
        let pace = if in_cave > self.cave { 3.0 } else { 1.0 };
        self.cave += (in_cave - self.cave) * (1.0 - (-dt / pace).exp());
        // The ground wets as the rain comes (in about twenty seconds) and dries after it at the
        // pace the air there gives (a mod's `DRYING_SHIFT`; 0, about two minutes): it stayed wet
        // only as long as the rain fell, gone 25 s after (Tester 2's after-rain shots, 11-05).
        let line = (flags >> weft_abi::air_flags::SNOWLINE_SHIFT) & 63;
        let line = if line == 0 { SNOW_LINE_NONE } else { (line - 1) as f32 * 4.0 };
        self.snow_line += (line - self.snow_line).clamp(-dt * 40.0, dt * 40.0);
        // A snow column stays snow. On rain columns the pack picks a
        // uniform per-column threshold within six blocks of the eased
        // snow line. Use its expected share at the eye for local effects.
        // Keep ground.y as the biome signal: distant surfaces evaluate
        // their own height and should not follow the camera uphill.
        let by_height = crate::packs::snow_line_sea_level().map_or(0.0, |sea| {
            ((camera.y as f32 - sea - self.snow_line) / 12.0 + 0.5).clamp(0.0, 1.0)
        });
        self.snow_fraction = on(weft_abi::air_flags::SNOWING).max(by_height);
        let falling = self.rain() * (1.0 - self.snow_fraction);
        let disperse = 1.0 + self.wind.length().min(16.0) * 0.08;
        let change = if falling > self.spray { dt / 6.0 } else { dt * disperse / 85.0 };
        go(&mut self.spray, falling, change);
        if falling > self.wet {
            self.wet = (self.wet + dt / 20.0).min(falling);
        } else {
            let drying = (flags >> weft_abi::air_flags::DRYING_SHIFT) & 255;
            let secs = if drying == 0 { 120.0 } else { 3600.0 * (30.0f32 / 3600.0).powf((drying - 1) as f32 / 254.0) };
            self.wet = (self.wet - dt / secs).max(falling);
        }
        // Puddles grow over about ten minutes of steady rain (a shower leaves a few) and dry a third
        // as fast as the ground after it, the last of the wet to go (at half its pace they were gone
        // three minutes after a five-minute rain, the ground still dark: PC shpd7).
        if falling > 0.0 {
            self.puddles = (self.puddles + falling * dt / 600.0).min(1.0);
        } else {
            let drying = (flags >> weft_abi::air_flags::DRYING_SHIFT) & 255;
            let secs = if drying == 0 { 120.0 } else { 3600.0 * (30.0f32 / 3600.0).powf((drying - 1) as f32 / 254.0) };
            self.puddles = (self.puddles - dt / (secs * 3.0)).max(0.0);
        }
        let heading = self.world.air.1.to_radians();
        let gust = front.as_ref().map_or(Vec2::ZERO, |f| f.gust * share);
        let wind = Vec2::new(heading.sin(), -heading.cos()) * speed + gust;
        self.wind += (wind - self.wind) * (1.0 - (-dt / 4.0).exp());
        self.weather_drift += self.wind.as_dvec2() * f64::from(dt);
        if let Some(sound) = weather
            .sound
            .filter(|_| self.look.falls > 0.5 && !self.enclosed())
        {
            if self.chance() < dt {
                let volume = self.look.falls;
                self.sounds
                    .push(crate::audio::Play { sound, pos: None, volume, pitch: 0.0 });
            }
        }
    }

    /// What the wind carries particles by (`gpu_layout::ParticleSimArgs::wind`): the wind where
    /// the player is, how hard it rains, and the shaders' seconds its gusts move by, as the
    /// plants' sway has them.
    pub fn particle_wind(&self) -> [f32; 4] {
        [self.wind.x, self.wind.y, self.rain(), crate::shaders::time()]
    }

    /// The weather where the player is, as drawn (`ClientState::rain` and on, for mods' sound).
    pub fn weather_now(&self) -> (f32, f32, [f32; 2], f32, u32) {
        (self.rain(), self.thunder(), self.wind.to_array(), self.snow_fraction, self.lightnings)
    }

    /// Precipitation at the camera, 0..1, used by rain audio, nearby drops
    /// and the pack's `scene.weather_flow.z`. The sky can darken first.
    fn rain(&self) -> f32 {
        self.look.falls.clamp(0.0, 1.0)
    }

    /// How far the rain's sky has come where the player is, 0..1, for packs (chiacraft's
    /// `scene.fog_color.w`: its sky's gray, its clouds, the far rain's mist): ahead of what falls,
    /// so the sky darkens before the drops (`weather_effects`), never behind it.
    fn sky_rain(&self) -> f32 {
        (smoothstep(0.0, 1.0, self.gloom) * self.wet_sky.falls).max(self.look.falls).clamp(0.0, 1.0)
    }

    /// How stormy it is, 0..1: thunder's clouds go 0.95 dark (`scene.weather.w` for packs).
    fn thunder(&self) -> f32 {
        (self.look.cloud_dark / 0.95).clamp(0.0, 1.0)
    }

    fn weather_field(&self, ticks: f64) -> crate::weather::WeatherField {
        crate::weather::WeatherField::new(content(), self.world.dim, self.seed, ticks, self.weather_override).with_front(self.front, ticks)
    }

    pub(crate) fn weather_at(&self, pos: DVec3) -> u16 {
        if !self.world.rains_at(pos.floor().as_ivec3()) {
            return 0;
        }
        self.weather_field(self.ticks() as f64).at_pos(pos)
    }

    /// `Scene::cloud_shadow.w`: Bliss's noise texture's bindless index + 1 when a comparison run
    /// passed `--bliss-noise <png>` (the pack's `base:look_bliss_noise` reads it); 0 without, or when
    /// the file can't be read (one log line; the pack keeps its own noise). Test tooling only.
    fn bliss_noise(&mut self, gpu: &mut dyn Backend) -> f32 {
        if !self.bliss_noise.0 {
            self.bliss_noise.0 = true;
            if let Some(path) = crate::app::api::launch_options().get("bliss-noise") {
                match crate::assets::decode_png_file(std::path::Path::new(path)) {
                    Some((width, height, rgba)) => {
                        let t = gpu.create_texture(
                            &weft_render::TextureDesc {
                                width,
                                height,
                                mips: 1,
                                format: weft_render::Format::Rgba8Unorm,
                                render_target: false,
                            },
                            "bliss noise (test)",
                        );
                        gpu.write_texture(t, 0, &rgba);
                        self.bliss_noise.1 = gpu.texture_index(t) as f32 + 1.0;
                        log::info!("bliss noise: {path} ({width}x{height}), for comparison runs");
                    }
                    None => log::warn!("bliss noise: can't read {path}; the pack keeps its own noise"),
                }
            }
        }
        self.bliss_noise.1
    }

    /// Ticks the dimension ran by now, what entity effects end by.
    pub fn ticks(&self) -> u64 {
        self.world.ticks + self.since_time as u64
    }

    /// Game ticks now, with the fraction of the current one.
    fn smooth_time(&self) -> f64 {
        let fraction = if self.since_time < crate::world::TPS as f64 { self.accum.clamp(0.0, STEP) * self.tick_rate } else { 0.0 };
        self.world.time as f64 + (self.since_time + fraction) * self.day_rate as f64
    }

    /// The frame as every world pass sees it (`gpu_layout::Scene`).
    /// Temporal anti-aliasing's fields (`Scene::taa`, `taa_prev`): this frame's jitter, and last
    /// frame's camera without it, taking this frame's camera-relative positions, with the
    /// shaders' clock then. A camera that moved more than 32 blocks (a teleport, a respawn) or a
    /// clock that went back starts it anew, and so does a frame without it (`post::taa_active`):
    /// `taa.z` 0 then, and the shaders skip their motion.
    /// `Scene::taa`, `taa_prev` and `taa_prev_inv` (last frame's clip with its jitter, inverted).
    fn taa_frame(&mut self, cam: &Camera, frame: &FrameInfo) -> ([f32; 4], [[f32; 4]; 4], [[f32; 4]; 4]) {
        let aspect = frame.width as f32 / frame.height.max(1) as f32;
        let now = cam.proj_plain(aspect) * cam.view();
        let j = crate::post::jitter();
        let t = crate::shaders::time();
        match self.taa_last.replace((now, cam.pos, t, j)) {
            Some((last, at, then, last_j)) if crate::post::taa_active() && (cam.pos - at).length() < 32.0 && then <= t => {
                let moved = glam::Mat4::from_translation((cam.pos - at).as_vec3());
                let prev = last * moved;
                let jittered = glam::Mat4::from_translation(glam::vec3(last_j.x, last_j.y, 0.0)) * prev;
                ([j.x, j.y, 1.0, then], prev.to_cols_array_2d(), jittered.inverse().to_cols_array_2d())
            }
            _ => ([j.x, j.y, 0.0, t], now.to_cols_array_2d(), now.inverse().to_cols_array_2d()),
        }
    }

    fn scene(&self, cam: &Camera, frame: &FrameInfo) -> Scene {
        let environment = &self.environment.values;
        let (fog_start, fog_end) = (environment.fog_start, environment.fog_end);
        let (lightning_start, lightning_end) = self.lightning.lights(cam.pos);
        let aspect = frame.width as f32 / frame.height.max(1) as f32;
        let view = cam.view();
        let inv = view.inverse();
        // Animated textures follow the game's ticks: between two from the server the client
        // counts on for a second at most, so they stop with the game.
        let ticks = (self.smooth_time() % (1 << 20) as f64) as f32;
        let hand = self.hand_light(cam);
        let flames = self.render.flames_near(cam.pos);
        let rain = self.rain();
        let blocked = if rain > 0.0 { flames.mist_occlusion(&self.world, cam.pos) } else { 0 };
        let cloud_detail = content()
            .game
            .catalog
            .ids(ek::CONFIG)
            .get("core:cloud_impostor_distance")
            .map_or(2048.0, |&id| crate::config::get(id) as f32);
        let projection = cam.proj(aspect);
        // Keep voxel detail when a higher resolution or a zoom makes it visible farther away.
        let relative_pixel_scale = (frame.height as f32 / 900.0).clamp(0.5, 2.0) * projection.y_axis.y.abs() * 35.0_f32.to_radians().tan();
        let cloud_lod = (cloud_detail * relative_pixel_scale).max(256.0);
        // chiacraft: a count of the frames drawn, 0 to 63 and round again, for dithers that
        // change each frame (Far view, 11-06: the cubes' fade into distant terrain).
        // Held under an upscaler (`post::dither_moves`).
        static FRAME: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let frame_no =
            if crate::post::dither_moves() { (FRAME.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 64) as f32 } else { 0.0 };
        Scene {
            view_proj: (projection * view).to_cols_array_2d(),
            inv_view_proj: (projection * view).inverse().to_cols_array_2d(),
            right: inv.transform_vector3(Vec3::X).extend(0.0).to_array(),
            up: inv.transform_vector3(Vec3::Y).extend(0.0).to_array(),
            fog_color: self.fog_color(),
            params: [fog_start, fog_end, environment.daylight, crate::shaders::time()],
            light: [environment.ambient, self.brightness, ticks, environment.night_vision],
            environment: [environment.sunlight, environment.cloud_fog_start, environment.cloud_fog_end, self.environment.rain_mist],
            sun: self.sun(),
            cloud: Default::default(),
            atmosphere_extent: [0; 4],
            cloud_lod: [
                cloud_lod,
                cloud_lod * 1.35,
                (cam.pos.x.div_euclid(8192.0) * 8192.0) as f32,
                (cam.pos.z.div_euclid(8192.0) * 8192.0) as f32,
            ],
            cloud_cache: [0; 4],
            atmosphere_cache: [0; 4],
            rain_cover: [0.0; 4],
            ground_map: self.ground_map.scene,
            radiance_cascades: self.radiance.scene,
            storm_map: self.storms.scene,
            storm_bounds: self.storms.charged,
            weather_flow: [self.weather_drift.x as f32, self.weather_drift.y as f32, rain, self.spray],
            pack_data: self.data_textures.scene,
            shadow_mid_view_proj: self.shadow_mid.scene_light(),
            shadow_mid: self.shadow_mid.scene_info(),
            flame_info: [flames.flickering as f32, flames.steady as f32, flames.steady_mask as f32, blocked as f32],
            flames: flames.rows,
            lightning_start,
            lightning_end,
            weather: [self.wind.x, self.wind.y, self.fog.max(evening_mist_floor(self.sun())), self.thunder()],
            eye: [cam.pos.x.rem_euclid(8192.0) as f32, cam.pos.y as f32, cam.pos.z.rem_euclid(8192.0) as f32, self.moon_light()],
            ground: [self.snow_cover, self.snowing, self.dust, self.aurora],
            // w: bit 1 vanilla 1.21.1's terrain fog (`vanilla_fog`, `world.wgsl`), bit 2 the plain look (`api::plain`: no rain veil),
            // bit 4 Minecraft 1.21.1's lightmap (`--mc-121` or the Minecraft look, `api::mc_121_look`; `common.wgsl` `lightmap_121`),
            // bit 8 the Minecraft look (`api::mc_look`: with bit 1, vanilla's clouds, `common.wgsl` `trace_cloud`).
            behind: [
                self.behind[0],
                self.behind[1],
                self.behind[2],
                (self.vanilla_fog() as u32
                    + 2 * crate::app::api::plain() as u32
                    // chiacraft (mc-match, 12-09): vanilla's lightmap with no shader pack too (`world_lightmap`).
                    + 4 * (crate::app::api::mc_121_look() || crate::app::api::plain()) as u32
                    + 8 * crate::app::api::mc_look() as u32
                    // chiacraft (far-water-match, 12-08): bit 16, far water over the far ground under it
                    // (`core:far_water_behind`, `world.wgsl` `far_bed_behind`).
                    + 16 * (far_water_behind() > 0) as u32
                    // bit 32, `core:far_water_behind` 2: the CPU tiles' wet ground not darkened again;
                    // bits 64, 128 and 256, `core:far_water_debug` 1, 2 and 3 (`world.wgsl` `water_debug`).
                    + 32 * (far_water_behind() == 2) as u32
                    + 64 * (far_water_debug() == 1) as u32
                    + 128 * (far_water_debug() == 2) as u32
                    + 256 * (far_water_debug() == 3) as u32
                    // bit 512, `core:far_water_blend` (`world.wgsl` `lod_vertex`'s `water_mix`).
                    + 512 * lod::water_blend() as u32
                    // chiacraft (far-glass, 12-09): bit 1024, `core:far_glass_dark` (`world.wgsl` `lod_face_color`).
                    + 1024 * lod::glass_dark() as u32
                    // chiacraft (lod-redesign, 12-09): bit 2048, far-glass-cut's mix on cut-out cells
                    // (`core:far_glass_dark` and `core:ho_look`).
                    + 2048 * lod::glass_cut() as u32
                    // chiacraft (far-water-corners, 12-11): bit 4096, `core:far_water_corners`
                    // (`world.wgsl` `far_vertex`'s `wet`).
                    + 4096 * lod::water_corners() as u32) as f32,
            ],
            clouds: self.sky.cloud_shade[0],
            cloud_cells: self.sky.cloud_shade[1],
            moon: self.moon(),
            options: pack_options(),
            hand: hand.0,
            hand_light: hand.1,
            canopy: [self.canopy, self.wet, self.puddles, self.snow_line],
            // Filled in once the sky has readied them (`render`).
            soft_clouds: [0.0; 4],
            // Filled in once the sky has readied it (`render`).
            frame_look: [0.0; 4],
            lightning: [self.lightning_seen.0, self.lightning_seen.1, self.thunder(), self.lightning_seen.2],
            froxels: [0.0; 4],
            upscale: [crate::settings::upscaler() as f32, 0.0, 0.0, 0.0],
            // Filled in by `render` (`taa_frame`).
            taa: [0.0; 4],
            taa_prev: [[0.0; 4]; 4],
            taa_prev_inv: [[0.0; 4]; 4],
            screen_shade: [0.0; 4],
            sky_map: [0.0; 4],
            // w, chiacraft (lod-ab N3): the frame count for the far tiles' fades (`lod_threshold`),
            // 0 with `core:lod_fade_moving` off.
            taa_frame: [
                self.taa_out as f32,
                crate::post::motion() as u32 as f32,
                self.motion_out as f32,
                // chiacraft (lod-ab, 12-01): `core:lod_fade_still` (on): only where frames are
                // gathered (temporal anti-aliasing on, no upscaler: `post::taa_active`,
                // `dither_moves`); without, a moving dither is a fade flickering every frame (the
                // distant mountains' shape flicker with shaders off, stability films).
                if crate::config::by_name("core:lod_fade_moving").is_none_or(|id| crate::config::get(id) != 0.0)
                    && (crate::config::by_name("core:lod_fade_still").is_some_and(|id| crate::config::get(id) == 0.0)
                        || crate::post::taa_active() && crate::post::dither_moves())
                {
                    frame_no
                } else {
                    0.0
                },
            ],
            // w, chiacraft (lod-ab, 12-01): `core:pass_colour`, each pass in its own colour (`pass_tint`).
            // y, chiacraft (look-bugs, 12-02): the path tracer's diffuse light last frame (`pt_diffuse`).
            dlss: [
                crate::post::mip_bias(),
                self.pt_diffuse,
                0.0,
                crate::config::by_name("core:pass_colour").map_or(0.0, |id| (crate::config::get(id) != 0.0) as u32 as f32),
            ],
            cloud_shadow: [0.0; 4],
            prev_view_proj: [[0.0; 4]; 4],
            cloud_moved: [0.0; 4],
            // On the real clock (`shaders::clock`): tests pin the shaders' time, and a fireball's
            // countdown and a shower's streaks stood still in their shots.
            sky_event: [
                self.sky_event.0 as f32,
                self.sky_event.1,
                crate::shaders::clock() - self.sky_event.2,
                (self.smooth_time() % 2_400_000.0) as f32,
            ],
            sky_landing: match self.sky_landing {
                Some((at, when)) => (at - cam.pos)
                    .as_vec3()
                    .extend(when - crate::shaders::clock())
                    .to_array(),
                None => [0.0, 0.0, 0.0, -1e6],
            },
            frame: [crate::post::hdr() as u32 as f32, crate::post::bloom() as u32 as f32, self.sky.froxels.cell as f32, frame_no],
            shadow_view_proj: self.shadow.0.to_cols_array_2d(),
            shadow_far_view_proj: self.shadow_far.0.to_cols_array_2d(),
            shadow_far: match self.shadow_far_map {
                Some(_) if self.shadow_far.1 => {
                    // z 2 where it holds the distant trees too (`core:shadow_far_trees`): a pack
                    // may then read it past its own shadows' reach.
                    let z = if self.shadow_far_trees { 2.0 } else { 1.0 };
                    [self.shadow_far_index as f32, self.shadow_size as f32, z, 2.0 * self.shadow_far_reach / self.shadow_size as f32]
                }
                _ => [0.0; 4],
            },
            rt: [
                // 1 traced shadows; 2 also path traced, whose pass lights the terrain again (the
                // world's shader leaves its rays there to it, `world.wgsl`'s `pt_takes`); 3 path
                // traced with vanilla's lighting (`core:pt_plain`), where the pack draws the rest of
                // the frame plain too (sky, far land, post), so the traced pixels sit in a vanilla
                // frame for the stage-1 compare. The pack tests it by thresholds, so 3 still counts as
                // path traced wherever 2 does.
                if !self.render.rt_traced() {
                    0.0
                } else if shadow_setting("core:path_traced", 0.0) > 0.5 && self.render.pt_ready() {
                    if shadow_setting("core:pt_plain", 0.0) > 0.5 { 3.0 } else { 2.0 }
                } else {
                    1.0
                },
                (self.render.rt_frame_no() % (1 << 24)) as f32,
                (shadow_setting("core:rt_shadows", 0.0) > 1.5) as u32 as f32,
                self.render.rt_reflects() as u32 as f32,
            ],
            shadow: match self.shadow_map {
                Some(t) if self.shadow.1 => {
                    // w the blocks a texel covers in its middle, negative where the map is bent.
                    let (reach, bend) = near_shadow_reach();
                    [self.shadow_index(t) as f32, self.shadow_size as f32, 1.0, bend * 2.0 * reach / self.shadow_size as f32]
                }
                _ => [0.0; 4],
            },
            shadow_tint: match self.shadow_tint {
                Some((_, [c, d])) if self.shadow.1 && self.render.has_shadow_tint() => {
                    [c as f32 + 1.0, d as f32, self.shadow_size as f32, 0.0]
                }
                _ => [0.0; 4],
            },
        }
    }

    /// Toward the sun: it rises in +x and is highest at noon, where the sky draws it: the
    /// dimension's first glowing body that follows the day (its tilt leans the path south, so that
    /// shadows are never straight down and stay long at noon). Without one, a path leaned 19°.
    fn sun(&self) -> [f32; 4] {
        let d = &content().dims[self.world.dim as usize];
        if !d.sky_light {
            return [0.0, 1.0, 0.0, 0.0];
        }
        // Clock packets normally arrive once a second. Use the same interpolated
        // time as the sky so long shadows do not jump on each packet.
        let time = self.smooth_time();
        // The sun's own path (chiacraft, sun shadows: leaned south as the sky draws it), dimmed by
        // the environment's sunlight as upstream's.
        let v = match self.sun_body() {
            Some(s) => sky::frame_of(s, sky::turn_of(s, d, time)).x_axis,
            None => {
                let a = d.day_turn(time) * std::f64::consts::TAU;
                SUN_LEAN * Vec3::new(a.cos() as f32, a.sin() as f32, 0.0)
            }
        };
        [v.x, v.y, v.z, v.y.max(0.0) * self.environment.values.sunlight]
    }

    /// The light the player holds (`Scene::hand`, `Scene::hand_light`): where it is relative to
    /// the camera (by the hand, a little below and in front of the eye, in first person or seen
    /// from behind) and its levels, the most any state of the held item's block gives (a lit
    /// campfire, a torch on any face). Zeros when the item gives no light.
    fn hand_light(&self, cam: &Camera) -> ([f32; 4], [f32; 4]) {
        let none = ([0.0; 4], [0.0; 4]);
        let stack = self.held();
        // Logged when what is held changes, to check the held light from a run's log.
        static LAST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);
        let changed = LAST.swap(stack.item, std::sync::atomic::Ordering::Relaxed) != stack.item;
        if stack.is_empty() {
            if changed {
                log::info!("held light: nothing held");
            }
            return none;
        }
        let c = content();
        let item = c.items.get(stack.item as usize);
        // The block it places (`ItemDef::block` is that block's first state, not the block), or else
        // the block of the same name (an item that places itself in more than one form may not
        // name one).
        let block = item
            .and_then(|i| i.block)
            .and_then(|st| c.states.get(st as usize))
            .map(|st| st.block)
            .or_else(|| {
                let name = item?.name.as_str();
                // Item and block names may differ in their namespace ("base:torch" and "torch").
                let short = |n: &str| n.rsplit(':').next().unwrap_or(n).to_string();
                let want = short(name);
                c.blocks
                    .iter()
                    .position(|b| b.name == name || short(&b.name) == want)
                    .map(|b| b as u32)
            });
        let Some(def) = block.and_then(|b| c.blocks.get(b as usize)) else {
            if changed {
                log::info!("held light: item {} ({}) places no block", stack.item, item.map_or("?", |i| i.name.as_str()));
            }
            return none;
        };
        let mut light = [0u8; 3];
        for st in def.first_state..def.first_state + def.states {
            if let Some(info) = c.states.get(st as usize) {
                for (l, e) in light.iter_mut().zip(info.light) {
                    *l = (*l).max(e);
                }
            }
        }
        if changed {
            log::info!("held light: item {} block {} levels {:?}", stack.item, def.name, light);
        }
        if light == [0; 3] {
            return none;
        }
        let eye = self.camera();
        let at = (eye.pos - cam.pos).as_vec3() + eye.forward() * 0.35 - Vec3::Y * 0.35;
        (at.extend(0.0).to_array(), [light[0] as f32 / 15.0, light[1] as f32 / 15.0, light[2] as f32 / 15.0, 0.0])
    }

    /// The sky's sun (`sun`): the first glowing body following the day.
    fn sun_body(&self) -> Option<&'static crate::registry::SkyDef> {
        content()
            .game
            .sky
            .get(self.world.dim as usize)?
            .iter()
            .find(|s| s.kind == weft_abi::sky_kind::BODY && s.glow != 0 && s.orbit.is_infinite())
    }

    /// The sky's moon (`moon`): the first other body (the base game's sun, then its moon).
    fn moon_body(&self) -> Option<&'static crate::registry::SkyDef> {
        let sun = self.sun_body();
        content()
            .game
            .sky
            .get(self.world.dim as usize)?
            .iter()
            .find(|s| s.kind == weft_abi::sky_kind::BODY && !sun.is_some_and(|x| std::ptr::eq(x, *s)))
    }

    /// Toward the moon where the sky draws it, and in w how much light it gives: its phase
    /// (`moon_light`, 1 full, 0 new) times how high it stands (none below the horizon). A moon that
    /// lags the day by its phase is up all night when full, half the night at a half moon and only
    /// by day when new (`Scene::moon`). Without a moon body, opposite the sun.
    fn moon(&self) -> [f32; 4] {
        let d = &content().dims[self.world.dim as usize];
        if !d.sky_light {
            return [0.0, -1.0, 0.0, 0.0];
        }
        let v = match self.moon_body() {
            Some(s) => sky::frame_of(s, sky::turn_of(s, d, self.smooth_time())).x_axis,
            None => {
                let s = self.sun();
                -Vec3::new(s[0], s[1], s[2])
            }
        };
        let up = ((v.y + 0.02) / 0.14).clamp(0.0, 1.0);
        let up = up * up * (3.0 - 2.0 * up);
        [v.x, v.y, v.z, self.moon_light() * up]
    }

    /// The plane the moon turns in (`settled`).
    fn moon_plane(&self) -> glam::Mat3 {
        self.moon_body().map_or_else(|| self.sun_plane(), |s| sky::frame_of(s, 0.0))
    }

    /// The plane the sun turns in (its x and y axes; `settled`).
    fn sun_plane(&self) -> glam::Mat3 {
        self.sun_body().map_or(SUN_LEAN, |s| sky::frame_of(s, 0.0))
    }

    /// The moon's light by its phase, 1 full to 0 new: vanilla's eight phases, one a day, the one
    /// the sky's moon picture shows (`sky.rs`).
    fn moon_light(&self) -> f32 {
        let d = &content().dims[self.world.dim as usize];
        let day = if d.day_length != 0 { d.day_length as f64 } else { 24000.0 };
        let phase = (self.smooth_time() / day).floor().rem_euclid(8.0);
        (0.5 + 0.5 * (phase * std::f64::consts::TAU / 8.0).cos()) as f32
    }

    /// The shadow map's bindless index (set when it was made).
    fn shadow_index(&self, _t: weft_render::TextureId) -> u32 {
        self.shadow_index
    }

    /// `core:rt_shadows` turned on or off: the scene made (or let go), and whether the world shader
    /// has to be composed again (the app does it before anything of the frame draws with it).
    pub fn rt_switch(&mut self, gpu: &mut dyn Backend) -> bool {
        let shadows = shadow_setting("core:rt_shadows", 0.0) > 0.5;
        let reflections = shadow_setting("core:rt_reflections", 0.0) > 0.5;
        let traced = shadow_setting("core:path_traced", 0.0) > 0.5;
        // chiacraft: path tracing traces the sun itself, so it takes the traced-sun mode on its own,
        // `core:rt_shadows` off or on: the scene then marks it (`Scene::rt.x` 2, or 3 plain), the
        // world's shader leaves its rays to it and the near map drops the terrain. With it only on
        // `core:rt_shadows`, path tracing alone left `rt.x` 0 (stage-1 scripts, 11-26).
        self.render.set_rt_modes(shadows || traced, reflections);
        self.render.set_rt(gpu, shadows || reflections || traced);
        self.render.rt_reload
    }

    /// The opaque cubes' depth into `depth` before the world's pass (`WorldRenderer::depth_prepass`),
    /// when this frame's draw is set for it: true, and the world's pass keeps that depth.
    pub fn depth_prepass(&self, list: &mut weft_render::CommandList, depth: weft_render::TextureId) -> bool {
        self.render.depth_prepass(list, depth)
    }

    /// What `render` left to draw over the path tracer's composite (the blended particles, the
    /// weather, the hand and the overlays), swapped for `spare` (handed back cleared next frame).
    pub fn swap_over_pt(&mut self, spare: CommandList) -> CommandList {
        std::mem::replace(&mut self.over_pt, spare)
    }

    /// Path traced lighting (`core:path_traced`, `WorldRenderer::path_trace`), after the world's
    /// pass into `target` (the world's image, its size `size`) and before the effects: first the
    /// G-buffer pass (`WorldRenderer::gbuffer_pass`), then the traced light. With `denoised` (a
    /// denoiser is ready) the composite leaves the light out for `Denoiser::run` and `pt_finish`.
    /// Whether it traced, and whether that trace was left for the denoiser (never under `pt_debug`).
    #[allow(clippy::too_many_arguments)]
    pub fn path_trace(
        &mut self,
        gpu: &mut dyn Backend,
        list: &mut CommandList,
        slot: usize,
        depth: weft_render::TextureId,
        target: weft_render::Target,
        size: (u32, u32),
        denoised: bool,
    ) -> (bool, bool) {
        self.pt_diffuse = 0.0;
        if shadow_setting("core:path_traced", 0.0) <= 0.5 {
            return (false, false);
        }
        let debug = shadow_setting("core:pt_debug", 0.0) as u32;
        let denoised = denoised && debug == 0;
        // The G-buffer (albedo, normal and roughness, spec) the denoisers read: `render.gb_images`.
        crate::diag::probe(list, "pt_before");
        self.render.gbuffer_pass(gpu, list, depth, size);
        crate::diag::probe(list, "pt_gbuffer");
        let traced = self
            .render
            .path_trace(gpu, list, slot, depth, target, size, debug, denoised);
        if traced && let Some((diffuse, _, _)) = self.render.pt_images {
            self.pt_diffuse = gpu.texture_index(diffuse) as f32 + 1.0;
        }
        (traced, traced && denoised)
    }

    /// Sun shadows (`sun_shadows` packs), first their light, before the world is drawn (its scene
    /// samples the map with it): from the sun, or the moon once it has set, an orthographic box
    /// `SHADOW_REACH` blocks to each side of the camera along the light, moved in whole texels so
    /// its edges do not crawl as the camera moves. `render_shadows` then draws the map.
    pub fn prepare_shadows(&mut self, gpu: &mut dyn Backend) {
        self.shadow.1 = false;
        self.shadow_far.1 = false;
        self.shadow_far_job = None;
        // chiacraft (`core:shadow_mid`): none this frame unless set below.
        self.shadow_mid.light = None;
        self.shadow_mid.job = None;
        // `--no-shadows`: a benchmark leaving the shadow map out.
        let level = shadow_setting("core:shadows", 2.0) as u32;
        if level == 0
            || !self.render.has_shadows()
            || !content().dims[self.world.dim as usize].sky_light
            || crate::app::api::launch_options().contains_key("no-shadows")
        {
            return;
        }
        // A new size: both maps are made again at it.
        let size = match shadow_setting("core:shadow_size", 2048.0) as u32 {
            0..=1535 => 1024,
            1536..=3071 => 2048,
            _ => 4096,
        };
        if size != self.shadow_size {
            for t in [self.shadow_map.take(), self.shadow_far_map.take(), self.shadow_far_back.take().map(|b| b.0)]
                .into_iter()
                .flatten()
                .chain(self.shadow_tint.take().into_iter().flat_map(|(ts, _)| ts))
            {
                gpu.destroy_texture(t);
            }
            self.forget_far_map();
            self.shadow_size = size;
        }
        // By day the sun's shadows, by night the moon's where it stands (none when it is down), or
        // from straight opposite the sun where the pack lights the night from there (`pack.cfg`
        // `moon_opposite_sun`, chiacraft's Bliss parity).
        let sun = self.sun();
        let moon = self.moon();
        let (light, plane) = if sun[1] > -0.06 {
            (Vec3::new(sun[0], sun[1], sun[2]), self.sun_plane())
        } else if crate::packs::moon_opposite_sun() {
            (-Vec3::new(sun[0], sun[1], sun[2]), self.sun_plane())
        } else {
            (Vec3::new(moon[0], moon[1], moon[2]), self.moon_plane())
        };
        // So low the shadows would run off the map (the pack fades them out above this).
        if light.y < 0.02 {
            return;
        }
        let map = |gpu: &mut dyn Backend, label: &str| {
            gpu.create_texture(
                &weft_render::TextureDesc { width: size, height: size, mips: 1, format: weft_render::Format::Depth32, render_target: true },
                label,
            )
        };
        if self.shadow_map.is_none() {
            let t = map(gpu, "shadow map");
            self.shadow_index = gpu.texture_index(t);
            self.shadow_map = Some(t);
        }
        if self.shadow_tint.is_none() && self.render.has_shadow_tint() {
            let c = gpu.create_texture(
                &weft_render::TextureDesc {
                    width: size,
                    height: size,
                    mips: 1,
                    format: weft_render::Format::Rgba8Unorm,
                    render_target: true,
                },
                "shadow tint",
            );
            let d = map(gpu, "shadow tint depth");
            self.shadow_tint = Some(([c, d], [gpu.texture_index(c), gpu.texture_index(d)]));
        }
        if self.shadow_far_map.is_none() {
            let t = map(gpu, "far shadow map");
            self.shadow_far_index = gpu.texture_index(t);
            self.shadow_far_map = Some(t);
            self.forget_far_map();
        }
        // The far map's reach (`core:shadow_far`: auto 2000 with the HDR world, 400 without; to 2400):
        // drawn again when it changes.
        let set = shadow_setting("core:shadow_far", 0.0) as f32;
        let auto = if crate::post::hdr() { 2000.0 } else { FAR_REACH };
        let reach = if set <= 0.0 { auto } else { set.clamp(200.0, 2400.0) };
        if reach != self.shadow_far_reach {
            self.shadow_far_reach = reach;
            self.forget_far_map();
        }
        // chiacraft: drawn again when the distant trees go into it or out (`core:shadow_far_trees`).
        let trees = self.render.forest_shadows();
        if trees != self.shadow_far_trees {
            self.shadow_far_trees = trees;
            self.forget_far_map();
        }
        let cam = self.render_camera();
        // The near map is drawn every frame. Only the cached maps need angular steps.
        self.shadow = (light_box(light.normalize(), cam.pos, near_shadow_reach().0, SHADOW_DEPTH, size), true);
        let dir = settled(light, plane);
        // The far map about a place in the world, not the camera: built about the camera, its box
        // moved by a fraction of a texel every frame the player moved, and it was drawn again each
        // frame (Research round 16, #8: +4,500 draw records a frame walking, about 0.6 ms on the
        // Mac). Snapped to `FAR_ANCHOR` blocks, it stays put until the player crosses into
        // another cell; seen from the camera it is the same box, moved by camera less anchor.
        let anchor = ((cam.pos / FAR_ANCHOR).floor() + 0.5) * FAR_ANCHOR;
        let anchored = light_box(dir, anchor, reach, reach * FAR_DEPTH / FAR_REACH, size);
        self.shadow_far_anchored = anchored;
        // chiacraft (v64-speed): the world samples the map it has, with the light it was drawn
        // with, while a new one is drawn a share a frame (`plan_far_shadows`).
        let (held, at) = if level >= 2 { self.plan_far_shadows(gpu, anchored, anchor) } else { (anchored, anchor) };
        let from_cam = glam::Mat4::from_translation((cam.pos - at).as_vec3());
        self.shadow_far = (held * from_cam, level >= 2);
        // chiacraft (`core:shadow_mid`): the mid cascade, on the far map's light steps.
        if level >= 2 {
            self.shadow_mid
                .prepare(gpu, dir, cam.pos, self.render.terrain_epoch, light_box);
        }
    }

    /// chiacraft (v64-speed): the far map holds nothing to trust any more (made again, a new reach
    /// or trees in or out): drawn again whole, and a redraw under way is dropped.
    fn forget_far_map(&mut self) {
        self.shadow_far_drawn = None;
        self.shadow_far_pending = None;
        self.shadow_far_front = None;
        self.shadow_far_job = None;
    }

    /// chiacraft (v64-speed): whether the far map is drawn again, and this frame's share of it.
    /// Kept from an earlier frame while neither the light about its anchor (in whole texels and
    /// `settled` steps) nor the terrain has moved: walking within a cell, the far map costs
    /// nothing. Terrain that loads (every mesh bumps `terrain_epoch`) waits FAR_TERRAIN_WAIT
    /// frames and a time of the draw's cost's share. A redraw costing more than FAR_PART_SECS is
    /// drawn into the second map over several frames, a share each (`WorldRenderer::draw_shadow`'s
    /// `part`), and the maps swap the frame its last share is drawn (the far pass comes before the
    /// world's). Returns the light about its anchor, and the anchor, of the map the world samples
    /// this frame.
    fn plan_far_shadows(&mut self, gpu: &mut dyn Backend, anchored: glam::Mat4, anchor: glam::DVec3) -> (glam::Mat4, glam::DVec3) {
        let Some(front) = self.shadow_far_map else { return (anchored, anchor) };
        let front_index = self.shadow_far_index;
        // Never keep sampling a stale cascade through a teleport or a jump
        // in the solar clock. A new job clears the partial back map at part 0.
        let discontinuity = self.shadow_far_front.is_some_and(|(held, at)| {
            let direction = |m: glam::Mat4| m.row(2).truncate().normalize_or_zero();
            (anchor - at).length() > f64::from(self.shadow_far_reach) * 0.5
                || direction(held).dot(direction(anchored)) < 0.999
        });
        if discontinuity {
            self.shadow_far_pending = None;
            self.shadow_far_drawn = None;
        }
        if self.shadow_far_pending.is_none() {
            self.shadow_far_age = self.shadow_far_age.saturating_add(1);
            let drawn = (anchored.to_cols_array(), self.render.terrain_epoch);
            let light_moved = self.shadow_far_drawn.is_none_or(|d| d.0 != drawn.0);
            let terrain_moved = self.shadow_far_drawn.is_some_and(|d| d.1 != drawn.1);
            // And a time of its cost's share, so a big view's map (3 million records at view 64)
            // stays a small part of the frames while terrain streams in at any frame rate: 10
            // frames at 100 fps redrew it ten times a second.
            let (last, cost) = self.shadow_far_cost;
            let waited = last.is_none_or(|t| t.elapsed().as_secs_f32() >= cost * FAR_TERRAIN_SHARE);
            if !light_moved && (!terrain_moved || self.shadow_far_age < FAR_TERRAIN_WAIT || !waited) {
                return self.shadow_far_front.unwrap_or((anchored, anchor));
            }
            self.shadow_far_drawn = Some(drawn);
            self.shadow_far_age = 0;
            self.shadow_far_redraws.0[if light_moved { 0 } else { 1 }] += 1;
            let now = std::time::Instant::now();
            let since = *self.shadow_far_redraws.1.get_or_insert(now);
            if now.duration_since(since).as_secs_f32() >= 10.0 {
                let [light, terrain] = self.shadow_far_redraws.0;
                log::info!(
                    "far shadow map: drawn {} times in {:.0} s ({light} light moved, {terrain} terrain changed), {} distant tree quads in it, last cost {:.1} ms",
                    light + terrain,
                    now.duration_since(since).as_secs_f32(),
                    self.render.far_forest_quads,
                    cost * 1000.0,
                );
                self.shadow_far_redraws = ([0; 2], Some(now));
            }
            // Recording a large cascade can take 1 ms on the CPU while its
            // rasterization takes 12 ms. Use the most recent completed GPU
            // frame (milliseconds, no readback stall or probes required) to
            // spread that burst. Keep the count fixed until the map swaps.
            let parts = if self.shadow_far_front.is_none() || discontinuity {
                1
            } else {
                let cpu_parts = (cost / FAR_PART_SECS).ceil() as u32;
                let gpu_parts = if self.shadow_far_reach > FAR_REACH {
                    let ms = gpu.gpu_times().iter().sum::<f32>();
                    if ms >= 16.0 { 4 } else if ms >= 8.0 { 3 } else { 2 }
                } else {
                    1
                };
                cpu_parts.max(gpu_parts).min(FAR_PARTS_MAX)
            };
            self.shadow_far_pending = Some(FarPending { anchored, anchor, part: 0, parts, cost: 0.0 });
        }
        let p = *self.shadow_far_pending.as_ref().expect("planned above");
        let last = p.part + 1 == p.parts;
        let target = if p.parts == 1 {
            front
        } else {
            let (back, _) = *self.shadow_far_back.get_or_insert_with(|| {
                let t = gpu.create_texture(
                    &weft_render::TextureDesc {
                        width: self.shadow_size,
                        height: self.shadow_size,
                        mips: 1,
                        format: weft_render::Format::Depth32,
                        render_target: true,
                    },
                    "far shadow map (drawn over frames)",
                );
                (t, gpu.texture_index(t))
            });
            if last {
                // Its last share: the maps swap now, so this frame's world samples the new one.
                let (b, bi) = self.shadow_far_back.take().expect("made above");
                self.shadow_far_back = Some((front, front_index));
                self.shadow_far_map = Some(b);
                self.shadow_far_index = bi;
            }
            back
        };
        self.shadow_far_job = Some(FarJob { target, anchored: p.anchored, anchor: p.anchor, part: p.part, parts: p.parts });
        if last {
            self.shadow_far_front = Some((p.anchored, p.anchor));
        }
        self.shadow_far_front.unwrap_or((anchored, anchor))
    }

    /// The sun's shadow map, after `render` posed this frame's models (the pass is put before the
    /// world's in the frame's list): the terrain and the models, the player's own body too.
    pub fn render_shadows(&mut self, gpu: &mut dyn Backend, list: &mut CommandList, frame: &FrameInfo) {
        let (Some(map), Some(_)) = (self.shadow_map, self.shadow_far_map) else { return };
        let cam = self.render_camera();
        while self.shadow_bufs.len() < gpu.frames_in_flight() {
            self.shadow_bufs.push(gpu.create_buffer(
                size_of::<Scene>() as u64,
                weft_render::usage::STORAGE | weft_render::usage::HOST,
                "shadow scene",
            ));
        }
        let mut scene = self.scene(&cam, frame);
        // The map is the pass's target: nothing in it may sample it.
        scene.shadow = [0.0; 4];
        scene.shadow_tint = [0.0; 4];
        if let (light, true) = self.shadow {
            self.render_near_shadows(gpu, list, frame, &cam, light, map, scene);
        }
        // With `core:gpu_probes`: the near map's time, the far map's share, then the app's
        // `shadow_map` is the mid cascade's.
        crate::diag::probe(list, "sh_near");
        self.render_far_shadows(gpu, list, frame, &cam, scene);
        crate::diag::probe(list, "sh_far");
        self.render_mid_shadows(gpu, list, frame, &cam, scene);
    }

    /// chiacraft (`core:shadow_mid`): the mid cascade, the cubes alone, kept between frames as the
    /// far one is, and a costly redraw drawn a share a frame (`ShadowMid::prepare`).
    fn render_mid_shadows(&mut self, gpu: &mut dyn Backend, list: &mut CommandList, frame: &FrameInfo, cam: &Camera, mut scene: Scene) {
        use crate::chiacraft::shadow_mid::MID_CASCADE;
        let Some(job) = self.shadow_mid.job.take() else { return };
        let began = std::time::Instant::now();
        // Its light from where the camera is now: each share lands where the others do in the map.
        let light = job.anchored * glam::Mat4::from_translation((cam.pos - job.anchor).as_vec3());
        while self.shadow_mid.bufs.len() < gpu.frames_in_flight() {
            let b =
                gpu.create_buffer(size_of::<Scene>() as u64, weft_render::usage::STORAGE | weft_render::usage::HOST, "mid shadow scene");
            self.shadow_mid.bufs.push(b);
        }
        scene.view_proj = light.to_cols_array_2d();
        scene.shadow_far = [0.0; 4];
        scene.shadow_mid = [0.0; 4];
        let buf = self.shadow_mid.bufs[frame.slot];
        gpu.mapped(buf)[..size_of::<Scene>()].copy_from_slice(bytemuck::bytes_of(&scene));
        // Cleared by the first share, kept by the others.
        let clear = if job.part == 0 { Some(0.0) } else { None };
        list.push(weft_render::Cmd::BeginPass { motion: None, color: None, depth: Some((job.target, clear)) });
        self.render
            .draw_shadow(gpu, list, frame, cam, light, buf, MID_CASCADE, &[], false, (job.part, job.parts));
        list.push(weft_render::Cmd::EndPass);
        self.shadow_mid.share_drawn(began.elapsed().as_secs_f32());
    }

    /// The near cascade: the terrain and the models, the player's own body too.
    #[allow(clippy::too_many_arguments)]
    fn render_near_shadows(
        &mut self,
        gpu: &mut dyn Backend,
        list: &mut CommandList,
        frame: &FrameInfo,
        cam: &Camera,
        light: glam::Mat4,
        map: weft_render::TextureId,
        mut scene: Scene,
    ) {
        scene.view_proj = light.to_cols_array_2d();
        // A bent map (`core:shadow_warp`): the pass's vertex shaders bend what they draw
        // (common.wgsl's `shadow_warp`, on `scene.shadow.z` -1).
        if near_shadow_reach().1 < 0.0 {
            scene.shadow = [0.0, 0.0, -1.0, 0.0];
        }
        let buf = self.shadow_bufs[frame.slot];
        gpu.mapped(buf)[..size_of::<Scene>()].copy_from_slice(bytemuck::bytes_of(&scene));
        list.push(weft_render::Cmd::BeginPass { motion: None, color: None, depth: Some((map, Some(0.0))) });
        // Leaning structures (chiacraft, a falling tree) cast theirs, turned.
        let leaning: Vec<(u64, DVec3, (Vec3, glam::Quat))> = self
            .entities
            .iter()
            .filter(|(_, e)| e.structure.is_some())
            .filter_map(|(&id, e)| {
                e.lean
                    .map(|l| (id, physics::Transform::of(e.pos).origin(), (l.pivot, l.now())))
            })
            .collect();
        // With traced shadows (`core:rt_shadows`) the terrain casts by its rays: the near map then
        // holds the models alone (mobs, the player), which the world's rays don't see.
        if !self.render.rt_traced() {
            self.render
                .draw_shadow(gpu, list, frame, cam, light, buf, 0, &leaning, false, (0, 1));
        }
        // With `core:gpu_probes` (12-05): the terrain's share, the models' (`sh_models`), then the
        // tint maps' (`sh_near`).
        crate::diag::probe(list, "sh_terrain");
        self.entity_render.draw_shadow(gpu, list, frame, buf);
        list.push(weft_render::Cmd::EndPass);
        crate::diag::probe(list, "sh_models");
        // The see-through blocks into the tint maps, with the same light: white and the far end
        // where none stands (gap table #20).
        if let Some(([color, depth], _)) = self.shadow_tint.filter(|_| self.render.has_shadow_tint()) {
            list.push(weft_render::Cmd::BeginPass {
                motion: None,
                color: Some((weft_render::Target::Texture(color), Some([1.0, 1.0, 1.0, 1.0]))),
                depth: Some((depth, Some(0.0))),
            });
            self.render
                .draw_shadow(gpu, list, frame, cam, light, buf, 2, &leaning, true, (0, 1));
            list.push(weft_render::Cmd::EndPass);
        }
    }

    /// The far cascade: the terrain alone, coarser, to where hills stand far off.
    fn render_far_shadows(&mut self, gpu: &mut dyn Backend, list: &mut CommandList, frame: &FrameInfo, cam: &Camera, mut scene: Scene) {
        // Planned by `plan_far_shadows`: this frame's share of a far map, if one is being drawn.
        let (Some(job), true) = (self.shadow_far_job.take(), self.shadow_far.1) else { return };
        let began = std::time::Instant::now();
        while self.shadow_far_bufs.len() < gpu.frames_in_flight() {
            self.shadow_far_bufs.push(gpu.create_buffer(
                size_of::<Scene>() as u64,
                weft_render::usage::STORAGE | weft_render::usage::HOST,
                "far shadow scene",
            ));
        }
        // Its light from where the camera is now: each share lands where the others do in the map.
        let far = job.anchored * glam::Mat4::from_translation((cam.pos - job.anchor).as_vec3());
        scene.view_proj = far.to_cols_array_2d();
        scene.shadow_far = [0.0; 4];
        let far_buf = self.shadow_far_bufs[frame.slot];
        gpu.mapped(far_buf)[..size_of::<Scene>()].copy_from_slice(bytemuck::bytes_of(&scene));
        // Cleared by the first share, kept by the others.
        let clear = if job.part == 0 { Some(0.0) } else { None };
        list.push(weft_render::Cmd::BeginPass { motion: None, color: None, depth: Some((job.target, clear)) });
        self.render
            .draw_shadow(gpu, list, frame, cam, far, far_buf, 1, &[], false, (job.part, job.parts));
        list.push(weft_render::Cmd::EndPass);
        let Some(p) = self.shadow_far_pending.as_mut() else { return };
        p.cost += began.elapsed().as_secs_f32();
        p.part += 1;
        if p.part >= p.parts {
            // What the whole map cost, for the next redraw's shares and the terrain's wait.
            self.shadow_far_cost = (Some(std::time::Instant::now()), p.cost);
            self.shadow_far_pending = None;
        }
    }

    /// `list` goes in the world's pass, `early` before it.
    /// The world into `list`; into `after` what is drawn over it once the depth of the solid world
    /// has been taken for the next frame's occlusion culling: the sky, clouds, translucent
    /// things, particles, weather and the hand, none of which hide what is behind them for good.
    pub fn render(
        &mut self,
        gpu: &mut dyn Backend,
        list: &mut CommandList,
        after: &mut CommandList,
        early: &mut CommandList,
        frame: &FrameInfo,
        textures: &GameTextures,
        signs: &[crate::gpu_layout::GpuBox],
        animate_lod: bool,
    ) -> bool {
        world_render::poll_budget(gpu);
        self.entity_render.local = self.player_id;
        for (entity, skin) in std::mem::take(&mut self.entity_render.skin_pending) {
            self.entity_render.set_skin(gpu, entity, &skin);
        }
        let cam = self.render_camera();
        if self.has_world() {
            let remaining = (self.budget * 2).saturating_sub(std::time::Duration::from_secs_f64(self.spent));
            // chiacraft (lod-flight, 12-07, review #1): never under the far tiles' own floor.
            let far_budget = self.budget.min(remaining).max(lod_upload_floor());
            let normal_fov = self.base_camera_fov() * self.player.zoom.max(1.0);
            let lod_cam = Camera { fov: self.cameras.lod_fov, ..cam };
            let _span = crate::diag::span("render/lod update");
            self.lod.update(
                gpu,
                &mut self.render,
                &mut self.world,
                textures,
                self.seed,
                &lod_cam,
                frame,
                early,
                self.gpu_terrain.far_lod_pipeline,
                normal_fov,
                self.view_radius,
                far_budget,
                animate_lod,
            );
        }
        // Ray tracing's scene (`core:rt_shadows`): this frame's builds and its TLAS, before the
        // world's draws that bind it (`app` switched the world shader before this, `rt_switch`).
        // chiacraft (pt-resume): under the path tracer the mobs posed last frame go in too.
        let pt = self.render.pt_ready();
        self.entity_render.rt_mob_reach = if pt { RT_MOB_REACH } else { 0.0 };
        let mobs = pt.then_some(&self.entity_render.rt_mobs);
        self.render.rt_frame(gpu, early, frame.slot, &cam, mobs);
        // The ground's height for the pack (chiacraft's mist banks), before the scene reads it.
        self.ground_map
            .frame(gpu, crate::settings::ground_map(), cam.pos, &self.world);
        let field = self.weather_field(self.ticks() as f64);
        let storm_on = crate::packs::in_use() && !crate::app::api::plain() && self.has_world();
        let sun = self.sun();
        self.storms.frame(gpu, storm_on, cam.pos, &self.world, &self.lod, field, sun, self.frame_dt);
        self.world_extent = (frame.width, frame.height);
        let reach = self.radiance_reach(pt);
        self.radiance.frame(gpu, early, reach, cam.pos, &self.world, &self.sky.assets);
        self.data_textures.frame(gpu);
        let mut scene = self.scene(&cam, frame);
        (scene.taa, scene.taa_prev, scene.taa_prev_inv) = self.taa_frame(&cam, frame);
        let aspect = frame.width as f32 / frame.height.max(1) as f32;
        self.frame_camera = Some(FrameCamera {
            view: cam.view(),
            proj: cam.proj_plain(aspect),
            prev: glam::Mat4::from_cols_array_2d(&scene.taa_prev),
            fresh: scene.taa[2] == 0.0,
            fov_y: cam.fov.to_radians(),
            aspect,
        });
        // The calm world pipelines (`gpu_layout::CALM_OFF`) while nothing they leave out is on, read
        // from the scene the shaders see: no fog in the air, no thunder, no held light, the eye in
        // no liquid (the fog then starts at 0.6 of its end).
        let hand = scene.hand_light;
        let calm = scene.weather[2] <= 0.0
            && scene.lightning[2] < 0.05
            // A distant bolt can illuminate terrain while the listener is still dry.
            && scene.lightning_start[0][3] <= 0.0
            && hand[0].max(hand[1]).max(hand[2]) <= 0.0
            && (scene.params[0] - 0.6 * scene.params[1]).abs() <= 0.5;
        // And dry (`gpu_layout::DRY_OFF`): no rain, the ground dry, no puddles, no snow lying here.
        let dry = scene.fog_color[3] <= 0.0 && scene.canopy[1] <= 0.0 && scene.canopy[2] <= 0.0 && scene.ground[0] <= 0.0;
        self.render.finish_calm(gpu);
        self.render.set_calm(if calm { 1 + dry as u8 } else { 0 });
        while self.scene_bufs.len() < gpu.frames_in_flight() {
            self.scene_bufs.push(gpu.create_buffer(
                size_of::<Scene>() as u64,
                weft_render::usage::STORAGE | weft_render::usage::HOST,
                "scene",
            ));
        }
        let scene_buf = self.scene_bufs[frame.slot];
        // Opaque blocks, then entities and cutout particles, then what is seen through:
        // translucent blocks, cracks and gizmo fills, blended particles, and the hand.
        let frames: Vec<(u64, physics::Transform)> = self
            .entities
            .iter()
            .filter(|(_, e)| e.structure.is_some())
            .map(|(&id, e)| (id, e.place_at(self.anim_tick())))
            .collect();
        // The world's light on each, as the server worked it out when it got there.
        let lights: rustc_hash::FxHashMap<(u64, IVec3), u32> = frames
            .iter()
            .filter_map(|(id, _)| self.entities.get(id).map(|e| (*id, e)))
            .flat_map(|(id, e)| e.world_light.iter().map(move |(cp, l)| ((id, *cp), *l)))
            .collect();
        // How each leans (chiacraft): its pivot and rotation now.
        let leans: rustc_hash::FxHashMap<u64, (Vec3, glam::Quat)> = self
            .entities
            .iter()
            .filter_map(|(&id, e)| e.lean.map(|l| (id, (l.pivot, l.now()))))
            .collect();
        let dry: Vec<_> = frames
            .iter()
            .filter_map(|(id, place)| {
                let e = self.entities.get(id)?;
                (!e.dry_boxes.is_empty()).then_some((*place, e.dry_boxes.as_slice()))
            })
            .collect();
        let s = crate::diag::span("render/world");
        // chiacraft (cavecost): in a cave or under a roof the far depth prepass leaves out the far
        // tiles in the cubes' mask (`lod_pre_enclosed`).
        self.render.lod_pre_enclosed = self.enclosed();
        self.render
            .draw(gpu, list, early, frame, &cam, scene_buf, &frames, &lights, &leans, &dry);
        drop(s);
        let lit: Vec<u32> = frames
            .iter()
            .map(|(id, _)| {
                self.entities
                    .get(id)
                    .map_or(crate::world::light::SKY_FULL as u32, |e| {
                        e.world_light
                            .values()
                            .copied()
                            .max()
                            .unwrap_or(crate::world::light::SKY_FULL as u32)
                    })
            })
            .collect();
        self.wires.draw(list, &cam, scene_buf, &frames, &lit);
        let mut late = std::mem::take(&mut self.late);
        late.clear();
        // The sky fills what the opaque world left, and translucent things are seen against it.
        let overlays = self.overlays(textures);
        let s = crate::diag::span("render/sky");
        // Soft clouds trace against the copy of the world (`behind`), made after this.
        self.sky.soft_possible = self.behind[2] > 0.5;
        // The mist's volume, when there is mist and the eye is out of liquids (`fog_through`).
        // Not in the plain look (`api::plain`): vanilla has no mist; it is the shader pack's.
        self.sky.froxels_possible = self.fog >= 0.005 && self.eye_liquid().is_none() && !crate::app::api::plain();
        let ticks = self.smooth_time();
        let weather_ticks = self.ticks() as f64 + self.accum.clamp(0.0, STEP) * self.tick_rate;
        // chiacraft: the sky draws the dimension's cloud picture (our soft clouds and the pack's
        // boxes read it) unless `--weather-clouds` asks for upstream's volumetric weather clouds
        // (the clouds A/B, notes/ENGINE_CHANGES.md 10b). Weather itself still uses the field.
        let precipitation = self.weather_field(weather_ticks);
        let mut weather = precipitation;
        if !crate::app::api::launch_options().contains_key("weather-clouds") {
            weather.clouds = None;
        }
        let environment = &self.environment.values;
        let world_depth = (self.sky.has_atmosphere()
            && weather.clouds.is_some()
            && environment.cloud_opacity > 0.0
            && environment.sky_opacity > 0.0
            && environment.cloud_fog_end > 0.0)
            .then(|| {
                self.render
                    .occlusion
                    .capture_buffer(gpu, [frame.width, frame.height])
            });
        let (cloud, atmosphere) = self.sky.draw(
            gpu,
            &mut late,
            frame,
            &cam,
            scene_buf,
            scene.fog_color[3],
            world_depth,
            &self.world,
            ticks,
            weather,
            self.render.occlusion.has_pyramid(),
            scene.cloud_lod[1].min(environment.cloud_fog_end),
            self.camera().pos.y,
            &self.environment.values,
            &self.lightning,
            &self.environment.sky,
            &overlays,
        );
        drop(s);
        scene.cloud = cloud;
        if let Some(ref atmosphere) = atmosphere {
            scene.atmosphere_extent = [frame.width, frame.height, 0, 0];
            scene.atmosphere_cache = atmosphere.cache;
            scene.cloud_cache = atmosphere.cloud_origin;
            scene.rain_cover = atmosphere.cover_origin;
        }
        // The sky readied this frame's soft clouds: their fields in the scene.
        (scene.soft_clouds, scene.prev_view_proj, scene.cloud_moved) = self.sky.soft.scene;
        scene.frame_look = self.sky.frame_look.scene;
        scene.frame_look[1] = self.eye_sky;
        scene.frame_look[3] = self.exposure_last as f32;
        scene.froxels = self.sky.froxels.scene;
        scene.screen_shade = self.sky.screen_shade.scene;
        scene.sky_map = self.sky.sky_map.scene;
        scene.sky_map[1] = self.sky.frame_look.parts;
        scene.upscale[1..3].copy_from_slice(&self.sky.cloud_cover.indices());
        scene.cloud_shadow = self.sky.cloud_shadow.scene;
        scene.cloud_shadow[2] = self.cave;
        scene.cloud_shadow[3] = self.bliss_noise(gpu);
        // The frame look kept where what it reads has not moved (sky-on-change): judged on the scene
        // as the GPU gets it.
        self.sky.frame_look.keep(&scene);
        gpu.mapped(scene_buf)[..size_of::<Scene>()].copy_from_slice(bytemuck::bytes_of(&scene));
        crate::diag::probe(&mut late, "late_sky");
        self.render
            .draw_translucent(&mut late, &cam, atmosphere.as_ref());
        let tick = self.anim_tick();
        self.wake_render
            .draw(gpu, &mut late, frame.slot, &cam, scene_buf, tick);
        let alive = self.joined && !self.dead && !self.mode.has(crate::tag_bits::game_mode::NO_INTERACT);
        let hand = (alive && self.camera_has(crate::tag_bits::camera::HAND) && !self.hide_gui).then(|| entity_render::Hand {
            lowered: 1.0 - self.hand_height,
            lag: (self.player.pitch - self.hand_view.0, angle_diff(self.player.yaw, self.hand_view.1)),
            bob: self.hand_bob(),
            body: self.first_person_model,
        });
        let me = (alive && (self.camera_has(crate::tag_bits::camera::BODY) || hand.is_some())).then_some(&self.me);
        // Where the camera doesn't draw the player's body (first person), it still casts its
        // shadow (chiacraft, sun shadows).
        let shadow_me = (self.shadow.1 && alive && !self.camera_has(crate::tag_bits::camera::BODY)).then_some(&self.me);
        let world = &self.world;
        let light = |p: IVec3| world.light_shown(p);
        let mut hand_late = std::mem::take(&mut self.hand_late);
        hand_late.clear();
        let mut cracks: Vec<entity_render::Crack> = self
            .others_mining
            .iter()
            .map(|&(_, pos, part, progress)| entity_render::Crack { pos, progress, place: physics::Transform::default(), part })
            .collect();
        cracks.extend(
            self.breaking
                .map(|(f, pos, progress)| entity_render::Crack { pos, progress, place: self.frame_place(f), part: self.breaking_part }),
        );
        let s = crate::diag::span("render/entities");
        let body_tick = self.anim_tick();
        let target = self
            .target
            .filter(|_| !self.hide_gui)
            .map(|h| (h, self.frame_place(h.frame)));
        self.entity_render.draw(
            gpu,
            list,
            frame,
            &cam,
            self.ticks(),
            &self.entities,
            &mut self.showing_blocks,
            body_tick,
            me,
            shadow_me,
            hand,
            textures,
            &light,
            &|p: IVec3| self.world.biome_at(p),
            &scene,
            scene_buf,
            target,
            self.placement_preview
                .filter(|(frame, _, _)| self.target.is_some_and(|hit| hit.frame == *frame))
                .map(|(_, p, part)| (p, part)),
            &cracks,
            &self.gizmo_lines,
            &self.gizmo_fills,
            signs,
            &mut hand_late,
        );
        drop(s);
        let s = crate::diag::span("render/particles and weather");
        // The blended particles and the weather into `over_pt`, then the hand and the overlays: the
        // app draws them after the path tracer's composite, which drew over them (rain, a torch's
        // smoke, the cracks, the outline: they write no depth, so its test took their pixels).
        let mut over = std::mem::take(&mut self.over_pt);
        over.clear();
        self.particles.draw(list, &mut over, scene_buf);
        self.weather_render
            .draw(gpu, &mut over, frame, &cam, scene_buf, &self.world, precipitation, weather_ticks, self.frame_dt, self.rain());
        drop(s);
        self.sky.draw_overlay(&mut hand_late, scene_buf);
        // Drawn by the app once the solid world's depth was taken for the next frame's occlusion
        // culling (upstream 85f85db9a): the sky, clouds, translucent things, particles, weather and
        // the hand hide nothing behind them for good. With the copy, after the copy.
        after.append(&mut late);
        over.append(&mut hand_late);
        (self.late, self.hand_late, self.over_pt) = (late, hand_late, over);
        after.push(weft_render::Cmd::Mark);
        world_depth.is_some()
    }

    pub(crate) fn sample_atmosphere(&mut self, list: &mut CommandList) {
        self.sky.sample_atmosphere(list);
    }

    /// The buffer this frame's world was drawn with (`gpu_layout::Scene`), once it was.
    pub fn scene_buffer(&self, slot: usize) -> Option<weft_render::BufferId> {
        self.scene_bufs.get(slot).copied()
    }

    /// Linear rgb, and in w how hard it rains (0..1) for shader packs (chiacraft: upstream's has 1).
    pub fn fog_color(&self) -> [f32; 4] {
        let values = &self.environment.values;
        sky::rained(Vec3::from_array(values.fog_color).powf(1.0 / 2.2), 1.0, values.fog_gray)
            .powf(2.2)
            .extend(self.sky_rain())
            .to_array()
    }
}

/// Ticks of an item used until it is let go (`abi::USE_HOLD`), as the server sends them.
pub(crate) fn endless_use(ticks: f32) -> bool {
    ticks >= (weft_abi::USE_HOLD >> 1) as f32
}

/// `v` turned about the up axis by `yaw` radians, as models turn with their yaw.
fn turn_y(v: DVec3, yaw: f32) -> DVec3 {
    glam::DQuat::from_rotation_y(yaw as f64) * v
}

/// The sun's shadow map: texels a side, blocks it reaches to each side of the camera, and the
/// depth of its box along the light (half of it on the sun's side of the camera).
/// A shadow setting (`core:shadows`, `core:shadow_size`), or `default` where the engine's configs
/// are not loaded.
fn shadow_setting(name: &str, default: f64) -> f64 {
    crate::config::by_name(name).map_or(default, crate::config::get)
}
/// The far cascade's reach and depth (blocks): hills a few hundred blocks off have shadows too.
const FAR_REACH: f32 = 400.0;
/// The far shadow map's anchor snaps to this many blocks (`prepare_shadows`): its 400 blocks to
/// each side cover the camera wherever it stands in the cell.
const FAR_ANCHOR: f64 = 32.0;
/// chiacraft (v64-speed): a far map redraw costing more than this of the frame thread is drawn
/// over several frames, about this much a frame, in at most FAR_PARTS_MAX shares.
const FAR_PART_SECS: f32 = 0.004;
const FAR_PARTS_MAX: u32 = 16;

/// chiacraft (v64-speed): a far map being drawn a share a frame (`Client::plan_far_shadows`).
#[derive(Clone, Copy)]
struct FarPending {
    anchored: glam::Mat4,
    anchor: glam::DVec3,
    part: u32,
    parts: u32,
    /// The frame thread's time on its shares so far.
    cost: f32,
}

/// chiacraft (v64-speed): this frame's share of a far map.
#[derive(Clone, Copy)]
struct FarJob {
    target: weft_render::TextureId,
    anchored: glam::Mat4,
    anchor: glam::DVec3,
    part: u32,
    parts: u32,
}
/// Seconds the weather's sky takes to gather (or clear) where the player is, and the rain to come
/// in once it has (`Client::weather_effects`); and how far apart the places are that it asks for
/// rain round the player (blocks: three across span about three chunks).
const GLOOM_SECS: f32 = 90.0;
const FALLS_SECS: f32 = 25.0;
const WEATHER_REACH: i32 = 24;

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Frames the far map waits before drawing in terrain that changed (about a sixth of a second).
const FAR_TERRAIN_WAIT: u32 = 10;
/// And at least this many times what its last drawing took the frame thread (chiacraft,
/// v64-speed): about 5 % of the time while terrain streams in, whatever the frame rate.
const FAR_TERRAIN_SHARE: f32 = 20.0;
const FAR_DEPTH: f32 = 1200.0;

/// The mist the pack's evening layer brings with it (chiacraft, `base:look_evening_mist`, 0 as made
/// and then none): as much as `/air` 0.3 a step (up to 3) with the sun low in the west, as Bliss's evening fog has
/// its own amount whatever the weather. Only what the shaders see (`Scene::weather`); the air's own
/// mist, and play, are untouched. Without it the layer drew nothing on a clear evening (lsAD_mist).
/// The same window as the pack's `evening_mist`.
fn evening_mist_floor(sun: [f32; 4]) -> f32 {
    let get = |name: &str| crate::config::by_name(name).map_or(0.0, |id| (crate::config::get(id) as f32).clamp(0.0, 3.0));
    let (k, dawn) = (get("base:look_evening_mist"), get("base:look_mist_clock"));
    if k <= 0.0 && dawn <= 0.0 {
        return 0.0;
    }
    let ss = |a: f32, b: f32, x: f32| {
        let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let (x, y) = (sun[0], sun[1]);
    // The mist clock (`base:look_mist_clock`): a dawn mist every morning, whatever the air, from the
    // sun 14° under the horizon to burnt off by 25° up, 0.1 at 1 (our dampest dawn mist), as
    // Bliss's morning mist comes by the clock. The pack does not take it out of the air's mist
    // (`air_mist`), so it lies as the dawn mist does.
    let morning = 0.1 * dawn * ss(-0.1, 0.1, x) * ss(-0.25, -0.1, y) * (1.0 - ss(0.2, 0.42, y));
    0.3 * k * ss(0.1, -0.1, x) * (1.0 - ss(0.03, 0.3, y)) * ss(-0.2, -0.05, y) + morning
}

/// The values of the settings the shader pack reads (`Scene::options`).
fn pack_options() -> crate::gpu_layout::PackOptions {
    let mut out = crate::gpu_layout::PackOptions::default();
    crate::packs::for_each_option(|i, value| out.0[i / 4][i % 4] = value as f32);
    // chiacraft: the options the world's pipelines in use were baked with (`gpu_layout::Bake`) as
    // they were baked until the ones baked anew are in, so the other passes switch with the world.
    for (i, v) in crate::gpu_layout::bake_in_use()
        .map(|b| b.opts)
        .unwrap_or_default()
    {
        if i < crate::packs::MAX_OPTIONS {
            out.0[i / 4][i % 4] = v;
        }
    }
    out
}

/// The sun's path leaned south when the sky has no sun to follow (`Client::sun`).
const SUN_LEAN: glam::Mat3 = glam::Mat3::from_cols(Vec3::X, Vec3::new(0.0, 0.944, 0.33), Vec3::new(0.0, -0.33, 0.944));

/// Quantize the cached maps along the orbit. Near the horizon the length of
/// a shadow changes by roughly height * angle_step / sin(elevation)^2.
/// Subdivide the usual step there so tree shadows move in smaller increments.
fn settled(dir: Vec3, plane: glam::Mat3) -> Vec3 {
    let divisions = if dir.y < 0.20 { 16_000.0 } else { 2_000.0 };
    let step = std::f32::consts::TAU / divisions;
    let l = plane.transpose() * dir;
    let a = (l.y.atan2(l.x) / step).round() * step;
    // Both bodies orbit in the plane's XY circle. Reconstruct from the
    // stepped angle alone. Roundoff in l.z and the projected radius would
    // otherwise invalidate the exact matrix cache even within one step.
    (plane * Vec3::new(a.cos(), a.sin(), 0.0)).normalize()
}

/// From camera-relative positions to an orthographic box along the light `dir` (toward it), `reach`
/// blocks to each side of the camera and `depth` deep (reverse depth: 1 nearest the light), moved in
/// whole texels of the world so its edges do not crawl as the camera moves.
fn light_box(dir: Vec3, cam: glam::DVec3, reach: f32, depth: f32, size: u32) -> glam::Mat4 {
    let up = if dir.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y };
    // Looking from the light's side of the camera toward it (right-handed, -z forward).
    let eye = dir * depth * 0.5;
    let f = -dir;
    let s = f.cross(up).normalize();
    let u = s.cross(f);
    let view = glam::Mat4::from_cols(
        glam::Vec4::new(s.x, u.x, -f.x, 0.0),
        glam::Vec4::new(s.y, u.y, -f.y, 0.0),
        glam::Vec4::new(s.z, u.z, -f.z, 0.0),
        glam::Vec4::new(-s.dot(eye), -u.dot(eye), f.dot(eye), 1.0),
    );
    // The camera's place across the light, in whole texels of the world (doubles: far from the
    // world's origin a float would lose them).
    let texel = 2.0 * reach as f64 / size as f64;
    let right = view.row(0).truncate().as_dvec3();
    let upward = view.row(1).truncate().as_dvec3();
    let across = glam::DVec2::new(cam.dot(right), cam.dot(upward));
    let off = (across - (across / texel).floor() * texel).as_vec2();
    let proj = glam::Mat4::from_cols(
        glam::Vec4::new(1.0 / reach, 0.0, 0.0, 0.0),
        glam::Vec4::new(0.0, 1.0 / reach, 0.0, 0.0),
        glam::Vec4::new(0.0, 0.0, 1.0 / depth, 0.0),
        glam::Vec4::new(off.x / reach, off.y / reach, 1.0, 1.0),
    );
    proj * view
}
const SHADOW_REACH: f32 = 80.0;
/// The near map's reach bent (`core:shadow_warp`): Bliss's shadow distance.
const SHADOW_REACH_BENT: f32 = 128.0;
/// The near map's reach (blocks to each side) and -1 where it is drawn bent toward the player
/// (`core:shadow_warp` with a pack that asks, `packs::shadow_warp`), else 1.
/// chiacraft (ultra-look): widened to `core:shadow_reach` where that is further. A pack trusting
/// its near shadows to 192 blocks (Ultra's) had asked the 128-block map past its edge, and the far
/// map's block-wide texels shaded a whole sunlit slope between (Ultra bisect, ub4 pose 01) and
/// streaked the light shafts (pose 07).
fn near_shadow_reach() -> (f32, f32) {
    let (reach, bend) = if crate::packs::shadow_warp() && shadow_setting("core:shadow_warp", 1.0) > 0.5 {
        (SHADOW_REACH_BENT, -1.0)
    } else {
        (SHADOW_REACH, 1.0)
    };
    (reach.max(shadow_setting("core:shadow_reach", 0.0) as f32), bend)
}
const SHADOW_DEPTH: f32 = 400.0;

/// Vanilla's swing starts over once past halfway.
fn restart_swing(swing: &mut Option<f32>) {
    if swing.is_none_or(|p| p >= 0.5) {
        *swing = Some(0.0);
    }
}

/// An arm's swing goes on, 0.3 seconds from start to end.
fn advance_swing(swing: &mut Option<f32>, dt: f32) {
    *swing = swing.map(|p| p + dt / 0.3).filter(|&p| p < 1.0);
}

use crate::physics::angle_diff;

/// One 20 Hz tick of player movement with vanilla's numbers (blocks per tick): acceleration
/// scaled by ground slipperiness, 0.91 air drag, 0.98 vertical drag, 0.08 gravity, 0.42 jump,
/// so jumps, sprint-jumps and parkur distances match.
/// Where on a player a rope holds it: its hands over its head, as a share of its height.
const ROPE_HOLD: f64 = 1.05;
/// The air's drag a step on a body swinging on a taut rope (0.91 off it).
const ROPE_DRAG: f64 = 0.995;

fn step_player(p: &mut LocalPlayer, input: &Input, block: &impl physics::Cells, gravity: f64, bodies: &[physics::Body]) {
    let c = content();
    // Held facing one way it stays put: in a bed.
    if let Some((pose, Some(yaw))) = p.forced {
        (p.yaw, p.pitch, p.vel, p.pose) = (yaw, 0.0, DVec3::ZERO, pose);
        p.eye = p.dims().eye;
        return;
    }
    // The body the player rides moves it first, like on the server.
    let hw = p.dims().half_width;
    if !p.noclip {
        let h = p.dims().height;
        let moved_by = physics::carried(c, block, &mut p.pos, hw, h, p.on_ground, &mut p.support, bodies, 0);
        if let Some(d) = moved_by.released {
            p.vel += d;
        }
    } else {
        p.support = None;
    }
    let mut fwd_in = 0.0f64;
    let mut side_in = 0.0f64;
    if input.held("core:forward") {
        fwd_in += 1.0;
    }
    if input.held("core:back") {
        fwd_in -= 1.0;
    }
    if input.held("core:left") {
        side_in -= 1.0;
    }
    if input.held("core:right") {
        side_in += 1.0;
    }
    let sneak = input.held("core:sneak");
    let crawl = input.held("core:crawl");
    let jump = input.held("core:jump");
    // Sprinting needs forward movement and stops when walking backwards, sneaking or crawling; in
    // flight the sneak key goes down and keeps it.
    let sprint = input.held("core:sprint") && fwd_in > 0.0 && (!sneak || p.flying) && !crawl && !p.using && (p.can_sprint || p.flying);
    // A liquid it swims in, at the eyes, or at the feet once it lies down.
    let low = p.pose.def().tilt != weft_abi::pose_tilt::UPRIGHT;
    let swim_at = p.pos + DVec3::Y * if low { 0.1 } else { p.dims().eye };
    let in_swim_liquid = physics::liquid_at(c, block, swim_at).is_some_and(|l| p.swims_in.get(l as usize) == Some(&true));
    let feet_wet = physics::in_liquid(c, block, p.pos, 0.0);
    // `input`: the action held and sprinting count, which a pose fallen back to goes without.
    let holds = |d: &crate::registry::PoseDef, input_too: bool| {
        // chiacraft: our climbing, gliding and rope poses hold on `core:climbing`, `core:gliding`, `core:rope`.
        let body = crate::conditions::Body {
            in_liquid: in_swim_liquid,
            flying: p.flying || p.noclip,
            sprinting: sprint || !input_too,
            climbing: p.on_wall,
            gliding: p.gliding,
            rope: p.on_rope,
        };
        let ask = crate::conditions::Ask { pos: p.pos, body: Some(body), ..Default::default() };
        (!input_too || d.key.is_empty() || input.held(&d.key))
            && d.when
                .is_none_or(|w| crate::conditions::on_client(None, w, &ask))
    };
    let fits = |pose: Pose| {
        let dims = physics::posed(p.size, pose);
        p.noclip || !physics::occupied(c, block, bodies, 0, physics::Aabb::around(p.pos, dims.half_width - 1e-3, dims.height))
    };
    p.pose = Pose::choose(p.forced.map(|f| f.0), holds, fits);
    // Sprinting swims in a pose for it, lying down; in a liquid it is no use otherwise.
    let swimming = sprint && in_swim_liquid && p.pose.def().tilt != weft_abi::pose_tilt::UPRIGHT;
    let sprint = sprint && (swimming || !feet_wet);
    p.sprinting = sprint;
    if !p.flying {
        let speed = p.pose.def().speed as f64;
        fwd_in *= speed;
        side_in *= speed;
    }
    // Eating and the like: modern's fifth of the speed.
    if p.using {
        fwd_in *= 0.2;
        side_in *= 0.2;
    }
    let (fwd_in, side_in) = (fwd_in * 0.98, side_in * 0.98);
    let (sy, cy) = (p.yaw as f64).sin_cos();
    let forward = DVec3::new(-sy, 0.0, -cy);
    let right = DVec3::new(cy, 0.0, -sy);
    // Vanilla's moveRelative input: normalized only when longer than 1.
    let wish = forward * fwd_in + right * side_in;
    let g = physics::gravity_per_tick(gravity) * p.moves.gravity;

    let physics::Dims { half_width: hw, height, .. } = p.dims();
    let before = p.pos;

    if p.flying || p.noclip {
        let f = physics::Flight { wish, up: jump, down: sneak, speed: p.fly_speed as f64 * p.moves.fly * if sprint { 2.0 } else { 1.0 } };
        // Flying creative players stop flying when they come down onto the ground.
        if physics::fly(c, block, bodies, 0, &mut p.pos, &mut p.vel, &mut p.on_ground, hw, height, &f, p.noclip) {
            p.flying = false;
        }
        p.landed |= p.on_ground;
        let here = physics::around(c, block, p.pos, height, hw);
        (p.in_liquid, p.climbing) = (here.in_liquid, here.climbing);
        return;
    }

    // Gliding: the air carries it, it steers by its look; holding back brakes, sneaking dives.
    p.gliding = p.glide.speed > 0.0 && !p.on_ground && !p.in_liquid && !p.on_wall && p.riding.is_none() && p.rope.is_none();
    if p.gliding {
        let brake = if fwd_in < 0.0 { 1.0 } else { 0.0 };
        let dive = if sneak { 1.0 } else { 0.0 };
        physics::glide(&mut p.vel, forward, &p.glide, brake, dive);
        let r = physics::move_box_with(c, block, bodies, 0, p.pos, hw, height, p.vel, 0.0);
        p.pos = r.pos;
        for i in 0..3 {
            if r.hit[i] {
                p.vel[i] = 0.0;
            }
        }
        p.on_ground = r.on_ground;
        p.landed |= p.on_ground;
        let here = physics::around(c, block, p.pos, height, hw);
        (p.in_liquid, p.climbing) = (here.in_liquid, here.climbing);
        return;
    }

    // Walking is the same step mobs take; the player only brings its input.
    let auto_jump = crate::settings::auto_jump();
    p.jump_cooldown = p.jump_cooldown.saturating_sub(1);
    if !jump && !auto_jump {
        p.jump_cooldown = 0;
    }
    let jump_speed = if p.jump_cooldown == 0 { physics::JUMP * p.jump_mul } else { 0.0 };
    let ctl = physics::Control {
        wish,
        ground: if sprint { 0.13 } else { 0.1 } * p.speed_mul,
        air: if sprint { 0.026 } else { 0.02 },
        liquid: physics::SWIM * p.moves.swim,
        jump: if jump { jump_speed } else { 0.0 },
        auto_jump: if !jump && auto_jump { jump_speed } else { 0.0 },
        jump_boost: if sprint { forward * 0.2 } else { DVec3::ZERO },
        swim: jump,
        careful: sneak,
        drop_guard: 0.0,
        sprint: swimming,
        swim_look: swimming.then(|| (p.pitch as f64).sin()),
        climb: p.climb,
        swim_velocity: None,
    };
    let frame = physics::Frame { half_width: hw, height, gravity: g, moves: p.moves };
    let w = physics::walk(c, block, bodies, 0, &mut p.pos, &mut p.vel, p.on_ground, &ctl, &frame);
    if w.jumped {
        p.jump_cooldown = 10;
        p.jumped = true;
    }
    p.on_wall = w.on_wall;
    // On a rope: jump pulls it in, sneak lets it out, and the hands stay within it.
    p.on_rope = false;
    match p.rope {
        Some(rope) => {
            if p.rope_for != Some(rope.anchor) {
                (p.rope_for, p.rope_len) = (Some(rope.anchor), rope.length);
            }
            if jump {
                p.rope_len = (p.rope_len - rope.reel).max(physics::ROPE_MIN);
            } else if sneak {
                p.rope_len = (p.rope_len + rope.reel * 0.7).min(rope.length);
            }
            let hold = height * ROPE_HOLD;
            // Hands on a wall: the rope runs slack behind as it climbs, past the anchor too.
            if w.on_wall {
                let reach = (p.pos + DVec3::Y * hold).distance(rope.anchor);
                p.rope_len = p.rope_len.max(reach).min(rope.length);
            }
            let taut =
                !w.on_wall && physics::rope_hold(c, block, bodies, &mut p.pos, &mut p.vel, hw, height, hold, rope.anchor, p.rope_len);
            // Swinging on a taut rope keeps its way: little of the air's drag (0.91 a step
            // across and 0.98 up and down, which stop a pendulum in a swing).
            if taut && !w.on_ground {
                p.vel.x *= ROPE_DRAG / 0.91;
                p.vel.z *= ROPE_DRAG / 0.91;
                p.vel.y *= ROPE_DRAG / 0.98;
            }
            p.on_rope = !w.on_ground && (taut || p.pos.distance(rope.anchor) <= p.rope_len + hold + 0.5);
        }
        None => p.rope_for = None,
    }
    let here = physics::around(c, block, p.pos, height, hw);
    (p.in_liquid, p.climbing) = (here.in_liquid, here.climbing);
    if w.on_ground {
        p.support = physics::standing_on(c, p.pos, hw, bodies, 0);
    }
    p.on_ground = w.on_ground || (p.pos == before && p.on_ground);
    p.landed |= p.on_ground;
}

/// chiacraft (ci-old-1202): whether `core:use` acts this frame: a new press always; held, once
/// `use_delay` ran out, but never in the frame right after a use. One frame longer than the delay
/// (CI's software Vulkan; a game under 5 fps) made a single tap act twice: a tap stays down into
/// the next frame (`Running::hold`), and both eggs went, two blocks were placed, a bow shot twice.
fn use_repeats(pressed: bool, held: bool, use_delay: f32, used_last_frame: bool) -> bool {
    pressed || held && use_delay <= 0.0 && !used_last_frame
}

/// chiacraft (ci-flaky-1202): whether a break waits this frame, as `use_repeats` for use: the
/// block just broken waits out `break_delay`; in creative a held button waits it out for the next
/// block too, and never breaks in the frame right after a break unless pressed anew. A frame
/// longer than the delay (CI's software Vulkan; a game under 4 fps) made one tap of attack take
/// both halves of a slab, or the block behind the one broken (cell_parts, break_overlay).
fn break_waits(break_delay: f32, same_target: bool, creative: bool, pressed: bool, broke_last_frame: bool) -> bool {
    break_delay > 0.0 && (same_target || creative && !pressed) || broke_last_frame && !pressed
}

#[cfg(test)]
mod break_wait_tests {
    use super::break_waits;

    #[test]
    fn a_tap_over_a_slow_frame_breaks_once() {
        // Creative: the press frame breaks; the same tap still down after a 0.5 s frame (delay
        // 0.25 - 0.5) waits, on the other half as on the same block.
        assert!(!break_waits(0.0, false, true, true, false));
        assert!(break_waits(-0.25, false, true, false, true));
        assert!(break_waits(-0.25, true, false, false, true));
        // Held on: the frame after that breaks the next, as holding the button always did.
        assert!(!break_waits(-0.3, false, true, false, false));
        // Not yet time under a held button; a new press goes at once.
        assert!(break_waits(0.1, false, true, false, false));
        assert!(!break_waits(0.1, false, true, true, true));
        // The block just broken waits out the delay even when pressed again.
        assert!(break_waits(0.1, true, false, true, false));
    }
}

#[cfg(test)]
mod use_repeat_tests {
    use super::use_repeats;

    #[test]
    fn a_tap_over_a_slow_frame_uses_once() {
        // The press frame, then the same tap still down after a 0.25 s frame: delay 0.2 - 0.25.
        assert!(use_repeats(true, true, 0.0, false));
        assert!(!use_repeats(false, true, -0.05, true));
        // Held on: the frame after that repeats, as holding the button always did.
        assert!(use_repeats(false, true, -0.3, false));
        // Not yet time, or let go.
        assert!(!use_repeats(false, true, 0.1, false));
        assert!(!use_repeats(false, false, -1.0, false));
    }
}

/// chiacraft (far-water-match, 12-08): `core:far_water_behind` (1): far water mixed over the far
/// ground drawn under it, as near water over its bed (`world.wgsl` `far_bed_behind`); 2: the CPU
/// tiles' ground, already lit by the water over it, not darkened again (the default). Live.
fn far_water_behind() -> u32 {
    crate::config::try_by_name("core:far_water_behind").map_or(2, |id| crate::config::get(id) as u32)
}

/// chiacraft (far-water-match, 12-08, checks only): `core:far_water_debug` (`world.wgsl` `water_debug`).
fn far_water_debug() -> u32 {
    crate::config::try_by_name("core:far_water_debug").map_or(0, |id| crate::config::get(id) as u32)
}

/// chiacraft (lod-redesign part G, 12-09): `Running::column_uploads` counted for a once-a-second
/// `ho column:` line under the `load` target (`--log load=debug`): the cube delay it adds (how long
/// columns waited) and the frame time its past-budget uploads took.
#[derive(Default)]
struct ColStats {
    whole: u32,
    late: u32,
    meshes: u32,
    wait_ms_sum: f64,
    wait_ms_max: f64,
    cols_frame_max: usize,
    up_ms_max: f64,
    up_ms_sum: f64,
    waiting_max: usize,
    last: Option<Instant>,
}

impl ColStats {
    fn note(&mut self, waited: std::time::Duration, whole: bool, meshes: usize) {
        let ms = waited.as_secs_f64() * 1000.0;
        if whole {
            self.whole += 1
        } else {
            self.late += 1
        }
        self.meshes += meshes as u32;
        self.wait_ms_sum += ms;
        self.wait_ms_max = self.wait_ms_max.max(ms);
    }

    fn frame(&mut self, columns: usize, took: std::time::Duration, waiting: usize) {
        let ms = took.as_secs_f64() * 1000.0;
        self.cols_frame_max = self.cols_frame_max.max(columns);
        self.up_ms_max = self.up_ms_max.max(ms);
        self.up_ms_sum += ms;
        self.waiting_max = self.waiting_max.max(waiting);
    }

    fn log(&mut self) {
        let now = Instant::now();
        let last = *self.last.get_or_insert(now);
        if now.duration_since(last).as_secs_f32() < 1.0 {
            return;
        }
        let n = self.whole + self.late;
        if n > 0 {
            log::debug!(
                target: "load",
                "ho column: {} columns whole, {} by time ({} meshes); waited {:.0} ms avg, {:.0} max; past-budget uploads {:.2} ms a second, worst frame {:.2} ms ({} columns); {} columns waiting at most",
                self.whole,
                self.late,
                self.meshes,
                self.wait_ms_sum / n as f64,
                self.wait_ms_max,
                self.up_ms_sum,
                self.up_ms_max,
                self.cols_frame_max,
                self.waiting_max
            );
        }
        *self = ColStats { last: Some(now), ..ColStats::default() };
    }
}
