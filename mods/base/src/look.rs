//! The look's knobs: chiacraft's shader pack reads these settings (`options` in its `pack.cfg`,
//! `scene.options` in the shaders, `look_options` in `look.wgsl`), so the day and the night can be
//! tuned in Mod Settings, or for one run with `--config "base:look_exposure=1.2"` (a PC job can sweep
//! a few values), without editing a shader or an asset. Each is a factor of 1 (or 0) at the look
//! as made; the order here is the order the pack reads them in (`OPTIONS`).

use weft_sdk::*;

pub static LOOK_EXPOSURE: Config<f32> = Config::named("look_exposure");
pub static LOOK_SUN: Config<f32> = Config::named("look_sun");
pub static LOOK_SUN_WARMTH: Config<f32> = Config::named("look_sun_warmth");
pub static LOOK_FILL: Config<f32> = Config::named("look_fill");
pub static LOOK_FILL_COOL: Config<f32> = Config::named("look_fill_cool");
pub static LOOK_CONTRAST: Config<f32> = Config::named("look_contrast");
pub static LOOK_SATURATION: Config<f32> = Config::named("look_saturation");
pub static LOOK_SHADE: Config<f32> = Config::named("look_shade");
pub static LOOK_HAZE: Config<f32> = Config::named("look_haze");
pub static LOOK_FOG: Config<f32> = Config::named("look_fog");
pub static NIGHT_LIGHT: Config<f32> = Config::named("night_light");
pub static NIGHT_MOON: Config<f32> = Config::named("night_moon");
pub static LOOK_CANOPY: Config<f32> = Config::named("look_canopy");
pub static LOOK_SHAFTS: Config<f32> = Config::named("look_shafts");
/// The HDR world's picture (`core:hdr_world`): the tone curve by day (0 Lottes's, 1 Hejl's 2015, as
/// Ronald's Bliss settings, 2 AgX), how strong the bloom is, and how much the exposure follows the view.
pub static LOOK_CURVE: Config<f32> = Config::named("look_curve");
pub static LOOK_BLOOM: Config<f32> = Config::named("look_bloom");
pub static LOOK_AUTO_EXPOSURE: Config<f32> = Config::named("look_auto_exposure");
/// Gap tests against Bliss (Planner, 11-05): the sky's light in the shade, and grass and leaves
/// darker and less yellow (0 as made to 1: 30% darker). Tests, not looks: as made by default.
pub static LOOK_SKY_LIGHT: Config<f32> = Config::named("look_sky_light");
pub static LOOK_FOLIAGE_TEST: Config<f32> = Config::named("look_foliage_test");
/// The HDR world's white balance by day: 0 neutral, + warmer and less blue (1.6 by default: the gap
/// sheets, our land bluer than Bliss's at every hour).
pub static LOOK_WHITE: Config<f32> = Config::named("look_white");
/// A test for the tree diagnosis: 1 takes the corner shade (AO) away, 0 as made.
pub static LOOK_AO_TEST: Config<f32> = Config::named("look_ao_test");
/// The HDR world's contrast-adaptive sharpening, 0 none to 1 (0.4: Bliss runs 0.35-0.4).
pub static LOOK_SHARPEN: Config<f32> = Config::named("look_sharpen");
/// The canopy's light range and holes (HDR; Trees' find, 11-06: our crowns flat mats, luma p5-p95
/// 52-108 against Bliss's 53-176): the sun on leaves' lit faces (2: the light-range sweep lr1,
/// roughness +15-20% at 150 blocks, no more past 2), and leaves' see-through holes kept at a
/// distance (1 on, 0 off).
pub static LOOK_LEAF_SUN: Config<f32> = Config::named("look_leaf_sun");
pub static LOOK_LEAF_HOLES: Config<f32> = Config::named("look_leaf_holes");
/// The light through leaves (HDR; Trees, 11-06): 1 a leaf takes the brighter of the sun on its face
/// and the sun through it (Bliss's leaf subsurface scattering, its SSS types 1-2), 0 none. Off by
/// default and in the Bliss comparisons: Ronald's Bliss (SSS type 3, no LabPBR pack) has none.
pub static LOOK_LEAF_LIGHT: Config<f32> = Config::named("look_leaf_light");
/// A debug view for matching the light against Bliss's (its debug_DIRECT / debug_INDIRECT): 0 the
/// picture, 1 the sun's light alone, 2 the sky's alone, on white; with the mist's banks on
/// (`look_mist_domes`), 3 the light they scatter alone, on black, 4 how much they hide (grey),
/// 5 where along their march the sun reaches them (red the shadow map's light, green the clouds',
/// blue how much mist); 17 the sun past the map (r sky light, g its mask, b how far past); 14 view 13's swatches with no clouds in the cloudy average (the clear
/// sky's fill, against Bliss's capture 5); 24 / 25 Bliss's clouds lit by the sun alone / the sky alone, 26 the
/// soft clouds' faint-cover cut at 0.0005 (0.004 as made), 27 the altostratus hidden (the noon grid and the
/// disc's edge, Bliss parity 11-28).
pub static LOOK_DEBUG: Config<f32> = Config::named("look_debug");
/// The HDR world's sky light by day in the upper sky's own hue, as Bliss's: 0 the palette's fill as
/// made, 1 all the way.
pub static LOOK_SKY_HUE: Config<f32> = Config::named("look_sky_hue");
/// The HDR world's exposure by day in Bliss's own units (its curve's gentle slope, no near-land dim):
/// 1 as made since 11-24 (with auto exposure, bloom added and fill 1.0 our cave, arch, overhang,
/// forest and vista land within about 10 luma of Bliss's auto-exposed refs: PC lkauto1), 0 the old curve.
pub static LOOK_EXPOSURE_ABS: Config<f32> = Config::named("look_exposure_abs");
/// The HDR world's warmth on sunlit foliage toward a leaf-top yellow: 0.7 as made, 0 none.
pub static LOOK_SPLIT_WARM: Config<f32> = Config::named("look_split_warm");
/// The HDR world's evening mist, Bliss's evening fog (the 18:00 warm veil): with the sun low in the
/// west the mist lies densest at the low land, thinning with height. 0 as made, 1 all the way, up
/// to 3 thicker.
pub static LOOK_EVENING_MIST: Config<f32> = Config::named("look_evening_mist");
/// The HDR world's bloom by day added on top, as Bliss's (+35% at the centre, +12% in the corners at
/// noon): 1 as made since 11-24 (it lifts the shade as Bliss's does: the noon vista's darkest quarter
/// 102 against Bliss's 103, PC lkstack2), 0 mixed in keeping the light's sum.
pub static LOOK_BLOOM_ADD: Config<f32> = Config::named("look_bloom_add");
/// A test switch for like-for-like compares: 1 takes the high cirrus out of the sky (with soft
/// clouds and cloud shadows off and a blank clouds texture, no cloud at all). 0 as made.
pub static LOOK_CIRRUS_OFF: Config<f32> = Config::named("look_cirrus_off");
/// The HDR world's veiling glare (a little of the sky's light over the whole picture, lifting the
/// shade): 1 as made, 0 none (Bliss has none).
pub static LOOK_GLARE: Config<f32> = Config::named("look_glare");
/// The far shade from the sky (`fx_far_ao`) as strong as Bliss's: what a point keeps of the sky's
/// light is its open share to this power (Bliss's 6). 0 as made.
pub static LOOK_AO_POWER: Config<f32> = Config::named("look_ao_power");
/// Water's absorption by depth as Bliss's (per colour, water and dirt, floored dark): 0 as made, 1
/// Bliss's, more stronger.
pub static LOOK_WATER_ABSORB: Config<f32> = Config::named("look_water_absorb");
/// The foam at the shore and over the shallows: 1 as made, 0 none (Bliss has none).
pub static LOOK_WATER_FOAM: Config<f32> = Config::named("look_water_foam");
/// Water's mirror as Bliss's (Fresnel's fifth power from 0.02, the sky where the ripples point):
/// 0 as made, 1 Bliss's.
pub static LOOK_WATER_MIRROR: Config<f32> = Config::named("look_water_mirror");
/// The evening's blue hour as Bliss's: 0 as made; above 0 the sky a deep blue from sunset to about
/// 10 degrees under, the land lit by it at this many times its light.
pub static LOOK_TWILIGHT: Config<f32> = Config::named("look_twilight");
/// How bright the water's own body is, near and far: 1 as made, less darker.
pub static LOOK_WATER_BODY: Config<f32> = Config::named("look_water_body");
/// Water's colour (Ronald, 12-05: blue and fantasy-like, as Minecraft shader packs' water):
/// 0 as made (Bliss's grey-teal body), 1 a clear sky blue, 2 a deep saturated blue, 3 turquoise
/// shallows into deep blue. Each keeps the biome's tint. Pack option slot 189. 1 by default
/// (Ronald, 12-06: "Water colour a for now").
pub static LOOK_WATER_STYLE: Config<f32> = Config::named("look_water_style");
/// The blue near air's share with the sun low: 0 as made (a fifth), up to 1 (as with the sun high).
pub static LOOK_LOW_AIR: Config<f32> = Config::named("look_low_air");
/// How much of the low sun's colour the far haze takes: 1 as made, 0 none (the air keeps the sky's).
pub static LOOK_HAZE_SUN: Config<f32> = Config::named("look_haze_sun");
/// A wide white glow round the sun in the air, strongest low: 0 as made (none).
pub static LOOK_SUN_GLOW: Config<f32> = Config::named("look_sun_glow");
/// The low sky away from the evening sun a clear blue: 0 as made, 1 as Bliss's.
pub static LOOK_EVENING_AWAY: Config<f32> = Config::named("look_evening_away");
/// The evening mist lit in the light's own colours (0 as made: the low sun's gold in it, 1 Bliss's:
/// the sun's and the sky's own colour, a pale pink-lavender layer; lsG_ev's 18:00 land went orange).
pub static LOOK_MIST_TINT: Config<f32> = Config::named("look_mist_tint");
/// How much of the evening sun's light the blue hour's dimming keeps: 0 as made, 1 all (Bliss's
/// 18:30 tops stand in a red sun).
pub static LOOK_LOW_SUN_KEEP: Config<f32> = Config::named("look_low_sun_keep");
/// The light in the shade with the evening sun under about 12°: 1 as made, less darker.
pub static LOOK_EVENING_SHADE: Config<f32> = Config::named("look_evening_shade");
/// The air added over the land fading with the evening sun from 10° to 3° up: 0 as made, 1 all.
pub static LOOK_AIR_FADE: Config<f32> = Config::named("look_air_fade");
/// The golden hour's warm fill from the sky round the low sun: 1 as made, 0 none (Bliss's shade
/// takes the averaged sky alone).
pub static LOOK_GLOW_FILL: Config<f32> = Config::named("look_glow_fill");
/// The dawn mist lit in the light's own colours: 0 as made (gold toward the sun, half the sky's
/// light), 1 Bliss's cream-white (the sun's colour and the sky's as they are).
pub static LOOK_MIST_DAWN_TINT: Config<f32> = Config::named("look_mist_dawn_tint");
/// The mist's banks as lumps that stand up out of the layer: 0 as made (a top heaving 5 blocks
/// either way), 1 Bliss's domes (20 either way, a softer top).
pub static LOOK_MIST_DOMES: Config<f32> = Config::named("look_mist_domes");
/// The horizon's haze never darker than the sky behind it (0 as made, 1 as Bliss's, whose sky
/// brightens to the horizon): in the HDR world the mist away from the sun is lit dimmer than the sky,
/// and over the far sky it drew a grey band above the land (lv2's horizon_lv2, 11-24).
pub static LOOK_HORIZON_LIFT: Config<f32> = Config::named("look_horizon_lift");
/// The low sun's disc near white with a wide soft glow, as Bliss's (0 as made, 1 Bliss's): ours went
/// through the HDR curve as a small saturated yellow-green blob at 06:00 (Planner's look notes, 11-24).
pub static LOOK_SUN_DISC: Config<f32> = Config::named("look_sun_disc");
/// The dawn before sunrise as Bliss's (0 as made, 1 Bliss's): with the sun under the horizon, the sky
/// a deep blue with a thin pink line where it will rise, and no disc, glow or glare of the sun yet.
/// Ours at 05:00 (the sun 3.5° down) was a bright pink-lavender sky with the sun's white glow on the
/// horizon, the land under it pale (lv6, 11-24: sky 159 148 180 against Bliss's 59 104 204).
/// Mornings only: the evening's sky stays as fitted.
pub static LOOK_DAWN_SKY: Config<f32> = Config::named("look_dawn_sky");
/// The mist banks' density, sunlight and shade (`look_mist_domes`), each times its own: 0 (or 1) as
/// made. For tuning them live against Bliss (lv8, 11-24).
pub static LOOK_BANK_DENSE: Config<f32> = Config::named("look_bank_dense");
pub static LOOK_BANK_SUN: Config<f32> = Config::named("look_bank_sun");
pub static LOOK_BANK_SHADE: Config<f32> = Config::named("look_bank_shade");
/// How far the sun's shadows reach (blocks): past it a surface open to the sky (sky light 14 or
/// more) is in full sun and one under cover in none, the sky's light alone, as Bliss past its
/// shadow distance (128 by default, `composite1.fsh` LM_shadowMapFallback; method only); 0 as
/// made, the shadows out to the view's end. From the vista Bliss's land is all sunlit, ours mostly
/// in its own crowns' shade (the condition matrix, 11-24).
pub static LOOK_SHADOW_REACH: Config<f32> = Config::named("look_shadow_reach");
/// The engine's near shadow map's reach (`core:shadow_reach`), kept at `LOOK_SHADOW_REACH` while our
/// pack draws: the shader takes the near map's shadows to that reach, so the map must cover it.
static NEAR_MAP_REACH: Config<i32> = Config::named("core:shadow_reach");
/// The mist banks' shape, for tuning against Bliss's soft mist (Ronald, 11-24: ours "blocky"):
/// how fast a bank thins above its top (times, 0 as made = 1), how soft its edges are (0 as made to
/// 1), and the height it lies full to (times, 0 as made = 1; 0.01 no flat full layer).
pub static LOOK_BANK_FALL: Config<f32> = Config::named("look_bank_fall");
pub static LOOK_BANK_EDGE: Config<f32> = Config::named("look_bank_edge");
pub static LOOK_BANK_TOP: Config<f32> = Config::named("look_bank_top");
/// The mist banks' march steps per pixel (0 as made = 8): the quality row's, Low 4 to Max 12; never
/// off (Bliss's VL_SAMPLES, 8).
pub static LOOK_MIST_STEPS: Config<f32> = Config::named("look_mist_steps");
/// The low morning sun's glow in the sky as Bliss's (1): one smooth Mie lobe (Henyey-Greenstein, g 0.8)
/// in the sun's colour over the sky's blue, in place of our ten hand-made layers round the sun, whose
/// windows ended together about 25-30° out as a hard seam (Planner, 11-25); 0 those layers. Past 0
/// it also scales the lobe's strength (tuning).
pub static LOOK_SKY_LOBE: Config<f32> = Config::named("look_sky_lobe");
/// The HDR world's picture as Bliss's chain (1): its one exposure curve, Purkinje, Hejl 2015 and
/// 0.3 of saturation, in place of our stack of per-hour fixes (0, to compare; Ronald, 11-25: "lets
/// better match this", change parts back later if wished).
pub static LOOK_CHAIN: Config<f32> = Config::named("look_chain");
/// The seen sky from the air's own scattering (1), as Bliss's method: Rayleigh, Mie and ozone,
/// worked out once a frame; 0 our hand colour sets and their per-hour fixes, to compare.
pub static LOOK_SKY_PHYS: Config<f32> = Config::named("look_sky_phys");
/// One fog as Bliss's (1): the mist, the rain's fog and the air's haze in one march per pixel before
/// TAA, in place of the froxel volume and the surfaces' haze; 0 ours before, to compare.
pub static LOOK_FOG_ONE: Config<f32> = Config::named("look_fog_one");
/// With the chain and our hand-made sky colours, the night's light and sky to this share (0.08 as made;
/// 1 as before). Not on the Bliss path (the physical sky), which has no such cut.
pub static LOOK_CHAIN_NIGHT: Config<f32> = Config::named("look_chain_night");
/// How strongly rain and snow are drawn over the HDR world's Bliss look, x their defaults (1 as
/// made: flakes as before, rain streaks lit as Bliss lights its particles; 0 Bliss's own, only the
/// mask for its bloomy fog).
pub static LOOK_WEATHER: Config<f32> = Config::named("look_weather");
/// Rain on the ground as before Bliss (1: darker wet ground, a sheen, puddles that grow) or as
/// Bliss's (0 as made: the ground only goes smooth, mirroring the sky and a sharp sun, all_solid's
/// rain smoothness; Planner 11-26, item 2 of the feature audit).
pub static LOOK_RAIN_DARK: Config<f32> = Config::named("look_rain_dark");
/// With Bliss's rain, the screen's reflections on the wet ground too (1 as made; the Extra tab's
/// "Wet reflections" row, `video.rs`).
pub static LOOK_RAIN_MIRROR: Config<f32> = Config::named("look_rain_mirror");
/// Bliss's caves with the HDR world (1 as made): its fog and air's light gone with the eye in a cave
/// (the engine's ten seconds without sky light, `Scene::cloud_shadow.z`) and its blue cave fog; 0
/// neither (feature audit item 4, 11-26).
pub static LOOK_CAVE_FOG: Config<f32> = Config::named("look_cave_fog");
/// A test switch for the A/B sheets against RTX Remix (0 as made, never shipped as a look), in place
/// of the Bliss chain's exposure and curve (`look.wgsl`'s `remix_grade`): 1 the demo's own grade (its
/// auto exposure, local tonemap and BakingLab's ACES with its rtx.conf numbers; stage B, 11-27), 2 the
/// first try (path tracing stage 3, 11-26), 3 as 1 without the local tonemap (remix-gap row 39: how
/// much of the lifted shade it gives).
pub static LOOK_REMIX_GRADE: Config<f32> = Config::named("look_remix_grade");
/// With `look_remix_grade` 1: our light's units in Remix's, as EV (6.5 as made), fitted on the demo's
/// frames: Remix clamps the view's mean in its own units before exposing it.
pub static LOOK_REMIX_UNITS: Config<f32> = Config::named("look_remix_units");
/// With `look_remix_grade` 1: the sun's colour as the demo's (`look.wgsl`'s `remix_sun`; remix-gap row
/// 45): 0 Bliss's 4300 K through the air (as made), 1 the sunlight without its hue, 2 also the sky's
/// source white. The demo runs Remix's atmosphere off and its stone reads grey in sun where ours reads
/// orange (d61). 3: as 1, and the sky's light on the land at 0.4 of its colour (d63: at 1 the shade read
/// bluer than Remix's). 4: as 3, and the air's scatter at 0.4 of its colour (d65: the shade's blue grew
/// with distance, the air's veil; d66: grey overshot, the shade a little warm). 5: as 4 for the air, the sun
/// in the Remix mod's warm air-mass hue at our sun's brightness, and the sky's light in full colour (the
/// mod lights its world with a warm sun and a strong blue sky; `look_pt_sky_seen` sets the sky's strength).
/// 6: as 5, and the sky itself as the Remix mod's (its Rayleigh and Mie dome x 16, ported): the drawn sky,
/// the land's sun and sky light from it in its own proportions (with `look_pt_sky_seen` 1 traced rays that
/// get out read it as Remix's do). Costs a 32-look march for each of the sky view's texels.
pub static LOOK_REMIX_SUN: Config<f32> = Config::named("look_remix_sun");
/// Under path tracing, a light-giving block's own surface glows (Remix gap row 7, `pt_glow` in the
/// pack's `pathtrace.wgsl`): its strength in the world's light units, times the light's strength and
/// the surface's albedo, by its texels' brightness; 0 off.
pub static LOOK_PT_GLOW: Config<f32> = Config::named("look_pt_glow");
/// Under path tracing, a white block light's traced light takes the colour of its own texture (Remix
/// gap row 8: Remix's lights are their emissive textures, the demo's amethyst lighting its room
/// purple), its brightness kept: the share of the way from the lightmap's warm white to the
/// texture's hue (its bright texels weighed most). 0 as made (the lightmap's colour): at 1 the
/// redstone torch lit the storeroom's pillar red as Remix's, but the lanterns turned the room yellow
/// where Remix's is orange (d24), so it stays a test switch until the hue is right. Coloured
/// lights (`light_rgb`) and entities' (torches as bodies) keep theirs.
pub static LOOK_PT_LAMP_HUE: Config<f32> = Config::named("look_pt_lamp_hue");
/// Under path tracing, a light-giving block's surface glows as Remix's emissive textures do (gap
/// row 7): its texture's colour times this intensity in Remix's units (`look_remix_units` gives
/// ours), by its texels' brightness, in place of `look_pt_glow`'s. 0 as made (`look_pt_glow`'s):
/// at Remix's own grade the demo's amethyst burns white at its core and blooms, ours showed its
/// texture and passed hardly any of Remix's bloom threshold (d27).
/// 1024 as made since ptr_9 (12-05), with `look_pt_glow_level` 2, `core:pt_nee_near_cap` 0 and
/// `look_pt_cache_lamps` 1 (d90's set): as made at 0 every traced lamp took the lightmap's colour, the
/// amethyst's untinted 5 a torch's warm, and the night storeroom stayed orange (79, 32, 11 against
/// Remix's 58, 26, 38; with the set 53, 24, 21; the nave by day the same to 1 %).
pub static LOOK_PT_GLOW_REMIX: Config<f32> = Config::named("look_pt_glow_remix");
/// A debug view of why a traced surface is bright (`look_pt_glow_dbg` in the pack's
/// `pathtrace.wgsl`): 1 own glow against cast light, 2 the glow raw, 3 which cell rule matched,
/// 4 raw numbers for `core:pt_probe`; 0 off.
/// Option 167.
pub static LOOK_PT_GLOW_DBG: Config<f32> = Config::named("look_pt_glow_dbg");
/// Where the land is lit from the physical sky (the Bliss look), the block light a glowing texel
/// (`_e`) gives its own face, as a level of 0-15 through Bliss's curve: foxfire, goblin's gold and
/// glow mycena (light 2-3) took only their own light there, 0.5 % of a torch's, and were all but
/// unseen at a new moon (gp_proof, 12-04). A small self-lit core, never a lamp: a face already
/// brighter keeps its own. 0 none (as before). Option 168.
pub static LOOK_GLOW_CORE: Config<f32> = Config::named("look_glow_core");
/// The core of a flame's texel (a torch's tip, a lantern, a lit furnace or campfire: `_e` texels in pure
/// red, `assets::flame_mask`) under the Bliss look, as a block light of this level (slot 176);
/// plants, lichen and every other glow keep `look_glow_core`. 15 (Ronald, 12-05: "Sure 15 fine"), like Bliss's full-bright flames.
pub static LOOK_GLOW_FLAME: Config<f32> = Config::named("look_glow_flame");
/// With `look_pt_glow_remix` on, how far its light's colour is pushed past its texture's, its
/// brightness kept: the colour's distance from its grey times 1 + this. 0 as made (the texture's).
/// Remix's amethyst lights the storeroom's pale planks at saturation 0.65, ours 0.29 at the same
/// brightness (d35): its brightest texels, which give its light, are pale lilac (gap row 7).
pub static LOOK_PT_GLOW_SAT: Config<f32> = Config::named("look_pt_glow_sat");
/// With `look_pt_glow_remix` on, a lamp's traced light also times its Minecraft light level over 15,
/// to this power. 0 as made (every lamp by its texture and strength alone). At `core:pt_lamp_reach` 1
/// the storeroom matches Remix's only under `core:pt_nee_near_cap` (d84, d88), which also clips the
/// braziers' fire (r/g 1.23 against 1.43 uncapped, Remix 1.50, d87); uncapped, the amethyst
/// clusters (level 5) flood the room (back wall 136 against 45.5, d88). Tried at reach 3 it read the
/// raised 15 and did nothing (d84). d90: at 2 with the cap off the braziers keep r/g 1.42 and the
/// storeroom its local pools (back wall 57 against 45.5). Option 97 (material maps hold 90-96).
pub static LOOK_PT_GLOW_LEVEL: Config<f32> = Config::named("look_pt_glow_level");
/// In the path tracer, how many frames the radiance cache averages a cell's light over at the
/// longest (`pathtrace.wgsl`'s `cs_cache`; remix-gap row 3). 24 as made; the demo keeps SHaRC's for
/// 1000. Longer is steadier, slower to follow a change of light. Option 98.
pub static LOOK_PT_CACHE_FRAMES: Config<f32> = Config::named("look_pt_cache_frames");
/// In the path tracer, the diffuse bounces a pixel traces (remix-gap row 2): 1 as made, the surface
/// its bounce meets lit with the radiance cache for the rest; 2 a second ray from there (the demo's
/// `pathMaxBounces` is 4 on Ultra, 2 below). Option 99.
pub static LOOK_PT_BOUNCES: Config<f32> = Config::named("look_pt_bounces");
/// In the path tracer, the bounces the radiance cache's light stands for (slot 178; remix-gap row 2):
/// 0 the cache reading itself back without end (SHaRC's), so under a bright albedo all
/// the light became that albedo's colour (the ice cave: blue ice at 0.9 blue made its light pure
/// blue, R 0 G 1/255, and the texture gone, ptr_dg 12-05; Remix's own walls G 14, floor 54). N:
/// as RTX Remix's `pathMaxBounces` N (4 on Ultra): the cache's feedback weighted per channel so
/// the light at a pixel sums N bounces (`pt_cache_gain`). 4 as made (ptr_4, 12-05: the ice cave's
/// wall G/B 0.02 -> 0.08 against Remix's 0.12, its texture's spread 4 -> 12 against 25; the nave and
/// the storeroom the same to 0.1 %).
pub static LOOK_PT_CACHE_BOUNCES: Config<f32> = Config::named("look_pt_cache_bounces");
/// Option 179: the path tracer's radiance cache lights the surfaces its fill rays meet by the traced
/// lamps instead of their lightmap's block light (1 as made since ptr_9). The lightmap gave the cache every lamp in
/// a torch's warm colour, so the storeroom's amethysts lit nothing purple (ptr_5).
pub static LOOK_PT_CACHE_LAMPS: Config<f32> = Config::named("look_pt_cache_lamps");
/// Under the Remix grade (`look_remix_grade` 1), where its local tonemap reads the light that sets
/// each of the three exposures' weights: 0 the bloom's blur round the pixel (as made, wide), 1 the
/// pixel's own, between a mix. Remix weighs from mip 3 up and fits the result back with guided
/// upsampling, which keeps light/shade edges, so a sunlit patch takes the darker exposure's weight
/// where the wide blur gives it the shade's (remix-gap row 31: at units 4 the nave's shade is
/// Remix's and its sunlit stone 24 % over). Option 100.
pub static LOOK_REMIX_LOCAL_PX: Config<f32> = Config::named("look_remix_local_px");
/// Option 115: whether a plane through a lamp's block (a campfire's flame planes) is its own glowing
/// surface over its whole width (`pathtrace.wgsl` `pt_own_cell`, remix-gap row 44); 0 as made. Since
/// ptr_12 (12-05) a surface is always its own cell's lamp (the cell just behind it): this adds only a
/// slanted plane's block below.
pub static LOOK_PT_GLOW_CELL: Config<f32> = Config::named("look_pt_glow_cell");
/// Option 116: in the path tracer, a ray that gets out lit by the sky drawn in its way (`sky_color`)
/// times this, in place of the lightmap's sky (`light_on`'s); 0 as made. Remix's rays that miss read
/// the game's sky as drawn (its sky probe), so a pale sky lights the land pale and bright (remix-gap
/// row 27: the cathedral's shaded stone 83 against 126, d102).
pub static LOOK_PT_SKY_SEEN: Config<f32> = Config::named("look_pt_sky_seen");
/// Option 117: in the path tracer, one bounce's light at most this many times the pixel's own
/// (its lightmap light) before the denoiser sees it; 0 as made (no cap). A rare bounce onto a
/// sunlit or lamp-lit face from deep shade was a white speck SVGF kept, 0.15 % of the nave (d103a,
/// against Remix's 0; Ray Reconstruction 0.03 %): remix-gap's grain.
pub static LOOK_PT_FIREFLY: Config<f32> = Config::named("look_pt_firefly");
/// Option 118: the Remix grade's exposure, Remix's `rtx.localtonemap.exposure` (0.214 as made, the mod's
/// default, `PostProcessingSettings.java:20`). The demo's showcase ran with 0.15: its run wrote
/// `post.exposure` 0.15 into rtxremix.json (tester-tools/rtx-remix-pc/pc_run.sh:14; loaded per
/// showcase2/remix_latest.log:113). remix_source_diff.md row 3.
pub static LOOK_REMIX_EXPOSURE: Config<f32> = Config::named("look_remix_exposure");
/// Option 119: under path tracing, a campfire's light (its lamp's levels 15, 11, 6: ours and
/// Minecraft's) as the Remix mod's, times this (0 as made: the lightmap-matched light; 1 as the mod).
/// The mod (RTX Remix for Minecraft, Apache-2.0) makes a lit campfire a sphere light of radius 0.25
/// at the block's middle, colour (1, 0.1, 0.05), radiance 15 x 5 x 7.5 = 562.5 in Remix's units
/// (`BlockLightDefaults.java:41, 86-88`; `LightManager.java:940-945`), falling off by the pure inverse
/// square: no plateau near it, no reach window, no near cap. remix_source_diff.md row 4: Remix's
/// brazier glow is red and gone within about 2 blocks, ours orange about 4 blocks up the pillar.
pub static LOOK_PT_LAMP_REMIX: Config<f32> = Config::named("look_pt_lamp_remix");
/// Option 140: RTX Remix's stained glass (0 as made: ours, a lit pane at its texture's alpha that tints
/// what lies behind; 1: Remix's). In the Remix mod (Apache-2.0) every block on vanilla's translucent
/// layer (stained glass and its panes, ice) gets the atlas translucent material
/// (`BlockTextureManager.java:634-653`): refractive index 1.52, transmittance 0.97 over 0.35 of a block,
/// thick and neutral (0.917 a block), no diffuse layer; the texture's colour and alpha never reach it.
/// Its shadow rays pass it at 1 (Remix's `visibility.slangh:212-233`). So the pane shows what lies
/// behind at about 0.84 (two faces' Fresnel and the block) plus its ~4% reflection, and the sun goes
/// through whole. remix_source_diff.md, "Stained glass". Plain glass is a cutout and stays as it is.
/// 2: the same, and what lies behind takes the pane's colour, lerp(0.97, the texel's colour, its alpha)
/// gamma-decoded (the mod's translucent interaction colour): Remix's 8-nave_day shows its stained
/// glass windows pink, yellow and orange with deeper frames, where 1 drew them clear (d137).
/// Slots 120-139 are Bliss parity's (its names take them when the branches meet).
pub static LOOK_PT_GLASS_REMIX: Config<f32> = Config::named("look_pt_glass_remix");
/// Option 141: RTX Remix's sky light in the land's light (0 as made: Bliss's ambient x facing x
/// lightmap curve x 0.7; past 0 its strength, 1 as Remix). The sky's share becomes the mod's own dome
/// light for the face: the sky's radiance averaged cosine-weighted over its half-sphere, x the lightmap
/// curve for cover. Under path tracing it lights the bounce hits without a cache cell, and the cache
/// fill's escaping ray reads the sky as a missed bounce does. Remix lights shade by the dome (NEE and
/// escaping paths) and nothing ambient; ours gave an up face 2.6x its light at level 6 (remix_source_diff
/// "Shade 2x too bright": `pathtrace.wgsl` `pt_lit_with` and the fill pass, `look.wgsl` `light_on_bliss`).
pub static LOOK_PT_SKY_DOME: Config<f32> = Config::named("look_pt_sky_dome");
/// Option 142: RTX Remix's exposure meter under the Remix grade (0 as made). Each pixel's EV100 after
/// the centre weight (1 - r / 0.75), clamped to [-2.5, 1.5] per pixel, then the mean over the whole
/// frame, as dxvk-remix's auto_exposure_histogram / auto_exposure with the demo's rtx.conf
/// (exposureCenterMeteringEnabled, centerMeteringSize 0.75, evMin -2.5, evMax 1.5, average mode 0).
/// Ours clamped only the mean, so dark parts never raised the exposure (remix_source_diff "Sun and sky
/// strength": about 0.35 EV in the nave).
pub static LOOK_REMIX_METER: Config<f32> = Config::named("look_remix_meter");
/// Option 143: the path tracer's sky in a face's reflection, gated by its own ray (0 as made). On,
/// the lightmap's "open sky" (sky light near 15) counts only where this pixel's bounce ray also gets
/// out: faces under cover that the lightmap calls open (the nave's upper bays, under glass and leaves)
/// mirrored the whole sky and drew as lone white squares where RTX Remix, which has no lightmap,
/// draws them dark (d115, `pathtrace.wgsl` specular `open`). Debug view 27 shows both.
pub static LOOK_PT_OPEN_TRACED: Config<f32> = Config::named("look_pt_open_traced");
/// Option 144: RTX Remix's roughness rule in the path tracer (0 as made). Remix's mod turns LabPBR
/// smoothness s into a roughness texture (1 - s)^2 and Remix reads that as perceptual roughness
/// (`LabPBRConverter.java`), so its GGX alpha is (1 - s)^4; ours takes 1 - s as perceptual. On, the
/// traced roughness is squared once more: gold 0.08 (a mirror of the dark storeroom) where ours was
/// 0.28, copper 0.19 against 0.43, ice 0.11 against 0.31 (remix_source_diff "Materials").
pub static LOOK_PT_ROUGH_REMIX: Config<f32> = Config::named("look_pt_rough_remix");
/// Option 145: RTX Remix's clouds (0 as made). The Remix Minecraft mod's procedural clouds
/// (`clouds.procedural`, on in NVIDIA's demo): opaque puffs 170-235 blocks wide, one in 7 of every 8
/// cells of 168 blocks, 40-100 above y 192, out to 1152 blocks, lit by the sun and the sky and
/// casting their shadows (`CloudPlacement.java`, `CloudRenderer.java`; remix_source_diff "Clouds").
/// In place of every cloud layer of ours. Ours is a density field of that placement and size, not
/// the mod's meshes.
/// 1 lights them with a wrapped sun (d119); 2 by Remix's cloud subsurface (the lit side 0.879 x cos,
/// the side turned away 0.879 x 2/3 x exp(-t / 49) x the top's cos, plus the ground's bounce).
/// 3 lit as 2 with the mod's own shapes (`CloudMeshGenerator`'s 32 palette volumes, ported in
/// `remix_clouds`, placed by palette index from the cell) in place of our noise field.
/// 4 as 3 with the surface's normal across one atlas cell (Remix's mesh blends its vertices'
/// gradients over each triangle) and the run toward the sun in soft 4-block steps: 3's flat patches.
pub static LOOK_REMIX_CLOUDS: Config<f32> = Config::named("look_remix_clouds");
/// Option 146: RTX Remix's view-distance fade (0 off, else the render distance in chunks): every
/// surface fades into the sky's colour level with it over 70-80 % of that distance, horizontally
/// (rtx.conf `viewDistance.distanceMode` 3, remix_source_diff "Horizon"). At 32 chunks 358-410
/// blocks: past that the far land is gone, so this is for comparing with Remix only.
pub static LOOK_REMIX_FADE: Config<f32> = Config::named("look_remix_fade");
/// Option 147: in the path tracer, each amethyst crystal (cluster, large, medium and small bud) a
/// sphere light as the RTX Remix mod's, times this (1 as the mod, 0 as made: our lamps' own light):
/// colour (0.65, 0.35, 1.0), radiance 10 a light level (50, 40, 20, 10), radius 0.18 to 0.08, in
/// Remix's units (remix_source_diff follow-up 4, "Amethyst"; Remix's storeroom is lit purple by them).
pub static LOOK_PT_AMETHYST_REMIX: Config<f32> = Config::named("look_pt_amethyst_remix");
/// Option 148: rain as the RTX Remix mod's (0 as made): the sun's light 0.25 % of clear in rain and
/// no Bliss wetness (Remix has none), remix_source_diff "Rain". The overcast dome is not in yet.
pub static LOOK_REMIX_RAIN: Config<f32> = Config::named("look_remix_rain");
/// Option 149: in the path tracer, the light through subsurface textures as RTX Remix's (0 as made:
/// Bliss's forward lobe with a colour guessed from the albedo). A texture is subsurface with `_s`
/// blue over 64 or a `<name>_sss.png` (Remix's map, rgb its single-scattering colour); the sun from
/// behind comes through isotropic, albedo x that colour (the albedo without a map), Lambert x 0.5.
/// remix_source_diff "`_sss` maps". Remix's solid-block diffusion profile is not in.
pub static LOOK_PT_SSS_REMIX: Config<f32> = Config::named("look_pt_sss_remix");
/// Option 150: under `look_pt_glow_remix`, which texels glow as the RTX Remix mod's (0 as made: a
/// light-giving block's whole face by its texels' brightness). A texel emits where its `_s` alpha is
/// under 255 (LabPBR emission, factor alpha / 254), nothing else, so glow lichen (alpha 255) stays
/// dark as in Remix; remix_source_diff "White squares". At 2 (12-05) a lamp's texel glows by its `_s`
/// emission where it has one, else by brightness as at 0 (the brewing stand's rod, `_s` 0.39, no longer
/// a torch-bright column), below light 5 only by its `_s`. Default 2 since ptr_18 (12-05).
pub static LOOK_PT_EMIT_REMIX: Config<f32> = Config::named("look_pt_emit_remix");
/// Option 151: under the Remix grade, our air over the land (0 as made: none, Remix's clear air, its
/// atmosphere off in the demo; remix_source_diff row 6). 1 keeps the one fog's march and the old fog
/// and haze under the grade. d146: the shade's blue veil gone in the nave, cherry and cathedral views.
pub static LOOK_REMIX_AIR: Config<f32> = Config::named("look_remix_air");
/// Option 152: the ray-traced rays read a see-through texture's alpha texel by texel, cut at 0.5 as
/// the raster's alpha test (1 as made): a solid leaf, vine or glass-frame texel stops the sun, a hole
/// lets it by whole, and the penumbra comes from the sun's disc. 0 keeps the coverage of the few
/// texels round the hit (mip 2), which let a vine's solid texels pass about half the sun. d149b.
pub static LOOK_RT_ALPHA_EXACT: Config<f32> = Config::named("look_rt_alpha_exact");
/// Option 153: the sun's (and moon's) disc the traced shadow rays aim into, its radius in thousandths
/// of a radian. 4.65 as made, the real sun's (0.27 degrees): penumbrae and leaf dapples the width the
/// real sun casts (rt-accuracy s2: the traced edge 0.180 blocks against the disc's 0.190 under a roof
/// 20 up; d151: the denoiser holds it, no new grain). 0: 12, the softer disc the shadows had before
/// (2.6x the real sun's).
pub static LOOK_SUN_CONE: Config<f32> = Config::named("look_sun_cone");
/// Option 154: under path tracing, how much brighter than at its 5-block match a lamp's light may get
/// nearer (0 as made: 3, `PT_NEE_HOT`). At 3 a lamp's light is flat with distance within 2.9 blocks,
/// a torch's pool about 13x dimmer at its foot than the inverse square (rt-accuracy s2); 1000 lifts
/// the plateau. For Ronald's before/after: the default stays until he picks.
pub static LOOK_PT_LAMP_HOT: Config<f32> = Config::named("look_pt_lamp_hot");
/// Option 155: free (`base:reserved_155`): `look_pt_sss_walk`, the subsurface back-ray's start walked
/// inside the block, was taken out on 12-05 (pt-resume; d154: its 0 as made stayed).
/// Option 156: under path tracing, a flame (torch, candle) as a sphere light of this radius in blocks,
/// sampled by solid angle: the exact inverse square outside it, its own radiance inside, no plateau,
/// no per-draw cap and no near cap on a flame's light (glowing blocks keep theirs). 0.09 as made, a
/// torch's flame (Ronald 12-03, "make D default"); 0 the old flame, so arms A to C stay choosable with
/// `look_pt_lamp_hot` and `core:pt_nee_near_cap`. Rt-accuracy s6 arm D.
pub static LOOK_PT_LAMP_SPHERE: Config<f32> = Config::named("look_pt_lamp_sphere");
/// Option 157: under path tracing, the tracer's test of a surface the world drew decides a cutout
/// (leaves, plants, vines) by where the world drew it: passed where nearer than the drawn depth (the
/// raster saw a gap), hit at it (the raster drew it), whatever the ray's own texel (the engine's
/// `RT_CUTOUT_AT`). 1 as made. 0 the ray's own texel: at the leaves' texel edges it disagreed with
/// the raster's alpha test, flickering with the jitter, and 6 % of the nave's leaf pixels each frame
/// kept the world's own leaf light, undenoised: a white speckle (RT parity d158).
pub static LOOK_PT_CUTOUT_DRAWN: Config<f32> = Config::named("look_pt_cutout_drawn");
/// Far faces in the cubes' mask whose every pixel the cubes stand in for get no triangle in the far
/// depth prepass and its shading (`world.wgsl` `vs_lod_cut`, prepass-cost 12-05). 1 as made; 0
/// draws them and leaves their pixels out in the fragment, as before. Same picture.
pub static LOOK_LOD_CUT: Config<f32> = Config::named("look_lod_cut");
/// In the path tracer, the share of a metal's diffuse light it keeps (LabPBR metals: gold, iron,
/// copper blocks). 0.5 as made, the world's pass's own (`lit * (1 - 0.5 * metal)`: with none the
/// storeroom's iron and gold traced near black, pt1_rtxd_m2). 0 is physical and Remix's: a metal
/// only mirrors, so the demo's gold reads dark where ours shone yellow (d38, gap row 14).
pub static LOOK_PT_METAL_DIFFUSE: Config<f32> = Config::named("look_pt_metal_diffuse");
/// Under path tracing, the lamps light the air (Remix gap row 20, `pt_lamp_air` in the pack's
/// `pathtrace.wgsl`): an even medium's density per block, each lamp's light scattered toward the eye
/// from points along the view, shadowed by one ray each, so a brazier glows in the air round it and a
/// lamp's light shows past what shades it. 0.002 as made (Manager 11-27; d61: it lifts the storeroom's
/// darks to Remix's, p5 luma 4.1 against 3.8), 0 off: Remix lights such a medium by every light, the
/// demo's storeroom veiled in its amethyst's purple (d41).
pub static LOOK_PT_LAMP_AIR: Config<f32> = Config::named("look_pt_lamp_air");
/// Bliss's soft sun shadows (Variable_Penumbra_Shadows, 1 as made): a blocker search sets each
/// pixel's filter from 5 to 30 by how far the shadow's caster stands (up to 35 blocks), then 13 taps
/// along its spiral; 0 our fixed 3x3 of the near map (feature audit item 5, 11-26).
pub static LOOK_PCSS: Config<f32> = Config::named("look_pcss");
/// Bliss's screen-space contact shadows toward the sun (SCREENSPACE_CONTACT_SHADOWS, 1 as made):
/// 16 steps of 3 pixels across last frame's solid world toward the light, the darker of it and the
/// map's, also past the map and on the far land; 0 the map alone (feature audit item 6, 11-26).
/// With temporal anti-aliasing on only (as SSAO).
pub static LOOK_CONTACT_SUN: Config<f32> = Config::named("look_contact_sun");
/// Bliss's SSAO (indirect_effect 1; 1 as made since the bliss-parity series: with its denoise pass
/// (fead39273) on, g4 was nearer Bliss at 9 of 12 poses, and the ice cave's one bad shot did not
/// repeat (j1: 9.0 against 9.5 off, 11-26)): 7 taps (twice, over each 2x2) round
/// each point over last frame's solid world cap the sky's facing light and shade all but the sun by
/// the darker of the corner shading and SSAO^6, in place of the post passes' contact and far shade;
/// 0 those passes as before (feature audit item 6, 11-26). On the land lit from the sky only, and with temporal
/// anti-aliasing on (it reads last frame's depth through last frame's camera, which only TAA keeps).
pub static LOOK_SSAO: Config<f32> = Config::named("look_ssao");
/// A measuring pin for parity runs, not a look: with Bliss's chain, 0 (as made) its own eye; above 0
/// the exposure held at this value in Bliss's units (its Manual_exposure_value with AUTO_EXPOSURE
/// off, deferred.vsh) and the Purkinje off (its Purkinje_strength 0), so a pose's sky and land can be
/// read against Bliss's at one exposure (the night sky-to-land gap, 11-27).
pub static LOOK_EXPOSURE_FIXED: Config<f32> = Config::named("look_exposure_fixed");
/// The air over the sky as Bliss's (1 as made; 0 before, to compare): the sky's pixels marched to
/// 4096 blocks (its Distant Horizons distance) and the air with no top while our clouds are off,
/// raised with the eye while they're on (overworld_fog.glsl:94-95, 249-257).
pub static LOOK_AIR_SKY: Config<f32> = Config::named("look_air_sky");
/// Bliss's upper cumulus layer (1 as made): 0 turns it off, as Bliss with CloudLayer1 undefined, a
/// measuring pin for comparing the lower layer alone (the cloud split, 11-27).
pub static LOOK_CLOUD_L1: Config<f32> = Config::named("look_cloud_l1");
/// Bliss's lower cumulus layer (1 as made): 0 turns it off, as Bliss with CloudLayer0 undefined, a
/// measuring pin for comparing the upper layer alone (the cloud split, 11-27).
pub static LOOK_CLOUD_L0: Config<f32> = Config::named("look_cloud_l0");
/// Bliss's upper cumulus layer's density, as a multiple (1 as made, CloudLayer1_density 0.5): a
/// measuring pin for whether thin cover drawn too opaque is the upper layer's over-cover (cs5, 11-27).
pub static LOOK_CLOUD_L1_DENSITY: Config<f32> = Config::named("look_cloud_l1_density");
/// The air's haze (Bliss's Haze_amount, 24 x 1.25 = `BLISS_AIR`) as a multiple, 1 as made: a measuring
/// pin for its share of the night land's sky light, everywhere the fog march runs (cap3, 11-27).
pub static LOOK_AIR_HAZE: Config<f32> = Config::named("look_air_haze");
/// The fog's density (`bliss_fog_density`) as a multiple, 1 as made: a measuring pin to take the
/// dawn mist out alone, the air kept (mf, 11-27: `/air 0 mist` doesn't reach the fog march's fog).
pub static LOOK_FOG_AMT: Config<f32> = Config::named("look_fog_amt");
/// The fog's sky light (its share lit by the clear sky's average) as a multiple, 1 as made: a
/// measuring pin to split the mist's light into the sun's and the sky's (mf, 11-27).
pub static LOOK_FOG_SKY: Config<f32> = Config::named("look_fog_sky");
/// The sky's multiple scattering's background (`atm_multi_k`, Bliss's 0.005 x the sky's average) as a
/// multiple, 1 as made: a measuring pin (am, 11-27; 150 gives the 0.75 we had).
pub static LOOK_ATM_MULTI: Config<f32> = Config::named("look_atm_multi");
/// The drawn sky's and the sky straight down's multiple-scattering background alone (`atm_background`),
/// as a multiple, 1 as made (0.005 x the average); the sky straight down keeps its own 0.75 (ATM_DOWN_K).
pub static LOOK_ATM_BG: Config<f32> = Config::named("look_atm_bg");
/// The sky straight down (`bc_ground_sky`: the clouds' and the fog's sky light) as a multiple, 1 as
/// made: a measuring pin (ccap3, 11-28).
pub static LOOK_GROUND_SKY: Config<f32> = Config::named("look_ground_sky");
/// The clouds' B noise fractal as Bliss's texture (`bc_bf`): 1 as made, 2 one octave (before). Its
/// slot was `look_atm_steps`'s (as, 11-28: Bliss's 10 / 4 steps kept). Since 11-29 the fine erosion
/// is 3 octaves (`bc_r3f`) at 1, 3 and 4 (one octave drew ring loops on thin edges); 0 the one
/// octave erosion as before, for A/Bs. 5: those octaves fine in x and z only, y kept (Bliss's grain has no
/// vertical detail under its slices' spacing; cloud edges, 11-29).
pub static LOOK_CLOUD_FBM: Config<f32> = Config::named("look_cloud_fbm");
/// The sky's march as Bliss's code runs it (`atm_bliss`): 1 as made, 2 ours before (hz, 11-28).
pub static LOOK_ATM_BLISS: Config<f32> = Config::named("look_atm_bliss");
/// The land's sun through Bliss's sunColor march, its steps' air at their start: 1 as made, 2 the
/// midpoint (ours before).
pub static LOOK_LAND_SUN_AT: Config<f32> = Config::named("look_land_sun_at");
/// The dither's pixel for the air, the mist's banks and the soft shadows: 1 (as made) the world's own pixel, as Bliss's; 2
/// a virtual 2048 x 1152 grid, as before (on 1920 x 1080 it left a 15 px lattice in the noon sky; Bliss parity 11-28).
pub static LOOK_FOG_PX: Config<f32> = Config::named("look_fog_px");
/// Row 2 of the Bliss source diff (the noon disc's edge, 11-28), 1 Bliss (default), 2 as made:
/// the faint-cover cut (no cloud under 0.4 % opacity) and where the fog's march ends on a cloud pixel
/// (Bliss: behind the cloud, at the sky's end or the land; as made: at the cloud).
pub static LOOK_CLOUD_CUT: Config<f32> = Config::named("look_cloud_cut");
pub static LOOK_FOG_CLOUD_SPAN: Config<f32> = Config::named("look_fog_cloud_span");
/// Row 3 (sunlit slate's cyan, 11-28), 1 Bliss (default), 2 as made: the material's sky mirror by Bliss's rule
/// (only F0 (1 - 1.3 r) > 0.01, the sky map at the mirror direction, replacing the diffuse) or ours (always, the zenith, added).
pub static MAT_SKY_BLISS: Config<f32> = Config::named("mat_sky_bliss");
/// Section 5 of the Bliss source diff (11-28): the clouds' clock, 1 Bliss's (time of day + (day mod 100) x 24000,
/// default) or 2 as made (the shaders' whole tick count); and the day it reads, 0 the world's own or d + 1 for day d.
pub static LOOK_CLOUD_CLOCK: Config<f32> = Config::named("look_cloud_clock");
pub static LOOK_CLOUD_DAY: Config<f32> = Config::named("look_cloud_day");
/// Section 6 (11-28): the cloudy fog's banks fixed in the world as Bliss's (1, default) or drifting with the wind (2, as made).
pub static LOOK_FOG_STILL: Config<f32> = Config::named("look_fog_still");
/// Section 6 (11-28): Bliss's finish order, the sharpening before the saturation (1, default) or after it (2, as made).
pub static LOOK_SHARPEN_FIRST: Config<f32> = Config::named("look_sharpen_first");
/// Test tooling (Ronald, 11-28: "Yes, test only"): 1 reads Bliss's own noise texture where its clouds and
/// cloudy fog sample it, when a comparison run passes `--bliss-noise <png>` (a local reference copy, never in
/// git or shipped). Off (0) by default. 2 the cumulus erosion alone from it, 3 the cumulus coverage alone
/// (the cloud edge split, 11-29).
pub static LOOK_BLISS_NOISE: Config<f32> = Config::named("look_bliss_noise");
/// The sun's highlight on a mapped texel (the Bliss slate pair, sl 11-28): 1 Bliss's lobe (specular.glsl's GGX
/// x Sun_specular_Strength 10, alpha^2 = r^2.5; default), 2 as made (Smith's visibility, alpha^2 = r^2, no x 10).
pub static MAT_SUN_BLISS: Config<f32> = Config::named("mat_sun_bliss");
/// Layer 0's small cloud field: 1 as made (one octave), 2 with fine octaves (`bc_rf`, cm 11-28, measuring).
pub static LOOK_CLOUD_SMALL: Config<f32> = Config::named("look_cloud_small");
/// Parallax's deep texels out of the sun (the slate grout, sl5 11-29): Bliss's POM writes the displaced depth
/// and its shadow map's normal offset (max(distance / 128, 0.05) blocks) puts texels deeper than that offset
/// into the face's own shadow, so its grout is dark and its tiles lit. 1 that cut about the offset (no acne),
/// 2 from 0.6 of it (the first try, darker), 0 off
/// (every texel in the face's sun, as before; the default until a run has shown the cut).
pub static MAT_POM_DEEP: Config<f32> = Config::named("mat_pom_deep");
/// The HDR world's picture with Bliss's chain (the Mac look test, 12-02: close crowns bleached lime): Hejl's white
/// point (3 as made), the share of the view's metered exposure kept (1 as made; toward 0 every view at the average
/// sunlit view's exposure), how much of each colour's hue the curve keeps (0 as made, Hejl on each channel; 1 the
/// curve on the brightest channel, the others scaled with it; read raw from 0.0001, 0 as made). The colour added after
/// the curve is dev's `look_saturation`.
pub static LOOK_HEJL_WHITE: Config<f32> = Config::named("look_hejl_white");
pub static LOOK_EXPOSURE_LIFT: Config<f32> = Config::named("look_exposure_lift");
pub static LOOK_HUE_KEEP: Config<f32> = Config::named("look_hue_keep");
/// The HDR world's sunlight toward grey, its brightness kept (0 as made: Bliss's whole 4300 K through the air,
/// Ronald 12-02; 0.4 the hdr-veil grey, 1 white). Look.wgsl `sun_white`.
pub static LOOK_SUN_WHITE: Config<f32> = Config::named("look_sun_white");
/// Far crowns' terms left out, bits (0 as made; a sweep knob, F2 forest 12-02): 1 the bottom shade, 2 the turned-face
/// shade, 4 the clumps, 8 the colour from the leaves' opaque texels, 16 the sun and sky through them
/// (`far_crown_sss`); and for a merged far cell of leaves (an imported world's trees), 32 the crown flag (every
/// crown term on it), 64 only the colour from the opaque texels (every far leaf), 128 none of it, 256 the crown light
/// of 12-03 alone (lit as a crown with the opaque texels' colour and no turned-face shade, 32 + 8 + 2 of the sweep).
/// Since 12-04 a merged leaf cell is lit both ways, texel-coloured under the land's light and crown-lit, mixed half
/// and half (Ronald, mint far crowns: "ah yes pls fix"); 512 / 1024 mix 0.3 / 0.7 crown instead.
/// 2048 (debug): far faces in their class's colour (`vs_lod`, `lod_color`; the coarsest tiles magenta).
/// World.wgsl `vs_lod`, `lod_color`.
pub static LOOK_CROWN_TEST: Config<f32> = Config::named("look_crown_test");
/// The duller rain sky (gap 6b, Ronald 12-04: "sure our rain can be little duller", then "Yes, that one"), as a
/// multiple in full rain (eased in by the rain), 0 as made (x0.1 and x0.5), 1 the rain sky before 12-04: the clouds'
/// single-scattered sun light (its forward peak, the patch where the sun stands behind a thin part of the deck), and
/// the fog's and air's (the shafts under it). Look.wgsl `RAIN_CLOUD_SUN`, `RAIN_AIR_SUN`.
pub static LOOK_RAIN_CLOUD_SUN: Config<f32> = Config::named("look_rain_cloud_sun");
pub static LOOK_RAIN_AIR_SUN: Config<f32> = Config::named("look_rain_air_sun");
/// The clouds' many-times-scattered sun in full rain, as a multiple (0 as made). Look.wgsl `RAIN_CLOUD_MULTI`.
pub static LOOK_RAIN_CLOUD_MULTI: Config<f32> = Config::named("look_rain_cloud_multi");
/// The land's moonlight as a multiple (0 as made, 1x). Look.wgsl `OPT_LAND_MOON_K`.
pub static LOOK_LAND_MOON: Config<f32> = Config::named("look_land_moon");
/// The cloud shadow read from its once-a-frame map of each layer's plane where the land is lit from the
/// physical sky (cloud-cost, 12-04: the same values, three taps for ~130 hashes a pixel and a fog step);
/// 1 (or unset) on, 0.5 off: worked out from the noise per pixel, as before, for the A/B. Look.wgsl
/// `bc_map_on`.
pub static LOOK_CLOUD_SHADOW_MAP: Config<f32> = Config::named("look_cloud_shadow_map");
/// The frame look's nine looks a thread each (`fs_frame_look_parts`): 1 or unset on, 0.5 the one texel's serial marches (A/B).
pub static LOOK_FRAME_LOOK_PARTS: Config<f32> = Config::named("look_frame_look_parts");
/// Each cumulus layer's 2D cover read from its once-a-frame map around the eye (`fs_cloud_cover`, cloud-cost 12-05:
/// one tap for five or eight value-noise reads, five times a step of the clouds' trace); 1 (or unset) on, 0.5 off:
/// the noise everywhere, as before, for the A/B. Look.wgsl `bc_cover_map_on`.
pub static LOOK_CLOUD_COVER_MAP: Config<f32> = Config::named("look_cloud_cover_map");
/// The one fog's march with its frame terms worked out once a march (`fog_k`, `sun_ray`: the hour's weights, the
/// shadow maps' points along the ray, the options; cloud-cost 12-05); 1 (or unset) on, 0.5 once a step, as before,
/// for the A/B. Look.wgsl `fog_march_parts`.
pub static LOOK_FOG_HOIST: Config<f32> = Config::named("look_fog_hoist");
/// A measuring pin for the one fog's pass before TAA (effects-cost 12-05; changes the picture, never a setting):
/// 0 (unset) as made; 1 no shadow-map taps, 2 no cloud shadow, 3 no air (Rayleigh, Mie), 4 no fog density,
/// 5 four steps for eight, 6 the pass returns the scene unfogged; the cloud shadow's split (fog-cloud-shadow 12-05):
/// 7 no noise off its map, 8 no map taps, 9 no altostratus; 10 the cloud shadow's exact cuts off (asked on steps
/// the land shades, the altostratus looked up over a full shadow: the A/B's before). Look.wgsl `fog_cost`.
pub static LOOK_FOG_COST: Config<f32> = Config::named("look_fog_cost");
/// The one fog's march asks no shadow on a step with no fog and no air (past the air's cut, above the fog: it adds
/// nothing and dims nothing; effects-cost 12-05); 1 (or unset) on, 0.5 every step as before, for the A/B. The same
/// picture. Look.wgsl `OPT_FOG_SKIP`.
pub static LOOK_FOG_SKIP: Config<f32> = Config::named("look_fog_skip");
/// The cloud shadow's map points along the one fog's ray worked out once a ray (`bc_ray`, as `sun_ray`; effects-cost
/// 12-05); 1 (or unset) on, 0.5 once a step as before, for the A/B. Look.wgsl `OPT_FOG_CLOUD_RAY`.
pub static LOOK_FOG_CLOUD_RAY: Config<f32> = Config::named("look_fog_cloud_ray");
/// Option 185, a measuring pin (postpass-cost 12-05): the last post pass (the merged screen effects, the HDR
/// light, the tone curve and grade, the sharpening and the dither) with one part left out at a time, for the
/// laptop's split of its 3.6-4.8 ms at Medium. 1-12 the merged pass's k-th effect, 20 the sharpening, 21 the
/// HDR light, 22 the tone curve and grade, 23 the dither, 24 the whole finish, 25 the bloomy fog. 0 as made; never in a
/// preset.
pub static LOOK_POST_COST: Config<f32> = Config::named("look_post_cost");
/// Option 186 (postpass-cost 12-05): the bloomy fog's mist-bank march (`bank_hidden`, the last post pass) takes the
/// fog's numbers once a pixel and is not run where the fog's density is 0 everywhere (dry weather at noon); 1 (or
/// unset) on, 0.5 as before, for the A/B. The same picture.
pub static LOOK_BANK_SKIP: Config<f32> = Config::named("look_bank_skip");
/// Option 187 (postpass-cost 12-05): the sharpening's nine finished taps take the finish's frame numbers (Purkinje,
/// the curve's white, the blood moon's cast) once a pixel (`finish_k`); 1 (or unset) on, 0.5 as before, for the
/// A/B. The same picture.
pub static LOOK_FINISH_HOIST: Config<f32> = Config::named("look_finish_hoist");
/// The sun's map asked off the face's own normal, not the normal map's (the slate's dashed grout rows, 11-29):
/// the lookup's normal offset (`shadow_in`) followed each mapped texel's tilt, so texels with steep bevels
/// read the map a little elsewhere and crossed its texels' stairs in dashes. Bliss's shadow fix moves out
/// along the flat normal (Shadows.glsl, method only). 1 the face's normal, 0 the mapped one (as made; the
/// default until a run shows it).
pub static MAT_SHADOW_FLAT: Config<f32> = Config::named("mat_shadow_flat");
/// The normal map's tangent frame from the face's own uv, not its `fract` (the slate's dashed line along a
/// block edge, pom-maps' slices 11-29): `mat_normal` takes the uv's screen derivatives, and a 2x2 quad on a
/// face's edge runs its helper lanes a little past the face (uv just over 1 or under 0), where `fract` wraps a
/// whole tile, so those quads got a wrong frame and lit in quad-sized dashes along the edge. Every other
/// texture read here already differentiates the plain uv.
/// 1 the running uv, 0 `fract` (as made; the default until a run shows it).
pub static MAT_SEAM_UV: Config<f32> = Config::named("mat_seam_uv");
/// How far grass and flowers stand, in blocks (Ronald, 12-03, on the r25 crops: "the grass on Bliss is
/// clearly better"): as far as the cubes reach (`core:view_distance`, Bliss's chunks) or this, whichever is
/// nearer, sinking whole into the ground over the last fifth, their shadows with them (world.wgsl `vs_quad`).
/// 0: as before 12-03, thinned out from 40 to 96 blocks (`core:far_look` 1, `cutout_thinned`).
pub static LOOK_GRASS_REACH: Config<f32> = Config::named("look_grass_reach");
/// The engine's map of the ground's height (`client::ground_map`), which the banks lie on: on with
/// them (`register`'s frame hook keeps it so, however the banks were set).
static GROUND_MAP: Config<bool> = Config::named("core:ground_map");
/// The mist clock: a dawn mist every morning whatever the air (the engine's `evening_mist_floor`),
/// 0 as made (only the air's own), 1 our dampest dawn mist, up to 3.
pub static LOOK_MIST_CLOCK: Config<f32> = Config::named("look_mist_clock");

