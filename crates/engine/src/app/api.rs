//! Client side of the mod ABI: what client callbacks see of the running game, and what frame
//! hooks may do with it (input, the local player, worlds, screens, screenshots).

use std::cell::RefCell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use glam::{DVec3, Vec2};
use parking_lot::Mutex;
use rustc_hash::FxHashMap;
use weft_abi::{self as abi, ItemStack, Slice, Str, client_flags as cf};

use super::{Request, Running};
use crate::client::Client;
use crate::client::modui::ClientView;
use crate::input::Key;
use crate::ui::Kind;

static LAUNCH: OnceLock<FxHashMap<String, String>> = OnceLock::new();
static EXIT_CODE: AtomicI32 = AtomicI32::new(0);

/// `--name value` pairs the engine itself does not know, for mods (`Host::launch_option`).
pub fn set_launch_options(o: Vec<(String, String)>) {
    let _ = LAUNCH.set(o.into_iter().collect());
}

pub fn launch_options() -> &'static FxHashMap<String, String> {
    LAUNCH.get_or_init(FxHashMap::default)
}

/// chiacraft, test only: `--mc-days`, Minecraft's sun for like-for-like shots: no day swing over
/// the year (`DimensionDef::daylight_clock`) and no leaned path (`client::sky::frame_of`), so an
/// hour's sun stands where Minecraft's does (ours was at the horizon at 05:00 on spring 8 where
/// Minecraft's is 3.5 degrees under; Shader, 11-06).
pub fn mc_days() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| launch_options().contains_key("mc-days"))
}

/// chiacraft, test only: `--mc-121`, the plain look of Minecraft 1.21.1 where it differs from the
/// 26.x one the plain pipeline follows: its terrain fog (`FogRenderer`: from the render distance
/// less a tenth of it, 4 to 64 blocks, to the render distance; a cylinder, max of the flat distance
/// and the height; smoothstep). For the 1:1 sheets against vanilla 1.21.1, the version NVIDIA's RTX
/// Remix runs on (RTX parity stage A, 11-26).
pub fn mc_121() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| launch_options().contains_key("mc-121"))
}

/// chiacraft, test only: `--mc-121-blocks`, only the import half of `--mc-121`: a block newer than
/// Minecraft 1.21.1 comes in as air, as it loads there, and nothing of the look changes (no
/// `plain()`). For the path-traced pairs against RTX Remix, which runs 1.21.1 and needs the pack.
pub fn mc_121_blocks() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| mc_121() || launch_options().contains_key("mc-121-blocks"))
}

/// chiacraft: the plain look, with no shader pack on (or under `--mc-121`), is vanilla's: no rain
/// veil, no rain mist and no froxel mist, and vanilla 1.21.1's terrain fog where no distant terrain
/// is drawn (`Client::vanilla_fog`). Ronald, 11-26: "we should be able to like turn off shaders and
/// then it should pretty much look like Minecraft". The haze belongs to the shader pack.
/// The pack in use, not the one chosen: a pack held back while its world shader compiles
/// (`Running::hold_pack_if_warming`) draws the plain look meanwhile, vanilla's too (Ronald, 11-29:
/// "default mc look till shader compiles as the fog seems very ugly and blurry").
pub fn plain() -> bool {
    mc_121() || !crate::packs::in_use()
}

/// chiacraft: the Minecraft look (`core:mc_look`, base's Graphics row "Minecraft look"): the plain
/// look as vanilla 1.21.1 draws it, the one the 1:1 sheets against it were proven on (Ronald,
/// 12-02: one choice that looks like vanilla Minecraft). Base turns the shader pack off with it
/// (so `plain` holds); here it adds what `--mc-121` adds to the look (1.21.1's lightmap, its quick
/// rain), Minecraft's fancy leaves (`mc_leaves`) and its sky's path: the sun straight overhead
/// (`client::sky::tilt_of`) and the moon opposite it (`client::sky::turn_of`). Only the look:
/// days, seasons and the moon's phase stay the world's.
pub fn mc_look() -> bool {
    static ID: OnceLock<Option<u32>> = OnceLock::new();
    ID.get_or_init(|| crate::config::try_by_name("core:mc_look"))
        .is_some_and(|id| crate::config::get(id) != 0.0)
}

/// chiacraft: vanilla 1.21.1's look where it differs from the 26.x one the plain pipeline follows
/// (its lightmap, its rain's quick start): under `--mc-121` or the Minecraft look (`mc_look`).
pub fn mc_121_look() -> bool {
    mc_121() || mc_look()
}

/// chiacraft: fast leaves (`core:fast_leaves`, base's Phone preset): leaf cubes drawn opaque, their
/// holes filled with the leaves' own dark colour, as Minecraft's and Luanti's Fast leaves. A
/// `discard` turns off a tiled GPU's early depth test and hidden-surface removal (Mali's FPK) for
/// the whole draw. Wins over fancy leaves (`mc_leaves`), the Minecraft look's too. Read as terrain
/// is meshed (`client::mesher`); a change remeshes the world (`ClientWorld::schedule_meshing`).
pub fn fast_leaves() -> bool {
    static ID: OnceLock<Option<u32>> = OnceLock::new();
    ID.get_or_init(|| crate::config::try_by_name("core:fast_leaves"))
        .is_some_and(|id| crate::config::get(id) != 0.0)
}

/// chiacraft: leaves as Minecraft's fancy leaves (`client::mesher`, `assets::dark_leaf_mips`): the
/// test switch `core:mc_leaves` or the Minecraft look (`mc_look`). Read as terrain is meshed and
/// as textures load: base reloads the assets when the look changes.
pub fn mc_leaves() -> bool {
    static ID: OnceLock<Option<u32>> = OnceLock::new();
    mc_look()
        || ID
            .get_or_init(|| crate::config::try_by_name("core:mc_leaves"))
            .is_some_and(|id| crate::config::get(id) != 0.0)
}

/// chiacraft, test only: `--bliss-sun`, Bliss's sun for like-for-like shots against it: Minecraft's
/// clock (no day swing, as `mc_days`) but the path still leaned, as Bliss leans it
/// (`sunPathRotation`, 35 degrees by default; base's sun leans 35 too). With `--sun-tilt <degrees>`
/// the lean is set outright (`sun_tilt`), to try the sign against Bliss's shadows (Trees, 11-06).
pub fn bliss_sun() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| launch_options().contains_key("bliss-sun"))
}

