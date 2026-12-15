//! Video and quality (Ronald: the game lags on his MacBook, and the look had no quality
//! settings): one screen with four presets, Low, Medium, High and Ultra, and every setting they
//! set on a row of its own (‹ value ›), as on Ronald's UI sheet's settings. Changing a row makes
//! the quality Custom. The first time the game runs, the preset is picked from the screen: a
//! high-density one (a Retina MacBook) starts at Medium, the rest at High.
//!
//! What each setting does is its owner's: the engine's view and distant-terrain distances, vsync
//! and fps cap; `core:render_scale` (the world drawn at a share of the pixels, then scaled up; 0
//! Auto, Distant terrain's),
//! `core:shadows` and `core:shadow_size` as the engine reads them (Distant terrain and Lighting
//! add them); the pack's screen effects (`shaderpack.rs`), each off, low or on.
//!
//! Render scale and shadow detail apply at the next start, never mid-game (Planner, 11-05: on the
//! PC, render scale 1.0 to 0.5 in a world lost the GPU 5 s later, `NVRM Xid 109`, and a GPU hang
//! can take the Mac down): both make the engine destroy and remake render targets while frames
//! are in flight. Their rows set `render_scale_next` / `shadow_size_next`, which go to the
//! engine's settings only while no world is open (the title screen, at the next start).

use weft_sdk::*;

/// The quality chosen: 0 low .. 3 ultra, 4 custom, 5 phone, 6 max, -1 not chosen yet (picked from the machine).
pub static QUALITY: Config<i32> = Config::named("quality");
/// The preset last chosen, still known once the quality is Custom: a feature row whose values
/// several steps share keeps that preset's name (Medium's bloom is Low's, and reads Medium).
static PRESET_LAST: Config<i32> = Config::named("preset_last");
/// The pack's screen effects: 0 off, 1 low (fewer steps), 2 on. Bloom has no low.
pub static FX_REFLECT: Config<i32> = Config::named("fx_reflect");
pub static FX_CONTACT: Config<i32> = Config::named("fx_contact");
/// The far shade from the sky (`far_ao`, an Extra row): 0 off, 1 low, 2 on.
pub static FX_FAR_AO: Config<i32> = Config::named("fx_far_ao");
/// Light in the air through the shadow maps (Lighting's `volume`, on `look-air`): until that lands,
/// the engine logs "no such effect" and the row changes nothing.
pub static FX_VOLUME: Config<i32> = Config::named("fx_volume");
pub static FX_SHAFTS: Config<i32> = Config::named("fx_shafts");
/// Depth of field (the pack's `dof` effect, Bliss's method): 0 off, 1 low (fewer taps), 2 on. Off in
/// every preset (Ronald, 12-05: "lets keep off default but allow people to enable it and a i guess
/// set strength"): once the sharpening stopped undoing it, it blurred the Max view clearly.
pub static FX_DOF: Config<i32> = Config::named("fx_dof");
/// Depth of field's strength (`base:dof_strength`, pack slot 172, which `dof.wgsl` and the
/// sharpening's back-off read): its circle of confusion as a multiple, 1 (100 %) as made.
static DOF_STRENGTH: Config<f32> = Config::named("dof_strength");
static FOCUS_DISTANCE: Config<i32> = Config::named("focus_distance");
static CINEMATIC_BOKEH: Config<bool> = Config::named("cinematic_bokeh");
static LAMP_SHADOWS: Config<bool> = Config::named("lamp_shadows");
static LAMP_MIST: Config<bool> = Config::named("lamp_mist");
pub static FX_BLOOM: Config<i32> = Config::named("fx_bloom");
/// The lens rows (Shader settings, new-settings 12-05; Ronald: "Lets ad 1 to 7"): the pack's
/// `motion_blur`, `chromatic`, `vignette` and `film_grain` effects, 0 off (the default: today's look
/// has none of them), 1 low, 2 on.
pub static FX_MOTION_BLUR: Config<i32> = Config::named("fx_motion_blur");
pub static FX_CHROMATIC: Config<i32> = Config::named("fx_chromatic");
pub static FX_VIGNETTE: Config<i32> = Config::named("fx_vignette");
pub static FX_FILM_GRAIN: Config<i32> = Config::named("fx_film_grain");
/// The fog's and the air's density as a multiple (`base:fog_strength`, a pack option `look.wgsl`
/// reads: `fog_strength`), 1 (100 %) as made.
static FOG_STRENGTH: Config<f32> = Config::named("fog_strength");

static RENDER_SCALE: Config<f32> = Config::named("core:render_scale");
/// How the world drawn at a render scale under 1 is scaled up: 0 bilinear, 1 FSR 1, 2 Snapdragon GSR 1.
static UPSCALER: Config<i32> = Config::named("core:upscaler");
static SHADOWS: Config<i32> = Config::named("core:shadows");
static SHADOW_SIZE: Config<i32> = Config::named("core:shadow_size");
/// The near sun shadows bent toward the player, Bliss's (`core:shadow_warp`): 1 on, 0 the flat map.
static SHADOW_WARP: Config<i32> = Config::named("core:shadow_warp");
/// Pixels each way one soft-cloud trace pixel stands for (`core:cloud_res`): 2 half, 1 full (Bliss's
/// one ray per pixel, its VL_RENDER_RESOLUTION 1.0).
static CLOUD_RES: Config<i32> = Config::named("core:cloud_res");
/// The one fog's march (the pass before TAA) at full size (`core:fog_res` 1, High up) or half each way (2, Low and Medium),
/// brought up by depth (effects-cost 12-05; Bliss's VL_RENDER_RESOLUTION, Ronald's at 1.0).
static FOG_RES: Config<i32> = Config::named("core:fog_res");
/// The bloomy fog's mist-bank march (`bank_hidden`, the last post pass: how much of the glow the mist takes) in 8 steps
/// (1, High up) or 4 (2, "fast", Low and Medium; bloomy-fog-detail 12-05). Pack option slot 188.
static BLOOMY_FOG_RES: Config<f32> = Config::named("bloomy_fog_res");
static VIEW: Config<i32> = Config::named("core:view_distance");
static LOD: Config<i32> = Config::named("core:lod_distance");
static VSYNC: Config<bool> = Config::named("core:vsync");
/// Upstream's frame limit (0 off, 0 to 500 in steps of 5), which replaced our `core:fps_cap` at the 11-22 sync.
static FPS_LIMIT: Config<i32> = Config::named("core:fps_limit");
/// What render scale and shadow detail will be at the next start (-1 and 0: as they are now).
static RENDER_SCALE_NEXT: Config<f32> = Config::named("render_scale_next");
static SHADOW_SIZE_NEXT: Config<i32> = Config::named("shadow_size_next");

/// Render scale as it will be: the one waiting for the next start, else the engine's.
fn render_scale() -> f64 {
    let next = RENDER_SCALE_NEXT.get();
    if next >= 0.0 { next as f64 } else { RENDER_SCALE.get() as f64 }
}

fn shadow_size() -> f64 {
    let next = SHADOW_SIZE_NEXT.get();
    if next > 0 { next as f64 } else { SHADOW_SIZE.get() as f64 }
}

/// The HDR world and anti-aliasing as the game started with them (they are read at start).
static AT_START: std::sync::OnceLock<(bool, i32, i32, i32)> = std::sync::OnceLock::new();

/// A row whose value waits for the next start, and whether it waits now.
fn waiting(key: &str) -> bool {
    let start = AT_START.get().copied();
    match key {
        "hdr" => start.is_some_and(|s| s.0 != HDR_WORLD.get()),
        "aa" => start.is_some_and(|s| s.1 != AA.get()),
        // The block textures' sampler is made with the renderer (new-settings, 12-05).
        "anisotropy" => start.is_some_and(|s| s.2 != ANISOTROPY.get()),
        "mip_levels" => start.is_some_and(|s| s.3 != MIP_LEVELS.get()),
        "render_scale" => (render_scale() - RENDER_SCALE.get() as f64).abs() > 1e-3,
        "shadow_size" => (shadow_size() - SHADOW_SIZE.get() as f64).abs() > 0.5,
        _ => false,
    }
}

/// What the render scale row's Auto (0) is on a window of `window` pixels: 0.65 on a big
/// high-density screen (5 million pixels or more, the line `detect` draws for a Retina MacBook),
/// 1 elsewhere. Every scale here is a 0.05 step, as the engine keeps `core:render_scale` (a 0.67
/// was stored as 0.65, and Auto set it again at every start). The engine never gets the 0 itself: since the 11-22 sync it clamps the render
/// scale to 0.25 and up, and a 0 drew the world at a quarter of the pixels (Ronald's M3 Max,
/// 1028x629 of a 4112x2516 window, Planner 11-24).
fn auto_render_scale(window: [u32; 2]) -> f32 {
    if window[0] as u64 * window[1] as u64 >= 5_000_000 { 0.65 } else { 1.0 }
}

/// The render scale row's value `v` as the scale it draws at (Auto as `auto_render_scale`).
pub(crate) fn scale_of(v: f64, window: [u32; 2]) -> f64 {
    if v <= 0.0 { auto_render_scale(window) as f64 } else { v }
}

/// The frames a second the preset the Quality row shows would give here (`video_costs::preset_fps`):
/// what its render scale, view, distant terrain and features cost over what they are now.
pub(crate) fn preset_fps_now(window: [u32; 2]) -> Option<i64> {
    let q = usize::try_from(QUALITY.get()).ok()?;
    let (values, step) = (preset(q)?, preset_step(q)?);
    let ms = |key: &str, v: f64| match crate::video_costs::cost(window, key, v) {
        crate::video_costs::Cost::Measured(m) | crate::video_costs::Cost::Estimate(m) => m,
        crate::video_costs::Cost::None => 0.0,
    };
    let mut delta = 0.0;
    for i in [ROW_RENDER_SCALE, ROW_VIEW, ROW_LOD] {
        delta += ms(ROWS[i].key, values[i]) - ms(ROWS[i].key, (ROWS[i].get)());
    }
    for (f, row) in FEATURE_ROWS.iter().enumerate() {
        let now = feature_now(f);
        if now >= 0.0 {
            delta += ms(row.key, step as f64) - ms(row.key, now);
        }
    }
    let leaves = if q == PHONE { 0.0 } else { 1.0 };
    delta += ms(LEAVES_ROWS[0].key, leaves) - ms(LEAVES_ROWS[0].key, (LEAVES_ROWS[0].get)());
    crate::video_costs::preset_fps(q, delta, values[ROW_FPS_CAP], values[ROW_VSYNC] > 0.0)
}

/// The values waiting go to the engine, while no world is open (render targets made afresh then,
/// with no frame of a world in flight). Auto goes as the scale it stands for, and a 0 an earlier
/// game wrote is put right the same way.
fn take_waiting(c: &Client) {
    let state = c.state();
    if state.flags & abi::client_flags::IN_WORLD != 0 || state.window[0] == 0 || state.window[1] == 0 {
        return;
    }
    let auto = auto_render_scale(state.window);
    let scale = RENDER_SCALE_NEXT.get();
    if scale >= 0.0 {
        if scale == 0.0 {
            weft_sdk::info!("video: render scale Auto is {auto} on this {}x{} window", state.window[0], state.window[1]);
        }
        let scale = if scale == 0.0 { auto } else { scale };
        if (scale - RENDER_SCALE.get()).abs() > 1e-3 {
            weft_sdk::info!("video: render scale {scale} from the last game");
            RENDER_SCALE.set(scale);
        }
        RENDER_SCALE_NEXT.set(-1.0);
    } else if RENDER_SCALE.get() < 0.25 {
        weft_sdk::info!("video: render scale {} was Auto's 0: now {auto}", RENDER_SCALE.get());
        RENDER_SCALE.set(auto);
    }
    let size = SHADOW_SIZE_NEXT.get();
    if size > 0 {
        if size != SHADOW_SIZE.get() {
            weft_sdk::info!("video: shadow detail {size} from the last game");
            SHADOW_SIZE.set(size);
        }
        SHADOW_SIZE_NEXT.set(0);
    }
}

pub static SCREEN: Menu = Menu::named("video");

/// The GPU as the engine found it (`core:gpu_*`): its name, its kind (0 not known, 1 integrated,
/// 2 discrete, 3 another), its own memory in MB.
static GPU_NAME: TextConfig = TextConfig::named("core:gpu_name");
static GPU_CLASS: Config<i32> = Config::named("core:gpu_class");
static GPU_MEMORY: Config<i32> = Config::named("core:gpu_memory_mb");
/// The GPU can trace rays (`core:gpu_ray_query`): the traced shadows' row is shown.
static GPU_RAY_QUERY: Config<bool> = Config::named("core:gpu_ray_query");
static RT_SHADOWS: Config<i32> = Config::named("core:rt_shadows");
static RT_REFLECTIONS: Config<bool> = Config::named("core:rt_reflections");
/// The path tracer's denoiser (`core:pt_denoiser`): 0 raw, 1 ours.
static PT_DENOISER: Config<i32> = Config::named("core:pt_denoiser");
/// Path-traced lighting (the sun, the sky, a bounce and the lamps traced: the pack's pathtrace.wgsl).
static PATH_TRACED: Config<bool> = Config::named("core:path_traced");
static RADIANCE_DISTANCE: Config<i32> = Config::named("core:radiance_distance");
static RADIANCE_CASCADES: Config<bool> = Config::named("core:radiance_cascades");
/// The traced shaders compiled at start while tracing is off (`core:rt_prewarm`; turned on in a world it starts then).
static RT_PREWARM: Config<bool> = Config::named("core:rt_prewarm");
/// The path tracer's lamps: their own light, falling off with distance, at this strength
/// (`core:pt_emissive`; 0 the lightmap's block light, shadowed). Stage 2 of the Remix match.
static PT_EMISSIVE: Config<f32> = Config::named("core:pt_emissive");
/// The lamps light the bounce's surface too (`core:pt_bounce_lights`, stage 2 step 2).
static PT_BOUNCE_LIGHTS: Config<bool> = Config::named("core:pt_bounce_lights");
/// The lamps' draws reused over frames and neighbours (`core:pt_restir`, stage 2 step 3).
static PT_RESTIR: Config<bool> = Config::named("core:pt_restir");
/// The bounce's surface fills the radiance cache too (`core:pt_cache_fill`, stage 3 (2)): 0 off, 1
/// from one pixel in 16, 2 one in 4.
static PT_CACHE_FILL: Config<i32> = Config::named("core:pt_cache_fill");
/// The newer quality settings, parts of the features' rows or rows of their own on the Developer
/// screen (`PARTS`): the HDR world and temporal anti-aliasing (read at start), the mist as a
/// volume, the soft clouds' shadow, the bloom's levels, the far shadow map's reach, the screen
/// effects' half-size parts (off: every effect at full size), the leaves' see-through holes.
static HDR_WORLD: Config<bool> = Config::named("core:hdr_world");
static AA: Config<i32> = Config::named("core:aa");
static FROXELS: Config<i32> = Config::named("core:froxels");
static CLOUD_SHADOWS: Config<bool> = Config::named("core:cloud_shadows");
static BLOOM_LEVELS: Config<i32> = Config::named("core:bloom");
static SHADOW_FAR: Config<i32> = Config::named("core:shadow_far");
/// The distant trees in the far shadow map, read past the shadows' reach (`core:shadow_far_trees`,
/// lod-ab 11-28): the floor between far trees in their shade, as the near trees' is.
static SHADOW_FAR_TREES: Config<bool> = Config::named("core:shadow_far_trees");
static POST_LOW: Config<bool> = Config::named("core:post_low");
/// Distant terrain's detail (`core:lod_detail`, Far view): 4 as made (the engine's most, 1-4), 2 on phones.
static LOD_DETAIL: Config<i32> = Config::named("core:lod_detail");
/// Blocks past the cubes where distant terrain stays at 1-block cells (`core:lod_block_ring`; 0 off).
static LOD_BLOCK_RING: Config<i32> = Config::named("core:lod_block_ring");
// The detail rows (new-settings, 12-05; Ronald: "Lets ad 1 to 7"): the engine's own settings.
static ENTITY_DISTANCE: Config<i32> = Config::named("core:entity_distance");
static PARTICLES: Config<f64> = Config::named("core:particles");
static WEATHER_DENSITY: Config<f64> = Config::named("core:weather_density");
static MIP_LEVELS: Config<i32> = Config::named("core:mip_levels");
static ANISOTROPY: Config<i32> = Config::named("core:anisotropy");
/// Far tiles no finer than one level past the cubes' reach while flying fast (`core:lod_fine_speed`, blocks a
/// second; 0 off; lod-backpressure).
static LOD_FINE_SPEED: Config<f64> = Config::named("core:lod_fine_speed");
/// DLSS where the renderer has it (windows-dlss5's `dlss.rs`, its own tab): the modes it offers
/// (bit 1 DLAA; 0 none, also before that branch is in), whether Ray Reconstruction runs, the mode
/// (0 off, 1 DLAA), DLAA's model and Ray Reconstruction on.
static GPU_DLSS_MODES: Config<i32> = Config::named("core:gpu_dlss_modes");
static GPU_DLSS_RR: Config<bool> = Config::named("core:gpu_dlss_rr");
static DLSS: Config<i32> = Config::named("core:dlss");
static DLSS_MODEL_DLAA: Config<i32> = Config::named("core:dlss_model_dlaa");
static DLSS_MODEL_PERFORMANCE: Config<i32> = Config::named("core:dlss_model_performance");
static DLSS_RR: Config<bool> = Config::named("core:dlss_rr");
/// What the detection chose (Research round 19, 7: "quality chosen by the GPU at first start"):
/// the preset (-1 none yet), and whether the render scale went to half with it.
static DETECTED: Config<i32> = Config::named("gpu_preset");
static DETECTED_HALF: Config<bool> = Config::named("gpu_preset_half");