/// "Bliss match" (Video, Extra): the look's knobs as fitted to Ronald's Bliss at the like-for-like
/// vista (stage 2, 11-22/23: the lsN to lsAA sweeps against bliss_ctl, crew notes
/// bliss-features-missing-1122.md), all switched together. Since 11-24 these are the knobs' own
/// defaults, the game's look (Ronald: "I don't want it to be off by default. Like our game will just
/// look like this", notes/STYLE.md): both columns hold the fitted value, so the switch changes
/// nothing until its Video row goes (the UI session). Each knob
/// keeps its own setting, so one can still be moved after.
/// Material maps (LabPBR `_n`/`_s`, notes/crew/plans/material-maps.md): normal maps and their
/// ambient occlusion (1 on, 0 the faces flat), the specular map's shine (roughness, F0, metals: 1 on,
/// 0 every texel rough stone), parallax occlusion from the height (0 off, 1 low: 16 steps, 2 high:
/// 32 steps with a refined hit and the texels' own shadows, 3 ultra: 64 steps, a longer shadow walk and
/// further out) and its depth (1 LabPBR's quarter block). Rows on the Video screen (`video.rs`).
pub static MAT_NORMALS: Config<f32> = Config::named("mat_normals");
pub static MAT_SPECULAR: Config<f32> = Config::named("mat_specular");
pub static MAT_POM: Config<f32> = Config::named("mat_pom");
/// Down to 0.1 since 11-28: the Bliss reference runs with POM_DEPTH 0.05 (Ronald's settings), a 20th of a
/// block, which is 0.2 here (sl2: our slate tiles stood out as deep steps where Bliss's read as bevels).
pub static MAT_POM_DEPTH: Config<f32> = Config::named("mat_pom_depth");
/// The maps at the path tracer's bounce and reflection hits too (RTX parity, 11-27), and the
/// textures' own subsurface (LabPBR `_s` blue over 64: Remix's leaves, grass, ice).
pub static MAT_PT_MAPS: Config<f32> = Config::named("mat_pt_maps");
pub static MAT_SSS: Config<f32> = Config::named("mat_sss");
/// Parallax read texel by texel with its walls' own normals: 0 never, 1 auto (where the height is drawn
/// in steps, as made), 2 always.
pub static MAT_POM_SHARP: Config<f32> = Config::named("mat_pom_sharp");
pub static LOOK_BLISS: Config<bool> = Config::named("look_bliss");
/// Each knob, its value in the Bliss match, and as made.
pub static BLISS_MATCH: [(&Config<f32>, f32, f32); 22] = [
    // The shade: no glare lift, less fill, the sky light occluded as Bliss's (lsN_ao3).
    (&LOOK_GLARE, 0.0, 0.0),
    (&LOOK_FILL, 1.0, 1.0),
    (&LOOK_AO_POWER, 4.0, 4.0),
    // The evening's blue hour (lsZ_tw2, lsAA_tw3).
    (&LOOK_TWILIGHT, 0.5, 0.5),
    // Water: absorbed by depth, no foam, Bliss's mirror, a darker body (lsP_water).
    (&LOOK_WATER_ABSORB, 1.0, 1.0),
    (&LOOK_WATER_FOAM, 0.0, 0.0),
    (&LOOK_WATER_MIRROR, 1.0, 1.0),
    (&LOOK_WATER_BODY, 0.35, 0.35),
    // The air with the sun low: the near air's blue, the far haze keeping the sky's colour, the
    // sun's wide glare, the evening sky blue away from the sun (lsS_mix, lsX_air3, lsW_air2).
    (&LOOK_LOW_AIR, 0.75, 0.75),
    (&LOOK_HAZE, 1.6, 1.6),
    (&LOOK_HAZE_SUN, 0.0, 0.0),
    (&LOOK_SUN_GLOW, 1.0, 1.0),
    (&LOOK_EVENING_AWAY, 1.0, 1.0),
    // The evening sun kept red on the tops at 18:30, the shade under it darker (lsAL_lowsun3).
    (&LOOK_LOW_SUN_KEEP, 0.6, 0.6),
    (&LOOK_EVENING_SHADE, 0.5, 0.5),
    // The added airs half gone by 18:30, as Bliss's land dims (lsAM_airfade: 1 lost the shade's blue).
    (&LOOK_AIR_FADE, 0.5, 0.5),
    // The shade lit by the sky alone, no golden fill: 18:00 shade light lavender 113 102 118 (Bliss
    // 82 84 107, ours as made cream 186 159 130), 18:30 near land 37 38 73 (Bliss 35 37 70);
    // 08:00 the same, 19:00 outside the golden hours (lsAR_glow2).
    (&LOOK_GLOW_FILL, 0.0, 0.0),
    // The low sun a near-white disc with a wide glow (lv5, 11-24).
    (&LOOK_SUN_DISC, 1.0, 1.0),
    // The dawn mist as banks over the land, and their dawn tint (lv8-lv16, 11-24; 18:00 with them on
    // as before from lv14). They show where the air has mist: a dry dawn has none.
    (&LOOK_MIST_DOMES, 1.0, 1.0),
    (&LOOK_MIST_DAWN_TINT, 1.0, 1.0),
    // The sun's shadows to 192 blocks, then the sky light's mask (the condition matrix, 11-24; 192
    // since 12-04, Ronald: "yes" to sharp sun shadows to 192 like Bliss's, r27: at 128 the mid map's
    // soft edges began on the hillsides Bliss draws sharp).
    (&LOOK_SHADOW_REACH, 192.0, 192.0),
    // The sun's glow one smooth lobe, as Bliss's sky (11-25).
    (&LOOK_SKY_LOBE, 1.0, 1.0),
];

