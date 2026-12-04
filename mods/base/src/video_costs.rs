//! What each quality setting costs on this machine, on its own row of the Video tabs (Ronald,
//! 11-06: "attach an estimated FPS or how much it costs, for each setting, because that often
//! gives you a better indication of like what to turn on and off"; his picks: the measuring offered
//! once, each cost against the row's cheapest value).
//!
//! - A top line on every tab: the GPU's milliseconds a frame, the frames a second and the whole
//!   frame's milliseconds, live (the engine's GPU timestamps, `ClientState::gpu_ms`), and what a
//!   change waiting for a restart will cost.
//! - On each row, what its value costs over the cheapest: measured on this GPU (plain), or estimated
//!   from the table (`≈`); amber past 1 ms or a tenth of the frame.
//! - Measuring (`Measure costs`, or `/videocosts all` for a script): with the world behind the
//!   menu, each row that applies at once steps through its values, settles, and the GPU time is
//!   averaged; then it goes back. The costs are kept per GPU, picture size and view distance
//!   (`video_costs`), so another machine or window measures again. Rows read at start (the HDR
//!   world, anti-aliasing, render scale, shadow detail) keep the table's estimate.
//! - The table (`TABLE`): our own sweep on the PC's RTX 5090 at 1920x1080 and the Pixel 10 (Android),
//!   scaled to this machine by the pixels drawn and the kind of GPU.

use std::sync::Mutex;

use weft_sdk::*;

/// A row as the sweep measures it: its key (`video.base.<key>`), its values, how to read and set it,
/// and how long it takes to settle after a change (seconds: new shaders, shadow maps, particles).
pub struct Measured {
    pub key: &'static str,
    pub values: Vec<f64>,
    pub get: fn() -> f64,
    pub set: fn(f64),
    pub settle: f32,
}

/// Which tab's rows a sweep measures.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Video,
    Extra,
    Fantasy,
    Dlss,
}

/// What was measured, and where: `<signature>##key=value:ms;...`.
static COSTS: TextConfig = TextConfig::named("video_costs");
/// The measuring was offered once (Ronald: "Offer once").
static OFFERED: Config<bool> = Config::named("video_costs_offered");
static GPU_NAME: TextConfig = TextConfig::named("core:gpu_name");
static GPU_CLASS: Config<i32> = Config::named("core:gpu_class");
static VIEW: Config<i32> = Config::named("core:view_distance");
static RENDER_SCALE: Config<f32> = Config::named("core:render_scale");
static VSYNC: Config<bool> = Config::named("core:vsync");
static FPS_LIMIT: Config<i32> = Config::named("core:fps_limit");

