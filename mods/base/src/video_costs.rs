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
/// around it, the base game's PC sweep `/videocosts measure` and the benches of 11-06), on the
/// 3060 laptop (the Medium benchmark, 1920x1080), and on the phones at their screens: the Pixel 10
/// at the Phone preset and the Infinix (Android's numbers). NaN: not measured there, scaled from
/// the 5090 (`scale`).
/// Rows read at start come from paired runs.
const TABLE: &[(&str, f64, f64, f64, f64, f64, f64)] = &[
    // key, value, then ms on: the PC's 5090 at 1920x1080, the 3060 laptop at 1920x1080, the Pixel 10
    // and the Infinix at their screens, and the Galaxy A22 (NaN: not measured there, scaled from the 5090).
    // The A22 (Mali-G52) has no GPU timestamps: its column is whole-frame medians from SurfaceFlinger,
    // the row on against off, one run each, at its 90 Hz (so whole steps of 11.1 ms; frame-time based). The PC's from the sweep at mc_forest noon, view 32, the rest of
    // Max around it, after the traced light's view-32 work (dev 16878e62; tester-tools/temporal-aa/
    // costs_sweep5.txt, 11-06: ±0.02-0.04 ms a value; before it traced shadows cost 4.1 and 11.0 ms).
    // Rows it found nothing for there (fireflies by night, contact shadows under trees, the mist in
    // fog) cost where they show, which a player's own measuring finds.
    // setting-costs sc1 (12-04, the 5090 alone, dev 77dd394c3 + abf1aca60, seed 1 spawn at noon,
    // Max, `/videocosts all`, ±0.002-0.006 ms a value): what this newer pack costs where it shows
    // at noon in the open. Rerun uncapped as sc1c (12-04, 43ee2ce3c, 175-205 fps): within 0.06 ms
    // of the run held at 60 by vsync, so the 5090 keeps its clocks there; sc1c's numbers stand.
    // Its own split by pass: shadows +0.20 shadow pass +0.21 world; a bench pair
    // (check_shadows_0/2) read +0.44 (shadow pass +0.20, world +0.21).
    // The 3060 laptop (bliss-medium lap_vc1, 12-04: build 274a30d22, 1920x1080, scale 1.0, view 8,
    // `/videocosts all` uncapped; the GPU at 86 C throttled to ~1250 MHz, as it always runs). Its
    // frame drifted 24 -> 40 ms over the sweep, so rows that read +1.5 ms at one step and nothing at
    // the next (fire, biome_air, fireflies by day, sparkle, wind_life) are left NaN; only rising,
    // paired steps went in. dlss's +16.8 at DLAA left out (the upscaler's own row).
    // setting-costs vc5 (12-05, the 5090 alone, dev c340271b0, seed 1 spawn at noon, Max,
    // `/videocosts all` uncapped at 257 fps, ±0.002-0.004 ms a value; tester-tools/bliss-medium/
    // vc_5090.txt): the rows it sees at noon in the open refreshed (shadows, shadow_warp, dof,
    // bloom_levels, cloud_res, leaf_holes, far_detail, clouds, fire, and the view and land benches);
    // rows that cost only where they show (water, mist, fog, close-ups, rain) read nothing there and
    // keep their earlier numbers. vc5's cloud_shadows read the frame 1.14 ms slower with them off;
    // cloud-cost's 4ec13e220 fixed that, so the cloud rows were benched again on the shipping build
    // (vc6b, 12-05: 700db250d = dev c291ae77a, the 5090 alone, Max, uncapped, off/on/on/off pairs, each
    // pair within 0.01 ms): soft clouds +0.80 ms at noon (3.10 -> 3.90), +0.99 at low sun; cloud
    // shadows +0.21 at noon (3.69 -> 3.90), +0.32 at low sun. The table keeps noon, as the laptop's.
    // The Infinix column is stale: that phone is gone, and its numbers came from builds since
    // changed. Ronald's phone is now the A22: its column, the last, by frame time (no GPU timestamps).
    // The 3060 laptop again (vc3, 12-05: 700db250d = dev c291ae77a + this table, 1920x1080, Medium,
    // view 8, the imported save's spawn at noon, `/videocosts all` uncapped, ±0.03-0.07 ms a value).
    // lap_vc1 (12-04) had run inside the save's saved-LOD rebuild (all cores for ~770 s, then the
    // server stalled 5+ min), its frame drifting 27 -> 49 ms; vc3 waited both out (rebuild done at
    // 783 s, sweep at 1250-1393 s, frame 30 -> 27 ms). Every 3060 value is from vc3; rows it saw
    // nothing for at the spawn (dof: launched --no-dof; parallax with no mapped close-up; water
    // reflections, volume, far shade, light through leaves) are NaN, the 5090 scaled.
    // View over 4 and land over none benched after it (view 4 24.12 ms, 6 26.89, 8 27.13, 12 28.87;
    // land 0 24.43, 64 30.11, 128 27.59: 64 read slower than 128, its far tiles still settling, so
    // left out).
    ("shadows", 1.0, 0.39, 4.78, f64::NAN, f64::NAN, f64::NAN),
    ("shadows", 2.0, 0.43, 5.11, f64::NAN, f64::NAN, f64::NAN),
    ("shadow_warp", 1.0, 0.11, 1.78, f64::NAN, f64::NAN, f64::NAN),
    // The render scale at 100% over 50%: on the 5090 Low (50%) and Medium (100%, its view, land
    // and features a step up too) differed by 0.10 ms in all, so the passes are not bound by the
    // pixels there; the Infinix (android-shaders 12-04, plain look, Low): 50% 75.4 ms, 100% 159.9.
    // The A22 (a22-frame-profile 12-04, dev 9dff4a007, Minecraft look, pc_a22's slope view): 50% 77.3 ms,
    // 100% 176.9.
    ("render_scale", 1.0, 0.10, f64::NAN, f64::NAN, 85.0, 99.6),
    ("dof", 1.0, 0.04, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("dof", 2.0, 0.07, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("far_ao", 1.0, f64::NAN, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("far_ao", 2.0, 0.03, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("bloom_levels", 1.0, 0.11, 1.76, f64::NAN, f64::NAN, f64::NAN),
    ("bloom_levels", 2.0, 0.14, 1.79, f64::NAN, f64::NAN, f64::NAN),
    ("bloom", 2.0, 0.0, 0.16, f64::NAN, f64::NAN, f64::NAN),
    // Full-size clouds over half-size (cloud_res 2 is the half, the row's cheapest).
    ("cloud_res", 1.0, 0.35, 1.63, f64::NAN, f64::NAN, f64::NAN),
    // The one fog's march at full size over half (fog_res 2 is the half, the row's cheapest; effects-cost 12-05,
    // 3501986d4 at Medium, the fog's own passes: 5090 fx3 full 0.43-0.55 ms, half 0.11-0.14 + 0.05 upsample
    // (whole frame 0.27-0.37 less); 3060 fx_lap4 on the imported save full 5.3-6.8 ms, half 1.8-2.5
    // (whole frame 3.4-4.8 less, spawn's clocks moved so its arms were left out of the frame figure).
    ("fog_res", 1.0, 0.32, 3.9, f64::NAN, f64::NAN, f64::NAN),
    // The bloomy fog's bank march in all 8 steps over 4 (bloomy_fog_res 2 is the 4, the row's cheapest;
    // bloomy-fog-detail 12-05, be8400cb4 at Medium, the last post pass at dawn and night: 5090 fx12 0.29 -> 0.23-0.24 ms;
    // 3060 fx_lap11 on the imported save 3.38-3.59 -> 2.73-2.88 ms; none at dry noon, where the march is skipped).
    ("bloomy_fog_res", 1.0, 0.06, 0.68, f64::NAN, f64::NAN, f64::NAN),
    ("cloud_shadows", 1.0, 0.21, 2.02, f64::NAN, f64::NAN, f64::NAN),
    ("leaf_holes", 1.0, 0.03, 0.15, f64::NAN, f64::NAN, f64::NAN),
    ("far_detail", 3.0, 0.03, 0.11, f64::NAN, f64::NAN, f64::NAN),
    ("far_detail", 4.0, 0.07, 0.20, f64::NAN, f64::NAN, f64::NAN),
    // The soft clouds (Fantasy's Clouds): the most of any row, in every pass (vc5: shadows +0.30,
    // translucent +0.37; 2.40 at sc1 before cloud-cost's cuts; vc6b on the shipping build 0.80).
    ("clouds", 1.0, 0.80, 2.79, f64::NAN, f64::NAN, f64::NAN),
    // Leaves Fancy over Fast (`video.rs` `LEAVES_ROWS`; 1 is Fancy). The A22 (fast-leaves 12-05, ea6ee29d8,
    // Minecraft look, Phone preset, pc_a22's forest view /tp 80 112 -200): Fast 77.4 ms, Fancy 88.3.
    ("leaves", 1.0, f64::NAN, f64::NAN, f64::NAN, f64::NAN, 10.9),
    ("fire", 0.5, 0.01, 0.19, f64::NAN, f64::NAN, f64::NAN),
    ("fire", 1.0, 0.02, 0.24, f64::NAN, f64::NAN, f64::NAN),
    ("fire", 1.5, 0.02, 0.18, f64::NAN, f64::NAN, f64::NAN),
    ("fire", 2.0, 0.02, 0.19, f64::NAN, f64::NAN, f64::NAN),
    // View and distant terrain, benched pairs in the same run (the sweep leaves them out: their
    // land loads long after). The view over 4 (vc5: 4 3.57 ms, 6 3.53, 8 3.63, 12 3.82, 16 3.93,
    // 24 3.95, 32 3.98; 10, 20 and the land's 192 between their neighbours, not benched), the land
    // over none (vc5: 0 3.56, 64 3.87, 128 3.89, 256 3.93, 512 3.93). The Infinix (Mali-G57, 720x1600, Low with the plain look, android-shaders
    // 12-04, after the draw cap): distant terrain costs about 23 ms at any reach, from a shader
    // discard fixed in 4d1c053a2; its rows go in when that build is measured.
    ("view", 6.0, 0.0, 2.77, f64::NAN, f64::NAN, f64::NAN),
    ("view", 8.0, 0.06, 3.01, f64::NAN, f64::NAN, f64::NAN),
    ("view", 10.0, 0.15, 3.88, f64::NAN, f64::NAN, f64::NAN),
    ("view", 12.0, 0.25, 4.75, f64::NAN, f64::NAN, f64::NAN),
    ("view", 16.0, 0.36, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("view", 20.0, 0.37, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("view", 24.0, 0.38, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("view", 32.0, 0.41, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("lod", 64.0, 0.31, f64::NAN, f64::NAN, 23.0, f64::NAN),
    ("lod", 128.0, 0.33, 3.16, f64::NAN, 23.0, f64::NAN),
    ("lod", 192.0, 0.35, f64::NAN, f64::NAN, 23.0, f64::NAN),
    ("lod", 256.0, 0.37, f64::NAN, f64::NAN, 23.0, f64::NAN),
    ("lod", 512.0, 0.37, f64::NAN, f64::NAN, 23.0, f64::NAN),
    ("reflect", 1.0, f64::NAN, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("reflect", 2.0, 0.12, 0.32, f64::NAN, f64::NAN, f64::NAN),
    ("volume", 2.0, 0.13, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    // sc1 (12-04) for the mist: low +0.10, high +0.51 (all in the shadow pass, where its volume
    // is lit); 11-06 had high at 0.08, and sc1c none (the mist comes and goes by the hour): kept.
    ("mist_volume", 1.0, 0.10, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("mist_volume", 2.0, 0.51, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("rt_shadows", 1.0, 0.70, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("rt_shadows", 2.0, 2.02, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("rt_reflections", 1.0, 0.11, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    // Contact shadows (material-maps mm17t, 11-28: 5090 alone, 1080p, a wall's foot and the open
    // floor beside it, reflections on and off): off 3.41-3.59 ms, low 3.31, on 3.40-3.51, under the
    // run's ±0.06 ms noise; shown as that much.
    ("contact", 1.0, 0.05, 0.35, f64::NAN, f64::NAN, f64::NAN),
    ("contact", 2.0, 0.05, 0.27, f64::NAN, f64::NAN, f64::NAN),
    // From paired benches (11-06): TAA +0.07-0.10 ms on the PC; on the Pixel the motion image cost
    // its world pass 9 ms and the resolve 2.4 (Android).
    ("aa", 1.0, 0.09, f64::NAN, 11.4, f64::NAN, f64::NAN),
    ("aa", 2.0, 0.07, f64::NAN, 2.4, f64::NAN, f64::NAN),
    // Look's HDR numbers (+0.1-0.24 ms at 3456 wide), an estimate at 1080p.
    ("hdr", 1.0, 0.15, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    // Far detail: 4 is the most the engine draws (12 was clamped to 4, so fdb12's +0.33 ms over 4,
    // 11-06, was noise or another change). 2 and 3 under 4 not measured yet: no cost shown.
    // Fine ring past blocks, measured (gland rc2, 12-03: 5090 alone, dev 1d62916f1 after the ring's
    // quad budget, 1920x1080, Max raster, seed 1, view 32, popDUg, far cache cleared per arm). Over
    // ring 0, the mean of the frame medians of the four steady legs (fly, flyback, sprint,
    // sprintback): 32 +0.46 (+0.18 to +0.83), 64 +0.61 (+0.31 to +1.05), 96 +0.67 (+0.36 to +1.15).
    // The 5x and 20x legs are load-bound and swing either way (20x: ring 0 the slowest, -1.06 to
    // -1.32), so they are left out. Before: estimates 0.23 / 0.47 / 0.70 from br3's 96 alone.
    ("far_block_ring", 32.0, 0.46, 4.02, f64::NAN, f64::NAN, f64::NAN),
    ("far_block_ring", 64.0, 0.61, 3.99, f64::NAN, f64::NAN, f64::NAN),
    ("far_block_ring", 96.0, 0.67, 5.54, f64::NAN, f64::NAN, f64::NAN),
    // The light through leaves (Trees, 11-06): an estimate, not yet measured. A few ALU ops and an
    // exp per leaf pixel, no texture or shadow lookup (it reuses the face's sun reach).
    ("leaf_light", 1.0, 0.02, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    // Our path tracing denoiser over its raw light (pt-denoisers, PC ptd_rrt3, 11-06: +0.4-0.6 ms
    // at 1280x720, scaled by the pixels). Only while path tracing runs; nothing without it, which a
    // player's own measuring shows.
    ("pt_denoiser", 1.0, 1.1, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    // CPU at start (compiling behind), no frame time.
    ("rt_prewarm", 1.0, 0.0, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    // The path tracer's lamps (stage 2, 11-26): their own light, at the bounce's surface too, and
    // their draws reused. All three together measured on the 3060 laptop at 1080p (cold
    // blocklight_ab, s2o, dev d559e063f against 5ef3e4f0b): pt_trace +1.46 ms in the cave
    // (1.67 -> 3.13) and +2.02 ms in the hall (5.35 -> 7.37), about the plan's +2-3 ms; the
    // whole frame moved less than its run-to-run noise. The split between the rows is still the
    // plan's (the light itself a few ALU ops a draw, the bounce a second draw and shadow ray, the
    // reuse three reservoir reads and a write), in the table's PC units; a player's own
    // measuring finds each. The strengths cost the same.
    ("pt_emissive", 1.0, 0.1, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("pt_emissive", 2.0, 0.1, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("pt_emissive", 4.0, 0.1, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("pt_bounce_lights", 1.0, 0.35, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("pt_restir", 1.0, 0.2, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    // The radiance cache filled from the bounce's surface (11-26, stage 3): one more ray and the
    // sun's shadow ray at its end, by whole 8 x 8 tiles. Measured on the 3060 laptop at 1080p (s3n,
    // a2ccdca27, one run): pt_trace +0.27 ms (cave) and +0.48 (hall) at few, one tile in 16; +1.19
    // and +1.87 at many, one in 4. In the table's PC units at stage 2's ratio (its 1.5-2 laptop
    // ms stood as 0.65 here).
    ("pt_cache_fill", 1.0, 0.18, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("pt_cache_fill", 2.0, 0.7, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    // The mist's banks walked per pixel (11-24): an estimate until the PC's bench at Max, 16 steps
    // a pixel each with a noise, a ground-map read and the shadow maps' taps, where there is mist.
    ("mist_banks", 1.0, 0.4, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    // Not yet measured: a guess from the reflections' own row (0.12 ms with water on most of the
    // screen), in rain with wet ground filling the picture; nothing when dry.
    ("wet_mirror", 1.0, 0.12, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    // Material maps (11-27): estimates until the PC's sweep, with a close-up of mapped blocks filling
    // the screen; nothing where no texture has maps (a player's own measuring shows it). Normals:
    // one filtered read a pixel; the shine: one read and the GGX sun (its shadow is shared);
    // parallax: 16 (low), 32 with a 4-step shadow (high), 64 with 8 (ultra) height reads a pixel
    // out to 16, 24 and 32 blocks.
    ("mat_normals", 1.0, 0.03, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("mat_specular", 1.0, 0.05, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("mat_pom", 1.0, 0.15, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("mat_pom", 2.0, 0.35, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("mat_pom", 3.0, 0.8, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    // Path traced (mm14b, the 5090 alone at 1920x1080, the demo's ice cave, nave and storeroom, the
    // worst of the three): the subsurface's back ray 0.27 (ice cave; 0.06-0.15 elsewhere); the maps at
    // the bounce and reflection hits 0.30 (nave; storeroom 0.22, where they cost 4.6 before the
    // bounce read them two mips coarser and the cache's bounce none, d62).
    ("mat_sss", 1.0, 0.27, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    // Texel by texel walks fewer cells than the even steps: about the same.
    ("mat_pom_sharp", 1.0, 0.0, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("mat_pom_sharp", 2.0, 0.0, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("pt_mat_maps", 1.0, 0.3, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    // Built once as the textures load: nothing a frame.
    ("alpha_coverage", 1.0, 0.0, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    ("alpha_coverage", 2.0, 0.0, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
    // New settings (12-05, `/videocosts video` at seed 1 spawn, noon): the 5090 alone (ab_br,
    // db028c45b, Max, ±0.002-0.004 ms a value) and the 3060 laptop (lap1, Medium, view 8; its frame
    // drifted 24.5 -> 27 ms over the sweep, so only the effects pass's own rise is taken, not steps
    // that moved every pass). Lens effects are full-screen post passes. Entity distance costs
    // where there are animals (none in range at the spawn: 5090 +0.01, laptop under its drift).
    // Fog strength, particles and rain/snow density read nothing over the noise on either (fog is a
    // factor in passes that run anyway; particles and rain only where they fall).
    ("motion_blur", 1.0, 0.01, 0.19, f64::NAN, f64::NAN, f64::NAN),
    ("motion_blur", 2.0, 0.02, 0.20, f64::NAN, f64::NAN, f64::NAN),
    ("chromatic", 1.0, 0.01, 0.09, f64::NAN, f64::NAN, f64::NAN),
    ("chromatic", 2.0, 0.01, 0.08, f64::NAN, f64::NAN, f64::NAN),
    ("vignette", 1.0, 0.0, 0.06, f64::NAN, f64::NAN, f64::NAN),
    ("vignette", 2.0, 0.0, 0.06, f64::NAN, f64::NAN, f64::NAN),
    ("film_grain", 1.0, 0.01, 0.10, f64::NAN, f64::NAN, f64::NAN),
    ("film_grain", 2.0, 0.01, 0.09, f64::NAN, f64::NAN, f64::NAN),
    ("entity_distance", 256.0, 0.01, f64::NAN, f64::NAN, f64::NAN, f64::NAN),
];

/// The world's pixels here against 1920x1080.
fn pixels(window: [u32; 2]) -> f64 {
    let s = RENDER_SCALE.get();
    let s = if s > 0.0 { s as f64 } else { 1.0 };
    window[0] as f64 * window[1] as f64 * s * s / (1920.0 * 1080.0)
}

/// The 5090 at 1920x1080 against this machine: the pixels the world is drawn at, and how much
/// slower the GPU is likely to be (a rough guess by its kind: the estimates say `~`).
fn scale(window: [u32; 2]) -> f64 {
    let pixels = pixels(window);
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
    format!("{}|{}x{}|s{:.2}|v{}|{}", GPU_NAME.get(), window[0], window[1],
        RENDER_SCALE.get(), VIEW.get(), crate::video::cost_context())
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
    let &(_, _, pc, laptop, pixel, infinix, a22) = TABLE
        .iter()
        .find(|t| t.0 == key && (t.1 - value).abs() < 1e-6)?;
    // A machine we bench reads its own column, the laptop's grown or shrunk by the pixels drawn.
    let name = GPU_NAME.get().to_lowercase();
    if on_phone() {
        let own = if name.contains(INFINIX_GPU) {
            infinix
        } else if name.contains(A22_GPU) {
            a22
        } else {
            pixel
        };
        if !own.is_nan() {
            return Some(own);
        }
        if !pixel.is_nan() {
            return Some(pixel);
        }
    } else if name.contains("3060") && !laptop.is_nan() {
        return Some(laptop * pixels(window));
    }
    if pc.is_nan() {
        return None;
    }
    Some(pc * scale(window))
}

/// The Infinix's GPU, as its name reads (`core:gpu_name`, lower case).
const INFINIX_GPU: &str = "mali-g57";
/// The Galaxy A22's GPU (`TABLE`'s last column, frame-time based).
const A22_GPU: &str = "mali-g52";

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
    // The render scale: its cost at 100% over 50% from the table (measured on each machine), and
    // in between by the pixels drawn. Read at start, so never in a sweep.
    if key == "render_scale" {
        let at = crate::video::scale_of(value, window);
        return match estimate(window, key, 1.0) {
            Some(full) => Cost::Estimate((full * (at * at - 0.25) / 0.75).max(0.0)),
            None => Cost::None,
        };
    }
    match estimate(window, key, value) {
        Some(ms) => Cost::Estimate(ms),
        None => Cost::None,
    }
}

/// The frame as it goes: GPU ms, whole frame ms, fps, each the median of the last `RECENT` frames
/// (new-settings, 12-05, Manager: an average weighted by frame time let one 229 ms hitch pull the
/// line to "GPU 229 ms" and the Quality estimate to "~4 fps"; a median ignores a lone hitch).
static LIVE: Mutex<[f32; 3]> = Mutex::new([0.0; 3]);
/// The last `RECENT` frames' numbers, as `LIVE`, and where the next one goes.
static RECENT_FRAMES: Mutex<([[f32; 3]; RECENT], usize, usize)> = Mutex::new(([[0.0; 3]; RECENT], 0, 0));
/// About a second at 60 fps.
const RECENT: usize = 60;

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
    /// The GPU ms by pass (`ClientState::gpu_parts`) summed over the step's frames, and each
    /// step's means: what a cost's own pass is, checked against a bench line's split.
    parts: [f64; 8],
    part_results: Vec<[f64; 8]>,
    before: Vec<f64>,
    window: [u32; 2],
    /// Vsync and the frame cap before the sweep, which measures with both off (`start`).
    pace: (bool, i32),
}

static SWEEP: Mutex<Option<Sweep>> = Mutex::new(None);

/// The passes of `ClientState::gpu_parts`, as the engine's bench lines name them (`bench::GPU_PARTS`).
const PASSES: [&str; 8] = ["upload", "compute", "pre_world", "world", "translucent", "effects", "ui", "rest"];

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
        parts: [0.0; 8],
        part_results: Vec::new(),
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
        let mut r = RECENT_FRAMES.lock().unwrap();
        let (frames, next, filled) = &mut *r;
        frames[*next] = [st.gpu_ms, st.frame_ms, st.fps];
        *next = (*next + 1) % RECENT;
        *filled = (*filled + 1).min(RECENT);
        let mut l = LIVE.lock().unwrap();
        for i in 0..3 {
            let mut v: Vec<f32> = frames[..*filled].iter().map(|f| f[i]).collect();
            v.sort_by(f32::total_cmp);
            l[i] = v[v.len() / 2];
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
        // A baked row (parallax) compiles the world shader again behind: settled once it is in
        // (frames 1, not 0: 0 would set the row again).
        if st.shaders_compiling > 0 {
            s.secs = 0.0;
            s.frames = 1;
            return;
        }
        if s.secs >= s.rows[row].settle && s.frames >= 10 {
            (s.measuring, s.secs, s.frames, s.sum, s.sum2) = (true, 0.0, 0, 0.0, 0.0);
            s.parts = [0.0; 8];
        }
        return;
    }
    s.sum += st.gpu_ms as f64;
    for (p, v) in s.parts.iter_mut().zip(st.gpu_parts) {
        *p += v as f64;
    }
    s.sum2 += (st.gpu_ms as f64).powi(2);
    if s.secs >= MEASURE_SECS && s.frames >= 30 {
        let n = s.frames as f64;
        let mean = s.sum / n;
        let var = (s.sum2 / n - mean * mean).max(0.0);
        s.results.push((mean, (var / n).sqrt()));
        s.part_results.push(s.parts.map(|p| p / n));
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
        let got: Vec<(f64, (f64, f64), [f64; 8])> = s
            .steps
            .iter()
            .zip(s.results.iter().zip(&s.part_results))
            .filter(|(st, _)| st.0 == i)
            .map(|(st, (m, p))| (st.1, *m, *p))
            .collect();
        // Against the row's first value, its Off or least (Ronald: "Against Off").
        let Some(&(_, (base, base_se), base_parts)) = got.first() else { continue };
        for (v, (ms, se), parts) in got {
            // Within twice the two means' error it is the frame's own spread, not a cost.
            let d = ms - base;
            let noise = 2.0 * (se * se + base_se * base_se).sqrt();
            let cost = if d > noise { d } else { 0.0 };
            // Where it went, by the bench lines' passes: those that moved 0.02 ms or more.
            let passes: Vec<String> = PASSES
                .iter()
                .zip(parts.iter().zip(base_parts))
                .map(|(name, (p, b))| (name, p - b))
                .filter(|(_, d)| d.abs() >= 0.02)
                .map(|(name, d)| format!("{name} {d:+.2}"))
                .collect();
            weft_sdk::info!(
                "video cost: {} {} {:.3} ms (frame {:.3} ms ±{:.3}; passes {})",
                r.key,
                v,
                cost,
                ms,
                se,
                if passes.is_empty() { "-".to_string() } else { passes.join(", ") }
            );
            kept.push(format!("{}={}:{:.3}", r.key, v, cost));
        }
    }
    COSTS.set(&format!("{sig}{SEP}{}", kept.join(";")));
    weft_sdk::info!("video costs: done ({sig})");
}

/// The GPU's ms at each preset on the machines we bench (Low, Medium, High, Max, Phone, Ultra; NaN
/// not benched), for a GPU whose name holds the first: before a world's frames say more.
const PRESET_TABLE: &[(&str, [f64; 6])] = &[
    // vc5 (12-05, dev c340271b0): 1920x1080, seed 1 at noon, each preset benched 10 s after its
    // land settled, uncapped (322, 311, 293, 257 and 253 fps). No traced light (opt-in). sc1
    // (12-04) read 4.86-5.71 before the cloud and terrain cuts.
    ("5090", [3.10, 3.21, 3.41, 3.90, f64::NAN, 3.95]),
    // The 3060 laptop (vc3, 12-05, 700db250d, 1920x1080, thermal-throttled as always): Medium at
    // the imported save's spawn at noon, after the saved-LOD rebuild, 27.4 ms (after the sweep and at
    // the end alike; 30.0 while the rebuild's index was written). 12-04's Low 14.9 (shot 05, inside
    // the rebuild) and Medium 57.1 (shot 05, the water coast) were other spots; Low not benched since.
    ("3060", [f64::NAN, 27.4, f64::NAN, f64::NAN, f64::NAN, f64::NAN]),
];

/// The frames a second preset `q` gives here (Low 0 .. Max 3, Phone 5, Ultra 6), an estimate:
/// the frame now with the costs of what moves (`delta`, ms), or before a world the bench's table
/// for this GPU. `cap`: the preset's frame cap; `vsync`: the preset's vsync.
pub fn preset_fps(q: usize, delta: f64, cap: f64, vsync: bool) -> Option<i64> {
    let base = frame_base();
    let ms = if base >= 0.2 {
        base + delta
    } else {
        let name = GPU_NAME.get().to_lowercase();
        let col = match q {
            0..=3 => q,
            5 => 4,
            6 => 5,
            _ => return None,
        };
        let (_, ms) = PRESET_TABLE.iter().find(|(gpu, _)| name.contains(gpu))?;
        ms[col]
    };
    if ms.is_nan() || ms <= 0.05 {
        return None;
    }
    let mut fps = 1000.0 / ms;
    if cap > 0.0 {
        fps = fps.min(cap);
    }
    // Under vsync it stops at the screen's rate, as the player sees it.
    if vsync && let Some(held) = screen_cap() {
        fps = fps.min(held);
    }
    Some(fps.round() as i64)
}

/// The frame the costs are taken from, ms: the uncapped frame (the slower of the whole frame and
/// the GPU's part of it), or the GPU's alone under vsync or a frame cap, where the frame waits
/// for the screen and says nothing of what the GPU has to spare.
fn frame_base() -> f64 {
    let l = *LIVE.lock().unwrap();
    let (gpu, frame) = (l[0] as f64, l[1] as f64);
    if VSYNC.get() || FPS_LIMIT.get() > 0 { gpu } else { gpu.max(frame) }
}

/// The frames a second a cost of `ms` takes here: the rate without it less the rate with it, from
/// the GPU's own time, uncapped (None while the frame is not known yet). Under vsync or a frame cap
/// too: a cost the cap's headroom hides is not a free setting (Ronald, 12-04), and it shows the
/// moment the cap is off or the scene is heavier. 0 under one frame.
pub fn fps_lost(ms: f64) -> Option<i64> {
    let base = frame_base();
    if base < 0.2 || ms <= 0.0 {
        return None;
    }
    let without = (base - ms).max(base * 0.1);
    Some((1000.0 / without - 1000.0 / base).round().max(0.0) as i64)
}

/// The frames a second the screen holds the game to now: the frame cap, or under vsync the rate
/// the frames come at while they wait for the screen (the whole frame well over the GPU's part).
fn screen_cap() -> Option<f64> {
    let limit = FPS_LIMIT.get();
    let l = *LIVE.lock().unwrap();
    let held = (VSYNC.get() && l[1] > l[0] * 1.15 && l[1] > 0.5).then(|| (1000.0 / l[1] as f64).round());
    match (limit > 0, held) {
        (true, Some(h)) => Some(h.min(limit as f64)),
        (true, None) => Some(limit as f64),
        (false, h) => h,
    }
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
            // Frames a second first, the ms after (Ronald, 12-04: "it's hard for a user to understand
            // milliseconds"); an estimate marked on its ms, after the fps, so every row's fps starts
            // in one column ("~" in front pushed the estimates right of the measured).
            let key = match (measured, high) {
                (true, false) => "video.base.cost.measured",
                (true, true) => "video.base.cost.high",
                (false, false) => "video.base.cost.estimate",
                (false, true) => "video.base.cost.high_estimate",
            };
            match fps_lost(ms) {
                Some(0) => out.set(&format!("{key}_under"), &[Arg::Text(&shown)]),
                Some(lost) => out.set(&format!("{key}_fps"), &[Arg::Text(&shown), Arg::Int(lost)]),
                None => out.set(key, &[Arg::Text(&shown)]),
            }
        },
    );
}

/// The Quality row's estimate, before its Auto button: "~140 fps", the frames a second `fps` gives
/// for the preset it shows (nothing for Custom or before anything is known).
pub fn preset_cell(ui: &mut Ui, t: f32, fps: fn([u32; 2]) -> Option<i64>) {
    ui.text_bind_styled(S::default().scale(t).no_wrap(), move |_, out| match fps(window()) {
        Some(n) => out.set("video.base.cost.preset_fps", &[Arg::Int(n)]),
        None => out.set("video.base.cost.none", &[]),
    });
}

/// The tab's measuring line, one row at text size `t`: the GPU's time now (and after a restart,
/// `after`), or how far a measuring is, and the Measure button for `rows`, amber until the costs
/// were measured once (it was a second row asking "Measure now / Not now", settings-menu round 2,
/// 12-02: the header took half the window). How long it takes is in the button's tooltip.
/// Frames run but the GPU gives no time for them (no timestamps: the Galaxy A22's Mali-G52), so
/// nothing can be measured.
fn no_gpu_time() -> bool {
    let l = *LIVE.lock().unwrap();
    l[0] <= 0.0 && l[2] > 0.0
}

/// Measure was pressed where `no_gpu_time`: the line says it can't be done here.
static ASKED_UNAVAILABLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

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
            // No GPU time while frames run: this GPU gives no timestamps (the Mali-G52), say so,
            // and once Measure was pressed, that it can't measure here.
            if no_gpu_time() {
                let key = if ASKED_UNAVAILABLE.load(std::sync::atomic::Ordering::Relaxed) {
                    "video.base.cost.unavailable"
                } else {
                    "video.base.cost.no_gpu_time"
                };
                out.set(key, &[Arg::Text(&fps)]);
                return;
            }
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
            if no_gpu_time() {
                ASKED_UNAVAILABLE.store(true, std::sync::atomic::Ordering::Relaxed);
            } else {
                start(rows(), window());
            }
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
        if no_gpu_time() {
            cmd.reply("video.base.cost.unavailable_reply", &[]);
            return;
        }
        let secs = sweep_secs(&rows).ceil() as i64;
        start(rows, window());
        cmd.reply("video.base.cost.started", &[Arg::Int(secs)]);
    })
    .permission(permission::EVERYONE);
}