/// Switches the Bliss match on (every knob to its fitted value) or off (every knob as made).
pub fn set_bliss_match(on: bool) {
    for (knob, bliss, made) in BLISS_MATCH.iter() {
        knob.set(if on { *bliss } else { *made });
    }
    LOOK_BLISS.set(on);
}

/// The pack's `options` line: the settings in the order `look.wgsl` reads them.
// Slots from 117 (Manager, 11-28, so two branches never take the same one): RTX parity 117-119 and 140-159, Bliss parity
// 120-139; New settings 169-175, Living fire 176-177, Path tracing 178-179, cloud cost 180-181, effects cost 182-184, post-pass cost 185-187, bloomy fog detail 188 (12-05), water style 189 (12-05), clear air 190 (12-08: the engine's `core:test_fog`). A `base:reserved_*` name holds a slot another branch fills on its merge (no such setting: it reads 0).
pub const OPTIONS: &str = "base:look_exposure, base:look_sun, base:look_sun_warmth, base:look_fill, base:look_fill_cool, \
base:look_contrast, base:look_saturation, base:look_shade, base:look_haze, base:look_fog, base:night_light, base:night_moon, \
base:look_canopy, base:look_shafts, core:view_distance, base:look_storybook, base:fx_night_sky, base:fx_shooting_stars, \
base:moon_size, base:fx_glow, base:fx_biome_air, base:fx_sparkle, base:look_curve, base:look_bloom, base:look_auto_exposure, base:look_sky_light, base:look_foliage_test, base:look_white, base:look_ao_test, base:look_sharpen, base:look_leaf_sun, base:look_leaf_holes, base:look_leaf_light, base:look_debug, base:look_sky_hue, base:look_exposure_abs, base:look_split_warm, base:look_evening_mist, base:look_bloom_add, base:look_cirrus_off, base:look_glare, base:look_ao_power, base:look_water_absorb, base:look_water_foam, base:look_water_mirror, base:look_twilight, base:look_water_body, base:look_low_air, base:look_haze_sun, base:look_sun_glow, base:look_evening_away, base:look_mist_tint, base:look_low_sun_keep, base:look_evening_shade, base:look_air_fade, base:look_glow_fill, base:look_mist_dawn_tint, base:look_mist_domes, base:look_horizon_lift, base:look_sun_disc, base:look_dawn_sky, base:look_bank_dense, base:look_bank_sun, base:look_bank_shade, base:look_shadow_reach, base:look_bank_fall, base:look_bank_edge, base:look_bank_top, base:look_mist_steps, base:look_sky_lobe, base:look_chain, base:look_sky_phys, base:look_fog_one, base:look_chain_night, base:look_weather, base:look_rain_dark, base:look_rain_mirror, base:look_cave_fog, base:look_remix_grade, base:look_pcss, base:look_contact_sun, base:look_ssao, base:look_remix_units, base:look_pt_glow, base:look_pt_lamp_hue, base:look_pt_glow_remix, base:look_pt_glow_sat, base:look_pt_metal_diffuse, base:look_pt_lamp_air, base:look_remix_sun, base:mat_normals, base:mat_specular, base:mat_pom, base:mat_pom_depth, base:mat_pt_maps, base:mat_sss, base:mat_pom_sharp, base:look_exposure_fixed, base:look_air_sky, base:look_cloud_l1, base:look_cloud_l0, base:look_cloud_l1_density, base:look_air_haze, base:look_fog_amt, base:look_fog_sky, base:look_atm_multi, base:look_atm_bg, base:look_ground_sky, base:look_cloud_fbm, base:look_atm_bliss, base:look_land_sun_at, base:look_pt_glow_level, base:look_pt_cache_frames, base:look_pt_bounces, base:look_remix_local_px, base:look_pt_glow_cell, base:look_pt_sky_seen, base:look_pt_firefly, base:look_remix_exposure, base:look_pt_lamp_remix, \
base:look_fog_px, base:look_cloud_cut, base:look_fog_cloud_span, base:mat_sky_bliss, base:look_cloud_clock, base:look_cloud_day, base:look_fog_still, base:look_sharpen_first, base:look_bliss_noise, base:mat_sun_bliss, base:look_cloud_small, base:mat_pom_deep, base:look_hejl_white, base:look_exposure_lift, base:look_hue_keep, base:look_sun_white, base:look_crown_test, base:mat_shadow_flat, base:mat_seam_uv, base:look_grass_reach, base:look_pt_glass_remix, base:look_pt_sky_dome, base:look_remix_meter, base:look_pt_open_traced, base:look_pt_rough_remix, base:look_remix_clouds, base:look_remix_fade, base:look_pt_amethyst_remix, base:look_remix_rain, base:look_pt_sss_remix, base:look_pt_emit_remix, base:look_remix_air, base:look_rt_alpha_exact, base:look_sun_cone, base:look_pt_lamp_hot, base:reserved_155, base:look_pt_lamp_sphere, base:look_pt_cutout_drawn, base:look_lod_cut, base:reserved_159, base:fx_fire, base:look_dark_rooms, base:look_dark_nights, base:look_rain_cloud_sun, base:look_rain_air_sun, base:look_cloud_shadow_map, base:look_frame_look_parts, base:look_pt_glow_dbg, base:look_glow_core, base:fog_strength, base:fx_motion_blur, base:fx_dof, base:dof_strength, base:reserved_173, base:look_land_moon, base:look_rain_cloud_multi, base:look_glow_flame, base:reserved_177, base:look_pt_cache_bounces, base:look_pt_cache_lamps, base:look_cloud_cover_map, base:look_fog_hoist, base:look_fog_cost, base:look_fog_skip, base:look_fog_cloud_ray, base:look_post_cost, base:look_bank_skip, base:look_finish_hoist, base:bloomy_fog_res, base:look_water_style, core:test_fog";