/// The GPU's kind, or the one a run pretends to have (`--fake-gpu integrated|discrete|other`).
fn gpu_class() -> i32 {
    match weft_sdk::client::launch_option("fake-gpu").as_deref() {
        Some("integrated") => 1,
        Some("discrete") => 2,
        Some("other") => 3,
        _ => GPU_CLASS.get(),
    }
}

/// A phone (Android), or a run pretending to be one (`--fake-gpu phone`): the Phone preset is
/// offered. Never chosen for the player: it trades some of the look for speed (Ronald, via
/// Planner, 11-06: graphics are optimised, not tuned down, unless he chooses it).
fn on_phone() -> bool {
    cfg!(target_os = "android") || weft_sdk::client::launch_option("fake-gpu").as_deref() == Some("phone")
}

/// A phone with under 4 GB (its GPU shares the memory, so the GPU's is the phone's).
pub(crate) fn small_phone() -> bool {
    on_phone() && GPU_MEMORY.get() > 0 && GPU_MEMORY.get() < 4000
}

/// The farthest view distance a phone may have, by its memory (its GPU shares it): the Galaxy A22
/// (3.8 GB) at 32 chunks was killed by Android's low-memory killer (2.3 GB resident, 12-04), and
/// drew at 20 at 2 fps. Elsewhere, and where the memory isn't known, no cap.
fn view_cap() -> f64 {
    if !on_phone() {
        return f64::INFINITY;
    }
    match GPU_MEMORY.get() {
        m if m <= 0 => f64::INFINITY,
        m if m < 4000 => 12.0,
        m if m < 6000 => 16.0,
        m if m < 8000 => 24.0,
        _ => f64::INFINITY,
    }
}

/// The preset for this machine, and whether the world is drawn at half its pixels: an
/// integrated GPU (Intel, an AMD APU, the Steam Deck: fill-bound) Medium at half scale (its
/// effects low, shadows 1024: Research round 19); a discrete one High, Medium with under 3 GB of
/// its own; Apple's M chips by their class (Pro, Max and Ultra High, the others Medium, the
/// screen's density choosing the scale as before); a CPU or virtual GPU Low; one not known by
/// the window, as before (a high-density one draws many more pixels); a phone with under 4 GB Low.
fn detect(window: [u32; 2]) -> (usize, bool) {
    let name = GPU_NAME.get().to_lowercase();
    let pixels = window[0] as u64 * window[1] as u64;
    if name.contains("apple") {
        let big = ["pro", "max", "ultra"].iter().any(|w| name.contains(w));
        return (if big { 2 } else { 1 }, false);
    }
    // A phone with under 4 GB (its GPU shares the memory, so the GPU's is the phone's): Low. An
    // Infinix X6725 (Mali-G57 MP1, 2.8 GB, 12-04) got Medium at half scale as an integrated GPU,
    // and drew 13 fps at Low's own settings.
    if small_phone() {
        return (0, false);
    }
    // An RTX 20 or 30 (`older_rtx`; a 3060 Laptop has 6 GB, so High before): Medium at native size,
    // the card Medium is aimed at (Ronald 12-04: Medium 60 fps at 1080p on a 3060 Laptop with no
    // upscaler; upscalers are for very weak devices or for going past what the card does).
    if older_rtx() {
        return (1, false);
    }
    match gpu_class() {
        1 => (1, true),
        2 if GPU_MEMORY.get() > 0 && GPU_MEMORY.get() < 3000 => (1, false),
        2 => (2, false),
        3 => (0, false),
        _ => (if pixels >= 5_000_000 { 1 } else { 2 }, false),
    }
}

/// Chooses the preset from the GPU (`detect`) and says so on the Video screen.
fn apply_detected(window: [u32; 2]) {
    let (p, half) = detect(window);
    weft_sdk::info!(
        "video: {} ({}, {} MB): the {} preset{}",
        GPU_NAME.get(),
        gpu_class(),
        GPU_MEMORY.get(),
        preset_name(p as i32).unwrap_or("?"),
        if half { ", half render scale" } else { "" }
    );
    apply(p);
    if half {
        RENDER_SCALE_NEXT.set(0.5);
        QUALITY.set(4);
    }
    // A phone with under 4 GB starts in the Minecraft look, the pack kept to put back when the
    // player turns it off (`mc_look`: offered, not dropped). On the Infinix X6725 (Mali-G57 MP1,
    // 2.8 GB, 12-04) the pack took 16 min to compile behind and then drew 1 fps at Low (world
    // 400 ms, effects 410 ms, shadows 80 ms a frame); the plain look draws 13.
    if small_phone() {
        weft_sdk::info!("video: under 4 GB on a phone: the Minecraft look, the shader pack offered");
        crate::mc_look::set(true);
    }
    DETECTED.set(p as i32);
    DETECTED_HALF.set(half);
}

/// A setting's row: its name (`video.base.<key>`), the values it steps through, and how each is
/// shown (`video.base.value.<shown>` or a number).
struct Row {
    key: &'static str,
    values: &'static [f64],
    get: fn() -> f64,
    set: fn(f64),
    shown: fn(f64) -> (String, i64),
}

/// The presets (Ronald, 11-24: "The normal user is more like setting how, low, high, max, ultra",
/// and "all those things need their own quality setting as well"): each sets the player's rows
/// (`ROWS`: render scale, view, distant terrain, vsync, frame cap) and every feature's quality row
/// (`FEATURES`) to its step. Low, Medium, High and Max here, then Phone and Ultra (`PHONE`,
/// `ULTRA`); 4 is Custom. The look is always on: no feature's lowest step is off (Look's table,
/// `notes/STYLE.md` "The look is always on").
const PRESETS: [[f64; 5]; 4] = [
    // scale view lod   vsync cap
    // Low's distant terrain 128 (12-04, bliss-medium): at 64 the vista's far shore and jungle were
    // gone, an empty hazy sea; 128 brings them back for +1.5-1.8 ms on the 3060 laptop at half scale
    // (192: +3). The Phone keeps 64 (its own sweep).
    [0.5, 6.0, 128.0, 1.0, 60.0],
    // Medium native (Auto: 1 at 1080p; Ronald 12-04: "3060 shouldn't require [upscalers]").
    [0.0, 8.0, 128.0, 1.0, 60.0],
    [0.0, 12.0, 192.0, 1.0, 0.0],
    [1.0, 16.0, 256.0, 1.0, 0.0],
];
const PRESET_NAMES: [&str; 4] = ["low", "medium", "high", "max"];

/// The Phone preset (`QUALITY` 5; Ronald, 11-06: "Yes, make the preset"), offered on a phone and
/// chosen only by the player, from his Pixel 10's sweep (notes/ANDROID.md): Low's view and distant
/// terrain, and every feature at Low.
const PHONE: usize = 5;
const PHONE_PRESET: [f64; 5] = [0.5, 6.0, 64.0, 1.0, 60.0];

/// The Ultra preset (`QUALITY` 6; called Max until 11-24, when Max became the step under it):
/// every feature at its top, traced where the GPU traces rays, a view of 32 chunks and distant
/// terrain to 512, then the extras (`ultra_extras`). Allowed past the Mac's budget: the PC benches
/// it (Ronald, 11-06: "I want to test with always sort of the maximum settings on because that's
/// sort of our benchmark"). The PC queue's `--preset max` (tester-tools/t2/t2q.py) is this list
/// under its old name: change both together.
const ULTRA: usize = 6;
const ULTRA_PRESET: [f64; 5] = [1.0, 32.0, 512.0, 1.0, 0.0];

/// Preset `q`'s player rows.
fn preset(q: usize) -> Option<&'static [f64; 5]> {
    match q {
        PHONE => Some(&PHONE_PRESET),
        ULTRA => Some(&ULTRA_PRESET),
        _ => PRESETS.get(q),
    }
}

/// Preset `q`'s step on every feature's row: Low 0 to Ultra 4, Phone as Low.
fn preset_step(q: usize) -> Option<usize> {
    match q {
        0..=3 => Some(q),
        PHONE => Some(0),
        ULTRA => Some(4),
        _ => None,
    }
}

/// The look's parts no row steps, on in every preset: the HDR world, soft clouds and their
/// shadows, the mist banks (their ground map follows them, `look.rs`; their low march isn't built
/// yet, so every preset runs them in full, STYLE.md) and the leaves' holes. The pack itself is
/// turned on at every start that has none chosen (`shaderpack::install`).
fn look_on() {
    HDR_WORLD.set(true);
    SOFT_CLOUDS.set(true);
    CLOUD_SHADOWS.set(true);
    crate::look::LOOK_MIST_DOMES.set(1.0);
    crate::look::LOOK_LEAF_HOLES.set(1.0);
    crate::look::LOOK_RAIN_MIRROR.set(1.0);
}

/// What Ultra adds past the features' top steps, as far as this GPU goes: anti-aliasing, the far
/// shadows' auto reach, the path tracer's denoiser, wind life at ultra, DLAA.
/// Ray Reconstruction on while the path tracer lights the frame and DLSS runs, off otherwise: it
/// denoises traced light, and with nothing traced it only reworks the raster picture from guessed
/// guides (`ultra_extras`). The DLSS tab can still turn it on by hand.
fn rr_with_path_tracing() {
    DLSS_RR.set(PATH_TRACED.get() && DLSS.get() > 0 && GPU_DLSS_RR.get());
}

fn ultra_extras() {
    // Temporal anti-aliasing with the motion image; from the camera alone on a phone, whose tiled
    // GPU the motion image cost a third of its world pass (Android, Pixel 10, 11-06).
    AA.set(if on_phone() { 2 } else { 1 });
    // Auto: 2000 blocks with the HDR world (Far view's, at no measurable cost); further only
    // spreads the far map's texels thinner.
    SHADOW_FAR.set(0);
    // (Far detail stays at 4: 12 cost +0.33 ms for a small gain, Planner 11-06.)
    // Ours wherever DLSS Ray Reconstruction doesn't denoise the path tracer's light.
    PT_DENOISER.set(1);
    FX_WIND_LIFE.set(3);
    // DLAA (DLSS at the screen's own size) where the renderer has it, with its newest model (M,
    // 13). Elsewhere TAA as above. Ray Reconstruction only with the path tracer's light
    // (`rr_with_path_tracing`): a preset never path traces, and over the raster picture it works
    // from guides estimated from the picture, which crushed the shade to navy and drew black
    // dashes on every step edge (Ultra bisect, 5090, ub2 pose 01: DLAA alone as Medium, DLAA
    // with RR the dashes; bdc-scorecard rows 01, 05, 07, 09, 16).
    // On an RTX 20 or 30 (`older_rtx`) Performance with M instead: there M costs about 10.6 ms at
    // DLAA (E 1.4, K 2.3) and DLAA with Ray Reconstruction 45 ms, Performance M 12.5 in all, and in
    // motion E and K drew stripes beside the pool where M stayed clean (3060 Laptop, w4 and w8,
    // 11-25; Planner agreed). Quality with E stays the cheaper choice in the DLSS tab.
    let modes = GPU_DLSS_MODES.get();
    if older_rtx() && modes & (1 << 4) != 0 {
        DLSS.set(4);
        DLSS_MODEL_PERFORMANCE.set(13);
    } else if modes & (1 << 1) != 0 {
        DLSS.set(1);
        DLSS_MODEL_DLAA.set(13);
    }
    rr_with_path_tracing();
    weft_sdk::info!("video: Ultra's DLSS mode {} (modes {modes:#b}, RTX 20/30: {})", DLSS.get(), older_rtx());
}

/// A GeForce RTX 20 or 30, a TITAN RTX or an RTX A (workstation Ampere), by the GPU's name
/// (`--fake-gpu-name` pretends): Turing and Ampere, which run DLSS's transformer models (K, M) at
/// several times the CNN's cost. An RTX 40, 50 or a name not known: the newest models at full size.
pub(crate) fn older_rtx() -> bool {
    let name = weft_sdk::client::launch_option("fake-gpu-name")
        .unwrap_or_else(|| GPU_NAME.get())
        .to_lowercase();
    // (Ada's workstation cards are named "RTX 2000 Ada" and the like.)
    !name.contains("ada")
        && ["rtx 20", "rtx 30", "titan rtx", "rtx a"]
            .iter()
            .any(|w| name.contains(w))
}