/// chiacraft, test only: `--sun-tilt <degrees>`, every sky body's path leaned by that instead of
/// its own (radians here).
pub fn sun_tilt() -> Option<f32> {
    static ON: OnceLock<Option<f32>> = OnceLock::new();
    *ON.get_or_init(|| {
        launch_options()
            .get("sun-tilt")
            .and_then(|v| v.parse::<f32>().ok())
            .map(f32::to_radians)
    })
}

/// Exit code a mod asked for with `client_op::QUIT`.
pub fn exit_code() -> i32 {
    EXIT_CODE.load(Ordering::Relaxed)
}

pub unsafe extern "C" fn launch_option(name: Str) -> Str {
    let name = unsafe { name.as_str() };
    launch_options()
        .get(name)
        .map_or(Str::EMPTY, |v| Str::new(v))
}

// ---------------------------------------------------------------- images

static IMAGES: Mutex<Option<FxHashMap<u64, (u32, u32, Vec<u8>)>>> = Mutex::new(None);
static NEXT_IMAGE: AtomicU64 = AtomicU64::new(1);

pub fn new_image_id() -> u64 {
    NEXT_IMAGE.fetch_add(1, Ordering::Relaxed)
}

pub fn store_image(id: u64, w: u32, h: u32, rgba: Vec<u8>) {
    IMAGES
        .lock()
        .get_or_insert_with(FxHashMap::default)
        .insert(id, (w, h, rgba));
}

pub unsafe extern "C" fn image_get(id: u64, w: *mut u32, h: *mut u32) -> *const u8 {
    let g = IMAGES.lock();
    match g.as_ref().and_then(|m| m.get(&id)) {
        Some((iw, ih, px)) => {
            unsafe {
                *w = *iw;
                *h = *ih;
            }
            // The pixel buffer stays put until the image is freed, whatever the map does.
            px.as_ptr()
        }
        None => std::ptr::null(),
    }
}

pub unsafe extern "C" fn image_load(path: Str) -> u64 {
    let path = unsafe { path.as_str() };
    match crate::assets::decode_png_file(std::path::Path::new(path)) {
        Some((w, h, px)) => {
            let id = new_image_id();
            store_image(id, w, h, px);
            id
        }
        None => 0,
    }
}

pub unsafe extern "C" fn image_save(path: Str, rgba: Slice<u8>, w: u32, h: u32) -> u32 {
    let (path, px) = unsafe { (path.as_str(), rgba.as_slice()) };
    if px.len() != (w * h * 4) as usize {
        return 0;
    }
    crate::assets::encode_png(std::path::Path::new(path), w, h, px).is_ok() as u32
}

pub unsafe extern "C" fn image_free(id: u64) {
    if let Some(m) = IMAGES.lock().as_mut() {
        m.remove(&id);
    }
}

// ---------------------------------------------------------------- context

/// Frame hooks get a `ClientView` whose `run` points at the whole client: these functions only
/// act when it does (UI bindings see a view without it).
unsafe fn view<'a>(c: *mut abi::ClientCtx) -> Option<&'a ClientView> {
    unsafe { (c as *const ClientView).as_ref() }
}

unsafe fn client<'a>(c: *mut abi::ClientCtx) -> Option<&'a Client> {
    unsafe { view(c).and_then(|v| v.client.as_ref()) }
}

pub(crate) unsafe fn run<'a>(c: *mut abi::ClientCtx) -> Option<&'a mut Running> {
    unsafe { view(c).and_then(|v| (v.run as *mut Running).as_mut()) }
}

pub unsafe extern "C" fn client_show(c: *mut abi::ClientCtx, d: *const abi::ShowDesc) {
    unsafe {
        if let Some(g) = run(c).and_then(|r| r.game.as_mut()) {
            g.client.show(crate::host::shown(&*d));
        }
    }
}

/// The answer to a command run with `client_op::RUN_COMMAND`, once it came: its lines in the
/// client's language, one per line.
pub unsafe extern "C" fn client_command_reply(c: *mut abi::ClientCtx, id: u32, out: *mut Str) -> u32 {
    unsafe {
        let Some(r) = run(c) else { return 0 };
        let Some(g) = r.game.as_mut() else { return 0 };
        let Some(lines) = g.client.command_replies.remove(&id) else { return 0 };
        let text: Vec<String> = lines.iter().map(|m| m.text(&r.lang)).collect();
        *out = text_out(&text.join("\n"));
        1
    }
}

thread_local! {
    static TEXT: RefCell<String> = const { RefCell::new(String::new()) };
}

fn text_out(s: &str) -> Str {
    TEXT.with(|t| {
        let mut t = t.borrow_mut();
        t.clear();
        t.push_str(s);
        Str { ptr: t.as_ptr(), len: t.len() }
    })
}

impl Running {
    /// Whether the world around the player is loaded and meshed, and whether everything is idle.
    pub(super) fn load_state(&self) -> (bool, bool) {
        let loaded = self.game.as_ref().is_some_and(|g| {
            let terrain = g
                .client
                .terrain
                .pending
                .load(std::sync::atomic::Ordering::Relaxed);
            // chiacraft (ci-snow-load): the cubes never drawn, not every mesh: snow building up
            // beside a fresh world's player meshes drawn cubes again for minutes, and on CI's
            // software Vulkan they never all finished (testkit's `world loaded` timeouts, 12-01).
            g.client.joined && g.client.world.len() > 50 && terrain == 0 && !g.client.any_first_meshes_pending()
        });
        // Idle stays strict: every mesh made, after an edit too (tests shoot what they placed).
        let idle = loaded
            && self
                .game
                .as_ref()
                .is_some_and(|g| g.client.pending_meshes() == 0 && g.server.as_ref().is_none_or(|s| s.idle()));
        (loaded, idle)
    }