/// The cost of a row's value over its cheapest at 1920x1080 on the PC's RTX 5090 (ms; Max preset
/// around it, the base game's PC sweep `/videocosts measure` and the benches of 11-06), and on the
/// Pixel 10 at the Phone preset (ms, Android's numbers; NaN: not measured there, scaled from the PC).
/// Rows read at start come from paired runs.
const TABLE: &[(&str, f64, f64, f64)] = &[
    // key, value, PC ms, Pixel ms. The PC's from the sweep at mc_forest noon, view 32, the rest of
    // Max around it, after the traced light's view-32 work (dev 16878e62; tester-tools/temporal-aa/
    // costs_sweep5.txt, 11-06: ±0.02-0.04 ms a value; before it traced shadows cost 4.1 and 11.0 ms).
    // Rows it found nothing for there (fireflies by night, contact shadows under trees, the mist in
    // fog) cost where they show, which a player's own measuring finds.
    ("shadows", 1.0, 0.28, f64::NAN),
    ("shadows", 2.0, 0.49, f64::NAN),
    ("reflect", 2.0, 0.12, f64::NAN),
    ("volume", 2.0, 0.13, f64::NAN),
    ("mist_volume", 2.0, 0.08, f64::NAN),
    ("rt_shadows", 1.0, 0.70, f64::NAN),
    ("rt_shadows", 2.0, 2.02, f64::NAN),
    ("rt_reflections", 1.0, 0.11, f64::NAN),
    // Contact shadows (material-maps mm17t, 11-28: 5090 alone, 1080p, a wall's foot and the open
    // floor beside it, reflections on and off): off 3.41-3.59 ms, low 3.31, on 3.40-3.51, under the
    // run's ±0.06 ms noise; shown as that much.
    ("contact", 1.0, 0.05, f64::NAN),
    ("contact", 2.0, 0.05, f64::NAN),
    // From paired benches (11-06): TAA +0.07-0.10 ms on the PC; on the Pixel the motion image cost
    // its world pass 9 ms and the resolve 2.4 (Android).
    ("aa", 1.0, 0.09, 11.4),
    ("aa", 2.0, 0.07, 2.4),
    // Look's HDR numbers (+0.1-0.24 ms at 3456 wide), an estimate at 1080p.
    ("hdr", 1.0, 0.15, f64::NAN),
    // Far detail: 4 is the most the engine draws (12 was clamped to 4, so fdb12's +0.33 ms over 4,
    // 11-06, was noise or another change). 2 and 3 under 4 not measured yet: no cost shown.
    // Fine ring past blocks, measured (gland rc2, 12-03: 5090 alone, dev 1d62916f1 after the ring's
    // quad budget, 1920x1080, Max raster, seed 1, view 32, popDUg, far cache cleared per arm). Over
    // ring 0, the mean of the frame medians of the four steady legs (fly, flyback, sprint,
    // sprintback): 32 +0.46 (+0.18 to +0.83), 64 +0.61 (+0.31 to +1.05), 96 +0.67 (+0.36 to +1.15).
    // The 5x and 20x legs are load-bound and swing either way (20x: ring 0 the slowest, -1.06 to
    // -1.32), so they are left out. Before: estimates 0.23 / 0.47 / 0.70 from br3's 96 alone.
    ("far_block_ring", 32.0, 0.46, f64::NAN),
    ("far_block_ring", 64.0, 0.61, f64::NAN),
    ("far_block_ring", 96.0, 0.67, f64::NAN),
    // The light through leaves (Trees, 11-06): an estimate, not yet measured. A few ALU ops and an
    // exp per leaf pixel, no texture or shadow lookup (it reuses the face's sun reach).
    ("leaf_light", 1.0, 0.02, f64::NAN),
    // Our path tracing denoiser over its raw light (pt-denoisers, PC ptd_rrt3, 11-06: +0.4-0.6 ms
    // at 1280x720, scaled by the pixels). Only while path tracing runs; nothing without it, which a
    // player's own measuring shows.
    ("pt_denoiser", 1.0, 1.1, f64::NAN),
    // CPU at start (compiling behind), no frame time.
    ("rt_prewarm", 1.0, 0.0, f64::NAN),
    // The path tracer's lamps (stage 2, 11-26): their own light, at the bounce's surface too, and
    // their draws reused. All three together measured on the 3060 laptop at 1080p (cold
    // blocklight_ab, s2o, dev d559e063f against 5ef3e4f0b): pt_trace +1.46 ms in the cave
    // (1.67 -> 3.13) and +2.02 ms in the hall (5.35 -> 7.37), about the plan's +2-3 ms; the
    // whole frame moved less than its run-to-run noise. The split between the rows is still the
    // plan's (the light itself a few ALU ops a draw, the bounce a second draw and shadow ray, the
    // reuse three reservoir reads and a write), in the table's PC units; a player's own
    // measuring finds each. The strengths cost the same.
    ("pt_emissive", 1.0, 0.1, f64::NAN),
    ("pt_emissive", 2.0, 0.1, f64::NAN),
    ("pt_emissive", 4.0, 0.1, f64::NAN),
    ("pt_bounce_lights", 1.0, 0.35, f64::NAN),
    ("pt_restir", 1.0, 0.2, f64::NAN),
    // The radiance cache filled from the bounce's surface (11-26, stage 3): one more ray and the
    // sun's shadow ray at its end, by whole 8 x 8 tiles. Measured on the 3060 laptop at 1080p (s3n,
    // a2ccdca27, one run): pt_trace +0.27 ms (cave) and +0.48 (hall) at few, one tile in 16; +1.19
    // and +1.87 at many, one in 4. In the table's PC units at stage 2's ratio (its 1.5-2 laptop
    // ms stood as 0.65 here).
    ("pt_cache_fill", 1.0, 0.18, f64::NAN),
    ("pt_cache_fill", 2.0, 0.7, f64::NAN),
    // The mist's banks walked per pixel (11-24): an estimate until the PC's bench at Max, 16 steps
    // a pixel each with a noise, a ground-map read and the shadow maps' taps, where there is mist.
    ("mist_banks", 1.0, 0.4, f64::NAN),
    // Not yet measured: a guess from the reflections' own row (0.12 ms with water on most of the
    // screen), in rain with wet ground filling the picture; nothing when dry.
    ("wet_mirror", 1.0, 0.12, f64::NAN),
    // Material maps (11-27): estimates until the PC's sweep, with a close-up of mapped blocks filling
    // the screen; nothing where no texture has maps (a player's own measuring shows it). Normals:
    // one filtered read a pixel; the shine: one read and the GGX sun (its shadow is shared);
    // parallax: 16 (low), 32 with a 4-step shadow (high), 64 with 8 (ultra) height reads a pixel
    // out to 16, 24 and 32 blocks.
    ("mat_normals", 1.0, 0.03, f64::NAN),
    ("mat_specular", 1.0, 0.05, f64::NAN),
    ("mat_pom", 1.0, 0.15, f64::NAN),
    ("mat_pom", 2.0, 0.35, f64::NAN),
    ("mat_pom", 3.0, 0.8, f64::NAN),
    // Path traced (mm14b, the 5090 alone at 1920x1080, the demo's ice cave, nave and storeroom, the
    // worst of the three): the subsurface's back ray 0.27 (ice cave; 0.06-0.15 elsewhere); the maps at
    // the bounce and reflection hits 0.30 (nave; storeroom 0.22, where they cost 4.6 before the
    // bounce read them two mips coarser and the cache's bounce none, d62).
    ("mat_sss", 1.0, 0.27, f64::NAN),
    // Texel by texel walks fewer cells than the even steps: about the same.
    ("mat_pom_sharp", 1.0, 0.0, f64::NAN),
    ("mat_pom_sharp", 2.0, 0.0, f64::NAN),
    ("pt_mat_maps", 1.0, 0.3, f64::NAN),
    // Built once as the textures load: nothing a frame.
    ("alpha_coverage", 1.0, 0.0, f64::NAN),
    ("alpha_coverage", 2.0, 0.0, f64::NAN),
];