/// The settings of `OPTIONS` baked into the world shader (`bake` in `pack.cfg`, the engine's
/// `packs::bake_slots`): composed with their values as constants (`BAKE_OPT_<slot>` in
/// `look.wgsl`'s `bliss_chain` and `sky_phys_on`), so the code the switches leave out is not in the
/// world's pipelines; changed in a game, the world shader compiles again behind. As uniforms they
/// kept the stack before the chain and the hand-made sky live: 1.05 M words in the translucent
/// shader, 0.43 M baked (first-compile-3, 12-04). Parallax's level (`base:mat_pom`) too: off, its
/// march is not compiled in (a Mali-G52's opaque shader spilled 2912 bytes of stack for it, 560
/// without; malioc, 12-05).
pub const BAKE: &str = "base:look_chain, base:look_sky_phys, base:mat_pom";

/// How many settings `OPTIONS` names (its commas plus one).
pub const OPTION_COUNT: usize = {
    let b = OPTIONS.as_bytes();
    let (mut i, mut n) = (0, 1);
    while i < b.len() {
        if b[i] == b',' {
            n += 1;
        }
        i += 1;
    }
    n
};
// The engine reads at most 192 (`packs::MAX_OPTIONS`; past it the rest read 0 in the shaders): a
// longer list fails the build, not the picture.
const _: () = assert!(OPTION_COUNT <= 192, "look.rs OPTIONS: more than the engine's 192 pack options");