/// Preset `q`'s name (`video.base.preset.<name>`); None for Custom and not chosen.
fn preset_name(q: i32) -> Option<&'static str> {
    if q == PHONE as i32 {
        Some("phone")
    } else if q == ULTRA as i32 {
        Some("ultra")
    } else {
        usize::try_from(q)
            .ok()
            .and_then(|q| PRESET_NAMES.get(q).copied())
    }
}

fn word(k: &str) -> (String, i64) {
    (k.to_string(), 0)
}

fn number(v: f64) -> (String, i64) {
    (String::new(), v.round() as i64)
}

/// The player's rows the presets set (`PRESETS`): the first 5 of `ROWS`. Anti-aliasing and the
/// upscaler after them are the player's own choice (Ronald, 11-06: the upscaler opt-in), so no
/// preset but Ultra changes them and they never make the quality Custom.
const PRESET_ROWS: usize = 5;

/// `ROWS`' places, for the Graphics tab's groups (its order there is its own).
const ROW_RENDER_SCALE: usize = 0;
const ROW_VIEW: usize = 1;
const ROW_LOD: usize = 2;
const ROW_VSYNC: usize = 3;
const ROW_FPS_CAP: usize = 4;
const ROW_AA: usize = 5;
const ROW_UPSCALER: usize = 6;

/// A group's heading on the Graphics tab (`video.base.group.<name>`).
fn group_heading(ui: &mut Ui, t: f32, name: &str) {
    crate::settings_ui::heading(ui, t, &format!("video.base.group.{name}"));
}

const ROWS: [Row; 7] = [
    Row {
        key: "render_scale",
        // 0 is Auto: 0.65 on a big high-density screen, 1 elsewhere (`auto_render_scale`), written
        // as that number at the next start.
        values: &[0.0, 0.5, 0.6, 0.65, 0.75, 0.85, 1.0],
        get: render_scale,
        set: |v| RENDER_SCALE_NEXT.set(v as f32),
        shown: |v| if v == 0.0 { word("auto") } else { ("percent".into(), (v * 100.0).round() as i64) },
    },
    Row {
        key: "view",
        values: &[4.0, 6.0, 8.0, 10.0, 12.0, 16.0, 20.0, 24.0, 32.0],
        get: || VIEW.get() as f64,
        set: |v| VIEW.set(v.min(view_cap()) as i32),
        shown: number,
    },
    Row {
        key: "lod",
        // Opt-in panoramas. Presets keep their existing distances and full cubes use VIEW.
        values: &[0.0, 64.0, 128.0, 192.0, 256.0, 512.0, 1024.0, 2048.0],
        get: || LOD.get() as f64,
        set: |v| LOD.set(v as i32),
        shown: |v| if v == 0.0 { word("off") } else { number(v) },
    },
    Row {
        key: "vsync",
        values: &[0.0, 1.0],
        get: || VSYNC.get() as u8 as f64,
        set: |v| VSYNC.set(v > 0.0),
        shown: |v| word(if v > 0.0 { "on" } else { "off" }),
    },
    Row {
        key: "fps_cap",
        values: &[0.0, 30.0, 60.0, 90.0, 120.0, 165.0, 240.0],
        get: || FPS_LIMIT.get() as f64,
        set: |v| FPS_LIMIT.set(v as i32),
        shown: |v| if v == 0.0 { word("unlimited") } else { number(v) },
    },
    Row {
        key: "aa",
        values: &[0.0, 1.0, 2.0],
        get: || AA.get() as f64,
        set: |v| AA.set(v as i32),
        shown: |v| word(["off", "taa", "taa_camera"][(v as usize).min(2)]),
    },
    Row {
        key: "upscaler",
        values: &[0.0, 1.0, 2.0],
        get: || UPSCALER.get() as f64,
        set: |v| UPSCALER.set(v as i32),
        shown: |v| word(["smooth", "fsr1", "gsr1"][(v as usize).min(2)]),
    },
];

/// A feature's steps, Low to Ultra (`video.base.value.<name>`).
const STEP_NAMES: [&str; 5] = ["low", "medium", "high", "max", "ultra"];

/// A feature's quality row (Ronald, 11-24: "shadows have a quality setting, like all those things
/// need their own quality setting as well"): the parts it sets (`PARTS`' keys, the Developer
/// screen's rows) and their values at each step, Low to Ultra. Its cost is its parts' costs.
struct Feature {
    key: &'static str,
    parts: &'static [&'static str],
    steps: [&'static [f64]; 5],
}

/// The features' rows on the Video screen, from Look's table (11-24: Phone and Low the same, then
/// Medium, High, Max and Ultra). A traced part runs only where the GPU traces rays (`runs`).
const FEATURES: [Feature; 7] = [
    // The sun's shadows: near (1) or near and far (2), their map's size, how far they reach
    // (blocks), contact shadows; traced from High on an RTX card (`rtx`; Ronald, 11-25: "Ray trace
    // lighting, ray trace reflections, ray trace shadows ... all of those should be like toggled
    // on"), soft-edged from Max; at Ultra on any GPU that traces rays.
    Feature {
        key: "shadow_quality",
        // shadow_warp: Bliss's bent near map from Low up (its far-face darkening fixed in 58187c200;
        // PC run w2, 11-26: coast dE 18.3 on against 18.7 off).
        parts: &["shadows", "shadow_size", "shadow_reach", "contact", "rt_shadows", "shadow_warp"],
        steps: [
            // Low and Medium reach as far as their grass (view x 16: 96, 128), so no tuft stands
            // unshadowed past the sharp map (12-04; 5090 alone: Medium 128 against 96 +0.09 ms).
            &[1.0, 1024.0, 96.0, 1.0, 0.0, 0.0],
            &[1.0, 1024.0, 128.0, 1.0, 0.0, 1.0],
            &[2.0, 2048.0, 192.0, 1.0, 1.0, 1.0],
            &[2.0, 4096.0, 192.0, 2.0, 2.0, 1.0],
            &[2.0, 4096.0, 192.0, 2.0, 2.0, 1.0],
        ],
    },
    // Reflections on water and glass: the screen's, low or full; traced from High on an RTX card,
    // at Ultra on any GPU that traces rays.
    Feature {
        key: "reflect_quality",
        parts: &["reflect", "rt_reflections"],
        steps: [&[1.0, 0.0], &[1.0, 0.0], &[2.0, 1.0], &[2.0, 1.0], &[2.0, 1.0]],
    },
    // The light in the air: the mist's light, its detail (`core:froxels`) and the light shafts.
    Feature {
        key: "air_quality",
        parts: &["volume", "mist_volume", "shafts"],
        steps: [&[1.0, 1.0, 1.0], &[1.0, 1.0, 1.0], &[2.0, 2.0, 1.0], &[2.0, 2.0, 2.0], &[2.0, 2.0, 2.0]],
    },
    // The far shade from the sky between far crowns and at the foot of far steps.
    Feature { key: "shade_quality", parts: &["far_ao"], steps: [&[1.0], &[1.0], &[2.0], &[2.0], &[2.0]] },
    // Bloom: its glow's levels, four (1) or eight (2) (Look, 11-24; eight as Bliss's reach, 11-26).
    // The depth of field was its second part until 12-05: now off in every preset, the player's own
    // Lens row.
    Feature { key: "bloom_quality", parts: &["bloom_levels"], steps: [&[1.0], &[1.0], &[1.0], &[2.0], &[2.0]] },
    // The screen effects' half-size parts (1) or every effect at full size (0): a cost row, which
    // the benches may move (Look, 11-24). With them the soft clouds' trace, half size each way (2)
    // or one ray per pixel (1) at Max and Ultra, as Bliss's (gap table "March resolution", 11-26:
    // half size softened their edges and grain into a 2 x 2 box after TAA).
    Feature {
        key: "effect_quality",
        // And the one fog's march at half size each way at Low and Medium (`fog_res` 2), full from High up;
        // the bloomy fog's march in 4 steps at Low and Medium (`bloomy_fog_res` 2, "fast"), all 8 from High
        // up (Ronald, 12-05: "Low and Medium"; laptop at Medium -0.6 to -0.7 ms each, pictures within the
        // noise: effects-cost fx3, fx5, lap4, lap11).
        parts: &["effect_detail", "cloud_res", "fog_res", "bloomy_fog_res"],
        steps: [&[1.0, 2.0, 2.0, 2.0], &[1.0, 2.0, 2.0, 2.0], &[0.0, 2.0, 1.0, 1.0], &[0.0, 1.0, 1.0, 1.0], &[0.0, 1.0, 1.0, 1.0]],
    },
    // Material maps (LabPBR `_n`/`_s`; Ronald, 11-27: bumps and roughness "allows for cooler 3d
    // blocks, parallax effect etc"): normal maps and the shine on in every preset; parallax off at
    // Low and Medium, then low, high, ultra. Costs nothing where no texture has the maps.
    Feature {
        key: "material_quality",
        // The textures' subsurface (`mat_sss`) from Medium up.
        parts: &["mat_normals", "mat_specular", "mat_pom", "mat_sss"],
        steps: [&[1.0, 1.0, 0.0, 0.0], &[1.0, 1.0, 0.0, 1.0], &[1.0, 1.0, 1.0, 1.0], &[1.0, 1.0, 2.0, 1.0], &[1.0, 1.0, 3.0, 1.0]],
    },
];

/// Whether this GPU runs a part: the traced ones only where it traces rays, never on a phone.
fn runs(key: &str) -> bool {
    !key.starts_with("rt_") || (GPU_RAY_QUERY.get() && !on_phone())
}

/// An RTX card: rays traced and DLSS (`dlss::available`). The presets under Ultra trace here only
/// (as the big RTX games turn ray tracing on by default there); elsewhere ray tracing is Ultra's.
fn rtx() -> bool {
    GPU_RAY_QUERY.get() && !on_phone() && crate::dlss::available()
}

/// Whether feature step `step` runs part `key` here (traced parts never come from a step: they
/// are opt-in, `feature_parts`).
fn runs_at(key: &str, step: usize) -> bool {
    runs(key) && (!key.starts_with("rt_") || step >= 4 || rtx())
}

fn part(key: &str) -> &'static Row {
    PARTS
        .iter()
        .find(|r| r.key == key)
        .expect("a feature's part is in PARTS")
}

/// What feature `key`'s step sets each of its parts to here (a part this GPU doesn't run, 0), or
/// None if `key` is no feature (`video_costs` sums a feature's cost from these).
pub(crate) fn feature_parts(key: &str, step: usize) -> Option<Vec<(&'static str, f64)>> {
    let f = FEATURES.iter().find(|f| f.key == key)?;
    f.steps.get(step)?;
    Some(
        f.parts
            .iter()
            .enumerate()
            // Ray tracing is experimental and opt-in (Ronald, 12-02: "keep the raytracing stuff
            // disabled even when selecting the Ultra preset, has to manually be enabled"): no
            // feature step or preset sets a traced part, and a traced part never makes a step
            // Custom. Its rows on the Video screen switch it on.
            .filter(|&(_, &k)| !k.starts_with("rt_"))
            .map(|(i, &k)| (k, if runs_at(k, step) { f.steps[step][i] } else { 0.0 }))
            .collect(),
    )
}

/// Whether feature `f`'s parts all hold step `s`'s values.
fn feature_at(f: usize, s: usize) -> bool {
    feature_parts(FEATURES[f].key, s)
        .unwrap_or_default()
        .iter()
        .all(|&(k, v)| ((part(k).get)() - v).abs() < 1e-3)
}

/// Feature `f`'s step now, as its row names it: the preset's own step (or, once Custom, the last
/// preset's) when the parts still hold it (steps can share values: High's reflections are Max's), else
/// the lowest step they hold, or -1 (Custom: a part moved on the Developer screen).
fn feature_now(f: usize) -> f64 {
    for q in [QUALITY.get(), PRESET_LAST.get()] {
        if let Some(s) = usize::try_from(q).ok().and_then(preset_step)
            && feature_at(f, s)
        {
            return s as f64;
        }
    }
    (0..STEP_NAMES.len())
        .find(|&s| feature_at(f, s))
        .map_or(-1.0, |s| s as f64)
}

fn feature_set(f: usize, step: f64) {
    let Some(parts) = feature_parts(FEATURES[f].key, step.max(0.0) as usize) else { return };
    for (k, v) in parts {
        (part(k).set)(v);
    }
}

fn feature_get_n<const F: usize>() -> f64 {
    feature_now(F)
}

fn feature_set_n<const F: usize>(v: f64) {
    feature_set(F, v)
}

fn step_shown(v: f64) -> (String, i64) {
    word(if v < 0.0 { "custom" } else { STEP_NAMES[(v as usize).min(4)] })
}

const STEPS: &[f64] = &[0.0, 1.0, 2.0, 3.0, 4.0];

/// The features' rows on the Video screen (`FEATURES`, in its order).
const FEATURE_ROWS: [Row; 7] = [
    Row { key: FEATURES[0].key, values: STEPS, get: feature_get_n::<0>, set: feature_set_n::<0>, shown: step_shown },
    Row { key: FEATURES[1].key, values: STEPS, get: feature_get_n::<1>, set: feature_set_n::<1>, shown: step_shown },
    Row { key: FEATURES[2].key, values: STEPS, get: feature_get_n::<2>, set: feature_set_n::<2>, shown: step_shown },
    Row { key: FEATURES[3].key, values: STEPS, get: feature_get_n::<3>, set: feature_set_n::<3>, shown: step_shown },
    Row { key: FEATURES[4].key, values: STEPS, get: feature_get_n::<4>, set: feature_set_n::<4>, shown: step_shown },
    Row { key: FEATURES[5].key, values: STEPS, get: feature_get_n::<5>, set: feature_set_n::<5>, shown: step_shown },
    Row { key: FEATURES[6].key, values: STEPS, get: feature_get_n::<6>, set: feature_set_n::<6>, shown: step_shown },
];

/// The Minecraft look (`mc_look.rs`): one row, first on the Quality tab, apart from the preset
/// (it never makes the quality Custom).
const LOOK_ROWS: [Row; 1] = [Row {
    key: "mc_look",
    values: &[0.0, 1.0],
    get: || crate::mc_look::on() as u8 as f64,
    set: |v| crate::mc_look::set(v > 0.0),
    shown: |v| word(if v > 0.0 { "on" } else { "off" }),
}];

/// Leaves, Fast or Fancy (Ronald's settings rows, 12-05): Fast draws leaf cubes opaque, their holes
/// filled with the leaves' own dark colour (`FAST_LEAVES`); Fancy keeps their cut-outs. The Phone
/// preset sets Fast, every other Fancy; a change makes the quality Custom. The engine's, so on the
/// Graphics tab with the pack on or off. 0 Fast, 1 Fancy: its cost is Fancy's over Fast's.
const LEAVES_ROWS: [Row; 1] = [Row {
    key: "leaves",
    values: &[0.0, 1.0],
    get: || if FAST_LEAVES.get() { 0.0 } else { 1.0 },
    set: |v| FAST_LEAVES.set(v < 0.5),
    shown: |v| word(if v < 0.5 { "leaves_fast" } else { "leaves_fancy" }),
}];

