//! The Developer screen's switch and the look's tuning knobs (Ronald, 11-24: "all this tuning...
//! that's more for developer things. The actual tuning of the shader should not be something the
//! normal user can do"). Players set presets and each feature's quality on the Video screen; the
//! fitted numbers (`look.rs`: exposure, fill, glow, curve, saturation and the rest) are moved here,
//! on the Video screens' Developer tab, which shows only while `base:developer_menu` is on (off by
//! default: in `config/base.txt`, or `/developer_menu on`). Their settings are on a page of their
//! own (`PAGE`), so Mod Settings leaves them out.

use weft_sdk::*;

/// Whether the Video screens show the Developer tab.
pub static MENU: Config<bool> = Config::named("developer_menu");

/// The settings page a setting is on (the engine's `config.page`): the look's knobs are on
/// `base:developer`, which no settings screen lists, so only this screen shows them.
pub static PAGE: Component<Text, kind::Config> = Component::named("config.page");

/// Puts a setting on the Developer page (for `look.rs`'s knobs: `developer::page(r.config(..))`).
pub fn page(b: ConfigBuilder<'_>) -> ConfigBuilder<'_> {
    b.set_text(&PAGE, "base:developer")
}

/// Puts one of the Video screens' settings on their own page (`base:video_screen`, which no
/// settings screen lists): the Video screens set them through their own rows, so Mod Settings
/// leaves them out (Planner 11-24: Mod Settings showed `config.base.quality` as a slider).
pub fn video(b: ConfigBuilder<'_>) -> ConfigBuilder<'_> {
    b.set_text(&PAGE, "base:video_screen")
}

/// The knobs, their settings' names and ranges as `look.rs` registers them (change both together).
/// Not the ones a feature's row sets (leaf holes, mist banks, shadow reach: `video.rs`' parts).
pub static KNOBS: [(&Config<f32>, &str, f32, f32); 60] = {
    use crate::look::*;
    [
        (&LOOK_EXPOSURE, "look_exposure", 0.5, 2.0),
        (&LOOK_SUN, "look_sun", 0.5, 2.0),
        (&LOOK_SUN_WARMTH, "look_sun_warmth", -1.0, 1.0),
        (&LOOK_FILL, "look_fill", 0.0, 2.0),
        (&LOOK_FILL_COOL, "look_fill_cool", -1.0, 1.0),
        (&LOOK_CONTRAST, "look_contrast", 0.8, 1.3),
        (&LOOK_SATURATION, "look_saturation", 0.0, 1.3),
        (&LOOK_SHADE, "look_shade", 0.0, 2.0),
        (&LOOK_HAZE, "look_haze", 0.0, 3.0),
        (&LOOK_FOG, "look_fog", 0.0, 2.0),
        (&NIGHT_LIGHT, "night_light", 0.3, 2.0),
        (&NIGHT_MOON, "night_moon", 0.3, 2.0),
        (&LOOK_CANOPY, "look_canopy", 0.0, 2.0),
        (&LOOK_SHAFTS, "look_shafts", 0.2, 3.0),
        (&LOOK_CURVE, "look_curve", 0.0, 2.0),
        (&LOOK_BLOOM, "look_bloom", 0.0, 3.0),
        (&LOOK_AUTO_EXPOSURE, "look_auto_exposure", 0.0, 2.0),
        (&LOOK_SKY_LIGHT, "look_sky_light", 0.2, 1.5),
        (&LOOK_FOLIAGE_TEST, "look_foliage_test", 0.0, 1.0),
        (&LOOK_WHITE, "look_white", -1.0, 2.5),
        (&LOOK_AO_TEST, "look_ao_test", 0.0, 1.0),
        (&LOOK_SHARPEN, "look_sharpen", 0.0, 1.0),
        (&LOOK_LEAF_SUN, "look_leaf_sun", 0.0, 4.0),
        (&LOOK_DEBUG, "look_debug", 0.0, 5.0),
        (&LOOK_SKY_HUE, "look_sky_hue", 0.0, 1.0),
        (&LOOK_EXPOSURE_ABS, "look_exposure_abs", 0.0, 1.0),
        (&LOOK_SPLIT_WARM, "look_split_warm", 0.0, 1.0),
        (&LOOK_EVENING_MIST, "look_evening_mist", 0.0, 3.0),
        (&LOOK_BLOOM_ADD, "look_bloom_add", 0.0, 1.0),
        (&LOOK_CIRRUS_OFF, "look_cirrus_off", 0.0, 1.0),
        (&LOOK_GLARE, "look_glare", 0.0, 2.0),
        (&LOOK_AO_POWER, "look_ao_power", 0.0, 8.0),
        (&LOOK_WATER_ABSORB, "look_water_absorb", 0.0, 4.0),
        (&LOOK_WATER_FOAM, "look_water_foam", 0.0, 1.0),
        (&LOOK_WATER_MIRROR, "look_water_mirror", 0.0, 1.0),
        (&LOOK_TWILIGHT, "look_twilight", 0.0, 8.0),
        (&LOOK_WATER_BODY, "look_water_body", 0.0, 2.0),
        (&LOOK_WATER_STYLE, "look_water_style", 0.0, 3.0),
        (&LOOK_LOW_AIR, "look_low_air", 0.0, 2.0),
        (&LOOK_HAZE_SUN, "look_haze_sun", 0.0, 1.0),
        (&LOOK_SUN_GLOW, "look_sun_glow", 0.0, 4.0),
        (&LOOK_EVENING_AWAY, "look_evening_away", 0.0, 1.0),
        (&LOOK_MIST_TINT, "look_mist_tint", 0.0, 1.0),
        (&LOOK_LOW_SUN_KEEP, "look_low_sun_keep", 0.0, 1.0),
        (&LOOK_EVENING_SHADE, "look_evening_shade", 0.0, 1.0),
        (&LOOK_AIR_FADE, "look_air_fade", 0.0, 1.0),
        (&LOOK_GLOW_FILL, "look_glow_fill", 0.0, 1.0),
        (&LOOK_MIST_DAWN_TINT, "look_mist_dawn_tint", 0.0, 1.0),
        (&LOOK_HORIZON_LIFT, "look_horizon_lift", 0.0, 1.0),
        (&LOOK_SUN_DISC, "look_sun_disc", 0.0, 1.0),
        (&LOOK_DAWN_SKY, "look_dawn_sky", 0.0, 1.0),
        (&LOOK_BANK_DENSE, "look_bank_dense", 0.0, 5.0),
        (&LOOK_BANK_SUN, "look_bank_sun", 0.0, 5.0),
        (&LOOK_BANK_SHADE, "look_bank_shade", 0.0, 10.0),
        (&LOOK_MIST_CLOCK, "look_mist_clock", 0.0, 3.0),
        (&LOOK_BANK_FALL, "look_bank_fall", 0.0, 4.0),
        (&LOOK_BANK_EDGE, "look_bank_edge", 0.0, 1.0),
        (&LOOK_BANK_TOP, "look_bank_top", 0.0, 2.0),
        (&LOOK_MIST_STEPS, "look_mist_steps", 0.0, 16.0),
        (&LOOK_SKY_LOBE, "look_sky_lobe", 0.0, 2.0),
    ]
};

/// Each knob on a line: its setting's name, a slider over its range, its value.
pub fn knob_rows(ui: &mut Ui, t: f32) {
    crate::settings_ui::note(ui, t, "video.base.developer.knobs");
    let name_w = crate::settings_ui::NAME_W * t;
    let slider_w = (crate::settings_ui::VALUE_W + 20.0) * t;
    for &(knob, name, min, max) in KNOBS.iter() {
        ui.row(S::row().gap(2.0 * t), move |ui| {
            ui.text_styled(S::default().w(name_w).scale(t), "video.base.developer.knob", &[Arg::Text(name)]);
            ui.slider(
                S::default().w(slider_w).h(6.0 * t),
                move |_| ((knob.get() - min) / (max - min)).clamp(0.0, 1.0),
                move |_, v| knob.set(min + v.clamp(0.0, 1.0) * (max - min)),
            );
            ui.text_bind_styled(
                S::default()
                    .w(crate::settings_ui::cost_w(t))
                    .scale(t)
                    .no_wrap(),
                move |_, out| {
                    out.set("video.base.developer.value", &[Arg::Text(&format!("{:.2}", knob.get()))]);
                },
            );
        });
    }
}

/// chiacraft (a22-fixes, 12-05): the engine's GPU switches read at start, for timing them on a
/// phone that has no command line (`/gpu_flag`): compact samplers, the block page, pre-rotation.
static COMPACT_SAMPLERS: Config<bool> = Config::named("core:compact_samplers");
static BLOCK_PAGE: Config<bool> = Config::named("core:block_page");
static PRE_ROTATE: Config<i32> = Config::named("core:pre_rotate");

pub fn register(r: &mut Registry) {
    r.config(&MENU).bool(false);
    // Anyone's, on their own client: an engine switch read at start, saved, so the next start has
    // it (a phone's A/B runs: set, Quit Game, start again; the log's "samplers:", "block page" and
    // "swapchain ... drawn turned" lines show what the start read).
    r.client_command("gpu_flag", "<flag:word(compact_samplers,block_page,pre_rotate)> <value:int>", |cmd| {
        let flag = cmd.text("flag").unwrap_or("").to_string();
        let v = cmd.int("value").unwrap_or(0);
        match flag.as_str() {
            "compact_samplers" => COMPACT_SAMPLERS.set(v != 0),
            "block_page" => BLOCK_PAGE.set(v != 0),
            "pre_rotate" => PRE_ROTATE.set(v.clamp(0, 3) as i32),
            _ => return,
        }
        cmd.reply("command.base.gpu_flag.set", &[Arg::Text(&flag), Arg::Int(v)]);
    })
    .permission(permission::EVERYONE);
    // Anyone's: it only shows this player's own look settings, on their own client.
    r.client_command("developer_menu", "<state:word(on,off)>", |cmd| {
        let on = cmd.text("state") == Some("on");
        MENU.set(on);
        cmd.reply(if on { "command.base.developer_menu.on" } else { "command.base.developer_menu.off" }, &[]);
    })
    .permission(permission::EVERYONE);
}