    /// chiacraft: a joined world that is still not loaded (`load_state`, what scripts' `loaded`
    /// waits on) after 20 s says why every 10 s: CI's testkit timed out on `world loaded` with
    /// the world in view (11-30).
    pub(super) fn log_slow_load(&self) {
        use std::sync::Mutex;
        static SINCE: Mutex<Option<(Instant, Instant)>> = Mutex::new(None);
        let Some(g) = self.game.as_ref().filter(|g| g.client.joined) else {
            *SINCE.lock().unwrap() = None;
            crate::client::world::take_bumps();
            return;
        };
        // chiacraft (v64-speed): looked at twice a second, not every frame (`load_state` goes
        // through the meshes waiting to be taken in).
        static CHECKED: Mutex<Option<Instant>> = Mutex::new(None);
        {
            let mut c = CHECKED.lock().unwrap();
            if c.is_some_and(|t| t.elapsed() < Duration::from_millis(500)) {
                return;
            }
            *c = Some(Instant::now());
        }
        if self.load_state().0 {
            *SINCE.lock().unwrap() = None;
            crate::client::world::take_bumps();
            return;
        }
        let now = Instant::now();
        let mut since = SINCE.lock().unwrap();
        let (start, last) = since.get_or_insert((now, now));
        if now - *start < Duration::from_secs(20) || now - *last < Duration::from_secs(10) {
            return;
        }
        *last = now;
        let (waiting, meshing, some) = g.client.world.mesh_backlog();
        // chiacraft (ci-load): what marked cubes for a new mesh since the last line, with the last cube of each.
        let (counts, lasts) = crate::client::world::take_bumps();
        let marks: Vec<String> = (0..counts.len())
            .filter(|&k| counts[k] > 0)
            .map(|k| format!("{} {} (last {:?})", crate::client::world::BUMP_CAUSES[k], counts[k], lasts[k]))
            .collect();
        log::warn!(
            "slow load: not loaded {:.0} s after joining: {} cubes (needs > 50), {waiting} waiting to mesh {some:?}, {meshing} meshing, {} meshes not taken in, terrain thread {} left; since the last line, cubes marked to mesh again and what the server sent (a block at its block position): {}",
            (now - *start).as_secs_f32(),
            g.client.world.len(),
            g.client.meshes_waiting(),
            g.client
                .terrain
                .pending
                .load(std::sync::atomic::Ordering::Relaxed),
            if marks.is_empty() { "nothing".to_string() } else { marks.join(", ") },
        );
    }

    fn hold(&mut self, k: Key, secs: f32) {
        // A key still held from the last tap would not count as pressed again.
        self.input.key_up(k);
        self.input.key_down(k);
        let until = Instant::now() + Duration::from_secs_f32(secs.max(0.05));
        self.mod_held.retain(|(h, _, _)| *h != k);
        // Down through the next frame's start at least: a mod whose frame hook runs before the
        // one that pressed it (base's `on_client` keys, by the edge of held) sees it then. Let go
        // by time alone, a frame longer than the hold (CI, software Vulkan) never showed it them.
        self.mod_held.push((k, until, self.frame_no + 1));
    }

    /// Releases keys mods held down once their time is up.
    pub(super) fn release_mod_keys(&mut self) {
        let now = Instant::now();
        let frame = self.frame_no;
        let input = &mut self.input;
        self.mod_held.retain(|(k, at, through)| {
            if now >= *at && frame > *through {
                input.key_up(*k);
                false
            } else {
                true
            }
        });
    }
}

pub unsafe extern "C" fn client_state(c: *mut abi::ClientCtx, out: *mut abi::ClientState) {
    unsafe {
        let mut s = abi::ClientState::DEFAULT;
        if let Some(r) = run(c) {
            let (loaded, idle) = r.load_state();
            let mut flags = 0;
            if loaded {
                flags |= cf::LOADED;
            }
            if idle {
                flags |= cf::IDLE;
            }
            if crate::client::lod::settled() {
                flags |= cf::LOD_SETTLED;
            }
            if crate::server::lod_tops::rebuilds_running() == 0 {
                flags |= cf::LOD_INDEX_BUILT;
            }
            let (compiling, pack_ready) = r.shader_status();
            s.shaders_compiling = compiling;
            if pack_ready {
                flags |= cf::PACK_READY;
            }
            if let Some((_, ui)) = r.screens.last() {
                if r.screen_frames >= 2 && !ui.dirty {
                    flags |= cf::SCREEN_READY;
                }
            }
            if crate::net::current_ticket().is_some() {
                flags |= cf::HOSTING;
            }
            if r.debug {
                flags |= cf::DEBUG;
            }
            if r.audio.as_ref().is_some_and(|a| a.music_playing()) {
                flags |= cf::MUSIC;
            }
            let single = r
                .game
                .as_ref()
                .and_then(|g| g.server.as_ref())
                .is_some_and(|s| !s.is_hosting());
            if single && r.screens.iter().any(|(s, _)| s.pauses()) {
                flags |= cf::PAUSED;
            }
            s.sounds = r.audio.as_ref().map_or(0, |a| a.played);
            (s.voices, s.handles) = r.audio.as_ref().map_or((0, 0), |a| a.counts());
            s.flags = flags;
            s.frame = r.frame_no;
            s.dt = r.frame_dt;
            s.fps = r.fps;
            s.frame_ms = r.frame_ms;
            s.gpu_ms = r.gpu.gpu_times().iter().sum();
            // chiacraft (setting-costs): the same split as bench lines (`bench::GPU_PARTS`).
            let g = r.gpu.gpu_times();
            s.gpu_parts = if g.len() == crate::bench::GPU_N { std::array::from_fn(|i| g[i]) } else { [0.0; 8] };
            s.window = r.gpu.surface_size().into();
            s.gui_scale = r.gui_scale();
            s.screen = r
                .screens
                .last()
                .map_or(Str::EMPTY, |(sc, _)| Str::new(sc.name()));
            s.screen_frames = r.screen_frames;
            s.bob = r.game.as_ref().map_or(0.0, |g| g.client.bob());
            if let Some(g) = &r.game {
                s.camera = g.client.cameras.mode;
                s.lod_columns = g.client.lod_columns() as u32;
                s.camera_pos = g.client.cameras.shown.pos.to_array().into();
            }
            (s.benches, [s.bench_fps, s.bench_avg_ms, s.bench_p99_ms, s.bench_gpu_ms, s.bench_server_ms]) = (r.benches, r.bench_last);
            if let Some(srv) = r.game.as_ref().and_then(|g| g.server.as_ref()) {
                s.server_ms = srv.tick_ms();
                let (g, gus, i, ius) = srv.load_stats();
                (s.generated, s.gen_us, s.inserted, s.insert_us) = (g, gus as f32, i, ius as f32);
            }
        }
        if let Some(cl) = client(c) {
            s.flags |= cf::IN_WORLD;
            let p = &cl.player;
            let bit = |on: bool, f: u32| if on { f } else { 0 };
            s.flags |= bit(cl.joined, cf::JOINED)
                | bit(cl.dead, cf::DEAD)
                | bit(p.flying, cf::FLYING)
                | bit(p.on_ground, cf::ON_GROUND)
                | bit(cl.menu.is_some(), cf::MENU_OPEN);
            s.dim = cl.world.dim;
            s.player = cl.player_id;
            s.pos = p.pos.to_array().into();
            s.shown = cl.smooth_pos().to_array().into();
            if let Some(h) = cl.target {
                (s.target, s.target_body) = (h.block.to_array().into(), h.frame);
            }
            s.vel = p.vel.to_array().into();
            s.yaw = p.yaw;
            s.pitch = p.pitch;
            s.selected = cl.selected as u32;
            s.mode = cl.mode.0 as u32;
            s.health = cl.health();
            s.cubes = cl.world.len() as u32;
            s.pending_meshes = cl.pending_meshes() as u32;
            s.gpu_cubes = crate::client::terrain_gpu::GPU_CUBES.load(std::sync::atomic::Ordering::Relaxed);
            s.gpu_mismatches = crate::client::terrain_gpu::GPU_MISMATCHES.load(std::sync::atomic::Ordering::Relaxed);
            (s.tree_points, s.tree_point_diffs) = crate::generation::tree_points_read();
            let (shown, _, _, pending) = cl.lod_stats();
            (s.lod_tiles, s.lod_pending) = (shown as u32, pending as u32);
            s.entities = cl.entities.len() as u32;
            s.particles = cl.particles.len() as u32;
            (s.rain, s.thunder, s.wind, s.snowing, s.lightnings) = cl.weather_now();
        }
        *out = s;
    }
}

