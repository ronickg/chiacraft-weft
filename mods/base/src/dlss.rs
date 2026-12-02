//! DLSS's own Video tab (Ronald, 11-06: DLSS and the rest as settings to turn on and off,
//! "as much freedom as possible", the model choice too): the mode (Off, DLAA, Quality, Balanced,
//! Performance, Ultra Performance), its model for each mode, Ray Reconstruction and its model,
//! DLSS 5 and its strength. Only where the renderer has an upscaler (`core:gpu_dlss*`, which
//! the engine puts at start: DLSS through Streamline on Windows, NGX on Linux later), and only the
//! rows that do something there: the models with a mode on, Ray Reconstruction where it runs, its
//! model with it on, DLSS 5 where NVIDIA's plugin is (not public yet). Changing the mode, Ray
//! Reconstruction or DLSS 5 builds the tab again, so rows come and go. Everything is the engine's
//! `core:dlss*` settings, live. Frame generation gets its rows when the renderer has it
//! (`core:gpu_frame_gen`).

use weft_sdk::*;

pub static SCREEN: Menu = Menu::named("video_dlss");

static NAME: TextConfig = TextConfig::named("core:gpu_dlss");
/// What the upscaler runs, as bits: modes by number, models by their number.
static MODES: Config<i32> = Config::named("core:gpu_dlss_modes");
static MODELS: Config<i32> = Config::named("core:gpu_dlss_models");
static RR_OK: Config<bool> = Config::named("core:gpu_dlss_rr");
static RR_MODELS: Config<i32> = Config::named("core:gpu_dlss_rr_models");
static DLSS5_OK: Config<bool> = Config::named("core:gpu_dlss5");

static MODE: Config<i32> = Config::named("core:dlss");
/// The model per mode, in mode order from DLAA (mode 1).
static MODEL: [Config<i32>; 5] = [
    Config::named("core:dlss_model_dlaa"),
    Config::named("core:dlss_model_quality"),
    Config::named("core:dlss_model_balanced"),
    Config::named("core:dlss_model_performance"),
    Config::named("core:dlss_model_ultra_performance"),
];
/// Auto (`base:dlss_auto`): the mode chosen by the screen's height, as most RTX games do
/// (Planner from Ronald, 11-25: "check what most games do"; Cyberpunk, Alan Wake 2, NVIDIA's
/// optimal settings): Quality to 1440p, Performance to 4K, Ultra Performance past it; the model by
/// the GPU (`auto_model`). Every preset but Ultra turns it on where DLSS runs (`video::apply`).
pub static AUTO: Config<bool> = Config::named("dlss_auto");
static RR: Config<bool> = Config::named("core:dlss_rr");
static RR_MODEL: Config<i32> = Config::named("core:dlss_rr_model");
static DLSS5: Config<bool> = Config::named("core:dlss5");
static DLSS5_INTENSITY: Config<f32> = Config::named("core:dlss5_intensity");
/// NVIDIA Reflex (Planner from Ronald, 11-25): where the upscaler has it (`core:gpu_reflex`, DLSS
/// through Streamline on Windows), Off, On (the engine's default) or On with boost; the PC latency
/// it measured (`core:gpu_latency_ms`) shows under the row.
static REFLEX_OK: Config<bool> = Config::named("core:gpu_reflex");
pub(crate) static REFLEX: Config<i32> = Config::named("core:reflex");
static LATENCY: Config<f32> = Config::named("core:gpu_latency_ms");
/// Frame generation: its row where the GPU has it (`core:gpu_frame_gen`, an RTX 40 or 50), on by
/// default; elsewhere the row says why it isn't here (`core:gpu_frame_gen_why`).
static FRAME_GEN_OK: Config<i32> = Config::named("core:gpu_frame_gen");
static FRAME_GEN: Config<bool> = Config::named("core:frame_gen");
static FRAME_GEN_WHY: TextConfig = TextConfig::named("core:gpu_frame_gen_why");