fn step_leaves(i: usize, dir: i32) {
    step_row(&LEAVES_ROWS[i], dir);
    QUALITY.set(4);
}

/// A row whose look the Minecraft look leaves out: the effects (the shader pack's) and ray tracing.
fn looks_off(key: &str) -> bool {
    FEATURES.iter().any(|f| f.key == key) || ["rt_shadows", "rt_reflections", "rt_path_traced", "radiance_cascades", "radiance_distance"].contains(&key)
}

/// A row only chiacraft's shader pack draws (Ronald via Manager, 12-02: "some settings go into the
/// shader settings"): the effects (each a preset step), the pack's own parts on the Shader settings
/// page, its fantasy rows (`look.rs`' options), and ray tracing (the pack's world and path tracer
/// draw it). With the pack off they change nothing, and say so.
fn in_pack(key: &str) -> bool {
    FEATURES.iter().any(|f| f.key == key)
        || SHADER_PARTS.iter().any(|g| g.1.contains(&key))
        || FANTASY_PACK.contains(&key)
        || ["rt_shadows", "rt_reflections", "rt_path_traced"].contains(&key)
}

/// The Shader settings page's groups: a heading, then its parts (`PARTS` rows) under the group's
/// effect (`FEATURES`, the step a preset sets), if it has one.
const SHADER_PARTS: [(&str, &[&str], Option<&str>); 7] = [
    ("shadows", &["shadow_far", "far_tree_shadows", "lamp_shadows"], Some("shadow_quality")),
    ("shade", &["leaf_holes", "leaf_light", "radiance_cascades", "radiance_distance"], Some("shade_quality")),
    ("air", &["mist_banks", "cloud_shadows", "fog_strength", "lamp_mist"], Some("air_quality")),
    ("water", &["wet_mirror"], Some("reflect_quality")),
    ("picture", &["hdr"], Some("bloom_quality")),
    ("materials", &[], Some("material_quality")),
    // The camera's lens: each its own row (new-settings, 12-05), all off in every preset (the depth
    // of field too since 12-05, with its strength).
    ("lens", &["dof", "dof_strength", "focus_distance", "cinematic_bokeh", "motion_blur", "chromatic", "vignette", "film_grain"], None),
];

/// The fantasy rows the pack draws (the rest, World life on Graphics, are the game's own:
/// fireflies, motes, wind life, sky events, the clouds).
const FANTASY_PACK: [&str; 8] = ["storybook", "night_sky", "shooting_stars", "moon_size", "glow", "biome_air", "sparkle", "fire"];
const WORLD_LIFE: [&str; 5] = ["fireflies", "motes", "wind_life", "sky_events", "clouds"];

/// The fantasy master's cost cell: "Needs shaders" while chiacraft's pack is off.
fn pack_note_cell(ui: &mut Ui, t: f32) {
    ui.text_bind_styled(
        S::default()
            .w(crate::settings_ui::cost_w(t))
            .scale(t)
            .no_wrap(),
        |_, out| {
            if crate::shaderpack::off() {
                out.set("video.base.pack_off_short", &[]);
            } else {
                out.set("video.base.cost.none", &[]);
            }
        },
    );
}

/// The line over a page's rows while chiacraft's pack is off (`key`: the Graphics page's says what
/// the look is then, the Shader settings page's that its rows wait), with the button that turns
/// it back on.
fn pack_off_line(ui: &mut Ui, t: f32, key: &str) {
    if crate::shaderpack::off() {
        crate::settings_ui::line_button(ui, t, key, "video.base.pack_turn_on", |c| {
            crate::shaderpack::turn_on();
            c.client().rebuild_screen();
        });
    }
}

/// What a row's cost cell says instead of its cost: a value waiting for the next start, a row the
/// Minecraft look turns off (it said so in place of what the row does, mc-look), or one only the
/// shader pack draws while it is off.
fn row_note(key: &str) -> Option<&'static str> {
    if waiting(key) {
        Some("video.base.after_restart_short")
    } else if crate::mc_look::on() && looks_off(key) {
        Some("video.base.mc_look.off_short")
    } else if crate::shaderpack::off() && in_pack(key) {
        Some("video.base.pack_off_short")
    } else {
        None
    }
}

fn step_look(i: usize, dir: i32) {
    step_row(&LOOK_ROWS[i], dir);
}

fn off_low_on(v: f64) -> (String, i64) {
    word(["off", "low", "on"][(v as usize).min(2)])
}

/// Sets the player's rows and every feature to preset `p`, the look's always-on parts, Ultra's
/// extras, and the fantasy rows that cost to what it allows (`fantasy_caps`).
fn apply(p: usize) {
    let (Some(values), Some(at)) = (preset(p), preset_step(p)) else { return };
    for (row, &v) in ROWS.iter().zip(values.iter()) {
        (row.set)(v);
    }
    for f in 0..FEATURES.len() {
        feature_set(f, at as f64);
    }
    look_on();
    FAST_LEAVES.set(p == PHONE);
    QUALITY.set(p as i32);
    PRESET_LAST.set(p as i32);
    weft_sdk::info!("video: the {} preset, every feature at {}", preset_name(p as i32).unwrap_or("?"), STEP_NAMES[at]);
    // Path-traced lighting is opt-in (Ronald, 12-02: "experimental, should not go on by
    // default"): no preset turns it on, and choosing one turns it off; the player switches it on
    // on the Video screen (best at Ultra on an RTX card, where turning it on turns on Ray Reconstruction: `rr_with_path_tracing`).
    PATH_TRACED.set(false);
    RT_SHADOWS.set(0);
    RT_REFLECTIONS.set(false);
    // The traced lamps' own light at its strength in every preset (Max and Ultra included: it
    // shows only under path tracing).
    PT_EMISSIVE.set(1.0);
    PT_BOUNCE_LIGHTS.set(true);
    PT_RESTIR.set(true);
    // The cache filled from one pixel in 4 at Max and Ultra (Planner, 11-26), one in 16 below.
    PT_CACHE_FILL.set(if p == ULTRA || p == 3 { 2 } else { 1 });
    // Anisotropic filtering 16x at Max and Ultra, 8x (as the samplers had before the row) below
    // (Manager, 12-05: Max is never below Ultra). Like the row, it takes effect at the next start.
    ANISOTROPY.set(if p == ULTRA || p == 3 { 16 } else { 8 });
    // Fine far tiles held while flying 40 blocks a second and up only at Low and on the Phone (lod-backpressure;
    // Manager 12-07: Medium and up keep their detail in flight, Max and Ultra never coarser).
    LOD_FINE_SPEED.set(if p == 0 || p == PHONE { 40.0 } else { 0.0 });
    if p == ULTRA {
        crate::dlss::AUTO.set(false);
        ultra_extras();
    } else if GPU_DLSS_MODES.get() != 0 {
        // Every RTX card at native size below Ultra: DLSS and its Auto off (Ronald 12-04: "we should
        // not need to require upscalers, its more for super low end devices, so 3060 shouldn't
        // require [it], only if u wanna max out maybe"; until then Auto, Quality at 1080p, Planner
        // 11-25). Ultra keeps its DLSS (`ultra_extras`): the maxing out. The DLSS tab offers every mode.
        crate::dlss::AUTO.set(false);
        DLSS.set(0);
        // Ray Reconstruction is Ultra's, for the path tracer's light: left on from it, Max with
        // nothing to denoise ran it at Quality, 11.75 of its 25.9 ms, under Ultra's 20 (3060
        // Laptop, w28; from a fresh start 0.65 and 91 fps, w39).
        DLSS_RR.set(false);
    }
    // Reflex's low latency on with DLSS, on every preset (Planner from Ronald, 11-25).
    if GPU_DLSS_MODES.get() != 0 {
        crate::dlss::REFLEX.set(1);
    }
    fantasy_caps(p, true);
    // With the Minecraft look on, what the preset traced and smoothed waits for it to go.
    crate::mc_look::after_preset();
}

/// One player's row a step on (`dir` 1) or back (-1); a row a preset sets makes the quality Custom.
fn step(i: usize, dir: i32) {
    step_row(&ROWS[i], dir);
    if i < PRESET_ROWS {
        QUALITY.set(4);
    }
}

/// One feature a step on or back: the quality becomes Custom.
/// It skips the steps that would change nothing (High's reflections are Max's) and goes round
/// like the other rows.
fn step_feature(i: usize, dir: i32) {
    let n = STEP_NAMES.len() as i32;
    let now = feature_now(i);
    let from = if now >= 0.0 {
        now as i32
    } else if dir > 0 {
        -1
    } else {
        n
    };
    if let Some(s) = (1..=n)
        .map(|k| (from + dir * k).rem_euclid(n) as usize)
        .find(|&s| !feature_at(i, s))
    {
        feature_set(i, s as f64);
    }
    QUALITY.set(4);
}

/// A row one value along, stopping at its ends (a wrap took the A22's view distance from 4 to 32,
/// which Android's low-memory killer ended, 12-04); keep the phone's original distance choices.
fn step_row(row: &Row, dir: i32) {
    let cap = match row.key {
        "view" => view_cap(),
        "lod" if on_phone() => 512.0,
        _ => f64::INFINITY,
    };
    let values: Vec<f64> = row.values.iter().copied().filter(|&v| v <= cap).collect();
    let Some(&last) = values.last() else {
        return;
    };
    let now = (row.get)();
    let at = values
        .iter()
        .position(|&v| (v - now).abs() < 1e-3)
        .unwrap_or_else(|| {
            values
                .iter()
                .position(|&v| v > now)
                .unwrap_or(values.len() - 1)
        });
    let next = (at as i32 + dir).clamp(0, values.len() as i32 - 1) as usize;
    (row.set)(values[next].min(last));
}

// ---------------------------------------------------------------- fantasy

/// The Fantasy screen (Research round 17, "the option to turn on off parts"): a master that sets
/// the taste rows (Off, Subtle the default, Storybook; Custom once a row is changed), and the
/// rows. The quality presets touch only what costs (`fantasy_caps`). The pack reads the look
/// rows through its options (Lighting's `look.rs`); fireflies, motes and sky events are the base
/// mod's own.
pub static SHADER_SCREEN: Menu = Menu::named("video_shader");
/// 0 off, 1 subtle, 2 storybook, 3 custom.
pub static FANTASY: Config<i32> = Config::named("fantasy");
pub static FX_FIREFLIES: Config<i32> = Config::named("fx_fireflies");
/// Leaves, petals, pollen, spindrift and sand in the wind (`wind_life.rs`): 0 off, 1 few, 2 many,
/// 3 ultra (`vitals::wind_life::DENSITY`).
pub static FX_WIND_LIFE: Config<i32> = Config::named("fx_wind_life");
pub static FX_MOTES: Config<i32> = Config::named("fx_motes");
pub static LOOK_STORYBOOK: Config<f32> = Config::named("look_storybook");
pub static FX_NIGHT_SKY: Config<i32> = Config::named("fx_night_sky");
pub static FX_SHOOTING_STARS: Config<i32> = Config::named("fx_shooting_stars");
/// The moon's size as a factor (the pack scales it in `sky.wgsl`).
pub static MOON_SIZE: Config<f32> = Config::named("moon_size");
pub static FX_GLOW: Config<f32> = Config::named("fx_glow");
pub static FX_BIOME_AIR: Config<f32> = Config::named("fx_biome_air");
/// 0 off, 1 looks only (no gameplay), 2 on.
pub static FX_SKY_EVENTS: Config<i32> = Config::named("fx_sky_events");
pub static FX_SPARKLE: Config<i32> = Config::named("fx_sparkle");
/// Living fire (Ronald, 12-03: "Torches and flames should look like real fire and actually
/// flicker"): how strongly flames move and their light flickers, 0..2, 1 as made. The pack's
/// `flame_flicker` (`look.wgsl`), the torches' flame (`shaders/block/flame.wgsl`) and the lamps'
/// light in every path read it; the look is on by default, so the row sets strength only.
pub static FX_FIRE: Config<f32> = Config::named("fx_fire");
/// Dark rooms (Ronald, 12-04, after the campfire films: "Yes, dark rooms"): under cover (a room, a
/// cave: little sky light at the eye) the eye's exposure never brightens the view, so a fire or a
/// torch lights its pool and the rest stays dark; under the open sky, by day and by night, as
/// before. 0 off (the old lift, up to 2x), 1 on (as made). The pack's `auto_exposure` (`post.wgsl`).
pub static LOOK_DARK_ROOMS: Config<f32> = Config::named("look_dark_rooms");
/// Dark nights (Ronald, 12-04: "fairly dark in the night ... you got to walk around with like a torch
/// ... but if it's a moon night, then it can be lighter"): under the open sky at night the eye lifts
/// the view as little as in a room by how little moon there is (a new moon all, a full moon none), so
/// a torch or a campfire lights its pool and the land past it stays dark. 0 off, 1 on (default since Ronald saw the A/B: "Yes, default"). The pack's
/// `dark_room_cover` (`look.wgsl`).
pub static LOOK_DARK_NIGHTS: Config<f32> = Config::named("look_dark_nights");
/// The sky's clouds: blocky (off) or soft volumetric ones (Lighting's; Ronald: "Both, a setting",
/// blocky by default). The engine's, at once, no restart.
static SOFT_CLOUDS: Config<bool> = Config::named("core:soft_clouds");
/// The engine's coverage-keeping cutout mips (0 off, 1 plants, 2 leaves too), read as textures load.
static ALPHA_COVERAGE: Config<i32> = Config::named("core:alpha_coverage");
/// Fast leaves (the engine's `core:fast_leaves`): leaf cubes drawn opaque, their holes filled with
/// the leaves' own dark colour, as Minecraft's and Luanti's Fast leaves. On the Phone preset only:
/// a `discard` turns off a Mali's early depth test and hidden-surface removal for the whole draw
/// (research mali-g52-phone-perf, 12-04). The world is meshed again at once on a change.
static FAST_LEAVES: Config<bool> = Config::named("core:fast_leaves");

const FANTASY_NAMES: [&str; 3] = ["off", "subtle", "storybook"];

fn percent(v: f64) -> (String, i64) {
    ("percent".into(), (v * 100.0).round() as i64)
}