pub unsafe extern "C" fn client_input(c: *mut abi::ClientCtx, op: u32, text: Str, x: f32, y: f32) -> u32 {
    use abi::client_input as ci;
    unsafe {
        let Some(r) = run(c) else { return 0 };
        let text = text.as_str();
        match op {
            ci::ACTION => {
                let keys = r.input.keys_of(text, true);
                if keys.is_empty() {
                    return 0;
                }
                for k in keys {
                    r.hold(k, x);
                }
            }
            ci::KEY => match crate::input::Key::parse(text) {
                Some(k) => r.hold(k, x),
                None => return 0,
            },
            ci::CLICK => r.hold(Key::Mouse(y.clamp(0.0, 255.0) as u8), x),
            ci::CURSOR => {
                let (w, h) = r.gpu.surface_size();
                r.input.cursor = Vec2::new(x * w as f32, y * h as f32);
            }
            ci::SCROLL => r.input.wheel(x),
            ci::MOTION => r.input.motion(Vec2::new(x, y)),
            ci::TYPE => r.input.typed.push_str(text),
            ci::RELEASE_ALL => {
                r.input.release_all();
                r.mod_held.clear();
            }
            _ => return 0,
        }
        1
    }
}

pub unsafe extern "C" fn client_pressed(c: *mut abi::ClientCtx, action: Str, out: *mut abi::KeyState) {
    unsafe {
        let Some(r) = run(c) else { return };
        // Mod keys belong to the world: while a screen (chat, inventory) has the input they stay up.
        *out = match &r.game {
            Some(g) if r.screens.is_empty() => {
                crate::input::Keys { input: &r.input, ticks: &g.client.key_ticks, raw: false }.state(action.as_str())
            }
            _ => abi::KeyState::default(),
        };
    }
}

pub unsafe extern "C" fn client_set_player(c: *mut abi::ClientCtx, control: *const abi::PlayerControl) {
    use abi::control_mask as m;
    unsafe {
        let Some(r) = run(c) else { return };
        let Some(g) = r.game.as_mut() else { return };
        let ctl = *control;
        let p = &mut g.client.player;
        if ctl.mask & m::POS != 0 && crate::world::dvec(ctl.pos).is_finite() {
            p.pos = crate::world::dvec(ctl.pos);
            p.prev = p.pos;
        }
        if ctl.mask & m::VEL != 0 && crate::world::dvec(ctl.vel).is_finite() {
            p.vel = crate::world::dvec(ctl.vel);
        }
        if ctl.mask & m::LOOK != 0 {
            p.yaw = ctl.yaw;
            p.pitch = ctl
                .pitch
                .clamp(-std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2);
        }
        if ctl.mask & m::FLYING != 0 {
            p.flying = ctl.flying != 0;
        }
        if ctl.mask & m::FLY_SPEED != 0 {
            p.fly_speed = ctl.fly_speed.max(0.0);
        }
        if ctl.mask & m::SELECTED != 0 && ctl.selected < crate::content::content().game.player_layout.hotbar {
            g.client.selected = ctl.selected as usize;
            g.client.send(crate::net::ToServer::Select(ctl.selected));
        }
    }
}

pub unsafe extern "C" fn client_command(c: *mut abi::ClientCtx, op: u32, text: Str, num: f64) -> u64 {
    use abi::client_op as op_;
    unsafe {
        let Some(r) = run(c) else { return 0 };
        let text = text.as_str().to_string();
        match op {
            op_::CHAT => r.handle(vec![Request::SendChat(text)]),
            op_::SCREENSHOT => {
                let dir = r.settings.run_dir.join("screenshots");
                let path = if text.is_empty() {
                    dir.join(format!("{}.png", crate::saves::now_secs()))
                } else {
                    let p = std::path::PathBuf::from(&text);
                    if p.is_absolute() || p.components().count() > 1 { p } else { dir.join(p) }
                };
                let id = new_image_id();
                r.shot_path = Some(path);
                r.shot_image = Some(id);
                r.gpu.request_capture();
                r.shot_pending = true;
                return id;
            }
            op_::QUIT => {
                EXIT_CODE.store(num as i32, Ordering::Relaxed);
                r.quit = true;
            }
            op_::OPEN_WORLD | op_::NEW_WORLD => {
                r.leave_world_silent();
                let dir = r.settings.saves_dir();
                let mut named: Vec<_> = crate::saves::list(&dir)
                    .into_iter()
                    .filter(|w| w.name == text)
                    .collect();
                named.sort_by_key(|w| !crate::saves::in_own_folder(w));
                let meta = match named.into_iter().next() {
                    Some(w) if op == op_::OPEN_WORLD => w,
                    Some(w) => {
                        if crate::saves::in_own_folder(&w) {
                            let _ = std::fs::remove_dir_all(&w.dir);
                        }
                        crate::saves::create(&dir, &text, num as u64)
                    }
                    None => crate::saves::create(&dir, &text, num as u64),
                };
                r.start_world(meta);
            }
            op_::LEAVE_WORLD => r.leave_world(),
            op_::HOST => r.handle(vec![Request::Host]),
            op_::JOIN => r.handle(vec![Request::Join(text)]),
            op_::OPEN_SCREEN => {
                if text == "core:inventory" {
                    if let Some(g) = r.game.as_mut() {
                        g.client.send(crate::net::ToServer::OpenInventory);
                    }
                    return 1;
                }
                let Some(s) = crate::screens::named(&text) else {
                    log::warn!("client_op::OPEN_SCREEN: no screen {text}");
                    return 0;
                };
                r.open(s);
            }
            op_::CLOSE_SCREEN => {
                if !r.screens.is_empty() {
                    r.handle(vec![Request::Close]);
                }
            }
            op_::RELOAD_ASSETS => {
                r.reload_requested = true;
                r.swap_reload = false;
            }
            op_::PICK_SHADER_PACK => r.script_pick = true,
            op_::REBUILD_SCREEN => r.handle(vec![Request::Rebuild]),
            op_::BENCH => r.bench = Some(crate::bench::Bench::new(&text, num.max(0.1) as f32)),
            op_::RESPAWN => r.handle(vec![Request::Respawn]),
            op_::RUN_COMMAND => return r.run_command(&text) as u64,
            op_::CAPTURE => {
                let mut w = text.split_whitespace();
                match (w.next(), w.next()) {
                    (Some("start"), Some(name)) => {
                        let fps = w.next().and_then(|f| f.parse().ok());
                        let run_dir = r.settings.run_dir.clone();
                        return r.capture.start(&mut *r.gpu, &run_dir, name, fps) as u64;
                    }
                    (Some("stop"), _) => r.capture.stop(&mut *r.gpu),
                    _ => {
                        log::warn!("client_op::CAPTURE: '{text}' is not 'start <name> [fps]' or 'stop'");
                        return 0;
                    }
                }
            }
            op_::MENU_SORT => {
                let Some(g) = r.game.as_mut().filter(|g| g.client.menu.is_some()) else { return 0 };
                let slot = if num < 0.0 { u32::MAX } else { num as u32 };
                g.client.click_menu(slot, crate::server::menu::SORT, false);
            }
            _ => return 0,
        }
        1
    }
}