const MODE_NAMES: [&str; 6] = ["off", "dlaa", "quality", "balanced", "performance", "ultra_performance"];
/// DLSS's model numbers and their words (`video.base.value.model_<key>`), M (13) the engine's
/// default for every mode: 0 NVIDIA's pick for the mode, E and F the older CNN models, J and K the first transformer, L and M the second
/// (NVIDIA's DLSS Programming Guide 3.12); the upscaler says which it has.
const MODEL_KEYS: [(i32, &str); 7] = [(0, "default"), (5, "e"), (6, "f"), (10, "j"), (11, "k"), (12, "l"), (13, "m")];
/// Ray Reconstruction's: D, E and F (F the latest, its default).
const RR_MODEL_KEYS: [(i32, &str); 4] = [(0, "default"), (4, "rr_d"), (5, "rr_e"), (6, "rr_f")];
const INTENSITIES: [f32; 4] = [0.25, 0.5, 0.75, 1.0];

/// Whether the renderer has an upscaler at all: the Video screen offers this tab then.
pub fn available() -> bool {
    MODES.get() != 0
}

fn bit(bits: i32, n: i32) -> bool {
    (0..31).contains(&n) && bits & (1 << n) != 0
}

/// The next of `values` that `ok` allows, from `now`, `dir` steps on (round again).
fn cycle(values: &[i32], now: i32, dir: i32, ok: impl Fn(i32) -> bool) -> i32 {
    let allowed: Vec<i32> = values.iter().copied().filter(|&v| ok(v)).collect();
    if allowed.is_empty() {
        return now;
    }
    let at = allowed.iter().position(|&v| v == now).unwrap_or(0) as i32;
    allowed[(at + dir).rem_euclid(allowed.len() as i32) as usize]
}

fn mode() -> i32 {
    MODE.get().clamp(0, 5)
}

fn word(k: &str) -> (String, i64) {
    (k.to_string(), 0)
}