const FANTASY_ROWS: [Row; 15] = [
    Row {
        key: "fireflies",
        values: &[0.0, 1.0, 2.0],
        get: || FX_FIREFLIES.get() as f64,
        set: |v| FX_FIREFLIES.set(v as i32),
        shown: |v| word(["off", "few", "many"][(v as usize).min(2)]),
    },
    Row { key: "motes", values: &[0.0, 1.0], get: || FX_MOTES.get() as f64, set: |v| FX_MOTES.set(v as i32), shown: off_on },
    Row {
        key: "wind_life",
        values: &[0.0, 1.0, 2.0, 3.0],
        get: || FX_WIND_LIFE.get() as f64,
        set: |v| FX_WIND_LIFE.set(v as i32),
        shown: |v| word(["off", "few", "many", "ultra"][(v as usize).min(3)]),
    },
    Row {
        key: "storybook",
        values: &[0.0, 0.2, 0.4, 0.6, 0.8, 1.0],
        get: || LOOK_STORYBOOK.get() as f64,
        set: |v| LOOK_STORYBOOK.set(v as f32),
        shown: percent,
    },
    Row {
        key: "night_sky",
        values: &[0.0, 1.0, 2.0],
        get: || FX_NIGHT_SKY.get() as f64,
        set: |v| FX_NIGHT_SKY.set(v as i32),
        shown: |v| word(["off", "subtle", "vivid"][(v as usize).min(2)]),
    },
    Row {
        key: "shooting_stars",
        values: &[0.0, 1.0],
        get: || FX_SHOOTING_STARS.get() as f64,
        set: |v| FX_SHOOTING_STARS.set(v as i32),
        shown: off_on,
    },
    Row {
        key: "moon_size",
        values: &[1.0, 1.5, 2.0],
        get: || MOON_SIZE.get() as f64,
        set: |v| MOON_SIZE.set(v as f32),
        shown: |v| {
            word(if v >= 1.75 {
                "moon_2"
            } else if v >= 1.25 {
                "moon_15"
            } else {
                "moon_1"
            })
        },
    },
    Row { key: "glow", values: &[0.0, 0.5, 1.0, 1.25, 1.5], get: || FX_GLOW.get() as f64, set: |v| FX_GLOW.set(v as f32), shown: percent },
    Row {
        key: "biome_air",
        values: &[0.0, 0.3, 0.6, 0.8, 1.0],
        get: || FX_BIOME_AIR.get() as f64,
        set: |v| FX_BIOME_AIR.set(v as f32),
        shown: percent,
    },
    Row {
        key: "sky_events",
        values: &[0.0, 1.0, 2.0],
        get: || FX_SKY_EVENTS.get() as f64,
        set: |v| FX_SKY_EVENTS.set(v as i32),
        shown: |v| word(["off", "looks_only", "on"][(v as usize).min(2)]),
    },
    Row { key: "sparkle", values: &[0.0, 1.0], get: || FX_SPARKLE.get() as f64, set: |v| FX_SPARKLE.set(v as i32), shown: off_on },
    Row {
        key: "clouds",
        values: &[0.0, 1.0],
        get: || SOFT_CLOUDS.get() as u8 as f64,
        set: |v| SOFT_CLOUDS.set(v > 0.0),
        shown: |v| word(if v > 0.0 { "clouds_soft" } else { "blocky" }),
    },
    // Past `FANTASY_PRESETS`' columns: the master leaves it as it is (real fire, not a fantasy).
    Row { key: "fire", values: &[0.0, 0.5, 1.0, 1.5, 2.0], get: || FX_FIRE.get() as f64, set: |v| FX_FIRE.set(v as f32), shown: percent },
    Row {
        key: "dark_rooms",
        values: &[0.0, 1.0],
        get: || LOOK_DARK_ROOMS.get() as f64,
        set: |v| LOOK_DARK_ROOMS.set(v as f32),
        shown: off_on,
    },
    Row {
        key: "dark_nights",
        values: &[0.0, 1.0],
        get: || LOOK_DARK_NIGHTS.get() as f64,
        set: |v| LOOK_DARK_NIGHTS.set(v as f32),
        shown: off_on,
    },
];

/// What the master sets, Off, Subtle and Storybook, per row (in `FANTASY_ROWS` order); NaN leaves
/// a row as it is: sky events carry gameplay (Ronald: "Gameplay too"), so a look's master
/// doesn't take them away. Then bloom: soft, soft, dreamy.
const FANTASY_PRESETS: [[f64; 11]; 3] = [
    // fireflies motes storybook night shooting moon glow  air  events    sparkle clouds
    [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, f64::NAN, 0.0, 0.0],
    [1.0, 1.0, 0.4, 1.0, 1.0, 1.0, 1.0, 0.6, f64::NAN, 1.0, 0.0],
    [2.0, 1.0, 1.0, 2.0, 1.0, 1.5, 1.5, 1.0, f64::NAN, 1.0, 1.0],
];
const FANTASY_BLOOM: [i32; 3] = [1, 1, 2];

fn off_on(v: f64) -> (String, i64) {
    word(if v > 0.0 { "on" } else { "off" })
}

/// Sets the fantasy rows to master `f` (0 off .. 2 storybook), within what the quality allows.
fn apply_fantasy(f: usize) {
    for (row, &v) in FANTASY_ROWS.iter().zip(FANTASY_PRESETS[f].iter()) {
        if !v.is_nan() {
            (row.set)(v);
        }
    }
    FX_BLOOM.set(FANTASY_BLOOM[f]);
    FANTASY.set(f as i32);
    if let Ok(q) = usize::try_from(QUALITY.get()) {
        fantasy_caps(q, false);
    }
}

/// What quality preset `q` allows of the rows that cost (Research round 17's table): Low few
/// fireflies, no motes, a subtle night sky, no sparkle, soft bloom; Medium soft bloom. Soft clouds
/// cost no more than blocky (Lighting, on the PC and the Mac), so they follow the master alone. With
/// `bloom_up`, High, Max and Ultra take the master's bloom (a quality preset just chosen).
fn fantasy_caps(q: usize, bloom_up: bool) {
    // Phone: as Low, its bloom as Medium's.
    if q == PHONE {
        FX_FIREFLIES.set(FX_FIREFLIES.get().min(1));
        FX_MOTES.set(0);
        FX_NIGHT_SKY.set(FX_NIGHT_SKY.get().min(1));
        FX_SPARKLE.set(0);
        FX_BLOOM.set(FX_BLOOM.get().min(1));
    } else if q == 0 {
        FX_FIREFLIES.set(FX_FIREFLIES.get().min(1));
        FX_WIND_LIFE.set(FX_WIND_LIFE.get().min(1));
        FX_MOTES.set(0);
        FX_NIGHT_SKY.set(FX_NIGHT_SKY.get().min(1));
        FX_SPARKLE.set(0);
        // Soft, never off: the look is always on (Ronald 11-24).
        FX_BLOOM.set(1);
    } else if q == 1 {
        FX_BLOOM.set(FX_BLOOM.get().min(1));
    } else if bloom_up
        && (q <= 3 || q == ULTRA)
        && let Some(&b) = FANTASY_BLOOM.get(FANTASY.get() as usize)
    {
        FX_BLOOM.set(b);
    }
}

/// A row's line on a settings screen: its name, ‹ value ›, and what it does (or that it waits
/// for a restart).
/// Runs `f`, and builds the screen again when it moved the quality (a preset chosen, a row making
/// it Custom): a mod's screen is built once, and the presets' buttons show which one is on.
fn quality_changing(c: &ClientView, f: impl FnOnce()) {
    let was = QUALITY.get();
    f();
    if QUALITY.get() != was {
        c.client().rebuild_screen();
    }
}

/// The presets the Quality row steps through, in order: Phone on a phone, Low to Max, Ultra.
fn preset_list() -> Vec<usize> {
    let mut list = Vec::new();
    if on_phone() {
        list.push(PHONE);
    }
    list.extend(0..PRESET_NAMES.len());
    list.push(ULTRA);
    list
}

/// The Quality row's arrows: the next preset, stopping at the ends; from Custom the lowest or the
/// highest.
fn step_preset(dir: i32) {
    let list = preset_list();
    let q = QUALITY.get();
    let next = match list.iter().position(|&p| p as i32 == q) {
        Some(at) => list[(at as i32 + dir).clamp(0, list.len() as i32 - 1) as usize],
        None if dir > 0 => list[0],
        None => list[list.len() - 1],
    };
    apply(next);
}

/// The Fantasy row's arrows: Off, Subtle, Storybook, stopping at the ends; from Custom the nearest end.
fn step_fantasy_master(dir: i32) {
    let last = FANTASY_NAMES.len() as i32 - 1;
    let f = FANTASY.get();
    let next = if (0..=last).contains(&f) {
        (f + dir).clamp(0, last)
    } else if dir > 0 {
        0
    } else {
        last
    };
    apply_fantasy(next as usize);
}

fn row_ui(ui: &mut Ui, t: f32, rows: &'static [Row], i: usize, step: fn(usize, i32)) {
    let row = &rows[i];
    crate::settings_ui::row(
        ui,
        t,
        &format!("video.base.{}", row.key),
        &format!("video.base.{}.what", row.key),
        move |_, out| {
            let (k, n) = (rows[i].shown)((rows[i].get)());
            if k.is_empty() {
                out.set("video.base.value.number", &[Arg::Int(n)]);
            } else {
                out.set(&format!("video.base.value.{k}"), &[Arg::Int(n)]);
            }
        },
        move |c| quality_changing(c, || step(i, -1)),
        move |c| quality_changing(c, || step(i, 1)),
        // What its value costs here (`video_costs`); "after a restart" while it waits for one.
        |ui| crate::video_costs::cost_cell(ui, t, row.key, row.get, row_note),
    );
}

/// Every part the features set, and the parts no feature steps, each a row of its own on the
/// Developer screen (`DEV_SCREEN`), where a developer moves one alone (the quality becomes Custom).
/// Players see the features' rows instead (Ronald, 11-24: the tuning "is more for developer
/// things"). Traced shadows, reflections and the path tracer's denoiser only where the GPU traces
/// rays (`traced`).
/// The Graphics page's detail rows (new-settings, 12-05): the engine's own, with the pack on or off.
const DETAIL_ROWS: [&str; 5] = ["entity_distance", "particles", "weather_density", "mip_levels", "anisotropy"];