pub unsafe extern "C" fn client_translate(c: *mut abi::ClientCtx, key: Str, args: Slice<abi::UiArg>) -> Str {
    let Some(r) = (unsafe { run(c) }) else { return Str::EMPTY };
    let msg = crate::ui::text::Msg::new(unsafe { key.as_str() }, crate::client::modui::args(args));
    text_out(&msg.text(&r.lang))
}

pub unsafe extern "C" fn client_text(c: *mut abi::ClientCtx, which: u32, index: u32) -> Str {
    use abi::client_text as ct;
    unsafe {
        match which {
            ct::TICKET => text_out(&crate::net::current_ticket().unwrap_or_default()),
            ct::RUN_DIR => match run(c) {
                Some(r) => text_out(&r.settings.run_dir.to_string_lossy()),
                None => Str::EMPTY,
            },
            // In the client's language, as the player reads it.
            ct::CHAT => match (client(c), run(c)) {
                (Some(cl), Some(r)) => cl
                    .chat
                    .iter()
                    .rev()
                    .nth(index as usize)
                    .map_or(Str::EMPTY, |(m, _)| text_out(&m.msg.text(&r.lang))),
                _ => Str::EMPTY,
            },
            ct::BENCH => match run(c) {
                Some(r) => text_out(&r.bench_line),
                None => Str::EMPTY,
            },
            ct::INPUT => {
                let field = run(c).and_then(|r| r.screens.last()).and_then(|(_, ui)| {
                    let n = ui.focused.or_else(|| {
                        ui.nodes
                            .iter()
                            .position(|n| matches!(n.kind, Kind::Input { .. }))
                    })?;
                    match &ui.nodes[n].kind {
                        Kind::Input { value, .. } => Some(value.clone()),
                        _ => None,
                    }
                });
                field.map_or(Str::EMPTY, |v| text_out(&v))
            }
            _ => Str::EMPTY,
        }
    }
}

pub unsafe extern "C" fn client_sound_stream_open(c: *mut abi::ClientCtx, category: u32, rate: u32, pos: *const abi::Vec3) -> u64 {
    let Some(r) = (unsafe { run(c) }).filter(|r| r.game.as_ref().is_some_and(|g| g.client.joined)) else { return 0 };
    let position = unsafe { pos.as_ref() }.map(|p| glam::DVec3::new(p.x, p.y, p.z));
    r.audio
        .as_mut()
        .and_then(|a| a.open_stream(category, rate, position))
        .unwrap_or(0)
}

pub unsafe extern "C" fn client_sound_stream_push(c: *mut abi::ClientCtx, id: u64, samples: abi::Slice<f32>) -> u32 {
    if samples.len > isize::MAX as usize / size_of::<f32>() || (samples.len != 0 && samples.ptr.is_null()) {
        return 0;
    }
    unsafe {
        run(c)
            .and_then(|r| r.audio.as_mut())
            .is_some_and(|a| a.push_stream(id, samples.as_slice())) as u32
    }
}

pub unsafe extern "C" fn client_sound_stream_position(c: *mut abi::ClientCtx, id: u64, pos: abi::Vec3) -> u32 {
    unsafe {
        run(c)
            .and_then(|r| r.audio.as_mut())
            .is_some_and(|a| a.position_stream(id, glam::DVec3::new(pos.x, pos.y, pos.z))) as u32
    }
}

pub unsafe extern "C" fn client_sound_stream_filter(c: *mut abi::ClientCtx, id: u64, cutoff: f32, gain: f32) -> u32 {
    unsafe {
        run(c)
            .and_then(|r| r.audio.as_mut())
            .is_some_and(|a| a.filter_stream(id, cutoff, gain)) as u32
    }
}

pub unsafe extern "C" fn client_sound_stream_close(c: *mut abi::ClientCtx, id: u64) -> u32 {
    unsafe {
        run(c)
            .and_then(|r| r.audio.as_mut())
            .is_some_and(|a| a.close_stream(id)) as u32
    }
}

pub unsafe extern "C" fn client_music(c: *mut abi::ClientCtx, source: abi::MusicSource, op: u32, track: Str, value: f64) -> u32 {
    use abi::local_music as music;
    let Some(r) = (unsafe { run(c) }) else { return 0 };
    let Some(game) = r.game.as_mut() else { return 0 };
    let cl = &mut game.client;
    let folder = crate::audio::music_folder(&r.settings.run_dir);
    let (ok, rebuild) = match op {
        music::REFRESH => match cl.local_music.refresh(&folder) {
            Ok(changed) => (true, changed),
            Err(err) => {
                log::warn!("music directory: {err}");
                (false, false)
            }
        },
        music::OPEN_FOLDER => {
            if let Err(err) = std::fs::create_dir_all(&folder) {
                log::warn!("music directory: {err}");
                return 0;
            }
            crate::packs::open_path(&folder);
            (true, false)
        }
        music::PLAY => {
            let ok = if let (Some(pos), Some(audio)) = (cl.music_source_position(source), r.audio.as_mut()) {
                let listener = cl.render_camera().pos;
                let filter = cl.source_filter(pos, listener);
                audio.start_local(&mut cl.local_music, &folder, source, pos, listener, filter, unsafe { track.as_str() })
            } else {
                cl.local_music.fail(source);
                false
            };
            (ok, true)
        }
        _ => {
            let ok = cl.local_music.control(source, op, value);
            (ok, ok && matches!(op, music::TOGGLE_PAUSE | music::STOP))
        }
    };
    if rebuild {
        r.rebuild_music_screens();
    }
    ok as u32
}

