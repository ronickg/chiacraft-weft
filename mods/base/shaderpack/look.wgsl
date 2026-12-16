// chiacraft's look, put in front of every file of the pack (`mods/base/src/shaderpack.rs`): the
// colors of the day, the sky, how light falls on things, the haze and the final grade. Everything
// is worked out in linear light above 1 where it is bright, and `display` brings it to the screen.

// ---- what kind of frame this is ----

// A dimension without sky light gets the sun straight up and nothing above the horizon
// (`Client::sun`): the pack then leaves its sky and fog to the engine.
fn open_sky() -> bool {
    return !(scene.sun.x == 0.0 && scene.sun.z == 0.0);
}

// With the eye in a liquid the engine's fog is the liquid's: water's starts behind the eye (-8),
// lava's ends within a block (`base` blocks.rs). Not "the fog no longer starts at 0.6 of its end":
// since 11-20 the engine's rain mist starts at 0.12 of its 110-170 blocks too, and every rain drew
// as under water, the whole frame teal (the condition matrix, 11-24). A scene with no fog at all
// (start and end 0) is in none, as with the old test: with `end < 8` alone the live game froze on
// the reload (lv18, 11-24).
fn in_liquid() -> bool {
    return scene.params.x < 0.0 || (scene.params.y > 0.0 && scene.params.y < 8.0);
}

// How hard it rains, 0..1 (the engine puts it beside the fog's color).
// `base:look_remix_rain` (option 148, 0 as made): rain as the RTX Remix mod's (remix_source_diff
// "Rain"; Apache-2.0, see NOTICE): `LightManager.java:95-100, 1099-1122` dims the sun to 0.25 % of
// clear in rain (0.075 of 30), and the mod has no wet, puddle or material change at all, so here no
// Bliss wetness (`rain_on_ground`, `rain_smooth`) and the sun's light (`palette().sun`) times
// mix(1, 0.0025, rain). Remix's overcast dome (mean (0.239, 0.269, 0.311) x 3) is not here yet.
const OPT_REMIX_RAIN: u32 = 148u;
fn remix_rain_on() -> bool {
    return fantasy_opt(OPT_REMIX_RAIN) > 0.5;
}
fn rain_amount() -> f32 {
    // None in the calm-and-dry pipelines (`DRY`: the engine draws with them only when it is 0).
    if DRY {
        return 0.0;
    }
    return clamp(scene.fog_color.w, 0.0, 1.0);
}

// Cloud cover leads precipitation. Leaves, puddles and the local fog
// respond only to drops at the camera, including the clearing tail.
fn local_rain() -> f32 {
    if DRY {
        return 0.0;
    }
    return scene.weather_flow.z;
}

// Larger drops and the wet surface use the same clock and point of
// impact. The weather billboard turns about this point, so a turn of
// the camera cannot slide a ring across the ground. Match scene.eye's
// 8192-block wrap, including columns straddling the origin.
struct RainStrike {
    offset: vec2<f32>,
    age: f32,
    energy: f32,
}

fn rain_strike(column: vec2<i32>) -> RainStrike {
    let cell = column & vec2(8191);
    let offset = (vec2(cloud_hash(821u, cell), cloud_hash(823u, cell)) - 0.5) * 0.36;
    let period = mix(0.56, 0.81, cloud_hash(827u, cell));
    let clock = scene.params.w / period + cloud_hash(829u, cell);
    let strike_index = u32(floor(clock));
    // Reserve time before the strike for the trail, and after it for
    // the second crest to decay. Change the seed only between strikes.
    let age = (fract(clock) - 0.25) * period - 0.06 * cloud_hash(839u + strike_index, cell);
    return RainStrike(offset, age, mix(0.48, 1.0, cloud_hash(853u + strike_index, cell)));
}

// How wet the ground is where the player is, 0..1: it wets as rain falls and dries over minutes
// after (`scene.canopy.y`, the engine's, at the pace the base mod's air gives).
fn ground_wet() -> f32 {
    if DRY {
        return 0.0;
    }
    return clamp(scene.canopy.y, 0.0, 1.0);
}

// Rain on the ground seen at `rel` (camera relative; `pos` the world's), its colour `c`, its normal
// `n`, its sky light `sky` (0..1): wet and darker out under the sky, puddles on flat open ground.
// `leafy`: leaves and plants, wet less. The world's pass and the path tracer both (`pathtrace.wgsl`:
// traced, the ground stayed dry and bright in the rain, w27).
fn rain_on_ground(c_in: vec3<f32>, n: vec3<f32>, rel: vec3<f32>, pos: vec3<f32>, sky: f32, leafy: bool) -> vec3<f32> {
    return rain_surface(c_in, n, rel, pos, sky, leafy, rain_smooth(sky, pos));
}

fn rain_surface(c_in: vec3<f32>, n: vec3<f32>, rel: vec3<f32>, pos: vec3<f32>, sky: f32,
                leafy: bool, smoothness: f32) -> vec3<f32> {
    var c = c_in;
    if remix_rain_on() {
        return c;
    }
    // The fine film is local and world anchored. It fades well before
    // the distant terrain transition. Use lit colour so it cannot glow.
    if (!CALM || scene.weather_flow.w > 0.0) && sky > 0.82 && dot(rel, rel) < 576.0 && !in_liquid() {
        let nearby = (1.0 - smoothstep(12.0, 24.0, length(rel))) * smoothstep(0.82, 1.0, sky);
        if n.y > 0.5 && air_mist() > 0.0 && scene.sun.x > 0.0 && scene.ground.z < 0.01 {
            let dawn = smoothstep(-0.33, -0.1, scene.sun.y) * (1.0 - smoothstep(0.08, 0.42, scene.sun.y));
            let dew = dawn * smoothstep(0.01, 0.1, air_mist()) * (1.0 - smoothstep(2.0, 7.0, length(wind_now())))
                * nearby * n.y * (1.0 - local_rain());
            if dew > 0.0 {
                let grain = noise3(pos * 6.0);
                let ice = smoothstep(-5.0, 14.0, pos.y - SEA_LEVEL - scene.canopy.w);
                let rim = pow(1.0 - clamp(dot(n, -normalize(rel)), 0.0, 1.0), 3.0);
                let bead = smoothstep(0.46, 0.82, grain);
                let frost = vec3(0.86, 0.95, 1.0) * luma(c) * 1.65;
                c = mix(c * (1.0 + dew * bead * (0.4 * rim - 0.055)), frost, 0.62 * ice * dew * bead);
            }
        }
        if !leafy && abs(n.y) < 0.25 && scene.weather_flow.w > 0.0 {
            let runoff = nearby * scene.weather_flow.w * rain_fog_at(pos.y);
            let horizontal = select(pos.x, pos.z, abs(n.x) > abs(n.z));
            let strip = horizontal * 4.0 + 0.09 * sin(pos.y * 3.0 + horizontal);
            let key = hash3(vec3<i32>(i32(floor(strip)), 13, 8));
            let track = 1.0 - smoothstep(0.015, 0.11, abs(fract(strip) - (0.2 + key * 0.6)));
            let head = fract(pos.y * 0.72 + scene.params.w * (0.48 + 0.58 * key) + key);
            c *= 1.0 + runoff * track * smoothstep(0.3, 0.8, key) * (0.32 * exp(-head * 16.0) - 0.14);
        }
    }
    // Leaves and vines are two-sided cutouts. A back face would otherwise
    // reflect the full horizon even under a closed canopy. Keep the glint
    // proportional to received light, with no planar reflection in the gaps.
    if leafy {
        let wet = clamp(smoothness, 0.0, 1.0);
        let rim = 1.0 - min(abs(dot(n, rel)) * inverseSqrt(max(dot(rel, rel), 1e-6)), 1.0);
        return c * (1.0 - 0.12 * wet) + vec3(0.82, 0.94, 1.0) * luma(c) * wet * (0.04 + 0.20 * rim * rim);
    }
    // Bliss's rain (as made, `base:look_rain_dark` 0): the ground is not darkened, only smoothed:
    // all_solid's smoothness goes to at least the rain's (rainStrength x noPuddleAreas x its sky
    // light past 0.9), so the face mirrors the sky by Schlick's Fresnel at F0 0.02, sharper the
    // wetter (roughness (1 - smoothness)^2), and the sun's highlight sharpens with it (`rain_sun`,
    // world.wgsl) and the screen's reflections take it up (`mirror_alpha`). Method only.
    if fantasy_opt(OPT_RAIN_DARK) < 0.5 {
        // Side faces half as smooth (Bliss's own (n.y / 2 + 1/2), from its puddles' shape): fully wet
        // and mirror-smooth, a wall seen edge-on mirrored the bright sky as a flat pale slab, brighter
        // than anything on the slope (lksp_rainconfw, lksp_wetfacesw; Planner 11-26: a roughness floor).
        let w = smoothness * clamp(n.y * 0.5 + 0.5, 0.0, 1.0);
        if w > 0.0 {
            let v = -normalize(rel);
            let rough = (1.0 - w) * (1.0 - w);
            let r = reflect(-v, n);
            // Bliss mirrors its sky-with-clouds map, whose sky under the horizon is turned grey at half
            // its mean (deferred.fsh: mix(mean x 0.5, sky, (y + 1)^5)); a side face seen from above
            // mirrors a look down. Ours mirrored the bright horizon itself there: pale, flat slabs on
            // the wet hillside's step faces (lksp_rainconfw, Planner 11-26).
            // Below the horizon the sky weight is zero. A fully rough
            // film uses only the zenith, so skip the directional lookup.
            if r.y <= -0.2 { return c; }
            let blur = clamp(rough * 2.0, 0.0, 1.0);
            var seen = sky_color(vec3(0.0, 1.0, 0.0));
            if blur < 1.0 {
                seen = mix(bliss_map_sky(r), seen, blur);
            }
            let f = 0.02 + 0.98 * pow(1.0 - clamp(dot(n, v), 0.0, 1.0), 5.0);
            // As `mat_shine`: a rough face mirrors little (leaves and plants as the rest, as Bliss).
            let gloss = 1.0 - clamp(rough * 1.6, 0.0, 0.85);
            // A look mirrored down meets the land, not the sky: Bliss's screen reflections find it
            // there; where ours find nothing the sky stood in, and greying it (above) alone left the
            // pale slabs (lksp_wetfacesw). So the sky's share fades out below the horizon.
            let open = smoothstep(-0.2, 0.02, r.y);
            // And a face sees only its share of the sky ((1 + n.y) / 2: a wall half of it, the rest
            // the land and the wall it stands in): the stone wall's side faces stayed the brightest
            // thing on a rainy hillside at half the smoothness alone (lksp_wetfaces2w, Planner 11-26).
            let view = clamp(0.5 + 0.5 * n.y, 0.0, 1.0);
            c = mix(c, seen, f * gloss * open * view);
        }
        return c;
    }
    // Out under the sky, the ground goes dark and wet, with a little of the sky on it, and stays so
    // after the rain until it dries (`ground_wet`: it followed the rain alone and was gone 25 s
    // after it stopped, Tester 2's after-rain shots, 11-05). Leaves and plants wet too, less: a
    // little darker, a faint sheen.
    let open_top = smoothstep(0.85, 1.0, sky);
    // Neither where it snows or never rains (Bliss's noPuddleAreas, on its wetness and puddles both:
    // as the rain's fog, `rain_fog_at`): dark-blue pools lay on the snow fields (lkwxA1).
    let rains_here = rain_fog_at(pos.y);
    let wet = ground_wet() * open_top * rains_here * select(smoothstep(0.3, 0.9, n.y), 0.45, leafy);
    if wet > 0.0 {
        let v = -normalize(rel);
        // (Darker and glossier than in the rain alone: after it, in the sun, 0.7 and a 0.12 sheen
        // read only 2-4 % darker than dry ground, PC shw_wet.)
        let sheen = (0.04 + pow(1.0 - max(dot(n, v), 0.0), 4.0) * 0.3) * select(1.0, 0.35, leafy);
        c = c * mix(1.0, select(0.58, 0.8, leafy), wet) + sky_color(reflect(-v, n)) * sheen * wet;
    }
    // Puddles on flat open ground (the Recrafted study, item 4): they grow over minutes of rain
    // (`scene.canopy.z`, the engine's) and dry slower than the ground after: a shower leaves a few
    // small ones, a long rain many and wide. A film of water: the ground under it dark, the sky
    // mirrored by Fresnel, and rings where the rain still falls on it.
    let puddles = clamp(scene.canopy.z, 0.0, 1.0) * open_top * rains_here;
    // (None in the calm-and-dry pipelines, `DRY`. On a Mac (`METAL`) the pipelines' own zero
    // `canopy.z` leaves them out, not the constant: with it folded, Apple's GPU compiler crashed on
    // the calm-and-dry far passes (fs_lod, fs_lod_end, fs_lod_surface: `pipelines.sh`, shader-repair
    // 12-11), so a Mac drew with the calm set, one step bigger, whenever the dry one was due.)
    if (!DRY || METAL) && puddles > 0.01 && !leafy && n.y > 0.95 {
        // In cells three blocks across, some hold a puddle (one hash each against a share that grows
        // with the rain: a shower a few, a long rain most), a round pool about a jittered middle
        // that widens as it fills, edged in the blocks' own pixels.
        // (A threshold on two octaves of value noise left none: in the shader the noise stayed
        // near its middle, PC debug runs shpdd-shpdd3; with `hash3` picking the cells, one or two
        // in the whole field where a fifth were due, shpd6. `puddle_hash` is a sine hash.)
        let q = floor(pos.xz * 16.0) / 16.0;
        let cell = vec2<i32>(floor(q / 3.0));
        let pick = puddle_hash(cell, 1.0);
        let middle = (vec2<f32>(cell) + 0.3 + 0.4 * vec2(puddle_hash(cell, 2.0), puddle_hash(cell, 3.0))) * 3.0;
        let reach = mix(0.6, 1.5, puddles) * mix(0.7, 1.0, puddle_hash(cell, 4.0));
        let wobble = (noise3(vec3(q * 0.9, 5.3)) - 0.5) * 0.5;
        let pool = select(0.0, 1.0, pick < mix(0.12, 0.6, puddles)) * smoothstep(reach, reach - 0.12, length(q - middle) + wobble);
        if pool > 0.0 {
            let v = -normalize(rel);
            let slope = rain_rings(pos.xz) * local_rain();
            let pn = normalize(vec3(-slope.x, 1.0, -slope.y));
            let cos_v = max(dot(pn, v), 0.0);
            let fresnel = 0.02 + 0.98 * pow(1.0 - cos_v, 5.0);
            // A still mirror over darker ground: at Fresnel's few percent from eye height the film
            // read as the wet ground round it (PC shpd4: puddles over a quarter of the field and
            // none seen); a puddle shows by the sky in it.
            let film = c * 0.3 + sky_color(reflect(-v, pn)) * mix(0.3, 1.0, fresnel);
            // (Its strength x where it rains, as Bliss's Puddle_shape x noPuddleAreas: the share of
            // cells alone left full puddles on the snow plains, lkrdA3.)
            c = mix(c, film, pool * rains_here);
        }
    }
    return c;
}

// Bliss's rain smoothness at a face with sky light `sky` (0..1) at `pos`: the rain's strength where
// it rains (not on snow, `rain_fog_at`, as its noPuddleAreas), only out under the open sky
// (clamp((sky - 0.9) x 10), its lightmap gate).
// The sky as Bliss's sky map holds it for its reflections: under the horizon turned toward grey at
// half its mean (deferred.fsh, method only).
fn bliss_map_sky(dir: vec3<f32>) -> vec3<f32> {
    let c = sky_color(dir);
    let k = pow(clamp(dir.y + 1.0, 0.0, 1.0), 5.0);
    return mix(vec3(dot(c, vec3(0.333)) * 0.5), c, k);
}
fn rain_smooth(sky: f32, pos: vec3<f32>) -> f32 {
    if remix_rain_on() {
        return 0.0;
    }
    return max(local_rain(), 0.5 * ground_wet()) * rain_fog_at(pos.y) * clamp((sky - 0.9) * 10.0, 0.0, 1.0);
}

// 0..1 for puddle cell `c` and key `k`: a sine hash (the pack's `hash3` picked far too few cells,
// PC shpd6).
fn puddle_hash(c: vec2<i32>, k: f32) -> f32 {
    return fract(sin(dot(vec2<f32>(c), vec2(12.9898, 78.233)) + k * 37.719) * 43758.5453);
}

// Rain on water: each drop's ring spreads and fades in its own cell, at its own time. The slope
// it gives the surface, on the texture's pixel grid.
fn rain_rings(p: vec2<f32>) -> vec2<f32> {
    let q = floor(p * 16.0) / 16.0 / 0.8;
    let base = floor(q);
    var slope = vec2(0.0);
    for (var j = -1; j <= rolled(1); j++) {
        for (var i = -1; i <= 1; i++) {
            let cell = vec2<i32>(base) + vec2(i, j);
            let h = hash3(vec3(cell.x, 7, cell.y));
            let k = hash3(vec3(cell.x, 13, cell.y));
            let t = fract(scene.params.w * 0.9 + h * 7.31);
            let v = q - (vec2<f32>(cell) + vec2(0.2 + 0.6 * h, 0.2 + 0.6 * k));
            let d = length(v);
            let x = d - t * 1.1;
            let wave = sin(x * 26.0) * exp(-x * x * 70.0) * (1.0 - t) * (1.0 - t);
            slope += v / max(d, 1e-3) * wave;
        }
    }
    return slope * 0.3;
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3(0.2126, 0.7152, 0.0722));
}
// Bliss's luma where deferred.vsh takes it (its own luma there, 0.21 0.72 0.07, not
// color_transforms.glsl's Rec. 601), for its exposure's mean and the land's light's
// min(3 luma, 2.5) (feature audit B5, 11-26).
fn bliss_luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3(0.21, 0.72, 0.07));
}

// What solid things write in the world image's alpha: nothing, so that what water, glass and ice
// blend over them leaves their own share there, a mask the reflections effect reads
// (`mods/base/assets/shaders/post/reflect.wgsl`). The screen never shows the alpha.
const SOLID_ALPHA: f32 = 0.0;

// ---- the look's knobs (`mods/base/src/look.rs`: settings in Mod Settings, `--config` for a run) ----
// `scene.options` holds them in this order; a setting the engine can't find reads 0, so a factor
// falls back to `missing` (1) and an offset to 0.
const OPT_EXPOSURE: u32 = 0u;
const OPT_SUN: u32 = 1u;
const OPT_SUN_WARMTH: u32 = 2u;
const OPT_FILL: u32 = 3u;
const OPT_FILL_COOL: u32 = 4u;
const OPT_CONTRAST: u32 = 5u;
const OPT_SATURATION: u32 = 6u;
const OPT_SHADE: u32 = 7u;
const OPT_HAZE: u32 = 8u;
const OPT_FOG: u32 = 9u;
const OPT_NIGHT_LIGHT: u32 = 10u;
const OPT_NIGHT_MOON: u32 = 11u;
const OPT_CANOPY: u32 = 12u;
const OPT_SHAFTS: u32 = 13u;
// The Fantasy group (round 17; `mods/base/src/video.rs`, rows UI made): read raw with `fantasy_opt`,
// as their 0 is off, where `look_opt` takes 0 for a setting not found.
const OPT_STORYBOOK: u32 = 15u;
const OPT_NIGHT_SKY: u32 = 16u;
const OPT_SHOOTING_STARS: u32 = 17u;
const OPT_MOON_SIZE: u32 = 18u;
const OPT_GLOW: u32 = 19u;
const OPT_BIOME_AIR: u32 = 20u;
const OPT_SPARKLE: u32 = 21u;
// The HDR world's picture (`base:look_curve`, `look_bloom`, `look_auto_exposure`), read raw: 0 is
// Lottes's curve (1 Hejl's, 2 AgX), no bloom, a fixed exposure.
const OPT_CURVE: u32 = 22u;
const OPT_BLOOM: u32 = 23u;
const OPT_AUTO_EXPOSURE: u32 = 24u;
// Gap tests (Planner's breakdown against Bliss, 11-05), read raw: the sky's light in the shade
// (`base:look_sky_light`, 1 as made), and grass and leaves darker and less yellow
// (`base:look_foliage_test`, 0 as made to 1: 30% darker).
const OPT_SKY_LIGHT: u32 = 25u;
const OPT_FOLIAGE_TEST: u32 = 26u;
// The HDR world's white balance after the curve (`base:look_white`, 0 neutral as made, + warmer).
const OPT_WHITE: u32 = 27u;
// A test (the tree diagnosis, 11-05): 1 takes the corner shade (AO) away, 0 as made.
const OPT_AO_TEST: u32 = 28u;
// The HDR world's sharpening (`base:look_sharpen`, 0 none to 1; 0.4 by default, Bliss's).
const OPT_SHARPEN: u32 = 29u;
// The canopy (HDR): the sun on leaves' lit faces (`base:look_leaf_sun`, 2) and their holes kept at
// a distance (`base:look_leaf_holes`, read raw: 1 on, 0 off).
const OPT_LEAF_SUN: u32 = 30u;
const OPT_LEAF_HOLES: u32 = 31u;
// The light through leaves (`base:look_leaf_light`, read raw: 0 none, 1 on).
const OPT_LEAF_LIGHT: u32 = 32u;
// A debug view (`base:look_debug`, read raw): 0 the picture, 1 the sun's light alone, 2 the sky's
// alone, both on white (no texture or tint), haze and curve as usual: Bliss's DEBUG_VIEW
// debug_DIRECT / debug_INDIRECT (composite1.fsh:1347-1354), to compare the light pixel by pixel.
// 15 and 16, Bliss's SSAO's stages (`screen_shade_at`, world faces only), each x8 of what it takes
// away: 15 r the unfiltered half-size shade, g the filtered, b what the facing cap takes (1 - the
// curve the lighting puts it through); 16 r this pixel's own taps worked out here, g the filtered.
// 17 and 18 (world faces): the texel's colour under white light of the pixel's brightness, and the
// colour times the pixel's light alone (no shine): where a texel's colour comes from.
const OPT_DEBUG: u32 = 33u;
// The HDR world's sky light by day in the upper sky's own hue, as Bliss's ambient (its sky averaged
// between the horizon and the zenith, normalised: `deferred.vsh:121-151`), `base:look_sky_hue` read
// raw: 0 the palette's fill as made, 1 all the way to the sky's hue.
const OPT_SKY_HUE: u32 = 34u;
// The HDR world's exposure by day in Bliss's own units (`base:look_exposure_abs`, read raw: 1 as
// made since 11-24, 0 our old curve): its curve fed our light x41 (our light is in units about 41x smaller than
// Bliss's, sun luma 1.77 against 72.7: Research's code read, 11-22), so its slope is Bliss's gentle
// one; without our 0.83 and the near land's dim. Still 1 at an average sunlit view.
const OPT_EXPOSURE_ABS: u32 = 35u;
// The HDR world's warmth on sunlit foliage (`base:look_split_warm`, read raw: 0.7 as made, 0
// none). With the 4300 K sun it counts the warmth twice (Bliss has no such grade).
const OPT_SPLIT_WARM: u32 = 36u;
// The HDR world's evening mist (`base:look_evening_mist`, read raw: 0 as made, 1 all the way): with
// the sun low in the west the mist lies as Bliss's evening fog does (`overworld_fog.glsl:16-35`,
// Ronald's 0.18 uniform + 0.09 cloudy), densest at the low land and halving every 6.7 blocks up, no
// sharp-topped layer: the 18:00 warm veil over the land (Research's code read, 11-22).
const OPT_EVENING_MIST: u32 = 37u;
// The HDR world's bloom by day added on top as Bliss's (`base:look_bloom_add`, read raw: 1 as made
// since 11-24; 0 mixed in keeping the light's sum).
const OPT_BLOOM_ADD: u32 = 38u;
// A test switch for like-for-like compares (`base:look_cirrus_off`, read raw: 0 as made, 1 no high
// cirrus): with `core:soft_clouds` 0, `core:cloud_shadows` 0 and a blank clouds texture (mcclear)
// the sky then has no cloud at all, as Bliss's with VOLUMETRIC_CLOUDS off (Ronald, 11-22: "removing
// clouds could help with bliss vs ours").
const OPT_CIRRUS_OFF: u32 = 39u;
// The HDR world's veiling glare, a share of the sky's light over the whole picture
// (`base:look_glare`, read raw: 1 as made, 0 none). Bliss has none: its shade's lift is its added
// bloom (controlled frames, 11-22: with bloom and auto exposure off its noon shade is 0 19 65,
// ours 24 46 79).
const OPT_GLARE: u32 = 40u;
// The far shade from the sky as strong as Bliss's (`base:look_ao_power`, read raw by
// `post_low/far_ao.wgsl` as option 41: 0 as made).
const OPT_AO_POWER: u32 = 41u;
// Water as Bliss's (lookstage2, 11-22: Bliss's lakes dark navy with a smooth shore, ours light blue
// with cream foam and blotches). Absorption by depth (`base:look_water_absorb`): 0 as made, 1 Bliss's
// per-colour coefficients (water and dirt), floored dark; more is stronger.
const OPT_WATER_ABSORB: u32 = 42u;
// The foam at the shore and over the shallows (`base:look_water_foam`): 1 as made, 0 none (Bliss's).
const OPT_WATER_FOAM: u32 = 43u;
// The mirror (`base:look_water_mirror`): 0 as made; 1 Bliss's Fresnel (fifth power from 0.02), the
// sky mirrored where the ripples point it, no extra share at a slant.
const OPT_WATER_MIRROR: u32 = 44u;
// The evening's blue hour as Bliss's (`base:look_twilight`): 0 as made; above 0 the sky goes a deep,
// saturated blue from sunset to about 10° under, and the land is lit by that sky at this many times
// its light (Bliss's bliss_tw, 11-22: land 5 23 78 at 19:00, 0 10 75 at 19:30, dark at 20:00, where
// ours was grey-black, 10 13 21, at 19:00).
const OPT_TWILIGHT: u32 = 45u;
// The blue hour's end (with `OPT_TWILIGHT` on): full to about 15° under, gone by about 24°.
fn twilight_window() -> f32 {
    return smoothstep(-0.42, -0.26, scene.sun.y);
}
// How far under the horizon the sun must be before the night sky's stars show (`dark` from 0 to
// 1): with `OPT_TWILIGHT` on, Bliss's, none until about 16° under and all by 27° (none in its 20:00
// sky, the sun 16° under; ours from 19:00, 3° under; from 13° under a third were still out at 20:00,
// lsY_tw). `day_from`, `night_at` as made.
fn night_sky_dark(day_from: f32, night_at: f32) -> f32 {
    if fantasy_opt(OPT_TWILIGHT) > 0.0 {
        return smoothstep(-0.28, -0.45, scene.sun.y);
    }
    return smoothstep(day_from, night_at, scene.sun.y);
}
// How bright the water's own body is, near and far (`base:look_water_body`): 1 as made, less darker.
// Looking down at a lake the mirror is a few percent; the rest is the body's light, which kept our
// open water a light blue (lsL, 11-22: 102 123 133 against Bliss's dark navy 68 93 125).
const OPT_WATER_BODY: u32 = 46u;
// The blue near air's share with the sun low (`base:look_low_air`): 0 as made (a fifth), up to 1
// (all of it, as with the sun high), for Bliss's blue shade at 08:00 and 18:00.
const OPT_LOW_AIR: u32 = 47u;
// How much of the low sun's colour the far haze takes (`base:look_haze_sun`): 1 as made, 0 none.
// Bliss's far air at the like-for-like vista stays a cool white-blue with the sun low (lsT_haze,
// 11-22: 08:00 far band 151 155 168, ours 151 133 102; 18:00 122 123 150 against 143 143 125). The
// share was tuned on Bliss's own world (11-05/06), where its 08:00 far land read warm.
const OPT_HAZE_SUN: u32 = 48u;
fn haze_sun() -> f32 {
    let h = fantasy_opt(OPT_HAZE_SUN);
    return select(1.0, h, h >= 0.0);
}
// A wide glow round the sun in the air (`base:look_sun_glow`): 0 as made (none), more brighter.
// Bliss's 08:00 sun stands in a white glare some 40° across that washes the sky and the far land
// toward it (lsT_haze, 11-22); ours is a tight disc and a small gold halo.
const OPT_SUN_GLOW: u32 = 49u;
// The low sky away from the evening sun a clear blue (`base:look_evening_away`): 0 as made, 1 Bliss's.
const OPT_EVENING_AWAY: u32 = 50u;
// The mist with the sun low in the west lit in the light's own colours (`base:look_mist_tint`): 0 as
// made (the low sun's gold in the sunlit mist and the sky's light in it), 1 Bliss's: its fog takes
// the sun's colour and the sky's as they are (`overworld_fog.glsl`: light colour times phase, plus
// the ambient), so its evening layer reads pale pink-lavender where ours went orange (lsG_ev, 11-22).
const OPT_MIST_TINT: u32 = 51u;
// How much of the evening sun's light the blue hour's dimming keeps (`base:look_low_sun_keep`): 0 as
// made (a quarter at 4° up), 1 all of it. Bliss's 18:30 tops stand in its red sun (106 74 81) where
// ours were lit lavender by the sky (144 142 164, lsAH_mist).
const OPT_LOW_SUN_KEEP: u32 = 52u;
// The light in the shade with the evening sun under about 12° (`base:look_evening_shade`): 1 as
// made, less darker. Bliss's 18:30 shade is half ours (22 32 73 against 51 65 121, lsAH_mist).
const OPT_EVENING_SHADE: u32 = 53u;
// The air added over the land fading with the evening sun from 10° to 3° up (`base:look_air_fade`):
// 0 as made, 1 all of it gone by 3° and back from sunset, where the blue hour's air takes over.
// Bliss's 18:30 land is dim (mean 38 41 80) where our near and twilight airs kept the 18:00
// sky's strength (72 68 85 with the sun kept, lsAL_lowsun3).
const OPT_AIR_FADE: u32 = 54u;
// The golden hour's warm fill from the sky round the low sun (`base:look_glow_fill`): 1 as made, 0
// none. Bliss's shade light is the averaged sky alone (deferred.vsh:118-152), lavender-grey at 18:00
// (86 87 112 on white); ours with this fill went cream, 185 159 133 (lsAN_dbg18).
const OPT_GLOW_FILL: u32 = 55u;
// The dawn mist lit in the light's own colours (`base:look_mist_dawn_tint`): 0 as made (gold toward
// the sun, half the sky's light away from it), 1 as Bliss's, the sun's and the sky's colours as they
// are. Bliss's 06:00 mist is cream-white, 229 201 167, where ours was orange, 219 184 122
// (lsAO_mistnat).
const OPT_MIST_DAWN_TINT: u32 = 56u;
// The mist's banks as domes standing out of the layer (`base:look_mist_domes`): 0 as made (the top
// heaving 5 blocks either way), 1 up to 20 either way with a softer top, so the banks stand as lit
// domes with shaded sides, as Bliss's 06:00-07:00 mist does, where ours lay as a flat sheet
// (lsAO_mistnat).
const OPT_MIST_DOMES: u32 = 57u;
// The sky's haze never darker than the sky behind it (`LOOK_HORIZON_LIFT`).
const OPT_HORIZON_LIFT: u32 = 58u;
// The low sun's disc near white with a wide glow (`LOOK_SUN_DISC`).
const OPT_SUN_DISC: u32 = 59u;
// The dawn before sunrise as Bliss's (`LOOK_DAWN_SKY`).
const OPT_DAWN_SKY: u32 = 60u;
// The mist banks' density, sunlight and shade, each times its own (`LOOK_BANK_DENSE`, `_SUN`,
// `_SHADE`; 0 is 1, as made), for tuning them live against Bliss.
const OPT_BANK_DENSE: u32 = 61u;
const OPT_BANK_SUN: u32 = 62u;
const OPT_BANK_SHADE: u32 = 63u;
// The sun's shadows' reach (blocks, `base:look_shadow_reach`): 0 as made, to the view's end.
const OPT_SHADOW_REACH: u32 = 64u;
// The mist banks' shape for tuning against Bliss's soft, graded mist (Ronald, 11-24: ours "blocky",
// Bliss's "fades in smoothly everywhere"), each read through `look_opt` (0 is as made):
// `base:look_bank_fall` times how fast a bank thins above its top (1 as made, under 1 softer);
// `base:look_bank_edge` how soft the banks' edges are, 0 as made to 1 wide (the broad noise's cut
// widened and eased); `base:look_bank_top` times the height the banks lie full to (1 as made;
// toward 0.01 no flat full layer, the density thinning from the sea level up).
const OPT_BANK_FALL: u32 = 65u;
const OPT_BANK_EDGE: u32 = 66u;
const OPT_BANK_TOP: u32 = 67u;
// The banks' march steps (`base:look_mist_steps`, the quality row: 0 as made = 8; Low 4, never off).
const OPT_MIST_STEPS: u32 = 68u;
const OPT_SKY_LOBE: u32 = 69u;
// The HDR world's picture as Bliss's chain (`base:look_chain`, 1 as made; 0 the stack before
// 11-25, to compare): its one exposure curve at every hour, its Purkinje, Hejl 2015 and its 0.3 of
// saturation (Ronald's Bliss profile), in place of our per-hour exposures, sky and land lifts and
// dims, glare, white balance, splits, leaf yellow, near-black cut, cool floor, rods and night blue.
const OPT_CHAIN: u32 = 70u;
fn bliss_chain() -> bool {
    // The world shader has it as constants (`BAKED`, the pack's `bake` line, slot 70 = OPT_CHAIN):
    // the code it leaves out is then not in the world's pipelines at all (first-compile-3).
    if BAKED {
        return BAKE_HDR && BAKE_OPT_70 > 0.5;
    }
    return scene.frame.x > 0.5 && fantasy_opt(OPT_CHAIN) > 0.5;
}
// Our light against Bliss's units (its sun 250000 lux scaled as its shaders do): ours x 41.
const BLISS_UNITS: f32 = 41.0;
// Bliss's exposure for a view of mean luma `mean` (deferred.vsh: 0.18 / log2(2.5 L + 1.045) x 0.62,
// its multiplier 1), in our units for `hejl_bliss`'s input, which takes 0.389 of it: so the
// average sunlit view (`EXPOSURE_REF`'s 0.35) keeps the 2.2 it had.
fn bliss_exposure(mean: f32) -> f32 {
    let fixed = fantasy_opt(OPT_EXPOSURE_FIXED);
    if fixed > 0.0 {
        // Bliss's units to ours: its curve at the average sunlit view gives 0.18 / log2(2.5 x 0.35 x 41
        // + 1.045) x 0.62, which ours takes as 2.2.
        return fixed * 2.2 * log2(2.5 * 0.35 * BLISS_UNITS + 1.045) / (0.18 * 0.62);
    }
    var k = log2(2.5 * 0.35 * BLISS_UNITS + 1.045) / log2(2.5 * max(mean, 1e-6) * BLISS_UNITS + 1.045);
    // Dark rooms (`dark_room_cover`): under cover the eye lifts a dark view less, keeping k^0.8 of it
    // (a 25x lift 13x, about 1 EV darker): the campfire room at sRGB 69 26 1 against cf_dark's 77 27 0
    // (the look Ronald chose, the eye held about 1 EV under the live one) and 100 44 2 without (dr3,
    // 12-04). Bliss's curve lifts a dark room 5-25x (a mean of 0.01-0.001) and a campfire's room came
    // out lit wall to wall; at k^0.6 it went to 42 14 1, held at an average sunlit view's (k 1) black
    // (5 2 0, dr2). A bright view still comes down.
    if k > 1.0 {
        k = pow(k, 1.0 - 0.2 * dark_room_cover());
    }
    // `base:look_exposure_lift`: the share of the view's own exposure kept (1 as made).
    return 2.2 * pow(k, look_opt(OPT_EXPOSURE_LIFT, 1.0));
}
// `base:look_dark_rooms`: no lift under cover, 0..1 (1 as made; Ronald, 12-04: "Yes, dark rooms").
const OPT_DARK_ROOMS: u32 = 161u;
// How far the eye is under cover, 0..1: by how little sky light reaches it (`scene.frame_look.y`, the
// engine's, eased 1.5 s; level 6 and under all, 12 and over none), times `base:look_dark_rooms`. Rooms
// and caves, by day and by night; the open land at night only by `dark_night_cover` (its sky light is full).
fn dark_room_cover() -> f32 {
    let room = (1.0 - smoothstep(0.4, 0.8, clamp(scene.frame_look.y, 0.0, 1.0))) * clamp(fantasy_opt(OPT_DARK_ROOMS), 0.0, 1.0);
    return max(room, dark_night_cover());
}
// `base:look_dark_nights`: the open land at night lifted as little as a room, by the moon, 0..1 (1 default; Ronald, 12-04: "Yes, default").
const OPT_DARK_NIGHTS: u32 = 162u;
// A duller rain sky (gap 6b; Ronald 12-04: "sure our rain can be little duller", then "Yes, that one"): in full
// rain, eased in by it, the clouds' single-scattered sun light (their sharp forward peak: the patch round a sun
// behind a thin deck that clipped white, 11.8 % of 17's sky, 5.8 % at x0.1; Bliss's none) x0.1 and the fog's and
// air's sun light (the shafts under it) x0.5. `base:look_rain_cloud_sun` / `base:look_rain_air_sun` set the
// multiples instead (0 as made, 1 the rain sky before 12-04).
const OPT_RAIN_CLOUD_SUN: u32 = 163u;
const OPT_RAIN_AIR_SUN: u32 = 164u;
// The cloud shadow from its map (`bc_map_on`; `base:look_cloud_shadow_map`, 0.5 off for the A/B).
const OPT_CLOUD_SHADOW_MAP: u32 = 165u;
const OPT_FRAME_LOOK_PARTS: u32 = 166u;
const OPT_CLOUD_COVER_MAP: u32 = 180u;
// `base:look_fog_hoist`: 0.5 the one fog's frame terms once a step, as before (`fog_march_parts`, A/B).
const OPT_FOG_HOIST: u32 = 181u;
// `base:look_fog_cost`, a measuring pin (changes the picture): which part of the one fog's march to leave
// out, 0 none (look.rs `LOOK_FOG_COST`).
const OPT_FOG_COST: u32 = 182u;
// (7-9 split the cloud shadow: `bc_shadow_ray`; 10 its exact cuts off, the A/B's before.)
fn fog_cost() -> u32 {
    return u32(round(fantasy_opt(OPT_FOG_COST)));
}
// `base:look_fog_skip` (effects-cost 12-05): a step of the one fog's march with no fog and no air (`d`, `ds` and
// `below` all 0: past the air's cut, above the fog) asks neither shadow, as it adds nothing and dims nothing;
// 1 (or unset) on, 0.5 every step as before (A/B). The same picture.
// Measuring pin `base:look_post_cost` (postpass-cost 12-05): the last post pass with one part left out at a time,
// for the laptop's split: 1-12 the merged pass's k-th effect, 20 the sharpening, 21 the HDR light (exposure and
// curve's input), 22 the tone curve and grade, 23 the dither, 24 the whole finish, 25 the bloomy fog. 0 as made. Never in a preset.
const OPT_POST_COST: u32 = 185u;
// `base:look_bank_skip` (186) and `base:look_finish_hoist` (187), postpass-cost 12-05: the last post pass's
// exact cuts, 1 or unset on, 0.5 as before (the A/B).
const OPT_BANK_SKIP: u32 = 186u;
const OPT_FINISH_HOIST: u32 = 187u;
// `base:bloomy_fog_res` (188): the bloomy fog's bank march in 8 steps (1, every preset) or 4 (2, opt-in).
const OPT_BLOOMY_FOG_RES: u32 = 188u;
// `base:look_water_style` (189, water-look 12-05): 0 as made, 1 clear sky blue, 2 deep blue, 3 turquoise
// into deep blue (`water_medium` in world.wgsl).
const OPT_WATER_STYLE: u32 = 189u;
fn water_style() -> u32 { return u32(round(clamp(fantasy_opt(OPT_WATER_STYLE), 0.0, 3.0))); }
fn post_cost() -> u32 { return u32(round(fantasy_opt(OPT_POST_COST))); }
const OPT_FOG_SKIP: u32 = 183u;
// `base:look_fog_cloud_ray` (effects-cost 12-05): the cloud shadow's plane points along the march's ray worked
// out once a ray (`bc_ray`; each plane's map uv is a + b t), as `sun_ray`; 1 (or unset) on, 0.5 once a step (A/B).
const OPT_FOG_CLOUD_RAY: u32 = 184u;
const OPT_GLOW_CORE: u32 = 168u;
const OPT_GLOW_FLAME: u32 = 176u;
const RAIN_CLOUD_SUN: f32 = 0.1;
const RAIN_AIR_SUN: f32 = 0.5;
// The clouds' many-times-scattered sun in full rain (`base:look_rain_cloud_multi`, slot 175): the rain deck's
// bright beige patches at bdc 17 (sky 0.80 against Bliss's 0.56, land equal) are this light. 0.25 (rainp3/4, 12-06): the
// glare gone to a dim even deck (sky 0.79 to 0.72; the deck's sky light at 0.3 moved it only to 0.68, so left as made);
// 1 the rain sky before.
const OPT_RAIN_CLOUD_MULTI: u32 = 175u;
const RAIN_CLOUD_MULTI: f32 = 0.25;
fn rain_sun_k(opt: u32, made: f32) -> f32 {
    return mix(1.0, look_opt(opt, made), rain_amount());
}
// How dark the open night is kept, 0..1: with the sun down, by how little moon there is (`moon_light`,
// 1 full, 0 new), times `base:look_dark_nights`. A new moon's land is lifted no more than a cave, so a
// torch's pool fades to dark (Ronald, 12-04: "fairly dark in the night ... walk around with like a
// torch"); a full moon's is lifted as before ("if it's a moon night, then it can be lighter"). The
// open land at a new moon came out with a torch 7 blocks off lighting all 25 blocks of a platform,
// a campfire lighting the land to the view's edge (nd_audit, dev aa69713ee).
fn dark_night_cover() -> f32 {
    let night = 1.0 - smoothstep(-0.12, 0.02, scene.sun.y);
    return night * (1.0 - moon_light()) * clamp(fantasy_opt(OPT_DARK_NIGHTS), 0.0, 1.0);
}
// Bliss's Purkinje (composite11.fsh, method): with a dark view the dim pixels slide toward its
// rods' blue-grey (0.4 0.7 1.0 x 5 of their luma), by its rod exposure from the rods' own mean
// (`VIEW_ROD`, `fs_exposure`'s); `x` the exposed light (`hejl_bliss`'s input), `mean` the view's luma.
fn bliss_purkinje(x: vec3<f32>, mean: f32) -> vec3<f32> {
    if fantasy_opt(OPT_EXPOSURE_FIXED) > 0.0 {
        return x;
    }
    let lb = mean * BLISS_UNITS;
    let e = 0.18 / log2(2.5 * max(lb, 1e-6) + 1.045) * 0.62;
    let rod_e = bliss_rod_exposure();
    let purk = clamp(e * e, 0.0, 1.0) * clamp(rod_e / (1.0 + rod_e), 0.0, 1.0);
    let col = x * 0.389;
    let lum = dot(col, vec3(0.15, 0.3, 0.55));
    let rod_lum = dot(col, vec3(0.85, 0.7, 0.45)) * 200.0;
    let rod_curve = clamp(mix(1.0, rod_lum / (2.5 + rod_lum), purk), 0.0, 1.0);
    return mix(lum * vec3(0.4, 0.7, 1.0) * 5.0, col, rod_curve) / 0.389;
}
// The view's mean luma for the chain (`hdr_light` sets it), the average sunlit view's without the
// exposure pass.
// A crossed plant's own face, unit and turned toward the eye (the world's cutout passes set it from
// the screen's derivatives; zero elsewhere): its sun facing in `light_on_bliss`.
var<private> BLADE_N: vec3<f32> = vec3(0.0);
var<private> VIEW_MEAN: f32 = 0.35;
// The rods' mean in Bliss's units (`fs_exposure`'s blue-weighed, capped mean; `hdr_light` sets it),
// the cap (no rods) without the exposure pass.
var<private> VIEW_ROD: f32 = 0.08;
// Bliss's rod exposure from it (deferred.vsh): 0 for a view at the cap, about 3 by a dark night.
fn bliss_rod_exposure() -> f32 {
    return max(0.012 / log2(VIEW_ROD + 1.002) - 0.1, 0.0) * 1.2;
}

// ---- the physical sky (`base:look_sky_phys`), as Bliss's method: the air's own scattering ----
// Single scattering through a round planet's air (Rayleigh, Mie, ozone; the usual sea-level
// coefficients and scale heights), marched from the eye in ten steps with four toward the light,
// plus a share for the light scattered more than once; worked out once a frame into a small
// sky-view texture (`fs_frame_look`, rows 1-64 of its target: 128 directions round, 64 up, the
// rows bunched toward the horizon) that `sky_color` reads. In place of our hand colour sets and
// their per-hour fixes for the seen sky (the land's light still takes the palette).
const OPT_SKY_PHYS: u32 = 71u;
// One fog, as Bliss's (`base:look_fog_one`, 1 as made; 0 ours before, to compare): the mist, the
// rain's fog and the air's own haze in one march per pixel before TAA (`one_fog`, from `fs_pre_taa`),
// in place of the froxel volume, `fog_through`, `haze_veil` and `haze_lit`'s lobes, glows, day and
// twilight air; the surfaces keep only the border fog where the terrain ends.
const OPT_FOG_ONE: u32 = 72u;
fn one_fog_on() -> bool {
    return scene.frame.x > 0.5 && fantasy_opt(OPT_FOG_ONE) > 0.5 && !remix_air_off() && !test_air_off();
}
// `base:look_remix_air` (option 151): under the Remix grade, no air over the land as made (0), as the
// demo runs Remix's atmosphere off (demo_rtx.conf; remix_source_diff row 6): neither `one_fog`'s march
// nor `haze_air`'s fog and haze; the sky is drawn as before. 1 keeps our air under the grade. d146 by
// it (shade luma / b/r against Remix's): nave 57.4 / 1.53 -> 50.5 / 1.08 (32 / 1.09), cherry noon
// 78.1 / 1.63 -> 47.4 / 0.97 (37.6 / 0.86), cathedral 52.2 / 1.81 -> 32.5 / 1.06 (32.2), sunlit kept
// or nearer. With the air the nave's darks rose with distance to +46 at the far end wall (d143: the
// one fog ~50% opaque there); `look_fog_one` 0 alone brought back the old fog path's veil (d144).
const OPT_REMIX_AIR: u32 = 151u;
fn remix_air_off() -> bool {
    return remix_grade() && fantasy_opt(OPT_REMIX_AIR) < 0.5;
}
// clear-air (12-08): the engine's `core:test_fog` (option 190, 1 as made): 0, for comparison runs,
// takes the air off the land in a dimension with a sky (the one fog's march, `haze_air`'s haze,
// fog, mist banks and border, the plain look's fog); in a liquid, or a dimension without a sky (its
// own fog), the fog stays.
const OPT_TEST_FOG: u32 = 190u;
fn test_air_off() -> bool {
    return fantasy_opt(OPT_TEST_FOG) < 0.5 && !in_liquid();
}
// `base:look_rt_alpha_exact` (option 152, 1 as made): the rays read a see-through texture's alpha
// texel by texel (`RT_ALPHA_EXACT`, the engine's prelude): a solid leaf, vine or glass-frame texel
// stops the sun whole, a hole lets it by whole, the penumbra from the sun's disc. 0: the coverage of
// the texels round the hit, as before (a vine's solid texels passed about half the sun; d149b).
const OPT_RT_ALPHA_EXACT: u32 = 152u;
fn rt_alpha_exact() -> bool {
    return fantasy_opt(OPT_RT_ALPHA_EXACT) > 0.5;
}
// `base:look_sun_cone` (option 153): the radius of the sun's (and moon's) disc the traced shadow rays
// aim into (`rt_sun_soft`), in thousandths of a radian; 4.65 as made: the real sun's 0.00465 (0.27
// degrees), penumbrae the width it casts. 0: 0.012, the softer disc (2.6x the real sun's).
const OPT_SUN_CONE: u32 = 153u;
fn sun_cone() -> f32 {
    let k = fantasy_opt(OPT_SUN_CONE);
    return select(0.012, k * 0.001, k > 0.0);
}
// `base:look_pt_cutout_drawn` (option 157, 1 as made): the path tracer's test of a drawn surface takes a
// cutout (leaves, plants) where the world drew it (the prelude's `RT_CUTOUT_AT`); 0 the ray's own texel.
const OPT_PT_CUTOUT_DRAWN: u32 = 157u;
// `base:look_lod_cut` (option 158, 1 as made): far faces the cubes stand in for get no triangle
// (`world.wgsl` `vs_lod_cut`); 0 draws them and leaves their pixels out as before. Same picture.
const OPT_LOD_CUT: u32 = 158u;
fn cutout_drawn() -> bool { return fantasy_opt(OPT_PT_CUTOUT_DRAWN) > 0.5; }
// The sky's march (`atm_sky`), Bliss's (ROBOBO_sky.glsl, method only; rebuilt from its source
// 11-25, Ronald's "nearly one-to-one"): Rayleigh, Mie and Bliss's ozone (its cross-section x number
// density, peaking at 35 km: about a tenth of real air's, which tinted our twilight purple).
const ATM_GROUND: f32 = 6371e3;
const ATM_TOP: f32 = 6481e3;
const ATM_RAYLEIGH: vec3<f32> = vec3(5.8e-6, 13.5e-6, 33.1e-6);
const ATM_MIE: f32 = 3.0e-6;
const ATM_OZONE: vec3<f32> = vec3(1.81e-7, 1.32e-7, 7.9e-9);
// Bliss's units in ours (ours x 41 = Bliss's; its drawn sky is the march's raw light / 800): its
// sun of 250000 (Ronald's sun_illuminance) at 4300 K seen in the sky, and its moon (200, 15000 K).
const ATM_SKY_SUN: f32 = 7.62;
const ATM_MOON: f32 = 8e-4;
// Its sky-lit floor (minimum light (0.5, 0.75, 1) x 0.0005, as the march's background): the night
// sky's own dim blue, brighter toward the horizon, with no moon.
const ATM_FLOOR: vec3<f32> = vec3(0.5, 0.75, 1.0) * 3.05e-5;
// The land's sunlight in ours: its 250000 / 4000 x 150 / 80, / 41 (2.86 x 4300 K x the air's
// transmittance), and its moonlight (200 x 15000 K, likewise).
const LAND_SUN: f32 = 2.86;
const LAND_MOON: f32 = 0.00229;
// The land's moonlight as a multiple (`base:look_land_moon`, slot 174, 1 as made): a probe for bdc 12's night, where
// Bliss's moon lights the leaf tops and ours leaves them flat under the navy air.
const OPT_LAND_MOON_K: u32 = 174u;
// The chain's night (`base:look_chain_night`, 0.08 as made; 0.25 left the night land a lit blue,
// lkmxG1: the log curve lifts a dark scene, so its light must come down far more than its picture): our night's light and sky to this share,
// with the chain. Ours were set for the per-hour exposures; under Bliss's one log curve the night
// came out much brighter than Bliss's dark navy (lkmxC1), whose moon is 1/1250 of its sun.
const OPT_CHAIN_NIGHT: u32 = 73u;
// How strongly rain and snow are drawn over the Bliss look (`base:look_weather`, 1 as made).
const OPT_WEATHER: u32 = 74u;
// Rain on the ground as before Bliss, darker with puddles (`base:look_rain_dark`, 0 as made: Bliss's).
const OPT_RAIN_DARK: u32 = 75u;
// With Bliss's rain, the screen's reflections on the wet ground (`base:look_rain_mirror`, 1 as made).
const OPT_RAIN_MIRROR: u32 = 76u;
// Bliss's caves (`base:look_cave_fog`, 1 as made): its fog and air's light gone with the eye in a
// cave and its blue cave fog over what is seen there; 0 neither.
const OPT_CAVE_FOG: u32 = 77u;
// A test switch for the A/B sheets against RTX Remix's Minecraft (`base:look_remix_grade`, 0 as made;
// never a look to ship: Ronald's default stays the vivid Bliss chain), in place of Bliss's log
// exposure, Purkinje, Hejl and 0.3 of saturation (`chain_light`, `finish_picture`).
// 1: the demo's own grade (its rtx.conf; dxvk-remix c63f9dd9eb's passes, method; stage B, 11-27):
// auto exposure from the view's mean to mid-grey within -2.5..+1.5 EV100, times 0.214; its local
// tonemap fusing three exposures (+1.4 EV, as is, -2.5 EV) by how near each lands to grey (sigma
// 3.5, offset -0.1); no bloom by day (its threshold 250); BakingLab's ACES (`aces_fitted`).
// 2: the first try of 11-26 (path tracing stage 3): Bliss's exposure, a lift or hold from the bloom's
// blur and Narkowicz's fit (`aces_fit`), kept for the A/B.
const OPT_REMIX_GRADE: u32 = 78u;
// Our light's units in Remix's, as EV (`base:look_remix_units`, 6.5 as made): Remix's exposure
// clamps the view's mean in its own units, so where ours sits in them sets the picture. Fitted on the
// demo's day frames (r1, 11-27): at 0 and below the view's mean is mapped to grey (cherry and
// cathedral alike at -2 and 0, luma 37 and 32 against Remix's 189 and 153); from 2 up its day is
// past the +1.5 EV clamp, a fixed exposure, the picture brighter with each step (6: -10, -14).
const OPT_REMIX_UNITS: u32 = 82u;
// Compile the selected grade into world and post. Other passes, including
// the title preview, still read the live option table.
fn grade_mode() -> f32 {
    if BAKED {
        return BAKE_OPT_78;
    }
    return fantasy_opt(OPT_REMIX_GRADE);
}
fn remix_grade() -> bool {
    return bliss_chain() && grade_mode() > 0.5;
}
// RTX Remix's stained glass (`base:look_pt_glass_remix`, option 140, 0 as made): thick near-clear
// glass, the values from the Minecraft mod's source (NVIDIAGameWorks/rtx-remix-minecraft, Apache-2.0;
// read, none of its code copied): every block on vanilla's translucent layer gets the atlas
// translucent material (BlockTextureManager.java:634-653), refractive index 1.52, transmittance 0.97
// over 0.35 of a block (thick, not thin-walled: 0.97^(1/0.35) = 0.917 a block, neutral), no diffuse
// layer; the texture's colour and alpha never reach it. Its shadow rays pass thick media at 1 (Remix's
// `visibility.slangh`). So a pane shows what lies behind at (1-F)^2 x 0.917 per block crossed and its
// ~4% Fresnel reflection: `glass_remix_t`; the rays pass it whole (`RT_GLASS_CLEAR`, the engine's
// prelude). Plain glass keeps its diffuse frame in Remix too, and is a cutout here: untouched.
// RTX Remix's sky light in the land's light (`base:look_pt_sky_dome`, option 141, 0 as made; its value
// the strength): the sky's share of `light_on_bliss` (Bliss's ambient x facing x lightmap curve x 0.7,
// 2.6x Remix's dome light on an up face at level 6) becomes the mod's own dome light for the face, as
// Remix lights it (the dome by NEE and escaping paths, no ambient: remix_source_diff "Shade 2x"): the
// sky's radiance (`sky_color`, what a missed ray reads) averaged cosine-weighted over the face's
// half-sphere, the part under the horizon left dark (the ground there), x the lightmap's curve over its
// open value 1.5 for cover. Under path tracing it lights the bounce hits without a cache cell
// (`pt_lit_with`), and the cache fill's escaping ray reads `pt_sky_miss` (pathtrace.wgsl).
const OPT_PT_SKY_DOME: u32 = 141u;
fn sky_dome_k() -> f32 {
    return max(fantasy_opt(OPT_PT_SKY_DOME), 0.0);
}
// The dome's light on a face facing `n` (E / pi, the radiance a white face sends back): two rings of
// four, at sin^2 0.25 and 0.75 (the midpoints of a cosine-weighted half-sphere's two equal halves).
fn sky_dome_light(n: vec3<f32>) -> vec3<f32> {
    let up = select(vec3(0.0, 1.0, 0.0), vec3(1.0, 0.0, 0.0), abs(n.y) > 0.9);
    let t = normalize(cross(up, n));
    let b = cross(n, t);
    var sum = vec3(0.0);
    for (var i = 0u; i < 8u; i++) {
        let ring = f32(i / 4u);
        let s2 = 0.25 + 0.5 * ring;
        let phi = (f32(i % 4u) + 0.5 * ring) * 1.5707963;
        let d = (t * cos(phi) + b * sin(phi)) * sqrt(s2) + n * sqrt(1.0 - s2);
        if d.y > 0.0 {
            sum += sky_color(d);
        }
    }
    return sum * 0.125;
}
// The traced sky in a reflection gated by the pixel's own bounce ray (`base:look_pt_open_traced`,
// option 143, 0 as made): `pathtrace.wgsl`'s specular `open`.
const OPT_PT_OPEN_TRACED: u32 = 143u;
fn pt_open_traced() -> bool {
    return fantasy_opt(OPT_PT_OPEN_TRACED) > 0.5;
}
// RTX Remix's roughness rule in the path tracer (`base:look_pt_rough_remix`, option 144, 0 as made).
const OPT_PT_ROUGH_REMIX: u32 = 144u;
fn pt_rough_remix() -> bool {
    return fantasy_opt(OPT_PT_ROUGH_REMIX) > 0.5;
}
const OPT_PT_GLASS_REMIX: u32 = 140u;
const GLASS_REMIX_IOR: f32 = 1.52;
const GLASS_REMIX_PER_BLOCK: f32 = 0.917;
fn glass_remix() -> bool {
    return fantasy_opt(OPT_PT_GLASS_REMIX) > 0.0;
}
// At 2, stained glass also tints what lies behind it by its texture (`world.wgsl` `glass_remix_lit`).
fn glass_remix_tinted() -> bool {
    return fantasy_opt(OPT_PT_GLASS_REMIX) > 1.5;
}
// Schlick's Fresnel from the glass's index (f0 0.043) at the cosine `ndv`.
fn glass_remix_f(ndv: f32) -> f32 {
    let f0 = pow((GLASS_REMIX_IOR - 1.0) / (GLASS_REMIX_IOR + 1.0), 2.0);
    return f0 + (1.0 - f0) * pow(1.0 - clamp(ndv, 0.0, 1.0), 5.0);
}
// What one block of it lets through, seen at the cosine `ndv`: in and out of its two faces (the
// faces between glass blocks and the far one aren't drawn) and the medium over the refracted path.
fn glass_remix_t(ndv: f32) -> f32 {
    let f = glass_remix_f(ndv);
    let s = sqrt(max(1.0 - ndv * ndv, 0.0)) / GLASS_REMIX_IOR;
    let cos_in = sqrt(max(1.0 - s * s, 1e-4));
    return (1.0 - f) * (1.0 - f) * pow(GLASS_REMIX_PER_BLOCK, 1.0 / cos_in);
}
// The sun's colour under the Remix grade (`base:look_remix_sun`, remix-gap row 45; 0 as made): the
// demo runs Remix's atmosphere off (demo_rtx.conf), its sun the game's white light, and its stone
// reads grey in sun (linear r/g 1.00, b/g 1.02 on the nave's stone bricks) and blue in shade (b/g
// 1.32), where ours, lit by Bliss's 4300 K sun through the air, reads orange in sun (1.33, 0.68; white
// quartz 1.32, 0.75) and grey in shade (d61). 1: the sunlight its own brightness without its hue
// (`land_sun`, the palette's sun); 2: also the sky's source white (`sun_kelvin_linear`), so the sky
// and the shade it lights turn bluer. 3: as 1, and the sky's light on the land (`land_ambient`) at
// `REMIX_SKY_CHROMA` of its colour, its brightness kept (d63: at 1 the nave's shade read b/g 1.79
// against Remix's 1.29, the warm bounces that had hidden our sky fill's blue gone; Remix lights its
// shade from its blue-grey sky box). 4: as 3, and the air's scatter at `REMIX_SKY_CHROMA` of its colour
// (`fog_march_parts`'s Rayleigh, in and out; grey in d66 made the shade a little warm): d64-d65, the shade went bluer with distance in every traced
// view, b/g 1.20 near to 2.37 past 70 blocks against Remix's 0.99 to 1.17, the air's blue veil
// over the dark stone; Remix's atmosphere is off. 0 or without the Remix grade: as before.
// 5 (11-28, remix_source_diff.md rows 1-2): the demo's sun is not white. The Remix mod lights the
// world with a warm sun (`remix_mod_sun_hue`) and a strong blue sky dome, which together make its
// sunlit stone grey and its shade lavender. So: as 4 for the air, the sun in the mod's hue at our
// sun's brightness, and the sky's light on the land in its full colour (with `look_pt_sky_seen`
// setting the sky's strength on traced rays).
const REMIX_SKY_CHROMA: f32 = 0.4;
const OPT_REMIX_SUN: u32 = 89u;
fn remix_sun() -> f32 {
    return select(0.0, fantasy_opt(OPT_REMIX_SUN), remix_grade());
}
// The sun's colour in the Remix mod for Minecraft (NVIDIAGameWorks/rtx-remix-minecraft, Apache-2.0,
// Copyright NVIDIA CORPORATION & AFFILIATES; `LightManager.directAtmosphereTransmittance`, adapted):
// its white sun through Rayleigh (0.145, 0.34, 0.58) and Mie 0.08 per air mass, the air mass by
// Kasten and Young's formula, at sun height `h`; here divided by its luma (the hue alone).
fn remix_mod_air(h: f32) -> vec3<f32> {
    if h <= 0.0 {
        return vec3(0.0);
    }
    let y = min(h, 1.0);
    let z = degrees(acos(y));
    let m = 1.0 / (y + 0.15 * pow(93.885 - z, -1.253));
    return exp(-(vec3(0.145, 0.34, 0.58) + 0.08) * m);
}
fn remix_mod_sun_hue(h: f32) -> vec3<f32> {
    let t = remix_mod_air(max(h, 1e-3));
    return t / max(luma(t), 1e-6);
}
// `base:look_remix_sun` 6: as 5, and the sky as the Remix mod's (its `sky_atmosphere.comp`, same
// licence and NOTICE, adapted): the drawn sky (the sky view's texels, so `look_pt_sky_seen` 1 has
// traced rays that get out read it), the land's sun (the mod's white 30 through its air, `remix_mod_air`)
// and the land's sky light (its sky's mean), all in the mod's own proportions. In ours by one factor:
// our sun's brightness above the air (`LAND_SUN` x its 4300 K) for the mod's 30. The demo lights its
// world with this sky as a dome light (remix_source_diff.md row 1: an up face gets 1.25x the sun's
// light from it at 60 degrees, blue, where ours had about 0.35x near grey).
fn remix_sky_on() -> bool {
    return remix_sun() > 5.5;
}
fn rms_units() -> f32 {
    return LAND_SUN * luma(sun_kelvin_linear()) / 30.0;
}
const RMS_EARTH: f32 = 6371000.0;
const RMS_TOP: f32 = 6471000.0;
const RMS_BETA_R: vec3<f32> = vec3(5.5e-6, 13.0e-6, 22.4e-6);
const RMS_BETA_M: f32 = 21.0e-6;
const RMS_G: f32 = 0.9;
const RMS_MOON: vec3<f32> = vec3(0.85, 0.9, 1.0) * 0.06;
// How far from `o` along `d` to the sphere of radius `r` (the mod's raySphere; -1 missed).
fn rms_sphere(o: vec3<f32>, d: vec3<f32>, r: f32) -> f32 {
    let b = 2.0 * dot(o, d);
    let c = dot(o, o) - r * r;
    let disc = b * b - 4.0 * c;
    if disc < 0.0 {
        return -1.0;
    }
    let root = sqrt(disc);
    let near = (-b - root) * 0.5;
    let far = (-b + root) * 0.5;
    if far < 0.0 {
        return -1.0;
    }
    return select(near, far, near < 0.0);
}
// The air's transmittance from `p` toward `l` (the mod reads it from a table marched in 16 steps;
// here marched in `n`), w 0 where the planet hides `l`.
fn rms_toward(p: vec3<f32>, l: vec3<f32>, n: i32) -> vec4<f32> {
    let r = length(p);
    let c = dot(p, l) / r;
    if c < 0.0 && r * r * (1.0 - c * c) < RMS_EARTH * RMS_EARTH {
        return vec4(0.0);
    }
    let st = max(rms_sphere(p, l, RMS_TOP), 0.0) / f32(n);
    var od = vec3(0.0);
    for (var i = 0; i < rolled(n); i++) {
        let h = max(0.0, length(p + l * ((f32(i) + 0.5) * st)) - RMS_EARTH);
        od += (RMS_BETA_R * exp(-h / 8000.0) + vec3(RMS_BETA_M * exp(-h / 1200.0))) * st;
    }
    return vec4(exp(-od), 1.0);
}
// Day x 16, night x 70 (the mod's atmosphereScatteringScale).
fn rms_scale(sun_y: f32) -> f32 {
    let night = 1.0 - smoothstep(-0.15, 0.05, sun_y);
    return 16.0 * (1.0 - night) + 70.0 * night;
}
struct Rms {
    single: vec3<f32>,
    through: vec3<f32>,
}
// Once-scattered light along look `v` (up from the ground), from the sun and the moon (`n` steps
// along the look, `nl` toward each light), with the look's own transmittance. The sun's and moon's
// discs are left out: ours are drawn and lit on their own.
fn rms_single(v: vec3<f32>, sun: vec3<f32>, moon: vec3<f32>, n: i32, nl: i32) -> Rms {
    let o = vec3(0.0, RMS_EARTH, 0.0);
    let st = max(rms_sphere(o, v, RMS_TOP), 0.0) / f32(n);
    var od = vec3(0.0);
    var sr = vec3(0.0);
    var sm = vec3(0.0);
    var mr = vec3(0.0);
    var mm = vec3(0.0);
    for (var i = 0; i < rolled(n); i++) {
        let p = o + v * ((f32(i) + 0.5) * st);
        let h = max(0.0, length(p) - RMS_EARTH);
        let dr = exp(-h / 8000.0) * st;
        let dm = exp(-h / 1200.0) * st;
        od += RMS_BETA_R * dr + vec3(RMS_BETA_M * dm);
        let vt = exp(-od);
        let ts = rms_toward(p, sun, nl);
        sr += dr * RMS_BETA_R * vt * ts.rgb;
        sm += dm * RMS_BETA_M * vt * ts.rgb;
        let tm = rms_toward(p, moon, nl);
        mr += dr * RMS_BETA_R * vt * tm.rgb;
        mm += dm * RMS_BETA_M * vt * tm.rgb;
    }
    let g2 = RMS_G * RMS_G;
    let cs = dot(v, sun);
    let cm = dot(v, moon);
    let pr_s = 3.0 / (16.0 * 3.14159265) * (1.0 + cs * cs);
    let pr_m = 3.0 / (16.0 * 3.14159265) * (1.0 + cm * cm);
    let pm_s = 3.0 / (8.0 * 3.14159265) * ((1.0 - g2) * (1.0 + cs * cs)) / ((2.0 + g2) * pow(1.0 + g2 - 2.0 * RMS_G * cs, 1.5));
    let pm_m = 3.0 / (8.0 * 3.14159265) * ((1.0 - g2) * (1.0 + cm * cm)) / ((2.0 + g2) * pow(1.0 + g2 - 2.0 * RMS_G * cm, 1.5));
    let k = rms_scale(sun.y);
    let single = ((sr * pr_s + sm * pm_s * 10.35) * 30.0 + (mr * pr_m + mm * pm_m) * RMS_MOON) * k;
    return Rms(single, exp(-od));
}
// The mean of 32 looks over the upper half (the mod's 8 x 4 samples of its 64 x 32 sky, its x mirrored
// as its texture's), which lights its multiple scattering. Fewer steps than the drawn sky's (8 and 4
// for 16 and 16): it is worked out again for every texel of the sky view.
fn rms_mean(sun: vec3<f32>, moon: vec3<f32>) -> vec3<f32> {
    var sum = vec3(0.0);
    for (var i = 0; i < rolled(32); i++) {
        let u = (f32((i % 8) * 8) + 0.5) / 64.0;
        let v = (f32((i / 8) * 4) + 0.5) / 32.0;
        let th = v * 3.14159265;
        let ph = u * 6.2831853 - 1.5707963;
        let d = vec3(-sin(th) * cos(ph), cos(th), sin(th) * sin(ph));
        sum += rms_single(d, sun, moon, 8, 4).single;
    }
    return sum / 32.0;
}
// The mod's sky along `dir` in its units: once-scattered plus 0.65 x the mean over what the look's
// air dims; below the horizon (its rows past the middle of 32) the horizon's light x 0.9 down to 0.3
// at the nadir, at the look's own heading.
fn rms_sky(dir: vec3<f32>, sun: vec3<f32>, moon: vec3<f32>, mean: vec3<f32>) -> vec3<f32> {
    let row = acos(clamp(dir.y, -1.0, 1.0)) / 3.14159265 * 32.0 - 0.5;
    if row <= 15.0 {
        let a = rms_single(dir, sun, moon, 16, 8);
        return max(a.single + mean * (vec3(1.0) - a.through) * 0.65, vec3(0.0));
    }
    let flat = vec2(dir.x, dir.z);
    let hd = select(vec2(1.0, 0.0), normalize(flat), dot(flat, flat) > 1e-12);
    let th = 15.5 / 32.0 * 3.14159265;
    let hdir = vec3(hd.x * sin(th), cos(th), hd.y * sin(th));
    let a = rms_single(hdir, sun, moon, 16, 8);
    let horizon = max(a.single + mean * (vec3(1.0) - a.through) * 0.65, vec3(0.0));
    let ground = horizon * mix(0.9, 0.3, clamp((row - 16.0) / 15.0, 0.0, 1.0));
    return mix(horizon, ground, clamp(row - 15.0, 0.0, 1.0));
}
fn remix_grade_old() -> bool {
    let g = grade_mode();
    return bliss_chain() && g > 1.5 && g < 2.5;
}
// `base:look_remix_grade` 3: the demo's grade (1) without its local tonemap (`post.wgsl`'s
// `remix_light`, the three exposures' fusion), to see how much of the nave's lifted shade it gives
// (row 39, d72: our sunlit against shaded stone 6.8:1 in the picture's linear, Remix's 29.7:1).
fn remix_grade_no_local() -> bool {
    return remix_grade() && grade_mode() > 2.5;
}
// Krzysztof Narkowicz's fit of the ACES film curve (his published formula, 2016).
fn aces_fit(x: vec3<f32>) -> vec3<f32> {
    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3(0.0), vec3(1.0));
}
// Stephen Hill's fit of the ACES RRT and sRGB ODT, from BakingLab (Copyright (c) 2016 MJP and David
// Neubelt, MIT licence), as dxvk-remix's ACES.hlsl carries it (its non-legacy ACES): linear sRGB to
// ACES AP1 with the RRT's saturation, the fitted curve, back to linear sRGB. `open` leaves the
// black level's small offset out (Remix's suppressBlackLevelClamp, for the local tonemap's measure).
fn aces_fitted(c: vec3<f32>, open: bool) -> vec3<f32> {
    let v = vec3(
        dot(c, vec3(0.59719, 0.35458, 0.04823)),
        dot(c, vec3(0.07600, 0.90834, 0.01566)),
        dot(c, vec3(0.02840, 0.13383, 0.83777)),
    );
    let a = v * (v + 0.0245786) - select(0.000090537, 0.0, open);
    let b = v * (0.983729 * v + 0.4329510) + 0.238081;
    let f = a / b;
    let o = vec3(
        dot(f, vec3(1.60475, -0.53108, -0.07367)),
        dot(f, vec3(-0.10208, 1.10813, -0.00605)),
        dot(f, vec3(-0.00327, -0.07276, 1.07602)),
    );
    return clamp(o, vec3(0.0), vec3(1.0));
}
// Remix's measure for its local tonemap: the luma (Rec. 709) of ACES's picture in gamma 2.2.
fn remix_luma(c: vec3<f32>, open: bool) -> f32 {
    return luma(pow(aces_fitted(max(c, vec3(0.0)), open), vec3(1.0 / 2.2)));
}
const OPT_PCSS: u32 = 79u;
const OPT_CONTACT_SUN: u32 = 80u;
const OPT_SSAO: u32 = 81u;
// `base:look_exposure_fixed`: above 0, the chain's exposure held at this value in Bliss's units and
// the Purkinje off (a measuring pin: Bliss's AUTO_EXPOSURE off, Purkinje_strength 0).
const OPT_EXPOSURE_FIXED: u32 = 97u;
// Material maps (`look.rs` MAT_*): normals, shine, parallax level, parallax depth.
const OPT_MAT_NORMALS: u32 = 90u;
const OPT_MAT_SPECULAR: u32 = 91u;
const OPT_MAT_POM: u32 = 92u;
// The parallax level, 0 off to 3: the world shader has it as a constant (`BAKED`, the pack's `bake`
// line, slot 92 = OPT_MAT_POM), so with parallax off (Low, Medium, Phone) its march is not in the
// world's pipelines. Read live, the march's registers spilled on a Mali-G52 even off: the opaque
// shader 2912 bytes of stack, 1060 load/store cycles; baked off 560 and 732 (malioc, 12-05).
fn mat_pom_level() -> u32 {
    if BAKED {
        return u32(clamp(round(BAKE_OPT_92), 0.0, 3.0));
    }
    return u32(clamp(round(fantasy_opt(OPT_MAT_POM)), 0.0, 3.0));
}
const OPT_MAT_POM_DEPTH: u32 = 93u;
// The maps read at the path tracer's bounce and reflection hits too, and the textures' subsurface.
const OPT_MAT_PT_MAPS: u32 = 94u;
const OPT_MAT_SSS: u32 = 95u;
// Parallax read texel by texel with its walls' own normals: 0 never, 1 where the height is drawn in
// steps (as made), 2 always.
const OPT_MAT_POM_SHARP: u32 = 96u;
// How much of the sky's light's blue goes by day, with the chain. (The sun's light is already the
// 4300 K of Ronald's profile through the air, `sun_kelvin_linear`, since 11-06.)
const CHAIN_AMBIENT_GREY: f32 = 0.4;
fn sky_phys_on() -> bool {
    // Baked in the world shader as `bliss_chain` is (slot 71 = OPT_SKY_PHYS; `BAKE_FRAME_LOOK`: the
    // sky has `fs_frame_look`, so the world's passes have `scene.frame_look.x`).
    if BAKED {
        return BAKE_HDR && BAKE_FRAME_LOOK && BAKE_OPT_71 > 0.5;
    }
    return sky_phys_live();
}
// `sky_phys_on` from the uniforms: the sun's shadow passes have no frame look (`render_shadows`
// leaves `scene.frame_look` 0), so it is off there, as it was before it was baked.
fn sky_phys_live() -> bool {
    return scene.frame.x > 0.5 && scene.frame_look.x > 0.5 && fantasy_opt(OPT_SKY_PHYS) > 0.5;
}
// Rayleigh, Mie and ozone's densities at `h` metres up, Bliss's: below the ground (h < 0) they keep
// growing, so a light ray that dips under it is put out rather than cut.
fn atm_density(h: f32) -> vec3<f32> {
    return vec3(exp(-h / 8e3), exp(-h / 1.2e3), exp(-max(0.0, 35e3 - h) / 5e3) * exp(-max(0.0, h - 35e3) / 15e3));
}
fn atm_extinction(d: vec3<f32>) -> vec3<f32> {
    return ATM_RAYLEIGH * d.x + vec3(ATM_MIE * d.y) + ATM_OZONE * d.z;
}
// How far from `o` (metres from the planet's centre) along `d` to the sphere of radius `r` (-1: missed).
fn atm_sphere(o: vec3<f32>, d: vec3<f32>, r: f32) -> vec2<f32> {
    let b = dot(o, d);
    let c = dot(o, o) - r * r;
    let h = b * b - c;
    if h < 0.0 {
        return vec2(-1.0);
    }
    let s = sqrt(h);
    return vec2(-b - s, -b + s);
}
// The optical depth from `o` toward `d` to the air's top, in `n` steps.
fn atm_toward(o: vec3<f32>, d: vec3<f32>, n: i32) -> vec3<f32> {
    return atm_toward_at(o, d, n, 0.5);
}
// The same, each step's air taken `at` of the way along it (0.5 the middle).
fn atm_toward_at(o: vec3<f32>, d: vec3<f32>, n: i32, at: f32) -> vec3<f32> {
    let far = atm_sphere(o, d, ATM_TOP).y;
    if far <= 0.0 {
        return vec3(0.0);
    }
    let step = far / f32(n);
    var od = vec3(0.0);
    for (var i = 0; i < rolled(n); i++) {
        od += atm_extinction(atm_density(length(o + d * (f32(i) + at) * step) - ATM_GROUND)) * step;
    }
    return od;
}
// Bliss's march as its code runs it (`base:look_atm_bliss`, 1 as made, 2 ours before; hz, 11-28:
// our bare dome at dawn west, haze 0 and clouds off, was 1.8-2.1x darker on the screen than Bliss's
// at the same hue). Ours had taken its sums as an integrator should; its own (ROBOBO_sky.glsl,
// deferred.fsh, deferred.vsh, method only) differ in four ways, each brightening its sky:
//  - each of the 10 steps takes its air at the step's start, nudged 0.34 x blue noise (0.17 on
//    average) along it (`ATM_STEP_AT`), not at its middle: the first step's air is the ground's
//    over a tenth of the path;
//  - the ray toward the sun runs along sun x 0.5 + 0.1 unnormalized, its length found as for a unit
//    ray (`atm_toward`'s sphere), so a shorter, thinner path;
//  - its map's texel at v looks along cartToSphere's (sin(pi v) round, 2 v - 1 up), not unit length
//    (0.87 at 30°), which the march takes as is: more air per step, the phase less peaked
//    (`atm_map_vec`, and the average's nine looks unnormalized);
//  - the light scattered more than once is lit by averageSkyCol x 2000 = 0.75 x the raw average
//    (1.5 x the stored / 150, the stored raw / 4000 x 150) for every look, not 0.005: our 0.005 had
//    been fitted (am, 11-27) to its average's hue on our midpoint march.
// Offline (bmarch.py) its port gives Bliss's measured dawn average (ccap4) 0.81 : 1 : 0.93 against
// 0.80 : 1 : 0.93 at 0.9x its level (ours had 0.82 : 1 : 0.93 at 0.68x), and lifts the dawn west
// dome 1.98 / 1.94 / 1.71x at 50 / 30 / 10° up, where Bliss's leads ours 2.07 / 1.98 / 1.77x.
const OPT_ATM_BLISS: u32 = 109u;
fn atm_bliss() -> bool {
    return look_opt(OPT_ATM_BLISS, 1.0) < 1.5;
}
const ATM_STEP_AT: f32 = 0.17;
// The look Bliss's sky map marches for the unit look `dir` (its texel at v = 0.5 y + 0.5).
fn atm_map_vec(dir: vec3<f32>) -> vec3<f32> {
    if !atm_bliss() {
        return dir;
    }
    let flat = vec2(dir.x, dir.z);
    let l = length(flat);
    let h = select(vec2(0.0), flat / max(l, 1e-6), l > 1e-6);
    let round = cos(dir.y * 1.5707964);
    return vec3(h.x * round, dir.y, h.y * round);
}
// The eye in the march: the camera's height in blocks counted as metres over the ground (Bliss's).
fn atm_eye() -> vec3<f32> {
    return vec3(0.0, ATM_GROUND + max(scene.eye.y, 0.0), 0.0);
}
struct Atm {
    light: vec3<f32>,
    // What of the light from beyond gets through along the look (Bliss's skyAbsorb).
    through: vec3<f32>,
    // The light scattered more than once per unit of its background (`light` is linear in it).
    multi: vec3<f32>,
}
// The sky's light along `dir` (world, unit), Bliss's march: `n` view steps, the sun toward `sun`,
// the moon toward `moon` lit by `moon_k`, and the light scattered more than once lit by
// `background` (the sky's own average, `atm_background`), in our units.
//  - Rayleigh's phase Bliss's (0.1 c + 0.28) / pi, 2-3x the physical and leaning toward the sun;
//    Mie's Henyey-Greenstein at g 0.8.
//  - The light ray toward the sun along half the sun's direction + 0.1 (Bliss's: a shallower path for
//    a low sun, and the sky lit until the sun is about 11° under), at 1 / ln 2 of its depth.
//  - One 4300 K sun on Rayleigh and Mie alike; the multiple scattering without a phase, more with
//    the sun low (1.8 from about 24° up through dusk), lit by the sky's average, so it is bluer
//    and lasts past sunset; the ground below the horizon darkens all of it.
// Replaced: the white sun on Rayleigh, the 0.6 cut and warm tint on Mie, the sun-coloured multiple
// scattering, real air's ozone, the hand scale 22 and the night's palette floor.
fn atm_march(dir: vec3<f32>, sun: vec3<f32>, moon: vec3<f32>, moon_k: f32, background: vec3<f32>, n: i32, nl: i32) -> Atm {
    let o = atm_eye();
    let top = atm_sphere(o, dir, ATM_TOP).y;
    let ground = atm_sphere(o, dir, ATM_GROUND * 0.998);
    let far = select(top, ground.x, ground.x > 0.0);
    let step = far / f32(n);
    let mu_s = dot(dir, sun);
    let mu_m = dot(dir, moon);
    let ray_s = (0.1 * mu_s + 0.28) / 3.14159;
    let ray_m = (0.1 * mu_m + 0.28) / 3.14159;
    let mie_s = hg_phase(mu_s, 0.8) / (4.0 * 3.14159);
    let mie_m = hg_phase(mu_m, 0.8) / (4.0 * 3.14159);
    let low = clamp((1.0 - abs(sun.y)) * 3.0 - clamp(pow(max(sun.y + 0.6, 0.0), 5.0), 0.0, 1.0) * 3.0, 1.0, 1.8);
    let on_ground = exp(-100.0 * pow(max(-5.0 * dir.y + 0.1, 0.0), 2.0));
    let darken = max(0.7 * on_ground + 0.3, clamp(2.0 * sun.y, 0.0, 1.0));
    let bliss = atm_bliss();
    let to_sun_dir = select(normalize(sun * 0.5 + vec3(0.1)), sun * 0.5 + vec3(0.1), bliss);
    let at = select(0.5, ATM_STEP_AT, bliss);
    var through = vec3(1.0);
    var s_sun = vec3(0.0);
    var s_moon = vec3(0.0);
    var s_multi = vec3(0.0);
    for (var i = 0; i < rolled(n); i++) {
        let p = o + dir * (f32(i) + at) * step;
        let d = atm_density(length(p) - ATM_GROUND);
        let ext = atm_extinction(d) * step;
        let kept = exp(-ext);
        // What this step scatters toward the eye, of what reaches it, less what it dims itself.
        let seen = through * select((vec3(1.0) - kept) / max(ext, vec3(1e-7)), vec3(1.0), ext < vec3(1e-7)) * darken;
        let ray = ATM_RAYLEIGH * d.x * step;
        let mie = vec3(ATM_MIE * d.y * step);
        let to_sun = exp(-atm_toward(p, to_sun_dir, nl) * 1.4427);
        let to_moon = exp(-atm_toward(p, moon, nl) * 1.4427);
        s_sun += (ray * ray_s + mie * mie_s) * seen * to_sun * on_ground;
        s_moon += (ray * ray_m + mie * mie_m) * seen * to_moon * on_ground;
        s_multi += (ray + mie) * seen * low;
        through *= kept;
    }
    let light = (s_sun * sun_kelvin_linear() + s_moon * moon_kelvin_linear() * ATM_MOON * moon_k) * ATM_SKY_SUN + s_multi * background;
    return Atm(light, through, s_multi);
}
// The steps of the looks that make the sky's average and of the sky straight down: Bliss's sky map's
// 10 along the look and 4 toward the sun (deferred.fsh's calculateAtmosphere(.., 10, ..), jSteps 4),
// as the drawn sky (`atm_sky`). Ours took 4 and 2: few steps sample the thick low air too thinly,
// so the average came out blue, 0.75 : 1 : 1.15 at a 15° sun against 10 and 4's 0.82 : 1 : 0.93,
// and Bliss's measured 0.80 : 1 : 0.93 (ccap4; offline port, steps.py). The sky straight down is
// grey x the average (opaque under the ground), so the clouds' and the fog's sky light took the
// blue (texel 5 0.63 : 0.86 : 1 at dawn, Bliss's 0.80 : 1 : 1), and the land's shade light with it.
fn atm_mean_n() -> i32 {
    return 10;
}
fn atm_mean_nl() -> i32 {
    return 4;
}
// Bliss's nine directions for the sky's average (deferred.vsh, method only): (0, 1, 0) + its 3x3
// pattern normalized x (0.3183, 0.9), looked up in its sky map unnormalized. The map's v is
// 0.5 y + 0.5 and its texel at v looks along cartToSphere's (sin(pi v) round, 2 v - 1 up), so a
// sample of height y = 1 + 0.9 n.y is the sky at elevation atan(y / cos(pi y / 2)): 62°, 41°, 24°
// and 6° (asin(y), as we had it, put them at 48°, 34°, 21° and 6°). Its x stays the world's x,
// along which its sun rises and sets (Minecraft's path, sunPathRotation leaning it about that axis);
// ours rises along the world's x too (heading 0, leaned about x: client/sky.rs frame_of), so the
// samples keep to that axis at noon as well, where following the flat sun swung them toward the
// lean. Its x = 0 samples look along +z (sphereToCarte's lon -pi). Its (0, 0) entry is a NaN
// normalize: the lookup lands on an unwritten texel and adds 0, so its averages are the other
// eight's sum / 9 (`ATM_MEAN_SKIP`; ours kept it straight up, the bluest of the nine).
fn atm_mean_texel(i: i32, sun: vec3<f32>) -> vec3<f32> {
    var s = vec2(0.0, -1.0);
    switch i {
        case 0: { s = vec2(-1.0, -0.3); }
        case 1: { s = vec2(0.0, 0.0); }
        case 2: { s = vec2(1.0, -0.3); }
        case 3: { s = vec2(-1.0, -0.5); }
        case 4: { s = vec2(1.0, -0.5); }
        case 5: { s = vec2(0.0, -0.5); }
        case 6: { s = vec2(-1.0, -1.0); }
        case 7: { s = vec2(1.0, -1.0); }
        default: { s = vec2(0.0, -1.0); }
    }
    let n = select(vec2(0.0), normalize(s), dot(s, s) > 0.0);
    let y = clamp(1.0 + n.y * 0.9, -1.0, 1.0);
    let across = select(vec3(0.0, 0.0, 1.0), vec3(sign(n.x), 0.0, 0.0), abs(n.x) > 1e-6);
    return vec3(0.0, y, 0.0) + across * cos(y * 1.5707964);
}
fn atm_mean_dir(i: i32, sun: vec3<f32>) -> vec3<f32> {
    return normalize(atm_mean_texel(i, sun));
}
// The look the average's march takes for sample `i`: its texel's own (`atm_map_vec`), or unit.
fn atm_mean_look(i: i32, sun: vec3<f32>) -> vec3<f32> {
    return select(atm_mean_dir(i, sun), atm_mean_texel(i, sun), atm_bliss());
}
// Bliss's (0, 0) sample, which adds nothing to its averages (`atm_mean_dir`).
const ATM_MEAN_SKIP: i32 = 1;
// The rain's sky (Bliss's): toward the sky's own average x 1.5, darker where little light gets
// through along the look (0.7 T + 0.3), most at the horizon, gone once the eye is over the clouds.
fn atm_rain(c: vec3<f32>, dir: vec3<f32>, through: vec3<f32>, mean: vec3<f32>) -> vec3<f32> {
    let rain = rain_amount();
    if rain <= 0.0 {
        return c;
    }
    let w = (1.0 - exp(-5.0 * pow(clamp(0.9 - dir.y, 0.0, 1.0), 2.0))) * clamp(1.0 - max(scene.eye.y - 250.0, 0.0) / 200.0, 0.0, 1.0) * rain;
    let grey = max(1.5 * mean, ATM_FLOOR * 2.0) * (through * 0.7 + vec3(0.3));
    return mix(c, grey, w);
}
// The sky's average (Bliss's nine directions), in ours, where Bliss's settles: its multiple
// scattering is lit by 0.005 x last frame's average (`atm_background`), so frame by frame the average
// goes to m = once-scattered + multi x 0.005 m, here solved outright (each look's light is linear in
// its background: `Atm::multi`). Ours took the once-scattered light over the floor alone and one
// more round from it: the clouds' sky light, the sky straight down (all multiple scattering), came
// out about 0.7x Bliss's (capture 3: 0.062 0.084 0.114 against its 0.093 0.126 0.147 in ours; the
// map clouds' sky share 0.7x over five hours, capture 6). Those were at our 0.75; at Bliss's 0.005
// (am, 11-27) the sky straight down falls about 180x and the clouds' sky light wants checking again
// (compare mode had the clouds off).
fn atm_mean(sun: vec3<f32>, moon: vec3<f32>, moon_k: f32) -> vec3<f32> {
    var sum = vec3(0.0);
    var multi = vec3(0.0);
    for (var i = 0; i < rolled(9); i++) {
        if i == ATM_MEAN_SKIP { continue; }
        let a = atm_march(atm_mean_look(i, sun), sun, moon, moon_k, ATM_FLOOR, atm_mean_n(), atm_mean_nl());
        sum += a.light;
        multi += a.multi;
    }
    let s = multi / 9.0;
    let once = sum / 9.0 - s * ATM_FLOOR;
    let k = atm_multi_k();
    let settled = once / max(vec3(1.0) - k * s, vec3(0.05));
    // Where k m stays under the floor the floor lights it, as before.
    return select(sum / 9.0, settled, k * settled > ATM_FLOOR);
}
// The light scattered more than once is lit by this: Bliss's 0.005 x last frame's averaged sky (`atm_multi_k`),
// over its floor.
// The sky's looks are lit by the average at 0.005 (`atm_multi_k`); the sky straight down, the clouds'
// and the fog's sky light (`bc_ground_sky`), at 150 x that (0.75 of the average), as Bliss's measures
// (ccap4, 11-28, its sky map raw: straight down 0.57 / 0.56 / 0.41 / 0.74 of the nine looks' mean at
// coast_morning / dawn west / cathedral_dawn / noon, its hue the mean's, warm at dawn: 0.8 : 1 : 1,
// the mean 0.8 : 1 : 0.93; texel (1,37) is skyGroundCol itself). One factor for both gave either a
// blue dome and average (0.75: 0.54 : 0.74 : 1) or a dark grey cloud shade and fog (0.005: straight
// down 266x too dim, clk2). `base:look_atm_bg` multiplies the looks' alone. Both were fits to our
// midpoint march: with Bliss's own (`atm_bliss`, hz 11-28) every look takes its code's 0.75.
// With Bliss's march (`atm_bliss`) every look takes 0.75, the sky straight down as well.
const ATM_DOWN_BG: f32 = 0.75;
fn atm_background(mean: vec3<f32>) -> vec3<f32> {
    return max(atm_multi_k() * look_opt(OPT_ATM_BG, 1.0) * mean, ATM_FLOOR);
}
// The multiple scattering's background per unit of the sky's average, Bliss's: averageSkyCol x 2000
// in the march's raw light, its averageSkyCol 1.5 x the stored sky (raw / 4000) / 150
// (deferred.vsh:145), so 0.005 x the raw average; x `base:look_atm_multi` (a measuring pin, 1 as
// made). Ours took 0.75 (the / 150 left out): its dawn averages came out 0.54 : 0.80 : 1 and
// 0.50 : 0.74 : 1 against Bliss's 0.80 : 1 : 1 and 0.86 : 1 : 0.93 (mcap), the mist in the shade
// blue-grey where Bliss's is golden. At 0.005 (am, 11-27): the land's light 1 : 0.93 : 0.93 and
// 0.86 : 0.80 : 1 (from 0.93 : 0.86 : 1 and 0.74 : 0.74 : 1; Bliss 1 : 0.86 : 0.80 and
// 0.93 : 0.93 : 1), coast_morning dE 13.6 -> 12.4, cathedral_dawn 12.1 -> 10.9. The sky straight
// down (the fog's and clouds' sky light, `bc_ground_sky`) is then almost all once-scattered.
fn atm_multi_k() -> f32 {
    return select(0.005, 0.75, atm_bliss()) * look_opt(OPT_ATM_MULTI, 1.0);
}
// The sky's average as Bliss keeps it in rain: its sky turns toward last frame's average (`atm_rain`,
// deferred.fsh), and that average is taken over the turned sky (deferred.vsh), so frame by frame it
// settles where the two agree, grey where the rain hides the air. Ours turned once, toward the dry
// air's blue average, and a rain's sky, deck and fog stayed blue (lkmxBC3, lkcdA1's opaque deck the
// sky's own blue). Settled here in a few rounds, the multiple scattering lit by it as well; in dry
// weather the one round as before.
fn atm_rain_mean(sun: vec3<f32>, moon: vec3<f32>, moon_k: f32) -> vec3<f32> {
    var m = atm_mean(sun, moon, moon_k);
    let rounds = select(1, 4, rain_amount() > 0.0);
    for (var k = 0; k < rolled(rounds); k++) {
        var sum = vec3(0.0);
        for (var i = 0; i < rolled(9); i++) {
            if i == ATM_MEAN_SKIP { continue; }
            let dir = atm_mean_look(i, sun);
            let a = atm_march(dir, sun, moon, moon_k, atm_background(m), atm_mean_n(), atm_mean_nl());
            sum += atm_rain(a.light, dir, a.through, m);
        }
        m = sum / 9.0;
    }
    return m;
}
fn atm_sky(dir: vec3<f32>, sun: vec3<f32>, moon: vec3<f32>, moon_k: f32) -> vec3<f32> {
    var mean = atm_mean(sun, moon, moon_k);
    if rain_amount() > 0.0 {
        mean = atm_rain_mean(sun, moon, moon_k);
    }
    return atm_sky_by(dir, sun, moon, moon_k, mean);
}
// `atm_sky` with the sky's average given (the frame look's, `frame_look_mean`).
fn atm_sky_by(dir: vec3<f32>, sun: vec3<f32>, moon: vec3<f32>, moon_k: f32, mean: vec3<f32>) -> vec3<f32> {
    let a = atm_march(atm_map_vec(dir), sun, moon, moon_k, atm_background(mean), 10, 4);
    return atm_rain(a.light, dir, a.through, mean);
}
// The land's light from the same air (Bliss's deferred.vsh): the sun's 4300 K through the air along
// its true path (25 steps, the ground at 0.998 of the planet's radius putting it out), fading out
// over its last 2.9° and the moon's 15000 K fading in over the first 2.9° under; and the light in
// the shade, the sky's average's own hue x min(3 x its brightness, 2.5), x (1 - 0.7 rain).
// Replaced: the palette's hand keys for the sun and the sky's light at every hour and the dozen
// fixes on them (`palette_now`) where the HDR chain draws the physical sky.
fn land_sun(sun: vec3<f32>, moon_k: f32) -> vec3<f32> {
    let e = sun.y;
    // `base:look_remix_sun` 6: the Remix mod's sun and moon through its air (`remix_sky_on`).
    if remix_sky_on() {
        return (remix_mod_air(e) * 30.0 + RMS_MOON * remix_mod_air(-e) * moon_k) * rms_units();
    }
    let sun_vis = pow(clamp(e, 0.0, 0.05) / 0.05, 2.0);
    if sun_vis > 1e-5 {
        let o = atm_eye();
        let hit = atm_sphere(o, sun, ATM_GROUND * 0.998).x > 0.0;
        // Bliss's sunColor: its march along the sun (25 steps, noise 0), each step's air at its start.
        let at = select(0.0, 0.5, look_opt(OPT_LAND_SUN_AT, 1.0) > 1.5);
        let t = select(exp(-atm_toward_at(o, sun, 25, at)), vec3(0.0), hit);
        let c0 = sun_kelvin_linear() * t;
        if remix_sun() > 4.5 {
            return remix_mod_sun_hue(e) * luma(c0) * LAND_SUN * sun_vis;
        }
        // Adapt more to the illuminant under the high sun, while
        // retaining the warm horizon and the explicit white point control.
        let balance = mix(0.16, 0.58, smoothstep(0.05, 0.58, e));
        let c = sun_white(mix(c0, vec3(luma(c0)), balance));
        return select(c, vec3(luma(c)), remix_sun() > 0.5) * LAND_SUN * sun_vis;
    }
    let moon_vis = pow(clamp(-e, 0.0, 0.05) / 0.05, 2.0);
    return moon_kelvin_linear() * LAND_MOON * moon_k * moon_vis * look_opt(OPT_LAND_MOON_K, 1.0);
}
fn land_ambient(mean: vec3<f32>) -> vec3<f32> {
    // `base:look_remix_sun` 6: the Remix mod's sky's mean (`remix_sky_on`).
    if remix_sky_on() {
        let s = normalize(scene.sun.xyz);
        return rms_mean(s, -s) * rms_units();
    }
    // Bliss's average in its own units (1.5 x the stored sky / 150: 12.3 x ours).
    let avg = mean * 12.3;
    let lum = max(bliss_luma(avg), 1e-9);
    var amb = max(avg / max(length(avg), 1e-9) * min(3.0 * lum, 2.5) * (1.0 - 0.7 * rain_amount()), vec3(0.5, 0.75, 1.0) * 0.0005);
    // `base:look_remix_sun` 3 and 4: the sky's light at `REMIX_SKY_CHROMA` of its colour (5: in full).
    if remix_sun() > 2.5 && remix_sun() < 4.5 {
        amb = vec3(luma(amb)) + (amb - vec3(luma(amb))) * REMIX_SKY_CHROMA;
    }
    // To the land's light: its / 30 of the stored (x 150), / 41.
    // Diffuse daylight from the open sky fills shadow independently of
    // the direct sun. Keep a cool component as the sun drops behind a hill.
    let day = smoothstep(-0.06, 0.18, scene.sun.y);
    let sky_fill = vec3(0.76, 0.99, 1.37) * luma(amb);
    amb = mix(amb, sky_fill, day * 0.28 * (1.0 - rain_amount()));
    // Preserve moonlit surface contrast instead of raising black in
    // the final grade. The lightmap still attenuates this under cover.
    let moonlit = (1.0 - day) * (1.0 - dark_night_cover());
    return amb * (0.122 * mix(1.12, 1.10, day)) * (1.0 + 0.57 * moonlit);
}
// The HDR world's sunlight (Bliss's 4300 K through the air along the sun's path, `c`) kept at
// `base:look_sun_white` of its colour toward grey, its brightness kept (as made Bliss's whole colour,
// Ronald 12-02 "Yes, Bliss's sun"; 0.4 the hdr-veil grey, 1 for white). On our own world's foliage the whole colour turned close crowns
// and grass a flat lime with the sun 30-45 degrees up (the Mac look test's view A, 128 132 82; 0.4:
// 120 133 96, green crowns with dark sides). Taking out only the air's reddening was not enough (0.6:
// 124 132 88). Against Bliss on its own scene (hv1202 round 2): the canopy closer, the cherry and
// snow poses a little bluer. But 0.4 cast the demo world's crowns blue-grey against Bliss's (F2 near
// leaves 51 78 28, Bliss's sun 56 77 19, Bliss 68 92 19; hv1202 round 6), so Bliss's sun it is.
fn sun_white(c: vec3<f32>) -> vec3<f32> {
    return mix(c, vec3(luma(c)), clamp(look_opt(OPT_SUN_WHITE, 0.0), 0.0, 1.0));
}
fn moon_kelvin_linear() -> vec3<f32> {
    return vec3(0.448, 0.599, 1.0);
}
// The land's light from the physical sky: with Bliss's chain and the physical sky on.
fn land_from_sky() -> bool {
    return sky_phys_on() && bliss_chain();
}
// The sky-view texture's direction for texel (`x`, `y`) of its 128 x 64, and back.
fn atm_dir_of(x: f32, y: f32) -> vec3<f32> {
    let az = (x / 128.0) * 6.28318 - 3.14159;
    let v = y / 64.0 * 2.0 - 1.0;
    let el = sign(v) * v * v * 1.5708;
    return vec3(cos(el) * cos(az), sin(el), cos(el) * sin(az));
}
fn sky_phys(dir: vec3<f32>) -> vec3<f32> {
    // Never index -1 should a pass without the frame look come here (`sky_phys_on` baked).
    let t = textures[max(u32(scene.frame_look.x), 1u) - 1u];
    let el = asin(clamp(dir.y, -1.0, 1.0));
    let v = 0.5 + 0.5 * sign(el) * sqrt(abs(el) / 1.5708);
    // At the poles (including the wet film's zenith sample) azimuth
    // is undefined. Use zero consistently across shader backends.
    var azimuth = 0.0;
    if dir.x != 0.0 || dir.z != 0.0 {
        azimuth = atan2(dir.z, dir.x);
    }
    let fx = (azimuth + 3.14159) / 6.28318 * 128.0 - 0.5;
    let fy = clamp(v * 64.0 - 0.5, 0.0, 63.0);
    let x0 = i32(floor(fx));
    let y0 = i32(floor(fy));
    let f = vec2(fx - floor(fx), fy - floor(fy));
    let xa = (x0 % 128 + 128) % 128;
    let xb = (xa + 1) % 128;
    let ya = 1 + y0;
    let yb = 1 + min(y0 + 1, 63);
    let a = mix(textureLoad(t, vec2(xa, ya), 0).rgb, textureLoad(t, vec2(xb, ya), 0).rgb, f.x);
    let b = mix(textureLoad(t, vec2(xa, yb), 0).rgb, textureLoad(t, vec2(xb, yb), 0).rgb, f.x);
    return mix(a, b, f.y);
}
// How much of it this morning: the option, in the east, with the sun under the horizon (full from
// 1.7° down, none at 1° up) and not yet night (gone by about 12° down, where the night sky takes it).
fn dawn_sky() -> f32 {
    let k = clamp(fantasy_opt(OPT_DAWN_SKY), 0.0, 1.0);
    if k <= 0.0 {
        return 0.0;
    }
    let east = smoothstep(-0.05, 0.05, scene.sun.x);
    let under = 1.0 - smoothstep(-0.03, 0.02, scene.sun.y);
    return k * east * under * smoothstep(-0.3, -0.18, scene.sun.y);
}
// With `OPT_MIST_DOMES` at 1: how much higher the layer's top lies (blocks) and how much denser it is.
const MIST_DEEP: f32 = 0.0;
// The banks as Bliss's (lv8, 11-24, from its source, method only: `overworld_fog.glsl`): not domes
// on the ground but a level sea of mist at one height, that the hills and crowns rise out of. The
// domes followed the land and covered every crown, and read as paint on it (Planner on lv8).
// The sea's full height over sea level, and how fast it thins above it (per block, exp).
const MIST_SEA_LEVEL: f32 = 10.0;
const MIST_SEA_FALL: f32 = 0.05;
// How much higher the thickest cores stand (blocks), and the even part under them: its share, its
// fall per block (exp2) and where it starts over the sea (Bliss's uniform fog: about a fifth of its
// banks, halving every 7 blocks).
// No rise, flat at 73 as Bliss's billows (`cloudVol`, full to FOG_START + 23 then exp(-0.05)): at 12
// the thick cores stood to 85, over the crowns (75-80), so crowns and the gaps between them took the
// same mist and the vista read one flat beige; Bliss's crowns rise dark out of a dense layer that fills
// the gaps gold (lkmC3; Planner).
const MIST_SEA_RISE: f32 = 0.0;
const MIST_SEA_EVEN: vec3<f32> = vec3(0.2, 0.15, -10.0);
// Its density per block at `/air` 1: Ronald's Bliss morning is 0.45 a block where full
// (Morning_Cloudy_Fog 0.45, `climate_settings.glsl:233`), ours that at `/air` 0.05, the middle of the
// natural dawn mist. At 1.5 it was 0.075 there, 6 times thinner: a veil the land and its shadows
// read through at full contrast (Ronald, 11-24: "too transparent").
const MIST_SEA_DENSE: f32 = 9.0;
// Its shape: a broad noise (cells this wide and tall, blocks) cut at a threshold (from, to: none
// below, full above), so banks with clear air between them, not an even veil; and a fine noise
// (cells this wide and tall) that eats their edges (`MIST_ERODE.z`, how much), shifted by the shape
// so the rims break up differently from bank to bank.
// The cut graded as Bliss's (its noise's top 40 % times 2, so a bank is seldom full, about 0.3 of
// it on average, `overworld_fog.glsl:35`): cut at 0.5 to 0.75 most of a bank was full, an even
// opaque sheet with no depth that the crowns never faded into (lkmC1 v6).
const MIST_SHAPE: vec4<f32> = vec4(36.0, 18.0, 0.55, 1.05);
const MIST_ERODE: vec3<f32> = vec3(1.5, 3.0, 0.4);
// Its light from the sun: `bank_phase` (Bliss's fog's weights).
// The sun's light in it: how much of the low sun's orange goes to cream, how bright, and the most the
// forward peak may give (Bliss's sunlit tops are cream and brighter than the land; ours took the
// dawn sun's orange and read as sand, and from inside the mist the uncapped peak blew the sky
// round the sun out to a yellow ball: lv8).
// (Brightness 1.0 now, from 1.8: that made up for the capped forward peak, and with Bliss's phase
// uncapped (57974b542) it left the sun's light over the sky's even away from the sun, at a phase of
// 0.07, and the mist there read sand-orange, lkmC1 v6_away.)
const MIST_SEA_CREAM: vec3<f32> = vec3(0.15, 1.0, 1.2);
// The banks' sunlight fades in with distance from the eye, none to the first, full from the second
// (blocks). From inside the mist, looking toward a low sun, the lit mist in front of the near
// crowns covered them all (06:00 low view, at Bliss's own spot and camera: darkest 5 % at 109
// against Bliss's 66; 46 with the banks' sun off), where Bliss's near crowns stand dark out of the
// mist with shafts between. Every overall cut took the vista, seen from 120 blocks over the banks,
// darker and greyer than Bliss's (lv12); this leaves it alone.
// Now only the first few blocks, as Bliss's has none: with the banks 6x denser (f485f7ccc) the unlit
// near 24-120 blocks stood as a dark smoky mass over the horizon from the low view (lkmC1 low6).
const MIST_NEAR_SUN: vec2<f32> = vec2(0.0, 8.0);
// The far air's glow toward Bliss's low morning sun (`haze_lit`): how tight (a power of the cosine),
// how bright, and from what distance to what (blocks) it comes in.
const HAZE_SUN_GLOW: vec4<f32> = vec4(16.0, 5.0, 200.0, 800.0);
// With Bliss's sun on a low morning sun (`sky_color`): the sky toward it in a peach, full within
// the first cosine, gone by the second (about 8° and 25°; it reached out to 45° in a yellow, which
// stood against the lavender as a yellow-green arc over the sun, lv13-14), in this peach; and the glow
// along the horizon round it: how tightly round the sun across (a power of the cosine), how fast it
// fades above and below the horizon (per unit of dir.y), how bright.
const SUN_GOLD: vec2<f32> = vec2(0.97, 0.9995);
const SUN_GOLD_TINT: vec3<f32> = vec3(1.0, 0.9, 0.82);
// The dawn's cream over the sun's half of the sky drawn in to a lobe round the sun (a power of the
// cosine) with Bliss's sun.
const SUN_CREAM_TIGHT: f32 = 80.0;
// The sun's glow in the sky with Bliss's sun on a low morning sun: this cream, this much of it.
const SUN_GLOW_CREAM: vec3<f32> = vec3(1.0, 0.9, 0.8);
const SUN_GLOW_CREAM_K: f32 = 1.0;
// Away from it the sky in these at its own brightness: from the first cosine (none) to the second
// (full, lavender), blue beyond; how much.
// (0.998 to 0.96, 4° to 16°, read with the turn below as a hard vertical edge between the sun's
// cream half and the blue half of the frame: lkmC3's 06:00 vista.)
const SKY_AWAY: vec3<f32> = vec3(0.995, 0.88, 1.0);
// Where its lavender turns blue (cosines: none, full; was 0.975 to 0.9).
const SKY_AWAY_TURN: vec2<f32> = vec2(0.96, 0.8);
// Bliss's low morning sky is warm along the whole horizon, not by the sun's bearing: 220 187 140 just
// over the land at every bearing out to 45° from the sun, 173 160 152 some 3° up and a grey-blue
// 154 166 164 by 6° (bliss_sunup h06). Ours went warm or blue by bearing alone, so the change stood as a
// vertical seam from the horizon to the top of the frame. This peach low on the horizon all round
// (colour; how fast it fades per unit of dir.y; how much).
const SKY_DAWN_LINE: vec3<f32> = vec3(1.0, 0.85, 0.64);
const SKY_DAWN_LINE_K: vec2<f32> = vec2(28.0, 0.85);
// The low morning sun's glow where the sky is seen as Bliss's (`OPT_SKY_LOBE`): its sky is a physical
// atmosphere whose glow round the sun is one Mie lobe, Henyey-Greenstein g 0.8 (`lib/ROBOBO_sky.glsl:45-48`,
// `:126`, method only): of its peak 0.81 at 5°, 0.49 at 10°, 0.16 at 20°, 0.06 at 30°, 0.02 at 45°, a tail
// with no window. Ours had about ten layers round the sun (the away lavender and blue, the cream lobe, the
// gold, the band, three Mie powers, the wide glow, the sunset fan), each with its own window, ending
// together 25-30° out as a hard seam from the horizon to the top of the frame (lkmC0-C4). The lobe's g,
// and how much of the sky's own brightness it adds at the sun (2.5 at 10°, 0.8 at 20°, 0.3 at 30°).
// (10 at first, lklobe1: the glow covered most of the morning sky.)
const SKY_LOBE: vec2<f32> = vec2(0.8, 5.0);
// Its colour: the sun's own, this much toward a cream (the low sun's orange alone went saturated).
const SKY_LOBE_CREAM: f32 = 0.5;
fn hg_rel(mu: f32, g: f32) -> f32 {
    let gg = g * g;
    return pow((1.0 - g) * (1.0 - g) / max(1.0 + gg - 2.0 * g * mu, 1e-5), 1.5);
}
const SKY_AWAY_LAVENDER: vec3<f32> = vec3(0.92, 0.85, 1.0);
const SKY_AWAY_DARK: f32 = 1.0;
// The tint at the sky's own blue (1), not its brightness (0): Bliss's 06:00 sweep from the sun keeps
// its blue channel at 187-190 while red and green fall (warm white, rose, mauve, periwinkle, blue);
// ours kept the brightness, stayed warm to about 20° and then went grey-blue (lv17).
const SKY_AWAY_KEEP_BLUE: f32 = 1.0;
const SKY_AWAY_BLUE: vec3<f32> = vec3(0.43, 0.52, 1.0);
// The horizon band's blue (`sky_color`) where Bliss's low morning sky is seen: less green (Bliss's far
// blue hue about 218, ours 203 with the band's own blue, lv16).
const SKY_BAND_BLUE_SEEN: vec3<f32> = vec3(0.64, 0.78, 1.25);
const SUN_BAND: vec3<f32> = vec3(10.0, 9.0, 8.0);
// Where the sky is seen that band's extra (`SUN_BAND.z`) only low, fading this fast with height (per
// unit of dir.y): the band goes by the sun's bearing alone, so at 8 over the whole height its sides
// stood as a hard vertical seam from the horizon to the top of the frame, cream on the sun's side and
// clear blue past about 40° (lv16-18 and Ronald's 06:00 vista, 11-24; from d16de7a26's x4).
const SUN_BAND_SEEN_FALL: f32 = 25.0;
// How much of the sky's wide round sun glow (`OPT_SUN_GLOW`) goes with Bliss's sun low in the morning.
const SUN_BAND_ROUND: f32 = 0.67;
// And where the sky is seen (`sky_seen`): this much of the wide glow gone, and of the Mie's broad lobe.
const SUN_ROUND_SEEN: f32 = 0.9;
const SUN_MIE_BROAD_CUT: f32 = 0.85;
// Its light from the sky, brighter looking up through it (how much, how sharply), and its share (Bliss's
// shaded hollows are a dark blue-grey; at the full sky's light ours read as pale frost: lv8).
const MIST_SEA_SKY: vec3<f32> = vec3(5.0, 4.0, 0.45);
const MIST_DEEP_DENSE: f32 = 1.2;
// With it, how much light the mist in the sun's shade keeps (Bliss's in shade is dark, the shafts
// show): of the bounce, and of the sky's.
const MIST_DEEP_SHADE: f32 = 0.2;
fn evening_air_fade() -> f32 {
    let k = clamp(fantasy_opt(OPT_AIR_FADE), 0.0, 1.0);
    if k <= 0.0 {
        return 1.0;
    }
    let evening = 1.0 - smoothstep(-0.05, 0.05, scene.sun.x);
    let w = (1.0 - smoothstep(0.05, 0.17, scene.sun.y)) * smoothstep(-0.03, 0.0, scene.sun.y);
    return 1.0 - k * w * evening;
}
fn water_body() -> f32 {
    let b = fantasy_opt(OPT_WATER_BODY);
    return select(1.0, b, b >= 0.0);
}

// How much of the mist lies as the evening's (`OPT_EVENING_MIST`): none with the sun 25° up in the
// west (17:00), a little at 12° (18:00), all with it on the horizon, into the dusk. (It began at 32°
// up and drowned the 17:00 land in orange, where Bliss's shows its golden layer only at sunset:
// lsG_ev against bliss_ctl, 11-22.)
fn evening_window() -> f32 {
    let west = smoothstep(0.1, -0.1, scene.sun.x);
    let low = 1.0 - smoothstep(0.03, 0.3, scene.sun.y);
    return west * low * smoothstep(-0.2, -0.05, scene.sun.y);
}
fn evening_mist() -> f32 {
    return clamp(fantasy_opt(OPT_EVENING_MIST), 0.0, 1.0) * evening_window();
}
// The mist the evening layer has of its own (the client's `evening_mist_floor`, the same sum): 0.3
// at 1, thicker past it up to 3 (at 1 it was a faint grey veil next to Bliss's, lsAH_mist).
fn evening_floor() -> f32 {
    return 0.3 * clamp(fantasy_opt(OPT_EVENING_MIST), 0.0, 3.0) * evening_window();
}

// The air's own mist (`scene.weather.z` less the evening layer's floor, `evening_mist_floor` in the
// client): what every mist but the evening layer's, the haze and the grade go by, so the evening
// layer brings no dawn mist, haze or grey with it (lsAF_mist03).
fn air_mist() -> f32 {
    return max(scene.weather.z - evening_floor(), 0.0);
}

// The surface's light from the sun and in all, before its tint (`light_on`, `surface_light`), for
// the debug view.
var<private> LIGHT_SUN: vec3<f32> = vec3(0.0);
var<private> LIGHT_ALL: vec3<f32> = vec3(0.0);

fn look_debug() -> u32 {
    return u32(round(fantasy_opt(OPT_DEBUG)));
}

// The colour a grass or leaf tint is multiplied by for the foliage test: 1 as made.
fn foliage_test() -> vec3<f32> {
    return mix(vec3(1.0), vec3(0.62, 0.72, 0.66), clamp(fantasy_opt(OPT_FOLIAGE_TEST), 0.0, 1.0));
}

// A loop's bound with a zero the compiler cannot see (`scene.frame.y`, 0 or 1, at most 0 by
// `min`): NVIDIA's compiler unrolled constant-bound loops with noise, texture reads or marches in
// them, then inlined them into every fragment entry: a look.wgsl change made the 3060's 56 world
// pipelines cold for 231 s at load and up to 178 s an entry with ray tracing on (Port upstream
// Weft fixes, pipeline-compile-stall-1126). Kept rolled, the same picture.
fn rolled(n: i32) -> i32 {
    return n + i32(min(scene.frame.y, 0.0));
}
fn rolled_u(n: u32) -> u32 {
    return n + u32(min(scene.frame.y, 0.0));
}
fn fantasy_opt(i: u32) -> f32 {
    return scene.options[i / 4u][i % 4u];
}

fn look_opt(i: u32, missing: f32) -> f32 {
    let v = scene.options[i / 4u][i % 4u];
    return select(v, missing, v == 0.0);
}

// A knob whose 0 is off (`look_fill`, `look_shade`, `look_saturation`, `look_canopy`,
// `look_leaf_sun`: settings freedom, Mac look test 12-02), read as it is once the options are there;
// before (a preview, a reload's first frame) 1, as made. `look_exposure` (slot 0) is never 0 once
// they are: its setting stops at 0.5.
fn look_knob(i: u32) -> f32 {
    if scene.options[0][0] == 0.0 {
        return 1.0;
    }
    return scene.options[i / 4u][i % 4u];
}

// ---- under the leaves ----

// How closed the forest's canopy is where the player is (`scene.canopy`, from the biome's air:
// `vitals::air::CANOPY`, 1 a rainforest's), times its knob.
fn canopy() -> f32 {
    return clamp(scene.canopy.x * look_knob(OPT_CANOPY), 0.0, 2.0);
}

// The light that comes down through leaves is green (they pass green and swallow red and blue):
// the sky's light on a forest floor, by how much of the sky the leaves cut (`sky_light` the sky
// light level, 0..1) and how closed the canopy is. Other cover (rock, a roof) cuts the sky too, but
// only in a forest is it leaves; the canopy number tells which.
const LEAF_LIGHT: vec3<f32> = vec3(0.6, 1.0, 0.5);

// The tint of that light on what stands under the leaves (`light_on`): neutral in the HDR world, as
// Bliss's (its sky light under a canopy is the sky's own colour, dimmed by the lightmap: crew notes
// bliss-leaves.md). Tinted, its birch trunks read green, sRGB 69 83 68 at noon against Bliss's
// 145 142 140, and the floor's grass a cyan-green, hue 98 against 91 (Trees' trb_s3_lk5: neutral
// 83 83 81 and 82). The fog's light through leaves keeps its green.
fn under_tint() -> vec3<f32> {
    return select(LEAF_LIGHT, vec3(1.0), scene.frame.x > 0.5);
}

fn under_leaves(sky_light: f32) -> f32 {
    // Not in deep cover (a cave in the forest): the leaves' light is from what the sky reaches.
    // Faint down to a sky light of about 0.05: from 0.35 the foot of a rainforest giant, between
    // its buttresses under its thick crown, went near black at noon (frame luma 0.03-0.06, the
    // world playtester's GIANT_F); a cave, with no sky light at all, stays dark.
    return min(canopy(), 1.0) * (1.0 - smoothstep(0.8, 1.0, sky_light)) * smoothstep(0.03, 0.3, sky_light);
}

// ---- the colors of the day ----

struct Palette {
    // The sky straight up and at the horizon.
    zenith: vec3<f32>,
    horizon: vec3<f32>,
    // The glow around the sun (or the moon).
    glow: vec3<f32>,
    // Direct light from the sun or the moon, and the light from the whole sky.
    sun: vec3<f32>,
    ambient: vec3<f32>,
}

fn key(z: vec3<f32>, h: vec3<f32>, g: vec3<f32>, s: vec3<f32>, a: vec3<f32>) -> Palette {
    return Palette(z, h, g, s, a);
}

fn blend(a: Palette, b: Palette, t: f32) -> Palette {
    return Palette(mix(a.zenith, b.zenith, t), mix(a.horizon, b.horizon, t), mix(a.glow, b.glow, t), mix(a.sun, b.sun, t), mix(a.ambient, b.ambient, t));
}

// The palette by how high the sun stands (`scene.sun.y`, about 0.82 at noon on the leaned path): day, golden hour,
// sunset, dusk and night, blended between.
// The palette, as the sky worked it out once this frame (`client::frame_look`: five texels, each a
// member), or worked out here without that (previews, a pack reload's first frame). Worked out
// here it was some 150 instructions in up to ten places of every pixel, and the Mac's world pass
// spilled registers (Tester's trace, 11-05).
// Read once per invocation and kept (`PAL`): each call read five texels of the frame's row again,
// and the far land's pixel calls it some ten times (the haze's two sky colours, the light, the
// water); on the Pixel 10 the world pass went 52.3 -> 45.0 ms at the vista, 42.0 -> 37.0 in the
// forest, the same values (Android port, 11-06).
// Worked out once in each entry point that reads it (`look_init`), not where it is
// first asked: a driver that inlines every call (PowerVR, NVIDIA) copied the whole of
// `palette_now` into each of `palette`'s call sites, 86 in the translucent world shader: 200 k of
// its 484 k expressions, and the Pixel 10's driver compiled it for 584 s, then gave up (12-03).
// The same values, once per invocation as before.
var<private> PAL: Palette;
// Whether the eye is under water (`in_water`), worked out once per invocation with the palette
// (mac-shaders, 12-05): asked in `haze_air` it brought down Apple's GPU compiler on the entity and
// model fragments (an M3 Max's MTLCompilerService died with SIGBUS in its LLVM backend; the
// pipelines failed with XPC_ERROR_CONNECTION_INTERRUPTED and mobs, items and models kept the plain
// look on every Mac). The same answer, read from here.
var<private> IN_WATER: bool;

// Initialize once before any path can read the palette or water state.
// shadercheck2 checks for palette calls before this top-level call.
fn look_init() {
    PAL = palette_now();
    IN_WATER = in_water();
    // dev (Remix rain): the sun dims under rain, where the lazy read did it before.
    if remix_rain_on() {
        PAL.sun *= mix(1.0, 0.0025, rain_amount());
    }
}

fn palette() -> Palette {
    return PAL;
}

fn palette_now() -> Palette {
    var p = palette_read();
    // Bliss's land light from the physical sky (`land_sun`, `land_ambient`, baked once a frame):
    // none of the fixes below, nor the chain's night share (`base:look_chain_night`, made for the
    // per-hour colours): Bliss has no such cut, and with it the sky colours the clouds and the haze
    // read fell to 8 % at night, a dark navy against Bliss's blue night air (g2 lighthouse, n1/n2).
    // No global lightning flash: Bliss lights no land by its bolts (gap table extras, 11-26).
    if land_from_sky() {
        return p;
    }
    // The sky's light test (`base:look_sky_light`): its light in the shade scaled, the sun's kept.
    // In the HDR world 0.45 of it as made in the morning (0.55 under a forest's canopy), 0.65 with
    // the sun high (the gap sheets:
    // our shade never went dark against Bliss's, the near forest at 08:00 luma 93 against 58; at
    // noon the greens then read dark, 41 against 50; agreed with Shader, 11-05, so today's approved
    // look keeps its keys).
    let k = fantasy_opt(OPT_SKY_LIGHT);
    let hdr_scale = mix(mix(0.45, 0.55, min(canopy(), 1.0)), 0.65, smoothstep(0.5, 0.85, scene.sun.y));
    p.ambient *= select(1.0, k, k > 0.0) * select(1.0, hdr_scale, scene.frame.x > 0.5);
    // A lightning flash isn't the sky's light in the shade: in the HDR world it comes back after
    // that scaling, and twice as strong (the HDR world has the range for a real flash): scaled
    // with it, a storm's flashes lifted the land by 2 where they had lifted it by 46 (PC st2_e
    // against st_e, 11-05).
    if scene.frame.x > 0.5 {
        let night = smoothstep(-0.05, -0.25, scene.sun.y);
        p.ambient += vec3(0.5, 0.55, 0.7) * lightning_flash() * mix(1.0, 0.5, night) * (2.0 - hdr_scale);
    }
    // And its sunlight a little warmer with the sun high (the warmth on Bliss's noon land is its
    // sun's, the sky and the far haze staying blue: our whole-picture white balance had greyed the
    // noon sky, saturation 19 against 31).
    // In the HDR world the sunlight's colour as Bliss makes it: a blackbody's (Ronald's Bliss runs
    // its sun at 4300 K) through the air along the sun's path, at the palette's brightness. Bliss's
    // lit canopy tops read yellow (hue 52 at 08:00, 62 at noon), ours green (79, 100) under a
    // near-white sun (Trees' measures, 11-06). (It replaces the small warming with the sun high.)
    if scene.frame.x > 0.5 && scene.sun.y > -0.05 {
        var hue = sun_white(sun_kelvin_linear() * sky_transmittance(scene.sun.y));
        hue = select(hue, vec3(luma(hue)), remix_sun() > 0.5);
        let day = smoothstep(-0.05, 0.05, scene.sun.y);
        p.sun = mix(p.sun, hue * (luma(p.sun) / max(luma(hue), 1e-4)), day);
    }
    // The sky's light in the upper sky's hue (`base:look_sky_hue`): our fill, a pale near-white blue
    // (white tops lit by the sky alone 192 195 204 where Bliss's are 163 186 210), diluted the
    // 4300 K sun on leaf tops and kept them green (the debug view, lsA_d2 against Bliss's
    // debug_INDIRECT, 11-22). By day only; its brightness kept.
    let sky_hue = clamp(fantasy_opt(OPT_SKY_HUE), 0.0, 1.0);
    if scene.frame.x > 0.5 && sky_hue > 0.0 {
        let day_h = smoothstep(0.0, 0.12, scene.sun.y);
        let upper = p.zenith * 0.65 + p.horizon * 0.35;
        let hue = upper * (luma(p.ambient) / max(luma(upper), 1e-4));
        p.ambient = mix(p.ambient, hue, day_h * sky_hue);
    }
    // In the HDR world the twilight's light grows as the sun nears the horizon, as real twilight's
    // does (about tenfold over its last few degrees): the dusk key held one level from 8 degrees
    // under to 1, so 05:00 was as dark as 04:00 (land sRGB 25 24 30 where Bliss's is 32 70 125,
    // its 04:00 dark; Mist's m11 sheet, 11-06). Dimmer at the night's end, brighter at the sun's.
    if scene.frame.x > 0.5 {
        // Mornings only: the evening's twilight has its own lift (the palette's evening light and
        // the post's), and this on top took the 19:00 land to a bright teal-green (PC shprA).
        let morning = smoothstep(-0.05, 0.05, scene.sun.x);
        let twilight = smoothstep(-0.3, -0.14, scene.sun.y) * (1.0 - smoothstep(-0.02, 0.06, scene.sun.y)) * morning;
        p.ambient *= mix(1.0, mix(0.7, TWILIGHT_RISE, smoothstep(-0.16, -0.02, scene.sun.y)), twilight);
    }
    // The evening's blue hour (`OPT_TWILIGHT`): from the sun 7° up to 10° under, fading out by 17°
    // under; the sky's own colour pushed to a deep blue (its brightness kept), and the light in the
    // shade that blue sky's, at the setting's strength.
    let blue_k = max(fantasy_opt(OPT_TWILIGHT), 0.0);
    if blue_k > 0.0 {
        let evening = 1.0 - smoothstep(-0.05, 0.05, scene.sun.x);
        // To about 24° under (20:30 on our clock): Bliss's 20:00, the sun 16° under, is still a deep
        // navy (sky 0 3 113, land 0 0 21), where ours had gone grey night (it ended at 17° under).
        let tw = twilight_window() * (1.0 - smoothstep(0.02, 0.12, scene.sun.y)) * evening * (1.0 - rain_amount());
        let deep = vec3(0.08, 0.3, 1.0);
        // Nearly all of it (Bliss's 20:00 sky is a pure navy, 0 4 114; at seven tenths ours kept a
        // grey in it, 36 56 106, lsY_tw).
        p.zenith = mix(p.zenith, deep * (luma(p.zenith) / luma(deep)), tw * 0.95);
        p.horizon = mix(p.horizon, mix(p.horizon, deep * (luma(p.horizon) / luma(deep)), 0.8), tw);
        let sky = p.zenith * 0.65 + p.horizon * 0.35;
        // The land lit by it only once the sun is down: from 4° up it turned the 18:30 land a
        // bright green (lsO_tw2: 125 136 88 at 4, where Bliss's is already dim, 35 36 69).
        let down = 1.0 - smoothstep(-0.04, 0.0, scene.sun.y);
        p.ambient = mix(p.ambient, sky * blue_k, tw * down);
        // The evening sun dims over its last 10° (the long path through the air): Bliss's 18:30
        // land, the sun 4° up, is already dim and blue-lit, 35 36 69, where ours stood in its full
        // light, 69 61 44 (lsS_mix after f3cfb0f84). At 4° up about two fifths, none off by 10°.
        // (From 2° under, two fifths at 18:30 took the land only 70 62 48 -> 66 60 60, lsY_tw: now a
        // quarter.)
        let keep = clamp(fantasy_opt(OPT_LOW_SUN_KEEP), 0.0, 1.0);
        p.sun *= mix(1.0, mix(smoothstep(0.0, 0.2, scene.sun.y), 1.0, keep), evening * (1.0 - rain_amount()));
    }
    // The evening's shade darker with the sun low (`OPT_EVENING_SHADE`): from 12° up to the horizon,
    // gone again by 2° under, where the blue hour's sky lights it.
    let shade_k = fantasy_opt(OPT_EVENING_SHADE);
    if scene.frame.x > 0.5 && shade_k >= 0.0 {
        let evening = 1.0 - smoothstep(-0.05, 0.05, scene.sun.x);
        let low = (1.0 - smoothstep(0.1, 0.22, scene.sun.y)) * smoothstep(-0.04, 0.02, scene.sun.y);
        p.ambient *= mix(1.0, shade_k, low * evening * (1.0 - rain_amount()));
    }
    if bliss_chain() {
        // The sky's light by day half its blue: Bliss's is the sky's average with its clouds (grey-
        // white) in it, and its shade reads a neutral grey where ours stood cold blue-grey (cave rows).
        let day = smoothstep(-0.02, 0.1, scene.sun.y);
        p.ambient = mix(p.ambient, vec3(luma(p.ambient)) * vec3(1.0, 0.98, 0.96), CHAIN_AMBIENT_GREY * day);
        // Under rain the light a warm grey, the sky's blue and the sun's colour gone under the deck:
        // Bliss's rain vista land 90 90 78, ours a blue 54 87 109 (lkmxJ1).
        let wet = rain_amount() * 0.8;
        p.ambient = mix(p.ambient, vec3(luma(p.ambient)) * vec3(1.0, 0.99, 0.9), wet);
        p.sun = mix(p.sun, vec3(luma(p.sun)) * vec3(1.0, 0.99, 0.9), wet);
        let night = smoothstep(-0.04, -0.2, scene.sun.y);
        let k = mix(1.0, clamp(fantasy_opt(OPT_CHAIN_NIGHT), 0.0, 1.0), night);
        p.ambient *= k;
        p.sun *= k;
        p.zenith *= k;
        p.horizon *= k;
        p.glow *= k;
    }
    return p;
}

// How much brighter the twilight's sky light is just before the sun is up than as the dusk key made it.
const TWILIGHT_RISE: f32 = 2.6;

// A 4300 K blackbody in linear light, red 1 (Bliss's `blackbody` at Ronald's Sun_temp, computed in
// the crew's bliss-source notes: linear 1.0 0.668 0.426).
fn sun_kelvin_linear() -> vec3<f32> {
    // `base:look_remix_sun` 2: white at the blackbody's brightness (luma 0.7208).
    if remix_sun() > 1.5 && remix_sun() < 2.5 {
        return vec3(0.7208);
    }
    return vec3(1.0, 0.668, 0.426);
}

// What of the sun's light gets through the air to the ground with the sun `e` (sin of its height)
// up: Rayleigh's scattering by wavelength and a little grey Mie, over the air mass along the path
// (Kasten and Young's), from Bliss's own coefficients (Rayleigh 5.8e-6, 1.35e-5, 3.31e-5 per metre
// over an 8 km scale height; Mie 3e-6 over 1.2 km). About 0.94 0.87 0.72 at noon (55 degrees up).
fn sky_transmittance(e: f32) -> vec3<f32> {
    let h = degrees(asin(clamp(e, 0.0, 1.0)));
    let air = 1.0 / (sin(radians(h)) + 0.50572 * pow(h + 6.07995, -1.6364));
    let depth = vec3(0.0464, 0.108, 0.265) + vec3(0.0036);
    return exp(-depth * air);
}

fn palette_read() -> Palette {
    if scene.frame_look.x > 0.5 {
        let t = textures[u32(scene.frame_look.x) - 1u];
        return Palette(
            textureLoad(t, vec2(0, 0), 0).rgb,
            textureLoad(t, vec2(1, 0), 0).rgb,
            textureLoad(t, vec2(2, 0), 0).rgb,
            textureLoad(t, vec2(3, 0), 0).rgb,
            textureLoad(t, vec2(4, 0), 0).rgb,
        );
    }
    return palette_made();
}

fn palette_made() -> Palette {
    let e = scene.sun.y;
    // Day, after Bliss's own colours (reports in the crew notes, bliss-source.md): a muted blue
    // overhead, about sRGB 50 92 148 (it was 6 139 237), going to a light grey-blue at the horizon
    // (155 178 202), as Bliss's default sky; not a saturated #4A90E2 blue, and not the grey-beige
    // of Bliss with Ronald's 4300 K sun, which read overcast and olive here (Tester 2). Values for
    // the day's exposure of 2.2 (`exposure`). A warm sun; the sky's light in the shade about a
    // quarter of the sun's (it was a third; Bliss's is a sixth, which our curve's toe crushes to
    // near black), still blue, so sun and shade part and the land stops looking flat. Then half as
    // bright again (Colour 6): shade under leaves and on walls still read near black by day (Art's
    // regraded tiles, the sun/shade test's walls at sRGB 33 35 45).
    // (Colour 8, reports/Daytime look targets.md: values for the day's Lottes curve at exposure 1.3.
    // A sky a little brighter than before, about sRGB 118 157 196 overhead and 169 188 205 at the
    // horizon; a 6300 K sun (1.0 0.91 0.81, Bliss's); a neutral-cool fill, blue 1.4x red, which
    // `light_on` gives a direction.)
    // The sun's warmth (-1 whiter, +1 toward a 4300 K orange) and the fill's coolness (-1 neutral,
    // +1 bluer) from the knobs, each kept about as bright.
    let warmth = look_opt(OPT_SUN_WARMTH, 0.0);
    let sun_hue = select(mix(vec3(1.0, 0.91, 0.81), vec3(1.0, 0.97, 0.94), -warmth), mix(vec3(1.0, 0.91, 0.81), vec3(1.0, 0.74, 0.52), warmth), warmth >= 0.0);
    let cool = look_opt(OPT_FILL_COOL, 0.0);
    let fill_hue = select(mix(vec3(0.85, 0.95, 1.2), vec3(1.0, 1.0, 1.0), -cool), mix(vec3(0.85, 0.95, 1.2), vec3(0.7, 0.92, 1.45), cool), cool >= 0.0);
    let day = key(vec3(0.137, 0.289, 0.612), vec3(0.378, 0.538, 0.797), vec3(1.0, 0.92, 0.78), sun_hue * 1.92 * look_opt(OPT_SUN, 1.0), fill_hue * 0.3 * look_knob(OPT_FILL));
    // Golden hour is orange, not white: a warm horizon, an orange glow and sun.
    // Golder sunrises and sunsets with the sun just up (0-12°): horizons and glow toward gold-yellow,
    // less red-violet (the Look session's Bliss checkpoint, 11-05: ours read pink-lavender at
    // 05:00-07:00 where Bliss's are gold). The pinks and violets stay for the dusk, under the horizon.
    // (Before: golden horizon 0.92 0.62 0.42, glow 1.0 0.58 0.26; sunset horizon 1.05 0.46 0.34,
    // glow 1.0 0.50 0.26, ambient 0.27 0.22 0.36.)
    // (A first pass, sunset horizon 1.05 0.58 0.30, hardly showed on the forest vista: PC shv_gold.)
    let golden = key(vec3(0.11, 0.25, 0.78), vec3(1.0, 0.78, 0.38), vec3(1.0, 0.70, 0.24), vec3(1.55, 0.88, 0.36), vec3(0.26, 0.25, 0.30));
    let sunset = key(vec3(0.08, 0.10, 0.38), vec3(1.08, 0.66, 0.26), vec3(1.0, 0.64, 0.20), vec3(1.50, 0.82, 0.34), vec3(0.30, 0.25, 0.27));
    // The blue hour deep blue, as Bliss's (its land at 05:00 warmth -88, ours violet, about 0: the
    // MC comparison's spring 8 sheets, 11-05), a pink band left low on the horizon.
    // (Before: zenith 0.045 0.05 0.16, horizon 0.30 0.15 0.27, ambient 0.10 0.09 0.17.)
    // (v4: the shade light a deeper, more saturated blue, 0.03 0.07 0.25: at 0.05 0.08 0.20 the land
    // read grey-violet, saturation 81-102 against Bliss's 189-254, Look's measures.)
    let dusk = key(vec3(0.02, 0.05, 0.20), vec3(0.22, 0.15, 0.30), vec3(0.45, 0.20, 0.25), vec3(0.0, 0.0, 0.0), vec3(0.03, 0.07, 0.25));
    // Night is dark and blue, a little lighter than vanilla's, so lanterns carry the scene.
    // Night is dark and blue, so firelight's orange stands out against it. (A blue-teal shade, as
    // Valheim's, mixed with the orange of a fire into olive on the ground: Tester 2's campfire.)
    // (Its horizon a little lighter, so ridges stand against it: 0.025 0.035 0.070 before.)
    let night = key(vec3(0.006, 0.010, 0.030), vec3(0.032, 0.044, 0.085), vec3(0.10, 0.13, 0.22), vec3(0.17, 0.21, 0.30) * look_opt(OPT_NIGHT_MOON, 1.0), vec3(0.012, 0.017, 0.030) * look_opt(OPT_NIGHT_LIGHT, 1.0));
    // The morning and the late afternoon between: a gold sun and a warm, cream horizon, the shade
    // still blue, so the day runs gold, warm, clear at noon, warm, gold. Golden hour ended 16° up
    // (sun.y 0.28), and on the leaned path of a long summer day the sun is over that from 05:00 to
    // 19:00: those hours all looked alike (Tester 2's hours sheet, 11-05). Now gold to about 20° up,
    // warm to about 51°, clear above that (about 08:00 to 16:00 in summer).
    // (Its warmth on the land, a gold sun, the horizon still a light blue: with a cream horizon,
    // 0.62 0.58 0.56, and a paler gold sun, 05:00 and 19:00 went a pale cream haze and 06:00-07:00
    // barely changed, PC run sh3.)
    // (Variant B: a deeper gold sun, the horizon and the shade a little warm too.)
    let warm = key(vec3(0.13, 0.27, 0.66), vec3(0.54, 0.53, 0.62), vec3(1.0, 0.68, 0.38), vec3(1.0, 0.68, 0.38) * 2.0 * look_opt(OPT_SUN, 1.0), mix(fill_hue, vec3(1.0, 0.9, 0.85), 0.25) * 0.3 * look_knob(OPT_FILL));
    var p: Palette;
    if e > 0.4 {
        // A gentle warmth through mid-morning and mid-afternoon, clear only about noon (the MC
        // comparison's spring 8 sheets, 11-05: Bliss's land stays warmer than its noon to 10:00,
        // ours was full day by 10:00). On the equinox's leaned path sun.y is 0.55 at 08:00, 0.76 at
        // 10:00, 0.82 at noon: a little warm left at 10:00 and 14:00, none at noon.
        // (It was smoothstep(0.4, 0.78): all day from about 09:30.)
        p = blend(warm, day, smoothstep(0.4, 0.86, e));
        // And the sun itself a little warmer still until near noon (variant B: the blend alone
        // moved the land's warmth by under 0.01, PC run wh_aft): blue about 10% down at 10:00 and
        // 14:00 on the equinox, none at noon.
        let morning = 1.0 - smoothstep(0.6, 0.86, e);
        p.sun *= mix(vec3(1.0), vec3(1.0, 0.88, 0.72), morning);
    } else if e > 0.08 {
        p = blend(golden, warm, smoothstep(0.08, 0.34, min(e, 0.34)));
    } else if e > 0.01 {
        p = blend(sunset, golden, smoothstep(0.01, 0.08, e));
    } else if e > -0.14 {
        // The blue hour before sunrise and after sunset: the land in dusk's deep blue until the sun
        // is about at the horizon, the sky's horizon band and glow going gold a little earlier, as
        // the sun nears it (the MC comparison's spring 8 sheets and the Look session's measures,
        // 11-06: Bliss lets warm light onto the land only once the sun is up, its land at -3° warmth
        // -88; ours at 05:00 was sunrise-gold, +68).
        // (It was one blend over -0.14..-0.02, then -0.08..-0.02, then -0.05..-0.02: v1-v3.)
        p = blend(dusk, sunset, smoothstep(-0.02, 0.01, e));
        let band = blend(dusk, sunset, smoothstep(-0.08, -0.01, e));
        p.horizon = band.horizon;
        p.glow = band.glow;
    } else {
        p = blend(night, dusk, smoothstep(-0.3, -0.14, e));
    }
    // In the HDR world an evening sun still up (about 3-20 degrees) leaves the sky blue, as Bliss's
    // 18:00 (warmth -30), not the golden key's gold horizon, which ours stood in (+49 over the
    // horizon, +37 with the cream clouds; the 18:00 sun is 10-11 degrees up, as Minecraft's). Mornings
    // keep their gold (the dawn pick), the sunset itself its colours (under about 3 degrees). The sky's
    // own colours only, at their brightness: the sun and the land's light stay golden.
    if scene.frame.x > 0.5 {
        let evening = smoothstep(0.05, -0.05, scene.sun.x) * smoothstep(0.03, 0.1, e) * (1.0 - smoothstep(0.3, 0.42, e));
        if evening > 0.0 {
            let sky_blue = vec3(0.72, 0.86, 1.1);
            let hz = sky_blue * (luma(p.horizon) / luma(sky_blue));
            p.horizon = mix(p.horizon, hz, evening * 0.7);
            let zn = vec3(0.30, 0.48, 1.0) * (luma(p.zenith) / luma(vec3(0.30, 0.48, 1.0)));
            p.zenith = mix(p.zenith, zn, evening * 0.6);
        }
        // And the evening's twilight, the sun from about 2 degrees up to 8 under: Bliss's sky stays
        // blue (19:00 warmth -35) and its land a lit blue-grey (luma 86, 75 87 103), where ours went a
        // pink-lavender sky over near-black land (46) in the dusk key; at the same sun depth in the
        // morning Bliss's land is a dark deep blue (55, -85), which the blue hour keeps (PC sheb4
        // against Bliss's vista, 11-06; our 19:00 sun 2.9 degrees down, Minecraft's 3.5).
        let twilight = smoothstep(0.05, -0.05, scene.sun.x) * smoothstep(-0.16, -0.08, e) * (1.0 - smoothstep(0.0, 0.04, e));
        if twilight > 0.0 {
            let hb = vec3(0.75, 0.95, 1.3);
            p.horizon = mix(p.horizon, hb * (luma(p.horizon) / luma(hb)), twilight * 0.8);
            let zb = vec3(0.32, 0.5, 1.0);
            p.zenith = mix(p.zenith, zb * (luma(p.zenith) / luma(zb)), twilight * 0.7);
            // (0.42 0.52 0.72, about three times: at 0.15 0.19 0.27 the 19:00 land came only from 46 to
            // 51 in its colour, Bliss's 86; PC shtw1.)
            p.ambient = mix(p.ambient, vec3(0.42, 0.52, 0.72), twilight * 0.8);
        }
    }
    // A new moon's night is darker than a full moon's.
    // The night follows the moon (Ronald, 11-04: "if the moon is light, then it can be lighter, and
    // if there's no moon, it should be darker"): under a full moon high up a dim cool light to
    // walk by, darker as it sets or wanes, near black with no moon up (a torch needed).
    // (Full and high 3x the night's sky light, new or down a quarter: at 1.8x a full moon's night
    // measured only a little brighter than a new moon's, luma 0.115 against 0.100.)
    // (Night 4, Ronald "a bit lighter": a full moon high 6x, so shapes read and you can walk by it,
    // grass about luma 77 in the grade model; a new moon still a quarter, near black, a torch needed.
    // Its light less blue than it was, 0.17 0.21 0.30: blue 3.4x red turned stone a saturated blue.)
    // (Moonlit nights, Ronald's pick of 11-05: with no moon up, a quarter left the land pure black
    // under the stars from 22:00 to 02:00 at the vista, the night curve's toe swallowing it. 1.6:
    // the land's shapes, the water and the ridges against the sky faintly there, still far darker
    // than a full moon's night, with its direct light, and a torch still needed. (At 2.5 the land
    // read as moonlit, mean luma 26 against 9, the clouds glowing: PC run sh5.)
    p.ambient *= mix(1.0, mix(1.6, 6.0, scene.moon.w), smoothstep(-0.14, -0.3, e));
    // Overcast: grey and dim, and the sun no more than a brighter part of the sky. A thunderstorm
    // darker again, its sky a moody slate (Bliss's rain: the land darker but in its colours, the
    // sky dark blue-grey). With the sky's light 0.4 of the sun's the land went a bright flat grey
    // (Ronald, 11-05: "looks very grey weird").
    let r = rain_amount();
    let storm = scene.weather.w;
    let grey = vec3(luma(p.horizon)) * vec3(0.9, 0.94, 1.0);
    p.zenith = mix(p.zenith, grey * (0.72 - 0.32 * storm), r * 0.85);
    p.horizon = mix(p.horizon, grey * (1.0 - 0.45 * storm), r * 0.85);
    p.glow = p.glow * (1.0 - r * 0.8);
    // (A little dimmer, a storm more so, with more of it from above in `light_on`: lit evenly from
    // all round, rain's land read flat; Tester 2's weather sheet, 11-05.)
    p.ambient = mix(p.ambient, vec3(luma(p.ambient + p.sun * 0.2)) * vec3(0.93, 0.97, 1.02) * (1.0 - 0.42 * storm), r * 0.85);
    p.sun = p.sun * (1.0 - r * 0.9);
    // At night rain and its clouds darken the sky's light too (by day overcast only greys it).
    p.ambient *= mix(1.0, 1.0 - 0.6 * r, smoothstep(-0.14, -0.3, e));
    // A lightning flash lights the land and the sky, a cold white, for its strokes.
    let flash = lightning_flash();
    // At night half as much: at the day's strength a near strike lit the night's land brighter than
    // a storm's noon (PC run sh2_thunder_burst, frame luma 119 against 112).
    p.ambient += vec3(0.5, 0.55, 0.7) * flash * mix(1.0, 0.5, smoothstep(-0.05, -0.25, e));
    p.zenith += vec3(0.22, 0.24, 0.32) * flash;
    p.horizon += vec3(0.3, 0.32, 0.42) * flash;
    // A storybook hour (round 17, rec. 2; `base:look_storybook`, 0 to 1): at golden hour and blue
    // hour the shade goes lavender (Solas's 205 184 236) while the sun stays orange, the blue
    // hour's zenith violet; at night the moon's light silver-blue (a 15000 K blackbody, Bliss's),
    // not muddy green. Clear skies only: rain keeps its greys.
    let tale = clamp(fantasy_opt(OPT_STORYBOOK), 0.0, 1.0) * (1.0 - r);
    if tale > 0.0 {
        // Blue hour: the sun just under the horizon, to about 14° below (it fell short of the
        // 18:57 check at -0.2..-0.08).
        let blue_hour = smoothstep(0.04, -0.02, e) * smoothstep(-0.32, -0.16, e);
        // (`golden()` by hand: `palette` has a local of that name.)
        let gold_hour = (1.0 - smoothstep(0.08, 0.35, e)) * smoothstep(-0.06, 0.03, e);
        let hour = max(gold_hour, blue_hour);
        // At 0.92 0.82 1.18 the lavender hardly showed at a sheet's size (the storybook check, 11-05).
        p.ambient = mix(p.ambient, vec3(luma(p.ambient)) * vec3(0.95, 0.72, 1.4) * 1.15, tale * hour * 0.9);
        p.horizon = mix(p.horizon, vec3(luma(p.horizon)) * vec3(1.08, 0.8, 1.15), tale * hour * 0.45);
        p.zenith = mix(p.zenith, vec3(luma(p.zenith)) * vec3(0.8, 0.55, 1.6), tale * blue_hour * 0.8);
        let moonlit = smoothstep(-0.14, -0.3, e);
        p.sun = mix(p.sun, vec3(luma(p.sun)) * vec3(0.78, 0.9, 1.16), tale * moonlit);
        p.ambient = mix(p.ambient, vec3(luma(p.ambient)) * vec3(0.82, 0.92, 1.12), tale * moonlit * 0.6);
    }
    return p;
}

// How much of golden hour and sunset there is: 0 by day and at night, 1 with the sun just above the
// horizon. The grade warms with it, and the glowing sky lights the ground.
fn golden() -> f32 {
    let e = scene.sun.y;
    // To about 26° up (it was 20°): the golden hours run longer at both ends.
    return (1.0 - smoothstep(0.1, 0.55, e)) * smoothstep(-0.06, 0.03, e);
}

// The moon's light by its phase: 1 full, 0 new (`scene.eye.w`, the engine's).
fn moon_light() -> f32 {
    return clamp(scene.eye.w, 0.0, 1.0);
}

// The moon's light for the land and the air (Bliss's moon, method only; gap table #8, 11-26): from
// straight opposite the sun (the engine casts the night's shadows from there too, `pack.cfg`
// `moon_opposite_sun`), and with the land lit from the sky every night by its phase alone,
// |4 - phase| / 4 (linear: a quarter moon 0.5, phase 1 0.75; ours is 0.5 + 0.5 cos(phase x 45°)).
// Ours dimmed it by our lagging moon's height, so a night whose moon was low or down had almost no
// light and a black sky; off the Bliss path it still does (`scene.moon.w`). The disc and its glow
// stay where our moon stands.
fn moon_strength() -> f32 {
    if land_from_sky() {
        return 1.0 - acos(clamp(2.0 * moon_light() - 1.0, -1.0, 1.0)) / 3.14159265;
    }
    return scene.moon.w;
}
fn moon_light_dir() -> vec3<f32> {
    return -normalize(scene.sun.xyz);
}

// Where direct light comes from: the sun while it is up, then the moon opposite it.
fn light_dir() -> vec3<f32> {
    // At night from straight opposite the sun (`moon_light_dir`, where the engine's night shadows
    // come from with this pack). With the land lit from the sky, Bliss's handover at the horizon.
    let edge = select(-0.06, 0.0, land_from_sky());
    return select(moon_light_dir(), scene.sun.xyz, scene.sun.y > edge);
}
// `light_dir` in the sun's shadow passes, which have no frame look (`sky_phys_live`): there the
// handover stays at -0.06 as before the switches were baked (`BAKED`).
fn shadow_light_dir() -> vec3<f32> {
    let edge = select(-0.06, 0.0, sky_phys_live() && bliss_chain());
    return select(moon_light_dir(), scene.sun.xyz, scene.sun.y > edge);
}

// How much of the palette's direct light there is: it fades out as the sun sets and the moon comes
// up a little after.
// ---- sky events (`scene.sky_event`: a blood moon, meteors, a fireball, an aurora storm) ----
// Round 17, rec. 6, with gameplay (Ronald, "Gameplay too"): the base mod's schedule says when
// (`vitals::events`), the pack draws them; none when `base:fx_sky_events` is off (nothing is sent).

// How strong the sky event of `kind` (`weft_abi::sky_event`) is now, 0 when another or none.
fn sky_event(kind: f32) -> f32 {
    return select(0.0, clamp(scene.sky_event.y, 0.0, 1.0), abs(scene.sky_event.x - kind) < 0.5);
}

// The blood moon, 0..1: under 0.5 its copper dusk, 1 totality.
fn blood_moon() -> f32 {
    return sky_event(1.0);
}

// The moon's colour on a blood moon night: copper as it reddens, a deep red in totality.
fn blood_tint() -> vec3<f32> {
    let b = blood_moon();
    return mix(vec3(1.0), mix(vec3(1.0, 0.45, 0.2), vec3(0.75, 0.06, 0.02), smoothstep(0.5, 1.0, b)), smoothstep(0.0, 0.35, b));
}

// How far over the blocky clouds' height the soft layer's underside stands (blocks), less as rain
// comes (a storm's deck hangs low): cumulus three hundred blocks across at the blocky clouds'
// height, 150 blocks over a forest floor, filled every gap in the canopy with one flat grey base,
// looking up from under the trees (Tester 2's looks4, 11-05); higher, they stand in the sky as
// clouds with blue between them, as Bliss's do.
const SOFT_LIFT: f32 = 220.0;
// How far a look into the soft clouds is followed (blocks): beyond, they fade into the sky. Their
// depth is held there, so what stands at this distance is cloud, never land (`sky_or_cloud`).
const SOFT_REACH: f32 = 4000.0;

// The strongest visible discharge. Use the simulation's world endpoints,
// envelope and ground flag. Thunder already travels from the same channel
// via Soundscape. A dry observer can see a storm over another valley.
fn lightning_flash() -> f32 {
    let strike = scene.lightning_start[0];
    return strike.w / (1.0 + dot(strike.xyz, strike.xyz) / (950.0 * 950.0));
}

fn lightning_glow_at(rel: vec3<f32>) -> vec3<f32> {
    let end = scene.lightning_end[0];
    if scene.frame.x < 0.5 || end.w < 0.5 || scene.lightning_start[0].w <= 0.0 {
        return vec3(0.0);
    }
    let d = rel - end.xyz;
    // The diffuse pool belongs to the impact site. Long paths through
    // rain attenuate it further, otherwise a strike across the valley
    // can illuminate nearby sand as if it were under the channel.
    let distance2 = dot(d, d);
    let pool = 1.0 / (1.0 + distance2 / (180.0 * 180.0));
    let transmission = 1.0 / (1.0 + distance2 * rain_amount() / (370.0 * 370.0));
    return vec3(0.75, 0.8, 1.0) * scene.lightning_start[0].w * (3.0 * pool * transmission);
}

// Project the segment onto the ray, clipped by opaque terrain. Keep the
// forks stable as the observer flies past. Cloud-only strikes light the deck.
fn lightning_bolt_over(dir: vec3<f32>, dist: f32) -> vec3<f32> {
    let start = scene.lightning_start[0];
    let end = scene.lightning_end[0];
    if start.w <= 0.0 || end.w < 0.5 {
        return vec3(0.0);
    }
    let axis = start.xyz - end.xyz;
    let side = axis - dir * dot(dir, axis);
    let u = clamp(-dot(end.xyz, side) / max(dot(side, side), 1e-5), 0.0, 1.0);
    let point = end.xyz + u * axis;
    let t = dot(point, dir);
    if t < 1.0 || t > dist {
        return vec3(0.0);
    }
    let edge = length(point - dir * t);
    let scale = min(length(axis), 350.0);
    if edge > 0.13 * scale + 0.018 * t {
        return vec3(0.0);
    }
    let r = scene.lightning.y;
    let normal = normalize(cross(axis, dir) + vec3(1e-6));
    let wander = (noise3(vec3(u * 5.0, r * 97.0, 1.0)) - 0.5) * 0.07
        + (noise3(vec3(u * 19.0, r * 53.0, 2.0)) - 0.5) * 0.02;
    let dx = dot(point, normal) - wander * scale * sin(u * 3.141593);
    let branch = 1.0 - smoothstep(0.1, 0.16, abs(u - 0.53));
    let dx2 = dx - (0.68 - u) * 0.2 * scale;
    let width = max(0.24, 0.0011 * t);
    let core = exp(-dx * dx / (width * width)) + 0.5 * branch * exp(-dx2 * dx2 / (width * width));
    let glow = exp(-abs(dx) / (width * 8.0)) * 0.35;
    let fade = smoothstep(0.0, 0.02, u) * (1.0 - smoothstep(0.92, 1.0, u));
    return vec3(0.82, 0.86, 1.0) * (core * 9.0 + glow) * lightning_flash() * fade;
}

fn lightning_bolt(dir: vec3<f32>) -> vec3<f32> {
    return lightning_bolt_over(dir, 5000.0);
}

fn lightning_in_clouds(dir: vec3<f32>) -> vec3<f32> {
    let start = scene.lightning_start[0];
    if start.w <= 0.0 {
        return vec3(0.0);
    }
    let toward = max(dot(dir, normalize(start.xyz + vec3(1e-5))), 0.0);
    return vec3(0.62, 0.66, 0.85) * lightning_flash() * (0.06 + 1.8 * pow(toward, 18.0));
}

fn light_strength() -> f32 {
    // With the land lit from the sky the light's colour carries its fades and the moon's phase
    // (`land_sun`).
    if land_from_sky() {
        return 1.0;
    }
    let e = scene.sun.y;
    // At night the moon's light: its phase times how high it stands (`scene.moon.w`), none when it
    // is down or new.
    // In a blood moon's totality the night is as dark as a new moon's (round 17's design).
    let moon = scene.moon.w * mix(1.0, 0.12, smoothstep(0.5, 1.0, blood_moon()));
    return select(smoothstep(0.06, 0.2, -e) * moon, smoothstep(-0.04, 0.05, e), e > -0.06);
}

// ---- the sky ----

fn sun_glow(dir: vec3<f32>, p: Palette) -> vec3<f32> {
    let mu = max(dot(dir, scene.sun.xyz), 0.0);
    let horizon = 1.0 - clamp(dir.y, 0.0, 1.0);
    // Less of the wide glow in golden hour, so the sky round a low sun stays orange instead of
    // washing out to white.
    let wide = pow(mu, 5.0) * (0.2 + 0.28 * horizon) * (1.0 - 0.35 * golden());
    let near = pow(mu, 60.0) * 0.75;
    return p.glow * (wide + near);
}

// The sky in `dir` (unit, world): horizon to zenith, the warm side toward the sun at sunset and the
// purple opposite, the glow round the sun, a faint one round the moon.
// Bliss's sun (`OPT_SUN_DISC`) on a low morning sun, clear: 0 to 1.
fn bliss_low_sun() -> f32 {
    return clamp(fantasy_opt(OPT_SUN_DISC), 0.0, 1.0) * (1.0 - dawn_sky()) * (1.0 - rain_amount())
        * smoothstep(-0.05, 0.05, scene.sun.x) * (1.0 - smoothstep(0.25, 0.45, scene.sun.y))
        * smoothstep(-0.03, 0.02, scene.sun.y);
}
// 1 while the sky is read to be seen (the sky itself, the clouds' handover to it, water's mirror), 0
// (as left) where it lights or hazes the land (the path tracer's skylight, the haze): Bliss's low
// morning sky's colours (`SKY_AWAY`, the peach and cream round the sun) only where the sky is seen.
// Lighting the land, its lavender and blue turned the shaded crowns blue-grey, the 06 vista's land
// saturation 0.47 to 0.36 against Bliss's 0.48, whose shade stays a warm brown-olive (lv14-15).
var<private> sky_seen: f32 = 0.0;
fn sky_color(dir: vec3<f32>) -> vec3<f32> {
    if sky_phys_on() {
        // The night's floor, the moon's glow and the rain's sky are all in the march now (Bliss's).
        let c = sky_phys(dir);
        return max(c, vec3(0.0));
    }
    let p = palette();
    let h = clamp(dir.y, 0.0, 1.0);
    let bliss_sun = bliss_low_sun();
    let seen = bliss_sun * sky_seen;
    // Where the lobe stands in for our layers round the sun: those go, all of them.
    // (Its value past 0 also scales the lobe's strength, for tuning: 1 as made.)
    let lobe_amt = max(fantasy_opt(OPT_SKY_LOBE), 0.0);
    // Mornings and evenings alike (the evening's low sun kept the old layers' seam, lklobe1 s18:
    // cream to blue some 25° out, as the morning's was).
    let low_both = clamp(fantasy_opt(OPT_SUN_DISC), 0.0, 1.0) * (1.0 - dawn_sky()) * (1.0 - rain_amount())
        * (1.0 - smoothstep(0.25, 0.45, scene.sun.y)) * smoothstep(-0.03, 0.02, scene.sun.y);
    let lobe_k = low_both * sky_seen * min(lobe_amt, 1.0);
    let keep = 1.0 - lobe_k;
    // With Bliss's sun the horizon's colour a peach, not the golden key's yellow (hue 40): where the
    // sun's creamed glow fades out it showed through as a faint yellow ring about 7° out (lv15).
    let horizon = mix(p.horizon, SUN_GLOW_CREAM * (luma(p.horizon) / luma(SUN_GLOW_CREAM)), seen * select(0.0, 0.8, scene.frame.x > 0.5));
    var c = mix(horizon, p.zenith, pow(h, 0.4));
    let mu = dot(dir, scene.sun.xyz);
    let low = 1.0 - smoothstep(0.0, 0.2, abs(scene.sun.y));
    // (This and the moon's and the rain's parts below are skipped for the whole frame where they
    // add nothing: the same colour, fewer powers per pixel; Android port, 11-06.)
    if low > 0.0 {
        // Away from the sun the sunset sky goes rose and violet.
        // Most of it once the sun is down (the blue hour); with the sun up a little only (it tinted
        // the whole sunrise sky lavender).
        let away = (0.5 - 0.5 * mu) * (1.0 - h) * low * mix(0.35, 1.0, smoothstep(0.03, -0.05, scene.sun.y));
        c = mix(c, c * vec3(0.97, 0.80, 1.06) + vec3(0.03, 0.0, 0.03), away * 0.4 * keep);
        // Toward it, a warmer band low on the horizon.
        let toward = pow(max(mu, 0.0), 2.0) * pow(1.0 - h, 3.0) * low;
        c += vec3(0.55, 0.22, 0.05) * toward * keep;
    }
    // With Bliss's sun, away from the sun the sky lavender and then blue at its own brightness, not
    // the golden key's gold horizon mixed up into the blue: ours stood tan-mauve over the whole sky
    // (06 vista top right 165 145 153, Bliss's 96 130 191; blue channel 140-155 all over against
    // Bliss's 185-190), with the haze, banks, mist, low air and bloom each off (lv14).
    if bliss_sun > 0.0 && scene.frame.x > 0.5 {
        let away_sun = smoothstep(SKY_AWAY.x, SKY_AWAY.y, mu);
        let turn = smoothstep(SKY_AWAY_TURN.x, SKY_AWAY_TURN.y, mu);
        let tint = mix(SKY_AWAY_LAVENDER, SKY_AWAY_BLUE, turn);
        // The blue a little darker than the sky there (Bliss's 06:00 blue about 0.85 of ours, lv16).
        let level = mix(luma(c) / luma(tint), c.b / tint.b, SKY_AWAY_KEEP_BLUE);
        c = mix(c, tint * level * mix(1.0, SKY_AWAY_DARK, turn), away_sun * seen * SKY_AWAY.z * keep);
    }
    // (B5: on the sky's own colour, before the sun's glow and glare are added: on top of them it
    // turned the glare gold, and the dawn mist that reads it went flat orange over the land, PC
    // shdawnB3/B4.)
    if scene.frame.x > 0.5 {
        // With the sun low, the whole of its half of the sky goes gold-cream at its own brightness,
        // as Bliss's dawn: ours stayed lavender-blue there round a gold glare (Bliss's own world at
        // 06:00, sky band saturation 105 and warmth +85 against Bliss's 122 and +94; Look, 11-06).
        // Its own window, full with the sun up to about 9 degrees and gone by about 20 (the sunset
        // band's `low` is nearly 0 by Bliss's 06:00 sun at 10 degrees, so this did nothing, PC
        // shdawnB2).
        // Mornings only (the sun rises at +x): at 18:00, facing the setting sun, it warmed the band
        // over the horizon where Bliss's evening is a blue-grey (Look's measures, 11-06).
        let morning = (1.0 - smoothstep(0.15, 0.35, scene.sun.y)) * smoothstep(-0.03, 0.02, scene.sun.y) * smoothstep(-0.05, 0.05, scene.sun.x);
        if morning > 0.0 {
            // (That orange, 231 172 68 against Bliss's 201 172 108 at 06:00, was the dawn mist,
            // which the script left free and which came and went between runs: with it pinned off
            // a third at 1.0 0.87 0.66 only halved the lavender gaps, 6.7 % to 3.3 %; PC shdawnm0,
            // shdawnm5.)
            // With Bliss's sun a peach (Bliss's 235 213 192 some 7° from the sun): this cream's yellow
            // stood as a faint ring there between the white core and the pink (lv14).
            let cream = mix(vec3(1.0, 0.84, 0.58), SUN_GLOW_CREAM, seen);
            // Over the sun's whole half, overhead too (about a third there): a lobe about the sun
            // alone left the gaps between the clouds lavender (7 % of the 06:00 sky band, Bliss's
            // none; PC shdawn0).
            let wide = 0.5 + 0.5 * mu;
            // With Bliss's sun only round the sun: Bliss's 06:00 sky is warm white within about 12° of
            // it, lavender at 15-25° and blue beyond (blue channel 185-190 all over); ours went tan
            // over the whole half (blue 140-155), and its edge against the lavender read as a
            // yellow-green arc over the sun (lv13 06 vista and 07 low).
            let lobe = mix(pow(wide, 1.5), pow(max(mu, 0.0), SUN_CREAM_TIGHT), seen);
            let dawn = lobe * morning * (1.0 - rain_amount()) * keep;
            c = mix(c, cream * (luma(c) / luma(cream)), dawn * 0.7);
        }
    }
    // In the HDR world by day the band just over the horizon darker and a blue-grey, not the sky's
    // brightest part: in Bliss's own world 2-6 degrees up reads 164-177 at noon and 152-158 at 17-18,
    // ours 187-208, a flat warm cream at 17-18, and the far land fogged into it as bright (Look's
    // measures, mist off, 11-06). Here, so the land's haze that reads this colour comes down with it.
    if scene.frame.x > 0.5 {
        let band = 1.0 - smoothstep(0.0, 0.13, dir.y);
        let day = smoothstep(0.0, 0.1, scene.sun.y) * (1.0 - rain_amount());
        let k = band * day;
        // A clear blue, not a grey (H2: grey-tinted it reached Bliss's brightness, 160-172 against
        // 154-173, but stayed pale and from 16:00 warm, saturation 5-48 against 39-83; PC shhb1).
        let blue = vec3(luma(c)) * mix(vec3(0.74, 0.92, 1.2), SKY_BAND_BLUE_SEEN, seen);
        // On mornings with the sun low, looking away from it, lighter and bluer: at spot C 08:00
        // (facing away) the band read 172 / warmth -13 where Bliss's is 183 / -31, and the far lake,
        // nearly all a mirror of it, went flat grey (Far view's find). Toward the sun as it was (the
        // forest vista stays warm, Bliss's +27 there).
        let away = smoothstep(0.2, -0.4, mu);
        let low_morning = smoothstep(-0.05, 0.05, scene.sun.x) * (1.0 - smoothstep(0.45, 0.7, scene.sun.y));
        let aw = away * low_morning;
        // (With Bliss's sun on a low morning less of the darkening: under the blue away from the sun it
        // stood as a grey band over the horizon, where Bliss's sky is brightest; lv14.)
        c = mix(c, blue, k * mix(0.6, 0.85, aw)) * (1.0 - mix(0.4, 0.15, aw) * k * (1.0 - 0.7 * seen));
        // The evening's side away from the sun (`OPT_EVENING_AWAY`): Bliss's sky low in the east at
        // 18:00 is a clear blue, 90 129 186 two to five degrees up, where ours stayed a grey-cream,
        // 143 145 151, and the far land hazed into it (lsV_air, 11-23). A deep blue at a little under
        // the sky's brightness, over the low sky (to about 20° up), most straight away from the sun.
        let eve_k = max(fantasy_opt(OPT_EVENING_AWAY), 0.0);
        if eve_k > 0.0 {
            let evening = (1.0 - smoothstep(-0.05, 0.05, scene.sun.x)) * (1.0 - smoothstep(0.3, 0.55, scene.sun.y)) * day;
            let low_sky = 1.0 - smoothstep(0.0, 0.35, dir.y);
            let deep = vec3(0.48, 0.69, 1.0);
            let e = clamp(smoothstep(0.3, -0.5, mu) * evening * low_sky * eve_k, 0.0, 1.0);
            c = mix(c, deep * (luma(c) * 0.85 / luma(deep)), e);
        }
    }
    // Before sunrise (`OPT_DAWN_SKY`): a deep blue at a little over half the sky's brightness, with a
    // thin pink line low toward where the sun will rise; the sun's glow and glare not yet up.
    let dawn = dawn_sky();
    if dawn > 0.0 {
        let deep = vec3(0.2, 0.42, 1.0);
        let line = (1.0 - smoothstep(0.0, 0.035, dir.y)) * pow(max(mu, 0.0), 3.0);
        let pink = vec3(1.0, 0.5, 0.62);
        let base = luma(c) * 0.6;
        c = mix(c, mix(deep * (base / luma(deep)), pink * (base * 1.3 / luma(pink)), line), dawn);
    }
    let glow_up = 1.0 - dawn;
    // With Bliss's sun (`OPT_SUN_DISC`), on a low morning sun: the sky within about 30° of it
    // takes the glow's gold at its own brightness (no pink there), and a broad gold-white glow lies
    // along the horizon round it, which the haze over the land toward the sun reads and carries
    // down into the mist. Ours went cream-white by the sun, yellow at 15-25° and the dawn's pink
    // beyond, the yellow beside the pink reading as a green ring (lv10); Bliss's stays yellow-gold
    // in to the sun (255 231 164), grades out to tan, and its low sun stands in a wide glow on the
    // horizon.
    if bliss_sun > 0.0 && scene.frame.x > 0.5 {
        let near_sun = smoothstep(SUN_GOLD.x, SUN_GOLD.y, mu);
        c = mix(c, SUN_GOLD_TINT * (luma(c) / luma(SUN_GOLD_TINT)), near_sun * seen * keep);
        let flat = normalize(vec3(dir.x, 0.0, dir.z) + vec3(1e-5));
        let sun_flat = normalize(vec3(scene.sun.x, 0.0, scene.sun.z) + vec3(1e-5));
        let along = pow(max(dot(flat, sun_flat), 0.0), SUN_BAND.x);
        let band = exp(-abs(dir.y - 0.01) * SUN_BAND.y);
        c += vec3(1.0, 0.88, 0.66) * luma(p.sun) * light_strength() * along * band * mix(1.0, SUN_BAND.z, sky_seen * exp(-abs(dir.y - 0.01) * SUN_BAND_SEEN_FALL)) * bliss_sun * keep;
        let morning = (1.0 - smoothstep(0.15, 0.35, scene.sun.y)) * smoothstep(-0.03, 0.02, scene.sun.y) * smoothstep(-0.05, 0.05, scene.sun.x);
        let line = exp(-max(dir.y, 0.0) * SKY_DAWN_LINE_K.x) * morning * seen * SKY_DAWN_LINE_K.y * (1.0 - rain_amount());
        c = mix(c, SKY_DAWN_LINE * (luma(c) * 1.1 / luma(SKY_DAWN_LINE)), line);
    }
    // The lobe, over the sky's own colour as it stands here (blue, its horizon line), at that
    // colour's brightness.
    if lobe_k > 0.0 {
        let sun_tint = mix(p.sun / max(luma(p.sun), 1e-4), SUN_GLOW_CREAM / luma(SUN_GLOW_CREAM), SKY_LOBE_CREAM);
        c += sun_tint * luma(c) * SKY_LOBE.y * lobe_amt * hg_rel(mu, SKY_LOBE.x) * lobe_k * (1.0 - rain_amount());
    }
    let c_pre_glow = c;
    c += sun_glow(dir, p) * glow_up * keep;
    // In the HDR world the air round the sun glows as bright as it really is (Mie scattering's
    // forward peak, a wide lobe and a tight one in the sun's own colour, strongest low), which the
    // curve rolls off and the bloom spreads: Bliss's low sun stands in a great gold glare. The
    // haze over the land toward the sun takes it too (it reads this colour).
    if scene.frame.x > 0.5 {
        let m = max(mu, 0.0);
        // With Bliss's sun (`OPT_SUN_DISC`) the tight lobe dimmer and a middle one added: at 2.2 it lay
        // bright out to about 12° and gone by 20°, and through the curve read as a flat disc a third of
        // the frame wide round the low sun (lv9's low views); Bliss's glow falls off smoothly.
        let soft = clamp(fantasy_opt(OPT_SUN_DISC), 0.0, 1.0);
        // (Its broad cos^8 lobe 0.4 as strong on Bliss's low morning sky where seen: with it the sky
        // stayed cream out to about 25° from the sun, where Bliss's is already a peach-lavender, lv16.)
        let mie = (pow(m, 8.0) * 0.45 * (1.0 - SUN_MIE_BROAD_CUT * seen) + pow(m, 64.0) * mix(2.2, 0.7, soft) + pow(m, 20.0) * 0.5 * soft)
            * (0.35 + 0.65 * low) * (1.0 - rain_amount());
        // In a gold of the sun's own brightness (Mie scattering keeps the low sun's colour), and a
        // third weaker: in the sun's pale mid-morning colour the glow went cream-white through the
        // curve's shoulder (08:00 sky saturation 23 against Bliss's 43, warmth +15 against +36).
        let gold = vec3(1.0, 0.72, 0.4) * luma(p.sun) * 1.4;
        c += mix(p.sun, gold, 0.6 * (1.0 - smoothstep(0.6, 0.9, scene.sun.y))) * mie * 0.34 * glow_up * keep;
        // The wide glow (`OPT_SUN_GLOW`), near white (forward Mie scattering by haze and droplets
        // keeps most of the light's colour, the eye sees it whitish), the more so with the sun low.
        // The far land toward the sun takes it through the haze, which reads this colour.
        let wide_k = max(fantasy_opt(OPT_SUN_GLOW), 0.0);
        if wide_k > 0.0 {
            // Gone by noon (Bliss's noon sky by the sun 112 149 203; with a third of it left ours went
            // 113 -> 126 red, lsW_air2), full under about 27° up (sun.y 0.45), where 08:00 stands.
            let not_high = 1.0 - smoothstep(0.45, 0.8, scene.sun.y);
            let wide = (pow(m, 3.0) * 0.7 + pow(m, 12.0) * 0.3) * not_high * (1.0 - rain_amount());
            // With Bliss's sun on a low morning sun (`bliss_sun` above) a third of it: near white
            // and round, through the curve's top it stood as a flat cream disc some 20° across round
            // the sun, its edge a yellow ring against the sky (lv11, with the mist, haze and banks
            // off still there; gone with this glow off). That light lies along the horizon instead.
            let round = 1.0 - mix(SUN_BAND_ROUND, SUN_ROUND_SEEN, sky_seen) * bliss_sun;
            c += mix(vec3(luma(p.sun)), p.sun, 0.3) * light_strength() * wide * 0.5 * wide_k * glow_up * round * keep;
        }
    }
    // With Bliss's sun on a low morning sun all of that glow a pale cream: in the golden key's
    // saturated gold the tight lobes went yellow through the curve just outside the sun's white
    // core (hue 44, saturation 0.28 at about 7°), a yellow ring between the core and the pink sky
    // (lv14 06 low, with mist, banks, bloom, glow and disc each off still there); Bliss's goes
    // from cream at the sun through peach to the lavender, its saturation even.
    if bliss_sun > 0.0 && scene.frame.x > 0.5 {
        let g = c - c_pre_glow;
        c = c_pre_glow + mix(g, SUN_GLOW_CREAM * (luma(g) / luma(SUN_GLOW_CREAM)), seen * SUN_GLOW_CREAM_K);
    }
    // The glow about the moon where it stands, as bright as its light (`scene.moon.w`): on a new
    // moon there is none, and a glow alone read as a dark-blue ring (the world playtester's nights).
    if scene.sun.y < -0.05 && scene.moon.w > 0.0 {
        let moon = pow(max(dot(dir, scene.moon.xyz), 0.0), 24.0) * smoothstep(-0.05, -0.25, scene.sun.y) * scene.moon.w;
        // On a blood moon its glow goes copper, then red.
        c += vec3(0.05, 0.07, 0.12) * mix(vec3(1.0), blood_tint() * vec3(2.0, 1.4, 1.0), smoothstep(0.0, 0.4, blood_moon())) * moon;
    }
    // Rain's sky low down, and the mist over the land that takes this colour (`haze_lit`), a darker
    // slate, darker in a storm: the deck fades into it at the horizon and the land's mist meets it
    // there, one colour (a brighter band of sky lay between a storm's deck and the land, and the
    // deck's edge drew a hard line along it: Tester 2's rain and thunder shots, 11-05).
    if rain_amount() > 0.0 {
        let wet = rain_amount() * (1.0 - smoothstep(0.0, 0.35, dir.y));
        c *= mix(vec3(1.0), vec3(0.76, 0.8, 0.86) - vec3(0.12) * scene.weather.w, wet);
    }
    if dir.y < 0.0 {
        // Below the horizon it darkens a little toward the ground the haze stands on.
        c = mix(c, p.horizon * 0.6 + p.ambient * 0.2, smoothstep(0.0, 0.4, -dir.y));
    }
    return c;
}

// ---- the sun's shadows (the engine's shadow map, `pack.cfg` sun_shadows) ----

// The near map's reach in blocks: its middle's texel (`scene.shadow.w`, negative when bent) x its
// size / 2: 80 as drawn flat, 128 bent (`core:shadow_warp`).
fn near_reach() -> f32 {
    return abs(scene.shadow.w) * scene.shadow.y * 0.5;
}
// A place on a shadow map (its -1..1 across) as the map was drawn: bent toward the player where
// `info.w` is negative (`core:shadow_warp`, the pass's `shadow_warp`; Bliss's, gap table #13).
fn shadow_bend(ndc: vec3<f32>, info: vec4<f32>) -> vec3<f32> {
    if info.w >= 0.0 {
        return ndc;
    }
    return vec3(ndc.xy / shadow_warp_factor(length(ndc.xy)), ndc.z);
}

// How much of the sun reaches `rel` (camera relative) on a surface facing `n`, from the shadow
// map: x 1 lit to 0 in shadow (a 3x3 of texels softens the edge), y how far to trust it, 1 well
// inside the map and fading to 0 at its edge and where it holds nothing this frame (the caller
// then guesses as it would without one).
// One cascade of the sun's shadows: its matrix `m`, `info` (bindless index, size, 1 when it holds
// this frame's, the blocks a texel covers), its round reach and depth (blocks).
// `cheap`: four texels filtered (a 2x2 of the map, weighed by where the point lies among them)
// instead of the 4x4 and its nine taps, for the far land, where a far-map texel is blocks wide and
// the cracks the 4x4 closes don't show (Distant terrain's probe: the far cascade's 16 loads were
// 0.21 ms of the far land at 3456).
fn shadow_in(m: mat4x4<f32>, info: vec4<f32>, round: f32, depth: f32, rel: vec3<f32>, n: vec3<f32>, cheap: bool) -> vec2<f32> {
    if info.z < 0.5 {
        return vec2(1.0, 0.0);
    }
    // On a bent map (`shadow_bend`) the blocks a texel covers here: the flat texel x the bend's
    // (`shadow_warp_texel`, the coarser of its two ways).
    var texel = abs(info.w);
    if info.w < 0.0 {
        let c0 = m * vec4(rel, 1.0);
        texel *= shadow_warp_texel(length(c0.xy / c0.w));
    }
    // Off the surface along its normal so it does not shade itself, twice as far where the light
    // grazes it (Complementary's and Photon's normal offset), and a hair along the light.
    let ndl = clamp(dot(n, light_dir()), 0.0, 1.0);
    let c = m * vec4(rel + n * texel * 1.2 * (2.0 - ndl), 1.0);
    let flat_ndc = c.xyz / c.w;
    // The nearer of the box's edge and its round reach, so the corners fade too.
    let reach = max(max(abs(flat_ndc.x), abs(flat_ndc.y)), length(rel.xz) / round);
    if reach > 0.97 || flat_ndc.z <= 0.0 || flat_ndc.z >= 1.0 {
        return vec2(1.0, 0.0);
    }
    let ndc = shadow_bend(flat_ndc, info);
    let size = i32(info.y);
    // Rows run down the map as y runs up the light's view: the engine's shaders draw with y up, the
    // way the screen effects read the screen (`0.5 - ndc.y * 0.5`). Read the other way up, every
    // shadow was mirrored across the camera's row of the map, and one side of open ground lay in
    // the mirror image of the ground itself.
    let at = vec2<i32>(vec2(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5) * f32(size));
    let index = u32(info.x);
    // A few hundredths of a block along the light, more on surfaces the light grazes, in the map's
    // depth: no floating shadows at the foot of things.
    let slope = min(sqrt(max(1.0 - ndl * ndl, 0.0)) / max(ndl, 0.05), 4.0);
    let bias = (0.03 + texel * 0.5 * slope) / depth;
    let low = smoothstep(0.02, 0.06, light_dir().y);
    if cheap {
        let p = vec2(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5) * f32(size) - 0.5;
        let base = vec2<i32>(floor(p));
        let f = fract(p);
        // Read the four depths independently. Compare before filtering, including
        // at the clamped edge, to preserve the same bilinear shadow footprint.
        let lo = clamp(base, vec2(0), vec2(size - 1));
        let hi = clamp(base + vec2(1), vec2(0), vec2(size - 1));
        let samples = vec4(
            textureLoad(textures[index], lo, 0).r,
            textureLoad(textures[index], vec2(hi.x, lo.y), 0).r,
            textureLoad(textures[index], vec2(lo.x, hi.y), 0).r,
            textureLoad(textures[index], hi, 0).r);
        let lit4 = select(vec4(0.0), vec4(1.0), samples <= vec4(ndc.z + bias));
        let lit = mix(mix(lit4.x, lit4.y, f.x), mix(lit4.z, lit4.w, f.x), f.y);
        return vec2(lit, (1.0 - smoothstep(0.85, 0.97, reach)) * low);
    }
    if fantasy_opt(OPT_PCSS) > 0.5 {
        let p = vec2(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5) * f32(size);
        return vec2(shadow_pcss(index, size, texel, depth, rel, p, ndc.z, bias), (1.0 - smoothstep(0.85, 0.97, reach)) * low);
    }
    // A 4x4 of the map about the point; each of the 3x3 taps takes the nearest to the light of its
    // texel and the ones right and below. That closes the one-texel cracks between neighbouring
    // meshes, through which sunlight would draw thin dotted lines across a shadow. Read a row at a
    // time, each row's neighbouring pairs kept as a vec3: as a 16-float array indexed in loops, the
    // Mac's compiler kept it in memory (the world pass's register spill, Tester's trace 11-05).
    var lit = 0.0;
    var above = vec3(0.0);
    for (var j = 0; j < rolled(4); j++) {
        let y = clamp(at.y + j - 1, 0, size - 1);
        let x0 = clamp(at.x - 1, 0, size - 1);
        let x1 = clamp(at.x, 0, size - 1);
        let x2 = clamp(at.x + 1, 0, size - 1);
        let x3 = clamp(at.x + 2, 0, size - 1);
        let row = vec4(
            textureLoad(textures[index], vec2(x0, y), 0).r,
            textureLoad(textures[index], vec2(x1, y), 0).r,
            textureLoad(textures[index], vec2(x2, y), 0).r,
            textureLoad(textures[index], vec2(x3, y), 0).r,
        );
        // Reverse depth: what the light meets first is the larger.
        let pairs = max(row.xyz, row.yzw);
        if j > 0 {
            let nearest = max(above, pairs);
            lit += dot(select(vec3(0.0), vec3(1.0), nearest <= vec3(ndc.z + bias)), vec3(1.0));
        }
        above = pairs;
    }
    lit /= 9.0;
    // Near its edge it hands over to the caller's guess, and so it does as the light nears the
    // horizon (long smeared shadows, then the swap from the sun to the moon).
    return vec2(lit, (1.0 - smoothstep(0.85, 0.97, reach)) * low);
}

// Bliss's spiral of taps (CleanSample, method only): tap `i` of `total` turned 2.26 pi a tap, out to
// the edge as sqrt of its share, the whole spiral turned by `noise`.
fn pcss_spiral(i: f32, total: f32, noise: f32) -> vec2<f32> {
    let v = noise * 0.897;
    let s = i + v;
    let theta = s * 3.14159265 * 2.26;
    return vec2(cos(theta), sin(theta)) * sqrt(s / (total + v));
}
// (chiacraft) At a wall's foot (`SHADOW_SLIVER`, 0 to 1, set by the world's shading: `wall_foot`) the
// filter is at least a map texel a tap (its spiral then about two texels round): a wall nearly edge-on
// to the sun casts a sliver a tenth of a block wide along its foot, thinner than the map draws, and
// Bliss's smallest filter (5, under a texel a tap) left the map's stairs along it as cyan saw-teeth on
// the floor (material-maps mm17a-mm26a, dev's too). Elsewhere (a mob's or the player's shadow, open
// ground) Bliss's filter as it was.
var<private> SHADOW_SLIVER: f32 = 0.0;
const SHADOW_SLIVER_TEXELS: f32 = 1.0;
fn shadow_sliver_soft(radius: f32, texel: f32) -> f32 {
    let least = SHADOW_SLIVER_TEXELS * texel / (0.3 * 0.009);
    return mix(radius, max(radius, least), SHADOW_SLIVER);
}

// Bliss's soft sun shadows (Variable_Penumbra_Shadows, composite.fsh's blocker search and
// composite1's ComputeShadowMap; method only), on one map: `index` and `size` the map, `texel` the
// blocks a texel covers, `depth` its depth (blocks), `p` the point on it (texels), `z` and `bias` its
// depth and offset.
//  - The search: 4 spiral taps within 0.14 blocks (its (1 + 30) x 0.009 x 0.5); where any meets a
//    caster, the gap to their mean depth in blocks (its x 1500 is blocks in its map's depth) sets
//    the filter from 5 at the caster's foot to 30 at 35 blocks out; no caster, 5.
//  - The filter: 13 taps whose spiral offsets add up (its taps walk, each 0.3 x 0.009 x the filter
//    blocks on), rotated per pixel and frame (TAA averages them). Each tap keeps our closing of the
//    one-texel cracks between meshes: the nearest to the light of its 2x2 (one gather).
// Its filter in blocks: 0.009 per unit at its 2048 map over 128 blocks (d0 k / 2048 of the map's
// 256 blocks), whatever its distortion, so ours by our map's own texel.
fn shadow_pcss(index: u32, size: i32, texel: f32, depth: f32, rel: vec3<f32>, p: vec2<f32>, z: f32, bias: f32) -> f32 {
    let clip = scene.view_proj * vec4(rel, 1.0);
    let px = jitter_px(clip);
    let ign = fract(52.9829189 * fract(dot(px, vec2(0.06711056, 0.00583715))));
    let turn = fract(ign + 0.7548777 * fract(scene.frame.w * 0.618034));
    var count = 0.0;
    var sum = 0.0;
    let search = 0.14 / texel;
    for (var i = 0; i < rolled(4); i++) {
        let o = pcss_spiral(f32(i), 3.0, ign) * search;
        let t = clamp(vec2<i32>(floor(p + o)), vec2(0), vec2(size - 1));
        let d = textureLoad(textures[index], t, 0).r;
        // Reverse depth: a caster is nearer the light, the larger.
        let b = select(0.0, 1.0, d > z + bias);
        count += b;
        sum += d * b;
    }
    var radius = 5.0;
    var coverage = 1.0;
    if count >= 0.9 {
        let gap = (sum / count - z) * depth;
        // A short view can stream in a tall blocker long after its receiver.
        // Reuse the PCSS search depth to locate the blocker along the light.
        // Ease only long, outward shadows at the cube boundary. Contact shade
        // and the independent distant terrain map keep their full strength.
        let view = fantasy_opt(OPT_VIEW) * 16.0;
        if index == u32(scene.shadow.x) && view > 0.0 && gap > 8.0 {
            let caster = rel.xz + light_dir().xz * gap;
            let r = length(caster);
            let outward = smoothstep(4.0, 16.0, r - length(rel.xz));
            let band = min(32.0, view * 0.25);
            let edge = view - min(16.0, band);
            coverage -= smoothstep(edge - band, edge, r) * outward * smoothstep(8.0, 24.0, gap);
        }
        radius = clamp(gap, 0.0, 35.0) / 35.0 * 25.0 + 5.0;
    }
    radius = shadow_sliver_soft(radius, texel);
    let step = 0.3 * 0.009 * radius / texel;
    var q = p;
    var lit = 0.0;
    for (var i = 0; i < rolled(13); i++) {
        q += pcss_spiral(f32(i), 12.0, turn) * step;
        let g = textureGather(0, textures[index], nearest_clamp, q / f32(size));
        let nearest = max(max(g.x, g.y), max(g.z, g.w));
        lit += select(0.0, 1.0, nearest <= z + bias);
    }
    return mix(1.0, lit / 13.0, coverage);
}

// Bliss's screen-space contact shadows toward the sun (SSRT_Shadows, composite1.fsh; method only),
// for the point at camera-relative `rel` drawn at pixel `frag`: 16 steps of 3 pixels across the
// screen along the light's direction there (a jittered start), each reading the solid world's depth;
// a step whose depth stands in front of the ray, within the ray's own depth over that step and
// within 3.5 % of its distance, puts it in shade (0, else 1). The ray's depth over a step is Bliss's:
// from the jittered start, its nearer side widened by Bliss's 0.0001 / linZ of the depth read (its
// `far` x 4 our view's end, `scene.params.y`), so deep at a distance (~245 blocks at 200 across)
// that only the 3.5 % decides there: a plant's tuft or a stone a few blocks before the ray shades it
// (near-slope, 12-03: ours widened it by 0.1 % and started it behind the jitter, so a ray climbing
// toward the eye over far ground, as the sun's from a hill below, met nearly nothing: the near slope's
// plants cast no speckle against Bliss+DH's). Bliss marches this frame's depth before
// it lights; our world is lit as it is drawn, so ours reads last frame's solid world (`scene.behind`,
// copied after the world's pass) through last frame's camera (`taa_prev`, this frame's positions).
// It reaches past the shadow map and over the far land, as Bliss's does over Distant Horizons.
fn screen_contact(rel: vec3<f32>, frag: vec2<f32>) -> f32 {
    if scene.behind.z < 0.5 || scene.taa.z < 0.5 {
        return 1.0;
    }
    let dist = length(rel);
    // The hand and what touches the eye.
    if dist < 1.6 {
        return 1.0;
    }
    let l = light_dir();
    let depth_tex = textures[u32(scene.behind.y)];
    let dims = vec2<f32>(textureDimensions(depth_tex));
    let a = scene.taa_prev * vec4(rel, 1.0);
    if a.w <= 0.06 {
        return 1.0;
    }
    // A second point along the light, kept in front of the eye (the ray's line on the screen and its
    // depth along it are the same from any two of its points).
    let one = scene.taa_prev * vec4(rel + l, 1.0);
    let dw = one.w - a.w;
    var len = max(dist * 0.25, 1.0);
    if dw < 0.0 {
        len = min(len, 0.5 * (a.w - 0.06) / -dw);
    }
    let b = scene.taa_prev * vec4(rel + l * len, 1.0);
    let pa = vec3((a.x / a.w * 0.5 + 0.5) * dims.x, (0.5 - a.y / a.w * 0.5) * dims.y, a.z / a.w);
    let pb = vec3((b.x / b.w * 0.5 + 0.5) * dims.x, (0.5 - b.y / b.w * 0.5) * dims.y, b.z / b.w);
    var d = pb - pa;
    let px = max(abs(d.x), abs(d.y));
    // The light along the look: no line across the screen to march.
    if px < 1e-3 {
        return 1.0;
    }
    d = d / px * 3.0;
    let noise = fract(52.9829189 * fract(dot(frag + 5.588238 * scene.frame.w, vec2(0.06711056, 0.00583715))));
    var p = pa + d * noise;
    // In reverse depth (0.05 / distance): larger is nearer. The ray's depth over the step just taken,
    // Bliss's minZ and maxZ: `far_z` the ray's own (from the jittered start), `near_z` the one before
    // it widened toward the eye. Bliss's 0.0001 / linZ(read) in its depth (linZ = 2z / (z + F), its
    // near 0.05, F its far x 4) is 0.001 z (z + F) blocks deep, in ours 0.00005 + 0.001 F x read.
    let wide = 0.001 * 4.0 * max(scene.params.y, 16.0);
    // Each depth depends on the previous sample only for its hit test.
    // Issue four independent loads before testing any of them. Keep the
    // sequential additions so a texel boundary rounds the same way.
    var near_z = p.z;
    let edge = vec2<i32>(dims) - vec2(1);
    for (var i = 0; i < rolled(16); i += 4) {
        if any(p.xy < vec2(0.0)) || any(p.xy >= dims) || p.z <= 0.0 {
            break;
        }
        let b1 = p + d;
        let b2 = b1 + d;
        let b3 = b2 + d;
        let stored = vec4(
            textureLoad(depth_tex, vec2<i32>(p.xy), 0).r,
            textureLoad(depth_tex, clamp(vec2<i32>(b1.xy), vec2(0), edge), 0).r,
            textureLoad(depth_tex, clamp(vec2<i32>(b2.xy), vec2(0), edge), 0).r,
            textureLoad(depth_tex, clamp(vec2<i32>(b3.xy), vec2(0), edge), 0).r);
        let z = vec4(p.z, b1.z, b2.z, b3.z);
        let wider = z + vec4(0.00005) + wide * stored;
        // far_z is z itself. A sample in front of it can only hit
        // between z and the widened depth from the preceding tap.
        let hit = (stored > z) & (stored <= vec4(near_z, wider.xyz));
        if any(hit) {
            let x = vec4(p.x, b1.x, b2.x, b3.x);
            let y = vec4(p.y, b1.y, b2.y, b3.y);
            let live = (x >= vec4(0.0)) & (x < vec4(dims.x)) & (y >= vec4(0.0)) & (y < vec4(dims.y)) & (z > vec4(0.0));
            // stored > z. In reverse depth the relative separation is
            // 1 - z / stored. Only use the shortcut away from the 3.5%
            // boundary. Keep the original rounding for close comparisons.
            let rz = max(z, vec4(1e-9));
            let sz = max(stored, vec4(1e-9));
            let candidate = hit & live;
            if any(candidate & (rz > sz * 0.96501)) {
                return 0.0;
            }
            if any(candidate & (rz >= sz * 0.96499)) {
                let ray_lin = vec4(0.05) / rz;
                let stored_lin = vec4(0.05) / sz;
                if any(candidate & (abs(ray_lin - stored_lin) / ray_lin < vec4(0.035))) {
                    return 0.0;
                }
            }
        }
        near_z = wider.w;
        p = b3 + d;
    }
    return 1.0;
}

// Bliss's screen-space shade from the sky (SSAO, composite.fsh, indirect_effect 1; method only):
// 7 taps on its spiral (twice, see below) round the point drawn at `rel` (camera relative) facing
// `n`, a share of the screen wide that shrinks with the distance (P11 / (3 x (1 + clamp(z^2 / 50, 0, 5))) x 0.3 of the
// width), each the solid world there rebuilt in space; one inside the reach (squared z^2 x that
// share x 10 / mix(4, 50, clamp(z^2 - 0.1))) closes the point in by how much it stands over the
// face (dot of the way to it and n) and how near it is. 1 open, 0 closed in. Bliss works from this
// frame's depth before it lights; ours from last frame's solid world (`scene.behind`) through last
// frame's camera (`taa_prev`, and back with `taa_prev_inv`), as `screen_contact`; Bliss's half-size
// pass and its denoiser are left to TAA and the second ring.
fn screen_ao(rel: vec3<f32>, n: vec3<f32>) -> f32 {
    if scene.behind.z < 0.5 || scene.taa.z < 0.5 || length(rel) < 1.6 {
        return 1.0;
    }
    let a = scene.taa_prev * vec4(rel, 1.0);
    if a.w <= 0.06 {
        return 1.0;
    }
    let depth_tex = textures[u32(scene.behind.y)];
    let dims = vec2<f32>(textureDimensions(depth_tex));
    let centre = vec2((a.x / a.w * 0.5 + 0.5) * dims.x, (0.5 - a.y / a.w * 0.5) * dims.y);
    // The projection's vertical scale (gbufferProjection[1][1]): the length of its second row.
    let p11 = length(vec3(scene.taa_prev[0][1], scene.taa_prev[1][1], scene.taa_prev[2][1]));
    let z = a.w;
    let dist = 1.0 + clamp(z * z / 50.0, 0.0, 5.0);
    let share = p11 / (3.0 * dist);
    let reach = z * z * share * 10.0 / mix(4.0, 50.0, clamp(z * z - 0.1, 0.0, 1.0));
    // Two of its rings, the second turned half a turn; the turn the caller's (`AO_TURN`: the shade
    // pass's 4x4 pattern, which its filter sums away), else moved across the screen each frame.
    var turn = AO_TURN;
    if turn < 0.0 {
        turn = fract(52.9829189 * fract(dot(floor(centre) + 5.588238 * scene.frame.w, vec2(0.06711056, 0.00583715))));
    }
    let facing = normalize(n);
    var closed = 0.0;
    var count = 0.0;
    // Bliss's second term (its SSAO's sss, for the sky's light through leaves, method only; gap
    // table #4, 11-26): how far each tap lies behind the surface along its normal, past half a
    // block (Bliss's leaf offset; only far crowns read it), the sky's taps at its far end.
    var behind = 0.0;
    AO_SSS = 1.0;
    for (var k = 0; k < rolled(14); k++) {
        let i = k % 7;
        let noise = fract(turn + 0.5 * f32(k / 7));
        let q = centre + pcss_spiral(f32(i), 6.0, noise) * share * 0.3 * dims.x;
        if q.x < 0.0 || q.y < 0.0 || q.x >= dims.x || q.y >= dims.y {
            continue;
        }
        let texel = floor(q);
        let stored = textureLoad(depth_tex, vec2<i32>(texel), 0).r;
        // The sky: open, far past any reach.
        if stored <= 0.0 {
            let sky_at = (texel + 0.5) / dims;
            let hs = scene.taa_prev_inv * vec4(sky_at.x * 2.0 - 1.0, 1.0 - sky_at.y * 2.0, 1e-6, 1.0);
            behind += clamp(-0.5 - dot(hs.xyz / hs.w - rel, facing), 0.0, 1.0);
            count += 1.0;
            continue;
        }
        // Rebuilt at the centre of the pixel whose depth it read (Bliss's + 0.5 texel): at the tap's
        // own point, up to a pixel off along the surface, a slanting floor's taps stood off its
        // plane by a share that followed the taps' fractions, a fixed fine hatch (lksp_ssao1-5).
        let at = texel + 0.5;
        let ndc = vec2(at.x / dims.x * 2.0 - 1.0, 1.0 - at.y / dims.y * 2.0);
        let h = scene.taa_prev_inv * vec4(ndc, stored, 1.0);
        let v = h.xyz / h.w - rel;
        let d2 = dot(v, v);
        if d2 > 1e-5 {
            if d2 < reach {
                closed += clamp(dot(v * inverseSqrt(d2), facing), 0.0, 1.0) * clamp(1.0 - d2 / reach, 0.0, 1.0);
            }
            behind += clamp(-0.5 - dot(v, facing), 0.0, 1.0);
            count += 1.0;
        }
    }
    if count < 0.5 {
        return 1.0;
    }
    AO_SSS = max(1.0 - behind / count, 0.0);
    return max(1.0 - closed / count, 0.0);
}
// `screen_ao`'s second term (1 open, toward 0 deep inside a crown), set by each call.
var<private> AO_SSS: f32 = 1.0;
// `screen_shade_at`'s second term (the filtered `AO_SSS`, blue), set by each call; 1 where none.
var<private> SHADE_SSS: f32 = 1.0;
// Paired with SHADE_SSS for the current surface. Preserve the invalid
// sentinel separately from the full visibility used for ambient lighting.
var<private> SURFACE_SSAO: f32 = -1.0;

// The turn `screen_ao`'s taps start from (0..1), or -1 for its own moving one.
var<private> AO_TURN: f32 = -1.0;

// Bliss's SSAO as its lighting reads it (composite1.fsh, after its half-size pass and denoiser):
// the engine's screen shade (`Scene::screen_shade`, the sky's `fs_screen_shade` and
// `fs_screen_shade_blur` over last frame's solid world) where `rel` stood last frame, its four
// nearest half-size texels weighed by how near their depth lies to this point's (so a near edge's
// shade does not bleed onto what is behind it). `filtered` false: the unfiltered one (debug view
// 15). -1 where there is none (no image, off the screen last frame, nothing at that depth).
fn screen_shade_at(rel: vec3<f32>, filtered: bool) -> f32 {
    if scene.screen_shade.x < 0.5 || scene.taa.z < 0.5 {
        return -1.0;
    }
    let a = scene.taa_prev * vec4(rel, 1.0);
    if a.w <= 0.06 {
        return -1.0;
    }
    let size = scene.screen_shade.zw;
    let at = vec2(a.x / a.w * 0.5 + 0.5, 0.5 - a.y / a.w * 0.5) * size - 0.5;
    if any(at < vec2(-0.5)) || any(at > size - 0.5) {
        return -1.0;
    }
    var index = u32(scene.screen_shade.x) - 1u;
    if !filtered {
        index = u32(scene.screen_shade.y);
    }
    let base = vec2<i32>(floor(at));
    let f = fract(at);
    var sum = 0.0;
    var sss = 0.0;
    var weight = 0.0;
    for (var k = 0; k < 4; k++) {
        let o = vec2(k % 2, k / 2);
        let t = textureLoad(textures[render_target(index)], clamp(base + o, vec2(0), vec2<i32>(size) - 1), 0);
        let bilinear = select(1.0 - f.x, f.x, o.x == 1) * select(1.0 - f.y, f.y, o.y == 1);
        let near = exp(-abs(t.g - a.w) / (0.04 * a.w + 0.05));
        sum += t.r * bilinear * near;
        sss += t.b * bilinear * near;
        weight += bilinear * near;
    }
    SHADE_SSS = 1.0;
    if weight < 1e-3 {
        return -1.0;
    }
    SHADE_SSS = clamp(sss / weight, 0.0, 1.0);
    return clamp(sum / weight, 0.0, 1.0);
}

// The light the path tracer found round a model standing at `rel` (camera relative), for the
// models it does not trace (`core:path_traced` lights terrain alone; a model keeps the lightmap's,
// and in a cave lit only by the light bounced in from its mouth, sky and block light 0, mobs stood
// pure black among the lit walls: a player's 3070, cave_green_dots_black_mobs, 12-02). Last frame's
// traced diffuse light (`scene.dlss.y`: each traced pixel's light / albedo) on the ground and walls
// within 2.5 blocks of it, found through last frame's solid world (`scene.behind`) and camera
// (`taa_prev`): 24 taps on a fixed spiral over a disc of 2 blocks about it on the screen, the
// traced ones within reach averaged, then those over twice that mean left out (a sunlit patch
// beside a shaded mob). rgb the light, a how many taps counted (0: none, keep the lightmap's).
fn traced_round(rel: vec3<f32>) -> vec4<f32> {
    if scene.dlss.y < 0.5 || scene.behind.z < 0.5 || scene.taa.z < 0.5 {
        return vec4(0.0);
    }
    let a = scene.taa_prev * vec4(rel, 1.0);
    if a.w <= 0.06 {
        return vec4(0.0);
    }
    let light_tex = textures[u32(scene.dlss.y) - 1u];
    let depth_tex = textures[u32(scene.behind.y)];
    let dims = vec2<f32>(textureDimensions(light_tex));
    let ddims = vec2<f32>(textureDimensions(depth_tex));
    let uv = vec2(a.x / a.w * 0.5 + 0.5, 0.5 - a.y / a.w * 0.5);
    // Two blocks at its distance, in the screen's heights (the projection's vertical scale).
    let p11 = length(vec3(scene.taa_prev[0][1], scene.taa_prev[1][1], scene.taa_prev[2][1]));
    let reach = 2.0 * p11 * 0.5 / a.w;
    var taps: array<vec3<f32>, 24>;
    var sum = vec3(0.0);
    var count = 0.0;
    for (var k = 0; k < rolled(24); k++) {
        let r = sqrt((f32(k) + 0.5) / 24.0) * reach;
        let t = f32(k) * 2.3999632;
        let q = uv + vec2(cos(t) * ddims.y / ddims.x, sin(t)) * r;
        taps[k] = vec3(-1.0);
        if any(q <= vec2(0.0)) || any(q >= vec2(1.0)) {
            continue;
        }
        let stored = textureLoad(depth_tex, vec2<i32>(q * ddims), 0).r;
        if stored <= 0.0 {
            continue;
        }
        let h = scene.taa_prev_inv * vec4(q.x * 2.0 - 1.0, 1.0 - q.y * 2.0, stored, 1.0);
        let p = h.xyz / h.w - rel;
        if dot(p, p) > 2.5 * 2.5 {
            continue;
        }
        let c = textureLoad(light_tex, vec2<i32>(q * dims), 0).rgb;
        // Untraced pixels (models, water, glass) hold 0.
        if !all(c == c) || max(c.r, max(c.g, c.b)) <= 0.0 {
            continue;
        }
        taps[k] = c;
        sum += c;
        count += 1.0;
    }
    if count < 0.5 {
        return vec4(0.0);
    }
    let cap = 2.0 * luma(sum / count);
    var kept = vec3(0.0);
    var n = 0.0;
    for (var k = 0; k < rolled(24); k++) {
        let c = taps[k];
        if c.x >= 0.0 && luma(c) <= cap {
            kept += c;
            n += 1.0;
        }
    }
    return vec4(kept / max(n, 1.0), n);
}

// The colour the sun takes on its way to `rel` (camera relative) facing `n` through the nearest
// see-through block (the engine's tint maps, `scene.shadow_tint`; Bliss's coloured translucent
// shadows, gap table #20, 11-26): that block's light let through where it stands nearer the sun
// than the point, else white. The near cascade's reach only.
fn shadow_tint_at(rel: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    if scene.shadow_tint.x < 0.5 || scene.shadow.z < 0.5 {
        return vec3(1.0);
    }
    var texel = abs(scene.shadow.w);
    if scene.shadow.w < 0.0 {
        let c0 = scene.shadow_view_proj * vec4(rel, 1.0);
        texel *= shadow_warp_texel(length(c0.xy / c0.w));
    }
    let c = scene.shadow_view_proj * vec4(rel + n * texel * 1.5, 1.0);
    let flat_ndc = c.xyz / c.w;
    if max(abs(flat_ndc.x), abs(flat_ndc.y)) > 0.97 || flat_ndc.z <= 0.0 || flat_ndc.z >= 1.0 {
        return vec3(1.0);
    }
    let ndc = shadow_bend(flat_ndc, scene.shadow);
    let size = i32(scene.shadow_tint.z);
    let at = clamp(vec2<i32>(vec2(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5) * f32(size)), vec2(0), vec2(size - 1));
    let pane = textureLoad(textures[u32(scene.shadow_tint.y)], at, 0).r;
    // (A tenth of a block along the light, in the near map's depth of 400 blocks, as `shadow_in`.)
    if pane <= ndc.z + 0.1 / 400.0 {
        return vec3(1.0);
    }
    return textureLoad(textures[u32(scene.shadow_tint.x) - 1u], at, 0).rgb;
}

// How much of the sun reaches `rel` (camera relative) facing `n`: the near cascade's map (80 blocks
// about the player, fine) where it holds, the far one's (400 blocks, coarser) beyond, handing over
// smoothly; x 1 lit to 0 in shadow, y how far to trust it.
fn shadow_at(rel: vec3<f32>, n: vec3<f32>) -> vec2<f32> {
    let near = shadow_in(scene.shadow_view_proj, scene.shadow, near_reach(), 400.0, rel, n, false);
    // With traced shadows (`scene.rt`) the near map holds the models alone and the far one the
    // terrain: what doesn't trace (mobs, the mist) takes the darker of both.
    if scene.rt.x > 0.5 {
        let far_reach = max(scene.shadow_far.w * scene.shadow_far.y * 0.5, 1.0);
        let far = shadow_in(scene.shadow_far_view_proj, scene.shadow_far, far_reach, far_reach * 3.0, rel, n, length(rel) > 250.0);
        let trust = max(near.y, far.y);
        if trust <= 0.0 {
            return vec2(1.0, 0.0);
        }
        return vec2(min(mix(1.0, near.x, near.y), mix(1.0, far.x, far.y)), far.y);
    }
    if near.y >= 0.999 {
        return near;
    }
    // Past 250 blocks (the far land's tiles start about 180 out), the far map's cheap filter.
    // Its reach from its texels (`core:shadow_far`: 400 as made, more at ultra), its depth three times that.
    let far_reach = max(scene.shadow_far.w * scene.shadow_far.y * 0.5, 1.0);
    let far = shadow_in(scene.shadow_far_view_proj, scene.shadow_far, far_reach, far_reach * 3.0, rel, n, length(rel) > 250.0);
    let trust = max(near.y, far.y);
    if trust <= 0.0 {
        return vec2(1.0, 0.0);
    }
    return vec2(mix(far.x, near.x, near.y / trust), trust);
}

// With traced shadows (`scene.rt`): the shade of the models (mobs, the player) at `rel` facing
// `n`, from the near map that then holds them alone; 1 out of it.
fn models_shadow(rel: vec3<f32>, n: vec3<f32>) -> f32 {
    let m = shadow_in(scene.shadow_view_proj, scene.shadow, near_reach(), 400.0, rel, n, false);
    return mix(1.0, m.x, m.y);
}

// The sun on a mob or a model at `rel` facing `n` with sky light `sky`: the shadow map where it
// reaches (they stand in the shadows of trees and houses), the sky light alone elsewhere.
fn sun_on_body(rel: vec3<f32>, n: vec3<f32>, sky: f32) -> f32 {
    let mapped = shadow_at(rel, n);
    // With the land lit from the sky, as Bliss lights mobs and models with its terrain's light
    // (composite1, method only; ranked list #9): the map where it reaches, past it the lightmap's
    // (L - 0.8) x 25, and no sky-light gate under the map; ours had cut the sun on a body standing
    // under a sky light below 0.8 even where the map saw it lit.
    // (The clouds' shadow asked once for both ways: see `soft_cloud_shadow_map`.)
    let cs = cloud_shadow(rel);
    if land_from_sky() {
        return mix(clamp((sky - 0.8) * 25.0, 0.0, 1.0), mapped.x, mapped.y) * cs;
    }
    let guess = smoothstep(0.8, 1.0, sky);
    return mix(guess, min(mapped.x, smoothstep(0.3, 0.8, sky)), mapped.y) * cs;
}

// ---- the clouds' shadows (`scene.clouds`, the sky's cloud layer) ----

// The slab is at least this thick (blocks): `sky.wgsl`'s clouds (CLOUD_THICKNESS there).
const CLOUD_SLAB: f32 = 9.0;

// 1 where cell `cell` (picture cells from `origin`, the camera's) is cloud: the picture's
// (bindless `tex`, `dims` cells), and as the weather fills them (`fill`) more of the gaps, a hash
// per cell so they grow as whole cells. The sky's clouds and their shadows both read this.
fn cloud_cell_of(tex: u32, cell: vec2<f32>, origin: vec2<f32>, dims: vec2<f32>, fill: f32) -> f32 {
    let at = fract((cell + origin + vec2(0.5)) / dims);
    if textureSampleLevel(textures[tex], nearest_clamp, at, 0.0).a >= 0.5 {
        return 1.0;
    }
    let w = vec2<i32>(cell + origin);
    return select(0.0, 1.0, hash3(vec3(w.x, 51, w.y)) < fill);
}

// Fuzz for the clouds' edges at picture cell `cell` (absolute: the camera's cell plus the place
// from it), -0.5..0.5: noise about a cell and a third across, so the cells' straight sides break
// into soft, uneven puffs. The sky's clouds and their shadows both take it, only where a cloud's
// edge is (its middle and the open sky ask no noise). (Softer clouds, Ronald's pick of 11-05: flat
// slabs with hard edges and big flat polygons for shadows on the desert, Tester 2's hours sheet.)
fn cloud_fuzz(cell: vec2<f32>) -> f32 {
    let w = fract(cell / 4096.0) * 4096.0;
    return noise3(vec3(w.x * 0.75, 7.3, w.y * 0.75)) - 0.5;
}

// How much of the sun the clouds let through to `rel` (camera relative): 1 under open sky, about
// a fifth under a cloud's middle, soft at its edges. The point is followed toward the light to the
// slab's middle, where the four nearest cells are blended as the sky draws them, so the shadows
// are the clouds overhead, drifting with them across near and far land alike (Bliss's moving
// shade on the hills).
// The soft clouds' shadow map (`client::cloud_shadow`, the HDR world): this many blocks across,
// about the camera, on the plane through the cloud layer's middle (its height over the camera in
// every texel's g), r how much of the sun gets through there.
const CLOUD_SHADOW_SPAN: f32 = 4096.0;

// The soft clouds' shadow at `rel` from their map, 1 out of it or without it.
// ---- Bliss's clouds, where the land is lit from the physical sky (lib/volumetricClouds.glsl,
// method only; rebuilt from its source 11-25, Ronald's "nearly one-to-one") ----
// Three layers at fixed heights above the world's floor (its own, sea at 63): small cumulus 250-350,
// large cumulus 500-600, an altostratus sheet at 2000. Rain changes only their cover and density
// (Ronald's profile: cover 0.5 / 0.6 / 0.4, rain cover 1.1; densities 0.5 / 0.5 / 0.1), the large
// layer going away and the low one closing; no deck of its own, no drop in height.
// In place of our one soft layer, its lifts, storm towers, albedos, octaves, rims and fills there.
// The local eye wraps at 8192 blocks. Cloud and fog noise do not tile
// on that interval. Restore the origin for noise, keeping local geometry
// and shadow projections camera-relative.
fn atmosphere_origin() -> vec3<f32> {
    return vec3(scene.cloud_lod.z, 0.0, scene.cloud_lod.w);
}
fn atmosphere_eye() -> vec3<f32> {
    return scene.eye.xyz + atmosphere_origin();
}

const BC_L0: f32 = 250.0;
const BC_L1: f32 = 500.0;
const BC_WIDTH: f32 = 100.0;
const BC_TOWER_BASE: f32 = BC_L0 + BC_WIDTH;
const BC_TOWER_TOP: f32 = BC_L1 - 12.0;
const BC_ALTO: f32 = 2000.0;
// How far a sky pixel's clouds reach: Bliss's clouds stop at the pixel's depth, for the sky the far
// plane, with Distant Horizons its far end (ours: distant terrain's, about 8 km).
const BC_SKY_FAR: f32 = 8192.0;
fn bc_rain() -> f32 {
    return rain_amount();
}
// Cover and density per layer (0, 1, 2), by the rain.
fn bc_cover(layer: u32) -> f32 {
    let r = bc_rain();
    return select(select(mix(0.4, 1.5, r), mix(0.6, 0.0, r), layer == 1u), mix(0.5, 1.1, r), layer == 0u);
}
fn bc_density(layer: u32) -> f32 {
    let r = bc_rain();
    // `base:look_cloud_l1_density`: the upper layer's as a multiple, a measuring pin (cs5, 11-27).
    return select(select(mix(0.1, 0.05, r), mix(0.5, 0.0, r) * look_opt(OPT_CLOUD_L1_DENSITY, 1.0), layer == 1u), mix(0.5, 1.0, r), layer == 0u);
}
// The wind's drift in blocks: Bliss's (ticks / 24 in its sample space, a quarter of the world's).
// How far the clouds drifted (blocks): Bliss's cloud_movement, (worldTime + (worldDay mod 100) x
// 24000) / 24 in its quarter-block samples (volumetricClouds.glsl:52), so /6 here.
// `base:look_cloud_clock` 1 (Bliss, default) reads that clock (`scene.sky_event.w`); 2 as made, the
// shaders' tick count (days and all, mod 2^20): at /season summer 8, about day 20, the low cumulus
// stood ~80 000 blocks from Bliss's day 0 and every comparison view saw another part of the sky,
// and the whole sky jumped every ~43.7 days (bliss_source_diff section 5, 11-28).
// `base:look_cloud_day` d + 1 pins the clock's day to d (rf's Bliss: day 0, so 1); 0 the world's.
fn bc_drift() -> f32 {
    if look_opt(OPT_CLOUD_CLOCK, 1.0) > 1.5 {
        return scene.light.z / 6.0;
    }
    var clock = scene.sky_event.w;
    let day = look_opt(OPT_CLOUD_DAY, 0.0);
    if day >= 1.0 {
        clock = clock % 24000.0 + f32(u32(day - 1.0) % 100u) * 24000.0;
    }
    return clock / 6.0;
}
// Its noise texture's channels in ours: R a smooth noise low in its range (mean 0.236, 5 / 95 % at
// 0.008 / 0.455), B a smooth one about the middle (0.5, sd 0.18); measured on it, 11-25. Our
// value noise (cell = 1.67 x its half-correlation) mapped to the same spread.
fn bc_value2(q: vec2<f32>, k: i32) -> f32 {
    let i = vec2<i32>(floor(q));
    let f = fract(q);
    let u = f * f * (3.0 - 2.0 * f);
    // Adjacent corners share the layer and differ by one prime per axis.
    let lo = bitcast<vec2<u32>>(i) * vec2(73856093u, 19349663u);
    let x = lo.x ^ (bitcast<u32>(k) * 83492791u);
    let x1 = (lo.x + 73856093u) ^ (bitcast<u32>(k) * 83492791u);
    let a = mix(noise_hash(x ^ lo.y), noise_hash(x1 ^ lo.y), u.x);
    let b = mix(noise_hash(x ^ (lo.y + 19349663u)), noise_hash(x1 ^ (lo.y + 19349663u)), u.x);
    return mix(a, b, u.y);
}
// The spreads fitted to its texture's (value noise's own: 0.215 in 2D, 0.185 in 3D): at 0.717 and
// the raw 2D noise the low layer stood on 0.36 of the sky against its 0.29, 0.17 of it still cloud
// after the grain against its 0.11 (a simulation over its texture, 11-25; lkmxBC1's noon was one
// grey-beige cover).
fn bc_r(q: vec2<f32>, cell: f32) -> f32 {
    return max(0.235 + (bc_value2(q / cell, 3) - 0.5) * 0.62, 0.0);
}
// Layer 0's small field with fine octaves (`base:look_cloud_small` 2, measuring, cm 11-28): 3 octaves at 0.5 from
// 1.2 x the cell, turned. Its texture's R holds 0.051 / 0.015 of its variance at 128-64 / 64-32 m where one octave
// holds 0.006 / 0.002, and that fine part is what rounds Bliss's low puffs into compact cauliflower clumps: with it
// swapped in, ours went from strings to Bliss's puffs (topmaps_l0_terms, its texture read locally). This gives
// 0.060 / 0.010 there, layer 0's patches 443 / 311 a 4 km window at y 265 / 290 (Bliss 457 / 307), cover 0.066
// (0.064) (smallfbm.py).
fn bc_rf(q: vec2<f32>, cell: f32) -> f32 {
    var p = q / (cell * 1.2);
    var s = 0.0;
    var w = 1.0;
    for (var o = 0; o < 3; o++) {
        s += w * (bc_value2(p, 3 + o * 7) - 0.5);
        w *= 0.5;
        p = vec2(0.8 * p.x - 0.6 * p.y, 0.6 * p.x + 0.8 * p.y) * 2.0 + vec2(17.3);
    }
    // sqrt(1 + 0.25 + 0.0625) = 1.1456
    return max(0.235 + s / 1.1456 * 0.62, 0.0);
}
fn bc_b(q: vec2<f32>, cell: f32) -> f32 {
    return clamp(0.5 + (bc_value2(q / cell, 11) - 0.5) * 0.843, 0.0, 1.0);
}
// Its B channel as the clouds read it, fractal (`base:look_cloud_fbm`, 1 as made; 2 `bc_b`): the
// texture holds detail down to a texel (about 195 blocks at the altostratus's /100000, 15 at its
// /7500), where one octave of value noise is smooth inside its cell, so our sheets and cumulus came
// out as soft round blobs where Bliss's break into ragged streaks and wisps (cs3 "little of the thin
// high layer", mb's dawn west). Its spectrum by octave band (alto.py, 11-28, the texture read
// locally): 0.027 0.126 0.370 0.355 0.092 0.024 0.005 of the variance from 256 down to 2 texels;
// 4 octaves at 0.5 from 1.2 x the old cell give 0.031 0.134 0.336 0.359 0.106 0.027 0.006 (one
// octave 0.034 0.097 0.370 0.434 0.052 0.007 0.003), the same spread (sd 0.181), the altostratus's
// cover unchanged (0.31 of the plane over 0.01 against Bliss's 0.31).
fn bc_bf(q: vec2<f32>, cell: f32) -> f32 {
    return bc_bfk(q, cell, 0.874);
}
// `k` the spread: 0.874 matches the texture's sd (0.181), but its low tail is thinner than our
// fractal's (p2 0.149 against 0.133), and the low cumulus grows where the large field is low
// (|2 large - 1.2|): over six 4 km windows at y 290 (cumswap2.py, 11-28, its texture read locally)
// Bliss's layer 0 covers 0.017 of the plane in patches of 4.5 cells, ours at 0.874 0.029 in 5.5,
// at 0.74 0.017 in 4.5 (`base:look_cloud_fbm` 3, measuring). Over 150 windows Bliss's is 0.025: layer 0
// takes 0.81 (`bc_coverage`).
fn bc_bfk(q: vec2<f32>, cell: f32, k: f32) -> f32 {
    if abs(look_opt(OPT_CLOUD_FBM, 1.0) - 2.0) < 0.5 {
        return bc_b(q, cell);
    }
    var p = q / (cell * 1.2);
    var s = 0.0;
    var w = 1.0;
    for (var o = 0; o < 4; o++) {
        s += w * (bc_value2(p, 11 + o * 7) - 0.5);
        w *= 0.5;
        p = vec2(0.8 * p.x - 0.6 * p.y, 0.6 * p.x + 0.8 * p.y) * 2.0 + vec2(17.3);
    }
    // sqrt(1 + 0.25 + 0.0625 + 0.015625) = 1.1524; x 0.874 to the texture's 0.181.
    return clamp(0.5 + s / 1.1524 * k, 0.0, 1.0);
}
// The surface and the focused light on the floor use the same three wavelengths.
fn wave_samples(p_in: vec2<f32>, t: f32) -> vec4<f32> {
    let cell = 23.4 / 512.0;
    return wave_taps(p_in, t, max(bc_b(p_in / 600.0, cell), 0.1));
}
fn wave_taps(p_in: vec2<f32>, t: f32, large: f32) -> vec4<f32> {
    let cell = 23.4 / 512.0;
    let a = 2.39996;
    let rot = mat2x2<f32>(cos(a), sin(a), -sin(a), cos(a));
    // Fixed rotations and wavelengths. Keep the three independent samples visible
    // to the compiler instead of dynamically indexing a local array per ripple.
    let phase = vec2(large * 0.5 + t * 0.035);
    let p1 = rot * p_in;
    let p2 = rot * p1;
    let p3 = rot * p2;
    return vec4(bc_b(p1 / vec2(48.0, 12.0) + phase, cell),
                bc_b(p2 / vec2(12.0, 48.0) + phase, cell),
                bc_b(p3 / 32.0 + phase, cell), large);
}
// Bliss's caustics (waterBump.glsl's waterCaustics, method only), where the land is lit from the
// physical sky (the water's floor, `water()`, and the beams under water, `water_view_bliss`-style march): the floor point slid along the light to the y = 0 plane, the same three turned taps
// of its wave noise as `wave_bliss_height`, each folded to ((|2n - 1| x 2 - 1)^2), and
// exp((1 + 5 sqrt(large)) x (mean - 0.5)): broad soft patches that darken as well as brighten,
// drift with the waves and lean with the sun.
fn caustics_bliss(w: vec3<f32>) -> f32 {
    let l = light_dir();
    let p = (w - l / select(l.y, -1e-3, abs(l.y) < 1e-3) * w.y).xz;
    let samples = wave_samples(p, scene.params.w);
    let f = abs(abs(samples.xyz * 2.0 - 1.0) * 2.0 - 1.0);
    return exp((1.0 + 5.0 * sqrt(samples.w)) * (dot(f, f) / 3.0 - 0.5));
}
fn bc_r3(p: vec3<f32>, cell: vec2<f32>) -> f32 {
    return max(0.235 + (noise3(vec3(p.x / cell.x, p.y / cell.y, p.z / cell.x)) - 0.5) * 0.725, 0.0);
}
// The grain as its texture holds it, fractal: one octave of value noise has its spectrum's body (Bliss's
// R / G by band from 256 to 2 texels 0.010 0.150 0.519 0.262 0.045 0.014 0.001, one octave at the cell
// 0.031 0.126 0.506 0.311 0.017 0.005 0.003; erospec.py, 11-28, the texture read locally) but too
// little below 32 texels, and nothing finer than its cell, so its rims came out smooth and wormy along
// the grid where Bliss's break into lobes and cloudlets. 3 octaves at 0.5 from 1.2 x the cell, each
// turned, the same spread: 0.041 0.135 0.477 0.264 0.067 0.012 0.002, and offline at y 290 the rims'
// perimeter / area 0.244 -> 0.273 (Bliss 0.288; erode2.py).
fn bc_r3f(p: vec3<f32>, cell: vec2<f32>) -> f32 {
    var x = p.x / (cell.x * 1.2);
    var y = p.y / (cell.y * 1.2);
    var z = p.z / (cell.x * 1.2);
    var s = 0.0;
    var w = 1.0;
    // `base:look_cloud_fbm` 5: the octaves fine in x and z only, y at the first's scale (Bliss's grain is two
    // 2D slices mixed in y, no vertical detail under their 17 / 6 block spacing; ours doubled y each octave,
    // ragged bases and loose bits: the researcher's bliss_source_diff section 8, 11-29). For the A/B.
    let ys = select(2.0, 1.0, abs(look_opt(OPT_CLOUD_FBM, 1.0) - 5.0) < 0.5);
    for (var o = 0; o < 3; o++) {
        s += w * (noise3(vec3(x, y + f32(o) * 31.7, z)) - 0.5);
        w *= 0.5;
        let xr = 0.8 * x - 0.6 * z;
        z = 0.6 * x + 0.8 * z;
        x = xr * 2.0 + 17.3;
        y *= ys;
        z = z * 2.0 + 9.1;
    }
    // sqrt(1 + 0.25 + 0.0625) = 1.1456
    return max(0.235 + s / 1.1456 * 0.725, 0.0);
}
// A cumulus layer's 2D cover at world x, z `q`, before its slab's ramps and the weather's cover (cloudCov):
// layer 0 from blobs about 120 blocks (its R at 500 of its sample space) grouped by a 900-block field,
// layer 1 from 450-block ones in a 1800-block field. Worked out from the value noise: the cover map's
// fill (`fs_cloud_cover`) and past its edge.
fn bc_cover_raw(layer: u32, q: vec2<f32>) -> f32 {
    let m = bc_drift();
    if layer == 0u {
        var large = 0.0;
        var small = 0.0;
        if bliss_noise_cov() {
            large = bn_tex((q + m) / 4.0 / 5000.0).b;
            small = bn_tex((q - m) / 4.0 / 500.0).r;
        } else {
            // Spread 0.81 (cover20.py, 11-28, 150 random 4 km windows over its texture read locally): layer 0's
            // plane cover at y 290 Bliss 0.025 (p10 / 50 / 90 0.012 0.022 0.044, patches 5.6 cells), ours at
            // 0.874 0.031 (0.012 0.028 0.051, 6.1), at 0.81 0.025 (0.009 0.022 0.041, 5.4); at y 265 0.063 /
            // 0.074 / 0.063. The six windows behind 0.74 had put Bliss's at 0.017. Pin 3 keeps 0.74.
            large = bc_bfk(q + m, 912.0, select(0.81, 0.74, abs(look_opt(OPT_CLOUD_FBM, 1.0) - 3.0) < 0.5));
            if look_opt(OPT_CLOUD_SMALL, 1.0) > 1.5 {
                small = bc_rf(q - m, 117.0);
            } else {
                small = bc_r(q - m, 117.0);
            }
        }
        return abs(large * 2.0 - 1.2) * 0.5 - (1.0 - small);
    }
    var large = 0.0;
    var small = 0.0;
    if bliss_noise_cov() {
        large = bn_tex(-(q.yx + m * 2.0) / 4.0 / 10000.0).b;
        small = bn_tex(-(q.yx - m * 2.0) / 4.0 / 2500.0).b;
    } else {
        large = bc_bf(-(q.yx + m * 2.0), 1823.0);
        small = bc_bf(-(q.yx - m * 2.0), 456.0);
    }
    return abs(large - 0.8) - small;
}
// The cover map (`client::cloud_cover`, `fs_cloud_cover`, cloud-cost 12-05): the trace's every step read each
// layer's cover five times (its point, three light taps and the high layer's), each 5 (layer 0) or 8 (layer 1)
// value-noise reads of four hashes, and the sky map, the frame look and the shadow map the same. Filled once a
// frame around the eye, 512 x 512: r layer 0 at 16 blocks a texel, g layer 1 at 32, b and a the same at 32 and 64
// (twice the span: 8 and 16 km for layer 0), each snapped to its own texels; past them the noise as before. Its
// value noise is smooth inside cells of 117 blocks and more, so a bilinear tap at 16 blocks is within ~4e-3 of
// the noise (the dither's grain is far coarser; at 1024 x 1024 and half the texels, cc14 / lap14, the picture was
// the same as the noise's, but the fill cost the laptop 0.7-0.9 ms). `base:look_cloud_cover_map` 0.5: the noise
// everywhere and no fill, for the A/B.
const BC_COVER_SIZE: f32 = 512.0;
const BC_COVER_TEXEL: vec4<f32> = vec4(16.0, 32.0, 32.0, 64.0);
fn bc_cover_map_on() -> bool {
    return scene.upscale.y > 0.5 && look_opt(OPT_CLOUD_COVER_MAP, 1.0) > 0.75;
}
// Channel `k`'s centre (absolute x, z), on its own texels.
fn bc_cover_centre(k: u32) -> vec2<f32> {
    let t = BC_COVER_TEXEL[k];
    return floor(atmosphere_eye().xz / t) * t;
}
// Channel `k`'s texel at map uv `uv` (texel centres at (i + 0.5) / size): its world x, z.
fn bc_cover_at(k: u32, uv: vec2<f32>) -> vec2<f32> {
    return bc_cover_centre(k) + (uv - 0.5) * BC_COVER_TEXEL[k] * BC_COVER_SIZE;
}
fn bc_cover_read(layer: u32, q: vec2<f32>) -> f32 {
    if bc_cover_map_on() {
        let tex = u32(scene.upscale.y) - 1u;
        // One texel and a half in from the edge, so the bilinear tap never reads the clamped border.
        let inner = 0.5 - 1.5 / BC_COVER_SIZE;
        let near = (q - bc_cover_centre(layer)) / (BC_COVER_TEXEL[layer] * BC_COVER_SIZE);
        if all(abs(near) < vec2(inner)) {
            let v = textureSampleLevel(textures[tex], linear_clamp, near + 0.5, 0.0);
            return select(v.g, v.r, layer == 0u);
        }
        let far = (q - bc_cover_centre(layer + 2u)) / (BC_COVER_TEXEL[layer + 2u] * BC_COVER_SIZE);
        if all(abs(far) < vec2(inner)) {
            let v = textureSampleLevel(textures[tex], linear_clamp, far + 0.5, 0.0);
            return select(v.a, v.b, layer == 0u);
        }
    }
    return bc_cover_raw(layer, q);
}
// The map's texel at `uv`: each channel's raw cover at its own world point.
fn bc_cover_fill(uv: vec2<f32>) -> vec4<f32> {
    return vec4(
        bc_cover_raw(0u, bc_cover_at(0u, uv)),
        bc_cover_raw(1u, bc_cover_at(1u, uv)),
        bc_cover_raw(0u, bc_cover_at(2u, uv)),
        bc_cover_raw(1u, bc_cover_at(3u, uv)));
}
// A cumulus layer's cover at world point `w` (absolute y), ramped in its slab (cloudCov).
// Sample the same fronts for the lower cloud deck, cloud shadows and
// precipitation. Fade before the texture edge, so recentering is invisible.
fn storm_cell(rel: vec2<f32>) -> vec4<f32> {
    let m = scene.storm_map;
    if m.x < 0.5 {
        return vec4(0.0);
    }
    let range = dot(rel, rel);
    if range >= 950.0 * 950.0 {
        return vec4(0.0);
    }
    let cell = textureSampleLevel(textures[u32(m.x) - 1u], linear_clamp, (rel - m.zw) / abs(m.y), 0.0);
    let fade = 1.0 - smoothstep(680.0 * 680.0, 950.0 * 950.0, range);
    let banks = (cell.r * 255.0 - 128.0) / 127.0;
    return vec4(vec3(banks, cell.gb) * fade, max(SEA_LEVEL, cell.a * 510.0));
}

// Sample the same advected volume for cloud erosion, shadow rays,
// precipitation strips and shafts. The map supplies the slow-moving
// fronts. Coordinates here are absolute, including the floating origin.
// The wind tilts the falling column below the deck. Limit the tilt so
// sudden gusts cannot pull the shaft away from its source.
fn weather_body(w: vec3<f32>) -> f32 {
    let wind = wind_now();
    let tilt = wind * inverseSqrt(144.0 + 4.0 * dot(wind, wind));
    let fall = max(BC_L0 - w.y, 0.0);
    let uv = w.xz - 0.32 * scene.weather_flow.xy - tilt * fall;
    let q = vec3(0.8 * uv.x + 0.6 * uv.y, w.y, 0.8 * uv.y - 0.6 * uv.x);
    return smoothstep(0.19, 0.68, noise3(q / vec3(63.0, 38.0, 63.0)));
}

// Rain and snow form in the lower cloud. Higher storm towers hold
// condensate, not free-falling streaks. The source fades inside the
// deck, even when weather is forced or the cloud pass is disabled.
fn precipitation_volume(w: vec3<f32>, cell: vec4<f32>) -> f32 {
    if w.y >= BC_L0 + 60.0 {
        return 0.0;
    }
    let body = weather_body(w);
    let source = BC_L0 + 8.0 + 22.0 * body + 12.0 * cell.b;
    let ceiling = 1.0 - smoothstep(source - 20.0, source + 18.0, w.y);
    return ceiling * mix(0.48, 1.10, body);
}

// The sky-occlusion tap is directly above the density sample. Reuse its
// horizontal cover and storm texture while evaluating both vertical profiles.
fn bc_column(layer: u32, w: vec3<f32>) -> vec3<f32> {
    let xz = w.xz;
    var front = vec2(0.0);
    if layer == 0u && scene.storm_map.y > 0.0 {
        front = storm_cell(xz - atmosphere_eye().xz).gb;
        // Above the deck only a charged tower can contribute. The roof
        // tap shares this column and is always higher than its main tap.
        if w.y >= BC_L0 + BC_WIDTH && front.y <= 0.60 {
            return vec3(0.0, front);
        }
    }
    return vec3(bc_cover_read(layer, xz), front);
}

fn bc_coverage(layer: u32, w: vec3<f32>, column: vec3<f32>) -> f32 {
    let r = bc_rain();
    if layer == 0u {
        // `base:look_cloud_l0` 0: the lower layer off, as Bliss with CloudLayer0 undefined (a measuring
        // pin for the cloud split, 11-27).
        if fantasy_opt(OPT_CLOUD_L0) < 0.5 {
            return 0.0;
        }
        let lo = BC_L0;
        let hi = BC_L0 + BC_WIDTH;
        let front = column;
        // The shelf precedes the rain curtain. Local cover already
        // includes the darkening at the observer.
        let shelf = max(front.g, front.b);
        // A travelling shower contributes at most 0.6 to the shelf.
        // Only the charged part can push above the ordinary cloud top.
        let charge = smoothstep(0.60, 0.98, front.b);
        if w.y >= hi && charge <= 0.0 {
            return 0.0;
        }
        let structure = column.x;
        let cov = structure + max(shelf - r, 0.0) * 0.54 + front.b * 0.12;
        let l = min(min(cov + bc_cover(0u), clamp(hi - w.y, 0.0, 1.0)), 1.0 - clamp(lo - w.y, 0.0, 1.0));
        let top = max(w.y - (hi - 75.0), 0.0) / 200.0 + max(w.y - (hi - 10.0), 0.0) / 15.0;
        // Let dense columns hang lower. A flat base and saturated cover
        // used to erase almost all of the deck's shape during a storm.
        // Use the same field for camera rays, shadows and the sky map.
        let core_k = smoothstep(-0.60, 0.10, cov);
        let bottom = lo + mix(29.0, 6.0, core_k);
        let base = max(bottom - w.y, 0.0) / 39.0;
        let storm_deck = min(l, mix(0.63, 0.97, core_k));
        let deck = max(mix(l, storm_deck, r) - top - base, 0.0);
        if charge <= 0.0 || w.y < hi - 48.0 {
            return deck;
        }
        let plume = smoothstep(0.15, 0.74, structure);
        let summit = hi + (BC_TOWER_TOP - hi) * charge * (0.48 + 0.52 * plume);
        let taper = 1.0 - smoothstep(summit - 42.0, summit, w.y);
        let core = charge * smoothstep(hi - 48.0, hi - 14.0, w.y) * taper;
        return max(deck, core * (0.44 + 0.52 * plume));
    }
    // `base:look_cloud_l1` 0: the upper layer off, as Bliss with CloudLayer1 undefined (a measuring
    // pin for the cloud split, 11-27).
    if fantasy_opt(OPT_CLOUD_L1) < 0.5 {
        return 0.0;
    }
    let lo = BC_L1;
    let hi = BC_L1 + BC_WIDTH;
    let cov = column.x;
    let l = min(min(cov + bc_cover(1u) - 0.5, clamp(hi - w.y, 0.0, 1.0)), 1.0 - clamp(lo - w.y, 0.0, 1.0));
    let top = max(w.y - (hi - 75.0), 0.0) / 200.0 + max(w.y - (hi - 10.0), 0.0) / 15.0;
    let base = max(lo + 15.5 - w.y, 0.0) / 50.0;
    return max(l - top * top - base * (1.0 - r), 0.0);
}
fn bc_erosion(p: vec3<f32>, cell: vec2<f32>, fractal: bool) -> f32 {
    // A select evaluates both noise functions, including three octaves
    // which the coarser light and shadow taps never use.
    if fractal {
        return bc_r3f(p, cell);
    }
    return bc_r3(p, cell);
}

// Its density there (GetCumulusDensity, cloudVol): the cover worn by fine grain where it is thin,
// the tops leaning with height; `lod` 0 the light taps' and the shadows' (one octave), 1 the view's.
fn bc_cumulus(layer: u32, w: vec3<f32>, lod: u32) -> f32 {
    // Both coverage ramps are identically zero outside this range,
    // including light taps outside the cloud and the one-block lower skirt.
    let base_y = select(BC_L1, BC_L0, layer == 0u);
    let ceiling = select(base_y + BC_WIDTH, BC_TOWER_TOP, layer == 0u && scene.storm_map.y > 0.0);
    if w.y >= ceiling || w.y <= base_y - 1.0 {
        return 0.0;
    }
    return bc_sample_column(layer, w, lod, bc_column(layer, w));
}

fn bc_sample_column(layer: u32, w: vec3<f32>, lod: u32, column: vec3<f32>) -> f32 {
    var cov = bc_coverage(layer, w, column);
    if cov <= 0.001 {
        return 0.0;
    }
    let lo = select(BC_L1, BC_L0, layer == 0u);
    let hi = lo + BC_WIDTH;
    // The lower layer's billows can only reduce coverage. Reject an
    // already empty light tap before the 3D weather noise (bound below).
    let textured = bliss_noise_ero();
    if lod == 0u && !textured && cov <= 0.012 {
        return 0.0;
    }
    // Carve billows between the broad cover map and the fine erosion.
    // Rotate the lattice off the cover axes. Keep this octave in the
    // light and ground shadow taps so hollows admit light from above.
    if layer == 0u {
        let valley = 1.0 - weather_body(w);
        let skirt = 1.0 - smoothstep(lo + 12.0, lo + 60.0, w.y);
        // Let the densest storm columns stay connected. Only erode
        // existing cover so the empty-space rejection still holds.
        // Carve the top as well as the base. Taper the effect before
        // charged towers so there is no gap at the slab boundary.
        let crown = smoothstep(hi - 48.0, hi - 8.0, w.y) * (1.0 - smoothstep(hi - 8.0, hi + 6.0, w.y));
        cov *= 1.0 - valley * (0.23 + 0.48 * skirt + 0.44 * crown);
    }
    // Its grain: about 0.7 blocks a texel in the low layer (1.4 in the high), slices 17 blocks apart.
    let c1 = select(vec2(43.2, 34.6), vec2(21.6, 17.3), layer == 0u);
    // The view's grain fractal (`bc_r3f`, 3 octaves), as made since 11-29: one octave's
    // |noise - k| traced its contours as closed loops round each lattice point, ring-shaped wisps on
    // thin cloud edges that Bliss's texture doesn't make (cmd d09, cmr rings_zoom). `base:look_cloud_fbm`
    // 0: one octave (before), for A/Bs.
    let fbm = look_opt(OPT_CLOUD_FBM, 1.0);
    let frac = lod > 0u && fbm > 0.5 && abs(fbm - 2.0) >= 0.5;
    // Single-octave value noise is at most 0.5975 after remapping.
    // For coverage <= 0.012 the minimum erosion is
    // 0.5 * (1 - 0.5975)^4 * (1 - 0.012)^2 > 0.012.
    if !textured && !frac && cov <= 0.012 {
        return 0.0;
    }
    var p = w;
    p.x -= bc_drift() * 0.25;
    p.z -= bc_drift() * 0.25;
    let lean = pow(max(w.y - (lo + 20.0), 0.0) / 20.0, 1.5) * 4.0;
    p.x += lean;
    p.z += lean;
    if textured {
        // Its samples: x and z in quarter blocks, y in 192ths; layer 0 at x200 and x600, layer 1 at x100 and x450.
        let sp = vec3(p.x / 4.0, w.y / 192.0, p.z / 4.0);
        var nb = (1.0 - bn_density(sp * select(100.0, 200.0, layer == 0u), false)) * sqrt(1.0 - cov);
        if lod > 0u {
            // As in the procedural path, the second tap can only erode
            // more. Keep the same fourth power and rounding as below.
            let nb2 = nb * nb;
            if nb >= 0.0 && nb2 * nb2 * 0.5 >= cov {
                return 0.0;
            }
            nb += abs(bn_density(sp * select(450.0, 600.0, layer == 0u), false) - (1.0 - clamp((hi - w.y) / 100.0, 0.0, 1.0))) * 0.75 * (1.0 - cov);
        }
        nb = nb * nb;
        return max(cov - nb * nb * 0.5, 0.0);
    }
    var n = (1.0 - bc_erosion(p, c1, frac)) * sqrt(1.0 - cov);
    if lod > 0u {
        // Fine erosion only increases the fourth power subtracted from
        // coverage. A sample already eroded away cannot become visible.
        let n2 = n * n;
        if n >= 0.0 && n2 * n2 * 0.5 >= cov {
            return 0.0;
        }
        let c2 = select(vec2(9.6, 7.7), vec2(7.2, 5.8), layer == 0u);
        let q = p + vec3(71.0, 0.0, 37.0);
        n += abs(bc_erosion(q, c2, frac) - (1.0 - clamp((hi - w.y) / 100.0, 0.0, 1.0))) * 0.75 * (1.0 - cov);
    }
    n = n * n;
    return max(cov - n * n * 0.5, 0.0);
}
// The altostratus at world point `w` (GetAltostratusDensity): broad sheets (4.5 km) cut by
// 340-block patches.
fn bc_alto(w: vec3<f32>) -> f32 {
    let m = bc_drift() * 0.25;
    let tex = bliss_noise_on();
    // A branch, not `select`: select evaluates both sides, and without the texture `bn_tex` read
    // textures[0xffffffff] (the GPU lost the device on the 5090, hl / cw2 11-28).
    var large = 0.0;
    if tex {
        large = 1.0 - bn_tex((w.xz + m) / 100000.0).b;
    } else {
        large = 1.0 - bc_bf(w.xz + m, 4557.0);
    }
    large = max(large + bc_cover(2u) - 0.7, 0.0);
    // The medium octave only subtracts from the high cloud.
    if large == 0.0 {
        return 0.0;
    }
    // Above this coverage the medium band has exactly zero weight.
    if large >= 1.5 {
        return large * large;
    }
    var medium = 0.0;
    if tex {
        medium = 1.0 - bn_tex((w.xz - m) / 7500.0 + vec2(-large, 1.0 - large) / 5.0).b;
    } else {
        medium = 1.0 - bc_bf(w.xz - m + vec2(-large, 1.0 - large) * 1500.0, 342.0);
    }
    let shape = max(large - medium * 0.4 * clamp(1.5 - large, 0.0, 1.0), 0.0);
    return shape * shape;
}
// The sun through them at camera-relative `rel`: each layer's density where the light crosses a
// plane in it, summed. Bliss has two: the land's (GetCloudShadow: the upper layer's plane 50 above
// its base, exp2(-100 s^2)) and the fog's (GetCloudShadow_VLFOG: 30 above, exp(-100 s^2)).
// Bliss's clouds are on (`scene.soft_clouds.x`: the engine traces them, `core:soft_clouds`): with
// them off, as Bliss with VOLUMETRIC_CLOUDS off, nothing of them anywhere: no shadow on the land or in
// the fog, none in the sky map or the sky's averages. Their shadow and their share of the light had
// stayed on with no cloud drawn, so a rain at noon (cover 1.1) put the sun out entirely where Bliss's
// rain stays sunlit (b0/b1 cherry_rain, 11-26).
fn bc_on() -> bool {
    return scene.soft_clouds.x > 0.5;
}
// The cloud shadow's planes, filled once a frame (`bc_shadow_fill`, the engine's `client::cloud_shadow`
// map about the camera): each layer's density where the sun's ray meets its plane is a function of that
// plane's x and z alone, so the map holds it per plane (r layer 0 at +30, g layer 1 at +50, b layer 1 at
// +30 for the fog, a the altostratus) and a pixel or a fog step reads a tap a plane where it worked out the
// three layers' noise (~130 hashes; the 5090 at Medium: the fog +0.74 ms, the world +0.43, cc1 12-04).
// Each plane its own span (`BC_MAP_SPAN`): a low sun's ray meets the upper ones kilometres off (at 4 km for
// all, a sunset's and an afternoon rain's fell past the map everywhere, cc2), and their noise is coarser
// (layer 1's grain 43 blocks, the altostratus's sheets 340-4557). Past a plane's span, or above the low
// plane, that plane's noise as before: the same values, so no edge. Off in the passes drawn before the map
// (`BC_MAP_OFF`: the frame look, the sky map) and in its own fill.
const BC_MAP_SPAN = vec4<f32>(4096.0, 8192.0, 8192.0, 32768.0);
var<private> BC_MAP_OFF: bool = false;
fn bc_map_on() -> bool {
    return !BC_MAP_OFF && scene.cloud_shadow.x > 0.5 && look_opt(OPT_CLOUD_SHADOW_MAP, 1.0) > 0.5;
}
// Where each plane's map is centred, camera-relative: the plane point of the sun's ray through the eye
// (`h` the plane's height). Centred on the eye's own x, z, a low sun's plane points all fell off the maps
// (at 250 / 0.05 the low plane is 5 km out along the sun) and back to the noise: the laptop's vista at
// 12000 paid 13 ms for the shadow (cc11, 12-05). Around this point the scene's own lie within a span.
fn bc_map_centre(h: f32) -> vec2<f32> {
    return bc_projection(light_dir()).xz * (h - scene.eye.y);
}
// A thin cloud sheet projected onto the ground moves as 1/sin(elevation).
// Ease into a finite slope near the horizon, where a tiny sun rotation
// can otherwise sweep a shadow across an island. All three map users and
// the off-map noise lookup must project through the same point.
fn bc_projection(l: vec3<f32>) -> vec3<f32> {
    let y = abs(l.y);
    let d = max(0.36 - y, 0.0);
    let slope = l.xz / (y + d * d / 0.72);
    return vec3(slope.x, sign(l.y), slope.y);
}
// One texel of the map at `uv`: each plane's density over its own span about the camera.
fn bc_shadow_fill(uv: vec2<f32>) -> vec4<f32> {
    let e = atmosphere_eye() * vec3(1.0, 0.0, 1.0);
    let q = uv - 0.5;
    let c0 = bc_map_centre(BC_L0 + 30.0);
    let c1 = bc_map_centre(BC_L1 + 50.0);
    let c2 = bc_map_centre(BC_L1 + 30.0);
    let c3 = bc_map_centre(BC_ALTO);
    let p0 = vec3(q.x * BC_MAP_SPAN.x + c0.x, BC_L0 + 30.0, q.y * BC_MAP_SPAN.x + c0.y) + e;
    let p1 = vec3(q.x * BC_MAP_SPAN.y + c1.x, BC_L1 + 50.0, q.y * BC_MAP_SPAN.y + c1.y) + e;
    let p2 = vec3(q.x * BC_MAP_SPAN.z + c2.x, BC_L1 + 30.0, q.y * BC_MAP_SPAN.z + c2.y) + e;
    let p3 = vec3(q.x * BC_MAP_SPAN.w + c3.x, BC_ALTO, q.y * BC_MAP_SPAN.w + c3.y) + e;
    return vec4(
        bc_cumulus(0u, p0, 0u) * bc_density(0u),
        bc_cumulus(1u, p1, 0u) * bc_density(1u),
        bc_cumulus(1u, p2, 0u) * bc_density(1u),
        bc_alto(p3));
}
fn bc_shadow_of(rel: vec3<f32>, fog: bool) -> f32 {
    if !bc_on() {
        return 1.0;
    }
    // No map this frame: the Cloud shadows row off (`core:cloud_shadows`; every preset has it on, `look_on`).
    // Off means none, the cheapest way. The Bliss path had gone on working the shadow out from the noise per
    // pixel and fog step without its map, so the row cost +7-12 ms off on the laptop (farcost lfx2, 12-04).
    if scene.cloud_shadow.x < 0.5 {
        return 1.0;
    }
    let l = light_dir();
    // The final blend is exactly unshadowed at the sun/moon handover.
    if abs(l.y) <= 0.015 {
        return 1.0;
    }
    let w = rel + atmosphere_eye();
    let along = bc_projection(l);
    let h1 = BC_L1 + select(50.0, 30.0, fog);
    let alto_k = 0.1 * (1.0 - abs(l.y));
    // Each plane from the map where its point is on it, else from the noise. Each layer on its own:
    // under its plane the sun's ray meets the plane (the map); in its slab above the plane, the noise
    // at the point itself (as before, `max(.., 0)`); over its slab's top nothing (its coverage is 0
    // there, `bc_coverage`). The altostratus has no height: its plane point always (cc9: a fog step
    // over the low plane, looking up or marched to the sky's span behind a cloud, took all three
    // layers' noise; the laptop's fog +1.7 ms at sunset and in rain).
    let on = bc_map_on();
    var u0 = vec2(-1.0);
    var u1 = vec2(-1.0);
    var u2 = vec2(-1.0);
    if on {
        // Each map is centred on the eye projected to that plane.
        // Subtract the two projections once in camera space (as in bc_ray).
        let offset = rel.xz - along.xz * rel.y;
        let margin = 0.5 / max(scene.cloud_shadow.y, 1.0);
        if w.y <= BC_L0 + 30.0 {
            u0 = bc_map_in(offset / BC_MAP_SPAN.x + 0.5, margin);
        }
        if w.y <= h1 {
            u1 = bc_map_in(offset / select(BC_MAP_SPAN.y, BC_MAP_SPAN.z, fog) + 0.5, margin);
        }
        let alto = select(offset, rel.xz - along.xz * (BC_ALTO - scene.eye.y), w.y > BC_ALTO);
        u2 = bc_map_in(alto / BC_MAP_SPAN.w + 0.5, margin);
    }
    // When all three projections fit, overlap the independent reads for
    // terrain and water. Preserve the same UV arithmetic and channel choices.
    if min(u0.x, min(u1.x, u2.x)) >= 0.0 {
        let tex = u32(scene.cloud_shadow.x) - 1u;
        let low = textureSampleLevel(textures[tex], linear_clamp, u0, 0.0).r;
        let mid = textureSampleLevel(textures[tex], linear_clamp, u1, 0.0);
        let high = textureSampleLevel(textures[tex], linear_clamp, u2, 0.0).a;
        let total = clamp(low + select(mid.g, mid.b, fog) + high * alto_k, 0.0, 1.0);
        let shade = select(exp2(total * total * -100.0), exp(total * total * -100.0), fog);
        return mix(1.0, shade, smoothstep(0.015, 0.12, abs(l.y)));
    }
    var s = 0.0;
    if u0.x >= 0.0 {
        s += textureSampleLevel(textures[u32(scene.cloud_shadow.x) - 1u], linear_clamp, u0, 0.0).r;
    } else if !(on && w.y >= BC_L0 + BC_WIDTH) {
        s += bc_cumulus(0u, w + along * max(BC_L0 + 30.0 - w.y, 0.0), 0u) * bc_density(0u);
    }
    if u1.x >= 0.0 {
        let p1 = textureSampleLevel(textures[u32(scene.cloud_shadow.x) - 1u], linear_clamp, u1, 0.0);
        s += select(p1.g, p1.b, fog);
    } else if !(on && w.y >= BC_L1 + BC_WIDTH) {
        s += bc_cumulus(1u, w + along * max(h1 - w.y, 0.0), 0u) * bc_density(1u);
    }
    // As in the fog ray, the high layer cannot add to saturated coverage.
    if s >= 1.0 {
        s = 1.0;
    } else if u2.x >= 0.0 {
        s += textureSampleLevel(textures[u32(scene.cloud_shadow.x) - 1u], linear_clamp, u2, 0.0).a * alto_k;
    } else {
        s += bc_alto(w + along * max(BC_ALTO - w.y, 0.0)) * alto_k;
    }
    s = clamp(s, 0.0, 1.0);
    // Soften the handover when the active light flips from sun to moon.
    let shade = select(exp2(s * s * -100.0), exp(s * s * -100.0), fog);
    return mix(1.0, shade, smoothstep(0.015, 0.12, abs(l.y)));
}
// `bc_shadow_of(dir * t, true)` along the eye's ray `dir` (unit, camera relative) for the one fog's march: each
// plane's map uv is a + b t on the ray, worked out once (`bc_ray`), as `sun_ray` does for the sun's maps
// (effects-cost 12-05). Where the ray leaves a map it falls back to the noise as `bc_shadow_of` does.
struct BcRay {
    dir: vec3<f32>,
    along: vec3<f32>,
    // Plane 0 (the low cumulus), plane 1 (the high's fog plane), the altostratus under it and over it.
    b0: vec2<f32>,
    b1: vec2<f32>,
    b2: vec2<f32>,
    a2o: vec2<f32>,
    b2o: vec2<f32>,
    alto_k: f32,
    shadow_fade: f32,
    margin: f32,
    // The frame's switches, read once a ray (fog-cloud-shadow 12-05): the clouds and their map on (`live`), the
    // map's planes on (`on`), its texture and the measuring pin `base:look_fog_cost`.
    live: bool,
    on: bool,
    tex: u32,
    pin: u32,
}
fn bc_ray(dir: vec3<f32>) -> BcRay {
    let l = light_dir();
    let along = bc_projection(l);
    // bc_map_centre(h) is the projected eye at each layer, so
    // below a layer its ray starts exactly at the map centre.
    // Above the alto layer the lookup is unprojected.
    let c2 = along.xz * (BC_ALTO - scene.eye.y);
    let slope = dir.xz - along.xz * dir.y;
    return BcRay(
        dir,
        along,
        slope / BC_MAP_SPAN.x,
        slope / BC_MAP_SPAN.z,
        slope / BC_MAP_SPAN.w,
        -c2 / BC_MAP_SPAN.w + 0.5,
        dir.xz / BC_MAP_SPAN.w,
        0.1 * (1.0 - abs(l.y)),
        smoothstep(0.015, 0.12, abs(l.y)),
        0.5 / max(scene.cloud_shadow.y, 1.0),
        bc_on() && scene.cloud_shadow.x >= 0.5,
        bc_map_on(),
        u32(max(scene.cloud_shadow.x, 1.0)) - 1u,
        fog_cost());
}
// Reject taps within half a texel of a shadow map boundary.
fn bc_map_in(uv: vec2<f32>, m: f32) -> vec2<f32> {
    if any(uv < vec2(m)) || any(uv > vec2(1.0 - m)) {
        return vec2(-1.0);
    }
    return uv;
}
fn bc_shadow_ray(r: BcRay, t: f32, upper_live: bool) -> f32 {
    // As in bc_shadow_of, the horizon blend can completely mask the lookup.
    if !r.live || r.shadow_fade == 0.0 {
        return 1.0;
    }
    let rel = r.dir * t;
    let w = rel + atmosphere_eye();
    let along = r.along;
    let h1 = BC_L1 + 30.0;
    let on = r.on;
    var u0 = vec2(-1.0);
    var u1 = vec2(-1.0);
    var u2 = vec2(-1.0);
    if on {
        if w.y <= BC_L0 + 30.0 {
            u0 = bc_map_in(vec2(0.5) + r.b0 * t, r.margin);
        }
        if w.y <= h1 {
            u1 = bc_map_in(vec2(0.5) + r.b1 * t, r.margin);
        }
        if w.y <= BC_ALTO {
            u2 = bc_map_in(vec2(0.5) + r.b2 * t, r.margin);
        } else {
            u2 = bc_map_in(r.a2o + r.b2o * t, r.margin);
        }
    }
    var s = 0.0;
    // Measuring pin `base:look_fog_cost` (182) 7: no noise where a point is off the map; 8: no map taps; 9: no alto
    // (fog-cloud-shadow 12-05).
    let pin = r.pin;
    if u0.x >= 0.0 {
        if pin != 8u {
            s += textureSampleLevel(textures[r.tex], linear_clamp, u0, 0.0).r;
        }
    } else if !(on && w.y >= BC_L0 + BC_WIDTH) && pin != 7u {
        s += bc_cumulus(0u, w + along * max(BC_L0 + 30.0 - w.y, 0.0), 0u) * bc_density(0u);
    }
    // Optical depth only grows. Below half an f32 ulp at one the
    // remaining transmission is negligible, even with horizon blending.
    // Keep the diagnostic path that forces all layer lookups.
    if s >= 0.42 && pin != 10u {
        return 1.0 - r.shadow_fade;
    }
    if upper_live {
        if u1.x >= 0.0 {
            if pin != 8u {
                s += textureSampleLevel(textures[r.tex], linear_clamp, u1, 0.0).b;
            }
        } else if !(on && w.y >= BC_L1 + BC_WIDTH) && pin != 7u {
            s += bc_cumulus(1u, w + along * max(h1 - w.y, 0.0), 0u) * bc_density(1u);
        }
    }
    if pin == 9u || (s >= 0.42 && pin != 10u) {
    } else if u2.x >= 0.0 {
        if pin != 8u {
            s += textureSampleLevel(textures[r.tex], linear_clamp, u2, 0.0).a * r.alto_k;
        }
    } else if pin != 7u {
        s += bc_alto(w + along * max(BC_ALTO - w.y, 0.0)) * r.alto_k;
    }
    s = clamp(s, 0.0, 1.0);
    return mix(1.0, exp(s * s * -100.0), r.shadow_fade);
}
fn bc_shadow(rel: vec3<f32>) -> f32 {
    return bc_shadow_of(rel, false);
}
// Its phase (phaseg).
fn bc_phase(x: f32, g: f32) -> f32 {
    let gg = g * g;
    return (gg * -0.25 + 0.25) * pow(-2.0 * (g * x) + (gg + 1.0), -1.5) / 3.14;
}
// Its light on a sample (DoCloudLighting): the sun's single (exp(-10 od)) and many-times scattered
// light (exp(-3 od), dark edges by powder), and the sky's, twice on the tops, less on the bellies.
fn bc_lighting(density: f32, sky: vec3<f32>, sky_scatter: f32, od: f32, sun1: vec3<f32>, sun_multi: vec3<f32>, bounce_weight: f32) -> vec3<f32> {
    // Reuse the optical depth taps for single and multiple scattering.
    // Thin sun-facing edges transmit direct light. In the interior a
    // broader, less directional component survives several scatterings.
    let tau = max(od, 0.0);
    let powder = 1.0 - exp(-8.0 * density);
    let single = exp(-9.0 * tau);
    let diffuse = exp(-2.05 * tau);
    let direct = sun1 * single + sun_multi * powder * diffuse * (0.72 + 0.28 * diffuse);
    let depth = clamp(sky_scatter, 0.0, 1.0);
    let core = (1.0 - diffuse) * depth;
    let occluded = clamp(depth * sqrt(max(depth * density, 0.0)), 0.0, 1.0);
    let bounce = mix(1.0, 1.82 * (1.0 - 0.84 * occluded), bounce_weight);
    let ambient = sky * bounce * mix(vec3(1.04, 1.06, 1.1), vec3(0.33, 0.45, 0.66), core);
    return direct + ambient;
}
// Where a look starting at the camera (absolute height `cam_y`) enters a slab, plus its dither.
fn bc_start(step: vec3<f32>, cam_y: f32, dither: f32, lo: f32, hi: f32) -> vec3<f32> {
    let flip = select(max(cam_y - hi, 0.0), max(lo - cam_y, 0.0), step.y > 0.0);
    return step * dither + vec3(0.0, cam_y, 0.0) + (step / abs(step.y)) * flip;
}
// One cumulus layer along the look (renderLayer): its own 15 steps through the slab, three light
// taps each and the layers above's shadows; rgb its light, a what shows through. Positions are
// camera relative in x and z, absolute in y (`eye_xz` added for the noise).
// The view march always uses procedural density. Cache only the coarser
// secondary light rays in the lower deck, using this frame's wind and cover.
// 4x4 tiles of 128x128, three vertical intervals per RGBA texel. The last
// slice repeats the next tile's first, so one bilinear read suffices.
const BC_LIGHT_DX = 3.0;
const BC_LIGHT_DY = 2.25;
const BC_LIGHT_BASE = BC_L0 - 1.0;

// Ground and deck use two fixed world grids. Fade out before swapping
// grids so flying up never changes the spacing under a live sample.
fn bc_light_dx() -> f32 {
    return select(BC_LIGHT_DX, 6.0, scene.eye.y < 190.0);
}

fn bc_light_strength() -> f32 {
    let y = scene.eye.y;
    if y < 190.0 {
        return smoothstep(-64.0, -32.0, y) * (1.0 - smoothstep(170.0, 190.0, y))
            * smoothstep(0.35, 0.7, bc_rain());
    }
    return 1.0 - smoothstep(90.0, 110.0, abs(y - 300.0));
}

fn bc_light_origin() -> vec2<f32> {
    let dx = bc_light_dx();
    return (floor(atmosphere_eye().xz / dx) - 64.0) * dx;
}

fn bc_light_fill(pixel: vec2<f32>) -> vec4<f32> {
    let tile = floor(pixel / 128.0);
    let xz = bc_light_origin() + (pixel - tile * 128.0 - 0.5) * bc_light_dx();
    let y = BC_LIGHT_BASE + (tile.x + 4.0 * tile.y) * 3.0 * BC_LIGHT_DY;
    let column = bc_column(0u, vec3(xz.x, y, xz.y));
    // Bound all four vertical slices before entering the 3D noise loop.
    // Deck coverage cannot exceed the horizontal term minus the top
    // penalty at the lowest slice and the base penalty at the highest.
    // A charged tower can bypass that bound, so keep its entire column.
    let last = y + 3.0 * BC_LIGHT_DY;
    let hi = BC_L0 + BC_WIDTH;
    if column.b <= 0.60 || last < hi - 48.0 {
        let cov = column.x + max(max(column.g, column.b) - bc_rain(), 0.0) * 0.54 + column.b * 0.12;
        let bottom = BC_L0 + mix(29.0, 6.0, smoothstep(-0.60, 0.10, cov));
        let top = max(y - (hi - 75.0), 0.0) / 200.0 + max(y - (hi - 10.0), 0.0) / 15.0;
        let limit = min(cov + bc_cover(0u), clamp(hi - y, 0.0, 1.0)) - top - max(bottom - last, 0.0) / 39.0;
        if limit < 0.0009 {
            return vec4(0.0);
        }
    }
    var slices = vec4(0.0);
    for (var j = 0; j < rolled(4); j++) {
        let h = y + f32(j) * BC_LIGHT_DY;
        if h > BC_LIGHT_BASE {
            slices[j] = bc_sample_column(0u, vec3(xz.x, h, xz.y), 0u, column);
        }
    }
    return slices;
}

// Four adjacent heights are packed in one filtered texel. Callers
// guarantee an interior coordinate so adjacent tiles never bleed in.
fn bc_light_sample(xy: vec2<f32>, z: f32) -> f32 {
    let slab = floor(z / 3.0);
    let row = floor(slab * 0.25);
    let tile = vec2(slab - 4.0 * row, row);
    let uv = (tile * 128.0 + xy + 0.5) / 512.0;
    let v = textureSampleLevel(textures[u32(scene.upscale.z) - 1u], linear_clamp, uv, 0.0);
    let j = min(u32(z - slab * 3.0), 2u);
    return mix(v[j], v[j + 1u], fract(z));
}

fn bc_light_at(w: vec3<f32>) -> f32 {
    return bc_light_sample((w.xz - bc_light_origin()) / bc_light_dx(), (w.y - BC_LIGHT_BASE) / BC_LIGHT_DY);
}

// Return density and weight. Fade back to analytic taps inside every
// boundary, including the CPU's altitude limits, before recentering.
fn bc_local_light(layer: u32, w: vec3<f32>) -> vec2<f32> {
    if layer != 0u || scene.upscale.z < 0.5 || !bc_cover_map_on() {
        return vec2(0.0);
    }
    let xy = (w.xz - bc_light_origin()) / bc_light_dx();
    let z = (w.y - BC_LIGHT_BASE) / BC_LIGHT_DY;
    let edge = min(xy, vec2(127.0) - xy);
    // A ground ray enters at the base. Fade over the first slice there
    // so its closest sun tap can use the full-weight path immediately.
    let low = select(z, 4.0 * z, scene.eye.y < 190.0);
    let margin = min(min(edge.x, edge.y), min(low, 48.0 - z));
    if margin <= 0.0 {
        return vec2(0.0);
    }
    let weight = smoothstep(0.0, 4.0, margin) * bc_light_strength();
    return vec2(bc_light_sample(xy, z), weight);
}

fn bc_layer(slab: u32, start: vec3<f32>, step: vec3<f32>, mult: f32, steps: i32, dither: f32, sky: vec3<f32>, sun1: vec3<f32>, sun_multi: vec3<f32>, distant: f32, far: f32, hidden: bool) -> vec4<f32> {
    var color = vec3(0.0);
    var through = 1.0;
    if hidden {
        return vec4(color, through);
    }
    // Slab 2 is the continuation of the lower cumulus through
    // the gap. Leave both regular layers' sampling phases untouched.
    let tower = slab == 2u;
    let layer = select(slab, 0u, tower);
    let lo = select(select(BC_L1, BC_L0, layer == 0u), BC_TOWER_BASE, tower);
    let hi = select(lo + BC_WIDTH, BC_TOWER_TOP, tower);
    let cam = vec3(0.0, scene.eye.y, 0.0);
    // The march is monotone in height. Avoid even the upper-layer shadow
    // sample if the first tap is past the depth limit or leaving the slab.
    if (start.y <= lo && step.y <= 0.0) || (start.y >= hi && step.y >= 0.0) || length(start - cam) > far {
        return vec4(color, through);
    }
    let dens = bc_density(layer);
    let bounce_weight = pow(distant, 1.0 - bc_rain() * 0.5);
    let upper_tap_y = BC_L1 + 70.0 * dither;
    let eye = atmosphere_eye() * vec3(1.0, 0.0, 1.0);
    let l = light_dir();
    let alto_weight = 1.0 - abs(l.y);
    // The high layer's shade on the low one's sky light, from straight above where the look enters.
    // Keep the projected shadow lookup finite at sunrise and sunset.
    let projected = l / max(abs(l.y), 0.015);
    let upper_density = bc_density(1u);
    let upper_live = layer == 0u && upper_density > 0.0 && fantasy_opt(OPT_CLOUD_L1) >= 0.5;
    var occlusion = 1.0;
    // The upper deck shadows this entire ray. Defer the lookup until
    // the first non-empty step and retain the original start position.
    var need_occlusion = upper_live;
    let taps = vec3(6.0, 23.0, 55.0) + dither * vec3(3.0, 9.0, 24.0);
    let base_y = select(BC_L1, BC_L0, layer == 0u);
    let ceiling = select(base_y + BC_WIDTH, BC_TOWER_TOP, layer == 0u && scene.storm_map.y > 0.0);
    let sky_extinction = 2.6 + 1.45 * bc_rain();
    let weights = vec3(0.55, 0.95, 1.5);
    // Retain distances rather than three vectors of indexed offsets
    // across the march. A fourth slot denotes the vertical sky tap.
    let distances = vec4(taps, 0.0);
    let volume = layer == 0u && scene.upscale.z >= 0.5 && bc_cover_map_on();
    // The full-weight interior spans texels [4,123] on the horizontal
    // axes. Reserve room for the longest light tap in either direction.
    let core_live = volume && bc_light_strength() >= 1.0;
    let core_radius = 59.49 * bc_light_dx() - max(abs(l.x), abs(l.z)) * taps.z;
    let core_bottom = BC_LIGHT_BASE + select(4.01, 1.01, scene.eye.y < 190.0) * BC_LIGHT_DY - min(22.0, min(l.y * taps.x, l.y * taps.z));
    let core_top = BC_LIGHT_BASE + 43.99 * BC_LIGHT_DY - max(22.0, max(l.y * taps.x, l.y * taps.z));
    let light_top = select(ceiling, max(ceiling, BC_LIGHT_BASE + 48.0 * BC_LIGHT_DY), volume);
    var pos = start;
    for (var i = 0; i < rolled(steps); i++) {
        if (i > 0 && length(pos - cam) > far) || (pos.y >= hi && step.y > 0.0) || (pos.y <= lo && step.y < 0.0) {
            break;
        }
        if pos.y > lo && pos.y < hi {
            let w = pos + eye;
            let column = bc_column(layer, w);
            let cumulus = bc_sample_column(layer, w, 1u, column);
            let faded = dens * select(pow(clamp((pos.y - lo) / 25.0, 0.0, 1.0), 2.0), 1.0, tower);
            let with_density = dens * cumulus;
            if with_density > 1e-5 {
                if need_occlusion {
                    let up = bc_cumulus(1u, start + eye + vec3(0.0, max(upper_tap_y - start.y, 0.0), 0.0), 0u);
                    occlusion = mix(1.0, (1.0 - bc_density(1u)) * 0.8 + 0.2, (1.0 - exp2(-5.0 * up * up)) * distant);
                    need_occlusion = false;
                }
                let mu_e = cumulus * faded;
                // Share one volume lookup and analytic fallback path
                // between the three sun taps and the vertical sky tap.
                // Keep the noise code rolled on the GPU. A roof tap
                // shares the primary column, including its storm cell.
                var od = 0.0;
                var roof = 0.0;
                if core_live && w.y >= core_bottom && w.y <= core_top
                    && all(abs((w.xz - bc_light_origin()) - 63.5 * bc_light_dx()) <= vec2(core_radius)) {
                    // Issue all four independent reads together. Match the
                    // fallback's sample positions and accumulation order.
                    let a = bc_light_at(w + l * taps.x);
                    let b = bc_light_at(w + l * taps.y);
                    let c = bc_light_at(w + l * taps.z);
                    roof = bc_light_at(w + vec3(0.0, 22.0, 0.0));
                    od = a * dens * weights.x + b * dens * weights.y + c * dens * weights.z;
                } else {
                    // Compact the remaining taps without changing the order or
                    // weighting. A low sun can leave the bottom of the slab.
                    let heights = vec3(w.y) + l.y * taps;
                    let valid = (heights > vec3(base_y - 1.0)) & (heights < vec3(light_top));
                    var pending = select(0u, 1u, valid.x) | select(0u, 2u, valid.y)
                        | select(0u, 4u, valid.z) | select(0u, 8u, w.y + 22.0 < ceiling);
                    while pending != 0u {
                        let j = firstTrailingBit(pending);
                        pending &= pending - 1u;
                        let sample_w = w + select(l * distances[j], vec3(0.0, 22.0, 0.0), j == 3u);
                        let cached = bc_local_light(layer, sample_w);
                        var light = cached.x;
                        if cached.y < 1.0 {
                            var analytic = 0.0;
                            if sample_w.y > base_y - 1.0 && sample_w.y < ceiling {
                                var col = column;
                                if j < 3 {
                                    col = bc_column(layer, sample_w);
                                }
                                analytic = bc_sample_column(layer, sample_w, 0u, col);
                            }
                            light = mix(analytic, light, cached.y);
                        }
                        if j == 3 {
                            roof = light;
                        } else {
                            od += light * dens * weights[j];
                        }
                    }
                }
                // In rain, distinguish thick overhead columns from open
                // fringes even when the direct beam is fully occluded.
                let roof_depth = dens * (0.75 * roof + 0.25 * cumulus);
                let sky_visibility = exp(-sky_extinction * roof_depth);
                if upper_live {
                    od += upper_density * 2.0 * bc_cumulus(1u, w + projected * max(upper_tap_y - w.y, 0.0), 0u);
                }
                if alto_weight != 0.0 {
                    od += bc_alto(w + projected * max(BC_ALTO - w.y, 0.0)) * 0.1 * alto_weight;
                }
                let slab_y = clamp((pos.y - lo) / (hi - lo), 0.0, 1.0);
                let sky_scatter = select(1.0 - slab_y, 2.0 * slab_y * (1.0 - slab_y), tower);
                var lit = bc_lighting(with_density, sky * (occlusion * sky_visibility), sky_scatter, od, sun1, sun_multi, bounce_weight);
                // Cloud-only and ground strokes both illuminate the deck
                // from the real strike origin. Integrate at cloud samples
                // so nearer folds can hide the flash, just like sunlight.
                let strike = scene.lightning_start[0];
                if strike.w > 0.0 && look_debug() != 24u && look_debug() != 25u {
                    let offset = pos - cam - strike.xyz;
                    let falloff = 1.0 / (1.0 + dot(offset, offset) / (105.0 * 105.0));
                    lit += vec3(0.66, 0.76, 1.0) * (strike.w * 2.4 * falloff * falloff);
                }
                let kept = exp(-mult * mu_e);
                color += max(lit, vec3(0.0)) * ((1.0 - kept) * through);
                through *= kept;
                if through < 0.0001 {
                    break;
                }
            }
        }
        pos += step;
    }
    return vec4(color, through);
}
// The altostratus along the look: one sample on its plane, two light taps.
fn bc_alto_layer(start: vec3<f32>, dir: vec3<f32>, mult: f32, dither: f32, sky: vec3<f32>, sun1: vec3<f32>, sun_multi: vec3<f32>, distant: f32, far: f32, hidden: bool) -> vec4<f32> {
    let cam = vec3(0.0, scene.eye.y, 0.0);
    // Cut only by a surface in front (Bliss's CLOUDS_INTERSECT_TERRAIN: the sky's looks reach it at any
    // distance). Cut at the sky's own reach too, it ended in a hard curve of one height across the
    // sky seen from in the low deck, where the sheet lay past 8192 blocks (wx_band2 y300 / y320).
    if hidden || (far < BC_SKY_FAR - 2.0 && length(start - cam) > far) {
        return vec4(0.0, 0.0, 0.0, 1.0);
    }
    let flip = select(-1.0, 1.0, scene.eye.y > BC_ALTO);
    if max(flip * dir.y, 0.0) > 0.0 {
        return vec4(0.0, 0.0, 0.0, 1.0);
    }
    let w = start + atmosphere_eye() * vec3(1.0, 0.0, 1.0);
    let alto = bc_alto(w);
    if alto <= 1e-5 {
        return vec4(0.0, 0.0, 0.0, 1.0);
    }
    // Debug views 20 / 21 (measuring, alc3 11-28): the sheet's density x 10 / its light x 4, to tell
    // whether ours hardly shows for its thickness or its light (Bliss's adds +34 / +15 / +4 over a
    // third of the noon sky, ours +2).
    let dens = bc_density(2u) * select(1.0, 10.0, look_debug() == 20u);
    let mu_e = alto * dens;
    let l = light_dir();
    var od = 0.0;
    for (var j = 0; j < 2; j++) {
        let q = w + l * (1.0 + f32(j) * dither) / (pow(abs(l.y * 0.5), 3.0) * 0.995 + 0.005);
        od += bc_alto(q) * dens * (1.0 - abs(l.y));
    }
    let lit = bc_lighting(mu_e, sky, 0.5, od, sun1, sun_multi, pow(distant, 1.0 - bc_rain() * 0.5)) * select(1.0, 4.0, look_debug() == 21u);
    let kept = exp(-mult * mu_e);
    return vec4(max(lit - lit * kept, vec3(0.0)), kept);
}
// A layer's step and its extinction per step (`mult`) for the look `d` (`renderClouds`' dV_view,
// its planet curve in y). From outside the slab Bliss's: the slab crossed in `steps`, its extinction
// by its fixed 90 / |y| / steps. From inside, ours (Bliss's camera never sits in its clouds): the way
// out of the slab (or `far`) in `steps`, the extinction by the step's own length at the same 90 / 100
// of it. Bliss's 100 / |y| steps from inside put a near-level look's samples 600+ blocks apart, and
// the low layer ended at a hard curve of one height across the sky (wx_snow y300, lksd_mrgw).
fn bc_inside_step(d: vec3<f32>, cam_y: f32, lo: f32, hi: f32, steps: i32, far: f32, outside: vec3<f32>, mult: f32) -> vec4<f32> {
    if cam_y <= lo || cam_y >= hi {
        return vec4(outside, mult);
    }
    let out_y = select(cam_y - lo, hi - cam_y, d.y > 0.0) / max(abs(d.y), 1e-6);
    let len = min(out_y, far / max(length(d), 1e-6));
    let step = d * (len / f32(steps));
    return vec4(step, length(step) * 0.9);
}
// All three along the unit look `dir` up to `far` blocks (renderClouds): `dither` x for the light
// taps, y for the starts; `sun` the light reaching them (the land's: Bliss's light / 80), `sky` the
// clear sky's average (its / 30). rgb their light, a what shows through.
fn bc_clouds(dir: vec3<f32>, far_in: f32, dither: vec2<f32>, sun: vec3<f32>, sky_in: vec3<f32>) -> vec4<f32> {
    if !bc_on() {
        return vec4(0.0, 0.0, 0.0, 1.0);
    }
    let cam_y = scene.eye.y;
    let r = bc_rain();
    let far = max(far_in - 1.0, 0.0);
    let above_low = clamp(1.0 - max(cam_y - BC_L0, 0.0) / 100.0, 0.0, 1.0);
    let steps = i32(clamp(15.0 / sqrt(exp2(dir.y)), 0.0, 15.0));
    // The planet's curve: a level look still meets the low layer, some kilometres off.
    var d = dir;
    d.y += 0.025 * above_low;
    // From inside a cumulus slab a level look still runs through it (`bc_inside_step`): kept just off
    // level, where clear sky drew a line across the deck.
    let bounds = scene.storm_bounds;
    let towers = scene.storm_map.y > 0.0 && bounds.x < bounds.z && fantasy_opt(OPT_CLOUD_L0) >= 0.5;
    let in_slab = (cam_y > BC_L0 && cam_y < select(BC_TOWER_BASE, BC_TOWER_TOP, towers)) || (cam_y > BC_L1 && cam_y < BC_L1 + BC_WIDTH);
    if (in_slab || (cam_y > BC_L0 && cam_y < BC_L1 && r > 0.0)) && abs(d.y) < 1e-4 {
        d.y = select(-1e-4, 1e-4, d.y >= 0.0);
    }
    if abs(d.y) < 1e-4 || steps < 1 {
        return vec4(0.0, 0.0, 0.0, 1.0);
    }
    // The trace stops at opaque depth. Use the bent ray, as bc_start
    // does, and a small slack at grazing incidence. The opacity debug
    // view returns a different alpha even on empty intervals.
    if cam_y < BC_L0 && look_debug() != 12u {
        if d.y < 0.0 || far * d.y + 0.01 < (BC_L0 - cam_y) * length(d) {
            return vec4(0.0, 0.0, 0.0, 1.0);
        }
    }
    let alto_step = d * (5.0 / abs(d.y));
    let mult_alto = length(alto_step);
    let mult = length(d * (90.0 / abs(d.y) / f32(steps)));
    let l = light_dir();
    let mu = dot(l, dir);
    let mie = bc_phase(mu, 0.85) + bc_phase(mu, 0.75);
    let mie_multi = bc_phase(mu, 0.35) + bc_phase(-mu, 0.35) * 0.5;
    // Debug views 24 / 25 (measuring, the noon grid 11-28): lit by the sun alone / the sky alone.
    let dbg_light = look_debug();
    // (In rain the single scattering alone is dulled, `RAIN_CLOUD_SUN`: halving all the sun light dulled
    // the patch by the sun little, it stayed past white, and darkened the rain sky away from the sun,
    // already below Bliss's: rain_6b sheets.)
    let rain_k = rain_sun_k(OPT_RAIN_CLOUD_SUN, RAIN_CLOUD_SUN);
    var sun1 = sun * mie * 3.14 * select(1.0, 0.0, dbg_light == 25u) * rain_k;
    var sun_multi = sun * mie_multi * 3.14 * 2.0 * select(1.0, 0.0, dbg_light == 25u) * rain_sun_k(OPT_RAIN_CLOUD_MULTI, RAIN_CLOUD_MULTI);
    // Toward the horizon they take the sky's light alone (its ground blend), and the sun reaching the
    // far ones is reddened by the air between (its rough Rayleigh).
    let ay = abs(normalize(d).y);
    let distant = mix(1.0, max(1.0 - clamp(exp2(pow(ay, mix(1.5, 2.75, r)) * -mix(100.0, 46.0, r)), 0.0, 1.0), 0.0), above_low);
    let rc = vec3(5.8e-6, 1.35e-5, 3.31e-5) * 3.0;
    let scatter = distant * exp(-10000.0 * rc * exp(ay * -5.0));
    sun1 *= scatter;
    sun_multi *= scatter;
    let sky = sky_in * mix(1.0, 1.25 - 0.75 * pow(1.0 - clamp(scene.sun.y, 0.0, 1.0), 5.0), distant) * select(1.0, 0.0, dbg_light == 24u);
    let below0 = cam_y < select(BC_TOWER_BASE, BC_TOWER_TOP, towers);
    let below1 = cam_y < BC_L1;
    let below2 = cam_y < BC_ALTO;
    let step0 = d * (BC_WIDTH / abs(d.y) / f32(steps));
    let in0 = bc_inside_step(d, cam_y, BC_L0, BC_L0 + BC_WIDTH, steps, far, step0, mult);
    let in1 = bc_inside_step(d, cam_y, BC_L1, BC_L1 + BC_WIDTH, steps, far, step0, mult);
    var l0 = bc_layer(0u, bc_start(in0.xyz, cam_y, dither.y, BC_L0, BC_L0 + BC_WIDTH), in0.xyz, in0.w, steps, dither.x, sky, sun1, sun_multi, distant, far, false);
    // Cull rays that cannot reach a mapped storm or enter behind an
    // opaque deck. Eight coarser intervals only in the gap.
    if towers && (d.y < 0.0 || l0.a > 1e-5) {
        let entry = select(max(0.0, cam_y - BC_TOWER_TOP), max(0.0, BC_TOWER_BASE - cam_y), d.y > 0.0) / abs(d.y);
        let exit_t = min(far, select(BC_TOWER_BASE - cam_y, BC_TOWER_TOP - cam_y, d.y > 0.0) / d.y);
        let a = d.xz * entry - scene.storm_map.zw;
        let b = d.xz * exit_t - scene.storm_map.zw;
        if entry < exit_t && entry * length(d.xz) < 950.0
            && all(max(a, b) >= bounds.xy) && all(min(a, b) <= bounds.zw) {
            let stride = d * ((BC_TOWER_TOP - BC_TOWER_BASE) / abs(d.y) / 8.0);
            let march = bc_inside_step(d, cam_y, BC_TOWER_BASE, BC_TOWER_TOP, 8, far, stride, length(stride) * 0.9);
            if abs(march.y) > 0.0 {
                let start = bc_start(march.xyz, cam_y, dither.y, BC_TOWER_BASE, BC_TOWER_TOP);
                let cap = bc_layer(2u, start, march.xyz, march.w, 8, dither.x, sky, sun1, sun_multi, distant, far, false);
                let rgb = select(cap.rgb + l0.rgb * cap.a, l0.rgb + cap.rgb * l0.a, d.y > 0.0);
                l0 = vec4(rgb, l0.a * cap.a);
            }
        }
    }
    let hidden1 = l0.a < 1e-5 && below1;
    var l1 = bc_layer(1u, bc_start(in1.xyz, cam_y, dither.y, BC_L1, BC_L1 + BC_WIDTH), in1.xyz, in1.w, steps, dither.x, sky, sun1, sun_multi, distant, far, hidden1 || bc_density(1u) <= 0.0);
    let hidden2 = (l1.a < 1e-5 || hidden1) && below1;
    let l2 = bc_alto_layer(bc_start(alto_step, cam_y, dither.y, BC_ALTO, BC_ALTO), d, mult_alto, dither.x, sky, sun1 * (1.0 + r * 3.0), sun_multi * (1.0 + r * 3.0), distant, far, hidden2 || dbg_light == 27u);
    // The order by where the camera is: below the low layer front to back, above it back to front;
    // the sheet behind all while under it.
    if below2 {
        l1 = vec4(l2.rgb * l1.a + l1.rgb, l1.a);
    }
    var color = select(l0.rgb, l1.rgb, below0);
    color = select(color * l1.a + l1.rgb, color * l0.a + l0.rgb, below0);
    if !below2 {
        color = color * l2.a + l2.rgb;
    }
    // Debug view 12: each layer's opacity, r the low cumulus, g the high, b the altostratus.
    if look_debug() == 12u {
        return vec4(vec3(1.0 - l0.a, 1.0 - l1.a, 1.0 - l2.a) * 0.2, 0.0);
    }
    var transmission = l0.a * l1.a * l2.a;
    // As the view becomes horizontal a storm ray crosses kilometres
    // of humid air between cloud layers. Both sides of the horizon
    // approach the same diffuse source. Fading to transparent here
    // instead exposes the much darker clear sky behind the storm.
    if cam_y > BC_L0 && cam_y < BC_L1 && r > 0.0 && dbg_light == 0u {
        let high = smoothstep(BC_L0, BC_TOWER_BASE, cam_y);
        let band = smoothstep(BC_L0, BC_L0 + 54.0, cam_y)
            * (1.0 - smoothstep(BC_L1 - 65.0, BC_L1, cam_y));
        let path = smoothstep(120.0, 850.0, far) * (1.0 - smoothstep(0.0, 0.135, abs(d.y)));
        let haze = band * path * smoothstep(0.10, 0.95, r);
        let source = sky_in * mix(0.46, 1.35, high) + sun_multi * (0.16 * high);
        color = mix(color, source, haze);
        transmission *= 1.0 - haze;
    }
    return vec4(color, transmission);
}
// The sky light Bliss gives its clouds and fog, on the screen and in its sky-with-clouds map: the sky
// straight down, skyGroundCol / 30 (deferred.fsh's skyFromTex(0, -1, 0), stored at texel (1,37), which
// composite2 reads under the name averageSkyCol; method only). Below the horizon its march keeps only
// the light scattered more than once (SKY_GROUND's exp(-100 (5 y - 0.1)^2) cuts the sun's and moon's),
// lit by the average, darkened at night (0.3), turned toward the average in rain like any look. In
// ours that is the down look itself (its stored x 100 / 30 / 41 = ours x 12.3 x 100 / 1230 = x 1).
// Ours took the clear average x 1.5 by the name (cdb0903d): about 6x the sky light at night (Bliss's
// down 0.23 of its average, capture 2), and the noon clouds lit 9x too bright, dawn's flat and grey.
fn bc_ground_sky(sun: vec3<f32>, moon: vec3<f32>, moon_k: f32, mean: vec3<f32>) -> vec3<f32> {
    let down = vec3(0.0, -1.0, 0.0);
    let a = atm_march(down, sun, moon, moon_k, max(ATM_DOWN_BG * look_opt(OPT_ATM_MULTI, 1.0) * mean, ATM_FLOOR), atm_mean_n(), atm_mean_nl());
    // x `base:look_ground_sky` (a measuring pin, 1 as made; ccap3, 11-28: Bliss's clouds' sky light is
    // 0.075 / 0.059 of their sun at noon / dawn west, ours 0.052 / 0.040 at the old 0.75).
    return atm_rain(a.light, down, a.through, mean) * look_opt(OPT_GROUND_SKY, 1.0);
}
// The sky and its clouds seen along `dir` (unit), from this frame's panorama (`fs_sky_map`, the
// engine's `client::sky_map`; gap table #16, 11-26), or the sky alone where there is none.
fn sky_map_at(dir: vec3<f32>) -> vec3<f32> {
    if scene.sky_map.x < 0.5 {
        return sky_color(dir);
    }
    let uv = vec2(atan2(dir.z, dir.x) / 6.2831853 + 0.5, acos(clamp(dir.y, -1.0, 1.0)) / 3.14159265);
    return textureSampleLevel(textures[u32(scene.sky_map.x) - 1u], linear_clamp, uv, 0.0).rgb;
}
fn bc_sky_read() -> vec3<f32> {
    if scene.frame_look.x > 0.5 {
        return textureLoad(textures[u32(scene.frame_look.x) - 1u], vec2(5, 0), 0).rgb;
    }
    return palette().ambient;
}

// ---- RTX Remix's clouds and view-distance fade ----
// Remix's procedural clouds (`base:look_remix_clouds`, option 145, 0 as made; 1 the first light,
// 2 lit by Remix's cloud subsurface rule, see `remix_clouds`; 3 that light on the mod's own shapes,
// `rc_shape`): the RTX Remix
// Minecraft mod's own opaque cloud meshes (NVIDIAGameWorks/rtx-remix-minecraft, Apache-2.0;
// `CloudPlacement.java`, `CloudMeshGenerator.java`, `CloudRenderer.java`, remix_source_diff
// "Clouds"). One cloud in 7 of every 8 cells of 168 blocks, out to 1152 blocks; each a puff of
// 102 x 55 x 90 blocks scaled 1.625-2.275, anchored anywhere in its cell 40-100 above vanilla's
// cloud height (192.33) with its box 5 x scale above the anchor, empty below 12 % of its height and round on top, dropped with distance for the earth's
// curve (radius 8000); opaque, albedo 0.99, roughness 1, lit by the sun and the sky, undersides
// softened by subsurface diffusion. Ours: a density field of that placement and size (an ellipsoid
// shaped by value noise in place of the mod's Perlin-Worley meshed by marching cubes), marched to
// its surface and lit as a rough diffuse body with a wrapped sun for the subsurface. Remix's view
// distance fade (`base:look_remix_fade`) fades them as any primary hit. No wind (shots hold ticks).
const OPT_REMIX_CLOUDS: u32 = 145u;
// Remix's view-distance fade (`base:look_remix_fade`, option 146, 0 off, else the render distance
// in chunks): rtx.conf `viewDistance.distanceMode` 3 fades primary hits into the sky behind them
// over 70-80 % of the render distance, by horizontal distance (remix_source_diff "Horizon").
const OPT_REMIX_FADE: u32 = 146u;
const RC_CELL: f32 = 168.0;
const RC_REACH: f32 = 1152.0;
const RC_BASE_Y: f32 = 192.33;
const RC_CURVE_R: f32 = 8000.0;
// The mean albedo of the land and sea under Remix's clouds, for their undersides' bounce (an estimate).
const RC_GROUND: f32 = 0.2;
fn remix_clouds_on() -> bool {
    return fantasy_opt(OPT_REMIX_CLOUDS) > 0.5;
}
// How much of a primary hit at horizontal distance `dh` shows (1 near, 0 faded into the sky).
fn remix_fade(dh: f32) -> f32 {
    let chunks = fantasy_opt(OPT_REMIX_FADE);
    if chunks <= 0.0 {
        return 1.0;
    }
    let far = chunks * 16.0;
    return 1.0 - smoothstep(0.7 * far, 0.8 * far, dh);
}
// Remix's curve drop at horizontal distance² `d2` (`CloudRenderer.updateTransform`: R - sqrt(R² - d²),
// d clamped to R).
fn rc_drop(d2: f32) -> f32 {
    let r2 = RC_CURVE_R * RC_CURVE_R;
    return RC_CURVE_R - sqrt(r2 - min(d2, r2));
}
// The cloud of world cell `cell` as seen from `eye` (world, its curve drop): its box's centre (w its
// palette shape 0-31, -1 where the cell has none), half size, a seed for its noise. As `CloudPlacement.forEachVisible`: the
// anchor anywhere in its cell (offset unit x 168 in x and z, not near the cell's middle), 40-100
// above the cloud height, scale 1.625-2.275; the mesh's box (`CloudMeshGenerator` ORIGIN and STEP:
// x -51..51, y -22.5..32.5, z -45..45 before scale) sits 5 x scale above that anchor.
fn rc_cloud(cell: vec2<i32>, eye: vec3<f32>) -> array<vec4<f32>, 2> {
    let h0 = hash3(vec3(cell.x, 17, cell.y));
    let h1 = hash3(vec3(cell.x, 29, cell.y));
    let ux = hash3(vec3(cell.x, 43, cell.y));
    let uz = hash3(vec3(cell.x, 57, cell.y));
    let here = hash3(vec3(cell.x, 71, cell.y)) < 0.875;
    let palette = min(floor(hash3(vec3(cell.x, 83, cell.y)) * 32.0), 31.0);
    let k = mix(1.625, 2.275, h1);
    let xz = (vec2<f32>(cell) + vec2(ux, uz)) * RC_CELL;
    let d = xz - eye.xz;
    let y = RC_BASE_Y + mix(40.0, 100.0, h0) - rc_drop(dot(d, d)) + 5.0 * k;
    return array<vec4<f32>, 2>(vec4(xz.x, y, xz.y, select(-1.0, palette, here)), vec4(vec3(51.0, 27.5, 45.0) * k, h0 * 97.0 + h1 * 31.0));
}
// The clouds' density at world `p` (positive inside): the clouds of the 3 x 3 cells around p's own.
// An anchor may sit anywhere in its cell and a cloud reaches up to its box's half size (116 blocks at
// the largest scale; the shape is clamped inside it, as the mod's mesh fades out at its grid's edge),
// so the cells beside p's own are all that can reach it.
fn rc_density(p: vec3<f32>, eye: vec3<f32>) -> f32 {
    let base = vec2<i32>(floor(p.xz / RC_CELL)) - vec2(1);
    // At 3, the mod's own shapes once the client has built their atlas (`scene.pack_data.x`).
    let shapes = fantasy_opt(OPT_REMIX_CLOUDS) > 2.5 && scene.pack_data.x > 0.5;
    var best = -1.0;
    for (var i = 0; i < rolled(9); i++) {
        let c = rc_cloud(base + vec2(i % 3, i / 3), eye);
        if c[0].w < 0.0 {
            continue;
        }
        let q = (p - c[0].xyz) / c[1].xyz;
        if shapes {
            if any(abs(q) >= vec3(1.0)) {
                continue;
            }
            // Mesh units about the anchor (the box's centre less 5 x scale).
            let k = c[1].x / 51.0;
            best = max(best, rc_shape((p - c[0].xyz) / k + vec3(0.0, 5.0, 0.0), c[0].w));
            continue;
        }
        let r = length(q);
        if r >= 1.0 {
            continue;
        }
        // Flat-based: nothing below 12 % of the box's height, a round top. The surface sits at
        // 0.55 of the box (not its edge) so neighbouring cells' puffs keep sky between them, as
        // Remix's marching-cubes clouds do (1.0 merged them into one sheet overhead).
        let h = q.y * 0.5 + 0.5;
        var d = 0.55 - r - (1.0 - smoothstep(0.12, 0.3, h)) * 0.6;
        if d > -0.3 {
            let sp = (p + vec3(c[1].w)) / 26.0;
            d += (noise3(sp) - 0.5) * 0.7 + (noise3(sp * 2.9) - 0.5) * 0.3;
        }
        best = max(best, min(d, 1.0 - r));
    }
    return best;
}
// The density of palette shape `pal` at `m` (mesh units about its anchor): the mod's field
// (`CloudMeshGenerator`, iso already taken off, base's `remix_clouds`), its 69 x 45 x 61 grid
// (origin -51, -22.5, -45; steps 1.5, 1.25, 1.5) read from the atlas, each y slice 69 x 61 texels
// side by side, the 32 shapes one under another, a texel (d x 2 + 0.5); trilinear, as the mod's
// marching cubes and normals read it. -1 outside the grid.
fn rc_shape(m: vec3<f32>, pal: f32) -> f32 {
    let g = (m - vec3(-51.0, -22.5, -45.0)) / vec3(1.5, 1.25, 1.5);
    if any(g < vec3(0.0)) || any(g > vec3(68.0, 44.0, 60.0)) {
        return -1.0;
    }
    let t = textures[u32(scene.pack_data.x) - 1u];
    let y0 = min(floor(g.y), 43.0);
    let size = vec2(69.0 * 45.0, 61.0 * 32.0);
    let row = pal * 61.0 + g.z + 0.5;
    let a = textureSampleLevel(t, linear_clamp, vec2(y0 * 69.0 + g.x + 0.5, row) / size, 0.0).r;
    let b = textureSampleLevel(t, linear_clamp, vec2((y0 + 1.0) * 69.0 + g.x + 0.5, row) / size, 0.0).r;
    return (mix(a, b, g.y - y0) - 0.5) * 0.5;
}
// Remix's clouds along the unit look `dir` from the eye, out to `far` blocks: rgb their light, a
// what shows through (0 on a cloud: they are opaque).
fn remix_clouds(dir: vec3<f32>, far: f32, dither: f32) -> vec4<f32> {
    let eye = atmosphere_eye();
    // The boxes' span: the lowest anchor less 22.5 x the largest scale and the far drop, the highest
    // plus 32.5 x it.
    let lo = RC_BASE_Y + 40.0 - 52.0 - rc_drop(RC_REACH * RC_REACH);
    let hi = RC_BASE_Y + 100.0 + 74.0;
    var t0 = 0.0;
    var t1 = min(far, RC_REACH / max(length(dir.xz), 1e-3));
    if abs(dir.y) > 1e-5 {
        let a = (lo - eye.y) / dir.y;
        let b = (hi - eye.y) / dir.y;
        t0 = max(t0, min(a, b));
        t1 = min(t1, max(a, b));
    } else if eye.y < lo || eye.y > hi {
        return vec4(0.0, 0.0, 0.0, 1.0);
    }
    if t1 <= t0 {
        return vec4(0.0, 0.0, 0.0, 1.0);
    }
    var t = t0 + dither * 4.0;
    var prev = t;
    var hit = false;
    for (var i = 0; i < rolled(72); i++) {
        if t > t1 {
            break;
        }
        let d = rc_density(eye + dir * t, eye);
        if d > 0.0 {
            hit = true;
            break;
        }
        prev = t;
        t += max(3.0, -d * 30.0);
    }
    if !hit {
        return vec4(0.0, 0.0, 0.0, 1.0);
    }
    // The surface between the last step outside and the first inside.
    var a = prev;
    var b = t;
    for (var i = 0; i < rolled(5); i++) {
        let m = 0.5 * (a + b);
        if rc_density(eye + dir * m, eye) > 0.0 {
            b = m;
        } else {
            a = m;
        }
    }
    let p = eye + dir * b;
    // At 4 the normal spans one atlas cell each way at the mean scale (1.95: 1.5, 1.25, 1.5 x it), as
    // Remix's mesh carries the trilinear gradient at its vertices and blends it over each triangle;
    // the 2-block difference read the gradient inside one cell, which jumps at every cell's face (the
    // flat, plaster-like patches of 3, Manager 11-28).
    let smooth_n = fantasy_opt(OPT_REMIX_CLOUDS) > 3.5;
    let e = select(vec3(2.0), vec3(2.93, 2.44, 2.93), smooth_n);
    let g = vec3(
        rc_density(p + vec3(e.x, 0.0, 0.0), eye) - rc_density(p - vec3(e.x, 0.0, 0.0), eye),
        rc_density(p + vec3(0.0, e.y, 0.0), eye) - rc_density(p - vec3(0.0, e.y, 0.0), eye),
        rc_density(p + vec3(0.0, 0.0, e.z), eye) - rc_density(p - vec3(0.0, 0.0, e.z), eye),
    );
    let n = normalize(-g + vec3(0.0, 1e-4, 0.0));
    let l = light_dir();
    // Lit as Remix's cloud material lights its primary hit (remix_source_diff "Cloud shading",
    // follow-up 6, from the RTXCR method: described, no code taken). Diffusion radius 0.98 x 5000 x
    // 0.01 = 49 blocks, diffuse albedo 0.879; the subsurface replaces the diffuse lobe:
    // - a face toward the sun: 0.879 x E cos (the diffusion smears it along the face's plane, so
    //   another lobe's shadow on it is soft here: exp(-run / 16), ours);
    // - a face turned from it: single scattering through the puff, 0.879 x 2/3 x exp(-t / 49) x
    //   the sunlit top's cos, t the puff's thickness toward the sun (in-volume scattering, about
    //   +0.14 at t 20, left out);
    // - the sky and the lit ground below through the plain diffuse bounce at albedo 0.99.
    var run = 0.0;
    if smooth_n {
        // At 4: in 4-block steps from 2 out, each counted by how far inside it lies (a soft edge over
        // the atlas's +-0.03 around its surface), so the length doesn't jump 8 blocks at a time.
        for (var i = 0; i < rolled(24); i++) {
            run += 4.0 * smoothstep(-0.03, 0.03, rc_density(p + l * (2.0 + f32(i) * 4.0), eye));
        }
    } else {
        for (var i = 1; i <= rolled(12); i++) {
            if rc_density(p + l * (f32(i) * 8.0), eye) > 0.0 {
                run += 8.0;
            }
        }
    }
    let ndl = dot(n, l);
    let top_cos = max(l.y, 0.0);
    let turned = smoothstep(0.15, -0.15, ndl);
    let through = turned * (0.879 * 2.0 / 3.0) * exp(-max(run, 4.0) / 49.0) * top_cos;
    let lit = 0.879 * max(ndl, 0.0) * exp(-run / 16.0);
    let sun = palette().sun * light_strength();
    let sky = bc_sky_read();
    // The ground's light up to an underside: its albedo (RC_GROUND, an estimate of land and sea,
    // not Remix's traced ground) x the sun and sky on it.
    let ground = RC_GROUND * (sun * top_cos + sky) * (0.5 - 0.5 * n.y);
    let light = sun * (lit + through) + 0.99 * (sky * (0.55 + 0.45 * n.y) + ground);
    // At 1, the first light (d119): a wrapped sun over the puff's own shade, floored at 0.35, and
    // the sky; kept for the A/B.
    var light1 = vec3(0.0);
    if fantasy_opt(OPT_REMIX_CLOUDS) < 1.5 {
        var inside = 0.0;
        for (var i = 1; i <= rolled(4); i++) {
            inside += max(rc_density(p + l * (f32(i) * 10.0), eye), 0.0);
        }
        let own = mix(0.35, 1.0, exp(-inside * 3.0));
        let wrap = max(ndl, 0.0) * 0.7 + max(ndl * 0.5 + 0.5, 0.0) * 0.3;
        light1 = 0.99 * (sun * wrap * own + sky * (0.55 + 0.45 * n.y));
    }
    // Faded into the sky as Remix's view distance fades any primary hit.
    let show = remix_fade(length(dir.xz) * b);
    return vec4(select(light, light1, fantasy_opt(OPT_REMIX_CLOUDS) < 1.5) * show, 1.0 - show);
}
// How much of the sun reaches camera-relative `rel` past Remix's clouds (their shadows on the land).
fn remix_cloud_shadow(rel: vec3<f32>) -> f32 {
    let l = light_dir();
    if l.y < 0.03 {
        return 1.0;
    }
    let eye = atmosphere_eye();
    let p0 = eye + rel;
    let lo = RC_BASE_Y + 40.0 - 52.0 - rc_drop(RC_REACH * RC_REACH);
    let hi = RC_BASE_Y + 100.0 + 74.0;
    let ta = max((lo - p0.y) / l.y, 0.0);
    let tb = (hi - p0.y) / l.y;
    var sum = 0.0;
    for (var i = 0; i < rolled(8); i++) {
        let t = mix(ta, tb, (f32(i) + 0.5) / 8.0);
        sum += select(0.0, 1.0, rc_density(p0 + l * t, eye) > 0.0);
    }
    return exp(-sum * 1.5);
}

// Where the clouds' shadow map is read for camera-relative `rel` (debug view 9; as `soft_cloud_shadow`).
fn cloud_shadow_uv(rel: vec3<f32>) -> vec2<f32> {
    let l = light_dir();
    if scene.cloud_shadow.x < 0.5 || l.y < 0.03 {
        return vec2(0.5);
    }
    let t = textures[u32(scene.cloud_shadow.x) - 1u];
    let half = i32(scene.cloud_shadow.y) / 2;
    let mid = textureLoad(t, vec2(half, half), 0).g;
    return (rel.xz + l.xz * (mid - rel.y) / l.y) / CLOUD_SHADOW_SPAN + 0.5;
}
fn soft_cloud_shadow(rel: vec3<f32>) -> f32 {
    if land_from_sky() {
        return bc_shadow(rel);
    }
    return soft_cloud_shadow_map(rel);
}
// (chiacraft, mac-shader-compile) The map's part of `soft_cloud_shadow` and `cloud_shadow`, for a
// caller that has already taken the physical sky's branch (`bc_shadow`): Metal's compiler inlines
// every call, so each branch asked again was one more copy of the cloud noise, three of them in the
// fog's march where one could run, and its loop pass minutes on them at a cold start.
fn soft_cloud_shadow_map(rel: vec3<f32>) -> f32 {
    let l = light_dir();
    if l.y < 0.03 {
        return 1.0;
    }
    let t = textures[u32(scene.cloud_shadow.x) - 1u];
    let half = i32(scene.cloud_shadow.y) / 2;
    let mid = textureLoad(t, vec2(half, half), 0).g;
    let q = rel.xz + l.xz * (mid - rel.y) / l.y;
    let uv = q / CLOUD_SHADOW_SPAN + 0.5;
    var through = 0.0;
    if any(uv < vec2(0.0)) || any(uv > vec2(1.0)) {
        // Past the map, the deck's mean over it (a 3 x 3 grid of taps), not an open sky: at 1 a
        // storm's far land, the fog's far steps and the sky's march were sunlit beyond a hard
        // straight edge (lkmxS1's rain vista). Bliss's cloud shadow has no edge to cross.
        for (var i = 0; i < rolled(9); i++) {
            let g = vec2(f32(i % 3), f32(i / 3)) / 3.0 + 1.0 / 6.0;
            through += textureSampleLevel(t, linear_clamp, g, 0.0).r / 9.0;
        }
    } else {
        through = textureSampleLevel(t, linear_clamp, uv, 0.0).r;
    }
    // Fading in as the light climbs: long low shadows from far clouds would smear across the land.
    return mix(1.0, through, smoothstep(0.03, 0.15, l.y));
}

fn cloud_shadow(rel: vec3<f32>) -> f32 {
    // Remix's opaque clouds cast their own (`base:look_remix_clouds`).
    if remix_clouds_on() {
        return remix_cloud_shadow(rel);
    }
    // Where the land is lit from the physical sky, Bliss's, worked out here per pixel (`bc_shadow`):
    // no map, so no edge to it (the rain vista's straight one lay in our map's image, lkcmA1).
    if land_from_sky() {
        return bc_shadow(rel);
    }
    return cloud_shadow_map(rel);
}
fn cloud_shadow_map(rel: vec3<f32>) -> f32 {
    // In the HDR world the soft clouds' own shadow, where their map is (Bliss's cloud masses throw
    // shadow patches across the land; the blocky picture's matched nothing in the sky).
    if scene.frame.x > 0.5 && scene.cloud_shadow.x > 0.5 {
        return soft_cloud_shadow_map(rel);
    }
    let c = scene.clouds;
    let l = light_dir();
    if c.x < 0.5 || l.y < 0.03 {
        return 1.0;
    }
    let t = (c.z + CLOUD_SLAB * 0.5 - rel.y) / l.y;
    if t <= 0.0 {
        return 1.0;
    }
    let tex = u32(c.x - 0.5);
    let dims = vec2<f32>(textureDimensions(textures[tex]));
    let q = scene.cloud_cells.xy + (rel.xz + l.xz * t) / c.y - vec2(0.5);
    let base = floor(q);
    let f = q - base;
    let u = f * f * (3.0 - 2.0 * f);
    let o = scene.cloud_cells.zw;
    let a = cloud_cell_of(tex, base, o, dims, c.w);
    let b = cloud_cell_of(tex, base + vec2(1.0, 0.0), o, dims, c.w);
    let d = cloud_cell_of(tex, base + vec2(0.0, 1.0), o, dims, c.w);
    let e = cloud_cell_of(tex, base + vec2(1.0, 1.0), o, dims, c.w);
    var cover = mix(mix(a, b, u.x), mix(d, e, u.x), u.y);
    if cover > 0.02 && cover < 0.98 {
        cover = clamp(cover + cloud_fuzz(base + o + f) * 0.45, 0.0, 1.0);
    }
    // Fading in as the light climbs: long low shadows from far clouds would smear across the land.
    let lift = smoothstep(0.03, 0.15, l.y);
    // The sky's puffs fill in over this range of the blend at their middle (`cloud_density`), and
    // their shade's edge is wider than the cloud's own, a few blocks of soft penumbra (at 0.35-0.6
    // it was a hard polygon on open sand); a little lighter in the middle (0.8 before).
    return 1.0 - 0.72 * smoothstep(0.22, 0.75, cover) * lift;
}

// ---- the rain's cloud deck, shared by the sky and the light ----

// The deck's large forms at `cell` (the cloud picture's cells, absolute: the place in the cell plus
// the cell, as `scene.cloud_cells` and the sky's `uv` give them), 0..1: masses about nine cells
// (a hundred blocks) across with forms of forty inside them. Low where the deck breaks open, high
// where it stands up in towers. At three and a half cells the deck read as small repeating lumps,
// "scales", beside Bliss's clouds hundreds of blocks big (Ronald: "Still looks so much worse the
// bliss why ?", 11-05).
fn deck_field(cell: vec2<f32>) -> f32 {
    return noise3(vec3(cell.x / 9.0, 5.5, cell.y / 9.0)) * 0.7 + noise3(vec3(cell.x / 3.5, 9.5, cell.y / 3.5)) * 0.3;
}

// How open the deck is at a field value `n`, 0 closed to 1 a clear break; `wide` (0..1) opens the
// breaks further (toward the sun, where light breaks through).
fn deck_open(n: f32, wide: f32) -> f32 {
    // At 0.24-0.4 a break opened in about one place in twenty and no beams showed (c2f2eb1c).
    return 1.0 - smoothstep(0.32 + 0.08 * wide, 0.46 + 0.08 * wide, n);
}

// ---- light on things ----

// Block light (red, green and blue levels 0..1) as color: warm firelight, whiter right at the
// source. (Its flicker is each flame's own, `fire_lit`, before this: the two sines over 2-block
// cells it had flickered in bands across the world, not per torch.)
fn block_light(b: vec3<f32>, pos: vec3<f32>) -> vec3<f32> {
    let m = max(max(b.x, b.y), b.z);
    if m <= 0.0 {
        return vec3(0.0);
    }
    // Wider pools than the levels alone give (Valheim's fires light a wide ring of ground): the
    // dim edge of a torch's reach brought up.
    let curve = pow(vec3(brightness_curve(b.x), brightness_curve(b.y), brightness_curve(b.z)), vec3(0.9));
    // White light (torches, lanterns) is warmed; colored light keeps its color.
    let grey = 1.0 - (m - min(min(b.x, b.y), b.z)) / m;
    let warm = mix(vec3(1.0), mix(vec3(1.0, 0.56, 0.26), vec3(1.0, 0.82, 0.62), m * m), grey);
    // A little less than the levels alone gave: wider at 1.55, the middle of the pool went yellow.
    return curve * warm * 1.4;
}

// ---- living fire (12-03) ----
//
// Ronald: "Torches and flames should look like real fire and actually flicker." Each flame flickers
// on its own (`flame_flicker`), from smooth noise in three bands and a draught now and then, never a
// loop: real fire puffs at about 1.5 / sqrt(width in metres) Hz (a torch's head ~7.5 Hz, a
// campfire ~2 Hz), with a slow drift of some 5 % over seconds, its spectrum falling steeply above
// (notes/research/living-fire-2026-12-03.md). Minecraft's one world-wide 2 % walk and Remix's still
// lights are what it goes past.

// `base:fx_fire`: how much flames move and their light flickers, 0..2 (1 as made).
const OPT_FIRE: u32 = 160u;
// How many flames the engine sends (`client::flames::FLAMES`, `scene.flames`).
const FLAMES: u32 = 32u;

fn fire_strength() -> f32 {
    return clamp(fantasy_opt(OPT_FIRE), 0.0, 2.0);
}

// The flames' clock: the shaders' seconds folded every 1024 s (the noise's lattice keeps its
// precision; a step once in 17 minutes). Scripted runs pin it unless `--record 1`.
fn fire_time() -> f32 {
    let t = scene.params.w;
    return t - floor(t / 1024.0) * 1024.0;
}

fn fire_hash(i: i32, s: u32) -> f32 {
    var h = u32(i) * 747796405u + s * 2891336453u + 1013904223u;
    h = ((h >> ((h >> 28u) + 4u)) ^ h) * 277803737u;
    h = (h >> 22u) ^ h;
    return f32(h) * (1.0 / 4294967295.0);
}

// Smooth value noise along `x`, -1..1, stream `s`.
fn fire_noise(x: f32, s: u32) -> f32 {
    let i = floor(x);
    let f = x - i;
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    return mix(fire_hash(i32(i), s), fire_hash(i32(i) + 1, s), u) * 2.0 - 1.0;
}

// A flame's flicker at time `t` (`fire_time`), `seed` its own number (0..1): x its brightness as a
// factor (1 on average), yzw how far its light's middle has moved (blocks), so shadows and a pool's
// edge waver. Three bands at rates no two of which share a beat (0.53, 2.3 and 7.4 Hz, amplitudes
// falling about as 1/f), and a draught: a slow envelope that now and then rises and sets the flame
// swinging at ~5 Hz for a few seconds, brighter while it lasts (a candle in a gust, cpldcpu's
// photodiode). At strength 1 the brightness spans about +-25 %, the light's middle a few
// hundredths of a block, more upward than sideways. Strength 0: still. (+-10 % at first: f1 at
// night, a torch's pool on the floor moved 3 % on screen, the room under 1 %: no flicker to see.)
fn flame_flicker(seed: f32, t: f32) -> vec4<f32> {
    let k = fire_strength();
    if k <= 0.0 {
        return vec4(1.0, 0.0, 0.0, 0.0);
    }
    let s = u32(seed * 1048576.0);
    let o = seed * 97.0;
    let slow = fire_noise(t * 0.53 + o, s);
    let mid = fire_noise(t * 2.3 + o * 1.7, s + 1u);
    let fast = fire_noise(t * 7.4 + o * 2.9, s + 2u);
    let gust = pow(max(fire_noise(t * 0.17 + o * 0.3, s + 3u), 0.0), 2.0);
    let swing = sin(t * 31.4 + o * 6.28) * gust;
    let n = slow * 0.45 + mid * 0.33 + fast * 0.17 + swing * 0.5 + gust * 0.25;
    let bright = max(1.0 + 0.22 * k * n, 0.3);
    let side = vec2(fire_noise(t * 1.7 + o * 1.3, s + 4u), fire_noise(t * 1.9 + o * 2.1, s + 5u)) * 0.03 + vec2(swing * 0.04, 0.0);
    let up = (mid * 0.5 + fast * 0.5) * 0.035;
    return vec4(bright, vec3(side.x, up, side.y) * k);
}

// A flame's own number from its cell `p`, 0..0.96: `client::flames::seed`'s, so a torch's flame
// (`shaders/block/flame.wgsl`) and its light (`scene.flames`) flicker together.
fn flame_seed(p: vec3<i32>) -> f32 {
    var h = (bitcast<u32>(p.x) * 0x9E3779B1u) ^ (bitcast<u32>(p.y) * 0x85EBCA77u) ^ (bitcast<u32>(p.z) * 0xC2B2AE3Du);
    h = (h ^ (h >> 15u)) * 0x2C1B3C6Du;
    h = h ^ (h >> 12u);
    return f32(h >> 8u) / 16777216.0 * 0.96;
}

// Smooth value noise over the plane `p`, -1..1, stream `s` (the flame's tongues).
fn fire_noise2(p: vec2<f32>, s: u32) -> f32 {
    let i = floor(p);
    let f = p - i;
    let u = f * f * (3.0 - 2.0 * f);
    let r = i32(i.y) * 7919 + i32(i.x);
    let a = fire_hash(r, s);
    let b = fire_hash(r + 1, s);
    let c = fire_hash(r + 7919, s);
    let d = fire_hash(r + 7920, s);
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y) * 2.0 - 1.0;
}

// The hand's light's flicker (a torch held: its own seed, the same flame wherever the player goes).
fn hand_flicker() -> f32 {
    return flame_flicker(0.618, fire_time()).x;
}

// How much a texel of a fire's own art is fire: bright and saturated (flame, embers, a lantern's
// glow) or near-white with a tint (a flame's core); 0 for logs, stone, metal, wax.
fn fire_texel(c: vec3<f32>) -> f32 {
    let mx = max(c.r, max(c.g, c.b));
    let sat = (mx - min(c.r, min(c.g, c.b))) / max(mx, 1e-4);
    let hot = select(0.0, 1.0, mx > 0.92 && sat > 0.15);
    return max(smoothstep(0.55, 0.8, mx) * smoothstep(0.35, 0.6, sat), hot);
}

// A torch's drawn flame (`shaders/block/flame.wgsl`, the soul torch's `soul_flame.wgsl`): the whole
// of it, there on the planes' 32 px grid (10 x 15 texels); `soul` picks soul fire's colours. Its
// comments are flame.wgsl's (moved here 12-06 so both torches share one flame).
const TORCH_FLAME_GRID: vec2<f32> = vec2(10.0, 15.0);

fn torch_flame_shade(albedo: vec4<f32>, light: vec3<f32>, uv: vec2<f32>, pos: vec3<f32>, soul: bool) -> vec4<f32> {
    // The torch's own textures (its stick and head, solid texels) as any block's, its glowing head
    // flickering with the flame (`flame_glow`).
    if albedo.a > 0.5 {
        if light.x < -0.5 {
            return albedo;
        }
        return flame_glow(albedo, light, uv, pos);
    }
    if light.x < -1.5 {
        return vec4(0.0);
    }
    // The torch's cell: the flame reaches up to 0.2 above it on a wall torch.
    let cell = vec3<i32>(floor(pos - vec3(0.0, 0.2, 0.0)));
    let seed = flame_seed(cell);
    // Fire at 0: no drawn flame, the plain torch (as with the pack off).
    let k = fire_strength();
    if k <= 0.0 {
        return vec4(0.0);
    }
    let t = fire_time();
    let s = u32(seed * 1048576.0) + 17u;
    let o = seed * 113.0;
    // (The second plane's texture runs mirrored, `blocks::torch_flame`: the two show different
    // tongues from one field.)
    let plane = 0.0;
    let fl = flame_flicker(seed, t);
    // Each texel's middle: x -1..1 across, y 0 at the bottom to 1 at the top.
    let q = (floor(clamp(uv, vec2(0.0), vec2(0.9999)) * TORCH_FLAME_GRID) + 0.5) / TORCH_FLAME_GRID;
    let x = (q.x - 0.5) * 2.0;
    let y = 1.0 - q.y;
    // Taller as it burns brighter.
    let h = clamp(0.8 + (fl.x - 1.0) * 0.75 + 0.07 * fire_noise(t * 3.1 + o, s), 0.55, 1.0);
    let r = y / h;
    // It leans with its draught (the light's sideways move) and its own slow sway, more higher up.
    let lean = (fl.y + fl.w) * 4.0 + 0.18 * k * fire_noise(t * 1.3 + o + plane, s + 1u);
    let xs = x - lean * r * r;
    // A teardrop sitting on the head: widest a fifth of the way up, pointed at the tip.
    let w = 0.78 * pow(max(1.0 - r, 0.0), 0.75) * smoothstep(-0.25, 0.22, r);
    // Tongues: noise scrolled upward, finer and stronger toward the tip.
    let rise = t * 3.4;
    let n = fire_noise2(vec2(xs * 2.1 + plane, y * 2.7 - rise) + vec2(o, o * 0.7), s + 2u) * 0.65
        + fire_noise2(vec2(xs * 4.3 - plane, y * 5.5 - rise * 1.6) + vec2(o * 1.3, o), s + 3u) * 0.35;
    var heat = 1.0 - abs(xs) / max(w, 1e-3) - r * 0.45 + n * mix(0.18, 0.55, clamp(r, 0.0, 1.0)) * min(k, 1.0);
    if r > 1.1 || heat < 0.1 {
        return vec4(0.0);
    }
    if light.x < -0.5 {
        return vec4(1.0);
    }
    var c = vec3(0.62, 0.12, 0.03);
    if heat > 0.72 {
        c = vec3(1.0, 0.93, 0.7);
    } else if heat > 0.5 {
        c = vec3(1.0, 0.72, 0.26);
    } else if heat > 0.28 {
        c = vec3(0.98, 0.42, 0.08);
    }
    // A soul flame (`soul_flame.wgsl`, the soul torch): the same four steps in soul fire's cold
    // colours, a near-white cyan core, cyan, teal and a deep blue rim.
    if soul {
        c = vec3(0.03, 0.22, 0.42);
        if heat > 0.72 {
            c = vec3(0.82, 1.0, 1.0);
        } else if heat > 0.5 {
            c = vec3(0.4, 0.92, 1.0);
        } else if heat > 0.28 {
            c = vec3(0.12, 0.62, 0.8);
        }
    }
    // It gives light, so it is its own brightness, not the light on it.
    return vec4(c * 2.4 * fl.x, 1.0);
}

// A fire block's own drawn flame (campfire, fire, lantern: `flame_glow.wgsl`): its fire texels at
// least full bright and flickering with its light (the same seed as `scene.flames` gets, by its
// cell; a campfire's planes reach 0.3 above it), shimmering with a noise scrolled upward on its
// texel grid, so neighbouring fires never pulse or loop together. Other texels as any block's.
fn flame_glow(albedo: vec4<f32>, light: vec3<f32>, uv: vec2<f32>, pos: vec3<f32>) -> vec4<f32> {
    let g = fire_texel(albedo.rgb);
    let k = fire_strength();
    if g <= 0.0 || k <= 0.0 {
        return vec4(albedo.rgb * light, albedo.a);
    }
    let seed = flame_seed(vec3<i32>(floor(pos - vec3(0.0, 0.32, 0.0))));
    let t = fire_time();
    let fl = flame_flicker(seed, t);
    let q = floor(uv * 32.0);
    let n = fire_noise2(vec2(q.x * 0.35, q.y * 0.3 + t * 3.0) + vec2(seed * 97.0), u32(seed * 1048576.0) + 29u);
    let glow = max(light, vec3(1.0)) * fl.x * (1.0 + 0.18 * min(k, 1.0) * n);
    return vec4(albedo.rgb * mix(light, glow, g), albedo.a);
}

// Block light levels `b` (0..1 per channel) at `rel` (camera relative) with the flames' flicker: the
// flames near the camera (`scene.flames`) whose own level here, had nothing stood between (a level
// a block, as the lightmap spreads it), matches the pixel's are where its light came from; its
// levels scaled by their brightness, and moved by how much nearer or farther each flame's light now
// is (a level a block), weighted by how well each matches and how bright it is. One whose light
// would be far brighter here is behind a wall; none matching (a pool lit from farther than the
// list reaches), as it was. No lightmap is made again: the light is the mesh's, scaled.
// The brightness goes on the light, not the level (`FIRE_GAIN`, times the lamp light at the call):
// through Bliss's steep curve a 9 % level by the torch was 80 % more light. The level takes only
// the move, as the lightmap would have had the flame there.
var<private> FIRE_GAIN: f32 = 1.0;
fn fire_lit(b: vec3<f32>, rel: vec3<f32>) -> vec3<f32> {
    FIRE_GAIN = 1.0;
    let m = max(max(b.x, b.y), b.z);
    let n = min(u32(scene.flame_info.x), FLAMES);
    if m <= 0.0 || n == 0u || fire_strength() <= 0.0 {
        return b;
    }
    let level = m * 15.0;
    let t = fire_time();
    var weight = 0.0;
    var scale = 0.0;
    var bright = 0.0;
    for (var i = 0u; i < n; i++) {
        let f = scene.flames[i];
        let e = floor(f.w);
        let d = rel - f.xyz;
        // The lightmap's level here from this flame alone (taxicab, from its cell's middle; the
        // face's corners smooth it, so half a block of slack).
        let here = e - max(abs(d.x) + abs(d.y) + abs(d.z) - 0.5, 0.0);
        let miss = abs(here - level);
        if here <= 0.0 || miss > 2.5 {
            continue;
        }
        let w = (1.0 - miss / 2.5) * here * here;
        let fl = flame_flicker(f.w - e, t);
        // Its middle moved: nearer gains a level a block, farther loses one.
        let gain = length(d) - length(d - fl.yzw);
        scale += w * max(level + gain, 0.0) / level;
        bright += w * fl.x;
        weight += w;
    }
    if weight <= 0.0 {
        return b;
    }
    FIRE_GAIN = bright / weight;
    return clamp(b * (scale / weight), vec3(0.0), vec3(1.0));
}

// How much a surface with normal `n` faces the sun. With the sun low its light wraps a little
// over the tops, which are otherwise only grazed: the warm ground of the golden hour.
fn sun_facing(n: vec3<f32>) -> f32 {
    let wrap = 0.45 * (1.0 - smoothstep(0.05, 0.3, abs(scene.sun.y)));
    return max((dot(n, light_dir()) + wrap) / (1.0 + wrap), 0.0);
}

// The light the player holds (`scene.hand`, `scene.hand_light`: a torch, a lantern) at `rel`
// (camera relative) on a surface facing `n`, as block light levels per channel: it falls off a
// level a block, as placed torches do, and is a little weaker on faces turned away (`n` zero: no
// facing, particles). Nights are dark by design and torches light the way (Ronald, 11-04).
fn held_light(rel: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let l = scene.hand_light.rgb;
    if max(max(l.x, l.y), l.z) <= 0.0 {
        return vec3(0.0);
    }
    let to = scene.hand.xyz - rel;
    let d = length(to);
    var facing = 0.85;
    if dot(n, n) > 0.5 {
        facing = mix(0.5, 1.0, clamp(dot(n, to / max(d, 1e-3)), 0.0, 1.0));
    }
    // A warm pool that lights the path ahead and fades into the dark over its eight to ten blocks (Ronald, 11-05: "between the two", Bliss's small pool at the hand and ours, a level a
    // block to fourteen, which lit the whole night forest like dusk). It still lights the way.
    // (From 2.5 blocks, gone by 10: at 6-11 all within six blocks kept its full light and a close
    // forest still read as dusk, PC sht_torch.)
    let pool = 1.0 - smoothstep(2.5, 10.0, d);
    return max(l - vec3(d / 15.0), vec3(0.0)) * facing * pool;
}

// Light arriving at a surface with normal `n`. `light` is the world's (sky, red, green, blue, 0..1),
// `shadow` 1 where the sun reaches it, `ao` the corner shading, `rel` where it is from the camera.
// How much of block light shows where the sky's light is `sky` (0..1): all of it at night and
// under cover, a quarter in the open by day. Vanilla takes the brighter of the two, not their sum:
// summed, a lamp's level 15 at noon washed the stone about it out to a pale, glassy blue (First
// hours' Starheart lantern, 11-05).
fn block_by_day(sky: f32) -> f32 {
    // By the sun's height, not the daylight value: that stays above zero at night, and a torch
    // at midnight lost some of its warmth.
    return 1.0 - 0.75 * smoothstep(0.5, 1.0, sky) * smoothstep(0.0, 0.25, scene.sun.y);
}

// The sun's light through leaves in the HDR world, as a share of the sun's (times the leaf's paint):
// looking toward the sun a crown glows (Bliss's leaves up to about ten times brighter that way, never
// black), a little all round as light passes through the thin leaves; `shadow` the sun's reach there,
// `sky` the sky light level (none deep in the dark of a canopy), `rel` camera relative. 0 without
// the HDR world. Far crowns (`fs_lod`) call it too, so near and far tops light alike.
fn leaf_through(rel: vec3<f32>, shadow: f32, sky: f32) -> f32 {
    if scene.frame.x < 0.5 {
        return 0.0;
    }
    let back = max(-dot(normalize(rel), light_dir()), 0.0);
    let open = smoothstep(0.4, 0.9, sky);
    return (pow(back, 4.0) * 1.6 + 0.12) * light_strength() * mix(0.25, 1.0, shadow) * open;
}

fn light_on(n: vec3<f32>, light: vec4<f32>, shadow: f32, ao_in: f32, pos: vec3<f32>, rel: vec3<f32>) -> vec3<f32> {
    return light_on_surface(n, light, shadow, ao_in, pos, rel, 1.0);
}

fn light_on_surface(n: vec3<f32>, light: vec4<f32>, shadow: f32, ao_in: f32, pos: vec3<f32>, rel: vec3<f32>, hand_vis: f32) -> vec3<f32> {
    let ao = mix(ao_in, 1.0, clamp(fantasy_opt(OPT_AO_TEST), 0.0, 1.0));
    if land_from_sky() {
        return light_on_bliss(n, light, shadow, ao, pos, rel, hand_vis);
    }
    let p = palette();
    // The sky's light falls off steeply under cover (Bliss's lightmap, (L^15 x 2 + L^2.5) / 3: 1 in the
    // open, 0.39 a step under, 0.21 two): a forest floor sits a few times below open shade, the open
    // stays as it was.
    let steep = look_knob(OPT_SHADE);
    // In the HDR world halved, not a third (Bliss's own curve: 1.5 in the open): a forest floor
    // under a canopy sits at sky light 13-14 of 15, where a third gave it a third of Bliss's
    // ambient (floor 44-51 against Bliss's 127-149; Trees' /tk light grid, 11-06).
    // By day only, eased out through dusk and dawn: at night the moon's sky light took it too and
    // the night land came out 60 % brighter (22:00 land luma 23 against 14; Shader's shprJ, 11-06).
    let bliss_sky = select(0.0, smoothstep(-0.1, 0.02, scene.sun.y), scene.frame.x > 0.5);
    let sky = (pow(light.x, 15.0 * steep) * 2.0 + pow(light.x, 2.5 * steep)) / mix(3.0, 2.0, bliss_sky);
    let under = under_leaves(light.x);
    let leaves = mix(vec3(1.0), under_tint(), under * 0.5);
    // More of the sky's light comes from above than from the sides, and less from below: tops 1,
    // sides 0.75, bottoms 0.5 (Complementary's), so shade still shows form.
    // Under rain's overcast more so (tops 1, sides 0.6, bottoms 0.2): the sky's light is nearly all
    // the light then, and even from all round it made the land flat.
    var hemi = mix(0.75 + 0.25 * n.y, 0.6 + 0.4 * n.y, rain_amount());
    // In the HDR world by clear sky Bliss's split by facing: tops 2.5, sides 0.93, bottoms 0.2
    // (with the curve above, a top in the shade takes 3.75x what it did): crowns lit from above
    // with dark sides and gaps, and a forest floor as bright as Bliss's (the vista from above and
    // Trees' forest, k6 runs, 11-06).
    if bliss_sky > 0.0 {
        let facing = select(mix(0.93, 0.2, -n.y), mix(0.93, 2.5, n.y), n.y >= 0.0);
        hemi = mix(hemi, mix(facing, hemi, rain_amount()), bliss_sky);
    }
    var c = p.ambient * sky * hemi * ao * leaves;
    // In the HDR world a cloud overhead takes some of the sky's light too, not the sun's alone: with
    // the sky's full fill a cloud's shadow kept the land at about 0.72 of its lit brightness, where
    // Bliss's shaded forest falls to 0.4-0.6 (PC shcs_off/shcs_on against Bliss's vista, 11-06).
    // (The map's part alone: the physical sky's branch returned above. `soft_cloud_shadow` asked
    // `land_from_sky` again, and every `light_on` carried a dead copy of the whole cloud noise, ~12 k
    // expressions, into a driver that inlines it: PowerVR, Pixel 10, 12-03. The same value.)
    if scene.frame.x > 0.5 && scene.cloud_shadow.x > 0.5 {
        c *= mix(0.6, 1.0, soft_cloud_shadow_map(rel));
    }
    // Under a forest's canopy most of the floor's light is the sun's, come down through the leaves:
    // green and soft (a rainforest's floor gets 1-2 % of the sun, more of it this way than from the
    // sky). Without it the floor of Plants' rainforest sat at luma 12-17 at noon, under the daytime
    // targets' 15-60 for deep forest shade (Lighting's canopy check, 11-04).
    c += p.sun * light_strength() * 0.045 * under_tint() * under * hemi * ao;
    // At golden hour the sky round the low sun glows: a warm fill from its side of the sky, on
    // the faces turned that way; those turned away keep the sky's cool light (Valheim's warm light,
    // blue shade).
    let l = light_dir();
    let side = normalize(vec3(l.x, 0.0, l.z) + vec3(1e-4, 0.0, 0.0));
    let toward = clamp(dot(n, side) * 0.5 + 0.5, 0.0, 1.0);
    let glow_k = fantasy_opt(OPT_GLOW_FILL);
    c += p.glow * golden() * 0.35 * select(1.0, glow_k, glow_k >= 0.0) * mix(0.3, 1.1, toward) * sky * hemi * ao * leaves;
    // Direct light only where the sky reaches (it keeps caves out of reach of the traced shadow's
    // gaps), and without corner shading: corners are dark where little sky gets in.
    // Under a forest's canopy the sun comes through the gaps the shadow map shows at nearly its
    // full strength (sunflecks), though the leaves cut the sky light there to 0.6-0.8.
    let c_open = min(canopy(), 1.0);
    let open = smoothstep(mix(0.5, 0.25, c_open), mix(0.95, 0.55, c_open), light.x);
    let sun_part = p.sun * light_strength() * sun_facing(n) * shadow * open * mix(0.75, 1.0, ao);
    c += sun_part;
    LIGHT_SUN = sun_part;
    // The ground round a lightning strike, lit by it (the HDR world). A held torch's light where it
    // is brighter than the placed lights there (no doubling). Neither in a calm scene (`CALM`).
    var held = vec3(0.0);
    if !CALM {
        c += lightning_glow_at(rel) * sky * hemi * ao;
        held = held_light(rel, n) * hand_flicker() * hand_vis;
    }
    let blocks = block_light(max(fire_lit(light.yzw, rel), held), pos) * FIRE_GAIN * mix(0.5, 1.0, ao) * block_by_day(light.x);
    NIGHT_SKY_SHARE = night_sky_share(c, blocks);
    c += blocks;
    // A floor so caves are never quite black: the dimension's own and the Brightness setting.
    // (Where the land is lit from the physical sky, Bliss's minimum light, `light_on_bliss`: ours of
    // 0.006 to 0.03 was 25-120 x Bliss's 0.01 / 41 and lit the night land green, lkmxS1.)
    let floor_light = max(brightness_curve(scene.light.x) * 0.25, mix(0.006, 0.03, scene.light.y));
    c += vec3(floor_light) * vec3(0.85, 0.9, 1.0) * ao;
    LIGHT_ALL = c;
    return c;
}

// The land's light as Bliss's lighting pass (composite1.fsh and diffuse_lighting.glsl, method only;
// the lighting batch, 11-25), where the land is lit from the physical sky:
//  - the sun: `shadow` (the map, or past it the lightmap's fallback, `sun_shadow`) x its facing,
//    clamp((n . l x 255 - 15) / 240): no sky-light gates on it and no AO;
//  - the sky's light: the ambient x its facing, max((n.y / 2 + 0.5)^0.1 + 1.5 (n / |n|1).y,
//    0.2 + 0.8 (1 - L)) (tops 2.5, sides 0.93, bottoms 0.2 in the open, all round toward 1 in a
//    cave), x its lightmap curve ((L^15 x 2 + L^2.5) x 0.5, L offset min((L - 0.05) x 1.06, 1)) x 0.7;
//  - lamps and its minimum light added, and the AO on all but the sun.
// Replaced on this path: the sun cut by the sky light (0.65 x 0.04 of it on a cave wall at sky
// level 9), the rain's hemisphere, the clouds' shadow on the sky's light, the canopy's sun fill and
// tint, the golden glow fill, the day/night divisor and the AO on the sun.
fn light_on_bliss(n: vec3<f32>, light: vec4<f32>, shadow: f32, ao: f32, pos: vec3<f32>, rel: vec3<f32>, hand_vis: f32) -> vec3<f32> {
    let p = palette();
    let l = min(max(light.x - 0.05, 0.0) * 1.06, 1.0);
    // `look_shade` steepens or flattens the fall-off under cover (0: none, the open's light everywhere).
    let steep = look_knob(OPT_SHADE);
    let curve = (pow(l, 15.0 * steep) * 2.0 + pow(l, 2.5 * steep)) * 0.5;
    let dir_y = n.y / max(abs(n.x) + abs(n.y) + abs(n.z), 1e-4) * 1.5;
    var facing = max(pow(n.y * 0.5 + 0.5, 0.1) + dir_y, 0.2 + (1.0 - l) * 0.8);
    // Bliss's SSAO (`base:look_ssao`): the sky's facing capped where the point is closed in, and the
    // shade on all but the sun the darker of the blocks' corner shading and SSAO^6.
    var shade = ao;
    if fantasy_opt(OPT_SSAO) > 0.5 {
        SURFACE_SSAO = screen_shade_at(rel, true);
        var s = SURFACE_SSAO;
        if s < 0.0 {
            s = 1.0;
        }
        let open = pow(1.0 - sqrt(1.0 - s), 2.0);
        facing = min(facing, mix(0.95, 2.5, open));
        shade = min(ao, pow(s, 6.0));
    }
    // `look_fill`: the sky's light in the shade (0: none, sun and block light only).
    var indirect = p.ambient * facing * curve * 0.7 * look_knob(OPT_FILL);
    let dome = sky_dome_k();
    if dome > 0.0 {
        indirect = sky_dome_light(n) * (curve / 1.5) * dome;
    } else if scene.rt.x < 1.5 && open_sky() {
        // Low sun colours the sky on its side of the horizon even
        // before the direct shadow pass switches from moon to sun.
        // Use the sky gradient only on diffuse fill, never lamps or GI.
        let dusk = smoothstep(-0.32, -0.08, scene.sun.y)
            * (1.0 - smoothstep(0.03, 0.45, scene.sun.y));
        let clear_sky = 1.0 - 0.8 * rain_amount();
        let sky_side = dot(n.xz, scene.sun.xz);
        let horizon = vec3(0.80, 0.86, 0.98)
            + vec3(0.52, 0.29, 0.09) * sky_side;
        indirect *= mix(vec3(1.0), horizon, dusk * clear_sky * l);
    }
    // Under overcast skies the diffuse fill loses the warm horizon
    // cast. Keep the skylight gradient under cover, and leave lamps,
    // lightning, direct sunlight and the night palette independent.
    if open_sky() {
        let cloudy = rain_amount() * smoothstep(0.0, 0.3, scene.sun.y);
        let sky = mix(indirect, vec3(bliss_luma(indirect)) * vec3(0.86, 0.97, 1.1), 0.65);
        indirect = mix(indirect, sky * mix(0.60, 0.87, l), cloudy);
    }
    var held = vec3(0.0);
    if !CALM {
        indirect += lightning_glow_at(rel) * curve;
        held = bliss_held_light(rel) * hand_flicker() * hand_vis;
    }
    let look = normalize(rel + vec3(0.0, 1e-6, 0.0));
    let floor_light = vec3(max(bliss_min_light(), dimension_floor())) * (1.0 + 0.7 * dot(n, look));
    let blocks = bliss_block_light(max(fire_lit(light.yzw, rel), held)) * FIRE_GAIN;
    // A plant's blade takes the sun by its own face (`BLADE_N`, toward the eye), the sky still as
    // the ground's (Bliss: the sun's NdotL on the blade's own normal, only the sky facing forced for
    // grass, composite1.fsh:1005, 1115; gap table #14). Lit at sun.y as if facing up, every blade
    // of a meadow took the same light.
    let sun_n = select(n, BLADE_N, dot(BLADE_N, BLADE_N) > 0.5);
    var sun_part = p.sun * light_strength() * clamp((dot(sun_n, light_dir()) * 255.0 - 15.0) / 240.0, 0.0, 1.0) * shadow;
    if shadow > 0.0 {
        sun_part *= shadow_tint_at(rel, n);
    }
    LIGHT_SUN = sun_part;
    NIGHT_SKY_SHARE = night_sky_share(indirect + sun_part, blocks);
    let c = (indirect + blocks + floor_light) * shade + sun_part;
    LIGHT_ALL = c;
    return c;
}

// Bliss's block light (diffuse_lighting.glsl, method only), where the land is lit from the physical
// sky: per level (1 - sqrt(1 - L))^2 x 2 (a small, steep pool: 2 at 15, 0.17 at half), white light
// its torch colour (1, 0.75, 0.65) and coloured light its own, x its autoBrightness mix(1, 30,
// exp(-10 x the view's exposure)) so a torch still shows by day, / 41; added to the sky's light.
// Replaced on this path: the engine's curve ^0.9, the warm ramp, x1.4, the flicker and the cut to a
// quarter in daylit open air (`block_by_day`).
fn bliss_block_light(b: vec3<f32>) -> vec3<f32> {
    let m = max(max(b.x, b.y), b.z);
    if m <= 0.0 {
        return vec3(0.0);
    }
    let r = vec3(1.0) - sqrt(max(vec3(1.0) - b, vec3(0.0)));
    let curve = r * r * 2.0;
    let grey = 1.0 - (m - min(min(b.x, b.y), b.z)) / m;
    let colour = mix(vec3(1.0), vec3(1.0, 0.75, 0.65), grey);
    // (The average sunlit view's mean, post.wgsl's `EXPOSURE_REF`, before the first frame's.)
    var mean = 0.35;
    if scene.frame_look.w > 0.5 {
        let e = textureLoad(textures[u32(scene.frame_look.w) - 1u], vec2(0, 0), 0).g;
        if e == e && e > 0.0 {
            mean = e;
        }
    }
    var exposure = 0.18 / log2(2.5 * mean * BLISS_UNITS + 1.045) * 0.62;
    // The exposure the frame applies, as Bliss's (its `exposure`, deferred.vsh:257-270, is
    // Manual_exposure_value with AUTO_EXPOSURE off): at a fixed exposure (`base:look_exposure_fixed`,
    // in Bliss's units) the lamps take that, not the meter. Reading the meter there, lamp-lit views fed
    // their own gain (a brighter meter, brighter lamps) in shots whose screen exposure was fixed, and
    // like night runs landed apart (RTX parity, 11-27).
    let fixed = fantasy_opt(OPT_EXPOSURE_FIXED);
    if fixed > 0.0 {
        exposure = fixed;
    }
    let auto_k = mix(1.0, 30.0, clamp(exp(-10.0 * exposure), 0.0, 1.0));
    return curve * colour * auto_k / BLISS_UNITS;
}
// Bliss's held light: the lightmap's max with 0.9 x (1 - d / 10)^1.5 (its HANDHELD_LIGHT_RANGE 10),
// in the held light's colour; in place of our wider pool (a level a block, faded 2.5-10 blocks).
fn bliss_held_light(rel: vec3<f32>) -> vec3<f32> {
    let l = scene.hand_light.rgb;
    let m = max(max(l.x, l.y), l.z);
    if m <= 0.0 {
        return vec3(0.0);
    }
    let d = length(scene.hand.xyz - rel);
    return l / m * 0.9 * pow(max(1.0 - d / 10.0, 0.0), 1.5);
}

// What share of a surface's light is the sky's and the moon's, not a lamp's, for the night's blue
// (`display`): set by `light_on` and `light_round` for the pixel they light; 1 for what they don't
// (the sky, clouds). Keyed on where the light comes from, not how bright it is: by brightness, a
// lantern-lit room at midnight went blue-violet too, its light small before the night's exposure
// lifts it (NVIDIA's storeroom, rt-sun-shadows' find, 11-06).
var<private> NIGHT_SKY_SHARE: f32 = 1.0;

fn night_sky_share(sky_part: vec3<f32>, lamp_part: vec3<f32>) -> f32 {
    let s = luma(sky_part);
    let l = luma(lamp_part);
    return clamp(s / max(s + 3.0 * l, 1e-6), 0.0, 1.0);
}

// For what has no normal to speak of (particles, rain, the hand): half the direct light.
fn light_round(light: vec4<f32>, pos: vec3<f32>, rel: vec3<f32>) -> vec3<f32> {
    let p = palette();
    let sky = brightness_curve(light.x);
    var c = p.ambient * sky * 0.85;
    c += p.sun * light_strength() * 0.5 * smoothstep(0.5, 0.95, light.x);
    var held = vec3(0.0);
    if !CALM {
        held = held_light(rel, vec3(0.0)) * hand_flicker();
    }
    let blocks = block_light(max(fire_lit(light.yzw, rel), held), pos) * FIRE_GAIN * block_by_day(light.x);
    NIGHT_SKY_SHARE = night_sky_share(c, blocks);
    c += blocks;
    if land_from_sky() {
        c += vec3(max(bliss_min_light(), dimension_floor()));
    } else {
        c += vec3(max(brightness_curve(scene.light.x) * 0.25, mix(0.006, 0.03, scene.light.y)));
    }
    return c;
}
// Rain and snow's light (`weather.wgsl`). With the land lit from the physical sky, Bliss's particle
// light (all_particles.fsh, method only): the sky's average x 0.5 through its lightmap curve
// ((L^15 x 2 + L^2.5) x 0.5 x 0.7), its minimum light, and the sun through the shadow map (the
// lightmap's (L - 0.8) x 25 where the map isn't) and the clouds' shadow, x (2 HG(0.65) + 0.5) toward
// the sun. Ours before took the sun unshadowed at half strength, and under the 4300 K sun of the
// physical sky the flakes and drops glowed gold over a dark storm (lkmxS1's snow and rain).
// (Bliss itself draws no colour for its weather, only a mask that thins its bloomy fog.)
fn light_weather(light: vec4<f32>, rel: vec3<f32>) -> vec3<f32> {
    if !land_from_sky() {
        return light_round(light, vec3(0.0), vec3(1e4));
    }
    let p = palette();
    let l = light.x;
    var c = p.ambient * 0.5 * (pow(l, 15.0) * 2.0 + pow(l, 2.5)) * 0.35 + vec3(bliss_min_light());
    let mu = clamp(dot(normalize(rel), light_dir()), 0.0, 1.0);
    let g = 0.65;
    let phase = (0.25 - 0.25 * g * g) * pow(1.0 + g * g - 2.0 * g * mu, -1.5) / 3.14;
    let shadow = min(sun_reaches(rel), clamp((l - 0.8) * 25.0, 0.0, 1.0)) * cloud_shadow(rel);
    c += p.sun * light_strength() * shadow * (phase * 2.0 + 0.5);
    let blocks = bliss_block_light(fire_lit(light.yzw, rel)) * FIRE_GAIN;
    NIGHT_SKY_SHARE = night_sky_share(c, blocks);
    return c + blocks;
}
// A dimension's own ambient light as a floor (the Nether's, the End's), where the land is lit from
// the physical sky. The engine keeps `scene.light.x` at 0.04 at least (environment.rs), so the
// overworld's ambient 0 gave a grey floor of 0.0026 under every surface, ten times Bliss's minimum
// light and more than the night's whole sky light: the night land lit neutral grey where Bliss's is
// deep blue, the badlands' terracotta still red (nx3 debug 2, 11-27), shut rooms' corners lifted.
fn dimension_floor() -> f32 {
    return select(0.0, brightness_curve(scene.light.x) * 0.25, scene.light.x > 0.0401);
}
// Bliss's minimum light in ours: max(0.01, night vision x 0.1) of its lighting units, / 41; the
// Brightness setting above its middle counts as night vision.
fn bliss_min_light() -> f32 {
    let vision = max(scene.light.w, clamp(scene.light.y * 2.0 - 1.0, 0.0, 1.0));
    return max(0.01, vision * 0.1) / BLISS_UNITS;
}

// ---- the air: wind and fog (`scene.weather`, from the weather in `mods/base/src/weather.rs`) ----

// Sea level in chiacraft's worlds (`base_api::SEA`): low fog lies on it and in the valleys.
const SEA_LEVEL: f32 = 63.0;

fn hash3(p: vec3<i32>) -> f32 {
    return noise_hash(bitcast<u32>(p.x) * 73856093u ^ bitcast<u32>(p.y) * 19349663u ^ bitcast<u32>(p.z) * 83492791u);
}

fn noise_hash(seed: u32) -> f32 {
    var h = seed;
    h = (h ^ (h >> 16u)) * 0x45d9f3bu;
    h = (h ^ (h >> 16u)) * 0x45d9f3bu;
    h = h ^ (h >> 16u);
    return f32(h & 0xffffffu) / 16777215.0;
}

// Smooth noise 0..1: random values at whole points, blended between.
fn noise3(p: vec3<f32>) -> f32 {
    let i = vec3<i32>(floor(p));
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    // Adjacent lattice coordinates differ by exactly one prime in
    // wrapping u32 arithmetic, including at negative world coordinates.
    let prime = vec3(73856093u, 19349663u, 83492791u);
    let lo = bitcast<vec3<u32>>(i) * prime;
    let hi = lo + prime;
    let xy = vec4(lo.x, hi.x, lo.x, hi.x) ^ vec4(lo.yy, hi.yy);
    let a = mix(mix(noise_hash(xy.x ^ lo.z), noise_hash(xy.y ^ lo.z), u.x),
                mix(noise_hash(xy.z ^ lo.z), noise_hash(xy.w ^ lo.z), u.x), u.y);
    let b = mix(mix(noise_hash(xy.x ^ hi.z), noise_hash(xy.y ^ hi.z), u.x),
                mix(noise_hash(xy.z ^ hi.z), noise_hash(xy.w ^ hi.z), u.x), u.y);
    return mix(a, b, u.z);
}

// The wind where the player is: m/s along the world's x and z, the way it blows.
fn wind_now() -> vec2<f32> {
    return scene.weather.xy;
}

// Where the fog lies along a look `rel` away (camera relative): on the ground about the player (a few
// blocks under the eye), or lower where the look ends lower (the ground there), or on the sea if
// that is higher. Valleys under it fill, hills stand out of it. Pinned to the eye alone, a layer hung
// 5 under a player high above the land and filled the air 24 below that: looking straight down from
// y 120 over a sinkhole at 14:00 went a milky white-out (the world playtester, 11-04).
fn fog_floor(rel: vec3<f32>) -> f32 {
    return max(SEA_LEVEL, min(scene.eye.y - 5.0, scene.eye.y + rel.y));
}

// How foggy the air is at `p` (world): a layer lying on the ground and in the valleys, broken into
// banks that drift with the wind and thin out higher up. 0 in clear weather. Per block.
// A storm's share of the fog (blowing snow or dust: `scene.ground` y and z): it fills the air
// high up and races with the wind instead of lying low.
fn storm() -> f32 {
    return clamp(max(scene.ground.y * smoothstep(5.0, 9.0, length(wind_now())), scene.ground.z), 0.0, 1.0);
}

// A dust storm's air by distance from the eye, 0..1 of its fog: clear near (a bubble of 16 blocks in
// a moderate wind, 8 in the strongest), thickening outward, so the ground about the player stays
// readable and the storm closes only some 90 blocks out, the sky in the same dust (it is fogged
// over 220). The fog filling the air from the eye turned the whole view a flat beige a few blocks
// off (the Recrafted study, item 2a; ImmersiveVFX's sandstorm closes at about 96).
fn dust_reach(p: vec3<f32>) -> f32 {
    let dust = clamp(scene.ground.z, 0.0, 1.0);
    if dust <= 0.0 {
        return 1.0;
    }
    let bubble = mix(16.0, 8.0, smoothstep(7.0, 11.0, length(wind_now())));
    let near = mix(0.12, 1.0, smoothstep(bubble * 0.5, bubble * 3.0, length(p - scene.eye.xyz)));
    return mix(1.0, near * 0.6, dust);
}

// A storm's dust or blowing snow at `p` for the one fog (`fog_march`), per block, `s` its share
// (`storm`): the layers' storm shape (`fog_density_with` at a full storm), which the one fog had
// dropped with the rest of our mist: a dust storm drew a clear blue sky (wx_dust_B2, 11-26).
fn storm_fog_density(p: vec3<f32>, floor: f32, s: f32) -> f32 {
    let h = p.y - floor;
    let low = exp(-max(h - 3.0, 0.0) / 40.0);
    let high = exp(-max(h, 0.0) / 45.0);
    let open = smoothstep(-24.0, -10.0, h);
    let b = mix(smoothstep(0.25, 0.75, fog_banks(p)), 0.3, smoothstep(0.15, 0.45, scene.sun.y));
    return s * air_mist() * dust_reach(p) * open * (low * (0.7 + 0.6 * b) + 0.012 * high) * 0.11;
}

fn fog_density(p: vec3<f32>, floor: f32) -> f32 {
    return fog_density_with(p, floor, fog_banks_at(p, floor));
}

// The banks' noise at `p` (`fog_density`): walked only where the banks count, their mean (0.3)
// elsewhere.
fn fog_banks_at(p: vec3<f32>, floor: f32) -> f32 {
    let s = storm();
    let h = p.y - mix(min(floor, SEA_LEVEL + MIST_TOP), floor, s);
    let low = exp(-max(h - 3.0, 0.0) / mix(7.0 + 12.0 * min(canopy(), 1.0), 40.0, s));
    let open = smoothstep(-24.0, -10.0, h);
    let near_floor = scene.frame.x > 0.5 && p.y - floor < 14.0 && p.y < SEA_LEVEL + MIST_TOP + 50.0;
    // Bliss's banks (`OPT_MIST_DOMES`) stand free in the air, not only by what the ray ends on: the
    // noise all through their height. (With the constant away from the ground they lay as a coat on
    // the crowns, edged by them: the live sheet's banks try.)
    let banks_free = scene.frame.x > 0.5 && fantasy_opt(OPT_MIST_DOMES) > 0.0 && s < 0.5
        && p.y < SEA_LEVEL + MIST_SEA_LEVEL + 24.0;
    if low * open > 0.02 || near_floor || banks_free {
        return fog_banks(p);
    }
    return 0.3;
}

// Banks: a broad octave, and a fine one that both shapes and eats them, rising slowly (one octave
// fewer than before: three noises a step were most of the mist's cost, +3.4 ms on the PC at 3456
// px, Research round 15). Its weight keeps the mix's spread, so the banks cover as much.
fn fog_banks(p: vec3<f32>) -> f32 {
    let drift = vec3(scene.weather_flow.x, 0.0, scene.weather_flow.y) * 0.6;
    let at = p + atmosphere_origin();
    // Keep the broad bank slow, shear the fine mist with passing gusts.
    let q = at - drift;
    let broad = noise3(q * vec3(1.0 / 38.0, 1.0 / 12.0, 1.0 / 38.0));
    let streak = at - vec3(scene.weather_flow.x, 0.0, scene.weather_flow.y);
    let fine = noise3(streak * vec3(1.0 / 9.0, 1.0 / 5.5, 1.0 / 9.0) + vec3(0.0, scene.params.w * 0.03, 0.0));
    return smoothstep(0.45, 0.66, broad * 0.7 + fine * 0.39 - 0.05);
}

// `fog_density` with the banks' noise `banks` given (`fog_banks`): the mist volume takes it once a
// cell and the height's shape at several places through it (`froxel_cell`).
fn fog_density_with(p: vec3<f32>, floor: f32, banks: f32) -> f32 {
    return fog_density_made(p, floor, banks) * fog_strength();
}
// `fog_density_with` as made, before the player's fog strength.
fn fog_density_made(p: vec3<f32>, floor: f32, banks: f32) -> f32 {
    let f = scene.weather.z * dust_reach(p);
    // Every layer but the evening's by the air's own mist (`air_mist`).
    let f_air = air_mist() * dust_reach(p);
    let s = storm();
    // The mist (not a storm's dust or snow) lies below a height of its own, `MIST_TOP` over the
    // sea (`vitals::air`), as Bliss's does: rivers, lakes and valleys fill, and ridges and forests higher up stand
    // out of it. Lying on whatever ground was under it, it blanketed the hills too, and from the
    // forest vista 210 up the dawn mist was a pink-white sea from 04:00 to 08:00 (the Look
    // session's checkpoint, 11-05; the same rule as its HDR path, 5124c25f).
    let h = p.y - mix(min(floor, SEA_LEVEL + MIST_TOP), floor, s);
    // In a forest the morning mist rises into the crowns (a rainforest's lies on its canopy at
    // dawn, 25-35 blocks up).
    let low = exp(-max(h - 3.0, 0.0) / mix(7.0 + 12.0 * min(canopy(), 1.0), 40.0, s));
    let high = exp(-max(h, 0.0) / 45.0);
    // Deep under it, in the ground, there is none.
    let open = smoothstep(-24.0, -10.0, h);
    // The sun thins the banks by day to a third (mornings and evenings keep them); a storm's
    // blowing snow or dust it leaves.
    let burn = mix(1.0, mix(0.35, 1.0, s), smoothstep(0.25, 0.65, scene.sun.y));
    // In the HDR world the mist lies in banks, as Bliss's does: the low layer is mostly banks with
    // clear lanes between them (their edges sharper), a fifth of the thin haze up high, so ridges
    // and tree tops stand out of it and the beams have clear air to cross. (One even veil read as
    // milk over the whole view: the mist sheet, 11-05.)
    if scene.frame.x > 0.5 {
        // As the sun climbs the banks lift and dissolve into a thin even haze (they burned off as
        // grey smudges on the forest by 08:00, the checkpoint sheet).
        let b = mix(smoothstep(0.25, 0.75, banks), 0.3, smoothstep(0.15, 0.45, scene.sun.y));
        // A dense layer up to a sharp top at the mist line (sea level + MIST_TOP), as Bliss's,
        // Photon's and Unbound's valley mist: it fills the low land to an edge that crowns and
        // ridges stand out of, the banks only varying it inside (a soft fall with height read as a
        // thin even veil with no top: the MC comparison's natural-mist sheets, 11-05). Storms' dust
        // and snow keep the old shape.
        // The evening's: Bliss's height fall (2^(-0.15 (y - 53)), floored 8 blocks under it), its
        // cloudy part as the banks; about 0.008 a block at sea level with `/air` 0.3.
        let ev = evening_mist() * (1.0 - s);
        var even = 0.0;
        if ev > 0.0 {
            even = f * open * 0.075 * exp2(-0.15 * (max(p.y, 45.0) - 53.0)) * (0.67 + smoothstep(0.25, 0.75, banks));
        }
        if s < 0.5 {
            // The top heaves with the banks, up to 5 blocks either way, so it is a lumpy sea that
            // crowns break through, not a flat sheet (a level top laid straight stripes along
            // every terrace of a valley's sides: spot A's first layer sheet, 11-06).
            // With `OPT_MIST_DOMES` the heave up to 20 blocks either way, on the broad banks, and the
            // top softer, so they stand as domes the sun lights on one side.
            let domes = clamp(fantasy_opt(OPT_MIST_DOMES), 0.0, 1.0);
            // and the layer deeper, its top over the canopy (MIST_DEEP blocks up at 1), as Bliss's
            // banks reach 30 blocks over its fog line: ours, a few blocks over the land, tinted the
            // ground orange instead of hiding it (lsAS_mistdawn2, Ronald: "10 x better" in Bliss).
            let top = SEA_LEVEL + MIST_TOP + MIST_DEEP * domes + (b - 0.45) * mix(10.0, 40.0, domes);
            // The top a little softer (6 blocks of fade, not 5.5: the pancakes along the river
            // had cut edges, try 2's sheet).
            let layer = 1.0 - smoothstep(top - mix(5.0, 10.0, domes), top + mix(2.5, 4.0, domes), p.y);
            // Wisps in the crowns above the layer, in patches: Bliss's dawn mist lies among the
            // tree tops all over, not only in the valleys (try 2 left the forests above the mist
            // line clear, the mist flat pancakes on the rivers). Within a few blocks of what the
            // ray ends on, in the banks' thick parts only; gone by the time the sun is 30° up.
            // Not above about 40 blocks over the mist line: a ray into the sky has its floor at the
            // eye, and wisps there drew a dark orange band along the horizon (try 3's sheet). Their
            // edges soft (hard-edged blobs on the crowns, the same sheet).
            let wisp = exp(-max(p.y - floor, 0.0) / 5.0) * smoothstep(0.4, 0.9, smoothstep(0.25, 0.75, banks))
                * (1.0 - smoothstep(0.2, 0.5, scene.sun.y)) * (1.0 - layer) * (1.0 - smoothstep(top + 25.0, top + 45.0, p.y))
                // None with the deep layer: the wisps lie on whatever the ray ends on, a coat of
                // mist on every crown (the live sheet's 07:00, ours sand-coloured tops).
                * (1.0 - domes);
            let made = f_air * open * burn * (layer * mix(2.2, 5.5, b) + wisp * 1.8 + 0.012 * high) * 0.11;
            // With `OPT_MIST_DOMES` Bliss's shape instead: sparse banks, dense inside (the noise's top
            // part only), clear air between, standing tall with a soft fall from a little over the
            // sea up (its banks by exp(-0.05 (y - 73)) on a noise over 0.6). The layer lay as an even
            // sand-coloured sheet on the crowns, a veil when thinner (the live sheets, 07:00).
            // The banks themselves are walked per pixel (`bank_march`); the volume keeps the thin
            // haze up high. (Sampled at each pixel's own surface in the volume's last stretch, they
            // lay as paint on the land, edged by the crowns: the live debug sheet.)
            let bliss = f_air * open * 0.012 * high * 0.11;
            return mix(mix(made, bliss, domes), even, ev);
        }
        return mix(f_air * open * burn * (low * (mix(0.05, 0.7, s) + mix(6.5, 0.6, s) * b) + 0.012 * high) * 0.11, even, ev);
    }
    return f_air * open * burn * (low * (mix(0.05, 0.7, s) + mix(1.7, 0.6, s) * banks) + 0.06 * high) * 0.11;
}

// Light the fog sends toward the eye: the sky's from all around, the sun's mostly forward, so it
// glows white-gold looking toward the sun.
// The color sunlight takes through mist with the sun low.
const MIST_GOLD: vec3<f32> = vec3(1.0, 0.7, 0.36);

struct FogLight {
    sky: vec3<f32>,
    sun: vec3<f32>,
    // The sun's light come down through a canopy's leaves, all round (no forward glow).
    leaf: vec3<f32>,
}

// Henyey-Greenstein's phase for asymmetry `g` at the cosine `mu` from the light, 1 where it scatters
// alike every way.
fn hg_phase(mu: f32, g: f32) -> f32 {
    return (1.0 - g * g) / pow(max(1.0 + g * g - 2.0 * g * mu, 1e-4), 1.5);
}

fn fog_light(dir: vec3<f32>) -> FogLight {
    let p = palette();
    let mu = dot(dir, light_dir());
    let g = 0.6;
    let hg = (1.0 - g * g) / pow(1.0 + g * g - 2.0 * g * mu, 1.5) / 12.566;
    // The sun's glow in the fog capped: uncapped it was over twice the sunlight looking toward a high
    // sun, and noon fog by a river or on snow went a milky white-out (the world playtester's shots,
    // frame luma 0.76, saturation 0.06). Valheim's daytime fog reads grey and soft.
    var phase = min(hg * 1.6, 0.9) + 0.3;
    // In the HDR world the curve rolls the brights off, so the glow toward the sun can be what
    // droplets really do: strongly forward (two Henyey-Greenstein lobes, g 0.8 and 0.1, as Bliss's
    // mist: about 30x toward the sun what it is across it), so a low sun through mist is a bright
    // gold haze with beams, and the mist away from it stays dim and lets the land through.
    if scene.frame.x > 0.5 {
        phase = (0.7 * hg_phase(mu, 0.8) + 0.3 * hg_phase(mu, 0.1)) * 0.45;
    }
    // Droplets are white, snow whiter, dust the color of sand.
    let tint = mix(mix(vec3(0.9), vec3(1.0, 1.0, 1.03), scene.ground.y), vec3(0.95, 0.68, 0.42), scene.ground.z);
    // At dawn and dusk the mist is lit gold toward the low sun and dims away from it (the
    // Amazon's dawn fog, the canopy refs' 07): less of the sky's cool light, the sun's glow warmer.
    // Before, a misty morning read milky white everywhere (the world playtester, Plants, 11-04).
    // Sunlight through mist turns gold well before golden hour, while the sun is under about 30°
    // (the refs' dawn shafts, 16; low sun scattered through haze loses its blue): with golden
    // hour's colour alone the 07:30 shafts in a rainforest's mist read grey-white (canopy sheet).
    // Dimmer too: thick mist lit at the sun's full strength toward it clipped to white, and white
    // shows no colour (the dawn check's 07:30 mist, luma p50 170, saturation 0.03).
    var warm = 1.0 - smoothstep(0.1, 0.65, scene.sun.y);
    // In the evening, as Bliss's, no gold of its own (`OPT_MIST_TINT`): the sun's colour is already
    // its sunset colour.
    // In the morning likewise with `OPT_MIST_DAWN_TINT`.
    let plain = clamp(fantasy_opt(OPT_MIST_TINT), 0.0, 1.0) * (1.0 - smoothstep(-0.05, 0.05, scene.sun.x))
        + clamp(fantasy_opt(OPT_MIST_DAWN_TINT), 0.0, 1.0) * smoothstep(-0.05, 0.05, scene.sun.x);
    warm *= 1.0 - plain;
    // With the sun up and low, the sky's light in the mist goes gold too (sunlight scattered all
    // round in it): lit by the sky's cool fill, a dawn mist read pale pink-white where Bliss's is
    // gold (the Look session's checkpoint, 11-05). None before sunrise: the blue hour keeps its blue.
    let sunlit_low = warm * smoothstep(-0.02, 0.06, scene.sun.y) * (1.0 - rain_amount());
    var sky_part = mix(p.ambient * 1.25 + p.horizon * 0.2, vec3(luma(p.ambient * 1.25 + p.horizon * 0.2)) * vec3(1.25, 1.0, 0.62), sunlit_low * 0.7) * mix(1.0, 0.5, warm);
    // In the HDR world the sun's forward glow carries the mist's light toward it, and away from it
    // the mist is dim, the sky's light alone (Bliss's mist across the sun is a blue-grey that lets
    // the land through, not a bright veil).
    // With the evening's tint (`OPT_MIST_TINT`) the sky's light at full, as Bliss's fog takes it.
    if scene.frame.x > 0.5 {
        sky_part *= mix(0.55, 1.0, plain);
    }
    // In the HDR world the sunlit mist a deeper gold (Bliss's dawn mist, saturation 181 against our 99).
    let gold = select(MIST_GOLD * 0.65, vec3(1.0, 0.58, 0.2) * 0.7, scene.frame.x > 0.5);
    let sun_part = p.sun * mix(vec3(1.0), gold, warm) * light_strength() * phase;
    let k = 0.75 * tint * look_opt(OPT_FOG, 1.0);
    let leaf_part = p.sun * mix(vec3(1.0), MIST_GOLD, warm) * light_strength() * 0.06 * LEAF_LIGHT;
    return FogLight(sky_part * k, sun_part * k, leaf_part * k);
}

// 1 where the sun reaches camera-relative `rel` (one tap of the near shadow map, else the far one;
// 1 beyond both), for the fog's light: shafts where it comes through, dark mist in the shade.
fn sun_reaches(rel: vec3<f32>) -> f32 {
    var lit = 1.0;
    if scene.shadow.z > 0.5 {
        let c = scene.shadow_view_proj * vec4(rel, 1.0);
        let ndc = shadow_bend(c.xyz / c.w, scene.shadow);
        if abs(ndc.x) < 0.98 && abs(ndc.y) < 0.98 && ndc.z > 0.0 && ndc.z < 1.0 {
            let at = vec2<i32>(vec2(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5) * scene.shadow.y);
            lit = select(0.0, 1.0, textureLoad(textures[u32(scene.shadow.x)], at, 0).r <= ndc.z + 0.0005);
            // With traced shadows (`scene.rt`) the near map holds the models alone, the terrain is
            // in the far one: the darker of both, as surfaces take (`shadow_at`). Returning the near
            // map's alone, the mist within 80 blocks at Max was lit through hills and canopies: a
            // forest's dawn mist glowed orange under the leaves (Mist's forest-floor shots, 11-06).
            if scene.rt.x < 0.5 {
                return mix(1.0, lit, smoothstep(0.02, 0.06, light_dir().y));
            }
        }
    }
    if scene.shadow_far.z > 0.5 {
        let c = scene.shadow_far_view_proj * vec4(rel, 1.0);
        let ndc = c.xyz / c.w;
        if abs(ndc.x) < 0.98 && abs(ndc.y) < 0.98 && ndc.z > 0.0 && ndc.z < 1.0 {
            let at = vec2<i32>(vec2(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5) * scene.shadow_far.y);
            lit = min(lit, select(0.0, 1.0, textureLoad(textures[u32(scene.shadow_far.x)], at, 0).r <= ndc.z + 0.0004));
        }
    }
    return mix(1.0, lit, smoothstep(0.02, 0.06, light_dir().y));
}

// `sun_reaches` along the eye's ray `dir` (unit, camera relative): both maps' clip points worked out once
// for the ray, then at `t` blocks along it each is t x the direction's plus the eye's (the same matrix product,
// split; for the one fog's eight steps a pixel, cloud-cost 12-05).
struct SunRay {
    near: vec4<f32>,
    near_o: vec4<f32>,
    far: vec4<f32>,
    far_o: vec4<f32>,
    fade: f32,
}
fn sun_ray(dir: vec3<f32>) -> SunRay {
    return SunRay(
        scene.shadow_view_proj * vec4(dir, 0.0),
        scene.shadow_view_proj * vec4(0.0, 0.0, 0.0, 1.0),
        scene.shadow_far_view_proj * vec4(dir, 0.0),
        scene.shadow_far_view_proj * vec4(0.0, 0.0, 0.0, 1.0),
        smoothstep(0.02, 0.06, light_dir().y));
}
fn sun_reaches_ray(r: SunRay, t: f32) -> f32 {
    if r.fade == 0.0 {
        return 1.0;
    }
    var lit = 1.0;
    if scene.shadow.z > 0.5 {
        let c = r.near * t + r.near_o;
        let ndc = shadow_bend(c.xyz / c.w, scene.shadow);
        if abs(ndc.x) < 0.98 && abs(ndc.y) < 0.98 && ndc.z > 0.0 && ndc.z < 1.0 {
            let at = vec2<i32>(vec2(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5) * scene.shadow.y);
            lit = select(0.0, 1.0, textureLoad(textures[u32(scene.shadow.x)], at, 0).r <= ndc.z + 0.0005);
            if scene.rt.x < 0.5 {
                return mix(1.0, lit, r.fade);
            }
        }
    }
    if scene.shadow_far.z > 0.5 {
        let c = r.far * t + r.far_o;
        let ndc = c.xyz / c.w;
        if abs(ndc.x) < 0.98 && abs(ndc.y) < 0.98 && ndc.z > 0.0 && ndc.z < 1.0 {
            let at = vec2<i32>(vec2(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5) * scene.shadow_far.y);
            lit = min(lit, select(0.0, 1.0, textureLoad(textures[u32(scene.shadow_far.x)], at, 0).r <= ndc.z + 0.0004));
        }
    }
    return mix(1.0, lit, r.fade);
}

// The fog between the eye and a point `rel` away (camera relative), walked in a few steps that are
// closer together near the eye; `sky` (0..1) the sky light at the point, so caves stay clear. Each
// step asks the shadow map whether the sun reaches it: mist in the shade of a hill or a forest's
// canopy gets only the sky's light (under a canopy dim and green, the leaves cut the sky too), mist
// the sun reaches its glow, so light shafts show where it comes through. Lit as if all in the open,
// a rainforest's morning mist was a white wall between the trunks (Lighting's canopy checks, 11-04).
fn fog_through(c: vec3<f32>, rel: vec3<f32>, sky: f32) -> vec3<f32> {
    return fog_through_banks(c, rel, rel, sky);
}
// The sky's pixels (`sky.wgsl`): the mist banks walked out to `MIST_MARCH_FAR` as on the land, the
// rest of the fog to `rel` as before. At 220 blocks the banks under the horizon ended short of the
// land's, where Bliss's go to the render distance (Planner's read, point 6).
fn fog_through_sky(c: vec3<f32>, rel: vec3<f32>, sky: f32) -> vec3<f32> {
    return fog_through_banks(c, rel, normalize(rel) * MIST_MARCH_FAR, sky);
}
fn fog_through_banks(c: vec3<f32>, rel: vec3<f32>, bank_rel: vec3<f32>, sky: f32) -> vec3<f32> {
    // (Under water its own fog as before: skipped there too, the sun's square picture showed through
    // the water from below, lkmxF1/G1.)
    if one_fog_on() && !in_liquid() {
        return c;
    }
    // No fog in a calm scene's air (`CALM`: `scene.weather.z` 0).
    if CALM || scene.weather.z < 0.005 || in_liquid() || !open_sky() || sky <= 0.0 {
        return c;
    }
    if scene.froxels.x > 0.5 {
        // (The banks, `bank_march`, are marched once per pixel in post's pass before TAA,
        // `fs_pre_taa`, no longer here for each fragment drawn.)
        return froxel_fog(c, rel, sky);
    }
    // The whole view: walked only to 220 blocks, the fog lying on the land ended 220 blocks out, a
    // flat pale disc seen from high up (the world playtester, y 250 over snow, 11-04).
    let dist = min(length(rel), 1500.0);
    let dir = rel / max(length(rel), 1e-4);
    let eye = scene.eye.xyz;
    let floor = fog_floor(rel);
    // Looking down on the fog from well above it, the steps crowd toward the far end, where the
    // layer lies; from in it or beside it, toward the eye.
    let from_end = eye.y - floor > 24.0;
    let light = fog_light(dir);
    let leafy = min(canopy(), 1.0);
    // In the canopy's shade the mist is lit by what comes through the leaves, warm green, more than
    // by the sky they hide: the sky's blue alone, tinted green, made it teal (the dawn check on
    // Plants' rainforest, 11-04).
    let shaded_sky = light.sky * mix(vec3(1.0), LEAF_LIGHT * 0.2, leafy * 0.85) + light.leaf * leafy;
    // Jittered along the view per pixel, so the shafts' edges don't band.
    // Interleaved gradient noise over the screen (a fixed grid of it), moved on each frame (`scene.frame.w`, which counts
    // frames even while the clock is frozen): temporal anti-aliasing averages it. A hash of the
    // point stood still, a fixed grain on everything in the mist with the volume off.
    let clip = scene.view_proj * vec4(rel, 1.0);
    let px = jitter_px(clip);
    let jitter = fract(52.9829189 * fract(dot(px, vec2(0.06711056, 0.00583715)))) - 0.5;
    // 8 steps (12 before), and the shadow map asked once for each pair of them, between the two:
    // the jitter blends the coarser shafts (Research round 15: the mist's cost, the shadow taps
    // about 3 ms of it on the Mac).
    let steps = 8u;
    var through = 1.0;
    var gained = vec3(0.0);
    var last = 0.0;
    var lit = 1.0;
    for (var i = 1u; i <= rolled_u(steps); i++) {
        let k = f32(i) / f32(steps);
        let near = (exp(2.2 * k) - 1.0) / (exp(2.2) - 1.0);
        let far = 1.0 - (exp(2.2 * (1.0 - k)) - 1.0) / (exp(2.2) - 1.0);
        let at = dist * select(near, far, from_end);
        let step = at - last;
        // Jittered by under half a step: at 0.8 of one the shafts showed a fixed grain.
        let mid = at - step * (0.5 + 0.35 * jitter);
        let d = fog_density(eye + dir * mid, floor) * sky;
        let kept = exp(-d * step);
        if (i & 1u) == 1u {
            // At this step's far end, the pair's middle.
            lit = sun_reaches(dir * (at - step * 0.35 * jitter));
        }
        gained += through * (1.0 - kept) * (mix(shaded_sky, light.sky, lit) + light.sun * lit);
        through *= kept;
        last = at;
    }
    return c * through + gained;
}

// Bliss's banks (`OPT_MIST_DOMES`), walked per pixel through the height they stand in: 8 steps,
// jittered (TAA blends them), each with its own noise and sun shadow, so a bank stands free in the
// air, lit on its sunny side, dark in the crowns' shade, with clear air between banks. Bliss walks
// its fog the same way (`overworld_fog.glsl`, method only); ours in the volume's coarse cells could
// not hold a bank's edge or a tree's shadow.
const MIST_MARCH_FAR: f32 = 1500.0;
// The air over the sky (`base:look_air_sky`, 1 as made; 0 before, to compare): Bliss marches its
// sky's pixels to max(far, dhRenderDistance) (overworld_fog.glsl:94-95), 4096 blocks with Ronald's
// Distant Horizons at 256 chunks, where ours stopped at 1500; and its air has no top unless its
// volumetric clouds are on (the cut at :249-253 is compiled only with CloudLayer0 and
// VOLUMETRIC_CLOUDS), where ours always stopped at the cumulus base. Seen from open air at noon
// (ns, 11-27) our zenith was a darker, greyer blue (79 116 154 against 102 145 205).
const OPT_AIR_SKY: u32 = 98u;
// `base:look_cloud_l1`: Bliss's upper cumulus layer (1 as made; 0 off, a measuring pin, `bc_coverage`).
const OPT_CLOUD_L1: u32 = 99u;
const OPT_CLOUD_L0: u32 = 100u;
const OPT_CLOUD_L1_DENSITY: u32 = 101u;
const OPT_AIR_HAZE: u32 = 102u;
// `base:look_fog_amt` and `base:look_fog_sky`: the fog's density and its sky light as multiples, 1 as
// made (0 reads as 1: pin 0.0001 for none); measuring pins (mf, 11-27).
const OPT_FOG_AMT: u32 = 103u;
const OPT_FOG_SKY: u32 = 104u;
// `base:fog_strength` (slot 169; Shader settings, 12-05): the player's fog and haze as a multiple, 1 (100 %) as
// made; it scales every fog's and the air's density (`fog_strength`).
const OPT_FOG_STRENGTH: u32 = 169u;
fn fog_strength() -> f32 {
    return look_opt(OPT_FOG_STRENGTH, 1.0);
}
// `base:fx_motion_blur` (slot 170; Shader settings' lens rows, 12-05): 0 off, 1 low, 2 on, read by the
// screen sharpening to stay off what the blur softened (`motion_blur_keep`, post.wgsl).
const OPT_MOTION_BLUR: u32 = 170u;
// `base:fx_dof` (slot 171, dof-sharpen 12-05): the depth of field's level, read by the screen sharpening as
// motion blur's (`dof_sharpen_keep`, post.wgsl).
const OPT_DOF: u32 = 171u;
// Depth of field's strength (`base:dof_strength`, 12-05): `dof.wgsl` scales its circle of confusion by it,
// and the sharpening's back-off (`dof_sharpen_keep`) the same.
const OPT_DOF_STRENGTH: u32 = 172u;
const OPT_CINEMATIC_BOKEH: u32 = 159u;
const OPT_FOCUS_DISTANCE: u32 = 173u;
const OPT_LAMP_SHADOWS: u32 = 177u;
const OPT_LAMP_MIST: u32 = 191u;

fn lamp_mist_on() -> bool {
    if BAKED {
        return BAKE_OPT_191 > 0.5;
    }
    return fantasy_opt(OPT_LAMP_MIST) > 0.5;
}

// The head of the table contains flames only, so fire_lit never
// animates a steady bronze lantern. Merge the two sorted groups using
// the engine's five-bit mask, with no extra GPU buffer or per-pixel sort.
// Older engines leave y and z zero and retain the original flame list.
fn local_lamp_count() -> f32 {
    return scene.flame_info.x + scene.flame_info.y;
}

fn local_lamp(i: u32) -> vec4<f32> {
    let bits = u32(scene.flame_info.z);
    let flag = 1u << i;
    let before = countOneBits(bits & (flag - 1u));
    let first_steady = FLAMES - u32(scene.flame_info.y);
    return scene.flames[select(i - before, first_steady + before, (bits & flag) != 0u)];
}

// Fade the last candidate as it trades places with the fifth.
fn lamp_weight(i: u32) -> f32 {
    if local_lamp_count() <= 4.0 {
        return 1.0;
    }
    return smoothstep(0.0, 1.5, length(local_lamp(4u).xyz) - length(local_lamp(i).xyz));
}

// `base:look_atm_multi`: the sky's multiple scattering's background as a multiple of Bliss's (`atm_multi_k`).
const OPT_ATM_MULTI: u32 = 105u;
// `base:look_atm_bg`: the drawn sky's and the sky straight down's background alone, as a multiple
// (the average keeps `atm_multi_k`): a measuring pin (clk2, 11-27: the clouds lean on the old level).
const OPT_ATM_BG: u32 = 106u;
// `base:look_ground_sky`: the sky straight down (the clouds' and fog's sky light) as a multiple.
const OPT_GROUND_SKY: u32 = 107u;
// `base:look_cloud_fbm`: 1 as made, the clouds' B noise fractal as Bliss's texture (`bc_bf`); 2 the
// one octave before; 3 the low cumulus's large field at spread 0.74 (its cover's fit, `bc_bfk`);
// 4 the cumulus's view grain fractal (`bc_r3f`). (Slot 93 was `base:look_atm_steps`, the 4 / 2 steps' measuring pin, done: as, 11-28.)
const OPT_CLOUD_FBM: u32 = 108u;
// `base:look_land_sun_at`: 1 as made, the land's sun through Bliss's sunColor march, each of its 25
// steps' air at the step's start (calculateAtmosphere(.., 25, 0.0)): at a 22° sun 0.94 : 0.90 : 0.79
// of the midpoint's; 2 the midpoint (ours before).
const OPT_LAND_SUN_AT: u32 = 110u;
// `base:look_fog_px`: the dither's pixel for the air's march, the mist's banks and the soft shadows' turn: 1 (as made) the
// world's own pixel, as Bliss dithers (composite2's noise at the real pixel); 2 a virtual 2048 x 1152 grid, as before. On a
// 1920 x 1080 frame that grid steps 16 cells per 15 pixels, so the low-discrepancy pattern broke every 15 px both ways and
// TAA kept the seams: the noon sky's 15 px lattice (Bliss parity 11-28, bliss_source_diff.md row 1).
const OPT_FOG_PX: u32 = 120u;
// Row 2 of bliss_source_diff (the noon disc's edge, 11-28): 1 Bliss (default), 2 as made.
const OPT_CLOUD_CUT: u32 = 121u;
const OPT_FOG_CLOUD_SPAN: u32 = 122u;
// Row 3 (sunlit slate's cyan): Bliss's sky-mirror rule in `mat_shine`, 1 Bliss (default), 2 as made.
const OPT_MAT_SKY_BLISS: u32 = 123u;
// Bliss's cloud clock and its pinned day (bliss_source_diff section 5).
const OPT_CLOUD_CLOCK: u32 = 124u;
const OPT_CLOUD_DAY: u32 = 125u;
// Bliss's cloudy fog is fixed in the world (overworld_fog.glsl:30-34: no drift); ours slid with the wind.
// `base:look_fog_still` 1 Bliss (default), 2 as made (bliss_source_diff section 6, 11-28).
const OPT_FOG_STILL: u32 = 126u;
// Bliss sharpens (CAS) and then saturates (composite12.fsh:126-147); we saturated, then sharpened.
// `base:look_sharpen_first` 1 Bliss's order (default), 2 as made (bliss_source_diff section 6, 11-28).
const OPT_SHARPEN_FIRST: u32 = 127u;
// Test tooling (Ronald 11-28, "Yes, test only"): `base:look_bliss_noise` 1 reads Bliss's own noise texture
// (`--bliss-noise <png>` from the local reference copy, never in git or shipped; `scene.cloud_shadow.w`)
// where its clouds and cloudy fog sample it, so every cloud and bank stands where Bliss's do and a
// comparison judges the light alone. Off (0) by default; without the file our noise stays.
const OPT_BLISS_NOISE: u32 = 128u;
// The sun's highlight on a mapped texel (`base:mat_sun_bliss`): 1 Bliss's lobe (x 10, alpha^2 = r^2.5,
// default), 2 as made (Smith's visibility, no x 10). The Bliss slate pair (sl, 11-28).
const OPT_MAT_SUN_BLISS: u32 = 129u;
const OPT_CLOUD_SMALL: u32 = 130u;
// Parallax's deep texels out of the sun (`base:mat_pom_deep`, read raw: 1 on, 0 off, the default until a run shows it; `pom_uv`).
const OPT_MAT_POM_DEEP: u32 = 131u;
// The HDR picture with Bliss's chain (the Mac look test, 12-02): Hejl's white point (`hejl_bliss`, 3 as made),
// the metered exposure's share (`bliss_exposure`) and the hue kept through the curve (`hejl_bliss`, 0 as made).
const OPT_HEJL_WHITE: u32 = 132u;
const OPT_EXPOSURE_LIFT: u32 = 133u;
const OPT_HUE_KEEP: u32 = 134u;
// The HDR sun's colour toward grey (`sun_white`, 0.4 as made).
const OPT_SUN_WHITE: u32 = 135u;
// `base:look_crown_test`: far crowns' terms left out, a sweep knob (`lod_color`; 0 as made).
const OPT_CROWN_TEST: u32 = 136u;
// The sun's map asked off the face's own normal (`base:mat_shadow_flat`, read raw: 1 on, 0 the mapped normal,
// the default until a run shows it; `surface_light`).
const OPT_MAT_SHADOW_FLAT: u32 = 137u;
// Differentiate continuous UVs across tile boundaries (base:mat_seam_uv).
// Set to zero to reproduce the old wrapped frame for comparison.
const OPT_MAT_SEAM_UV: u32 = 138u;
// `base:look_grass_reach`: how far grass and flowers stand (blocks; past the cubes' end they can't),
// sinking into the ground over the last fifth (`vs_quad`); 0 the old far look 1 (thinned 40-96).
const OPT_GRASS_REACH: u32 = 139u;
// `core:view_distance` (chunks), where the cubes end.
const OPT_VIEW: u32 = 14u;
// Zero and the default 1 both saturate after sharpening.
fn sharpen_first() -> bool {
    return select(fantasy_opt(OPT_SHARPEN_FIRST), BAKE_OPT_127, BAKED) < 1.5;
}
fn noise_mode() -> f32 {
    if BAKED {
        return BAKE_OPT_128;
    }
    return fantasy_opt(OPT_BLISS_NOISE);
}
fn bliss_noise_on() -> bool {
    return scene.cloud_shadow.w > 0.5 && noise_mode() > 0.5;
}
// Test only, one term at a time (the cloud edge split, 11-29): `base:look_bliss_noise` 1 every term,
// 2 the cumulus erosion alone from Bliss's texture, 3 the cumulus coverage (large and small) alone.
fn bliss_noise_cov() -> bool {
    return bliss_noise_on() && abs(noise_mode() - 2.0) >= 0.5;
}
fn bliss_noise_ero() -> bool {
    return bliss_noise_on() && abs(noise_mode() - 3.0) >= 0.5;
}
// The texture read bilinearly and wrapped (the engine's samplers clamp), at uv in its periods.
fn bn_tex(uv: vec2<f32>) -> vec4<f32> {
    // Never index past the table, whatever calls it: no texture reads as 0.5 grey.
    if scene.cloud_shadow.w < 0.5 {
        return vec4(0.5);
    }
    let t = u32(scene.cloud_shadow.w) - 1u;
    let size = vec2<i32>(textureDimensions(textures[t]));
    let x = uv * vec2<f32>(size) - 0.5;
    let i = vec2<i32>(floor(x));
    let f = x - floor(x);
    // Each axis has only two distinct indices. Wrap once per axis for
    // the four taps shared by fog and cloud lighting. Preserve the original
    // interpolation weights, including across negative tile boundaries.
    let last = size - vec2(1);
    var lo: vec2<i32>;
    var hi: vec2<i32>;
    if all((size & last) == vec2(0)) {
        lo = i & last;
        hi = (lo + vec2(1)) & last;
    } else {
        let rem = i % size;
        lo = select(rem, rem + size, rem < vec2(0));
        hi = select(lo + vec2(1), vec2(0), lo == last);
    }
    let a = textureLoad(textures[t], lo, 0);
    let b = textureLoad(textures[t], vec2(hi.x, lo.y), 0);
    let c = textureLoad(textures[t], vec2(lo.x, hi.y), 0);
    let d = textureLoad(textures[t], hi, 0);
    return mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
}
// Density only needs green and red. Gather each channel at the
// centre of the four texels, then use the original full-precision
// weights. At a tile seam the clamping sampler cannot wrap a gather.
fn bn_density_gr(uv: vec2<f32>) -> vec2<f32> {
    if scene.cloud_shadow.w < 0.5 {
        return vec2(0.5);
    }
    let index = u32(scene.cloud_shadow.w) - 1u;
    let size = vec2<i32>(textureDimensions(textures[index]));
    let x = uv * vec2<f32>(size) - 0.5;
    let last = size - vec2(1);
    let lo = vec2<i32>(floor(x)) & last;
    if any((size & last) != vec2(0)) || any(lo == last) {
        return bn_tex(uv).yx;
    }
    let centre = vec2<f32>(lo + vec2(1)) / vec2<f32>(size);
    let g = textureGather(1, textures[index], nearest_clamp, centre);
    let r = textureGather(0, textures[index], nearest_clamp, centre);
    let f = fract(x);
    let a = mix(vec2(g.w, r.w), vec2(g.z, r.z), f.x);
    let b = mix(vec2(g.x, r.x), vec2(g.y, r.y), f.x);
    return mix(a, b, f.y);
}
// Its 3D noise from the 2D texture (Bliss's densityAtPos / densityAtPosFog, method): x and z at half
// the scale of y, both / 18; each whole y a row offset of 193 texels; the two channels' ends blended
// by y's fraction (`eased`: by its smoothstep, the fog's).
fn bn_density(pos_in: vec3<f32>, eased: bool) -> f32 {
    var pos = pos_in / 18.0;
    pos = vec3(pos.x * 0.5, pos.y, pos.z * 0.5);
    let p = floor(pos);
    var f = pos - p;
    if eased {
        f = f * f * (3.0 - 2.0 * f);
    }
    let uv = p.xz + f.xz + vec2(0.0, p.y * 193.0);
    let gr = bn_density_gr(uv / 512.0);
    return mix(gr.x, gr.y, f.y);
}
fn fog_drift() -> vec3<f32> {
    if look_opt(OPT_FOG_STILL, 1.0) < 1.5 {
        return vec3(0.0);
    }
    return vec3(scene.weather_flow.x, 0.0, scene.weather_flow.y) * 0.6;
}
fn jitter_px(clip: vec4<f32>) -> vec2<f32> {
    let uv = vec2(clip.x, -clip.y) / max(clip.w, 1e-4) * 0.5 + 0.5;
    var size = vec2(2048.0, 1152.0);
    if scene.behind.z > 0.5 && look_opt(OPT_FOG_PX, 1.0) < 1.5 {
        size = vec2<f32>(textureDimensions(textures[u32(scene.behind.x)]));
    }
    return trunc(uv * size) + 5.588238 * scene.frame.w;
}
const BLISS_SKY_FAR: f32 = 4096.0;
fn air_sky_on() -> bool {
    return fantasy_opt(OPT_AIR_SKY) > 0.5;
}
// How far a sky pixel's march runs.
fn sky_march_span() -> f32 {
    return max(scene.params.y, select(MIST_MARCH_FAR, BLISS_SKY_FAR, air_sky_on()));
}
// The ground's top under the open sky at `rel` (camera relative), leaves left out (the engine's
// `client::ground_map`, `core:ground_map`): x its height, y 1 where known (0 off the map or before
// the engine has built it), z 1 over water.
// The ground's height at `rel` blended between the four nearest cells (x, y 1 where any is known): read
// from one cell, the banks' foot stepped every 4 blocks and their edges looked cut (lv7).
fn ground_smooth(rel: vec3<f32>) -> vec2<f32> {
    let g = scene.ground_map;
    if g.x < 0.5 {
        return vec2(0.0);
    }
    let q = (rel.xz - g.zw) / g.y - vec2(0.5);
    let f = fract(q);
    var sum = 0.0;
    var weight = 0.0;
    for (var k = 0; k < 4; k++) {
        let o = vec2(f32(k % 2), f32(k / 2));
        let mid = g.zw + (floor(q) + o + vec2(0.5)) * g.y;
        let at = ground_at(vec3(mid.x, rel.y, mid.y));
        let w = mix(1.0 - f.x, f.x, o.x) * mix(1.0 - f.y, f.y, o.y) * at.y;
        sum += at.x * w;
        weight += w;
    }
    return select(vec2(0.0), vec2(sum / weight, 1.0), weight > 1e-4);
}
fn ground_at(rel: vec3<f32>) -> vec3<f32> {
    let g = scene.ground_map;
    if g.x < 0.5 {
        return vec3(0.0);
    }
    let t = textures[u32(g.x) - 1u];
    let size = vec2<i32>(textureDimensions(t));
    let at = vec2<i32>(floor((rel.xz - g.zw) / g.y));
    if any(at < vec2(0)) || any(at >= size) {
        return vec3(0.0);
    }
    let v = textureLoad(t, at, 0);
    let h = round(v.r * 255.0) * 256.0 + round(v.g * 255.0) - 2048.0;
    return vec3(h, step(0.5, v.a), step(0.5, v.b));
}

// The banks' sunlight by the angle from the sun.
// Uncapped now, Bliss's weights (its fog's phase, `overworld_fog.glsl:54-62`, x5 at :123, method only):
// with a fall in 2^(-15 l^0.3) and one in 2^(-12.5 sqrt l) / 2 of l = (1 - mu) / 2, about 12.5 at the
// sun, 3.4 at 14°, 1.7 at 30°, 0.24 across and 0.07 away. Capped at 1.2 near the sun (d8f11ff94, against
// a blown disc) the mist toward a low sun was lit about as across it: no backlit gold glow, no dark
// crowns against it (Ronald, 11-24: "how the sun shines in it is also different").
fn bank_phase(mu: f32) -> f32 {
    let l = clamp(0.5 - 0.5 * mu, 0.0, 1.0);
    return (1.5 * exp2(-15.0 * pow(l, 0.3)) + exp2(-6.25 * sqrt(l))) * 5.0;
}

// With these coefficients every tap of bliss_fog_density_k is zero.
fn fog_empty(k: FogK) -> bool {
    return k.amt == 0.0 || (k.uniform_k == 0.0 && k.cloudy_k == 0.0 && k.rain == 0.0);
}

// How much of what lies `rel` away (camera relative) the fog hides, 0..1: 1 - the fog's
// transmittance along the look, the air not counted, as Bliss's bloomy fog takes its march's
// (`composite3`/`composite11`, method only), for `bloomy_fog` in `post.wgsl`. Eight steps as
// `one_fog`'s, unjittered. 0 with the one fog off, and in water or lava as Bliss's (the march
// is the air's: underwater it mixed the picture toward the bloom, and a coarse bloom level of the
// sun's ring stood as a blocky ring over the water, lkmxO1 underwater shore).
fn bank_hidden(rel: vec3<f32>, k: FogK, hoist: bool) -> f32 {
    if !one_fog_on() || in_liquid() {
        return 0.0;
    }
    let dist = length(rel);
    let dir = rel / max(dist, 1e-4);
    var span = dist;
    if abs(dist - MIST_MARCH_FAR) < 0.5 {
        span = sky_march_span();
    }
    let e = 11.0;
    var depth = 0.0;
    // `base:bloomy_fog_res` 2 (slot 188, "Bloomy fog detail" fast, opt-in in no preset; bloomy-fog-detail 12-05):
    // half the steps, the same spacing; 1 (or unset) all 8 as made.
    let n = select(8u, 4u, look_opt(OPT_BLOOMY_FOG_RES, 1.0) > 1.5);
    let nf = f32(n);
    for (var i = 0u; i < rolled_u(n); i++) {
        let u = (f32(i) + 0.5) / nf;
        let eu = pow(e, u);
        let t = span * (eu - 1.0) / (e - 1.0);
        let step = span * eu * log(e) / (nf * (e - 1.0));
        let at = scene.eye.xyz + dir * t;
        if hoist {
            depth += bliss_fog_density_k(at, k) * step;
        } else {
            depth += bliss_fog_density(at) * step;
        }
    }
    return 1.0 - exp(-depth);
}
// One fog (`one_fog_on`), Bliss's method (overworld_fog.glsl, method only; Ronald, 11-25: "nearly
// one-to-one", rebuilt from its source, not tuned): one march per pixel from the eye to the surface
// (the sky's pixels to the render distance), eight steps spaced 11^u and jittered, with
//  - the fog (`bliss_fog_density`): uniform and cloudy parts weighted by the hour, and the rain's,
//    lit by the sun through the fog's forward phase and the shadow, and by the sky's light, albedo 1;
//  - the air: Rayleigh and Mie at the sky's coefficients x 30 (24 x Ronald's Haze_amount 1.25), lit
//    by the sun only through that same forward phase and by the sky's light all round; it adds its
//    light and never dims what lies behind (Bliss's "purely additive" air).
// Replaced (deleted, not kept as options): the mist banks with their burn-off curve and the
// weather's mist gate, the rain's own light, the cream and zenith tints, the near-sun fade, the land
// dimmed by the air (fix 6) and the air thinned to 18 to make up for an air lit by the sun all round.
const BLISS_AIR: f32 = 30.0;
// Bliss's fog floor (FOG_START_HEIGHT 50 in Ronald's profile, + 3) and the cloudy fog's top, in the
// world's heights (its world is Minecraft's, sea at 63, as our imported one).
const BLISS_FOG_FLOOR: f32 = 53.0;
const BLISS_FOG_CLOUDY_TOP: f32 = 73.0;
// The air's own floor (Bliss's SEA_LEVEL 70 in its air term) and the cumulus base it stops at.
const BLISS_AIR_FLOOR: f32 = 70.0;
const BLISS_AIR_TOP: f32 = 250.0;
// The day's clock in Minecraft's ticks (0 morning, 6000 noon, 12000 evening, 18000 midnight) from
// the sun's turn: the engine's sun runs Minecraft's celestial warp (`content.rs` `day_turn`: tick 0
// has the sun 12.4° up), undone here by a few Newton steps on d + ((1 - cos πd)/2 - d)/3 (slope at
// least 0.14). Bliss's hour windows and stars run on the world's ticks; taken straight from the
// sun's angle, tick 0 on the horizon, every window sat ~800 ticks early against the sun (gap table,
// fog: hour windows; the morning fog had all but gone at 07:00).
fn day_ticks() -> f32 {
    // The turn along the sun's own path: leaned toward +z about x (base's 35°, Bliss's -35 is the
    // same side), the path's up is (0, cos t, sin t), so its sine is sign(y) |(y, z)|.
    let s = normalize(scene.sun.xyz);
    let a = atan2(sign(s.y) * length(s.yz), s.x);
    let c = fract(a / 6.28318 + 0.75);
    var d = c;
    for (var i = 0; i < 5; i++) {
        let f = (2.0 * d + 0.5 - 0.5 * cos(3.14159265 * d)) / 3.0 - c;
        d = clamp(d - f / ((2.0 + 1.5707963 * sin(3.14159265 * d)) / 3.0), 0.0, 1.0);
    }
    return fract(d + 0.25) * 24000.0;
}
// Bliss's time-of-day weights (its TIMEOFDAYFOG): morning, noon, evening, night, each a pair of
// linear ramps on the day's ticks.
fn fog_hour_weights() -> vec4<f32> {
    let t = day_ticks();
    let morning = max(clamp((t - 22000.0) / 2000.0, 0.0, 1.0), clamp(1.0 - t / 2000.0, 0.0, 1.0));
    let noon = clamp(t / 2000.0, 0.0, 1.0) * clamp((12000.0 - t) / 2000.0, 0.0, 1.0);
    let evening = clamp((t - 10000.0) / 2000.0, 0.0, 1.0) * clamp((14000.0 - t) / 2000.0, 0.0, 1.0);
    let night = clamp((t - 13000.0) / 2000.0, 0.0, 1.0) * clamp((23000.0 - t) / 2000.0, 0.0, 1.0);
    return vec4(morning, noon, evening, night);
}
// Where the rain's fog lies: not above the snow line (`scene.canopy.w`, blocks above the sea; the
// weather's own, where rain turns to snow, over the same 12-block band), as Bliss's lies only where
// it rains (its noPuddleAreas: none in snowy biomes).
// Nor while it snows where the player is (`scene.ground.y`, the air's own flag, eased), nor where
// the land about the player lies under snow (`scene.ground.x`, its air's snow cover, eased): Bliss's
// gate is the player's biome, not what falls, and our snow plains took rain and puddles (lkrdA2).
fn rain_fog_at(y: f32) -> f32 {
    let snowy = max(clamp(scene.ground.y, 0.0, 1.0), smoothstep(0.2, 0.6, scene.ground.x));
    return (1.0 - smoothstep(-6.0, 6.0, y - (SEA_LEVEL + scene.canopy.w))) * (1.0 - snowy);
}
// The sky light where the eye is (`scene.frame_look.y`, eased by the engine), as Bliss weights the
// fog's and the air's sky light: its cube x 0.99 + 0.01.
fn eye_sky_k() -> f32 {
    if scene.frame.x < 0.5 {
        return 1.0;
    }
    return pow(clamp(scene.frame_look.y, 0.0, 1.0), 3.0) * 0.99 + 0.01;
}
// How much the eye is in a cave, 0..1 (the engine's: no sky light at the eye for ten seconds, eased
// in over three and out over one, `scene.cloud_shadow.z`; Bliss's OLD_CAVE_DETECTION), with the
// HDR world and `base:look_cave_fog`.
fn cave_k() -> f32 {
    if scene.frame.x < 0.5 || fantasy_opt(OPT_CAVE_FOG) < 0.5 {
        return 0.0;
    }
    return clamp(scene.cloud_shadow.z, 0.0, 1.0);
}
// Our value noise with the spread of Bliss's fog noise (a linear map, matching its percentiles
// within 0.01).
fn fog_noise(q: vec3<f32>) -> f32 {
    return max(0.236 + (noise3(q) - 0.5) * 0.717, 0.0);
}
// The fog's density at `p` (world), per block: Bliss's values are per 8 blocks (its step's optical
// depth is density x the step / 8). Ronald's profile: morning uniform 0.1 and cloudy 0.45, noon
// none, evening 0.18 and 0.09, night 0.38 and 0.24; rain x RainFog_amount 0.3, not by hour.
// Its terms that hold for the whole frame (the hour's weights: `day_ticks`' Newton steps, five cosines
// and sines; the drift, the options, the rain), worked out once a march (`fog_k`), not once a step
// (cloud-cost 12-05: the one fog's march, the laptop's dearest pass left, took them all eight times a pixel).
struct FogK {
    uniform_k: f32,
    cloudy_k: f32,
    drift: vec3<f32>,
    tex: bool,
    rain: f32,
    amt: f32,
}
// The post triangle supplies the current frame's two density coefficients
// without recomputing the inverse celestial clock in every fragment. Other
// entry points (including the sky and its frame look) compute them locally.
var<private> post_fog_weights: vec2<f32> = vec2(-1.0);
fn fog_weights() -> vec2<f32> {
    let w = fog_hour_weights();
    return vec2(dot(w, vec4(0.1, 0.0, 0.18, 0.38)), dot(w, vec4(0.45, 0.0, 0.09, 0.24)));
}
fn fog_k() -> FogK {
    var w = post_fog_weights;
    if w.x < 0.0 {
        w = fog_weights();
    }
    // Keep the low mist over water, with less extinction on clear days.
    // Restore the full density as rain sets in.
    // A shelf cloud shades dry ground before rain starts falling.
    let rain = local_rain();
    return FogK(
        w.x,
        w.y,
        fog_drift(),
        bliss_noise_on(),
        rain,
        look_opt(OPT_FOG_AMT, 1.0) * fog_strength() * mix(0.6, 1.0, rain));
}
fn bliss_fog_density(p: vec3<f32>) -> f32 {
    return bliss_fog_density_k(p, fog_k());
}
fn bliss_fog_density_k(p: vec3<f32>, k: FogK) -> f32 {
    let uniform_k = k.uniform_k;
    let cloudy_k = k.cloudy_k;
    let h = max(p.y - BLISS_FOG_FLOOR, 0.0);
    var d = uniform_k * exp2(-0.15 * h);
    if cloudy_k > 0.0 && p.y < BLISS_FOG_CLOUDY_TOP + 120.0 {
        // Its noise is a smooth texture whose values sit low (mean 0.236, 5 / 50 / 95 % at 0.008,
        // 0.235, 0.455; measured, 11-25), so its shape 1 - n passes the 0.6 cut almost everywhere
        // and the cloudy fog lies over most of the land; our value noise (mean 0.5) passed it on a
        // quarter and the dawn banks came out a thin haze (lkmxO1). `fog_noise` gives ours its
        // spread. Its features: half-correlated at about 24 blocks across and 18 tall for the
        // shape, 3 across and 4.3 tall for the wear (cells 40 x 18 and 4.8 x 4.3 in ours).
        let q = p + atmosphere_origin() - k.drift;
        let tex = k.tex;
        // With Bliss's texture: its samples, (x, y / 24, z) x 24 for the shape and (x, y / 48, z) x 200
        // less the body x 200 for the wear.
        // A branch, not `select` (which evaluates both sides; see `bc_alto`).
        var shape = 0.0;
        if tex {
            shape = 1.0 - bn_density(vec3(q.x, q.y / 24.0, q.z) * 24.0, true);
        } else {
            shape = 1.0 - fog_noise(q / vec3(40.0, 18.0, 40.0));
        }
        let body = clamp((shape - 0.6) * 2.0, 0.0, 1.0);
        if body > 0.0 {
            var erosion = 0.0;
            if tex {
                erosion = 1.0 - bn_density(vec3(q.x, q.y / 48.0, q.z) * 200.0 - vec3(body * 200.0), true);
            } else {
                erosion = 1.0 - fog_noise(q / vec3(4.8, 4.3, 4.8) - vec3(0.2, 11.0, 0.2) * body);
            }
            d += cloudy_k * max(body - 0.4 * erosion, 0.0) * exp(-0.05 * max(p.y - BLISS_FOG_CLOUDY_TOP, 0.0));
        }
    }
    // The rain's fog, not where it snows or never rains (Bliss's noPuddleAreas: its snowy and dry
    // biomes): there it whitened the snow fields to a milky grey (lkmxO1 snow rows).
    if k.rain > 0.0 {
        // Keep the ground mist, with a thinner upper layer where
        // distant rain shafts also contribute to extinction.
        d += (0.5 * exp2(-0.3 * h) + 0.48 * exp2(-0.06 * h)) * k.rain * 0.3 * rain_fog_at(p.y);
    }
    return d / 8.0 * k.amt;
}
// The one fog's march along the unit look `dir` from the eye for `span` blocks (`one_fog`), lit by
// the sun `sun` (with its phase, the clouds' shadow and, with `shadows`, the shadow map's), the sky's
// light `sky_fog` on the fog and `air_sky` on the air; jittered by `jitter`. rgb the light gathered,
// a how much of what lies behind the fog and the air lets through (Bliss's VL_Fog.a x its atmosphereAlpha:
// the air dims the land, sky and clouds behind it by its grey mean, composite2/3; ours had only added
// the air's light, so far land and the horizon kept their full colour behind a lit haze).
fn fog_march(dir: vec3<f32>, span: f32, jitter: f32, sun: vec3<f32>, sky_fog_in: vec3<f32>, air_sky: vec3<f32>, eye_k: f32, shadows: bool) -> vec4<f32> {
    let f = fog_march_parts(dir, span, jitter, sun, sky_fog_in, eye_k, shadows);
    return vec4(f.light + f.air_k * air_sky, f.through * f.air_grey);
}
// The march's parts: the light without the air's sky light, and what that light is multiplied by
// (the air's sky light enters linearly and never changes how much gets through), so a caller that
// tries several of it (the frame look's settling rounds) marches once.
struct FogParts {
    light: vec3<f32>,
    air_k: vec3<f32>,
    through: f32,
    // The air's own transmittance, grey: each step's mean, multiplied (overworld_fog.glsl's
    // atmosphereAbsorbance; method only).
    air_grey: f32,
}
fn fog_march_parts(dir: vec3<f32>, span: f32, jitter: f32, sun: vec3<f32>, sky_fog_in: vec3<f32>, eye_k: f32, shadows: bool) -> FogParts {
    let eye = scene.eye.xyz;
    let mu = dot(dir, light_dir());
    // Droplets scatter forward. Molecular scattering is symmetric.
    let sun_phase = bank_phase(mu);
    let ray_phase = (3.0 / (16.0 * 3.14159265)) * (1.0 + mu * mu);
    let sky_fog = sky_fog_in * (1.0 + 5.0 * pow(clamp(dir.y * 0.5 + 0.5, 0.0, 1.0), 4.0)) * eye_k * look_opt(OPT_FOG_SKY, 1.0);
    let n = 8u;
    let reach = fantasy_opt(OPT_SHADOW_REACH);
    var through = 1.0;
    // What the fog lets through of the scene behind it: its dimming weakened by the eye's own sky
    // light cubed, so under a canopy, in a ravine or a cave mouth the fog adds its light but hides
    // little (Bliss's totalAbsorbance x= mix(1, fog, lightLevelZero), overworld_fog.glsl:246; gap
    // table #11). `through` stays the fog's own, for its light.
    var seen = 1.0;
    let eye_lz = clamp((eye_k - 0.01) / 0.99, 0.0, 1.0);
    var gained = vec3(0.0);
    var air = vec3(0.0);
    var air_k = vec3(0.0);
    var air_grey = 1.0;
    // Retain the pack's blue horizon, with some wavelength-dependent
    // attenuation on long daylight paths. Keep the night palette intact.
    var air_rgb = vec3(1.0);
    let spectral = 0.32 * smoothstep(0.08, 0.4, scene.sun.y) * (1.0 - rain_amount());
    // A storm in the air (`storm`): its floor and colour once for the march.
    // A long sky ray amplifies the final trace of biome fog while dust
    // is still easing out. Give the optical depth a flat slope at zero.
    let gale = storm() * smoothstep(0.0, 0.12, air_mist());
    var gale_floor = 0.0;
    if gale > 0.0 {
        gale_floor = fog_floor(dir * span);
        // Keep airborne dust near its source on climbs. The old floor
        // followed the eye all the way up to cloud height. Sample once per
        // ray, outside the march, and keep the old profile for blowing snow.
        if scene.ground.z > 0.0 {
            let ground = ground_smooth(vec3(0.0));
            let base = max(SEA_LEVEL, select(SEA_LEVEL, ground.x, ground.y > 0.0));
            let dust = smoothstep(0.0, 0.1, scene.ground.z);
            gale_floor = mix(gale_floor, min(gale_floor, base), dust);
        }
    }
    let gale_tint = mix(vec3(1.0, 1.0, 1.03), vec3(0.95, 0.68, 0.42), clamp(scene.ground.z, 0.0, 1.0));
    // In a cave the fog is gone and the air's light with it (Bliss's inACave on its fog's density and
    // its Atmosphere term; the air still dims what lies behind).
    let open = 1.0 - cave_k();
    // `base:look_remix_sun` 4: the air's Rayleigh at `REMIX_SKY_CHROMA` of its colour, its brightness kept
    // (d66: grey, the shade came out a little warm, b/g 0.90, where Remix's keeps some blue, 1.29).
    let ray_grey = vec3(luma(ATM_RAYLEIGH));
    let rayleigh = select(ATM_RAYLEIGH, ray_grey + (ATM_RAYLEIGH - ray_grey) * REMIX_SKY_CHROMA, remix_sun() > 3.5);
    // What holds for the whole march, once (cloud-cost 12-05): the fog's frame terms, the shadow maps'
    // points along the ray, the air's top and haze.
    let fk = fog_k();
    // The local rain fog already attenuates the view inside a shower. Let
    // distant shafts hand off most of that extinction as the front arrives.
    let shaft_scale = mix(1.0, 0.22, smoothstep(0.0, 1.0, scene.weather_flow.z));
    let ray = sun_ray(dir);
    let from_sky = land_from_sky();
    let air_sky = air_sky_on();
    let clouds = bc_on();
    let air_top = max(BLISS_AIR_TOP, eye.y);
    let air_cut = BLISS_AIR_TOP + max(eye.y - (BLISS_AIR_TOP - 100.0), 0.0);
    // `base:look_air_haze`: the haze as a multiple, a measuring pin (cap3, 11-27).
    let air_amt = BLISS_AIR * look_opt(OPT_AIR_HAZE, 1.0) * fog_strength() * mix(0.4, 1.0, fk.rain);
    let per_step = look_opt(OPT_FOG_HOIST, 1.0) < 0.75;
    let cost = fog_cost();
    // Dry noon still needs aerial scattering, but no bank density.
    let no_banks = cost == 4u || open == 0.0 || (!per_step && fog_empty(fk));
    // Both direct terms share this phase. No map or noise query can
    // affect the indirect light when the direct source is black.
    // Low light catches the last suspended droplets through gaps in
    // the deck. Use the same visibility taps and extinction as the fog.
    let clearing = scene.weather_flow.w * (1.0 - local_rain()) * rain_fog_at(scene.eye.y)
        * smoothstep(0.0, 0.12, scene.sun.y) * (1.0 - smoothstep(0.32, 0.78, scene.sun.y));
    // Soften the forward aureole without dimming side-lit fog.
    // At low sun the long slant path amplifies forward scattering.
    // Compress its peak without dimming the solar disc or the water.
    let slant = 1.0 - smoothstep(0.0, 0.28, abs(scene.sun.y));
    let direct_fog = sun * (sun_phase / (1.0 + (0.28 + 0.88 * slant) * sun_phase));
    // Thin the night veil near the camera while retaining a luminous
    // horizon. Local dust, storm shafts and cloud shadows stay separate.
    let night_air = (1.0 - smoothstep(-0.22, -0.02, scene.sun.y)) * open;
    let direct_live = any(sun != vec3(0.0));
    let steps = select(n, 4u, cost == 5u);
    let storm_map = scene.storm_map.x > 0.5 && open > 0.0 && span > 48.0;
    let horizontal = length(dir.xz);
    let strength = fog_strength();
    // A longer path through the lower air washes out distant hills.
    // Scale the optical depth, so adjacent terrain has no distance cutoff.
    let clear_day = smoothstep(0.03, 0.38, scene.sun.y) * (1.0 - fk.rain);
    let air_base = rayleigh * air_amt * (1.0 + 0.55 * clear_day);
    // Thin lower-atmosphere aerosol layer. Let local storm fog take over
    // in rain and keep clear views from high elevations.
    let aerosol = air_amt * (0.000010 + 0.000006 * clear_day) * (1.0 - fk.rain) * open;
    // Fixed logarithmic cells. Compute each endpoint independently
    // so a long march has no loop-carried interval or position error.
    let log_stride = log2(11.0) / f32(steps);
    let scale = 0.1 * span;
    var start_t = 0.0;
    let night_sky = sky_fog * (1.0 - 0.48 * night_air);
    let shaft_origin = atmosphere_origin();
    let upper_shadow = bc_density(1u) > 0.0 && fantasy_opt(OPT_CLOUD_L1) >= 0.5;
    let skip = look_opt(OPT_FOG_SKIP, 1.0) > 0.75;
    let cloud_ray = look_opt(OPT_FOG_CLOUD_RAY, 1.0) > 0.75 && from_sky;
    let cray = bc_ray(dir);
    // Below the upper deck, the projected layers share a centre. Check
    // the smallest map once for this ray. Keep the analytic low layer
    // above its projection plane, even when flying inside the clouds.
    let mapped = cloud_ray && cray.live && cray.on && cost == 0u && upper_shadow
        && eye.y + max(0.0, dir.y * span) < BC_L1 + 29.9
        && all(abs(cray.b0 * span) < vec2(0.4999 - cray.margin));
    for (var i = 0u; i < rolled_u(steps); i++) {
        // Jitter the sample within fixed logarithmic intervals. Their
        // lengths sum to span for every pixel and every jitter sequence.
        let end_t = select(scale * (exp2(log_stride * f32(i + 1u)) - 1.0), span, i + 1u == steps);
        let step = end_t - start_t;
        let t = start_t + jitter * step;
        start_t = end_t;
        let at = eye + dir * t;
        var d = 0.0;
        if no_banks {
        } else if per_step {
            d = bliss_fog_density(at) * open;
        } else {
            d = bliss_fog_density_k(at, fk) * open;
        }
        if clearing > 0.0 && cost != 4u {
            d += 0.00042 * clearing * open * strength * (1.0 - smoothstep(40.0, 200.0, t))
                * (1.0 - smoothstep(BC_L0 - 80.0, BC_L0, at.y));
        }
        // A storm's dust or blowing snow (ours: Bliss has none), in the same march, its own colour.
        var ds = 0.0;
        if gale > 0.0 {
            ds = storm_fog_density(at, gale_floor, gale);
        }
        // Extend the near weather into world space. Density follows the
        // saved surface, with a shallow dust layer and cooler rain shafts
        // under the deck. The existing march supplies depth and sunlight.
        var front_light = vec3(0.0);
        var front_density = 0.0;
        // The front blend is exactly zero inside 48 horizontal blocks.
        if storm_map && horizontal * t > 48.0 && horizontal * t < 950.0 && at.y < BC_L0 + 60.0 {
            let reach_xz = horizontal * t;
            let blend = smoothstep(48.0, 180.0, reach_xz);
            let cell = storm_cell(dir.xz * t);
            let height = max(0.0, at.y - cell.a);
            let dust = max(cell.r, 0.0) * 0.014 * exp(-height / 38.0);
            // A shallow, broken layer over water and valley floors.
            // Do not flood the horizon when a ray passes below a ridge.
            let mist = max(-cell.r, 0.0) * 0.003 * exp(-abs(at.y - cell.a - 3.0) / 9.0);
            var rain = 0.0;
            if cell.g > 0.0 {
                rain = cell.g * shaft_scale * (0.0025 + 0.002 * cell.b) * precipitation_volume(at + shaft_origin, cell);
            }
            if dust + rain + mist > 0.00001 {
                var shape = 1.0;
                if dust + mist > 0.00001 {
                    let q = (at.xz + shaft_origin.xz - scene.weather_flow.xy) * 0.018;
                    shape = 0.62 + 0.65 * noise3(vec3(q, at.y * 0.003));
                }
                let factor = blend * open * shape * strength;
                front_density = (dust + rain + mist) * factor;
                front_light = (vec3(0.93, 0.62, 0.34) * dust + vec3(0.88, 0.93, 1.0) * mist
                    + vec3(0.39, 0.49, 0.62) * rain * (1.0 - 0.4 * cell.b)) * factor;
            }
            ds *= 1.0 - blend * smoothstep(0.0, 0.1, scene.ground.z);
        }
        // The air's share here (`below`), before the shadows: with no fog and no air the step adds
        // nothing and dims nothing, so it asks neither shadow (`OPT_FOG_SKIP`).
        var below = select(0.0, 1.0, at.y < air_top);
        if air_sky {
            below = select(1.0, clamp(air_cut - at.y, 0.0, 1.0), clouds);
        }
        if skip && d + ds + front_density <= 0.0 && below <= 0.0 {
            continue;
        }
        var land = 1.0;
        if direct_live && shadows && cost != 1u && (reach <= 0.0 || t < reach) {
            var s = 0.0;
            if per_step {
                s = sun_reaches(dir * t);
            } else {
                s = sun_reaches_ray(ray, t);
            }
            land = mix(s, 1.0, select(0.0, smoothstep(reach * 0.75, reach, t), reach > 0.0));
        }
        var lit = land;
        // A step the land already shades (`land` 0) stays dark whatever the clouds do: their shadow isn't asked
        // (fog-cloud-shadow 12-05; `base:look_fog_cost` 10 asks it as before). The same picture.
        if !direct_live || cost == 2u || (land <= 0.0 && cost != 10u) {
        } else if from_sky {
            if mapped {
                // Both upper projections are valid for the full ray. Issue
                // the reads before the lower layer's analytic density work.
                let high = textureSampleLevel(textures[cray.tex], linear_clamp, vec2(0.5) + cray.b1 * t, 0.0).b;
                let alto = textureSampleLevel(textures[cray.tex], linear_clamp, vec2(0.5) + cray.b2 * t, 0.0).a;
                var low = 0.0;
                if at.y <= BC_L0 + 30.0 {
                    low = textureSampleLevel(textures[cray.tex], linear_clamp, vec2(0.5) + cray.b0 * t, 0.0).r;
                } else if at.y < BC_L0 + BC_WIDTH {
                    low = bc_cumulus(0u, dir * t + atmosphere_eye(), 0u) * bc_density(0u);
                }
                let s = clamp(low + high + alto * cray.alto_k, 0.0, 1.0);
                lit *= select(mix(1.0, exp(s * s * -100.0), cray.shadow_fade), 1.0 - cray.shadow_fade, low + high >= 0.42);
            } else if cloud_ray {
                lit *= bc_shadow_ray(cray, t, upper_shadow);
            } else {
                lit *= bc_shadow_of(dir * t, true);
            }
        } else {
            lit *= cloud_shadow_map(dir * t);
        }
        d *= 1.0 - 0.82 * night_air * (1.0 - smoothstep(140.0, 540.0, t));
        let density = d + ds + front_density;
        if density > 0.0 {
            let kept = exp(-density * step);
            // Cool the sheltered side of a rain shaft. The same terrain
            // and cloud visibility preserves brighter sunlit gaps.
            let shelter = fk.rain * (1.0 - lit);
            let lit_by = direct_fog * lit + night_sky * mix(vec3(1.0), vec3(0.68, 0.77, 0.90), shelter);
            gained += through * (1.0 - kept) * lit_by * (d + ds * gale_tint + front_light) / density;
            through *= kept;
            seen *= mix(1.0, kept, eye_lz);
        }
        // The air below the cumulus base; its Mie takes the fog's droplets too (Bliss's x300 of the
        // fog's raw density, before its /8). Only the plain air takes the 24 x Haze scale and the
        // cloud-base cut (overworld_fog.glsl:257-261); scaled by both, the droplets' sun glow in
        // mist was 30 times Bliss's (gap table #3, 11-26).
        // With `look_air_sky`: no top while our clouds are off, as Bliss's; with them, its cut
        // raised with the eye (CloudLayer0_height + max(eyeAltitude - (height - 100), 0)).
        if cost != 3u {
            let up = max(at.y - BLISS_AIR_FLOOR, 0.0);
            let r_k = air_base * exp2(-up / 8000.0 * 6.0) * below;
            let low = aerosol * exp2(-up / 48.0);
            let m_k = ATM_MIE * (air_amt * exp2(-up / 1200.0 * 7.0) * below + 300.0 * d * 8.0) + low * below;
            let ext = r_k + vec3(m_k);
            let a_kept = exp(-ext * step);
            // direct_fog already includes the droplet phase. Applying
            // that again squared the forward peak around the setting sun.
            // Calibrate the surface sun to the air pass independently
            // of ambient sky illumination and the local fog banks.
            let air_sun = 0.20;
            let light = (sun * (ray_phase * r_k) + direct_fog * m_k) * (lit * air_sun);
            let scatter = mix(vec3(air_grey), air_rgb, spectral);
            // Cancel extinction analytically for the sky integral.
            // Direct scattering still needs the componentwise albedo.
            let absorbed = (1.0 - a_kept) * scatter * (seen * open);
            air_rgb *= a_kept;
            air += light / max(ext, vec3(1e-9)) * absorbed;
            air_k += eye_k * absorbed;
            air_grey *= dot(a_kept, vec3(1.0 / 3.0));
        }
        if max(through, seen) < 1e-5 {
            break;
        }
    }
    return FogParts(gained + air, air_k, seen, air_grey);
}
// `one_fog`'s fog alone, for any picture behind it: rgb what it adds, a what it lets through (the picture
// `c` comes out c x a + rgb; the cave's fog, added to `c` before, is in rgb, dimmed as it was). Apart, so its
// half-size march (`fs_pre_taa_half`, `core:fog_res` 2) can be brought up to the full picture by depth.
fn one_fog_parts(rel: vec3<f32>, px: vec2<f32>) -> vec4<f32> {
    let dist = length(rel);
    let dir = rel / max(dist, 1e-4);
    let eye = scene.eye.xyz;
    let jitter = fract(52.9829189 * fract(dot(px, vec2(0.06711056, 0.00583715))));
    let p = palette();
    let sun = p.sun * light_strength() * rain_sun_k(OPT_RAIN_AIR_SUN, RAIN_AIR_SUN);
    // The sky's light on the fog, brighter looking up (x6 straight up, x1.4 level), and on fog and
    // air alike dimmed by the sky light where the eye is, cubed (Bliss's: in a cave or under a
    // canopy the air's light goes with the eye's own).
    let eye_k = eye_sky_k();
    // The fog by the clear sky's average (Bliss's AmbientColor, averageSkyCol / 30: `bc_sky_read`),
    // the air below by the land's, with the clouds in it (its AveragedAmbientColor), as in its
    // composite2: lit by the land's, a rain's fog took the deck's colour (lkmxBC2's sepia rain).
    let fog_sky = select(p.ambient, bc_sky_read(), land_from_sky());
    // The sky's pixels stand at the march's far end (`view_rel`); they are marched to the render
    // distance, as Bliss marches its sky to the far distance.
    let is_sky = abs(dist - MIST_MARCH_FAR) < 0.5;
    let span = select(dist, sky_march_span(), is_sky);
    let f = fog_march(dir, span, jitter, sun, fog_sky, p.ambient, eye_k, true);
    let through = f.a;
    // Bliss's cave fog (composite3's CAVE_FOG, method only), over the picture before the fog: its
    // colour (0.1, 0.2, 0.5) in its units (ours x BLISS_UNITS), none at the eye and all at the render
    // distance by 1 - (1 - (1 - d / far)^2)^2 (Ronald's CaveFogFallOff 2), and mostly looking down
    // (exp(-7 (y / 2 + 1 / 2))), x how much the eye is in a cave.
    let cave = cave_k();
    var lit = vec3(0.0);
    if cave > 0.0 {
        // (Was 1 - (1 - (1 - near)^2)^2: full at the eye and none far off, inverted against
        // composite3.fsh:384; gap table #12, 11-26.)
        let near = 1.0 - max(1.0 - dist / max(scene.params.y, 1.0), 0.0);
        let k = 1.0 - pow(1.0 - pow(near, 2.0), 2.0);
        let look = exp(-7.0 * clamp(dir.y * 0.5 + 0.5, 0.0, 1.0)) * 0.999 + 0.001;
        lit += vec3(0.1, 0.2, 0.5) / BLISS_UNITS * k * look * cave;
    }
    return vec4(lit * through + f.rgb, through);
}
fn one_fog(c: vec3<f32>, rel: vec3<f32>) -> vec3<f32> {
    // (pack-translucent, 12-05) The fog's march asked once, for the picture and the debug views: as
    // two calls it was two inlined copies of the whole march (45k expressions each) in every shader
    // that fogs a picture, the pack's fs_translucent among them.
    let q = one_fog_parts(rel, jitter_px(scene.view_proj * vec4(rel, 1.0)));
    let dbg = look_debug();
    if dbg == 3u || dbg == 4u || dbg == 5u {
        let eye = scene.eye.xyz;
        let through = q.a;
        // Debug views (`base:look_debug`): 3 the fog's and the air's opacity (1 - their transmittance)
        // in grey; 4 the hour's fog weights (red morning, green evening, blue night); 5 the
        // cloudy fog's body at the surface, unworn (red) beside the fog's density there x 8 (green).
        if dbg == 3u {
            return vec3(1.0 - through);
        }
        if dbg == 4u {
            let w = fog_hour_weights();
            return vec3(w.x, w.z, w.w);
        }
        if dbg == 5u {
            let q = eye + rel + atmosphere_origin() - fog_drift();
            let body = clamp((0.4 - noise3(q / vec3(36.0, 18.0, 36.0))) * 2.0, 0.0, 1.0);
            return vec3(body, bliss_fog_density(eye + rel) * 8.0, 0.0);
        }
    }
    return c * q.a + q.rgb;
}

// The mist as a volume (`client::froxels`, `core:froxels`): the view cut into cells an eighth of
// the pixels each way and 32 slices deep, out to 1500 blocks, closer together near the eye. The
// sky fills it before the world is drawn (`fs_froxel_light`: each cell's own mist and light, as
// `fog_through` walks them; `fs_froxel_sum`: all of it from the eye to each cell's far end), and
// every surface reads it in two filtered taps instead of walking the mist in 8 steps: the mist,
// with its shadow taps, was among the Mac's dearest parts (Research rounds 15 and 19).
const FROXEL_SLICES: f32 = 32.0;
const FROXEL_FAR: f32 = 1500.0;
const FROXEL_CURVE: f32 = 6.0;

// Where slice `k` ends, blocks from the eye (the first under a block, the last at 1500).
fn froxel_end(k: f32) -> f32 {
    return FROXEL_FAR * (exp(FROXEL_CURVE * (k + 1.0) / FROXEL_SLICES) - 1.0) / (exp(FROXEL_CURVE) - 1.0);
}

// The slices from the eye to `d` blocks: k + 1 at the end of slice k.
fn froxel_slice(d: f32) -> f32 {
    return FROXEL_SLICES * log(1.0 + d * (exp(FROXEL_CURVE) - 1.0) / FROXEL_FAR) / FROXEL_CURVE;
}

// The sums from the eye to the end of slice `k` at screen `uv`: rgb the light gathered, a how much
// gets through (none before the first: nothing, all).
fn froxel_at(uv: vec2<f32>, k: i32) -> vec4<f32> {
    if k < 0 {
        return vec4(0.0, 0.0, 0.0, 1.0);
    }
    let grid = scene.froxels.zw;
    let cell = clamp(uv * grid, vec2(0.5), grid - 0.5);
    let tile = vec2(f32(k % 8), f32(k / 8));
    let at = (tile * grid + cell) / (grid * vec2(8.0, FROXEL_SLICES / 8.0));
    return textureSampleLevel(textures[u32(scene.froxels.x) - 1u], linear_clamp, at, 0.0);
}

// `fog_through` from the volume. `sky` thins the mist on the way as it did each step there: what
// gets through to the power `sky`, and the light gathered by as much.
fn froxel_fog(c: vec3<f32>, rel: vec3<f32>, sky: f32) -> vec3<f32> {
    let clip = scene.view_proj * vec4(rel, 1.0);
    let uv = clamp(vec2(clip.x, -clip.y) / max(clip.w, 1e-4) * 0.5 + 0.5, vec2(0.0), vec2(1.0));
    let dist = min(length(rel), FROXEL_FAR);
    let k = i32(trunc(froxel_slice(dist)));
    // The volume's sums up to where the last slice starts, then the rest of the way to the point
    // walked here, for this pixel: four taps of the mist from the slice's start to the point, lit
    // with the slice's own light. Read off the volume by how far into its slice the point lay (as
    // if the slice's mist were even through it), a mist lying on the land, all at the far end of
    // the slice where the ground is, came in by where the ground fell in its slice: rings round
    // the eye again, one a slice (the ring fix's third run, 11-06). And the mist where it lies on
    // the land is at the pixel's own detail, not the volume's cells.
    let before = froxel_at(uv, k - 1);
    let a0 = froxel_end(f32(k) - 1.0);
    let dir = rel / max(length(rel), 1e-4);
    let flo = fog_floor(rel);
    let banks = fog_banks_at(scene.eye.xyz + dir * (0.5 * (a0 + dist)), flo);
    // With the deep layer (`OPT_MIST_DOMES`) this last stretch, where the layer on the land lies, is
    // lit per pixel, each tap with its own shadow: a slice 400 blocks out is 80 deep and a cell an
    // eighth of the screen, so the crowns' shadows in the mist averaged away and it lay evenly lit,
    // a sheet of sand (the live sheet's 07:00), where Bliss's, walked per pixel, has their shafts.
    let deep = clamp(fantasy_opt(OPT_MIST_DOMES), 0.0, 1.0);
    let stretch = max(dist - a0, 0.0) / 4.0;
    var depth = 0.0;
    var own = vec3(0.0);
    var passed = 1.0;
    var light = FogLight(vec3(0.0), vec3(0.0), vec3(0.0));
    if deep > 0.0 {
        light = fog_light(dir);
    }
    let bounce_sun = palette().sun;
    for (var i = 0; i < 4; i++) {
        let t = mix(a0, dist, (f32(i) + 0.5) / 4.0);
        let d = fog_density_with(scene.eye.xyz + dir * t, flo, banks);
        depth += d;
        if deep > 0.0 && d > 0.0 {
            let lit = sun_reaches(dir * t);
            let shade = mix(1.0, MIST_DEEP_SHADE, 1.0 - lit);
            let kept_i = exp(-d * stretch);
            own += passed * (1.0 - kept_i) * (mix(light.sky * shade, light.sky, lit) + light.sun * lit + mist_bounce(d, lit, bounce_sun) * shade);
            passed *= kept_i;
        }
    }
    let kept = exp(-depth * stretch);
    let left = before.a * kept;
    let cell_light = froxel_light_at(uv, min(k, i32(FROXEL_SLICES) - 1));
    let own_light = select(cell_light * (1.0 - kept), own, deep > 0.0);
    let gained = before.rgb + before.a * mix(cell_light * (1.0 - kept), own_light, deep);
    // The deep layer's banks stand in the open air: not thinned by the surface's own sky light, which
    // edged them by the crowns.
    let through = pow(max(left, 1e-6), mix(sky, 1.0, deep));
    return c * through + gained * (1.0 - through) / max(1.0 - left, 1e-4);
}

// Slice `k`'s own light at screen `uv` (`fs_froxel_light`'s rgb: what its mist sends toward the eye
// where it is thick), for the last stretch `froxel_fog` walks itself.
fn froxel_light_at(uv: vec2<f32>, k: i32) -> vec3<f32> {
    let grid = scene.froxels.zw;
    let cell = clamp(uv * grid, vec2(0.5), grid - 0.5);
    let tile = vec2(f32(max(k, 0) % 8), f32(max(k, 0) / 8));
    let at = (tile * grid + cell) / (grid * vec2(8.0, FROXEL_SLICES / 8.0));
    return textureSampleLevel(textures[u32(scene.froxels.y)], linear_clamp, at, 0.0).rgb;
}

// How much of what lies `rel` away (camera relative) the mist lets through, 0..1, with `sky` (0..1)
// the sky light there as `fog_through` takes it: for what is added after the haze (the bottom seen
// through water, `world.wgsl`'s `water`). From the volume; 1 without it.
fn mist_kept(rel: vec3<f32>, sky: f32) -> f32 {
    if CALM || scene.weather.z < 0.005 || in_liquid() || !open_sky() || sky <= 0.0 || scene.froxels.x < 0.5 {
        return 1.0;
    }
    let clip = scene.view_proj * vec4(rel, 1.0);
    let uv = clamp(vec2(clip.x, -clip.y) / max(clip.w, 1e-4) * 0.5 + 0.5, vec2(0.0), vec2(1.0));
    let f = froxel_slice(min(length(rel), FROXEL_FAR));
    let k = i32(trunc(f));
    let v = mix(froxel_at(uv, k - 1), froxel_at(uv, min(k, i32(FROXEL_SLICES) - 1)), fract(f));
    return pow(max(v.a, 1e-6), sky);
}

// One cell's own mist and light for the volume (`fs_froxel_light`): toward `dir`, `at` blocks out,
// with the mist's floor `floor` (`fog_floor` of what lies behind it): rgb the light the mist sends
// toward the eye there (as `fog_through` lights each step: the sky's, and the sun's where it
// reaches), a its density (per block).
fn froxel_cell(dir: vec3<f32>, at: f32, floor: f32) -> vec4<f32> {
    let light = fog_light(dir);
    let leafy = min(canopy(), 1.0);
    let shaded_sky = light.sky * mix(vec3(1.0), LEAF_LIGHT * 0.2, leafy * 0.85) + light.leaf * leafy;
    let k = froxel_slice(at);
    let span = froxel_end(k) - froxel_end(k - 1.0);
    // The mist through the cell's whole depth: the banks' noise at its two ends, the height's
    // shape (the layer's top, its fall) at eight places spread through it. Taken at the middle
    // alone, a low layer was all in a slice where the middle fell in it and none where it didn't,
    // so the land under a mist wore rings round the eye at the slices' distances, 50-120 blocks
    // deep out there (Ronald, 11-06, pt_compare_v2 "low over the river": "what is this weird, like
    // a ripple thing"). Jittered taps blended by temporal anti-aliasing left a dot pattern instead.
    let slice = trunc(froxel_slice(at));
    let a0 = froxel_end(slice - 1.0);
    let a1 = froxel_end(slice);
    // The noise at the cell's two ends, blended between them through it: a slice's end is the next
    // one's start, so the banks run on unbroken from slice to slice. Taken once at a cell's middle,
    // each slice had its own (and the layer's top with it), and faint bands stayed round the eye
    // where the slices meet (the ring fix's second run, 11-06).
    let banks0 = fog_banks_at(scene.eye.xyz + dir * a0, floor);
    let banks1 = fog_banks_at(scene.eye.xyz + dir * a1, floor);
    var d = 0.0;
    for (var i = 0; i < rolled(8); i++) {
        let t = (f32(i) + 0.5) / 8.0;
        d += fog_density_with(scene.eye.xyz + dir * mix(a0, a1, t), floor, mix(banks0, banks1, t));
    }
    d /= 8.0;
    if d <= 0.0 {
        return vec4(0.0);
    }
    // Three taps of the shadow map through the cell's depth (a quarter, a half and three quarters
    // between `at`'s neighbours' ends), so a shaft narrower than a cell is part-lit, not all or none.
    var lit = (sun_reaches(dir * (at - span * 0.25)) + sun_reaches(dir * at) + sun_reaches(dir * (at + span * 0.25))) / 3.0;
    // The clouds' shadow in the air too (the HDR world): beams of sun through their gaps, the mist
    // under a cloud dim.
    if scene.frame.x > 0.5 && scene.cloud_shadow.x > 0.5 {
        lit *= soft_cloud_shadow(dir * at);
    }
    // Ultra (`core:froxels` 2, finer cells: `scene.frame.z` 4): six taps, the beams' edges finer.
    if scene.frame.z > 0.5 && scene.frame.z < 6.0 {
        lit = lit * 0.5 + (sun_reaches(dir * (at - span * 0.4)) + sun_reaches(dir * (at - span * 0.1)) + sun_reaches(dir * (at + span * 0.4))) / 6.0;
    }
    // With the deep layer (`OPT_MIST_DOMES`) the shade darker: the bounce all round less, the sky's
    // light in it less, so shafts and the hollows under the crowns show.
    let deep = clamp(fantasy_opt(OPT_MIST_DOMES), 0.0, 1.0);
    let shade = mix(1.0, MIST_DEEP_SHADE, deep * (1.0 - lit));
    return vec4(mix(shaded_sky * shade, light.sky, lit) + light.sun * lit + mist_bounce(d, lit, palette().sun) * shade + lightning_glow_at(dir * at) * 0.6, d);
}

// Sunlight scattered many times in a dense mist (the HDR world): a thick bank glows all round like
// a white surface in the sun, not only toward it, and light creeps into its shaded parts. Single
// scattering alone (forward-peaked) left the valley mist across the sun a dim brown-orange sheet
// under green hills, where Bliss's is a bright gold sea (spot A's layer sheet, 11-06). Only where
// the mist is dense (the valley layer, about 0.03 a block), so the thin haze up high stays clear.
// `sun`: the palette's sun (`palette().sun`), read by the caller before its loop: palette()'s cache is a
// store, and a store in a loop made Metal's compiler (LICM) take minutes over the world shader.
fn mist_bounce(d: f32, lit: f32, sun: vec3<f32>) -> vec3<f32> {
    if scene.frame.x < 0.5 {
        return vec3(0.0);
    }
    let warm = 1.0 - smoothstep(0.1, 0.65, scene.sun.y);
    let thick = smoothstep(0.003, 0.03, d);
    let tint = mix(vec3(1.0), vec3(1.0, 0.78, 0.5), warm);
    return sun * tint * light_strength() * mix(lit, 1.0, 0.45) * thick * 0.16 * look_opt(OPT_FOG, 1.0);
}

// How much snow lies on a surface with normal `n` at `pos` (world) with `sky` light, where the
// cover is `deep` (0..1, its biome's at its height: `snow_cover` in `world.wgsl`): on what faces up
// under the open sky, in patches that join up as it deepens.
fn snow_on(n: vec3<f32>, pos: vec3<f32>, sky: f32, deep: f32) -> f32 {
    // Not left out of the calm-and-dry pipelines (`DRY`): the engine picks them by the snow where the
    // player is (its air's cover at the sea), but each surface's snow is its own biome's by height
    // (`snow_cover`, as the snow layers' `snow.rs` `cover_at`). Left out, a snowy height's dusting was
    // there only while the player's own cover was above 0: after a /tp back from snow it showed for
    // the 5 s the cover took to ease to 0, then went (lod-snow ld4-ld9, 12-05).
    if deep <= 0.0 {
        return 0.0;
    }
    let q = vec3<i32>(floor(pos * 16.0));
    let spot = noise3(pos * 0.35) * 0.8 + hash3(q) * 0.2;
    // Patches while it is a dusting, every top covered from about 0.3: the snow layers near the
    // player (Terrain's base:snow_layer) cover the ground from 0.2, and at the old rate (full only
    // near 0.8) the land past them stayed green with white specks, a white disc round the player
    // (Terrain's edge look, 11-04).
    return smoothstep(0.85, 1.0, sky) * smoothstep(0.55, 0.9, n.y) * smoothstep(1.0 - deep * 3.2, 1.05 - deep * 3.2, spot);
}

// ---- haze and fog ----

// The air between the eye and a point `rel` away (camera relative): a haze the color of the sky
// behind it that thickens with distance and thins with height, full where the terrain ends. In a
// liquid or a dimension without sky, the engine's fog.
fn haze(c: vec3<f32>, rel: vec3<f32>) -> vec3<f32> {
    return haze_lit(c, rel, 1.0);
}

// `haze` for a point with `sky` (0..1) sky light: fog gathers only out under the sky.
// The water itself seen from inside it: teal, lit by the sky and the sun above (the engine's water
// fog is a dark navy). Its fog is blue rather than lava's red, so lava keeps the engine's.
fn in_water() -> bool {
    return in_liquid() && scene.fog_color.b > scene.fog_color.r;
}

fn underwater_color() -> vec3<f32> {
    let p = palette();
    let light = p.ambient * 1.4 + p.sun * light_strength() * 0.5;
    // A murky green-teal (Bliss's under water), not the bright cyan step 2 showed.
    return vec3(0.040, 0.19, 0.15) * light * 1.8;
}

// Where the water's surface is above the eye under water: the sea's, or just over the eye in a
// lake higher up.
fn water_surface() -> f32 {
    return max(SEA_LEVEL, scene.eye.y + 0.5);
}

// The water between the eye and a point `rel` away, from inside it: bright teal near the surface,
// darker as it goes down, clear for about 20 blocks (the engine's water fog is a few), and beams of
// sunlight slanting down through it, broken up by the waves above. Six steps along the way.
fn under_water(c: vec3<f32>, rel: vec3<f32>) -> vec3<f32> {
    let dist = length(rel);
    let surface = water_surface();
    let y = scene.eye.y + rel.y;
    let down = exp(-max(surface - y, 0.0) / 28.0);
    let fog = underwater_color() * mix(0.35, 1.0, down);
    var out = mix(c * mix(0.6, 1.0, down), fog, 1.0 - exp(-dist / 18.0));
    let l = light_dir();
    if l.y > 0.05 && light_strength() > 0.0 {
        let reach = min(dist, 32.0);
        let t = scene.params.w;
        var beams = 0.0;
        for (var i = 0; i < rolled(6); i++) {
            let at = rel * ((f32(i) + 0.5) / 6.0) * (reach / max(dist, 1e-4));
            let wy = scene.eye.y + at.y;
            // Straight up the light to the surface: where it came through.
            let q = (at.xz + scene.eye.xz) + l.xz / l.y * (surface - wy);
            let n = noise3(vec3(q.x * 0.18, t * 0.06, q.y * 0.18));
            beams += pow(1.0 - abs(n * 2.0 - 1.0), 6.0) * exp(-max(surface - wy, 0.0) / 20.0);
        }
        let p = palette();
        out += p.sun * light_strength() * vec3(0.55, 0.95, 0.85) * beams * (reach / 6.0) * 0.012;
    }
    return out;
}

// The view from under water as Bliss's (composite3's under-water fog and composite2's water march,
// method only; gap table #8, 11-26), where the land is lit from the physical sky. What is seen loses
// its colours by the water's and dirt's absorption (red first), toward the deepest tone (8 blocks'
// worth) as its mean goes, and fades to a dark wall lit by the sun's height by exp(-0.001 d^2) (d
// not counting the way up); then eight steps spaced 11^u along the first 32 blocks add the light the
// dirt scatters back: the sky's (x (0.3 v.y + 0.7)^1.5) and the sun's through the shadow map, the
// fog's phase x 5 and caustic beams (stronger past 16 blocks), both x the eye's sky light (at least
// 0.1). Replaced on this path: the hand teal, its grey 1/18 fade and the six noise beams.
fn under_water_bliss(c: vec3<f32>, rel: vec3<f32>) -> vec3<f32> {
    let p = palette();
    let eps = vec3(0.2629, 0.0565, 0.01011) + 0.15 * vec3(0.65, 0.85, 1.05);
    let scatter = 0.15 * 0.7 / 3.14;
    let dist = length(rel);
    let dir = rel / max(dist, 1e-4);
    let l = light_dir();
    // The seen point's colour, absorbed.
    let absorbed = exp(-eps * dist);
    let deepest = exp(-8.0 * eps);
    let kept = mix(deepest, absorbed, clamp(dot(absorbed, vec3(1.0 / 3.0)), 0.0, 1.0));
    let flat_d = length(vec3(rel.x, max(-rel.y, 0.0), rel.z));
    let wall = vec3(1.0 / BLISS_UNITS) * clamp(l.y, 0.0, 1.0) * pow(dir.y * 0.3 + 0.7, 1.5) * deepest;
    var out = mix(wall, c * kept, clamp(exp(-0.001 * flat_d * flat_d), 0.0, 1.0));
    // The light scattered back along the first 32 blocks.
    let len = min(dist, 32.0);
    let low = clamp(scene.frame_look.y, 0.1, 1.0);
    let phase = bank_phase(dot(dir, l)) * 5.0;
    let ambient = p.ambient * pow(dir.y * 0.3 + 0.7, 1.5) * low;
    let sun = p.sun * light_strength() * phase * low * abs(l.y);
    let surface = water_surface();
    // The steps' offset by the pixel and the frame (as the air's march, `one_fog`), which TAA averages.
    // It was the noise's formula on the seen point's own place (rel.xz x 3.1 + rel.y): a linear
    // function of the place, so its fract laid straight stripes about 11 a block across every floor
    // and the surface overhead, and the eight steps' light followed them: fans of streaks
    // converging on their vanishing point (a player's 3070, underwater_streaks, 12-02).
    let dither = fract(52.9829189 * fract(dot(jitter_px(scene.view_proj * vec4(rel, 1.0)), vec2(0.06711056, 0.00583715))));
    var vl = vec3(0.0);
    var through = vec3(1.0);
    for (var i = 0; i < rolled(8); i++) {
        let u = (f32(i) + dither) / 8.0;
        let d = (pow(11.0, u) / 11.0 - 1.0 / 11.0) / (1.0 - 1.0 / 11.0);
        let dd = pow(11.0, u) * log(11.0) / 8.0 / 10.0;
        let at = dir * len * d;
        let sh = shadow_at(at, vec3(0.0));
        let shade = mix(1.0, sh.x, sh.y);
        // Caustic beams: Bliss's wave caustics (`caustics_bliss`) at the step's world point,
        // stronger past 16 blocks.
        let caustic = caustics_bliss(at + scene.eye.xyz);
        let bubble = exp(-7.0 * clamp(1.0 - length(at) / 16.0, 0.0, 1.0));
        let beams = caustic * mix(0.25, 10.0, bubble) + 0.75;
        let direct = sun * shade * exp(-d * eps * 1.1) * beams;
        let indirect = ambient * exp(-d * eps);
        let light = (indirect + direct) * scatter;
        let step = exp(-eps * dd * len);
        vl += (light - light * step) / eps * through;
        through *= step;
    }
    return out + vl;
}

// How much of what lies `rel` away (camera relative, `dist` its length) the air veils, per channel:
// clear air's blue haze, the grey of fog and damp air, rain's mist (`haze_lit`). What is seen
// through the water (`world.wgsl`) is veiled by it too.
fn haze_veil(rel: vec3<f32>, dist: f32) -> vec3<f32> {
    let thin = exp(-max(rel.y, 0.0) / 90.0);
    // The air's own depth, whatever the view distance: with distant terrain the fog's end lies
    // thousands of blocks off, and the haze would barely start where the kept blocks give way to it.
    // Clear air veils by wavelength, as Bliss's and Photon's atmospheres do: the sky's blue
    // (Rayleigh) goes first, red hardly at all, so far land goes a little blue and keeps its
    // contrast. And it starts further out (Ronald, 11-05: "it should be a bit hazy ... that's in
    // real life the same ... but in the close proximity it can be a bit more clear"): next to
    // nothing within about 150 blocks, rising steeply past it to the far haze as it was (in the
    // blue, about a fifth of the way to the sky's colour at 1000 blocks). Grey haze (Mie) comes
    // with the conditions: rain, the weather's fog, a forest's damp air, and a little always.
    let k = look_opt(OPT_HAZE, 1.6) * mix(0.45, 1.0, thin) * fog_strength();
    // A third thicker than it was (Far view, 11-05: Bliss's far land is about two thirds sky-blue
    // at 2000 blocks, ours was under 0.6): far land reads as far, the near stays as clear.
    let rayleigh = vec3(0.35, 0.6, 1.0) * 3.4e-4 * k;
    let mie = (0.4e-4 + 2.0e-4 * air_mist() + 0.8e-4 * min(canopy(), 1.0)) * k;
    let far = dist * smoothstep(90.0, 450.0, dist);
    // Rain's own mist starts at the eye (Ronald, 11-05: "when raining shouldn't it be more
    // misty??"): rain alone a soft veil (a third gone at 100 blocks), a thunderstorm down to about
    // 150 (at twice that, a thunderstorm went white).
    // Its mist mainly in the distance, as Bliss's: next to none within about 20 blocks, so the near
    // land keeps its colour (it began at the eye and the whole land went grey).
    // (Then thinner, and darker in `sky_color`: at 0.0035 + 0.0055 a storm hid all but the nearest
    // land in a flat light grey, a wash brighter than the deck over it, from the vista 200 blocks up
    // nothing but grey (Tester 2's weather sheet, 11-05). Now a third gone at about 180 blocks in
    // rain, about 90 in a storm: the land keeps its shapes and colours, darker, under a slate sky.)
    return vec3(1.0) - exp(-((rayleigh + vec3(mie)) * far + vec3(wet_depth(dist) * fog_strength())));
}

// Rain's mist between the eye and what lies `dist` blocks off, as an optical depth (`haze_veil`);
// the clouds take it too (`sky.wgsl`), so a deck and the land at the same distance go the same
// colour and meet at the horizon without a line.
fn wet_depth(dist: f32) -> f32 {
    // A quarter of what it was (0.0022 + 0.0030): a storm's land lost 60 % of its colour at 200
    // blocks, one veil over the whole land, contrast 7-11 on the forest vista where Photon's and
    // Unbound's stay green and readable under the deck (the Look session's rain check, 11-05). Now
    // the land at 100-300 blocks keeps most of its own colour (a storm a fifth gone at 300), the
    // veil builds far out (two thirds gone at 1500), and the horizon still fades into the deck.
    let downpour = rain_amount() * (0.0006 + 0.0007 * scene.weather.w);
    return downpour * max(dist - 20.0, 0.0) * smoothstep(10.0, 60.0, dist);
}

// The HDR world's low evening mist band over the far land (`haze_lit`): its density per block at
// its floor and its depth (blocks).
const BAND_HDR: f32 = 0.006;
const BAND_DEPTH: f32 = 12.0;

// The air between the eye and a surface at camera-relative `rel`, over its colour; under
// `base:look_remix_fade` (Remix's view-distance fade) faded on into the sky's colour level with it
// past 70 % of the render distance, horizontally (affine in the colour still, as the tracer needs).
fn haze_lit(c_in: vec3<f32>, rel: vec3<f32>, sky: f32) -> vec3<f32> {
    let fade = remix_fade(length(rel.xz));
    let c = haze_air(c_in, rel, sky);
    if fade >= 1.0 {
        return c;
    }
    let level = normalize(vec3(rel.x, max(rel.y, 0.0), rel.z) + vec3(0.0, 1e-4, 0.0));
    return mix(sky_color(level), c, fade);
}
// chiacraft (shader-repair, 12-11): what of a surface's colour `haze_air`'s last call kept, the view's
// far end and the air's veil (1 where it veiled nothing), for what is added after the haze (far water's
// bed, `far_below_veiled`): read here, not worked out again; a second copy of the veil brought Apple's
// GPU compiler down on the calm far-water pass.
var<private> HAZE_KEPT: vec3<f32> = vec3(1.0);
fn haze_air(c_in: vec3<f32>, rel: vec3<f32>, sky: f32) -> vec3<f32> {
    if remix_air_off() && !in_liquid() {
        return c_in;
    }
    if test_air_off() && open_sky() {
        return c_in;
    }
    // Debug views 7 (the sun's cuts, `world.wgsl`), 11 and 12 (the clouds unfogged) unveiled.
    if look_debug() == 7u || look_debug() == 11u || look_debug() == 12u {
        return c_in;
    }
    if one_fog_on() && !in_liquid() && open_sky() {
        // The fog is `one_fog`'s, after the picture; here only the border fog, where the terrain ends,
        // into the sky's colour level with it (Bliss's, composite1).
        let dist = length(rel);
        let dir = rel / max(dist, 1e-4);
        // In rain the engine pulls the fog's end in to 170 blocks (its rain mist, `environment.w`
        // its weight): past it all stood the sky's pale colour, a white wall over the land (lkmxI1
        // rain vista). The rain's fog is in the march (Bliss's), so the border stays where the
        // land ends, at the march's far end while the rain mist is on.
        let end = mix(scene.params.y, max(scene.params.y, MIST_MARCH_FAR), clamp(scene.environment.w, 0.0, 1.0));
        HAZE_KEPT = vec3(1.0 - smoothstep(scene.params.y * 0.84, scene.params.y, dist));
        // Bliss's: none to two thirds of the distance, all at its end, and only looking level or
        // down (about 0.2 at 6° up), toward the plain sky in the pixel's own direction (level for a
        // look down, where our sky has no colour of its own).
        let edge = (1.0 - smoothstep(0.0, 1.0, clamp(3.0 * (1.0 - dist / end), 0.0, 1.0)))
            * exp(-10.0 * pow(4.0 * clamp(dir.y, 0.0, 1.0), 2.0));
        var out = c_in;
        if edge > 0.0 {
            // With the physical sky, Bliss's own colour (its SKY_GROUND path, composite1): one for the
            // whole border, the sky straight down (its averageSkyCol, texel (1,37) / 30, ours frame
            // look texel 5, `bc_sky_read`), not the sky in the pixel's own direction (audit B9, 11-26).
            var border: vec3<f32>;
            if land_from_sky() {
                border = bc_sky_read();
            } else {
                border = sky_color(normalize(vec3(dir.x, max(dir.y, 1e-3), dir.z)));
            }
            out = mix(out, border, edge);
        }
        if !CALM {
            out += held_in_fog(rel, sky) + lightning_bolt_over(dir, dist);
        }
        return out;
    }
    let c = fog_through(c_in, rel, smoothstep(0.25, 0.75, sky));
    // The mist banks' debug views (3 to 5) alone, without the haze after them.
    if look_debug() >= 3u && look_debug() <= 5u {
        return c;
    }
    let dist = length(rel);
    if !CALM && IN_WATER {
        if land_from_sky() {
            return under_water_bliss(c, rel);
        }
        return under_water(c, rel);
    }
    if in_liquid() || !open_sky() {
        return mix(c, scene.fog_color.rgb, fog_amount(dist, scene.params.x, scene.params.y));
    }
    let dir = rel / max(dist, 1e-4);
    let end = scene.params.y;
    // Straight down there is no level direction left: never a zero vector (its normalize is NaN,
    // and the Mac's fast math has no safety net).
    // Aerial perspective: the air's own blue, the sky's a little above the horizon (about 6°, a
    // third of the way to the zenith's colour), not the horizon's pale band: veiled toward that, far
    // land went milky white and lost its contrast, where Bliss's goes a deep sky blue (Far view, the
    // Distant Horizons comparison, 11-05). It hands over to the horizon's colour where the terrain
    // ends, so the last ridges still meet the sky without a line, standing a little bluer than it.
    // Each sky colour only where it counts: nearer than the handover (most of the land) the
    // horizon's has no weight, and at the end the blue none, so neither is worked out there (the
    // same colour; each is a dozen powers, Android port, 11-06).
    let to_horizon = smoothstep(end * 0.55, end, dist);
    let air = vec3(dir.x, max(dir.y, 0.0) * 0.35 + 1e-3, dir.z);
    // (Each asked at one place, in the same order: every call is a whole copy once inlined.)
    var blue = vec3(0.0);
    if to_horizon < 1.0 {
        blue = sky_color(normalize(vec3(dir.x, max(dir.y, 0.0) * 0.35 + 0.1, dir.z)));
    }
    var horizon = vec3(0.0);
    if to_horizon > 0.0 {
        horizon = sky_color(normalize(air));
    }
    var color: vec3<f32>;
    if to_horizon <= 0.0 {
        color = blue;
    } else if to_horizon >= 1.0 {
        color = horizon;
    } else {
        color = mix(blue, horizon, to_horizon);
    }
    // In a dust storm the far land goes into the dust, as the sky does (it is fogged over 220
    // blocks): veiled toward the clear sky's colour, far ridges stood blue-lavender against a
    // sand-coloured sky (the dust-layers sheet, 11-06). The fog's own light at full depth.
    let dust = clamp(scene.ground.z, 0.0, 1.0) * smoothstep(0.0, 0.3, air_mist());
    if !CALM && dust > 0.0 {
        let fl = fog_light(dir);
        color = mix(color, fl.sky + fl.sun, dust);
    }
    let rain = rain_amount();
    // Thinner looking up at what is high, so hills stand out against a hazy valley (`haze_veil`).
    let veil = haze_veil(rel, dist);
    // Only the last sixth of the view hands over to the sky's colour where the terrain ends.
    let edge = smoothstep(end * 0.84, end, dist);
    HAZE_KEPT = (vec3(1.0) - veil) * (1.0 - edge);
    // Valheim's air: lit from behind by the sun, so the haze toward it glows warm (a forward
    // scattering lobe, Henyey-Greenstein) and the side away goes a cool blue-teal, most at a low
    // sun. Toward the far end it hands back to the sky's own color, which the terrain fades into.
    let p = palette();
    let mu = dot(dir, light_dir());
    let g = 0.7;
    let lobe = min((1.0 - g * g) / pow(1.0 + g * g - 2.0 * g * mu, 1.5) / 12.566, 0.9);
    let near_end = 1.0 - edge;
    // With the banks on (`OPT_MIST_DOMES`) none of this lobe over the land, nor the mist's grey below:
    // a second even wash over the banks, where Bliss's air only adds its own light (Planner's read,
    // overworld_fog.glsl:266).
    let banks_on = clamp(fantasy_opt(OPT_MIST_DOMES), 0.0, 1.0) * select(0.0, 1.0, scene.frame.x > 0.5);
    var lit = color + p.glow * light_strength() * lobe * mix(0.25, 0.7, golden()) * (1.0 - rain) * near_end * (1.0 - banks_on);
    lit = mix(lit, lit * vec3(0.86, 0.97, 1.08), (0.5 - 0.5 * mu) * golden() * 0.6 * near_end);
    // With Bliss's low morning sun, the far air toward it in a broad cream glow (`HAZE_SUN_GLOW`): Bliss's
    // low sun stands in a gold-white glow on the horizon that runs down over the far mist; ours had a
    // pale grey-blue band there (the lobe above is off with the banks, lv10; the banks' own light
    // far out, raised ninefold, did not reach it, lv15).
    let bl = bliss_low_sun();
    if bl > 0.0 && scene.frame.x > 0.5 {
        lit += SUN_GLOW_CREAM * luma(p.sun) * light_strength() * pow(max(mu, 0.0), HAZE_SUN_GLOW.x) * HAZE_SUN_GLOW.y
            * smoothstep(HAZE_SUN_GLOW.z, HAZE_SUN_GLOW.w, dist) * bl;
    }
    // Rain's mist is as dark as the rain's sky, darker in a thunderstorm: lit as a clear day's
    // air, a storm's mist was pale under a dark sky.
    // (The sky's colour it starts from is already the rain's; darker than it, the land under a
    // storm's horizon met a bright band of sky.)
    // (Now in `sky_color` itself, low in the sky: the deck fades into the same colour at the
    // horizon, the sky's gradient there too, so no brighter band lies between the deck and the land.)
    // Far ridges still lose a little colour (as before, but only where the veil has begun), then
    // the veil per channel (its blue thicker than its red), then the handover at the end.
    // In rain everything takes a little grey-blue wash, near too.
    // (Clear air takes less of its colour: a fifth of the veil, a tenth at most, as far biome colours
    // under Bliss stay saturated, a snowfield white and a forest green; rain's grey as before.)
    let grey = mix(clamp(veil.b * 0.2, 0.0, 0.1), clamp(veil.b * 0.6, 0.0, 0.3), max(rain, air_mist() * (1.0 - banks_on)));
    let pale = mix(mix(c, vec3(luma(c)), grey), vec3(luma(c)) * vec3(0.92, 0.97, 1.05), rain * 0.08);
    // Haze keeps the land's colour (Ronald, 11-05, on the glass slabs: "Haze keeps land colour"):
    // in clear air the veil stops at four fifths, the land veils toward a tenth under the sky's
    // brightness, and its hue and saturation take only seven tenths of the veil (its brightness all
    // of it). Veiled all the way to the sky's own colour, pale bare rock 400-500 blocks off read as
    // glass, the land behind seen through it. Rain and the weather's fog veil as before (the Shader
    // session's), and the handover where the terrain ends is still the sky's.
    let wet = clamp(max(rain, air_mist()), 0.0, 1.0);
    var v = mix(min(veil, vec3(0.8)), veil, wet);
    var toward = lit * mix(0.9, 1.0, wet);
    // The clear air's haze takes the sun's colour, most with it low, not the sky's blue: Bliss's 08:00
    // far land is warm (red minus blue +27), ours was blue-grey (-15) at the same brightness, and at
    // noon Bliss's is near neutral (saturation 54, -19) where ours was bluer and more saturated (87,
    // -48; the Look session's measures on the forest vista, 11-05). 0.6 of the way to the sun's hue
    // with it under about 33°, easing to 0.3 by 64°, and the veil's channels evened out, about a third
    // with the sun low, half at noon (less of Rayleigh's blue; half took too much of 08:00's
    // colour, and seven tenths left the noon far land grey where Bliss's is a coloured blue-green:
    // saturation 35 against 54 at spot C, 11-05), and at noon the veil a little darker. Tuned at the
    // test world's like-for-like vista (base:mc_forest, the Look session's measures, 11-06): with
    // three tenths and a quarter darker, from spot C, the noon far band came out darker and bluer
    // than Bliss's (luma 124, saturation 66, warmth -31 against 148, 54, -19). Less
    // evening with the sun low left 08:00 greyer, not more coloured (saturation 36 to 33). The HDR path only
    // (`scene.frame.x`), so today's look stays as it is.
    let hdr_air = select(0.0, 1.0, scene.frame.x > 0.5) * (1.0 - wet) * smoothstep(-0.02, 0.06, scene.sun.y);
    if hdr_air > 0.0 {
        let noon = smoothstep(0.55, 0.9, scene.sun.y);
        let low_sun = mix(0.3, 1.0, 1.0 - noon);
        let sun_tint = p.sun / max(luma(p.sun), 1e-3);
        // With the sun about 20-40° up, nine tenths far off, from 250 blocks to 800, easing back to six
        // by 45° so noon holds: the 08:00 far band stayed grey at six (saturation 36 and warmth +17
        // against Bliss's 58 and +27), and at nine everywhere the land nearer went past Bliss's (99
        // against 72; the Look session, 11-06).
        let morning = smoothstep(0.2, 0.34, scene.sun.y) * (1.0 - smoothstep(0.6, 0.7, scene.sun.y));
        let far_off = smoothstep(250.0, 800.0, dist);
        // In the evening with the sun low in the west (it rises at +x), a third of it by about 10° up:
        // Bliss's far land at 18:00 is near neutral (warmth +0 to +9 by the horizon) where ours
        // took the sun's gold (+43), and its mornings stay warm (07:00 +72), so not then (lk_ebc).
        let dusk = smoothstep(0.05, -0.05, scene.sun.x) * (1.0 - smoothstep(0.15, 0.3, scene.sun.y));
        // Toward the sun the haze takes its colour, away from it far less (a quarter): looking away
        // from a low sun Bliss's far land is cool under a blue-grey band (its spot C at 08:00:
        // land warmth -19, ours +46, a warm strip under the band's grey; toward it, at the forest
        // vista, warm, +27). Taking it alike every way gave that seam (rt-sun-shadows, Shader).
        let toward_sun = mix(0.25, 1.0, smoothstep(-0.3, 0.6, mu));
        toward = mix(toward, luma(toward) * sun_tint, mix(0.6, 0.9, morning * far_off) * low_sun * hdr_air * haze_sun() * mix(1.0, 0.35, dusk) * toward_sun) * (1.0 - 0.05 * noon * hdr_air);
        v = mix(v, vec3((v.r + v.g + v.b) / 3.0), mix(0.35, 0.5, noon) * hdr_air);
    }
    let mixed = mix(pale, toward, v);
    let own = mix(pale, toward, v * mix(0.7, 1.0, wet));
    let seen = max(vec3(luma(mixed)) + own - vec3(luma(own)), vec3(0.0));
    var out = mix(seen, lit, edge);
    // The HDR world with the sun low: a thin mist lying on the far land at about the sea's height,
    // a flat white band along the horizon with hills standing out of it, as Bliss's evening (its
    // 17:00-18:00 vista: rows at 40% of the height 20 brighter than round them, saturation about
    // 20; none at noon). Only far off (from about 900 blocks), so the near land stays clear, and
    // as deep as a look runs inside the layer, so it is a band, not a veil.
    if hdr_air > 0.0 {
        // (Through 17:00 too, the sun 22° up: from 0.2 it was a third there and barely showed, lk_eb3.)
        let low = (1.0 - smoothstep(0.32, 0.52, scene.sun.y));
        // (After the handover to the sky where the terrain ends: before it, the farthest land, where
        // the band lies, took the sky's colour over it, lk_eb1.)
        // (From 600 blocks it lay on the nearer hills too, a wide pale wash, not Bliss's thin band
        // at the far horizon: lk_eb2.)
        let far_band = smoothstep(1000.0, 2200.0, dist) * low;
        if far_band > 0.0 {
            let y = scene.eye.y + rel.y - (SEA_LEVEL + 4.0);
            let inside = min(min(BAND_DEPTH / max(-dir.y, 0.008), dist), 1500.0);
            let band = 1.0 - exp(-BAND_HDR * exp(-max(y, 0.0) / BAND_DEPTH) * inside * far_band);
            // A cool white, a little brighter than the haze round it: at 1.25 and warm it read
            // 188-190 / saturation 49-52 / warmth +40 at 18:00 against Bliss's 172-174 / 19-22 / +3
            // (on the blue horizon band, lk_ebh2).
            let white = vec3(luma(toward)) * vec3(0.96, 1.0, 1.06) * 1.12;
            out = mix(out, white, band);
        }
    }
    // The held light in the air and a bolt before far land: none in a calm scene (`CALM`), and
    // their code left out of its shader (Android port: on the Pixel 10 the size of these rare
    // paths, the fog walk, the dust and the water's cost the vista 34.2 -> 26.0 ms, in a calm
    // scene drawing nothing).
    // The HDR world by day: the near air's own light added over what is seen, as Bliss's clear air
    // adds it (its overworld_fog.glsl atmosphere haze, purely additive: the land keeps its light),
    // built over the first 250 blocks and gone by 700, where the far haze above takes over. Its
    // colour is the sky's of the hour: with the sun high the sky's blue, nearly pure (Bliss's noon
    // vista adds about +0.10 blue to the shade 100-300 blocks off, linear, green flat: our leaf sides
    // were green 48 56 44 against its navy 30 54 100); a fifth of it in the morning (08:00 +0.02);
    // with the sun at the horizon the sunset band's pink (its 18:00 shade gains red 1, green 0.14,
    // blue 0.45: warm grey 61 59 45 where ours stood a bare green 35 56 30). Trees' bands, 11-06.
    if scene.frame.x > 0.5 {
        let day_air = smoothstep(-0.08, 0.02, scene.sun.y) * (1.0 - rain_amount());
        // The blue hour's share (`OPT_TWILIGHT`, below) worked out first, so the sky above the
        // horizon both ask is asked at one place (the same values: these read no pixel state).
        let blue_k = max(fantasy_opt(OPT_TWILIGHT), 0.0);
        var tw = 0.0;
        var evening = 0.0;
        if blue_k > 0.0 {
            evening = 1.0 - smoothstep(-0.05, 0.05, scene.sun.x);
            // From sunset: begun with the sun 6° up, the 18:30 land went a grey-blue (lsR_tw 0.5: 87 83 88
            // where Bliss's is dim and warm, 35 36 69).
            // From about 6° up, under a third by 4° (18:30): with the sun dimmed there the land is
            // Bliss's blue haze over dark ground, 35 38 74. From sunset ours stayed warm, 66 60 60
            // (lsY_tw); half by 4° overshot, 69 88 143 (lsZ_tw2).
            tw = twilight_window() * (1.0 - smoothstep(0.0, 0.1, scene.sun.y)) * evening * (1.0 - rain_amount());
        }
        var sky_up = vec3(0.0);
        if day_air > 0.0 || tw > 0.0 {
            sky_up = sky_color(normalize(vec3(dir.x, max(dir.y, 0.0) * 0.35 + 0.3, dir.z)));
        }
        if day_air > 0.0 {
            let fade = 1.0 - smoothstep(300.0, 700.0, dist);
            let high = smoothstep(0.45, 0.8, scene.sun.y);
            let low = 1.0 - smoothstep(0.03, 0.3, scene.sun.y);
            let near = vec3(1.0) - exp(-vec3(4.9e-5, 1.0e-4, 3.5e-4) * min(dist, 250.0));
            let blue_sky = sky_up;
            // With the sun low a fifth of it as made; `base:look_low_air` sets that share (Bliss's
            // 08:00 and 18:00 shade is blue, 9 26 58 and 28 35 58, ours green 11 16 22 and 41 47 30:
            // its near air keeps the sky's blue with the sun low, as it is lit by the whole sky).
            let low_k = fantasy_opt(OPT_LOW_AIR);
            var add = blue_sky * near * mix(select(0.2, low_k, low_k > 0.0), 1.0, high);
            // With the sun low the air takes the sun's own colour through its phase, as Bliss's
            // clear air does (overworld_fog.glsl:256-268: sun x shadow x (Rayleigh phase x its
            // coefficient + Mie phase x its one), plus the averaged sky): gold all round, brightest
            // toward the sun. A fixed pink here turned water and lit land violet at 18:00 against
            // Bliss's golden air (lk_na sheets, 11-06), though the shade's numbers matched.
            let mu = dot(dir, normalize(scene.sun.xyz));
            // Rayleigh's phase (3/4 (1 + mu^2)) and a forward Mie lobe, weighted 0.8 / 0.2 as
            // Bliss's coefficients' luma near the sea (Rayleigh x24 x1.25 against Mie), scaled to 1
            // at right angles to the sun so the side views keep the strength that matched.
            let mie = min(hg_phase(mu, 0.7) / hg_phase(0.0, 0.7), 6.0);
            let phase = (0.8 * 0.75 * (1.0 + mu * mu) + 0.2 * mie) / 0.8;
            let gold = p.sun / max(luma(p.sun), 1e-4);
            let grey = 1.0 - exp(-2.5e-4 * min(dist, 250.0));
            add += gold * luma(p.horizon) * phase * grey * low * 0.6;
            out += add * day_air * fade * evening_air_fade();
        }
        // The blue hour's air (`OPT_TWILIGHT`): after sunset Bliss's land is a deep blue to the
        // near ground (19:00 land 5 23 78, far 47 72 164; bliss_tw, 11-22), its own light near
        // gone and the air between lit by the blue sky. Ours lit the land by that sky and it went
        // grey-green, 22 36 40 (lsO_tw2), not blue. So the air adds the twilight sky's colour,
        // blue first, filled in over the first few hundred blocks, at the setting's strength.
        if tw > 0.0 {
            let fill = vec3(1.0) - exp(-vec3(1.5e-3, 3.0e-3, 6.0e-3) * min(dist, 600.0));
            out += sky_up * fill * tw * blue_k * evening_air_fade();
        }
    }
    var extra = vec3(0.0);
    if !CALM {
        extra = held_in_fog(rel, sky) + lightning_bolt_over(dir, dist);
    }
    return out + extra;
}

// ---- light in the fog: torches (Research round 15, 6: Valheim's warm firelight in the mist) ----

// How thick the air is about the eye, per block: the weather's mist where the player stands, rain's
// own, and a little always; `sky` (0..1) the sky light where it is seen, as the mist and the rain
// are out under the sky only.
fn fog_here(sky: f32) -> f32 {
    let mist = fog_density(scene.eye.xyz, fog_floor(vec3(0.0)));
    let rain = local_rain() * (0.0035 + 0.0055 * scene.weather.w);
    return (mist + rain) * smoothstep(0.2, 0.7, sky) + 0.0015;
}

// The held light (`scene.hand`) scattered by the air between the eye and `rel`, `sigma` the air's
// thickness (`fog_here`). A point light in even fog has a closed form along a straight look (the
// airlight integral, without its dimming): the light falls off as the square of the distance, so
// the integral of 1 / (h^2 + (t - t0)^2) over the look, h how far the look passes the light. The
// flame is no point: h is never under about 0.7. Looking where the torch is held the glow is
// strongest; looking back, half as much.
// `sky` the sky light where it is seen (`fog_here`'s), asked only when a light is held: as an
// argument the mist at the eye (two noises) was worked out for every pixel of the world, light or
// none (Distant terrain's probe: 0.13 ms of the far land's 1.5 at 3456).
// (None where the land is lit from the physical sky: Bliss's lamps light no air,
// LPV_VL_FOG_ILLUMINATION off as made; a held torch still lights the land. Gap table "Fog light:
// block light".)
fn held_in_fog(rel: vec3<f32>, sky: f32) -> vec3<f32> {
    let l = scene.hand_light.rgb;
    if max(max(l.x, l.y), l.z) <= 0.0 || land_from_sky() {
        return vec3(0.0);
    }
    let sigma = fog_here(sky);
    let len = length(rel);
    let dist = min(len, 48.0);
    let dir = rel / max(len, 1e-4);
    let at = scene.hand.xyz;
    let t0 = dot(at, dir);
    let h = sqrt(max(dot(at, at) - t0 * t0, 0.0) + 0.5);
    let along = (atan((dist - t0) / h) + atan(t0 / h)) / h;
    // Lit as surfaces are (a block away, its full light), scattered all round. Thick mist is capped:
    // with its whole thickness, and a quarter of what a surface sends back, a torch in a dawn bank
    // washed the whole view beige, the sky too (the after-rain check, 11-05).
    // At 0.07 it hardly read at a sheet's size (+11 of 255 in red); twice that reads as firelight in
    // the mist without washing it.
    return block_light(l, scene.eye.xyz + at) * min(sigma, 0.04) * along * 0.14;
}

// Placed lights in the fog: the air just before a lit surface glows with the light there (`b`, its
// block light levels), as deep as a few blocks of fog. Cheaper than walking the light: it stops at
// the silhouettes, which the bloom softens.
// `sky` as `held_in_fog`'s, asked only where there is block light.
fn placed_in_fog(b: vec3<f32>, rel: vec3<f32>, pos: vec3<f32>, sky: f32) -> vec3<f32> {
    if max(max(b.x, b.y), b.z) <= 0.0 || land_from_sky() {
        return vec3(0.0);
    }
    return block_light(b, pos) * min(fog_here(sky), 0.04) * min(length(rel), 4.0) * 0.6;
}

// ---- to the screen ----

// Light as it is up to `KNEE`, then a soft shoulder that never quite reaches white: the darks
// stay as vanilla shows them and only what is brighter than the screen is folded back in.
const KNEE: f32 = 0.6;

fn shoulder(x: vec3<f32>) -> vec3<f32> {
    let over = max(x - vec3(KNEE), vec3(0.0));
    return min(x, vec3(KNEE)) + (1.0 - KNEE) * (vec3(1.0) - exp(-over / (1.0 - KNEE)));
}

// The tone curve and a little more color: linear light for the sRGB screen.
// The grade on top: the darks a little cool and the lights warmer as the sun goes down (warm
// light, blue shade), colour held back a little (vanilla's, not a saturated look), and a cool
// floor so nothing is ever pure black.
// Jim Hejl's 2015 filmic curve (his published formula): a toe that deepens the darks and a long
// shoulder that keeps bright skies and sunlit faces from flattening; its output is display-coded,
// so it is brought back to linear for the sRGB screen.
// Timothy Lottes's tone curve, our code from his published formula: x^a / (x^(a d) b + c), with b
// and c solved so that 0.25 maps to 0.25 and 8 to 1 (contrast a 1.05, shoulder d 0.97). Display-
// linear out, black at black.
fn lottes(x: vec3<f32>) -> vec3<f32> {
    // The contrast knob scales a (1.2 as made: Complementary's 1.05 read flat, Colour 9); b and c
    // follow from it.
    let a = 1.2 * look_opt(OPT_CONTRAST, 1.0);
    let ad = a * 0.97;
    let mid = 0.25;
    let peak = 8.0;
    let den = (pow(peak, ad) - pow(mid, ad)) * mid;
    let b = (-pow(mid, a) + pow(peak, a) * mid) / den;
    let c = (pow(peak, ad) * pow(mid, a) - pow(peak, a) * pow(mid, ad) * mid) / den;
    let xa = pow(max(x, vec3(1e-6)), vec3(a));
    return xa / (pow(max(x, vec3(1e-6)), vec3(ad)) * b + vec3(c));
}

// The light under Hejl's toe kept at this share of itself (`finish_picture`).
const HEJL_TOE: f32 = 0.25;

// The HDR world's daytime warmth on sunlit foliage (`finish_picture`): how far it goes toward a
// leaf-top yellow (`base:look_split_warm`, 0.7 by default).
fn split_warm() -> f32 {
    return clamp(fantasy_opt(OPT_SPLIT_WARM), 0.0, 1.0);
}
// 1 where the picture's pixel is land, 0 sky or cloud (set by `hdr_light` before `finish_picture`).
var<private> LAND_PIXEL: f32 = 1.0;

// The default keeps no hue correction, avoiding a branch on each
// of the nine tone-mapped taps. Preserve the full range on other grades.
fn hue_keep() -> f32 {
    if BAKED {
        return clamp(BAKE_OPT_134, 0.0, 1.0);
    }
    return clamp(fantasy_opt(OPT_HUE_KEEP), 0.0, 1.0);
}

// Bliss's chain of Hejl's 2015 fit (0.85 in, 1.75, white 3), output taken as the light itself
// (`finish_picture`, `base:look_curve` 1).
fn hejl_bliss(x: vec3<f32>) -> vec3<f32> {
    let white = look_opt(OPT_HEJL_WHITE, 3.0);
    let per = hejl_bliss_w(x, white);
    // `base:look_hue_keep`: the curve on the brightest channel and the others scaled with it, so a
    // bright colour keeps its hue instead of the shoulder pulling its channels together (sunlit
    // green leaves toward yellow).
    let keep = hue_keep();
    if keep <= 0.0 {
        return per;
    }
    let m = max(max(x.r, x.g), max(x.b, 1e-6));
    let kept = hejl_bliss_w(vec3(m), white).r * x / m;
    return mix(per, kept, keep);
}
fn hejl_bliss_w(x: vec3<f32>, white: f32) -> vec3<f32> {
    let vb = vec4(x * 0.389 * 0.85, white);
    let ab = 1.75 * vb + vec4(0.05);
    let fb = (vb * ab + vec4(0.004)) / (vb * (ab + vec4(0.55)) + vec4(0.0491)) - vec4(0.0821 - 0.000633604888);
    return max(fb.rgb / fb.w, vec3(0.0));
}

fn hejl(c: vec3<f32>, white: f32) -> vec3<f32> {
    let v = vec4(c, white);
    let a = 1.425 * v + vec4(0.05);
    let f = (v * a + vec4(0.004)) / (v * (a + vec4(0.55)) + vec4(0.0491)) - vec4(0.0821);
    return pow(max(f.rgb / f.w, vec3(0.0)), vec3(2.2));
}

// AgX, Troy Sobotka's display transform, in Benjamin Wrensch's minimal fit (MIT License,
// Copyright (c) 2024 Missing Deadlines (Benjamin Wrensch), iolite-engine.com): the light into a
// log space between -12.47 and +4.03 stops round mid-grey, through a polynomial S curve, back out of
// its inset primaries. Brights roll off toward white in their own hue instead of clipping.
fn agx_curve(x: vec3<f32>) -> vec3<f32> {
    let x2 = x * x;
    let x4 = x2 * x2;
    return 15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2 + 0.1191 * x - vec3(0.00232);
}

// Linear light in, display-linear out (as `lottes`), for the sRGB screen.
fn agx(c: vec3<f32>) -> vec3<f32> {
    let inset = mat3x3<f32>(
        vec3(0.842479062253094, 0.0423282422610123, 0.0423756549057051),
        vec3(0.0784335999999992, 0.878468636469772, 0.0784336),
        vec3(0.0792237451477643, 0.0791661274605434, 0.879142973793104),
    );
    let outset = mat3x3<f32>(
        vec3(1.19687900512017, -0.0528968517574562, -0.0529716355144438),
        vec3(-0.0980208811401368, 1.15190312990417, -0.0980434501171241),
        vec3(-0.0990297440797205, -0.0989611768448433, 1.15107367264116),
    );
    let min_ev = -12.47393;
    let max_ev = 4.026069;
    let v = clamp(log2(max(inset * c, vec3(1e-10))), vec3(min_ev), vec3(max_ev));
    let shaped = agx_curve((v - min_ev) / (max_ev - min_ev));
    return pow(clamp(outset * shaped, vec3(0.0), vec3(1.0)), vec3(2.2));
}

// How bright the picture is taken: the filmic curve deepens the mid-tones, so by day it is opened
// up to keep them where they were, and more as night falls and under water, the eye adjusting.
fn exposure() -> f32 {
    // Under water a little less than in lava's glare (3.0 there): it washed the water to cyan.
    if in_water() {
        return 2.2;
    }
    if in_liquid() {
        return 3.0;
    }
    // By day 2.2 (it was 1.7): with less of the sky's light in the shade (Colour 1) the picture went
    // darker than Bliss's (mean brightness 0.55 against about 0.6, shallows dark navy). Golden hour
    // keeps 1.7, its palette made for it.
    let day = mix(1.7, 2.2, smoothstep(0.1, 0.35, scene.sun.y));
    // The night's 4.0 only once the sun is well down: rising from the horizon, it showed the dusk
    // palette (made for about 1.7) twice as bright, a light lavender sky at 04:00 and 19:30 where
    // Bliss's blue hour is deep blue (the MC comparison's spring 8 sheets, 11-05). Night unchanged.
    // (It was smoothstep(0.0, -0.2).)
    return mix(day, 4.0, smoothstep(-0.1, -0.3, scene.sun.y));
}

// What a surface writes: into the HDR world (`scene.frame.x`, the engine's `core:hdr_world`) its light
// as it is, linear and past 1, which the screen effects work on and the effects' last pass then
// finishes (`finish_picture`, in this pack's post.wgsl); into the screen, finished here as always.
fn display(c: vec3<f32>) -> vec3<f32> {
    if bliss_chain() {
        return max(c, vec3(0.0));
    }
    if scene.frame.x > 0.5 {
        // At night the dim world seen blue, at its own brightness (the eye's night sight): Bliss's
        // moonlit land is a deep blue (22:00 sRGB 31 63 134, saturation about 200-250) where ours
        // stood a neutral green-black (18 27 26, about 100), its sky a grey-blue (Bliss's world, mist
        // off, PC shnt0, 11-06). Only the dim: a torch's light keeps its warmth, and the night
        // stays as dark as made.
        // Only the sky's and moon's share of a surface's light (`NIGHT_SKY_SHARE`): a lamp's keeps
        // its warmth in a dark room as outdoors.
        // By how dim the world's light is, not by the hour, as Bliss's rods (its Purkinje: strong
        // when the view is dark, on its dim pixels): the night and the blue hour before sunrise and
        // after sunset alike, gone as the sun's light comes. Bliss's 05:00 land is a deep blue (sRGB
        // 32 70 125, warmth -93), ours stood grey-violet (25 24 30) with the sun 3 degrees under, past
        // this blue's old gate at 7 (sun.y -0.12; Mist's m11 sheet, 11-06). And how dim a pixel is
        // as seen, at the exposure it is taken at (at night's 4.0 as before).
        let p = palette();
        // Full in the night and the morning's blue hour (that light about 0.08-0.11), about two
        // thirds in the evening's brighter twilight (about 0.19), as Bliss's 19:00 keeps its greens
        // and the cherry trees' pink in the blue where its 05:00 doesn't; gone by the sunset's 0.5.
        // (0.15 to 0.5 took 19:00 a uniform blue, the trees' green gone, PC shprC; 0.08 to 0.3 with
        // the morning's rise in the evening too kept hardly any, warmth -17 against -61, shprA.)
        let world = 1.0 - smoothstep(0.12, 0.3, luma(p.ambient) + 0.5 * luma(p.sun));
        let seen = luma(c) * exposure() / 4.0;
        let night = world * (1.0 - smoothstep(0.04, 0.3, seen)) * NIGHT_SKY_SHARE;
        if night > 0.0 {
            // (N2: deeper and all the way: at 0.3 0.6 1.3 and three quarters the land's saturation rose
            // only from about 100 to 140, the curve taking some back; Bliss's is 200-250, PC shnt1.)
            // (N3: at 0.18 0.5 1.6 all the way the trees went a uniform snow-blue, Bliss's keep a
            // dark green in the blue: a little green kept, 0.85 of the way; PC shnt2.)
            let blue = vec3(0.24, 0.56, 1.4);
            return max(mix(c, blue * (luma(c) / luma(blue)), night * 0.85), vec3(0.0));
        }
        return max(c, vec3(0.0));
    }
    return finish_picture(c);
}

// The picture finished: exposure, the tone curve and the grade, from linear light to the screen.
// Bliss's saturation, 0.3 around Rec.601 luma in display space (composite12; Ronald's SATURATION 0.3).
fn bliss_saturate(t: vec3<f32>) -> vec3<f32> {
    let g = pow(max(t, vec3(0.0)), vec3(1.0 / 2.2));
    let gy = dot(g, vec3(0.299, 0.587, 0.114));
    // `look_saturation` scales the colour (0: grey; 1 Bliss's +30 % as made).
    // Back off the default chroma boost in sunlit midtones and
    // highlights. Preserve the saturation control and dark colour detail.
    let daylight = smoothstep(-0.04, 0.22, scene.sun.y);
    let boost = 1.30 - 0.19 * daylight * smoothstep(0.16, 0.64, gy);
    return pow(max(vec3(gy) + (g - vec3(gy)) * boost * look_knob(OPT_SATURATION), vec3(0.0)), vec3(2.2));
}
// Off while the sharpening reads the picture before Bliss's saturation (`base:look_sharpen_first` 1).
var<private> FINISH_SATURATE: bool = true;
// The share of the screen sharpening this pixel keeps (`motion_blur_keep`, post.wgsl): 1 but under motion blur.
var<private> SHARPEN_KEEP: f32 = 1.0;
// Bliss's chain's finish (`finish_picture` under `bliss_chain`), its numbers that are the same for the whole
// frame worked out once (`FinishK`): the sharpening finishes nine taps a pixel (`sharpen_display`), each of
// which worked out the Purkinje's two logs, the curve's white and the blood moon's cast again
// (postpass-cost 12-05). `finish_k` and `finish_bliss` are the old `finish_picture` branch split in two.
struct FinishK {
    expo: f32,
    purk: f32,
    night_fill: f32,
    fixed_: bool,
    white_curve: f32,
    keep: f32,
    tint: vec3<f32>,
}
fn finish_k() -> FinishK {
    let lb = VIEW_MEAN * BLISS_UNITS;
    let e = 0.18 / log2(2.5 * max(lb, 1e-6) + 1.045) * 0.62;
    let rod_e = bliss_rod_exposure();
    let purk = clamp(e * e, 0.0, 1.0) * clamp(rod_e / (1.0 + rod_e), 0.0, 1.0);
    // A blood moon's faint red cast over the night (ours, gameplay).
    let tint = mix(vec3(1.0), vec3(1.1, 0.88, 0.86), blood_moon() * 0.6 * (1.0 - smoothstep(-0.05, 0.15, scene.sun.y)));
    // The same denominator for every channel of all nine sharpening taps.
    let white = look_opt(OPT_HEJL_WHITE, 3.0);
    let a = 1.75 * white + 0.05;
    let curve = (white * a + 0.004) / (white * (a + 0.55) + 0.0491) - (0.0821 - 0.000633604888);
    // The overcast sky cuts the moon, pushing outdoor shadows below
    // the toe of the display curve. Use eased eye skylight for shelter.
    let night = (1.0 - smoothstep(-0.18, -0.02, scene.sun.y)) * smoothstep(0.38, 0.86, scene.frame_look.y);
    // Keep a clear moonlit shore readable as the storm clears. Only
    // compensate the additional light loss from clouds once it rains.
    let moon = 1.0 - dark_night_cover();
    let night_fill = select(night * mix(7.3, 10.5, rain_amount()) * mix(0.78, 1.0, moon), 0.0, in_liquid());
    return FinishK(look_opt(OPT_EXPOSURE, 1.0), purk, night_fill, fantasy_opt(OPT_EXPOSURE_FIXED) > 0.0, curve,
        hue_keep(), tint);
}
fn finish_bliss(c_in: vec3<f32>, k: FinishK) -> vec3<f32> {
    // Bliss's chain: exposed in `hdr_light`, its Purkinje, Hejl 2015, then 0.3 of saturation in
    // display space (composite11, composite12; Ronald's profile SATURATION 0.3).
    var x = max(c_in, vec3(0.0)) * k.expo;
    if !k.fixed_ {
        // `bliss_purkinje` with its frame's numbers given.
        let col = x * 0.389;
        let lum = dot(col, vec3(0.15, 0.3, 0.55));
        let rod_lum = dot(col, vec3(0.85, 0.7, 0.45)) * 200.0;
        let rod_curve = clamp(mix(1.0, rod_lum / (2.5 + rod_lum), k.purk), 0.0, 1.0);
        x = mix(lum * vec3(0.4, 0.7, 1.0) * 5.0, col, rod_curve) / 0.389;
        if k.night_fill > 0.0 {
            // Recover detail without raising black. The extra light rolls
            // off relative to highlights and softens the blue rod response.
            let y = luma(x);
            let fill = mix(x, vec3(y), 0.66);
            // Keep the toe steeper for moonlit surfaces. The rational
            // shoulder limits added energy on lanterns and bright rain.
            let shoulder = 28.0 * y;
            // Lift moonlit midtones relative to the shadow floor.
            let contrast = mix(0.68, 1.34, smoothstep(0.0003, 0.004, y));
            x += fill * (contrast * k.night_fill / (1.0 + shoulder * (1.0 + 0.24 * shoulder)));
        }
    }
    // `hejl_bliss` with its white and hue keep given.
    let v = x * 0.389 * 0.85;
    let a = 1.75 * v + vec3(0.05);
    let curve = (v * a + vec3(0.004)) / (v * (a + vec3(0.55)) + vec3(0.0491)) - vec3(0.0821 - 0.000633604888);
    var t = max(curve / k.white_curve, vec3(0.0));
    if k.keep > 0.0 {
        // Select the already evaluated channel corresponding to max(x).
        // Below the floor the reference evaluates the curve at 1e-6.
        let m = max(max(x.r, x.g), max(x.b, 1e-6));
        var mapped = select(select(t.b, t.g, x.g == m), t.r, x.r == m);
        if all(x < vec3(1e-6)) {
            let tiny = 1e-6 * 0.389 * 0.85;
            let b = 1.75 * tiny + 0.05;
            mapped = max(((tiny * b + 0.004) / (tiny * (b + 0.55) + 0.0491) - (0.0821 - 0.000633604888)) / k.white_curve, 0.0);
        }
        t = mix(t, mapped * x / m, k.keep);
    }
    if FINISH_SATURATE {
        t = bliss_saturate(t);
    }
    t *= k.tint;
    // Roll the brightest tinted highlights into display range together.
    // Unit slope at the knee keeps dimmer colours and contrast unchanged.
    let peak = max(t.r, max(t.g, t.b));
    if peak > 0.82 {
        let excess = peak - 0.82;
        t *= (0.82 + 0.18 * excess / (0.18 + excess)) / peak;
    }
    return clamp(t, vec3(0.0), vec3(1.0));
}

fn finish_picture(c_in: vec3<f32>) -> vec3<f32> {
    // Debug view 6 (`base:look_debug`): the night's rods as Bliss's chain sees this view: r the
    // Purkinje's strength, g the rods' mean / 0.08 (its cap), b the exposure / 2.
    if bliss_chain() && look_debug() == 6u {
        let lb = VIEW_MEAN * BLISS_UNITS;
        let e = 0.18 / log2(2.5 * max(lb, 1e-6) + 1.045) * 0.62;
        let rod_e = bliss_rod_exposure();
        let purk = clamp(e * e, 0.0, 1.0) * clamp(rod_e / (1.0 + rod_e), 0.0, 1.0);
        return vec3(purk, clamp(VIEW_ROD / 0.08, 0.0, 1.0), clamp(e * 0.5, 0.0, 1.0));
    }
    if remix_grade_old() {
        // The first Remix test grade: exposed in `chain_light`, the ACES curve at Hejl's input
        // scale, no Purkinje, no saturation.
        return aces_fit(max(c_in, vec3(0.0)) * look_opt(OPT_EXPOSURE, 1.0) * 0.389);
    }
    if remix_grade() {
        // The demo's grade: exposed and locally tonemapped in `chain_light` (`remix_light`), then
        // BakingLab's ACES, as Remix's final combine; no grading after it (the demo's is off).
        return aces_fitted(max(c_in, vec3(0.0)) * look_opt(OPT_EXPOSURE, 1.0), false);
    }
    if bliss_chain() {
        return finish_bliss(c_in, finish_k());
    }
    // The HDR world's morning twilight (the sun 0-7° under, in the east): dim land brought up after
    // the exposure, as Bliss's eye lifts its dim twilight land after its own (up to about 3x), where
    // ours took back a brighter twilight in the meter's square root (05:00 land luma 35 against
    // Bliss's 66 with Shader's pre-dawn blue; its runs shpr0/A/B, 11-06). Up to 2.35x: at 2.2 the
    // land came to 61 (Shader's shprJ6). 04:00 stays dark.
    var c = c_in;
    if scene.frame.x > 0.5 {
        let dawn = smoothstep(-0.13, -0.04, scene.sun.y) * (1.0 - smoothstep(0.0, 0.08, scene.sun.y)) * smoothstep(-0.2, 0.2, scene.sun.x);
        let dim = 1.0 - smoothstep(0.02, 0.15, luma(c));
        c *= 1.0 + 1.35 * dawn * dim * LAND_PIXEL;
    }
    // By day Timothy Lottes's curve (his published formula, GDC 2016; Complementary's settings:
    // contrast 1.05, mid-grey 0.25 in and out, peak 8) at exposure 1.3: black stays black (no toe
    // lift, which raised the black point and halved saturation: Colour 4-7) and the darks keep their
    // colour, where Hejl's toe crushed them. At night and under water Hejl's as before (nights
    // dark by design), blended as the sun comes up.
    let day = smoothstep(-0.05, 0.15, scene.sun.y) * select(1.0, 0.0, in_liquid());
    let night_t = hejl(max(c, vec3(0.0)) * exposure(), 3.0);
    var day_t = min(lottes(max(c, vec3(0.0)) * 1.3 * look_opt(OPT_EXPOSURE, 1.0)), vec3(1.0));
    // Or Hejl's 2015 curve by day (`base:look_curve` 1, the HDR world's default: Ronald's pick of
    // 11-05, "Hejl 2015", as in his Bliss settings): a real toe, so
    // the shade goes deep and the mids keep their colour, a long shoulder to white at 3.5.
    // Or AgX (`base:look_curve` 2): Blender's and Bliss's current default.
    // Only in the HDR world: without it the look stays as made (Lottes's), whatever the setting.
    let curve = select(0.0, fantasy_opt(OPT_CURVE), scene.frame.x > 0.5);
    if curve > 1.5 {
        day_t = agx(max(c, vec3(0.0)) * 0.55 * exposure() * look_opt(OPT_EXPOSURE, 1.0));
    } else if curve > 0.5 {
        // A floor under Hejl's toe, which takes everything under about 1% to black: there the
        // light at `HEJL_TOE` of itself, so deep shade keeps its colour (Bliss's near shade is a
        // dark blue, sRGB 19 39 65; ours went to 0 0 0 on Tester 2's calm noon, more fill light
        // didn't lift it, sh1b; at 0.15 the grass spot's darkest tenth was 17, at 0.25 24, today's
        // LDR 30, the land's middle and brights the same). Above about 0.1 the curve is Hejl's own.
        let x = max(c, vec3(0.0)) * exposure() * look_opt(OPT_EXPOSURE, 1.0);
        // Bliss's chain (its Hejl 2015 fit: 0.85 in, 1.75, white 3), its output taken as the
        // light itself with no gamma undone, at 0.389 of the light so mid-grey stays where it was:
        // deeper darks, steeper mids, a gentler shoulder that keeps bright leaf tops' colour (ours
        // undid the fit's baked-in gamma, so its darks sat on the toe floor and its brights went
        // pale; Look's reading of Bliss's source, 11-06).
        day_t = hejl_bliss(x);
    }
    var t = mix(night_t, day_t, day);
    // The HDR world's white balance by day (`base:look_white`): warmer, less blue (our land read
    // much bluer than Bliss's at every hour, red less blue -37 against -10 at noon: the gap sheet).
    if scene.frame.x > 0.5 {
        // Mostly with the sun part way up: at noon a quarter (the sky and the far haze stay blue,
        // as Bliss's).
        // At golden hour none of the extra, and less of the rest: it was a cast over the whole
        // view, land and sky alike, on top of the palette's own gold, and at the like-for-like
        // mc_forest vista the HDR picture's 18:00 came out warmth +63 on the land and +99 on the
        // sky where today's picture from the same palette had +17 and +33, Bliss's +14 and -21
        // (Shader's evening sheet, 11-06). A low sun's gold is the palette's, the haze's and the
        // mist's to give.
        // In mist the gold kept, more of it (Bliss's misty dawn is all gold, 181 of saturation and
        // +106 warmth; with the cut, ours fell from 174/+101 to 151/+88, gr5m): the low sun's gold
        // is the mist's light.
        let misty = smoothstep(0.02, 0.1, air_mist()) * (1.0 - rain_amount());
        let w = fantasy_opt(OPT_WHITE) * day * mix(1.0, 0.25, smoothstep(0.4, 0.75, scene.sun.y)) * mix(1.0 - 0.7 * golden(), 1.0 + 0.6 * golden(), misty);
        // On the land only: on the sky it took the blue out of the horizon band at 08:00
        // (Shader's spot C rows, 11-06).
        let wl = w * LAND_PIXEL;
        t *= vec3(1.0 + 0.08 * wl, 1.0, 1.0 - 0.14 * wl);
    }
    // Only true darks go cool (most daylit ground is mid-tone and keeps its color).
    let lights = smoothstep(0.02, 0.22, luma(t));
    let shade = mix(vec3(0.975, 0.99, 1.03), vec3(0.92, 0.96, 1.10), golden());
    t *= mix(shade, mix(vec3(1.0), vec3(1.12, 1.0, 0.82), golden()), lights);
    // The HDR world by day: sunlit foliage and grass toward a leaf-top yellow, as Bliss's grade
    // (its lit leaf tops olive-yellow, red about equal to green, where ours were green at red 0.4 of
    // green: the vista from above, 11-06). Only what is green (water, haze, grey bark, sand and stone
    // keep their colour; on all the land it cast sepia over lakes and sand), and a green pixel stays
    // green, its red at most 0.95 of its green (grass between the crowns went straw-tan).
    if scene.frame.x > 0.5 {
        let l = luma(t);
        let k = day * (1.0 - rain_amount());
        // Green leading red as well: terracotta, sand and cream stone have more green than blue too,
        // and went pale yellow (our mesa's red bands, the nave's orange floor).
        let leafy_px = smoothstep(0.0, 0.08, (t.g - t.b) / max(l, 1e-4) * 0.5) * smoothstep(0.0, 0.04, (t.g - t.r) / max(l, 1e-4));
        let hi = smoothstep(0.06, 0.3, l) * k * split_warm() * LAND_PIXEL * leafy_px;
        let was_green = t.g > t.r;
        var warm = mix(t, vec3(l) * vec3(1.35, 1.08, 0.45), hi);
        if was_green {
            warm.r = min(warm.r, max(t.r, warm.g * 0.95));
        }
        t = warm;
    }
    // The near-black loses some colour: at night 60 % of it (a dim light's hue was pushed to a
    // saturated blue), by day a quarter below a tenth of luminance (Complementary's).
    let dim = luma(t);
    let keep = mix(0.4 + 0.6 * smoothstep(0.0, 0.05, dim), 0.75 + 0.25 * smoothstep(0.0, 0.1, dim), day);
    t = mix(vec3(dim), t, keep);
    // By day 1.2 of saturation after the curve (Colour 9; 1.07, Complementary's, read pale here).
    let y = luma(t);
    // In the HDR world 0.8 of it (its curve keeps more colour; at 1.2 the noon land measured 131
    // of saturation against Bliss's 75: the gap sheets, 11-05).
    // In the HDR world it follows the sun: 0.95 of it with the sun under about 17° (with the far
    // haze's gold, 1.12 overshot dawn: 222 against Bliss's 181), 0.78 of
    // it from about 48° (the match checkpoints: 08:00 100 and noon 89 against Bliss's 72 and 75).
    // With a high sun 0.62 (the like-for-like scene, Ley lines' mc_forest vista: at 0.78 the land
    // measured 97-101 against Bliss's 72-75 at 08:00 and noon, with Minecraft's own textures and
    // leaf colours as much: the grade's, not the art's; the sweep gr1 put 0.8 of it on Bliss's).
    // With a low sun 0.95 in mist (a gold dawn mist's colour) but 0.75 in clear air: on a clear
    // evening the land at 17:00 and 18:00 measured 139-153 of saturation against Bliss's 56-84
    // (mc_forest, gr4), where Bliss's misty mornings run 181.
    let low_sat = mix(0.75, 0.95, smoothstep(0.02, 0.1, air_mist()));
    // In Bliss's own world (imported block for block) the land with the sun 30-55° up came out
    // grey-green at the cut tuned on the test world (0.62 at noon): land saturation 52 against
    // Bliss's 72 at 08:00, 61 against 92 at noon, where 17:00 matched (75 against 83). A quarter
    // more there (the canopy sweep cs1: x1.25 took 08:00 to 67, noon to 78), as it was with the sun
    // under about 20°.
    let sat = 1.2 * look_knob(OPT_SATURATION) * select(1.0, mix(low_sat, 0.85, smoothstep(0.38, 0.55, scene.sun.y)), scene.frame.x > 0.5);
    if scene.frame.x > 0.5 && curve > 0.5 && curve < 1.5 {
        // With Bliss's chain, its +30 % of colour in display space by day, in place of ours.
        let g = pow(max(t, vec3(0.0)), vec3(1.0 / 2.2));
        let gy = dot(g, vec3(0.299, 0.587, 0.114));
        // `look_saturation` scales the colour (0: grey), as `sat` does in our own chain.
        t = pow(max(vec3(gy) + (g - vec3(gy)) * (1.0 + 0.3 * day) * look_knob(OPT_SATURATION), vec3(0.0)), vec3(2.2));
    } else {
        t = max(mix(vec3(y), t, mix(1.0, sat, day)), vec3(0.0));
    }
    // A cool floor so the night is never pure black; by day black stays black.
    t += (vec3(1.0) - t) * vec3(0.0018, 0.002, 0.0034) * (1.0 - day);
    // A storybook night (`base:look_storybook`): dim colours slide toward a blue-grey, as the eye's
    // rods take over (Purkinje; Photon's, 0.05 × its setting), firelight kept: warm pixels, whose
    // red outweighs their blue, keep their colour.
    let dim_px = 1.0 - smoothstep(0.02, 0.16, luma(t));
    let warm = smoothstep(-0.02, 0.06, t.r - t.b);
    let rods = clamp(fantasy_opt(OPT_STORYBOOK), 0.0, 1.0) * (1.0 - day) * dim_px * (1.0 - warm) * 0.45;
    t = mix(t, vec3(luma(t)) * vec3(0.84, 0.95, 1.18), rods);
    // A blood moon's faint red cast over the night.
    t *= mix(vec3(1.0), vec3(1.1, 0.88, 0.86), blood_moon() * 0.6 * (1.0 - day));
    return clamp(t, vec3(0.0), vec3(1.0));
}