const PARTS: [Row; 61] = [
    Row {
        key: "shadows",
        values: &[0.0, 1.0, 2.0],
        get: || SHADOWS.get() as f64,
        set: |v| SHADOWS.set(v as i32),
        shown: |v| word(["off", "near", "near_far"][v as usize % 3]),
    },
    Row { key: "shadow_size", values: &[1024.0, 2048.0, 4096.0], get: shadow_size, set: |v| SHADOW_SIZE_NEXT.set(v as i32), shown: number },
    // How far the sun's shadows reach before the sky light's mask takes over (Look, 11-24).
    Row {
        key: "shadow_reach",
        values: &[32.0, 64.0, 96.0, 128.0, 192.0, 256.0],
        get: || crate::look::LOOK_SHADOW_REACH.get() as f64,
        set: |v| crate::look::LOOK_SHADOW_REACH.set(v as f32),
        shown: |v| ("blocks".into(), v as i64),
    },
    Row { key: "contact", values: &[0.0, 1.0, 2.0], get: || FX_CONTACT.get() as f64, set: |v| FX_CONTACT.set(v as i32), shown: off_low_on },
    // The near shadow map bent toward the player (Bliss's): sharper shadows at the feet, 128 blocks.
    Row {
        key: "shadow_warp",
        values: &[0.0, 1.0],
        get: || SHADOW_WARP.get() as f64,
        set: |v| SHADOW_WARP.set(v as i32),
        shown: |v| word(["off", "on"][(v as usize).min(1)]),
    },
    Row {
        key: "rt_shadows",
        // Ultra: soft edges from more rays a pixel (with TAA), about three times the cost.
        values: &[0.0, 1.0, 2.0],
        get: || RT_SHADOWS.get() as f64,
        set: |v| RT_SHADOWS.set(v as i32),
        shown: |v| word(["off", "on", "ultra"][(v as usize).min(2)]),
    },
    Row { key: "reflect", values: &[0.0, 1.0, 2.0], get: || FX_REFLECT.get() as f64, set: |v| FX_REFLECT.set(v as i32), shown: off_low_on },
    // Reflections traced on water, glass, polished stone and metal, in place of the screen's.
    Row {
        key: "rt_reflections",
        values: &[0.0, 1.0],
        get: || RT_REFLECTIONS.get() as u8 as f64,
        set: |v| RT_REFLECTIONS.set(v > 0.0),
        shown: off_on,
    },
    // Path-traced lighting: the sun, the sky, a bounce and the lamps traced in place of the
    // lightmap's (opt-in, experimental: no preset turns it on).
    Row {
        key: "rt_path_traced",
        values: &[0.0, 1.0],
        get: || PATH_TRACED.get() as u8 as f64,
        set: |v| {
            PATH_TRACED.set(v > 0.0);
            rr_with_path_tracing();
        },
        shown: off_on,
    },
    Row { key: "volume", values: &[0.0, 1.0, 2.0], get: || FX_VOLUME.get() as f64, set: |v| FX_VOLUME.set(v as i32), shown: off_low_on },
    Row {
        key: "mist_volume",
        values: &[0.0, 1.0, 2.0],
        get: || FROXELS.get() as f64,
        set: |v| FROXELS.set(v as i32),
        shown: |v| word(["off", "on", "ultra"][(v as usize).min(2)]),
    },
    Row { key: "shafts", values: &[0.0, 1.0, 2.0], get: || FX_SHAFTS.get() as f64, set: |v| FX_SHAFTS.set(v as i32), shown: off_low_on },
    // Depth of field as Bliss's (Ronald's profile has it on): focused on the middle of the view.
    Row { key: "dof", values: &[0.0, 1.0, 2.0], get: || FX_DOF.get() as f64, set: |v| FX_DOF.set(v as i32), shown: off_low_on },
    // Its strength: the circle of confusion 25 % to 200 % of the lens's (12-05), 100 % as made.
    Row {
        key: "dof_strength",
        values: &[0.25, 0.5, 0.75, 1.0, 1.5, 2.0],
        get: || DOF_STRENGTH.get() as f64,
        set: |v| DOF_STRENGTH.set(v as f32),
        shown: percent,
    },
    Row {
        key: "focus_distance",
        values: &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0, 12.0, 16.0, 24.0, 40.0, 64.0, 128.0, 256.0],
        get: || FOCUS_DISTANCE.get() as f64,
        set: |v| FOCUS_DISTANCE.set(v as i32),
        shown: |v| if v == 0.0 { word("auto") } else { ("blocks".into(), v as i64) },
    },
    Row {
        key: "cinematic_bokeh",
        values: &[0.0, 1.0],
        get: || CINEMATIC_BOKEH.get() as u8 as f64,
        set: |v| CINEMATIC_BOKEH.set(v > 0.0),
        shown: off_on,
    },
    Row {
        key: "lamp_shadows",
        values: &[0.0, 1.0],
        get: || LAMP_SHADOWS.get() as u8 as f64,
        set: |v| LAMP_SHADOWS.set(v > 0.0),
        shown: off_on,
    },
    Row {
        key: "lamp_mist",
        values: &[0.0, 1.0],
        get: || LAMP_MIST.get() as u8 as f64,
        set: |v| LAMP_MIST.set(v > 0.0),
        shown: off_on,
    },
    // The lens rows (new-settings, 12-05): off unless the player turns them on.
    Row {
        key: "motion_blur",
        values: &[0.0, 1.0, 2.0],
        get: || FX_MOTION_BLUR.get() as f64,
        set: |v| FX_MOTION_BLUR.set(v as i32),
        shown: off_low_on,
    },
    Row {
        key: "chromatic",
        values: &[0.0, 1.0, 2.0],
        get: || FX_CHROMATIC.get() as f64,
        set: |v| FX_CHROMATIC.set(v as i32),
        shown: off_low_on,
    },
    Row {
        key: "vignette",
        values: &[0.0, 1.0, 2.0],
        get: || FX_VIGNETTE.get() as f64,
        set: |v| FX_VIGNETTE.set(v as i32),
        shown: off_low_on,
    },
    Row {
        key: "film_grain",
        values: &[0.0, 1.0, 2.0],
        get: || FX_FILM_GRAIN.get() as f64,
        set: |v| FX_FILM_GRAIN.set(v as i32),
        shown: off_low_on,
    },
    // The fog and haze, 25 % to 200 % of the look's (new-settings, 12-05): 100 % as made.
    Row {
        key: "fog_strength",
        values: &[0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0],
        get: || FOG_STRENGTH.get() as f64,
        set: |v| FOG_STRENGTH.set(v as f32),
        shown: percent,
    },
    // The far shade from the sky in the gaps between far crowns and at the foot of far steps
    // (Look, 11-06: Bliss's shading with distance, our own code).
    Row { key: "far_ao", values: &[0.0, 1.0, 2.0], get: || FX_FAR_AO.get() as f64, set: |v| FX_FAR_AO.set(v as i32), shown: off_low_on },
    Row {
        key: "bloom",
        // Soft, or dreamy (Storybook's): halos and bloomy fog (Research round 17).
        values: &[0.0, 1.0, 2.0],
        get: || FX_BLOOM.get() as f64,
        set: |v| FX_BLOOM.set(v as i32),
        shown: |v| word(["off", "soft", "dreamy"][(v as usize).min(2)]),
    },
    Row {
        key: "bloom_levels",
        values: &[0.0, 1.0, 2.0],
        get: || BLOOM_LEVELS.get() as f64,
        set: |v| BLOOM_LEVELS.set(v as i32),
        shown: |v| word(["off", "narrow", "wide"][(v as usize).min(2)]),
    },
    Row {
        key: "effect_detail",
        // The half-size parts on (1) or every effect at full size (0).
        values: &[1.0, 0.0],
        get: || POST_LOW.get() as u8 as f64,
        set: |v| POST_LOW.set(v > 0.0),
        shown: |v| word(if v > 0.0 { "half" } else { "full" }),
    },
    Row {
        key: "cloud_res",
        values: &[2.0, 1.0],
        get: || CLOUD_RES.get() as f64,
        set: |v| CLOUD_RES.set(v as i32),
        shown: |v| word(if v > 1.0 { "half" } else { "full" }),
    },
    Row {
        key: "fog_res",
        values: &[2.0, 1.0],
        get: || FOG_RES.get() as f64,
        set: |v| FOG_RES.set(v as i32),
        shown: |v| word(if v > 1.0 { "half" } else { "full" }),
    },
    Row {
        key: "bloomy_fog_res",
        values: &[2.0, 1.0],
        get: || BLOOMY_FOG_RES.get() as f64,
        set: |v| BLOOMY_FOG_RES.set(v as f32),
        shown: |v| word(if v > 1.0 { "fast" } else { "full" }),
    },
    Row { key: "hdr", values: &[0.0, 1.0], get: || HDR_WORLD.get() as u8 as f64, set: |v| HDR_WORLD.set(v > 0.0), shown: off_on },
    Row {
        key: "cloud_shadows",
        values: &[0.0, 1.0],
        get: || CLOUD_SHADOWS.get() as u8 as f64,
        set: |v| CLOUD_SHADOWS.set(v > 0.0),
        shown: off_on,
    },
    // The mist's banks walked per pixel on the ground the engine maps (stage 2, 11-24): on as made
    // and in every preset (the look always on, Ronald 11-24).
    // The screen's reflections on rain-wet ground (Bliss's rain, 11-26): on as made and in every
    // preset; its cost shows only in the rain (the reflect pass traces the wet pixels too).
    Row {
        key: "wet_mirror",
        values: &[0.0, 1.0],
        get: || (crate::look::LOOK_RAIN_MIRROR.get() > 0.5) as u8 as f64,
        set: |v| crate::look::LOOK_RAIN_MIRROR.set(if v > 0.0 { 1.0 } else { 0.0 }),
        shown: off_on,
    },
    Row {
        key: "mist_banks",
        values: &[0.0, 1.0],
        get: || (crate::look::LOOK_MIST_DOMES.get() > 0.5) as u8 as f64,
        set: |v| crate::look::LOOK_MIST_DOMES.set(if v > 0.0 { 1.0 } else { 0.0 }),
        shown: off_on,
    },
    Row {
        key: "leaf_holes",
        values: &[0.0, 1.0],
        get: || (crate::look::LOOK_LEAF_HOLES.get() > 0.5) as u8 as f64,
        set: |v| crate::look::LOOK_LEAF_HOLES.set(if v > 0.0 { 1.0 } else { 0.0 }),
        shown: off_on,
    },
    // The light through leaves (Trees, 11-06): off by default and in no preset for now (Planner:
    // a later call), as Ronald's Bliss has none.
    Row {
        key: "leaf_light",
        values: &[0.0, 1.0],
        get: || (crate::look::LOOK_LEAF_LIGHT.get() > 0.5) as u8 as f64,
        set: |v| crate::look::LOOK_LEAF_LIGHT.set(if v > 0.0 { 1.0 } else { 0.0 }),
        shown: off_on,
    },
    Row {
        key: "radiance_cascades",
        values: &[0.0, 1.0],
        get: || RADIANCE_CASCADES.get() as u8 as f64,
        set: |v| RADIANCE_CASCADES.set(v > 0.0),
        shown: off_on,
    },
    Row {
        key: "radiance_distance",
        values: &[9.0, 13.0, 17.0, 21.0, 25.0, 29.0, 33.0],
        get: || RADIANCE_DISTANCE.get() as f64,
        set: |v| RADIANCE_DISTANCE.set(v as i32),
        shown: number,
    },
    // Material maps (`look.rs` MAT_*): normal maps with their AO, the specular map's shine, and
    // parallax occlusion off, low, high or ultra.
    Row {
        key: "mat_normals",
        values: &[0.0, 1.0],
        get: || (crate::look::MAT_NORMALS.get() > 0.5) as u8 as f64,
        set: |v| crate::look::MAT_NORMALS.set(if v > 0.0 { 1.0 } else { 0.0 }),
        shown: off_on,
    },
    Row {
        key: "mat_specular",
        values: &[0.0, 1.0],
        get: || (crate::look::MAT_SPECULAR.get() > 0.5) as u8 as f64,
        set: |v| crate::look::MAT_SPECULAR.set(if v > 0.0 { 1.0 } else { 0.0 }),
        shown: off_on,
    },
    Row {
        key: "mat_pom",
        values: &[0.0, 1.0, 2.0, 3.0],
        get: || crate::look::MAT_POM.get().round() as f64,
        set: |v| crate::look::MAT_POM.set(v as f32),
        shown: |v| word(["off", "low", "high", "ultra"][(v as usize).min(3)]),
    },
    // Parallax texel by texel, its walls with their own normals (the pixel art's look): never, where
    // a texture's height is drawn in steps (auto), or always.
    Row {
        key: "mat_pom_sharp",
        values: &[0.0, 1.0, 2.0],
        get: || crate::look::MAT_POM_SHARP.get().round() as f64,
        set: |v| crate::look::MAT_POM_SHARP.set(v as f32),
        shown: |v| word(["off", "auto", "on"][(v as usize).min(2)]),
    },
    // The textures' own subsurface (LabPBR `_s` blue over 64): light through leaves and ice.
    Row {
        key: "mat_sss",
        values: &[0.0, 1.0],
        get: || (crate::look::MAT_SSS.get() > 0.5) as u8 as f64,
        set: |v| crate::look::MAT_SSS.set(if v > 0.0 { 1.0 } else { 0.0 }),
        shown: off_on,
    },
    // Cutout textures' small mips keep their full size's coverage (`core:alpha_coverage`, the
    // engine's `assets::coverage_mips`): far vines, flowers and grass stay whole instead of breaking
    // into dots; leaves too at All. The textures load again on a change (`register`).
    Row {
        key: "alpha_coverage",
        values: &[0.0, 1.0, 2.0],
        get: || ALPHA_COVERAGE.get() as f64,
        set: |v| ALPHA_COVERAGE.set(v as i32),
        shown: |v| word(["off", "plants", "all"][(v as usize).min(2)]),
    },
    // 2/3/4, what the engine takes (`core:lod_detail` 1-4 since 35cea102a): 8 and 12 were clamped
    // to 4 and did nothing. Finer was tried (fardetail, fdt2 12-03, lod_hv7imp at view 16): 6 and 8
    // don't fit the far tiles' memory, the floor stays at 1 and 2 and the land ends coarser than at 4.
    Row { key: "far_detail", values: &[2.0, 3.0, 4.0], get: || LOD_DETAIL.get() as f64, set: |v| LOD_DETAIL.set(v as i32), shown: number },
    // The ring past the cubes drawn at 1-block cells (lod-block-ring, 12-03): crowns just past the
    // cubes as fine as the cubes', not 2-4-block boxes.
    Row {
        key: "far_block_ring",
        values: &[0.0, 32.0, 64.0, 96.0],
        get: || LOD_BLOCK_RING.get() as f64,
        set: |v| LOD_BLOCK_RING.set(v as i32),
        shown: |v| if v == 0.0 { word("off") } else { ("blocks".into(), v as i64) },
    },
    // How far other entities and animals are drawn (`core:entity_distance`; 160 before 12-05).
    Row {
        key: "entity_distance",
        values: &[32.0, 64.0, 96.0, 128.0, 160.0, 256.0],
        get: || ENTITY_DISTANCE.get() as f64,
        set: |v| ENTITY_DISTANCE.set(v as i32),
        shown: |v| ("blocks".into(), v as i64),
    },
    // The share of each particle burst spawned (`core:particles`).
    Row {
        key: "particles",
        values: &[0.25, 0.5, 1.0],
        get: || PARTICLES.get(),
        set: |v| PARTICLES.set(v),
        shown: |v| {
            word(if v >= 1.0 {
                "all"
            } else if v >= 0.5 {
                "decreased"
            } else {
                "minimal"
            })
        },
    },
    // The share of rain and snow drawn (`core:weather_density`); Max is all of it, as before.
    Row {
        key: "weather_density",
        values: &[0.25, 0.5, 0.75, 1.0],
        get: || WEATHER_DENSITY.get(),
        set: |v| WEATHER_DENSITY.set(v),
        shown: |v| word(["low", "medium", "high", "max"][((v * 4.0).round() as usize).clamp(1, 4) - 1]),
    },
    // Block textures' mip levels (`core:mip_levels`; 5 all, as before). The textures load again.
    Row {
        key: "mip_levels",
        values: &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0],
        get: || MIP_LEVELS.get() as f64,
        set: |v| MIP_LEVELS.set(v as i32),
        shown: |v| match v as i32 {
            0 => word("off"),
            5 => word("all"),
            n => ("number".into(), n as i64),
        },
    },
    // Anisotropic filtering (`core:anisotropy`; 8x before 12-05), at the next start.
    Row {
        key: "anisotropy",
        values: &[1.0, 2.0, 4.0, 8.0, 16.0],
        get: || ANISOTROPY.get() as f64,
        set: |v| ANISOTROPY.set(v as i32),
        shown: |v| if v <= 1.0 { word("off") } else { ("times".into(), v as i64) },
    },
    Row {
        key: "shadow_far",
        values: &[0.0, 400.0, 1000.0, 2000.0, 2400.0],
        get: || SHADOW_FAR.get() as f64,
        set: |v| SHADOW_FAR.set(v as i32),
        shown: |v| if v == 0.0 { word("auto") } else { ("blocks".into(), v as i64) },
    },
    Row {
        key: "far_tree_shadows",
        values: &[0.0, 1.0],
        get: || SHADOW_FAR_TREES.get() as u8 as f64,
        set: |v| SHADOW_FAR_TREES.set(v > 0.0),
        shown: off_on,
    },
    Row {
        key: "pt_denoiser",
        // Off shows the path tracer's raw light (checks only).
        values: &[0.0, 1.0],
        get: || PT_DENOISER.get() as f64,
        set: |v| PT_DENOISER.set(v as i32),
        shown: |v| word(if v > 0.0 { "pt_denoiser_svgf" } else { "pt_denoiser_raw" }),
    },
    // The traced shaders compiled behind at start while tracing is off, so switching it on later
    // takes a second, not minutes. CPU at start, no frame time (the table's 0).
    Row { key: "rt_prewarm", values: &[0.0, 1.0], get: || RT_PREWARM.get() as u8 as f64, set: |v| RT_PREWARM.set(v > 0.0), shown: off_on },
    // The lamps' own light under path tracing (stage 2 of the Remix match), by strength; off the
    // lightmap's block light, shadowed.
    Row {
        key: "pt_emissive",
        values: &[0.0, 1.0, 2.0, 4.0],
        get: || PT_EMISSIVE.get() as f64,
        set: |v| PT_EMISSIVE.set(v as f32),
        shown: |v| if v > 0.0 { number(v) } else { word("off") },
    },
    // The lamps' light off the walls (one more shadow ray a pixel).
    Row {
        key: "pt_bounce_lights",
        values: &[0.0, 1.0],
        get: || PT_BOUNCE_LIGHTS.get() as u8 as f64,
        set: |v| PT_BOUNCE_LIGHTS.set(v > 0.0),
        shown: off_on,
    },
    // The lamps' draws reused (ReSTIR): less noise with many lamps for the same rays.
    Row { key: "pt_restir", values: &[0.0, 1.0], get: || PT_RESTIR.get() as u8 as f64, set: |v| PT_RESTIR.set(v > 0.0), shown: off_on },
    // Light past one bounce for what the eye doesn't see: the room fills with bounced light.
    // (Few: from one pixel in 16 a frame; many: one in 4, the Max and Ultra presets.)
    Row {
        key: "pt_cache_fill",
        values: &[0.0, 1.0, 2.0],
        get: || PT_CACHE_FILL.get() as f64,
        set: |v| PT_CACHE_FILL.set(v as i32),
        shown: |v| word(["off", "few", "many"][(v as usize).min(2)]),
    },
    // A cap on one bounce's light (`base:look_pt_firefly`, option 117): low (16 times the pixel's
    // own light), medium (8) or high (4); off as made. Rare bright bounces the denoiser keeps as
    // white specks go (remix-gap's grain).
    Row {
        key: "pt_firefly",
        values: &[0.0, 16.0, 8.0, 4.0],
        get: || crate::look::LOOK_PT_FIREFLY.get() as f64,
        set: |v| crate::look::LOOK_PT_FIREFLY.set(v as f32),
        shown: |v| {
            word(if v <= 0.0 {
                "off"
            } else if v >= 16.0 {
                "low"
            } else if v >= 8.0 {
                "medium"
            } else {
                "high"
            })
        },
    },
    // The material maps at the path tracer's bounce and reflection hits (`base:mat_pt_maps`): a
    // bumpy wall in a mirror or lighting the floor keeps its bumps.
    Row {
        key: "pt_mat_maps",
        values: &[0.0, 1.0],
        get: || (crate::look::MAT_PT_MAPS.get() > 0.5) as u8 as f64,
        set: |v| crate::look::MAT_PT_MAPS.set(if v > 0.0 { 1.0 } else { 0.0 }),
        shown: off_on,
    },
];