/// The 5090 at 1920x1080 against this machine: the pixels the world is drawn at, and how much
/// slower the GPU is likely to be (a rough guess by its kind: the estimates say `~`).
fn scale(window: [u32; 2]) -> f64 {
    let s = RENDER_SCALE.get();
    let s = if s > 0.0 { s as f64 } else { 1.0 };
    let pixels = window[0] as f64 * window[1] as f64 * s * s / (1920.0 * 1080.0);
    let name = GPU_NAME.get().to_lowercase();
    let slower = if name.contains("5090") || name.contains("4090") {
        1.0
    } else if name.contains("apple") {
        if name.contains("max") || name.contains("ultra") {
            3.0
        } else if name.contains("pro") {
            5.0
        } else {
            10.0
        }
    } else {
        match GPU_CLASS.get() {
            1 => 15.0,
            2 => 3.0,
            3 => 30.0,
            _ => 4.0,
        }
    };
    pixels.max(0.05) * slower
}

fn on_phone() -> bool {
    cfg!(target_os = "android") || weft_sdk::client::launch_option("fake-gpu").as_deref() == Some("phone")
}

/// Where the measured costs hold: the GPU, the window's size, the render scale and the view.
fn signature(window: [u32; 2]) -> String {
    format!("{}|{}x{}|s{:.2}|v{}", GPU_NAME.get(), window[0], window[1], RENDER_SCALE.get(), VIEW.get())
}