pub unsafe extern "C" fn client_music_track(c: *mut abi::ClientCtx, index: u32, out: *mut abi::MusicTrack) {
    let track = unsafe { music_client(c) }.map_or(abi::MusicTrack { file: Str::EMPTY, duration: 0.0 }, |cl| cl.local_music.track(index));
    unsafe { out.write(track) };
}

pub unsafe extern "C" fn client_music_status(c: *mut abi::ClientCtx, source: abi::MusicSource, out: *mut abi::MusicStatus) {
    let status = unsafe { music_client(c) }.map_or(
        abi::MusicStatus { track: Str::EMPTY, position: 0.0, duration: 0.0, volume: 1.0, state: abi::local_music::STOPPED },
        |cl| cl.local_music.status(source),
    );
    unsafe { out.write(status) };
}

unsafe fn music_client<'a>(c: *mut abi::ClientCtx) -> Option<&'a Client> {
    let view = unsafe { view(c)? };
    view.read_music.set(true);
    unsafe { view.client.as_ref() }
}

pub unsafe extern "C" fn client_block_in(c: *mut abi::ClientCtx, frame: u64, pos: *const abi::BlockPos) -> u32 {
    unsafe {
        let Some(cl) = client(c) else { return u32::MAX };
        let p = crate::world::ivec(*pos);
        if frame == 0 {
            return cl.world.seen(p);
        }
        cl.entities
            .get(&frame)
            .and_then(|e| e.structure.as_ref())
            .map_or(u32::MAX, |s| s.seen(p))
    }
}

pub unsafe extern "C" fn client_cube_shown(c: *mut abi::ClientCtx, pos: *const abi::BlockPos) -> u32 {
    unsafe {
        client(c).is_some_and(|cl| {
            cl.world
                .cube_shown(crate::world::cube_of(crate::world::ivec(*pos)))
        }) as u32
    }
}

pub unsafe extern "C" fn client_light(c: *mut abi::ClientCtx, pos: *const abi::BlockPos) -> u32 {
    unsafe {
        let p = crate::world::ivec(*pos);
        client(c).map_or(u32::MAX, |cl| if cl.world.block(p) == u32::MAX { u32::MAX } else { cl.world.light(p) })
    }
}

pub unsafe extern "C" fn client_slot(c: *mut abi::ClientCtx, container: u32, slot: u32) -> ItemStack {
    unsafe {
        let Some(cl) = client(c) else { return ItemStack::EMPTY };
        use abi::slot_container as sc;
        let s = match container {
            sc::INVENTORY => cl.inventory.get(slot as usize).copied(),
            sc::MENU => cl
                .menu
                .as_ref()
                .and_then(|m| m.slots.get(slot as usize))
                .copied(),
            sc::CURSOR => cl.menu.as_ref().map(|m| m.cursor),
            _ => None,
        };
        s.unwrap_or_default()
    }
}

pub unsafe extern "C" fn client_menu(c: *mut abi::ClientCtx, out: *mut abi::OpenMenu) -> u32 {
    unsafe {
        match client(c).and_then(|cl| cl.menu.as_ref()) {
            Some(m) => {
                *out = abi::OpenMenu { kind: m.kind, window: m.window, slots: m.slots.len() as u32 };
                1
            }
            None => 0,
        }
    }
}

pub unsafe extern "C" fn client_menu_group(c: *mut abi::ClientCtx, name: Str, out: *mut abi::SlotGroup) -> u32 {
    unsafe {
        let Some(m) = client(c).and_then(|cl| cl.menu.as_ref()) else { return 0 };
        let game = &crate::content::content().game;
        let Some((group, start, len)) = game.menus[m.kind as usize].group(&game.player_layout, name.as_str()) else { return 0 };
        *out = abi::SlotGroup { start, len, cols: group.span(&game.player_layout).2 };
        1
    }
}

pub unsafe extern "C" fn client_menu_move(c: *mut abi::ClientCtx, window: u32, moves: abi::Slice<abi::ItemMove<u32>>) -> u32 {
    if moves.len == 0 || moves.len > abi::MAX_ITEM_MOVES {
        return 0;
    }
    unsafe {
        let Some(g) = run(c).and_then(|r| r.game.as_mut()) else { return 0 };
        if !g.client.menu.as_ref().is_some_and(|m| m.window == window) {
            return 0;
        }
        g.client
            .send(crate::net::ToServer::MenuMove { window, moves: moves.as_slice().to_vec() });
        1
    }
}

pub unsafe extern "C" fn client_entities(c: *mut abi::ClientCtx, out: *mut u64, max: usize) -> usize {
    unsafe {
        let Some(cl) = client(c) else { return 0 };
        let mut ids: Vec<u64> = cl.entities.keys().copied().collect();
        ids.sort_unstable();
        for (i, id) in ids.iter().take(max).enumerate() {
            *out.add(i) = *id;
        }
        ids.len()
    }
}