#[cfg(test)]
mod option_slots {
    /// Each baked setting (`BAKE`) is in `OPTIONS`, and `look.wgsl` reads its constant by its slot.
    #[test]
    fn baked_options_are_read_by_their_slot() {
        let names: Vec<&str> = super::OPTIONS.split(',').map(str::trim).collect();
        let look = include_str!("../shaderpack/look.wgsl");
        for b in super::BAKE.split(',').map(str::trim) {
            let slot = names
                .iter()
                .position(|n| *n == b)
                .unwrap_or_else(|| panic!("BAKE: {b} is not in OPTIONS"));
            assert!(look.contains(&format!("BAKE_OPT_{slot}")), "look.wgsl reads no BAKE_OPT_{slot} for {b}");
        }
    }

    /// Each `const OPT_*: u32 = Nu;` in the pack's WGSL takes its own slot inside `OPTIONS`: two
    /// branches that took the same slot (82-88, round 9) fail here after their merge.
    #[test]
    fn pack_option_slots_are_unique_and_named() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/shaderpack");
        let mut seen = std::collections::HashMap::new();
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            if path.extension().is_none_or(|x| x != "wgsl") {
                continue;
            }
            for line in std::fs::read_to_string(&path).unwrap().lines() {
                let l = line.trim();
                let Some(rest) = l.strip_prefix("const OPT_") else { continue };
                let Some((name, v)) = rest.split_once(": u32 = ") else { continue };
                let Ok(slot) = v
                    .trim_end_matches(';')
                    .trim_end_matches('u')
                    .parse::<usize>()
                else {
                    continue;
                };
                assert!(slot < super::OPTION_COUNT, "OPT_{name} reads slot {slot}, past OPTIONS' {}", super::OPTION_COUNT);
                if let Some(other) = seen.insert(slot, name.to_string()) {
                    assert_eq!(other, name, "OPT_{other} and OPT_{name} both read slot {slot}");
                }
            }
        }
    }
}