fn model_word(keys: &[(i32, &'static str)], id: i32) -> (String, i64) {
    match keys.iter().find(|k| k.0 == id) {
        Some((_, key)) => (format!("model_{key}"), 0),
        None => (String::new(), id as i64),
    }
}

/// A row: its name, its value (a word, or a number with an empty word), the arrows step it and
/// with `rebuild` open the tab again (rows that come and go with it), and what it does.
fn row(ui: &mut Ui, key: &'static str, shown: fn() -> (String, i64), step: fn(i32), rebuild: bool) {
    row_costed(ui, key, shown, step, rebuild, None);
}

/// `row`, with what its value costs here (`video_costs`) from `value` (the setting as a number).
fn row_costed(ui: &mut Ui, key: &'static str, shown: fn() -> (String, i64), step: fn(i32), rebuild: bool, value: Option<fn() -> f64>) {
    ui.row(S::row().gap(3.0).center(), move |ui| {
        ui.text_styled(S::default().w(84.0).no_wrap(), &format!("video.base.{key}"), &[]);
        ui.button("video.base.less", S::default().size(12.0, 12.0).pad(0.5), move |c| {
            step(-1);
            if rebuild {
                c.client().menu_open(&SCREEN);
            }
        });
        ui.row(S::row().w(96.0).center(), move |ui| {
            ui.text_bind_styled(S::default().no_wrap(), move |_, t| {
                let (k, n) = shown();
                if k.is_empty() {
                    t.set("video.base.value.number", &[Arg::Int(n)]);
                } else {
                    t.set(&format!("video.base.value.{k}"), &[Arg::Int(n)]);
                }
            });
        });
        ui.button("video.base.more", S::default().size(12.0, 12.0).pad(0.5), move |c| {
            step(1);
            if rebuild {
                c.client().menu_open(&SCREEN);
            }
        });
        match value {
            Some(get) => crate::video_costs::cost_cell(ui, key, get),
            None => ui.row(S::row().w(40.0), |_| {}),
        }
        ui.text_styled(S::default().class("dim").max_w(150.0), &format!("video.base.{key}.what"), &[]);
    });
}

fn mode_row(ui: &mut Ui) {
    row_costed(
        ui,
        "dlss",
        || {
            if AUTO.get() { (format!("auto_{}", MODE_NAMES[mode() as usize]), 0) } else { (MODE_NAMES[mode() as usize].to_string(), 0) }
        },
        |dir| {
            // Off, Auto, then the modes the upscaler offers (-1 stands for Auto).
            let now = if AUTO.get() { -1 } else { mode() };
            let next = cycle(&[0, -1, 1, 2, 3, 4, 5], now, dir, |m| m <= 0 || bit(MODES.get(), m));
            AUTO.set(next == -1);
            if next >= 0 {
                MODE.set(next);
            }
        },
        true,
        Some(|| mode() as f64),
    );
}

/// The mode Auto picks for a screen `height` pixels high, among the upscaler's `modes`: Quality to
/// 1440p (1080p and 1440p alike), Performance to 4K, Ultra Performance past it; the nearest it
/// offers if not that one.
pub(crate) fn auto_mode(height: u32, modes: i32) -> i32 {
    let want = if height <= 1600 {
        2
    } else if height <= 2400 {
        4
    } else {
        5
    };
    [want, want - 1, want + 1, want - 2, want + 2, 1, 2, 3, 4, 5]
        .into_iter()
        .find(|&m| (1..=5).contains(&m) && bit(modes, m))
        .unwrap_or(0)
}

/// Auto's model for `mode`: M (13), the newest, on an RTX 40 or 50; on an RTX 20 or 30 (Turing,
/// Ampere: `video::older_rtx`) E (5) at DLAA, Quality and Balanced, where M cost 3.4 ms more than E
/// at Quality and 9.2 at DLAA on a 3060 Laptop (w4, 1080p), and M at Performance and Ultra
/// Performance (12.5 ms at Performance, clean in motion where E and K drew stripes, w8).
pub(crate) fn auto_model(mode: i32) -> i32 {
    if crate::video::older_rtx() && mode <= 3 { 5 } else { 13 }
}

/// Auto's choice for the window now, each frame: the mode and its model when the mode changes (a
/// model the player picks after stays). Not while a cost sweep steps the mode.
fn follow_auto(c: &Client) {
    if !AUTO.get() || !available() || crate::video_costs::progress().is_some() {
        return;
    }
    let h = c.state().window[1];
    if h == 0 {
        return;
    }
    let m = auto_mode(h, MODES.get());
    if m != 0 && MODE.get() != m {
        MODE.set(m);
        MODEL[(m - 1) as usize].set(auto_model(m));
        weft_sdk::info!("dlss: auto {} for {h} px high, model {}", MODE_NAMES[m as usize], auto_model(m));
    }
}

/// The rows the DLSS tab's measuring steps through (`video_costs`): the modes the upscaler offers,
/// and Ray Reconstruction where it runs; none without an upscaler.
pub(crate) fn measured_rows() -> Vec<crate::video_costs::Measured> {
    if !available() {
        return Vec::new();
    }
    let mut rows = vec![crate::video_costs::Measured {
        key: "dlss",
        values: (0..6)
            .filter(|&m| m == 0 || bit(MODES.get(), m))
            .map(|m| m as f64)
            .collect(),
        get: || mode() as f64,
        set: |v| MODE.set(v as i32),
        // A new render size for the world each change.
        settle: 1.0,
    }];
    if RR_OK.get() {
        rows.push(crate::video_costs::Measured {
            key: "dlss_rr",
            values: vec![0.0, 1.0],
            get: || RR.get() as u8 as f64,
            set: |v| RR.set(v > 0.0),
            settle: 1.0,
        });
    }
    rows
}

fn model_row(ui: &mut Ui) {
    row(
        ui,
        "dlss_model",
        || if mode() == 0 { word("needs_dlss") } else { model_word(&MODEL_KEYS, MODEL[(mode() - 1).max(0) as usize].get()) },
        |dir| {
            if mode() == 0 {
                return;
            }
            let c = &MODEL[(mode() - 1).max(0) as usize];
            let ids: Vec<i32> = MODEL_KEYS.iter().map(|k| k.0).collect();
            c.set(cycle(&ids, c.get(), dir, |id| bit(MODELS.get(), id)));
        },
        false,
    );
}

fn rr_row(ui: &mut Ui) {
    row_costed(
        ui,
        "dlss_rr",
        || if mode() == 0 { word("needs_dlss") } else { (if RR.get() { "on" } else { "off" }.into(), 0) },
        |_| {
            if mode() != 0 {
                RR.set(!RR.get());
            }
        },
        true,
        Some(|| RR.get() as u8 as f64),
    );
}

fn rr_model_row(ui: &mut Ui) {
    row(
        ui,
        "dlss_rr_model",
        || {
            if mode() == 0 {
                word("needs_dlss")
            } else if !RR.get() {
                word("needs_rr")
            } else {
                model_word(&RR_MODEL_KEYS, RR_MODEL.get())
            }
        },
        |dir| {
            if mode() == 0 || !RR.get() {
                return;
            }
            let ids: Vec<i32> = RR_MODEL_KEYS.iter().map(|k| k.0).collect();
            RR_MODEL.set(cycle(&ids, RR_MODEL.get(), dir, |id| bit(RR_MODELS.get(), id)));
        },
        false,
    );
}

fn dlss5_rows(ui: &mut Ui) {
    row(ui, "dlss5", || (if DLSS5.get() { "on" } else { "off" }.into(), 0), |_| DLSS5.set(!DLSS5.get()), true);
    {
        row(
            ui,
            "dlss5_intensity",
            || if DLSS5.get() { ("percent".into(), (DLSS5_INTENSITY.get() * 100.0).round() as i64) } else { word("needs_dlss5") },
            |dir| {
                if !DLSS5.get() {
                    return;
                }
                let at = INTENSITIES
                    .iter()
                    .position(|&v| (v - DLSS5_INTENSITY.get()).abs() < 0.01)
                    .unwrap_or(1) as i32;
                DLSS5_INTENSITY.set(INTENSITIES[(at + dir).rem_euclid(INTENSITIES.len() as i32) as usize]);
            },
            false,
        );
    }
}

fn reflex_rows(ui: &mut Ui) {
    row(
        ui,
        "reflex",
        || (["off", "on", "reflex_boost"][REFLEX.get().clamp(0, 2) as usize].into(), 0),
        |dir| REFLEX.set((REFLEX.get() + dir).rem_euclid(3)),
        false,
    );
    ui.row(S::row().gap(3.0), |ui| {
        ui.row(S::row().w(84.0), |_| {});
        ui.text_bind_styled(S::default().class("dim").max_w(260.0), |_, t| {
            let ms = LATENCY.get();
            if REFLEX.get() == 0 || ms <= 0.0 {
                t.set("video.base.reflex.latency_none", &[]);
            } else {
                t.set("video.base.reflex.latency", &[Arg::Text(&format!("{ms:.1}"))]);
            }
        });
    });
}

fn frame_gen_row(ui: &mut Ui) {
    if FRAME_GEN_OK.get() > 0 {
        row(ui, "frame_gen", || (if FRAME_GEN.get() { "on" } else { "off" }.into(), 0), |_| FRAME_GEN.set(!FRAME_GEN.get()), false);
        return;
    }
    ui.row(S::row().gap(3.0).center(), |ui| {
        ui.text_styled(S::default().w(84.0).no_wrap(), "video.base.frame_gen", &[]);
        ui.text_bind_styled(S::default().class("dim").max_w(260.0), |_, t| {
            let why = FRAME_GEN_WHY.get();
            t.set(&format!("video.base.frame_gen.why_{}", if why.is_empty() { "none" } else { &why }), &[]);
        });
    });
}

pub fn register(r: &mut Registry) {
    crate::developer::video(r.config(&AUTO).bool(false));
    r.client_frame(follow_auto);
    r.menu(&SCREEN).screen(|ui| {
        let tabs = crate::video::tabs();
        crate::window::window_tabbed(ui, S::column().pad(8.0).gap(3.0), "video.base.dlss.title", &tabs, |ui| {
            crate::video_costs::top_line(ui, &SCREEN, measured_rows, |_| None);
            ui.row(S::row().gap(3.0), |ui| {
                ui.row(S::row().w(84.0), |_| {});
                ui.text_bind_styled(S::default().class("dim").max_w(260.0), |_, t| {
                    t.set("video.base.dlss.name", &[Arg::Text(&NAME.get())]);
                });
            });
            // Every row stays in its place whatever the values (settings-menu, 12-02: rows
            // came and went with the mode, and the ones under them jumped); one that doesn't apply
            // now says what it waits for. Only what the GPU has decides which rows there are.
            mode_row(ui);
            if MODELS.get() != 0 {
                model_row(ui);
            }
            if RR_OK.get() {
                rr_row(ui);
                if RR_MODELS.get() != 0 {
                    rr_model_row(ui);
                }
            }
            if DLSS5_OK.get() {
                dlss5_rows(ui);
            }
            if REFLEX_OK.get() {
                reflex_rows(ui);
            }
            frame_gen_row(ui);
        });
    });
}
