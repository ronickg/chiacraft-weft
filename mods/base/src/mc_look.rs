//! The Minecraft look (Ronald, 12-02: "one choice that makes the game look like vanilla Minecraft
//! Java"; 11-28: "if everything is off, then it should effectively look like Minecraft"): one row
//! on the Graphics screen (`video.rs`) that turns chiacraft's look off and draws the world as
//! vanilla 1.21.1 does, the version the 1:1 sheets against it were made on (stage A, 11-27).
//!
//! On, it turns off what vanilla doesn't have, and remembers what it turned off (`WAS`) to put it
//! back when it goes:
//! - the shader pack (chiacraft's look: its sun shadows, sky, mist, clouds, grade, bloom and the
//!   screen effects, `shaderpack::register_shafts`, all go with it), so the engine draws its plain
//!   look (`app::api::plain`), which follows vanilla's;
//! - ray tracing (traced shadows and reflections, path tracing) and anti-aliasing (vanilla has
//!   none; it changes at the next start, as its own row does).
//!
//! The engine adds the rest under `core:mc_look` (`app::api::mc_look`): 1.21.1's lightmap and
//! quick rain, Minecraft's fancy leaves, the sun's path straight overhead and the moon opposite it.
//! Base adds Minecraft's biome colours for leaves, grass and water (`seasons.rs`, as the comparison
//! rule `base:mc_leaf_colours` does) and leaves out its own fantasy life (fireflies, wind life).
//! Days, seasons, the moon's phase, the held torch's light and distant terrain stay as they are:
//! they are the game's, not its look (the view's rows set how far it draws).
//!
//! Choosing a shader pack while it is on turns it off (the pack's look is then the player's).

use std::sync::atomic::{AtomicU8, Ordering};

use weft_sdk::settings::SHADER_PACK;
use weft_sdk::*;

/// The switch, the engine's setting (`crates/engine/src/config.rs`).
pub static MC_LOOK: Config<bool> = Config::named("core:mc_look");
/// What the look turned off, to put back: `pack=<id>;aa=<n>;rt_shadows=<n>;rt_reflections=<n>;path_traced=<n>`.
/// Empty while the look is off.
static WAS: TextConfig = TextConfig::named("mc_look_was");

static AA: Config<i32> = Config::named("core:aa");
static RT_SHADOWS: Config<i32> = Config::named("core:rt_shadows");
static RT_REFLECTIONS: Config<bool> = Config::named("core:rt_reflections");
static PATH_TRACED: Config<bool> = Config::named("core:path_traced");

/// The Minecraft look is on.
pub(crate) fn on() -> bool {
    MC_LOOK.get()
}

/// The Graphics row: the look on or off. The rest follows at the next frame (`follow`).
pub(crate) fn set(on: bool) {
    MC_LOOK.set(on);
}

/// The settings it turns off as they are now, with `pack` for the shader pack.
fn now(pack: &str) -> String {
    format!(
        "pack={pack};aa={};rt_shadows={};rt_reflections={};path_traced={}",
        AA.get(),
        RT_SHADOWS.get(),
        RT_REFLECTIONS.get() as u8,
        PATH_TRACED.get() as u8
    )
}

fn was(key: &str) -> Option<String> {
    WAS.get()
        .split(';')
        .find_map(|kv| kv.strip_prefix(key)?.strip_prefix('=').map(str::to_string))
}

/// Turns off what vanilla doesn't have, keeping what it was in `WAS`; with `keep_pack` the pack
/// `WAS` already holds stays the one to put back (a preset applied with the look on, or a start
/// that found a pack on although the look was).
fn turn_off(keep_pack: bool) {
    let pack = if keep_pack { was("pack").unwrap_or_default() } else { SHADER_PACK.get() };
    WAS.set(&now(&pack));
    SHADER_PACK.set("");
    AA.set(0);
    RT_SHADOWS.set(0);
    RT_REFLECTIONS.set(false);
    PATH_TRACED.set(false);
}

/// Puts back what the look turned off.
fn put_back() {
    let num = |k: &str| was(k).and_then(|v| v.parse::<i32>().ok());
    if let Some(p) = was("pack") {
        SHADER_PACK.set(&p);
    }
    if let Some(v) = num("aa") {
        AA.set(v);
    }
    if let Some(v) = num("rt_shadows") {
        RT_SHADOWS.set(v);
    }
    if let Some(v) = num("rt_reflections") {
        RT_REFLECTIONS.set(v != 0);
    }
    if let Some(v) = num("path_traced") {
        PATH_TRACED.set(v != 0);
    }
    WAS.set("");
}

/// A preset was applied with the look on (`video::apply`): what it set to ray tracing and
/// anti-aliasing is kept for when the look goes, and off again now.
pub(crate) fn after_preset() {
    if on() {
        turn_off(true);
    }
}

/// A first start that begins in the look with `pack` offered (`shaderpack::install`, a phone under
/// 4 GB): set as the look turning it off would leave it, before any pack loads, so nothing reloads.
pub(crate) fn start_offering(pack: &str) {
    SHADER_PACK.set(pack);
    turn_off(false);
    MC_LOOK.set(true);
}

/// A pack is chosen (the player's, in Shader Packs).
fn pack_chosen() -> bool {
    !SHADER_PACK.get().is_empty()
}

/// Each frame: the look turned on or off (the row, `set_config` in a script, a saved setting at
/// start) does what it says, and the assets load again (leaves are meshed and their mips made as
/// they load, and the pack swaps in a reload).
fn follow(c: &Client) {
    // 0 not seen yet, 1 off, 2 on.
    static LAST: AtomicU8 = AtomicU8::new(0);
    let look = on();
    let last = LAST.swap(1 + look as u8, Ordering::Relaxed);
    match (last, look) {
        // Saved on at start: off as it was left (a pack a script picks with `--shader-pack` goes
        // too: the look wins, `shaderpack::register_for_scripts` waits for it to go).
        (0, true) => {
            if WAS.get().is_empty() || pack_chosen() {
                turn_off(!WAS.get().is_empty());
                c.reload_assets();
            }
            weft_sdk::info!("minecraft look: on");
        }
        // Begun in the look by `start_offering` (what it turned off already kept, no pack on):
        // nothing to turn off or reload. `WAS` is otherwise empty while the look is off.
        (1, true) if !WAS.get().is_empty() && !pack_chosen() => {
            weft_sdk::info!("minecraft look: on from the start (was {})", WAS.get());
        }
        (1, true) => {
            turn_off(false);
            weft_sdk::info!("minecraft look: on (was {})", WAS.get());
            c.reload_assets();
        }
        (2, false) => {
            weft_sdk::info!("minecraft look: off, back to {}", WAS.get());
            put_back();
            c.reload_assets();
        }
        // A pack chosen while it is on: the player wants that pack's look. What it turned off
        // goes back but the pack (the one just chosen stays).
        (2, true) if pack_chosen() => {
            let chosen = SHADER_PACK.get();
            weft_sdk::info!("minecraft look: off, shader pack {chosen} chosen");
            MC_LOOK.set(false);
            put_back();
            SHADER_PACK.set(&chosen);
            LAST.store(1, Ordering::Relaxed);
            c.reload_assets();
        }
        _ => {}
    }
}

pub fn register(r: &mut Registry) {
    crate::developer::video(r.text_config(&WAS, ""));
    r.client_frame(follow);
}