pub unsafe extern "C" fn client_ui_rect(c: *mut abi::ClientCtx, query: Str, out: *mut abi::Rect) -> u32 {
    unsafe {
        let Some(r) = run(c) else { return 0 };
        let q = query.as_str();
        // `id:hud:<element>` is on the overlay whatever screen is open (the HUD editor's).
        let ui = if q.starts_with("id:hud:") { &r.hud.ui } else { r.screens.last().map_or(&r.hud.ui, |s| &s.1) };
        let found = if let Some(n) = q.strip_prefix("slot:").and_then(|n| n.parse::<u64>().ok()) {
            ui.nodes
                .iter()
                .position(|node| matches!(node.kind, Kind::Custom { tag: crate::client::modui::TAG_SLOT, data } if data == n))
        } else if let Some(n) = q.strip_prefix("item:").and_then(|n| n.parse::<u64>().ok()) {
            ui.nodes
                .iter()
                .position(|node| matches!(node.kind, Kind::Custom { tag: crate::client::modui::TAG_CREATIVE, data } if data == n))
        } else if let Some(n) = q.strip_prefix("icon:").and_then(|n| {
            // A number, or an item's name (`icon:base:part_haft`): scripts can't know numbers.
            n.parse::<u64>().ok().or_else(|| {
                crate::content::content()
                    .game
                    .catalog
                    .ids(weft_abi::entry_kind::ITEM)
                    .get(n)
                    .map(|&i| i as u64)
            })
        }) {
            ui.nodes.iter().position(|node| match node.kind {
                Kind::Custom { tag: crate::client::modui::TAG_ICON, data } => data == n,
                Kind::Item { last, .. } => last.0 as u64 == n,
                _ => false,
            })
        } else if q == "slider" {
            ui.nodes
                .iter()
                .position(|node| matches!(node.kind, Kind::Slider(_)))
        } else if q == "entity" {
            ui.nodes
                .iter()
                .position(|node| matches!(node.kind, Kind::Custom { tag: crate::client::modui::TAG_ENTITY, .. }))
        } else if let Some(id) = q.strip_prefix("id:") {
            ui.find(id)
        } else if let Some(class) = q.strip_prefix("class:") {
            ui.nodes.iter().position(|node| match &node.kind {
                Kind::Container { class: Some(c) }
                | Kind::Button { class: c, .. }
                | Kind::Progress { class: c, .. }
                | Kind::Icons { class: c, .. } => c == class,
                _ => false,
            })
        } else if let Some(words) = q.strip_prefix("text:") {
            let words = words.to_lowercase();
            ui.nodes.iter().position(|node| match &node.kind {
                Kind::Text(t) => {
                    let s: String = t
                        .spans
                        .iter()
                        .filter_map(|s| if let crate::ui::text::Piece::Text(x) = &s.piece { Some(x.as_str()) } else { None })
                        .collect();
                    s.to_lowercase().contains(&words)
                }
                _ => false,
            })
        } else {
            None
        };
        // `scrollbar`: the track of the first scroll bar shown.
        let bar = (q == "scrollbar")
            .then(|| ui.nodes.iter().find_map(|n| n.scrollbar.map(|b| b.track)))
            .flatten();
        let Some(rect) = bar.or_else(|| found.map(|i| ui.nodes[i].rect)) else { return 0 };
        let scale = r.gui_scale();
        let (w, h) = r.gpu.surface_size();
        let (w, h) = (w as f32 / scale, h as f32 / scale);
        *out = abi::Rect { x: rect.x / w, y: rect.y / h, w: rect.w / w, h: rect.h / h };
        1
    }
}

/// Whether a mod's drawing this frame shows: no group, or one the player shows.
fn drawn(r: &Running, group: &str) -> bool {
    group.is_empty() || r.game.as_ref().is_some_and(|g| g.client.gizmos.on(group))
}

pub unsafe extern "C" fn client_draw(c: *mut abi::ClientCtx, group: Str, kind: u32, a: *const abi::Vec3, b: *const abi::Vec3, color: u32) {
    unsafe {
        let Some(r) = run(c) else { return };
        let group = group.as_str();
        if kind > abi::gizmo_kind::FILL || !drawn(r, group) {
            return;
        }
        let (a, b) = (crate::world::dvec(*a), crate::world::dvec(*b));
        r.mod_gizmos
            .push(crate::net::GizmoShape::shape(group, kind as u8, a, b, color, 0));
    }
}

pub unsafe extern "C" fn client_draw_text(
    c: *mut abi::ClientCtx,
    group: Str,
    pos: *const abi::Vec3,
    size: f32,
    color: u32,
    key: Str,
    args: Slice<abi::UiArg>,
) {
    unsafe {
        let Some(r) = run(c) else { return };
        let group = group.as_str();
        if !drawn(r, group) {
            return;
        }
        let text = crate::ui::text::Msg::new(key.as_str(), crate::client::modui::args(args));
        r.mod_gizmos
            .push(crate::net::GizmoShape::text(group, crate::world::dvec(*pos), size, color, 0, text));
    }
}

pub unsafe extern "C" fn client_screen_text(
    c: *mut abi::ClientCtx,
    x: f32,
    y: f32,
    size: f32,
    color: u32,
    key: Str,
    args: Slice<abi::UiArg>,
) {
    unsafe {
        let Some(r) = run(c) else { return };
        let text = crate::ui::text::Msg::new(key.as_str(), crate::client::modui::args(args));
        r.mod_screen_text
            .push((x, y, text, color, if size > 0.0 { size } else { 1.0 }, 0.0));
    }
}

/// chiacraft: `client_screen_text` wrapped to `width` GUI pixels, its lines centered; a negative
/// `width` draws it on the HUD's plate (`hud_plate`), wrapped to its size (a hint: the playtest's
/// "thin small line mid-screen").
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn client_screen_text_wrapped(
    c: *mut abi::ClientCtx,
    x: f32,
    y: f32,
    size: f32,
    color: u32,
    key: Str,
    args: Slice<abi::UiArg>,
    width: f32,
) {
    unsafe {
        let Some(r) = run(c) else { return };
        let text = crate::ui::text::Msg::new(key.as_str(), crate::client::modui::args(args));
        r.mod_screen_text
            .push((x, y, text, color, if size > 0.0 { size } else { 1.0 }, width));
    }
}

pub unsafe extern "C" fn client_send_packet(c: *mut abi::ClientCtx, name: Str, schema: Str, data: Slice<u8>) {
    unsafe {
        let Some(r) = run(c) else { return };
        let Some(channel) = crate::host::channel_for(name.as_str(), schema.as_str()) else { return };
        if let Some(g) = r.game.as_mut() {
            g.client
                .send(crate::net::ToServer::Packet { channel, data: data.as_slice().to_vec() });
        }
    }
}

pub unsafe extern "C" fn client_particle_burst(c: *mut abi::ClientCtx, burst: *const abi::ParticleBurst) {
    unsafe {
        let Some(r) = run(c) else { return };
        if let Some(g) = r.game.as_mut() {
            g.client.particles.spawn(&*burst, &g.client.world);
        }
    }
}

/// `Host::client_image_set`: a mod's picture for the GUI (`ui::render::set_dynamic`).
pub unsafe extern "C" fn client_image_set(_c: *mut abi::ClientCtx, name: Str, w: u32, h: u32, rgba: *const u8, len: usize) -> u32 {
    unsafe {
        let name = name.as_str();
        let need = w as usize * h as usize * 4;
        if rgba.is_null() || len < need {
            return 0;
        }
        crate::ui::render::set_dynamic(name, w, h, std::slice::from_raw_parts(rgba, need)) as u32
    }
}

