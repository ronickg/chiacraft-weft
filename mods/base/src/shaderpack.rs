//! chiacraft's look (`mods/base/shaderpack/`): a shader pack the client writes next to the game
//! (`shaderpacks/chiacraft/`) and turns on at every start that has none chosen (Ronald 11-24:
//! "every game build should have it on by default"), so every player has it; another pack chosen
//! stays chosen. Each file goes out with `look.wgsl` in front:
//! the colors of the day, the sky, the light and the grade the files share.
//!
//! It is turned on at the first frame, on the title or while a world opens: the engine makes the
//! reload before the world's client is made, or holds it back to the join once the client is
//! there (a reload in those frames hung the GPU: an NVIDIA Xid 109, on an Apple M3 Max the whole
//! machine restarted, 2026-11-04), and compiles the pack's world shader behind before the world
//! opens. Turned on after the join (until 11-29), a first start on a Mac compiled it cold on the
//! main thread for minutes: the menu stood on screen with the player already in the world.

use std::path::Path;
use std::sync::Once;

use weft_sdk::settings::SHADER_PACK;
use weft_sdk::*;

pub const ID: &str = "chiacraft";

/// `--shader-pack <id>`: a pack picked for this run (a script checking a look). An empty one is
/// none picked: a later `--shader-pack ""` undoes one a runner always passes (the PC's), for a
/// run that plays a player's start (`--player-start`).
fn launch_pack() -> Option<String> {
    weft_sdk::client::launch_option("shader-pack").filter(|p| !p.is_empty())
}

/// chiacraft's pack, or a variant of it for a look check (`shaderpacks/chiacraft_<name>/`, a copy
/// with one change, picked with `--shader-pack chiacraft_<name>`): both get the screen effects, so
/// a shader change can be tried on a PC run without a build of its own (Trees, 11-06). Only
/// `chiacraft` itself is written and kept up to date by the game.
pub(crate) fn is_ours(pack: &str) -> bool {
    pack == ID
        || pack
            .strip_prefix(ID)
            .is_some_and(|rest| rest.starts_with('_'))
}

/// chiacraft's pack is off (turned off in Shader Packs, or another pack chosen) and not by the
/// Minecraft look: the presets and the effect rows then change nothing, and the Graphics tabs say
/// so (Mac look test, 12-02: Ronald turned the pack off, picked High and Max, and saw nothing
/// change). The shader switch stays apart from the presets: none of them turns it back on.
pub(crate) fn off() -> bool {
    !is_ours(&SHADER_PACK.get()) && !crate::mc_look::on()
}

/// Turns chiacraft's pack back on (the Graphics tabs' "Turn on"): the engine loads it at the next
/// frame, as when it is picked in Shader Packs.
pub(crate) fn turn_on() {
    SHADER_PACK.set(ID);
}

const LOOK: &str = include_str!("../shaderpack/look.wgsl");

/// Numbers the pack shares with the game's own code, written in front of every file so there is
/// one value of each (`vitals`).
fn shared_numbers() -> String {
    format!(
        "// From vitals::air (mods/base/src/shaderpack.rs).\nconst MIST_TOP: f32 = {:.1};\n\
         // The snow lying by height per biome (`seasons::SNOW_LINE`, `vitals::air::SnowProfile::pack`): its tint kind.\n\
         const TINT_SNOW: u32 = {}u;\n",
        vitals::air::MIST_TOP,
        crate::seasons::SNOW_LINE.id() + 1
    )
}

const FILES: [(&str, &str); 8] = [
    ("world.wgsl", include_str!("../shaderpack/world.wgsl")),
    ("sky.wgsl", include_str!("../shaderpack/sky.wgsl")),
    ("model.wgsl", include_str!("../shaderpack/model.wgsl")),
    ("entity.wgsl", include_str!("../shaderpack/entity.wgsl")),
    ("particle.wgsl", include_str!("../shaderpack/particle.wgsl")),
    ("weather.wgsl", include_str!("../shaderpack/weather.wgsl")),
    ("post.wgsl", include_str!("../shaderpack/post.wgsl")),
    // Path traced lighting (`core:path_traced`), composed by the engine with the world's prelude.
    ("pathtrace.wgsl", include_str!("../shaderpack/pathtrace.wgsl")),
];

// Water writes depth, so the reflections effect finds its surface.
// The settings the pack reads (`look.rs`), in its order: `scene.options` in the shaders.
fn cfg() -> String {
    format!(
        "name = chiacraft\ndescription = Sun and shadows, sky, haze and water\ntranslucent_depth = true\nsun_shadows = true\nwater_behind = true\nmerge_effects = true\nmoon_opposite_sun = true\nshadow_warp = true\noptions = {}\nbake = {}\n",
        crate::look::OPTIONS,
        crate::look::BAKE
    )
}