/// A part only a GPU that traces rays shows (traced shadows, reflections, the path tracer's denoiser).
fn traced(key: &str) -> bool {
    key.starts_with("rt_") || key.starts_with("pt_")
}

/// Whether measuring may step traced row `key` (None: not a traced row). Only on an RTX card
/// (`rtx`), and only while what the row needs already runs, so its shaders are compiled and in use:
/// the traced scene for traced shadows and reflections, path tracing for its own row and the path
/// tracer's parts. Turning the traced scene on from measuring compiled the traced and path-traced
/// pipelines cold on the main thread (3060 laptop lc5, 11-29: no frames for 380 s, 17.5 GB).
pub(crate) fn traced_measurable(key: &str) -> Option<bool> {
    if !traced(key) {
        return None;
    }
    let scene = RT_SHADOWS.get() > 0 || RT_REFLECTIONS.get() || PATH_TRACED.get();
    Some(
        rtx()
            && match key {
                "rt_shadows" | "rt_reflections" => scene,
                _ => PATH_TRACED.get(),
            },
    )
}

/// A part a step on, on the Developer screen: the quality becomes Custom. Not a traced part: no
/// preset sets one (opt-in, `feature_parts`), so switching it on keeps the preset (Manager 12-03:
/// Ultra then traced shadows on read Custom).
fn step_part(i: usize, dir: i32) {
    step_row(&PARTS[i], dir);
    if !PARTS[i].key.starts_with("rt_") && !matches!(PARTS[i].key, "radiance_cascades" | "radiance_distance") {
        QUALITY.set(4);
    }
}

/// The Developer screen (`developer.rs`): the parts' rows, then the look's tuning knobs.
pub static DEV_SCREEN: Menu = Menu::named("video_developer");

/// The Graphics screens' tabs, always in this order (`settings_ui::settings_window` presses the open one
/// where it stands).
pub(crate) fn tabs() -> Vec<crate::window::Tab> {
    let mut tabs: Vec<crate::window::Tab> = vec![
        ("video.base.title", |c| {
            c.client().menu_open(&SCREEN);
        }),
        ("video.base.shader.title", |c| {
            c.client().menu_open(&SHADER_SCREEN);
        }),
    ];
    if crate::dlss::available() {
        tabs.push(("video.base.dlss.title", |c| {
            c.client().menu_open(&crate::dlss::SCREEN);
        }));
    }
    if crate::developer::MENU.get() {
        tabs.push(("video.base.developer.title", |c| {
            c.client().menu_open(&DEV_SCREEN);
        }));
    }
    tabs
}

/// The engine's F3 lines and when each shows (`fps=always,cube=never`; a line not named shows
/// with F3).
static DEBUG_LINES: TextConfig = TextConfig::named("core:debug_lines");

/// Whether the frame counter shows without F3: the engine's fps line set to "always", here or on
/// its debug options screen (F3+F6), which this row follows.
fn fps_shown() -> bool {
    DEBUG_LINES
        .get()
        .split(',')
        .any(|e| e.trim() == "fps=always")
}

/// Shows the frame counter always (on) or with F3 (off), keeping every other line's choice.
fn set_fps_shown(on: bool) {
    let text = DEBUG_LINES.get();
    let mut parts: Vec<&str> = text
        .split(',')
        .map(str::trim)
        .filter(|e| !e.is_empty() && e.split_once('=').is_none_or(|(id, _)| id != "fps"))
        .collect();
    if on {
        parts.push("fps=always");
    }
    // In the engine's order (`hud::set_debug_line`), so the two writers agree.
    parts.sort_unstable();
    DEBUG_LINES.set(&parts.join(","));
}

/// Show FPS (Ronald, 12-03: "a fps ui setting to toggle on and off so it can show in game"): the
/// frame rate in the top right corner without F3. Off by default; costs nothing to speak of.
fn show_fps_row(ui: &mut Ui, t: f32) {
    crate::settings_ui::row(
        ui,
        t,
        "video.base.show_fps",
        "video.base.show_fps.what",
        |_, out| out.set(if fps_shown() { "video.base.value.on" } else { "video.base.value.off" }, &[]),
        |_| set_fps_shown(!fps_shown()),
        |_| set_fps_shown(!fps_shown()),
        |_| {},
    );
}

fn step_fantasy(i: usize, dir: i32) {
    step_row(&FANTASY_ROWS[i], dir);
    FANTASY.set(3);
}

/// Which defaults the saved settings have caught up with (`new_defaults`).
static DEFAULTS: Config<i32> = Config::named("video_defaults");

/// Saved settings take the new defaults once (the engine saves every setting, so a changed
/// default alone reaches no one who has played): on a preset, its values for the rows whose
/// defaults changed; on Custom, a row still at its old default takes the new one, a row the
/// player changed stays. 1: on a preset, its features' steps (11-05's contact shadows and light
/// shafts, since 11-24 the feature rows). 2: temporal
/// anti-aliasing on (11-06), from the camera alone on a phone, where it is still off. 3: fast
/// leaves on the Phone preset (12-05).
fn new_defaults() {
    if DEFAULTS.get() >= 3 || QUALITY.get() < 0 {
        return;
    }
    // A script's or benchmark's `--config` values are meant as given.
    if ["script", "test", "config"]
        .iter()
        .any(|o| weft_sdk::client::launch_option(o).is_some())
    {
        return;
    }
    if DEFAULTS.get() >= 2 {
        // 12-05: fast leaves on the Phone preset (`FAST_LEAVES`).
        if QUALITY.get() == PHONE as i32 {
            weft_sdk::info!("video: new defaults, fast leaves on the Phone preset");
            FAST_LEAVES.set(true);
        }
        DEFAULTS.set(3);
        return;
    }
    if DEFAULTS.get() >= 1 {
        // Ronald, 11-06: "Yes, on by default". Saved settings kept the old default (off); a player
        // who chose a mode keeps it. Applied at the next start (it is read there).
        if AA.get() == 0 {
            let aa = if on_phone() { 2 } else { 1 };
            weft_sdk::info!("video: new defaults, anti-aliasing 0 -> {aa}");
            AA.set(aa);
        }
        DEFAULTS.set(2);
        new_defaults();
        return;
    }
    // On a preset, its features' steps.
    if let Some(at) = usize::try_from(QUALITY.get()).ok().and_then(preset_step) {
        weft_sdk::info!("video: new defaults, every feature at {}", STEP_NAMES[at]);
        for f in 0..FEATURES.len() {
            feature_set(f, at as f64);
        }
    }
    DEFAULTS.set(1);
    // And the next step at once (`DEFAULTS` 2).
    new_defaults();
}

/// The rows a tab's measuring steps through (`video_costs`): those that apply at once and cost GPU
/// time. Not render scale, shadow detail, the HDR world or anti-aliasing (read at start), the view
/// and distant terrain (their land loads for long after), vsync and the frame cap (not costs), nor
/// the far shadows' reach (its map is drawn again only when the light moves) or the looks that cost
/// nothing (storybook, moon, glow, sky events).
/// What the Shader settings page measures: the effects' parts and the pack's fantasy rows.
fn shader_measured() -> Vec<crate::video_costs::Measured> {
    let mut rows = measured_rows(crate::video_costs::Tab::Video);
    rows.retain(|m| !["rt_shadows", "rt_reflections", "rt_path_traced"].contains(&m.key));
    rows.extend(measured_rows(crate::video_costs::Tab::Fantasy));
    rows
}

pub(crate) fn measured_rows(tab: crate::video_costs::Tab) -> Vec<crate::video_costs::Measured> {
    use crate::video_costs::{Measured, Tab};
    let pick = |rows: &'static [Row], keys: &[(&str, f32)]| -> Vec<Measured> {
        rows.iter()
            .filter_map(|r| {
                let settle = keys.iter().find(|k| k.0 == r.key)?.1;
                Some(Measured { key: r.key, values: r.values.to_vec(), get: r.get, set: r.set, settle })
            })
            .collect()
    };
    match tab {
        Tab::Video => {
            let mut keys = vec![
                ("shadows", 0.6),
                ("contact", 0.4),
                ("shadow_warp", 0.6),
                ("reflect", 0.4),
                ("volume", 0.4),
                ("mist_volume", 0.6),
                ("shafts", 0.4),
                ("far_ao", 0.4),
                ("far_block_ring", 0.6),
                ("entity_distance", 0.6),
                ("particles", 0.6),
                ("weather_density", 0.6),
                ("bloom_levels", 0.4),
                ("dof", 0.4),
                ("dof_strength", 0.6),
                // The lens rows and the fog's strength (new-settings, 12-05). Motion blur measured
                // standing still gathers nothing (its pass returns early); in flight it costs more.
                ("motion_blur", 0.4),
                ("chromatic", 0.4),
                ("vignette", 0.4),
                ("film_grain", 0.4),
                ("fog_strength", 0.6),
                ("effect_detail", 0.4),
                ("cloud_res", 0.6),
                ("fog_res", 0.4),
                ("bloomy_fog_res", 0.4),
            ];
            if GPU_RAY_QUERY.get() {
                // A new world shader each change, and its scene.
                keys.push(("rt_shadows", 2.0));
                keys.push(("rt_reflections", 2.0));
                keys.push(("rt_path_traced", 2.0));
            }
            let mut rows = measurable(pick(&PARTS, &keys));
            // Leaves, Fast or Fancy: the world is meshed again at each change.
            rows.extend(pick(&LEAVES_ROWS, &[("leaves", 1.5)]));
            rows
        }
        Tab::Extra => {
            let mut keys = vec![
                ("bloom", 0.4),
                ("cloud_shadows", 0.6),
                ("leaf_holes", 0.4),
                ("far_detail", 0.6),
                ("far_tree_shadows", 0.6),
                ("leaf_light", 0.4),
                ("wet_mirror", 0.4),
                ("mat_normals", 0.4),
                ("mat_specular", 0.4),
                ("mat_pom", 0.4),
                ("mat_sss", 0.4),
                ("mat_pom_sharp", 0.4),
            ];
            if GPU_RAY_QUERY.get() {
                keys.push(("pt_mat_maps", 0.6));
                keys.push(("pt_denoiser", 1.0));
                keys.push(("pt_emissive", 0.6));
                keys.push(("pt_bounce_lights", 0.6));
                keys.push(("pt_restir", 0.6));
                keys.push(("pt_cache_fill", 0.6));
                keys.push(("pt_firefly", 0.6));
            }
            measurable(pick(&PARTS, &keys))
        }
        Tab::Fantasy => pick(
            &FANTASY_ROWS,
            &[
                ("fireflies", 1.5),
                ("motes", 1.5),
                ("wind_life", 1.5),
                ("night_sky", 0.4),
                ("shooting_stars", 0.4),
                ("biome_air", 0.4),
                ("sparkle", 0.4),
                ("clouds", 1.0),
                ("fire", 0.4),
            ],
        ),
        Tab::Dlss => crate::dlss::measured_rows(),
    }
}

/// The rows measuring may step: traced rows only where `traced_measurable` (the others show "—").
fn measurable(rows: Vec<crate::video_costs::Measured>) -> Vec<crate::video_costs::Measured> {
    let (rows, skipped): (Vec<_>, Vec<_>) = rows
        .into_iter()
        .partition(|r| traced_measurable(r.key) != Some(false));
    // Said once a change (the menu asks for the rows every frame).
    static SAID: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    let keys = skipped.iter().map(|r| r.key).collect::<Vec<_>>().join(", ");
    let mut said = SAID.lock().unwrap();
    if *said != keys {
        if !keys.is_empty() {
            weft_sdk::info!("video costs: traced rows left out (RTX off or their shaders not in use): {keys}");
        }
        *said = keys;
    }
    rows
}

/// How many GPU ms a frame will take more (or less) once the changes waiting for a restart apply:
/// the HDR world and anti-aliasing by their costs, render scale by the pixels (an estimate).
fn after_restart(window: [u32; 2]) -> Option<f64> {
    use crate::video_costs::{Cost, cost};
    let ms = |c: Cost| match c {
        Cost::Measured(m) | Cost::Estimate(m) => m,
        Cost::None => 0.0,
    };
    let start = AT_START.get().copied()?;
    let mut d = 0.0;
    let mut any = false;
    if start.0 != HDR_WORLD.get() {
        d += ms(cost(window, "hdr", HDR_WORLD.get() as u8 as f64)) - ms(cost(window, "hdr", start.0 as u8 as f64));
        any = true;
    }
    if start.1 != AA.get() {
        d += ms(cost(window, "aa", AA.get() as f64)) - ms(cost(window, "aa", start.1 as f64));
        any = true;
    }
    for (key, was, now) in [("anisotropy", start.2, ANISOTROPY.get()), ("mip_levels", start.3, MIP_LEVELS.get())] {
        if was != now {
            d += ms(cost(window, key, now as f64)) - ms(cost(window, key, was as f64));
            any = true;
        }
    }
    if waiting("render_scale") {
        let now = RENDER_SCALE.get() as f64;
        let next = render_scale();
        let (now, next) = (if now > 0.0 { now } else { 1.0 }, if next > 0.0 { next } else { 1.0 });
        d += crate::video_costs::live_gpu() * ((next * next) / (now * now) - 1.0);
        any = true;
    }
    any.then_some(d)
}