/// A cost on a row.
#[derive(Clone, Copy, Debug)]
pub enum Cost {
    Measured(f64),
    Estimate(f64),
    None,
}

/// Between the signature (which holds `|`) and the costs.
const SEP: &str = "##";

/// The measured costs, parsed once per change of the setting: (the setting, its signature, and
/// key, value, ms).
type Parsed = (String, String, Vec<(String, f64, f64)>);
static PARSED: Mutex<Parsed> = Mutex::new((String::new(), String::new(), Vec::new()));

fn measured(window: [u32; 2], key: &str, value: f64) -> Option<f64> {
    let raw = COSTS.get();
    let mut p = PARSED.lock().unwrap();
    if p.0 != raw {
        let (sig, rest) = raw.split_once(SEP).unwrap_or(("", ""));
        let costs = rest
            .split(';')
            .filter_map(|e| {
                let (k, ms) = e.split_once(':')?;
                let (key, v) = k.split_once('=')?;
                Some((key.to_string(), v.parse().ok()?, ms.parse().ok()?))
            })
            .collect();
        *p = (raw.clone(), sig.to_string(), costs);
    }
    if p.1 != signature(window) {
        return None;
    }
    p.2.iter()
        .find(|c| c.0 == key && (c.1 - value).abs() < 1e-6)
        .map(|c| c.2)
}

/// The table's estimate for this machine.
fn estimate(window: [u32; 2], key: &str, value: f64) -> Option<f64> {
    let (_, _, pc, phone) = TABLE
        .iter()
        .find(|t| t.0 == key && (t.1 - value).abs() < 1e-6)?;
    if on_phone() && !phone.is_nan() {
        return Some(*phone);
    }
    Some(pc * scale(window))
}

/// What `key` at `value` costs over its cheapest here: measured, else estimated.
pub fn cost(window: [u32; 2], key: &str, value: f64) -> Cost {
    // A feature's row (`video.rs`' `FEATURES`): its parts' costs at that step over its Low step's,
    // measured when every part was.
    if let Some(low) = crate::video::feature_parts(key, 0) {
        let Some(at) = (value >= 0.0)
            .then(|| crate::video::feature_parts(key, value as usize))
            .flatten()
        else {
            return Cost::None;
        };
        let (mut ms, mut all_measured, mut any) = (0.0, true, false);
        for (parts, sign) in [(at, 1.0), (low, -1.0)] {
            for (k, v) in parts {
                match cost(window, k, v) {
                    Cost::Measured(m) => {
                        ms += sign * m;
                        any = true;
                    }
                    Cost::Estimate(m) => {
                        ms += sign * m;
                        any = true;
                        all_measured = false;
                    }
                    Cost::None => {}
                }
            }
        }
        return match (any, all_measured) {
            (false, _) => Cost::None,
            (true, true) => Cost::Measured(ms.max(0.0)),
            (true, false) => Cost::Estimate(ms.max(0.0)),
        };
    }
    if let Some(ms) = measured(window, key, value) {
        return Cost::Measured(ms);
    }
    match estimate(window, key, value) {
        Some(ms) => Cost::Estimate(ms),
        None => Cost::None,
    }
}

/// The frame as it goes, smoothed over about a second: GPU ms, whole frame ms, fps.
static LIVE: Mutex<[f32; 3]> = Mutex::new([0.0; 3]);

/// The window's size as the last frame had it (a screen's bindings see none).
static WINDOW: Mutex<[u32; 2]> = Mutex::new([0, 0]);

fn window() -> [u32; 2] {
    *WINDOW.lock().unwrap()
}

/// The GPU's ms a frame now, smoothed.
pub fn live_gpu() -> f64 {
    LIVE.lock().unwrap()[0] as f64
}