/// Only `--shader-pack <id>` (a script checking a look; tests reset packs when they start, so
/// it is turned on after that), `--shader-pack-after <secs>` seconds into the run (0 by
/// default, counted from the join; the engine holds back reloads before it anyway): no files
/// written, nothing turned on for players.
pub fn register_for_scripts(r: &mut Registry) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    static TIMES: AtomicU32 = AtomicU32::new(0);
    r.client_frame(|c| {
        let Some(pack) = launch_pack() else { return };
        // The Minecraft look keeps every pack off while it is on (`mc_look.rs`).
        if crate::mc_look::on() {
            return;
        }
        let after: f32 = weft_sdk::client::launch_option("shader-pack-after")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.0);
        if c.state().flags & weft_sdk::client::client_flags::JOINED == 0 {
            return;
        }
        if STARTED
            .get_or_init(std::time::Instant::now)
            .elapsed()
            .as_secs_f32()
            < after
        {
            return;
        }
        // The testkit turns packs off when a test begins, which on a slow start comes after the
        // join: it is turned on again then, a few times at most.
        if SHADER_PACK.get() != pack && TIMES.fetch_add(1, Ordering::Relaxed) < 3 {
            weft_sdk::info!("shader pack {pack} on");
            SHADER_PACK.set(&pack);
            // As a player's pick: compiled behind while the world goes on (`until pack_ready`
            // waits for it), so runs time what players get; a reload here compiled it cold on
            // the main thread (131 s frozen on the laptop, jc_c 12-05).
            c.shader_pack_picked();
        }
    });
}

/// The pack's screen effects (`assets/shaders/post/`: packs cannot add passes), at the strengths
/// the video settings ask (`video.rs`: off, low, on) while chiacraft's pack is the one chosen, off
/// with any other or none: water reflections first (only the first effect sees the water in the
/// image's alpha), contact shadows, the far shade from the sky (`far_ao`), light in the air
/// (`volume`, Lighting's), the light shafts, the depth of field, motion blur, then bloom, and after it the lens's
/// chromatic aberration, vignette and film grain. `--no-reflect`, `--no-contact`, `--no-far-ao`, `--no-volume`, `--no-shafts`, `--no-dof` and `--no-bloom` leave
/// one out (a script comparing the look), `--shafts-debug` shows what the shafts see.
pub fn register_shafts(r: &mut Registry) {
    use std::sync::Mutex;
    // What each effect was last set to (strength), so a change of setting or pack applies once.
    static APPLIED: Mutex<[f32; 11]> = Mutex::new([-1.0; 11]);
    r.client_frame(|c| {
        // Out of a world: set again at the next join.
        if c.state().flags & weft_sdk::client::client_flags::JOINED == 0 {
            *APPLIED.lock().unwrap() = [-1.0; 11];
            return;
        }
        let pack = is_ours(&SHADER_PACK.get());
        let option = |name: &str| weft_sdk::client::launch_option(name).is_some();
        // The video settings (`video.rs`): 0 off, 1 low (fewer steps: strength 0.5), 2 on.
        let level = |v: i32| [0.0, 0.5, 1.0][v.clamp(0, 2) as usize];
        let want = [
            ("reflect", !option("no-reflect"), level(crate::video::FX_REFLECT.get())),
            ("contact", !option("no-contact"), level(crate::video::FX_CONTACT.get())),
            ("far_ao", !option("no-far-ao"), level(crate::video::FX_FAR_AO.get())),
            ("volume", !option("no-volume"), level(crate::video::FX_VOLUME.get())),
            ("shafts", !option("no-shafts"), if option("shafts-debug") { 2.0 } else { level(crate::video::FX_SHAFTS.get()) }),
            ("dof", !option("no-dof"), level(crate::video::FX_DOF.get())),
            ("motion_blur", true, if option("motion-debug") { 3.0 } else { level(crate::video::FX_MOTION_BLUR.get()) }),
            ("bloom", !option("no-bloom"), if crate::video::FX_BLOOM.get() > 0 { 1.0 } else { 0.0 }),
            // The lens's own after the bloom (new-settings, 12-05): off unless the player asks.
            ("chromatic", true, level(crate::video::FX_CHROMATIC.get())),
            ("vignette", true, level(crate::video::FX_VIGNETTE.get())),
            ("film_grain", true, level(crate::video::FX_FILM_GRAIN.get())),
        ];
        let mut applied = APPLIED.lock().unwrap();
        for (k, (name, allowed, strength)) in want.into_iter().enumerate() {
            let s = if pack && allowed { strength } else { 0.0 };
            if applied[k] == s {
                continue;
            }
            applied[k] = s;
            // As `post_effect` does, but with a priority in this list's order: the engine runs the
            // environment's screen effects by priority, then by name, which put bloom first and
            // the light in the air after it (the whole picture veiled and flat, the 11-22 sync).
            let layer = format!("post/{name}");
            let known = if s <= 0.0 {
                c.clear_environment(&layer);
                true
            } else {
                c.environment(
                    &Environment::new(&layer)
                        .priority(1000 + k as i32)
                        .post(&Shader::named(name), s),
                )
            };
            weft_sdk::info!("screen effect {name} at {s}{}", if known { "" } else { " (no such effect)" });
        }
    });
}