pub unsafe extern "C" fn client_pose_bone(
    c: *mut abi::ClientCtx,
    entity: u64,
    bone: Str,
    turn: *const [f32; 3],
    by: *const [f32; 3],
    scale: *const [f32; 3],
) {
    unsafe {
        let Some(g) = run(c).and_then(|r| r.game.as_mut()) else { return };
        let pose = crate::client::models::BonePose {
            turn: glam::Vec3::from_array(*turn),
            by: glam::Vec3::from_array(*by),
            scale: glam::Vec3::from_array(*scale),
        };
        g.client
            .entity_render
            .models
            .turned
            .entry(entity)
            .or_default()
            .push((bone.as_str().to_string(), pose));
    }
}

/// Runs `f` on an entity as the renderer sees it, the local player too.
unsafe fn with_entity<T>(
    c: *mut abi::ClientCtx,
    entity: u64,
    f: impl FnOnce(&crate::client::Client, &crate::client::ClientEntity) -> T,
) -> Option<T> {
    unsafe {
        let g = run(c)?.game.as_ref()?;
        if entity == g.client.player_id {
            return Some(f(&g.client, &g.client.me));
        }
        g.client.entities.get(&entity).map(|e| f(&g.client, e))
    }
}

pub unsafe extern "C" fn client_entity_action(c: *mut abi::ClientCtx, entity: u64, out: *mut Str) -> u32 {
    unsafe {
        let name = with_entity(c, entity, |g, e| g.entity_render.action_of(entity, e).map(str::to_string));
        match name.flatten() {
            Some(n) => {
                *out = text_out(&n);
                1
            }
            None => 0,
        }
    }
}

pub unsafe extern "C" fn client_clip_length(c: *mut abi::ClientCtx, entity: u64, name: Str) -> f32 {
    unsafe {
        with_entity(c, entity, |g, e| g.entity_render.clip_length(entity, e, name.as_str()))
            .flatten()
            .unwrap_or(-1.0)
    }
}

pub unsafe extern "C" fn client_environment_set(c: *mut abi::ClientCtx, name: Str, data: Slice<u8>) -> u32 {
    unsafe {
        let Some(r) = run(c) else { return 0 };
        let name = name.as_str();
        if data.len == 0 {
            if let Some(g) = r.game.as_mut() {
                g.client.environment.local.remove(name);
                return 1;
            }
            return 0;
        }
        let Some(mut layer) = abi::data::from_bytes::<abi::environment::EnvironmentLayer>(data.as_slice()) else { return 0 };
        if layer.post.iter().any(|effect| !r.post.has(&effect.name)) {
            return 0;
        }
        let Some(g) = r.game.as_mut() else { return 0 };
        layer.name = name.to_string();
        g.client.environment.local.insert(name.to_string(), layer);
        1
    }
}

pub unsafe extern "C" fn client_environment_values(c: *mut abi::ClientCtx, out: *mut abi::environment::EnvironmentValues) {
    unsafe {
        if let Some(client) = client(c) {
            *out = client.environment.values;
        }
    }
}

pub unsafe extern "C" fn client_displayed(c: *mut abi::ClientCtx, entity: u64, source: u32, out: *mut ItemStack, max: usize) -> usize {
    unsafe {
        let copy = |stacks: &[ItemStack]| {
            for (i, stack) in stacks.iter().take(max).enumerate() {
                *out.add(i) = *stack;
            }
            stacks.len()
        };
        if source == abi::display_source::SHOWN
            && let Some(block) = run(c)
                .and_then(|r| r.game.as_ref())
                .and_then(|g| g.client.showing_blocks.get(&entity))
        {
            return copy(&block.shown);
        }
        with_entity(c, entity, |_, e| {
            let hands = [e.held, e.off_held];
            let stacks = match source {
                abi::display_source::HANDS => &hands[..],
                abi::display_source::EQUIPMENT => &e.worn,
                abi::display_source::SHOWN => &e.shown,
                abi::display_source::GROUND => std::slice::from_ref(&e.item),
                _ => &[],
            };
            copy(stacks)
        })
        .unwrap_or(0)
    }
}

pub unsafe extern "C" fn client_bone_position(c: *mut abi::ClientCtx, entity: u64, bone: Str, out: *mut abi::Vec3) -> u32 {
    unsafe {
        let Some(g) = run(c).and_then(|r| r.game.as_ref()) else { return 0 };
        match g
            .client
            .entity_render
            .models
            .bone_position(entity, bone.as_str())
        {
            Some(p) => {
                *out = p.to_array().into();
                1
            }
            None => 0,
        }
    }
}

pub unsafe extern "C" fn client_play_sound(c: *mut abi::ClientCtx, sound: u32, pos: *const abi::Vec3, volume: f32, pitch: f32) {
    unsafe {
        let Some(r) = run(c) else { return };
        let pos = (!pos.is_null()).then(|| crate::world::dvec(*pos));
        r.ui_sounds
            .push(crate::audio::Play { sound, pos, volume, pitch });
    }
}

pub unsafe extern "C" fn client_sound_start(c: *mut abi::ClientCtx, start: *const abi::SoundStart) -> u64 {
    unsafe {
        let Some(r) = run(c) else { return 0 };
        let (Some(a), Some(s)) = (r.audio.as_mut(), start.as_ref()) else { return 0 };
        if crate::content::content()
            .game
            .sounds
            .get(s.sound as usize)
            .is_none()
        {
            return 0;
        }
        let pos = (s.flags & abi::sound_start::POSITIONED != 0).then(|| DVec3::from_array(s.pos));
        let play = crate::audio::Play { sound: s.sound, pos, volume: s.volume, pitch: s.pitch };
        a.start(play, s.flags & abi::sound_start::LOOP != 0, s.fade)
    }
}

pub unsafe extern "C" fn client_sound_set(c: *mut abi::ClientCtx, handle: u64, change: *const abi::SoundChange) {
    unsafe {
        let Some(r) = run(c) else { return };
        if let (Some(a), Some(ch)) = (r.audio.as_mut(), change.as_ref()) {
            a.change(handle, ch);
        }
    }
}

pub unsafe extern "C" fn client_sound_stop(c: *mut abi::ClientCtx, handle: u64, fade: f32) {
    unsafe {
        if let Some(a) = run(c).and_then(|r| r.audio.as_mut()) {
            a.stop(handle, fade);
        }
    }
}

pub unsafe extern "C" fn client_sound_playing(c: *mut abi::ClientCtx, handle: u64) -> u32 {
    unsafe {
        run(c)
            .and_then(|r| r.audio.as_ref())
            .is_some_and(|a| a.playing(handle)) as u32
    }
}