/// A sweep in progress: its rows, the (row, value) steps, the step it is at, how long it has
/// settled or measured, the sum of GPU ms measured, what each step gave, and each row's value
/// before it.
struct Sweep {
    rows: Vec<Measured>,
    steps: Vec<(usize, f64)>,
    at: usize,
    measuring: bool,
    secs: f32,
    frames: u32,
    sum: f64,
    sum2: f64,
    /// Each step's mean GPU ms and its standard error.
    results: Vec<(f64, f64)>,
    before: Vec<f64>,
    window: [u32; 2],
    /// Vsync and the frame cap before the sweep, which measures with both off (`start`).
    pace: (bool, i32),
}

static SWEEP: Mutex<Option<Sweep>> = Mutex::new(None);

/// What a sweep of `rows` takes, seconds.
pub fn sweep_secs(rows: &[Measured]) -> f32 {
    rows.iter()
        .map(|r| r.values.len() as f32 * (r.settle + MEASURE_SECS))
        .sum()
}

/// How long each value is measured: long enough that a few tenths of a millisecond stand out of a
/// frame's own spread (the PC's sweep: ±0.4 ms between frames under traced shadows).
const MEASURE_SECS: f32 = 0.8;

/// Starts measuring `rows` (none while one runs).
pub fn start(rows: Vec<Measured>, window: [u32; 2]) {
    let mut s = SWEEP.lock().unwrap();
    if s.is_some() || rows.is_empty() {
        return;
    }
    let steps = rows
        .iter()
        .enumerate()
        .flat_map(|(i, r)| r.values.iter().map(move |&v| (i, v)))
        .collect();
    let before = rows.iter().map(|r| (r.get)()).collect();
    // Measured uncapped: under a frame cap (Low's and Medium's 60) or vsync a laptop GPU lowers its
    // clocks between frames, and the same work reads up to 1.7x slower (the 3060 laptop, 11-29:
    // Max 2.55 ms uncapped, 4.21 ms at 60). Both go back in `finish`.
    let pace = (VSYNC.get(), FPS_LIMIT.get());
    VSYNC.set(false);
    FPS_LIMIT.set(0);
    weft_sdk::info!(
        "video costs: measuring {} rows, uncapped (vsync {}, frame cap {} until done)",
        rows.len(),
        if pace.0 { "on" } else { "off" },
        pace.1
    );
    *s = Some(Sweep {
        rows,
        steps,
        at: 0,
        measuring: false,
        secs: 0.0,
        frames: 0,
        sum: 0.0,
        sum2: 0.0,
        results: Vec::new(),
        before,
        window,
        pace,
    });
    OFFERED.set(true);
}

/// Measuring now: (step, steps).
pub fn progress() -> Option<(usize, usize)> {
    SWEEP
        .lock()
        .unwrap()
        .as_ref()
        .map(|s| (s.at, s.steps.len()))
}

/// Each frame: the live numbers, and a sweep's next bit.
fn frame(c: &Client) {
    let st = c.state();
    *WINDOW.lock().unwrap() = st.window;
    let dt = st.dt.clamp(0.0, 0.5);
    {
        let mut l = LIVE.lock().unwrap();
        let k = (dt * 2.0).min(1.0);
        let now = [st.gpu_ms, st.frame_ms, st.fps];
        for i in 0..3 {
            l[i] = if l[i] == 0.0 { now[i] } else { l[i] + (now[i] - l[i]) * k };
        }
    }
    let mut guard = SWEEP.lock().unwrap();
    let Some(s) = guard.as_mut() else { return };
    if s.at >= s.steps.len() {
        finish(s);
        *guard = None;
        return;
    }
    let (row, value) = s.steps[s.at];
    if !s.measuring && s.secs == 0.0 && s.frames == 0 {
        // A new row: the one before back as it was.
        if s.at > 0 && s.steps[s.at - 1].0 != row {
            let prev = s.steps[s.at - 1].0;
            (s.rows[prev].set)(s.before[prev]);
        }
        (s.rows[row].set)(value);
    }
    s.secs += dt;
    s.frames += 1;
    if !s.measuring {
        if s.secs >= s.rows[row].settle && s.frames >= 10 {
            (s.measuring, s.secs, s.frames, s.sum, s.sum2) = (true, 0.0, 0, 0.0, 0.0);
        }
        return;
    }
    s.sum += st.gpu_ms as f64;
    s.sum2 += (st.gpu_ms as f64).powi(2);
    if s.secs >= MEASURE_SECS && s.frames >= 30 {
        let n = s.frames as f64;
        let mean = s.sum / n;
        let var = (s.sum2 / n - mean * mean).max(0.0);
        s.results.push((mean, (var / n).sqrt()));
        (s.measuring, s.secs, s.frames, s.sum, s.sum2) = (false, 0.0, 0, 0.0, 0.0);
        s.at += 1;
    }
}