pub fn register(r: &mut Registry) {
    crate::developer::register(r);
    // A preset by name, as the Quality row sets it, for a script or a curious player
    // (`/videopreset max`): the costs' sweeps and the presets' frame times start from one.
    r.client_command("videopreset", "<preset:word(phone,low,medium,high,max,ultra)>", |cmd| {
        let q = match cmd.text("preset").unwrap_or("") {
            "phone" => PHONE,
            "low" => 0,
            "medium" => 1,
            "high" => 2,
            "max" => 3,
            "ultra" => ULTRA,
            _ => return,
        };
        apply(q);
        cmd.reply("video.base.preset.set", &[Arg::Key(&format!("video.base.preset.{}", preset_name(q as i32).unwrap_or("custom")))]);
    })
    .permission(permission::EVERYONE);
    crate::developer::video(r.config(&QUALITY).int(-1, -1, 6));
    crate::developer::page(r.config(&PRESET_LAST).int(-1, -1, 6));
    crate::developer::video(r.config(&FX_REFLECT).int(2, 0, 2));
    // Low by default, as every look part (Ronald 11-24: on by default; 11-05 had contact shadows off).
    crate::developer::video(r.config(&FX_CONTACT).int(1, 0, 2));
    crate::developer::video(r.config(&FX_FAR_AO).int(1, 0, 2));
    // Cheap (Tester 2's PC bench, 11-04: +0.04 ms of effects at 1280x720): low until a preset
    // says otherwise; off on the Low preset until the Mac's Retina numbers are in.
    crate::developer::video(r.config(&FX_VOLUME).int(1, 0, 2));
    crate::developer::video(r.config(&FX_SHAFTS).int(1, 0, 2));
    crate::developer::video(r.config(&FX_DOF).int(0, 0, 2));
    crate::developer::video(r.config(&DOF_STRENGTH).float(1.0, 0.25, 2.0));
    crate::developer::video(r.config(&FOCUS_DISTANCE).int(0, 0, 256));
    crate::developer::video(r.config(&CINEMATIC_BOKEH).bool(false));
    crate::developer::video(r.config(&LAMP_SHADOWS).bool(false));
    crate::developer::video(r.config(&LAMP_MIST).bool(false));
    crate::developer::video(r.config(&FX_MOTION_BLUR).int(0, 0, 2));
    crate::developer::video(r.config(&FX_CHROMATIC).int(0, 0, 2));
    crate::developer::video(r.config(&FX_VIGNETTE).int(0, 0, 2));
    crate::developer::video(r.config(&FX_FILM_GRAIN).int(0, 0, 2));
    crate::developer::video(r.config(&FOG_STRENGTH).float(1.0, 0.25, 2.0));
    crate::developer::video(r.config(&BLOOMY_FOG_RES).float(1.0, 1.0, 2.0));
    crate::developer::video(r.config(&DEFAULTS).int(0, 0, 9));
    crate::developer::video(r.config(&FX_BLOOM).int(1, 0, 2));
    // Fantasy: Subtle's values by default (Research round 17; the master defaults to Subtle).
    crate::developer::video(r.config(&FANTASY).int(1, 0, 3));
    crate::developer::video(r.config(&FX_FIREFLIES).int(1, 0, 2));
    crate::developer::video(r.config(&FX_WIND_LIFE).int(1, 0, 3));
    crate::developer::video(r.config(&FX_MOTES).int(1, 0, 1));
    crate::developer::video(r.config(&LOOK_STORYBOOK).float(0.4, 0.0, 1.0));
    crate::developer::video(r.config(&FX_NIGHT_SKY).int(1, 0, 2));
    crate::developer::video(r.config(&FX_SHOOTING_STARS).int(1, 0, 1));
    crate::developer::video(r.config(&MOON_SIZE).float(1.0, 1.0, 2.0));
    crate::developer::video(r.config(&FX_GLOW).float(1.0, 0.0, 1.5));
    crate::developer::video(r.config(&FX_BIOME_AIR).float(0.6, 0.0, 1.0));
    crate::developer::video(r.config(&FX_SKY_EVENTS).int(2, 0, 2));
    crate::developer::video(r.config(&FX_SPARKLE).int(1, 0, 1));
    crate::developer::video(r.config(&FX_FIRE).float(1.0, 0.0, 2.0));
    crate::developer::video(r.config(&LOOK_DARK_ROOMS).float(1.0, 0.0, 1.0));
    crate::developer::video(r.config(&LOOK_DARK_NIGHTS).float(1.0, 0.0, 1.0));
    crate::developer::video(r.config(&DETECTED).int(-1, -1, 5));
    crate::developer::video(r.config(&DETECTED_HALF).bool(false));
    crate::developer::video(r.config(&RENDER_SCALE_NEXT).float(-1.0, -1.0, 1.0));
    crate::developer::video(r.config(&SHADOW_SIZE_NEXT).int(0, 0, 4096));
    r.client_frame(|_| new_defaults());
    // The first run: a preset from the screen (a high-density one draws many more pixels).
    r.client_frame(|c| {
        if QUALITY.get() >= 0 {
            return;
        }
        // Scripts, tests and benchmarks keep their own settings (`--config` sets them per run),
        // unless one pretends a GPU to check this (`--fake-gpu`) or plays a player's start
        // (`--player-start`, with an empty `--run-dir` for a first start).
        let fake = ["fake-gpu", "player-start"]
            .iter()
            .any(|o| weft_sdk::client::launch_option(o).is_some());
        if !fake
            && ["script", "test", "config"]
                .iter()
                .any(|o| weft_sdk::client::launch_option(o).is_some())
        {
            return;
        }
        let [w, h] = c.state().window;
        if w == 0 || h == 0 {
            return;
        }
        apply_detected([w, h]);
    });
    r.client_frame(take_waiting);
    // A view distance past the phone's cap (`view_cap`: saved before it, or set by a command)
    // comes back to it.
    r.client_frame(|_| {
        let cap = view_cap();
        if (VIEW.get() as f64) > cap {
            weft_sdk::info!("video: view distance {} past this phone's {cap}: {cap}", VIEW.get());
            VIEW.set(cap as i32);
        }
    });
    // The cutout mips are built as textures load (`alpha_coverage`): a change loads them again.
    r.client_frame(|c| {
        use std::sync::atomic::{AtomicI32, Ordering};
        static LAST: AtomicI32 = AtomicI32::new(i32::MIN);
        if c.state().flags & weft_sdk::client::client_flags::JOINED == 0 {
            return;
        }
        let now = ALPHA_COVERAGE.get();
        let was = LAST.swap(now, Ordering::Relaxed);
        if was != i32::MIN && was != now {
            c.reload_assets();
        }
    });
    // What the HDR world and anti-aliasing started as: their rows say when a change waits.
    r.client_frame(|_| {
        AT_START.get_or_init(|| (HDR_WORLD.get(), AA.get(), ANISOTROPY.get(), MIP_LEVELS.get()));
    });
    r.menu(&SCREEN).screen(|ui| {
        let tabs = tabs();
        crate::settings_ui::settings_window(ui, "video.base.title", &tabs, |ui, t, scroll| {
            // The presets as a row of their own, stepped as the rows under them (five buttons
            // and two lines about them took a third of the window, settings-menu round 2), and
            // Auto: the preset this GPU gets (what it detected in its tooltip).
            crate::settings_ui::row(
                ui,
                t,
                "video.base.quality",
                "video.base.quality.what",
                |_, out| {
                    let name = preset_name(QUALITY.get()).unwrap_or("custom");
                    out.set(&format!("video.base.preset.{name}"), &[]);
                },
                |c| quality_changing(c, || step_preset(-1)),
                |c| quality_changing(c, || step_preset(1)),
                |ui| {
                    // What the preset gives here, an estimate (Ronald, 12-04: each setting's
                    // performance impact, and the presets' frames a second on this GPU).
                    crate::video_costs::preset_cell(ui, t, preset_fps_now);
                    let name = GPU_NAME.get();
                    let shown = if name.is_empty() { "?".to_string() } else { name };
                    let class = ["unknown", "integrated", "discrete", "other"][gpu_class().clamp(0, 3) as usize];
                    let class = format!("video.base.gpu.{class}");
                    let tip = match preset_name(DETECTED.get()) {
                        Some(p) => S::default().tooltip_args(
                            if DETECTED_HALF.get() { "video.base.detected.half" } else { "video.base.detected.preset" },
                            &[Arg::Text(&shown), Arg::Key(&class), Arg::Key(&format!("video.base.preset.{p}"))],
                        ),
                        None => S::default().tooltip_args("video.base.detected.gpu", &[Arg::Text(&shown), Arg::Key(&class)]),
                    };
                    crate::settings_ui::button(ui, t, "video.base.detect", tip, |c| {
                        quality_changing(c, || apply_detected(c.client().state().window))
                    });
                },
            );
            crate::video_costs::measure_line(ui, t, || measured_rows(crate::video_costs::Tab::Video), after_restart);
            // The engine's rows, which work with the shader pack on or off, in groups under headings
            // (settings-menu, 12-02: the most used first): the look, how far, ray tracing where the
            // GPU traces rays, the frame, then the world's life. What only the pack draws is on the
            // Shader settings page (round 3: Ronald, "some settings go into the shader settings").
            ui.column(S::column().gap(2.0).h(scroll).scroll(), move |ui| {
                pack_off_line(ui, t, "video.base.pack_off_graphics");
                // The Minecraft look first (`mc_look.rs`): the look as a whole, before what it costs.
                group_heading(ui, t, "look");
                row_ui(ui, t, &LOOK_ROWS, 0, step_look);
                row_ui(ui, t, &LEAVES_ROWS, 0, step_leaves);
                group_heading(ui, t, "distance");
                for i in [ROW_RENDER_SCALE, ROW_VIEW, ROW_LOD] {
                    row_ui(ui, t, &ROWS, i, step);
                }
                // The distant terrain's detail: the engine's, so here with the pack on or off.
                for key in ["far_detail", "far_block_ring"] {
                    if let Some(i) = PARTS.iter().position(|r| r.key == key) {
                        row_ui(ui, t, &PARTS, i, step_part);
                    }
                }
                // Ray tracing's own rows where the GPU traces rays (Planner from Ronald, 11-25: each
                // with its row and cost): traced shadows, reflections, path-traced lighting.
                if GPU_RAY_QUERY.get() && !on_phone() {
                    group_heading(ui, t, "ray_tracing");
                    if ["rt_shadows", "rt_reflections", "rt_path_traced"]
                        .iter()
                        .any(|k| traced_measurable(k) == Some(false))
                    {
                        crate::settings_ui::note(ui, t, "video.base.cost.needs_rtx_note");
                    }
                    // The pack's world and path tracer draw it: greyed while the pack is off.
                    crate::settings_ui::dimmed(crate::shaderpack::off(), || {
                        for (i, r) in PARTS.iter().enumerate() {
                            if ["rt_shadows", "rt_reflections", "rt_path_traced"].contains(&r.key) {
                                row_ui(ui, t, &PARTS, i, step_part);
                            }
                        }
                    });
                }
                // The game's own detail, with the pack on or off (new-settings, 12-05).
                group_heading(ui, t, "detail");
                for key in DETAIL_ROWS {
                    if let Some(i) = PARTS.iter().position(|r| r.key == key) {
                        row_ui(ui, t, &PARTS, i, step_part);
                    }
                }
                group_heading(ui, t, "frame");
                for i in [ROW_RENDER_SCALE, ROW_UPSCALER, ROW_AA, ROW_VSYNC, ROW_FPS_CAP] {
                    row_ui(ui, t, &ROWS, i, step);
                }
                show_fps_row(ui, t);
                // The game's own life and clouds (fireflies, motes, wind life, sky events, the soft
                // clouds): no pack needed.
                group_heading(ui, t, "world_life");
                for (i, r) in FANTASY_ROWS.iter().enumerate() {
                    if WORLD_LIFE.contains(&r.key) {
                        row_ui(ui, t, &FANTASY_ROWS, i, step_fantasy);
                    }
                }
            });
        });
    });
    // The Developer screen: shown only with `base:developer_menu` on (its tab, `tabs`); a menu
    // opened another way says so and shows nothing.
    r.menu(&DEV_SCREEN).screen(|ui| {
        let tabs = tabs();
        crate::settings_ui::settings_window(ui, "video.base.developer.title", &tabs, |ui, t, scroll| {
            if !crate::developer::MENU.get() {
                crate::settings_ui::note(ui, t, "video.base.developer.off");
                return;
            }
            crate::video_costs::measure_line(ui, t, || measured_rows(crate::video_costs::Tab::Extra), after_restart);
            ui.column(S::column().gap(2.0).h(scroll).scroll(), move |ui| {
                pack_off_line(ui, t, "video.base.pack_off");
                crate::settings_ui::note(ui, t, "video.base.developer.parts");
                for i in 0..PARTS.len() {
                    // Traced shadows, reflections and the denoiser only where the GPU traces rays.
                    if traced(PARTS[i].key) && !GPU_RAY_QUERY.get() {
                        continue;
                    }
                    row_ui(ui, t, &PARTS, i, step_part);
                }
                crate::developer::knob_rows(ui, t);
            });
        });
    });
    // The Shader settings page (round 3, 12-02; Iris's and OptiFine's pattern): every row only
    // chiacraft's shader pack draws, reached from the Graphics tabs and from Shader Packs. With the
    // pack off its rows are greyed under one line and a Turn on; presets still set them, so a
    // preset picked meanwhile holds when the pack is back.
    r.menu(&SHADER_SCREEN).screen(|ui| {
        let tabs = tabs();
        crate::settings_ui::settings_window(ui, "video.base.shader.title", &tabs, |ui, t, scroll| {
            crate::video_costs::measure_line(ui, t, shader_measured, after_restart);
            ui.column(S::column().gap(2.0).h(scroll).scroll(), move |ui| {
                pack_off_line(ui, t, "video.base.pack_off");
                crate::settings_ui::dimmed(crate::shaderpack::off(), || {
                    for (group, parts, feature) in SHADER_PARTS.iter() {
                        group_heading(ui, t, group);
                        if let Some(i) = feature.and_then(|k| FEATURE_ROWS.iter().position(|r| r.key == k)) {
                            row_ui(ui, t, &FEATURE_ROWS, i, step_feature);
                        }
                        for (i, r) in PARTS.iter().enumerate() {
                            if parts.contains(&r.key) {
                                row_ui(ui, t, &PARTS, i, step_part);
                            }
                        }
                    }
                    // Fantasy: the master (Off, Subtle, Storybook), then the rows the pack draws.
                    group_heading(ui, t, "fantasy");
                    crate::settings_ui::row(
                        ui,
                        t,
                        "video.base.fantasy",
                        "video.base.fantasy.what",
                        |_, out| {
                            let name = FANTASY_NAMES
                                .get(FANTASY.get() as usize)
                                .copied()
                                .unwrap_or("custom");
                            out.set(&format!("video.base.fantasy.{name}"), &[]);
                        },
                        |c| {
                            step_fantasy_master(-1);
                            c.client().rebuild_screen();
                        },
                        |c| {
                            step_fantasy_master(1);
                            c.client().rebuild_screen();
                        },
                        |ui| pack_note_cell(ui, t),
                    );
                    for (i, r) in FANTASY_ROWS.iter().enumerate() {
                        if FANTASY_PACK.contains(&r.key) {
                            row_ui(ui, t, &FANTASY_ROWS, i, step_fantasy);
                        }
                    }
                });
            });
        });
    });
    // On Shader Packs, under the list (the engine's `core:shader_packs` "buttons" area).
    r.screen_part(&screens::SHADER_PACKS, "buttons", 0, |ui| {
        ui.button("video.base.shader.open", S::column().min_w(200.0).self_align(abi::ui_align::CENTER), |c| {
            c.client().menu_open(&SHADER_SCREEN);
        });
    });
    // On the settings screen, beside the engine's own.
    r.screen_part(&screens::SETTINGS, "buttons", 0, |ui| {
        ui.button("video.base.open", S::column().min_w(200.0).self_align(abi::ui_align::CENTER), |c| {
            c.client().menu_open(&SCREEN);
        });
    });
}