pub fn register(r: &mut Registry) {
    static ONCE: Once = Once::new();
    // At the first frame, before any world's client: the engine holds a reload back itself where
    // it would be unsafe, and the world shader is compiled before the world opens (module doc).
    r.client_frame(|c| ONCE.call_once(|| install(c)));
}

/// Brings the folder up to date with this build, and turns it on when no pack is chosen: at every
/// start, so a run dir that once had none (or the one-time `.offered` marker of before 11-24)
/// starts with the look too. Tests and scripts keep their settings apart (`test-config/`) and
/// leave it off, unless a script plays a player's start (`--player-start`).
fn install(c: &Client) {
    let dir = Path::new(&c.run_dir()).join("shaderpacks").join(ID);
    let automated = weft_sdk::client::launch_option("player-start").is_none()
        && ["test", "script"]
            .iter()
            .any(|o| weft_sdk::client::launch_option(o).is_some());
    if let Err(e) = std::fs::create_dir_all(&dir) {
        weft_sdk::warn!("shader pack: {}: {e}", dir.display());
        return;
    }
    // New files matter only to the pack in use; a reload for nothing is a risk (a reload while the
    // world's first terrain is still being built hung a GPU, 2026-11-04).
    let mut files_changed = false;
    let files = FILES
        .iter()
        .map(|(name, src)| (*name, format!("{}{LOOK}\n{src}", shared_numbers())))
        .chain(std::iter::once(("pack.cfg", cfg())));
    for (name, text) in files {
        let path = dir.join(name);
        if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
            match std::fs::write(&path, &text) {
                Ok(()) => files_changed = true,
                Err(e) => weft_sdk::warn!("shader pack: {}: {e}", path.display()),
            }
        }
    }
    // A variant picked for this run (`--shader-pack chiacraft_live`) with no files yet starts as a
    // copy of this build's pack, for the testkit's live mode to write edits over (`reload_pack`).
    if let Some(pack) = launch_pack().filter(|p| p != ID && is_ours(p)) {
        let var = Path::new(&c.run_dir()).join("shaderpacks").join(&pack);
        if !var.join("world.wgsl").exists() && std::fs::create_dir_all(&var).is_ok() {
            for name in FILES
                .iter()
                .map(|(n, _)| *n)
                .chain(std::iter::once("pack.cfg"))
            {
                if let Err(e) = std::fs::copy(dir.join(name), var.join(name)) {
                    weft_sdk::warn!("shader pack {pack}: {name}: {e}");
                }
            }
            weft_sdk::info!("shader pack {pack}: a copy of {ID}");
        }
    }
    let mut changed = files_changed && SHADER_PACK.get() == ID;
    // `--shader-pack <id>` picks one for this run (a script checking the look), unless the
    // Minecraft look is on (`mc_look.rs`: it keeps packs off).
    if let Some(pack) = launch_pack().filter(|_| !crate::mc_look::on()) {
        if SHADER_PACK.get() != pack {
            SHADER_PACK.set(&pack);
            changed = true;
        }
    } else if !automated {
        if SHADER_PACK.get().is_empty() && crate::mc_look::on() {
            // The Minecraft look (`mc_look.rs`) keeps it off.
            weft_sdk::info!("shader pack: off for the Minecraft look");
        } else if SHADER_PACK.get().is_empty() && crate::video::small_phone() {
            // A phone under 4 GB starts in the Minecraft look with this pack offered
            // (`video::apply_detected`), set here before any pack is loaded: turned on and then off
            // at the first frame it cost the Infinix X6725 (Mali-G57, 2.8 GB, 12-04) two reloads,
            // the pack's post (23.7 s) and the plain one again (12 s) on the main thread, and held
            // the world set back as long.
            crate::mc_look::start_offering(ID);
            weft_sdk::info!("shader pack: {ID} offered, the Minecraft look on (a phone under 4 GB)");
        } else if SHADER_PACK.get().is_empty() {
            SHADER_PACK.set(ID);
            changed = true;
            weft_sdk::info!("shader pack: none chosen, {ID} on");
        } else {
            weft_sdk::info!("shader pack: {} as chosen", SHADER_PACK.get());
        }
    }
    if changed {
        c.reload_assets();
    }
}