/// The sweep's costs kept (each over its row's first value), and every row as it was.
fn finish(s: &mut Sweep) {
    for (i, r) in s.rows.iter().enumerate() {
        (r.set)(s.before[i]);
    }
    VSYNC.set(s.pace.0);
    FPS_LIMIT.set(s.pace.1);
    let sig = signature(s.window);
    // What is kept already for this signature, the sweep's rows replaced.
    let keys: Vec<&str> = s.rows.iter().map(|r| r.key).collect();
    let raw = COSTS.get();
    let mut kept: Vec<String> = Vec::new();
    if let Some(rest) = raw.strip_prefix(&format!("{sig}{SEP}")) {
        kept.extend(
            rest.split(';')
                .filter(|e| !e.is_empty())
                .filter(|e| e.split_once('=').is_none_or(|(k, _)| !keys.contains(&k)))
                .map(str::to_string),
        );
    }
    for (i, r) in s.rows.iter().enumerate() {
        let got: Vec<(f64, (f64, f64))> = s
            .steps
            .iter()
            .zip(&s.results)
            .filter(|(st, _)| st.0 == i)
            .map(|(st, m)| (st.1, *m))
            .collect();
        // Against the row's first value, its Off or least (Ronald: "Against Off").
        let Some(&(_, (base, base_se))) = got.first() else { continue };
        for (v, (ms, se)) in got {
            // Within twice the two means' error it is the frame's own spread, not a cost.
            let d = ms - base;
            let noise = 2.0 * (se * se + base_se * base_se).sqrt();
            let cost = if d > noise { d } else { 0.0 };
            weft_sdk::info!("video cost: {} {} {:.3} ms (frame {:.3} ms ±{:.3})", r.key, v, cost, ms, se);
            kept.push(format!("{}={}:{:.3}", r.key, v, cost));
        }
    }
    COSTS.set(&format!("{sig}{SEP}{}", kept.join(";")));
    weft_sdk::info!("video costs: done ({sig})");
}

/// A row's cost, after its value, at text size `t`; what `note` gives in its place (a value
/// waiting for the next start, a row the Minecraft look turns off).
pub fn cost_cell(ui: &mut Ui, t: f32, key: &'static str, get: fn() -> f64, note: fn(&str) -> Option<&'static str>) {
    ui.text_bind_styled(
        S::default()
            .w(crate::settings_ui::cost_w(t))
            .scale(t)
            .no_wrap(),
        move |_, out| {
            if let Some(k) = note(key) {
                out.set(k, &[]);
                return;
            }
            let window = window();
            let frame = LIVE.lock().unwrap()[0].max(0.1) as f64;
            let (ms, measured) = match cost(window, key, get()) {
                Cost::Measured(ms) => (ms, true),
                Cost::Estimate(ms) => (ms, false),
                Cost::None => {
                    out.set("video.base.cost.none", &[]);
                    return;
                }
            };
            // A traced row measuring leaves out here (RTX off): "—" in place of the table's guess.
            if !measured && crate::video::traced_measurable(key) == Some(false) {
                out.set("video.base.cost.needs_rtx", &[]);
                return;
            }
            if ms < 0.005 {
                out.set("video.base.cost.none", &[]);
                return;
            }
            let high = ms >= 1.0 || ms > frame * 0.1;
            let shown = if ms >= 10.0 {
                format!("{ms:.0}")
            } else if ms >= 1.0 {
                format!("{ms:.1}")
            } else {
                format!("{ms:.2}")
            };
            let key = match (measured, high) {
                (true, false) => "video.base.cost.measured",
                (true, true) => "video.base.cost.high",
                (false, false) => "video.base.cost.estimate",
                (false, true) => "video.base.cost.high_estimate",
            };
            out.set(key, &[Arg::Text(&shown)]);
        },
    );
}