/// Every setting here is on the Developer page (`developer::page`): players pick presets and
/// quality on the Video screen, the fitted values are tuned on its Developer tab (Ronald 11-24).
pub fn register(r: &mut Registry) {
    // By day: how bright the picture is taken, the sun's strength and warmth (-1 whiter, +1 toward
    // a 4300 K orange), the sky's fill light in the shade and how cool it is (-1 neutral, +1 bluer),
    // the curve's contrast, the colour after it, how fast the sky's light fades under cover (more:
    // darker forest floors), the haze over distance and the fog's light.
    crate::developer::page(r.config(&LOOK_EXPOSURE).float(1.0, 0.5, 2.0));
    crate::developer::page(r.config(&LOOK_SUN).float(1.0, 0.5, 2.0));
    crate::developer::page(r.config(&LOOK_SUN_WARMTH).float(0.0, -1.0, 1.0));
    crate::developer::page(r.config(&LOOK_FILL).float(1.0, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_FILL_COOL).float(0.0, -1.0, 1.0));
    crate::developer::page(r.config(&LOOK_CONTRAST).float(1.0, 0.8, 1.3));
    crate::developer::page(r.config(&LOOK_SATURATION).float(1.0, 0.0, 1.3));
    crate::developer::page(r.config(&LOOK_SHADE).float(1.0, 0.0, 2.0));
    // 1.6: Ronald's pick, "crisp + more depth" (11-05).
    crate::developer::page(r.config(&LOOK_HAZE).float(1.6, 0.0, 3.0));
    crate::developer::page(r.config(&LOOK_FOG).float(1.0, 0.0, 2.0));
    // By night (dark by design): the night's sky light and the moon's light.
    crate::developer::page(r.config(&NIGHT_LIGHT).float(1.0, 0.3, 2.0));
    crate::developer::page(r.config(&NIGHT_MOON).float(1.0, 0.3, 2.0));
    // Under a forest's canopy (how closed it is comes from the biome, `vitals::air::CANOPY`): how
    // dim and green the shade under the leaves is, with its sunflecks, and how strong the light
    // shafts through the crown gaps are.
    crate::developer::page(r.config(&LOOK_CANOPY).float(1.0, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_SHAFTS).float(1.0, 0.2, 3.0));
    // The HDR world's picture: 0 Lottes's curve (the look as made), 1 Hejl's (the default, Ronald's
    // pick of 11-05: "Hejl 2015"), 2 AgX; bloom 0 none to 3;
    // the exposure following the view, 0 fixed to 2.
    crate::developer::page(r.config(&LOOK_CURVE).float(1.0, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_BLOOM).float(1.0, 0.0, 3.0));
    crate::developer::page(r.config(&LOOK_AUTO_EXPOSURE).float(1.0, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_SKY_LIGHT).float(1.0, 0.2, 1.5));
    crate::developer::page(r.config(&LOOK_FOLIAGE_TEST).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_WHITE).float(1.6, -1.0, 2.5));
    crate::developer::page(r.config(&LOOK_AO_TEST).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_SHARPEN).float(0.4, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_LEAF_SUN).float(1.0, 0.0, 4.0));
    crate::developer::page(r.config(&LOOK_LEAF_HOLES).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_LEAF_LIGHT).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_DEBUG).float(0.0, 0.0, 30.0));
    crate::developer::page(r.config(&LOOK_SKY_HUE).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_EXPOSURE_ABS).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_SPLIT_WARM).float(0.7, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_EVENING_MIST).float(0.0, 0.0, 3.0));
    crate::developer::page(r.config(&LOOK_BLOOM_ADD).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_CIRRUS_OFF).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_GLARE).float(0.0, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_AO_POWER).float(4.0, 0.0, 8.0));
    crate::developer::page(r.config(&LOOK_WATER_ABSORB).float(1.0, 0.0, 4.0));
    crate::developer::page(r.config(&LOOK_WATER_FOAM).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_WATER_MIRROR).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_TWILIGHT).float(0.5, 0.0, 8.0));
    crate::developer::page(r.config(&LOOK_WATER_BODY).float(0.35, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_WATER_STYLE).float(1.0, 0.0, 3.0));
    crate::developer::page(r.config(&LOOK_LOW_AIR).float(0.75, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_HAZE_SUN).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_SUN_GLOW).float(1.0, 0.0, 4.0));
    crate::developer::page(r.config(&LOOK_EVENING_AWAY).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_MIST_TINT).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_LOW_SUN_KEEP).float(0.6, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_EVENING_SHADE).float(0.5, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_AIR_FADE).float(0.5, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_GLOW_FILL).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_MIST_DAWN_TINT).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_MIST_DOMES).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_HORIZON_LIFT).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_SUN_DISC).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_DAWN_SKY).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_BANK_DENSE).float(0.0, 0.0, 5.0));
    crate::developer::page(r.config(&LOOK_BANK_SUN).float(0.0, 0.0, 5.0));
    crate::developer::page(r.config(&LOOK_BANK_SHADE).float(0.0, 0.0, 10.0));
    crate::developer::page(r.config(&LOOK_SHADOW_REACH).float(192.0, 0.0, 1024.0));
    crate::developer::page(r.config(&LOOK_BANK_FALL).float(0.0, 0.0, 4.0));
    crate::developer::page(r.config(&LOOK_BANK_EDGE).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_BANK_TOP).float(0.0, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_MIST_STEPS).float(0.0, 0.0, 16.0));
    crate::developer::page(r.config(&LOOK_SKY_LOBE).float(1.0, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_CHAIN).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_SKY_PHYS).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_FOG_ONE).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_CHAIN_NIGHT).float(0.08, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_WEATHER).float(1.0, 0.0, 10.0));
    crate::developer::page(r.config(&LOOK_RAIN_DARK).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_RAIN_MIRROR).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_CAVE_FOG).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_REMIX_GRADE).float(0.0, 0.0, 3.0));
    // 6.5: fitted on the demo's day frames (r1, 11-27: cherry -10 and cathedral -14 luma at 6, the
    // picture doubling a step there, where the demo's day sits past its +1.5 EV clamp).
    crate::developer::page(r.config(&LOOK_REMIX_UNITS).float(6.5, -16.0, 16.0));
    crate::developer::page(r.config(&LOOK_REMIX_SUN).float(0.0, 0.0, 6.0).step(1.0));
    crate::developer::page(r.config(&LOOK_PT_GLOW).float(2.0, 0.0, 8.0));
    crate::developer::page(r.config(&LOOK_PT_LAMP_HUE).float(0.0, 0.0, 1.0));
    // (Our `look_pt_glow` 2 is about 226 of Remix's units for a level-5 light: 4-64 were dimmer, d28.)
    crate::developer::page(r.config(&LOOK_PT_GLOW_REMIX).float(1024.0, 0.0, 8192.0));
    crate::developer::page(r.config(&LOOK_PT_GLOW_DBG).float(0.0, 0.0, 4.0).step(1.0));
    crate::developer::page(r.config(&LOOK_GLOW_CORE).float(9.0, 0.0, 15.0).step(1.0));
    crate::developer::page(r.config(&LOOK_GLOW_FLAME).float(15.0, 0.0, 15.0).step(1.0));
    crate::developer::page(r.config(&LOOK_PT_GLOW_SAT).float(0.0, 0.0, 4.0));
    crate::developer::page(r.config(&LOOK_PT_GLOW_LEVEL).float(2.0, 0.0, 4.0));
    crate::developer::page(r.config(&LOOK_PT_CACHE_FRAMES).float(24.0, 4.0, 4096.0));
    crate::developer::page(r.config(&LOOK_PT_BOUNCES).float(1.0, 1.0, 2.0).step(1.0));
    crate::developer::page(
        r.config(&LOOK_PT_CACHE_BOUNCES)
            .float(4.0, 0.0, 8.0)
            .step(1.0),
    );
    crate::developer::page(
        r.config(&LOOK_PT_CACHE_LAMPS)
            .float(1.0, 0.0, 1.0)
            .step(1.0),
    );
    crate::developer::page(r.config(&LOOK_REMIX_LOCAL_PX).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_PT_GLOW_CELL).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_PT_SKY_SEEN).float(0.0, 0.0, 16.0));
    crate::developer::page(r.config(&LOOK_PT_FIREFLY).float(0.0, 0.0, 64.0));
    crate::developer::page(r.config(&LOOK_REMIX_EXPOSURE).float(0.21405728, 0.01, 1.0));
    crate::developer::page(r.config(&LOOK_PT_LAMP_REMIX).float(0.0, 0.0, 4.0));
    crate::developer::page(
        r.config(&LOOK_PT_GLASS_REMIX)
            .float(0.0, 0.0, 2.0)
            .step(1.0),
    );
    crate::developer::page(r.config(&LOOK_PT_SKY_DOME).float(0.0, 0.0, 4.0));
    crate::developer::page(r.config(&LOOK_REMIX_METER).float(0.0, 0.0, 1.0).step(1.0));
    crate::developer::page(
        r.config(&LOOK_PT_OPEN_TRACED)
            .float(0.0, 0.0, 1.0)
            .step(1.0),
    );
    crate::developer::page(
        r.config(&LOOK_PT_ROUGH_REMIX)
            .float(0.0, 0.0, 1.0)
            .step(1.0),
    );
    crate::developer::page(r.config(&LOOK_REMIX_CLOUDS).float(0.0, 0.0, 4.0).step(1.0));
    // At 3 the clouds take the mod's own shapes: its 32 palette volumes (`remix_clouds::atlas`),
    // built on the client once the setting is first on, for the pack at `scene.pack_data.x`.
    r.data_texture(0, "base:look_remix_clouds", crate::remix_clouds::ATLAS_W as u32, crate::remix_clouds::ATLAS_H as u32, |b| {
        b.copy_from_slice(&crate::remix_clouds::atlas())
    });
    crate::developer::page(r.config(&LOOK_REMIX_FADE).float(0.0, 0.0, 64.0).step(1.0));
    crate::developer::page(r.config(&LOOK_PT_AMETHYST_REMIX).float(0.0, 0.0, 4.0));
    crate::developer::page(r.config(&LOOK_REMIX_RAIN).float(0.0, 0.0, 1.0).step(1.0));
    crate::developer::page(r.config(&LOOK_PT_SSS_REMIX).float(0.0, 0.0, 1.0).step(1.0));
    crate::developer::page(r.config(&LOOK_PT_EMIT_REMIX).float(2.0, 0.0, 2.0).step(1.0));
    crate::developer::page(r.config(&LOOK_REMIX_AIR).float(0.0, 0.0, 1.0).step(1.0));
    crate::developer::page(
        r.config(&LOOK_RT_ALPHA_EXACT)
            .float(1.0, 0.0, 1.0)
            .step(1.0),
    );
    crate::developer::page(r.config(&LOOK_SUN_CONE).float(4.65, 0.0, 30.0));
    crate::developer::page(r.config(&LOOK_PT_LAMP_HOT).float(0.0, 0.0, 1000.0));
    crate::developer::page(r.config(&LOOK_PT_LAMP_SPHERE).float(0.09, 0.0, 0.5));
    crate::developer::page(
        r.config(&LOOK_PT_CUTOUT_DRAWN)
            .float(1.0, 0.0, 1.0)
            .step(1.0),
    );
    crate::developer::page(r.config(&LOOK_LOD_CUT).float(1.0, 0.0, 1.0).step(1.0));
    crate::developer::page(r.config(&LOOK_PT_METAL_DIFFUSE).float(0.5, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_PT_LAMP_AIR).float(0.002, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_PCSS).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_CONTACT_SUN).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_SSAO).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_EXPOSURE_FIXED).float(0.0, 0.0, 13.0));
    crate::developer::page(r.config(&LOOK_AIR_SKY).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_CLOUD_L1).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_CLOUD_L0).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_CLOUD_L1_DENSITY).float(1.0, 0.0, 4.0));
    crate::developer::page(r.config(&LOOK_AIR_HAZE).float(1.0, 0.0, 4.0));
    crate::developer::page(r.config(&LOOK_FOG_AMT).float(1.0, 0.0, 4.0));
    crate::developer::page(r.config(&LOOK_FOG_SKY).float(1.0, 0.0, 4.0));
    crate::developer::page(r.config(&LOOK_ATM_MULTI).float(1.0, 0.0, 200.0));
    crate::developer::page(r.config(&LOOK_ATM_BG).float(1.0, 0.0, 200.0));
    crate::developer::page(r.config(&LOOK_GROUND_SKY).float(1.0, 0.0, 20.0));
    crate::developer::page(r.config(&LOOK_CLOUD_FBM).float(1.0, 0.0, 5.0));
    crate::developer::page(r.config(&LOOK_ATM_BLISS).float(1.0, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_LAND_SUN_AT).float(1.0, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_FOG_PX).float(1.0, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_CLOUD_CUT).float(1.0, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_FOG_CLOUD_SPAN).float(1.0, 0.0, 2.0));
    crate::developer::page(r.config(&MAT_SKY_BLISS).float(1.0, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_CLOUD_CLOCK).float(1.0, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_CLOUD_DAY).float(0.0, 0.0, 101.0));
    crate::developer::page(r.config(&LOOK_FOG_STILL).float(1.0, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_SHARPEN_FIRST).float(1.0, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_BLISS_NOISE).float(0.0, 0.0, 3.0));
    crate::developer::page(r.config(&MAT_SUN_BLISS).float(1.0, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_CLOUD_SMALL).float(1.0, 0.0, 2.0));
    crate::developer::page(r.config(&MAT_POM_DEEP).float(0.0, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_HEJL_WHITE).float(0.0, 0.0, 12.0));
    crate::developer::page(r.config(&LOOK_EXPOSURE_LIFT).float(0.0, 0.0, 2.0));
    crate::developer::page(r.config(&LOOK_HUE_KEEP).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_SUN_WHITE).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_CROWN_TEST).float(0.0, 0.0, 4095.0));
    crate::developer::page(r.config(&LOOK_RAIN_CLOUD_SUN).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_RAIN_AIR_SUN).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_RAIN_CLOUD_MULTI).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_LAND_MOON).float(0.0, 0.0, 8.0));
    crate::developer::page(r.config(&LOOK_CLOUD_SHADOW_MAP).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_FRAME_LOOK_PARTS).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_CLOUD_COVER_MAP).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_FOG_HOIST).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_FOG_COST).float(0.0, 0.0, 10.0));
    crate::developer::page(r.config(&LOOK_FOG_SKIP).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_FOG_CLOUD_RAY).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_POST_COST).float(0.0, 0.0, 25.0));
    crate::developer::page(r.config(&LOOK_BANK_SKIP).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_FINISH_HOIST).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&MAT_SHADOW_FLAT).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&MAT_SEAM_UV).float(0.0, 0.0, 1.0));
    crate::developer::page(r.config(&LOOK_GRASS_REACH).float(1024.0, 0.0, 1024.0));
    crate::developer::page(r.config(&LOOK_MIST_CLOCK).float(0.0, 0.0, 3.0));
    crate::developer::page(r.config(&LOOK_BLISS).bool(true));
    crate::developer::page(r.config(&MAT_NORMALS).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&MAT_SPECULAR).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&MAT_POM).float(2.0, 0.0, 3.0));
    crate::developer::page(r.config(&MAT_POM_DEPTH).float(1.0, 0.1, 2.0));
    crate::developer::page(r.config(&MAT_PT_MAPS).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&MAT_SSS).float(1.0, 0.0, 1.0));
    crate::developer::page(r.config(&MAT_POM_SHARP).float(1.0, 0.0, 2.0));
    r.client_frame(|_| {
        let want = LOOK_MIST_DOMES.get() > 0.0;
        if GROUND_MAP.get() != want {
            GROUND_MAP.set(want);
        }
        // The near map as far as the shader trusts it (Ultra's 192: the engine's 128 left the band
        // past it to the far map's block-wide texels, a whole sunlit slope in shade; ub4). Another
        // pack keeps the engine's own.
        let reach =
            if crate::shaderpack::is_ours(&weft_sdk::settings::SHADER_PACK.get()) { LOOK_SHADOW_REACH.get().round() as i32 } else { 0 };
        if NEAR_MAP_REACH.get() != reach {
            NEAR_MAP_REACH.set(reach);
        }
    });
}