/// The tab's measuring line, one row at text size `t`: the GPU's time now (and after a restart,
/// `after`), or how far a measuring is, and the Measure button for `rows`, amber until the costs
/// were measured once (it was a second row asking "Measure now / Not now", settings-menu round 2,
/// 12-02: the header took half the window). How long it takes is in the button's tooltip.
pub fn measure_line(ui: &mut Ui, t: f32, rows: fn() -> Vec<Measured>, after: fn([u32; 2]) -> Option<f64>) {
    let secs = sweep_secs(&rows()).ceil() as i64;
    // Left, as the rows under it, with the button over their costs.
    ui.row(S::row().gap(crate::settings_ui::gap(t)), move |ui| {
        // 8 short of the costs: a gap before the button however long the line (it wraps in ru).
        let w = crate::settings_ui::before_cost_w(t) - 8.0 * t;
        ui.text_bind_styled(S::default().scale(t).w(w), move |_, out| {
            if let Some((at, n)) = progress() {
                out.set("video.base.cost.measuring", &[Arg::Int(at as i64 + 1), Arg::Int(n as i64)]);
                return;
            }
            let l = *LIVE.lock().unwrap();
            let gpu = format!("{:.1}", l[0]);
            let fps = format!("{:.0}", l[2]);
            match after(window()) {
                Some(d) if d.abs() >= 0.05 => {
                    let then = format!("{:.1}", (l[0] as f64 + d).max(0.0));
                    out.set("video.base.cost.gpu_after", &[Arg::Text(&gpu), Arg::Text(&fps), Arg::Text(&then)]);
                }
                _ => out.set("video.base.cost.gpu", &[Arg::Text(&gpu), Arg::Text(&fps)]),
            }
        });
        ui.row(S::row().w(8.0 * t - crate::settings_ui::gap(t)), |_| {});
        let s = S::default()
            .selected(!OFFERED.get())
            .tooltip_args("video.base.cost.measure_tip", &[Arg::Int(secs)]);
        crate::settings_ui::button(ui, t, "video.base.cost.measure", s, move |c| {
            start(rows(), window());
            c.client().rebuild_screen();
        });
    });
}

pub fn register(r: &mut Registry, all: fn(Tab) -> Vec<Measured>) {
    r.text_config(&COSTS, "");
    crate::developer::video(r.config(&OFFERED).bool(false));
    r.client_frame(frame);
    // For a script or a curious player: `/videocosts video|extra|fantasy|dlss|all`, the
    // costs in the log (`video cost: <key> <value> <ms>`).
    static ALL: std::sync::OnceLock<fn(Tab) -> Vec<Measured>> = std::sync::OnceLock::new();
    let _ = ALL.set(all);
    r.client_command("videocosts", "<what:word(video,extra,fantasy,dlss,all)>", |cmd| {
        let Some(all) = ALL.get() else { return };
        let rows = match cmd.text("what").unwrap_or("all") {
            "video" => all(Tab::Video),
            "extra" => all(Tab::Extra),
            "fantasy" => all(Tab::Fantasy),
            "dlss" => all(Tab::Dlss),
            _ => [Tab::Video, Tab::Extra, Tab::Fantasy, Tab::Dlss]
                .into_iter()
                .flat_map(all)
                .collect(),
        };
        let secs = sweep_secs(&rows).ceil() as i64;
        start(rows, window());
        cmd.reply("video.base.cost.started", &[Arg::Int(secs)]);
    })
    .permission(permission::EVERYONE);
}
