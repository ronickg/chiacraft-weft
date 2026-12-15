// chiacraft's screen effects' frame: the engine's post.wgsl with look.wgsl in front (as every file of
// the pack), so the effects' last pass can finish the HDR world's picture (`finish_picture`). Kept in step with
// crates/engine/assets/shaders/post.wgsl.
// Screen effects: each active effect is one full screen pass over the previous result.

// The effect's half-size image (`p.low`) at `uv`, filtered; zeros when it has none.
fn post_low_at(p: PostPixel, uv: vec2<f32>) -> vec4<f32> {
    if p.low == 0u {
        return vec4(0.0);
    }
    return textureSampleLevel(textures[render_target(p.low - 1u)], linear_clamp, uv, 0.0);
}

// The half-size image at this pixel, from its four nearest texels weighted by how near their
// depth is to this pixel's, so it doesn't bleed across a silhouette (Photon's and Unity's
// half-resolution volumetrics).
fn post_low_upsampled(p: PostPixel) -> vec4<f32> {
    if p.low == 0u {
        return vec4(0.0);
    }
    let low = textures[p.low - 1u];
    let dims = vec2<i32>(textureDimensions(low));
    let f = p.uv * vec2<f32>(dims) - 0.5;
    let base = vec2<i32>(floor(f));
    let t = fract(f);
    let here = length(post_position(p, p.uv));
    var sum = vec4(0.0);
    var weight = 0.0;
    for (var j = 0; j < 4; j++) {
        let o = vec2(j % 2, j / 2);
        let at = clamp(base + o, vec2(0), dims - 1);
        let bil = mix(1.0 - t.x, t.x, f32(o.x)) * mix(1.0 - t.y, t.y, f32(o.y));
        let uv = (vec2<f32>(at) + 0.5) / vec2<f32>(dims);
        let there = length(post_position(p, uv));
        let w = bil / (0.02 + abs(there - here) / max(here, 1.0)) + 1e-5;
        sum += textureLoad(low, at, 0) * w;
        weight += w;
    }
    return sum / weight;
}

// The image so far anywhere else (blur, waves).
fn scene_at(p: PostPixel, uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(textures[render_target(p.scene)], linear_clamp, uv, 0.0);
}

// The world's depth at `uv` (reverse Z: 0 where nothing was drawn, the sky). Read texel by texel,
// as not every GPU filters depth.
fn post_depth(p: PostPixel, uv: vec2<f32>) -> f32 {
    // By the depth's own size: under an upscaler the effects run at the screen's, the depth at
    // the world's (`Post::set_upscale`).
    let size = vec2<i32>(textureDimensions(textures[render_target(p.depth)]));
    let at = clamp(vec2<i32>(uv * vec2<f32>(size)), vec2(0), size - vec2(1));
    return textureLoad(textures[render_target(p.depth)], at, 0).r;
}

// Where the world is at `uv`, camera relative (blocks); the sky (depth 0) is very far that way.
fn post_position(p: PostPixel, uv: vec2<f32>) -> vec3<f32> {
    let d = max(post_depth(p, uv), 1e-7);
    let ndc = vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    let w = scene.inv_view_proj * ndc;
    return w.xyz / w.w;
}

// How much of the sharpening on the way to the screen this pixel keeps under motion blur
// (new-settings, 12-05): the effects run merged in one pass, and the sharpening reads the picture
// from before them (`first.scene`), so it put back the detail the blur had taken (ns_motion: the
// strip's cobble as sharp blurred as not). Gone where the blur spreads over 3 px; 1 with it off.
// The way each pixel moved as `post/motion_blur.wgsl` finds it.
fn motion_blur_keep(p: PostPixel) -> f32 {
    let strength = min(fantasy_opt(OPT_MOTION_BLUR), 2.0) * 0.5;
    if strength <= 0.0 || scene.rt.x > 2.5 || scene.taa.z < 0.5 {
        return 1.0;
    }
    let at = post_position(p, p.uv);
    let then = scene.taa_prev * vec4(at, 1.0);
    if then.w <= 0.0 {
        return 1.0;
    }
    let was = vec2(then.x / then.w * 0.5 + 0.5, 0.5 - then.y / then.w * 0.5);
    let px = length((p.uv - was) * p.size) * 0.5 * strength * smoothstep(1.5, 3.0, length(at));
    return 1.0 - smoothstep(0.5, 3.0, min(px, 32.0 * p.size.y / 1080.0));
}

// The same for the depth of field (dof-sharpen, 12-05): the sharpening read the picture from before
// it too and put back what it blurred (the lens sheet: strong against off, no difference). Its circle
// of confusion as `post/dof.wgsl` works it out (focal 1.9, f-stop 2.8, focus on the view's middle,
// at most 15 px of the width); the sharpening gone where it spreads over 3 px.
fn dof_sharpen_keep(p: PostPixel) -> f32 {
    if fantasy_opt(OPT_DOF) <= 0.0 || scene.rt.x > 2.5 {
        return 1.0;
    }
    let f = 1.9 / 100.0;
    let aperture = 1.9 / 2.8;
    let lock = fantasy_opt(OPT_FOCUS_DISTANCE);
    let plane = lock > 0.0 || fantasy_opt(OPT_CINEMATIC_BOKEH) > 0.5;
    var focus = lock;
    if lock <= 0.0 {
        focus = 100000.0;
        if post_depth(p, vec2(0.5)) > 0.0 {
            focus = max(length(post_position(p, vec2(0.5))), 0.05);
        }
    }
    focus = max(focus, f * 2.0);
    var z = 100000.0;
    let depth = post_depth(p, p.uv);
    if plane {
        // Match the flat focal plane in post/dof.wgsl.
        z = max(0.05, 1.0 / max(1e-5, scene.inv_view_proj[2].w * depth + scene.inv_view_proj[3].w));
    } else if depth > 0.0 {
        z = max(length(post_position(p, p.uv)), 0.05);
    }
    let k = clamp(look_opt(OPT_DOF_STRENGTH, 1.0), 0.25, 2.0);
    let coc = min(abs(aperture * f * (z - focus)) / (z * (focus - f)) * k, 15.0 * k / p.size.x) * p.size.x;
    return 1.0 - smoothstep(0.5, 3.0, coc);
}

struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) pass_index: u32,
    @location(2) @interpolate(flat) fog_weights: vec2<f32>,
    @location(3) @interpolate(flat) mist_power: vec4<f32>,
    @location(4) @interpolate(flat) mist_edge: vec4<f32>,
    @location(5) @interpolate(flat) mist_screen: vec4<f32>,
}

@vertex
fn vs(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VOut {
    let p = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    var out: VOut;
    out.clip = vec4(p * 2.0 - 1.0, 0.0, 1.0);
    out.uv = vec2(p.x, 1.0 - p.y);
    out.pass_index = ii;
    out.fog_weights = fog_weights();
    let mist = mist_lamps(passes[ii]);
    out.mist_power = mist.power;
    out.mist_edge = mist.edge;
    out.mist_screen = mist.screen;
    return out;
}

// One effect, or with `pad` > 0 that many in a row on this pixel (`packs::merge_effects`), each
// on the color the one before left; only the first sees the image's alpha.
@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    post_fog_weights = in.fog_weights;
    look_init();
    let first = passes[in.pass_index];
    // Scaled up by `core:upscaler`'s filter when the world is drawn smaller (`world_upscaled`).
    var color = world_upscaled(first.scene, in.uv, in.clip.xy, scene.upscale.x);
    let count = max(first.pad, 1u);
    for (var k = 0u; k < count; k++) {
        let pass_ = passes[in.pass_index + k];
        let px = PostPixel(in.uv, color, pass_.strength, pass_.time, pass_.size, first.scene, pass_.depth, pass_.low);
        // The world image's alpha (the water's mask) passed on, so the contact shadows run behind the
        // reflections too; opaque out of the last effect (`last`), as the engine's `fs`.
        // Measuring pin `base:look_post_cost` (slot 185) 1-12: this pass's k-th effect left out.
        if post_cost() != k + 1u {
            color = vec4(post_apply(pass_.slot, px).rgb, select(color.a, 1.0, pass_.last != 0u));
        } else {
            color = vec4(color.rgb, select(color.a, 1.0, pass_.last != 0u));
        }
    }
    // Post::draw flags only the final effect. Keep the display transform
    // outside the dispatch loop so no other effect carries its live state.
    // The separate upscaling copy has spare == 0 and passes through.
    let pass_ = passes[in.pass_index + (count - 1u)];
    let px = PostPixel(in.uv, color, pass_.strength, pass_.time, pass_.size, first.scene, pass_.depth, pass_.low);
    if (pass_.spare & 1u) == 1u && scene.frame.x > 0.5 && scene.rt.x < 2.5 && post_cost() == 24u {
        // Pin 24: the picture left unfinished (the pass's least: its effects alone).
        color = vec4(clamp(color.rgb, vec3(0.0), vec3(1.0)), 1.0);
    } else if (pass_.spare & 1u) == 1u && scene.frame.x > 0.5 && scene.rt.x < 2.5 {
        SHARPEN_KEEP = min(motion_blur_keep(px), dof_sharpen_keep(px));
        if bliss_chain() && !remix_grade() {
            // Bliss's order: the curve first, then the sharpening on display values.
            var lit = color.rgb;
            if post_cost() != 21u {
                lit = hdr_light(color.rgb, in.uv, pass_);
            }
            if post_cost() == 20u {
                color = vec4(clamp(finish_picture(lit), vec3(0.0), vec3(1.0)), 1.0);
            } else if post_cost() == 22u {
                color = vec4(clamp(lit, vec3(0.0), vec3(1.0)), 1.0);
            } else {
                // One nine-tap kernel for either order of the two effects.
                let saturate_last = sharpen_first();
                FINISH_SATURATE = !saturate_last;
                var sharp = sharpen_display(first.scene, in.uv, lit, finish_picture(lit));
                FINISH_SATURATE = true;
                if saturate_last {
                    sharp = clamp(bliss_saturate(sharp), vec3(0.0), vec3(1.0));
                }
                color = vec4(sharp, 1.0);
            }
        } else {
            color = vec4(finish_picture(hdr_light(color.rgb + sharpen_delta(first.scene, in.uv), in.uv, pass_)), 1.0);
        }
        if post_cost() != 23u {
            color = vec4(output_dither(color.rgb, in.clip.xy), 1.0);
        }
        // Debug view 10: the clouds' shadow map itself (r through, as grey) on the screen's left
        // square, north up; red where the ground below the camera reads it.
        if look_debug() == 10u && scene.cloud_shadow.x > 0.5 {
            let sq = vec2(in.uv.x * 16.0 / 9.0, in.uv.y);
            if sq.x <= 1.0 {
                let t = textures[u32(scene.cloud_shadow.x) - 1u];
                let v = textureSampleLevel(t, linear_clamp, sq, 0.0).r;
                let me = cloud_shadow_uv(vec3(0.0, -scene.eye.y + 64.0, 0.0));
                let dot_ = select(0.0, 1.0, length(sq - me) < 0.006);
                color = vec4(mix(vec3(v), vec3(1.0, 0.0, 0.0), dot_), 1.0);
            }
        }
        // Debug view 13: the sky's two averages as Bliss's debug capture reads its own (bliss_tex4,
        // 11-25), in its units (ours / 0.122): left the clouds' and fog's sky light (frame look texel 5,
        // its skyGroundCol / 30, the sky straight down; / 0.122 is not its unit any more), right the cloudy one the land is lit by (texel 4, its
        // averageSkyCol_Clouds / 30 after its normalize), each 64 px square at 270 px down,
        // coded (log2(v) + 24) / 28 per channel through the screen's sRGB.
        if (look_debug() == 13u || look_debug() == 14u) && scene.frame_look.x > 0.5 {
            let q = in.clip.xy;
            if q.y >= 270.0 && q.y < 334.0 && q.x < 132.0 && (q.x < 64.0 || q.x >= 68.0) {
                let t = textures[u32(scene.frame_look.x) - 1u];
                let v = select(textureLoad(t, vec2(4, 0), 0).rgb, textureLoad(t, vec2(5, 0), 0).rgb, q.x < 64.0) / 0.122;
                let e = clamp((log2(max(v, vec3(1e-12))) + 24.0) / 28.0, vec3(0.0), vec3(1.0));
                color = vec4(select(pow((e + 0.055) / 1.055, vec3(2.4)), e / 12.92, e <= vec3(0.04045)), 1.0);
            }
            // Swatches 3-5 as Bliss's capture 2: texels 6-8 (the map's clouds alone, fog alone,
            // their alphas), log-coded like the others, 68 px apart.
            if q.y >= 270.0 && q.y < 334.0 && q.x >= 136.0 && q.x < 336.0 && (q.x - 136.0) % 68.0 < 64.0 {
                let t = textures[u32(scene.frame_look.x) - 1u];
                let v = textureLoad(t, vec2(6 + i32((q.x - 136.0) / 68.0), 0), 0).rgb;
                let e = clamp((log2(max(v, vec3(1e-12))) + 24.0) / 28.0, vec3(0.0), vec3(1.0));
                color = vec4(select(pow((e + 0.055) / 1.055, vec3(2.4)), e / 12.92, e <= vec3(0.04045)), 1.0);
            }
            // Swatches 6-8 as Bliss's capture 3 (11-26): our own units, raw: the land's sun
            // (`land_sun`, Bliss's lightSourceColor texel), the clouds' sky light (texel 5, its
            // skyGroundCol), the land's shade fill (texel 4, its averageSkyCol_Clouds), from x 476.
            // Swatch 9 (11-26), at x 680: the map clouds' sky light alone (texel 9), as swatch 3 (Bliss's capture 4).
            if q.y >= 270.0 && q.y < 334.0 && q.x >= 680.0 && q.x < 744.0 {
                let t = textures[u32(scene.frame_look.x) - 1u];
                let v = textureLoad(t, vec2(9, 0), 0).rgb;
                let e = clamp((log2(max(v, vec3(1e-12))) + 24.0) / 28.0, vec3(0.0), vec3(1.0));
                color = vec4(select(pow((e + 0.055) / 1.055, vec3(2.4)), e / 12.92, e <= vec3(0.04045)), 1.0);
            }
            if q.y >= 270.0 && q.y < 334.0 && q.x >= 476.0 && q.x < 680.0 && (q.x - 476.0) % 68.0 < 64.0 {
                let t = textures[u32(scene.frame_look.x) - 1u];
                let k = i32((q.x - 476.0) / 68.0);
                let moon_k = moon_strength() * mix(1.0, 0.12, smoothstep(0.5, 1.0, blood_moon()));
                var v = land_sun(normalize(scene.sun.xyz), moon_k);
                if k == 1 {
                    v = textureLoad(t, vec2(5, 0), 0).rgb;
                } else if k == 2 {
                    v = textureLoad(t, vec2(4, 0), 0).rgb;
                }
                let e = clamp((log2(max(v, vec3(1e-12))) + 24.0) / 28.0, vec3(0.0), vec3(1.0));
                color = vec4(select(pow((e + 0.055) / 1.055, vec3(2.4)), e / 12.92, e <= vec3(0.04045)), 1.0);
            }
        }
        // Debug view 30 (the night split, gap row 38): what the exposure meters. Left a 64 px
        // square at 270 px down: the eased mean the grade takes (the exposure texel's g); beside
        // it the inset (480 x 270 at the top left): the luma of the picture the meter reads (the
        // bloom pyramid's widest up level: the TAA output, blurred, before the post effects).
        // Both coded (log2(v) + 24) / 28 as grey through the screen's sRGB.
        if look_debug() == 30u {
            let q = in.clip.xy;
            var v = -1.0;
            if q.y >= 270.0 && q.y < 334.0 && q.x < 64.0 && pass_.exposure != 0u {
                v = textureLoad(textures[render_target(pass_.exposure - 1u)], vec2(0, 0), 0).g;
            }
            if q.x < 480.0 && q.y < 270.0 && pass_.bloom != 0u {
                v = max(luma(bloom_tap(pass_.bloom - 1u, q / vec2(480.0, 270.0))), 0.0);
            }
            if v >= 0.0 {
                let e = clamp((log2(max(v, 1e-12)) + 24.0) / 28.0, 0.0, 1.0);
                color = vec4(vec3(select(pow((e + 0.055) / 1.055, 2.4), e / 12.92, e <= 0.04045)), 1.0);
            }
        }
    }
    return color;
}

// An effect's own half-size image (`shaders/post_low/<name>.wgsl`), drawn before the effects: the
// world's image and depth as the effects see them, at a quarter of the pixels (chiacraft).
@fragment
fn fs_low(in: VOut) -> @location(0) vec4<f32> {
    let pass_ = passes[in.pass_index];
    let color = textureSampleLevel(textures[render_target(pass_.scene)], linear_clamp, in.uv, 0.0);
    let px = PostPixel(in.uv, color, pass_.strength, pass_.time, pass_.size, pass_.scene, pass_.depth, 0u);
    return post_low(pass_.slot, px);
}

// Per-source factors are constant across the fullscreen triangle.
// Six bits per light from client::flames hold the blocked fraction,
// even when the emitter is behind the camera. Older engines send zero.
struct MistLamps {
    power: vec4<f32>,
    edge: vec4<f32>,
    screen: vec4<f32>,
}

fn mist_lamps(pass_: Pass) -> MistLamps {
    var lamps: MistLamps;
    // Both fog passes use slot zero and leave strength at its default.
    if pass_.slot == 0u && pass_.strength == 0.0 && !DRY && lamp_mist_on()
        && scene.rt.x <= 1.5 && local_rain() > 0.0 {
        let count = min(4u, u32(local_lamp_count()));
        for (var i = 0u; i < count; i++) {
            let lamp = local_lamp(i);
            let blocked = (u32(scene.flame_info.w) >> (6u * i)) & 63u;
            let level = floor(lamp.w) / 15.0;
            let range = length(lamp.xyz);
            let fade = 1.0 - smoothstep(11.0, 16.0, range);
            lamps.power[i] = level * level * lamp_weight(i) * fade * (f32(63u - blocked) / 63.0);
            // Only the depth directly under the bulb is shared. The
            // receiver and the visible length of the ray vary per pixel.
            let clip = scene.view_proj * vec4(lamp.xyz, 1.0);
            if lamps.power[i] > 0.0 && clip.w > 0.001 {
                let ndc = clip.xy / clip.w;
                let edge = 1.0 - smoothstep(0.80, 1.0, max(abs(ndc.x), abs(ndc.y)));
                if edge > 0.0 {
                    let uv = ndc * vec2(0.5, -0.5) + 0.5;
                    let gap = range - length(view_rel(uv, pass_));
                    lamps.edge[i] = edge;
                    lamps.screen[i] = 1.0 - smoothstep(0.88, 1.8, gap);
                }
            }
        }
    }
    return lamps;
}

// A broad rain halo belongs to the air, including rays through
// leaves that terminate on the sky. Integrate it once at the chosen
// fog resolution. The world pass retains the local voxel shadows.
fn shower_light(rel: vec3<f32>, in: VOut) -> vec3<f32> {
    let power = in.mist_power;
    if DRY || !lamp_mist_on() || scene.rt.x > 1.5 || !land_from_sky() || local_rain() <= 0.0 {
        return vec3(0.0);
    }
    let count = min(4u, u32(local_lamp_count()));
    let rain = local_rain() * rain_fog_at(scene.eye.y) * (1.0 - cave_k())
        * smoothstep(0.1, 0.75, scene.frame_look.y) * fog_strength();
    if !any(power > vec4(0.0)) || rain <= 0.0 {
        return vec3(0.0);
    }
    let depth = max(length(rel), 0.001);
    let dir = rel / depth;
    var light = 0.0;
    for (var i = 0u; i < count; i++) {
        if power[i] <= 0.0 {
            continue;
        }
        let at = local_lamp(i).xyz;
        let centre = dot(at, dir);
        let radius2 = 16.0;
        let d2 = max(0.0, dot(at, at) - centre * centre);
        if d2 >= radius2 || centre <= -4.0 || centre >= depth + 4.0 {
            continue;
        }
        // The volume can overlap the ray even with the bulb outside
        // the frustum. Let only the depth estimate depend on screen UV.
        let range = length(at);
        let fallback = 0.46 * smoothstep(-3.0, 0.0, depth - range);
        let visible = mix(fallback, in.mist_screen[i], in.mist_edge[i]);
        if visible <= 0.0 {
            continue;
        }
        // Integrate a softened inverse-square falloff analytically,
        // clipping the segment at both the eye and the opaque depth.
        let span = sqrt(radius2 - d2);
        let a = max(-centre, -span);
        let b = min(depth - centre, span);
        let inv = inverseSqrt(0.8 + d2);
        // Angle between (1, a*inv) and (1, b*inv). atan2 keeps the
        // correct quadrant for a segment straddling the closest point.
        let integral = atan2(max(0.0, b - a) * inv, 1.0 + a * b * inv * inv) * inv;
        let p = dir.xz * clamp(centre, 0.0, depth) - at.xz;
        let density = 1.0 + 0.23 * fire_noise2(p * 0.5 - scene.weather_flow.xy * 0.15, 157u);
        let radial = 1.0 - d2 / radius2;
        light += power[i] * visible * density * radial * radial * integral;
    }
    return bliss_block_light(vec3(0.9)) * min(0.034 * rain, 0.06) * (light / (1.0 + 0.18 * light));
}

// The one fog (`one_fog`: Bliss's fog and air) over the world's image, before temporal
// anti-aliasing (the engine's pass before TAA, run while `core:ground_map` is on): marched once per
// pixel to the depth there (the nearest surface, water's too; the sky to the march's far end). In
// the world's and the sky's shaders each fragment drawn marched them, overdraw and what is seen
// through included: about 3 ms at the 06:00 vista on the PC (lst_knobs, 11-24). Jittered per pixel
// as before, so TAA still blends the steps.
@fragment
fn fs_pre_taa(in: VOut) -> @location(0) vec4<f32> {
    post_fog_weights = in.fog_weights;
    let pass_ = passes[in.pass_index];
    let px = vec2<i32>(in.clip.xy);
    let color = textureLoad(textures[render_target(pass_.scene)], px, 0);
    let dbg = look_debug();
    // Debug views 7, 11 and 12 show the clouds without the fog.
    if !fog_pass_enabled() || dbg == 7u || dbg == 11u || dbg == 12u {
        return color;
    }
    // Upsampling only reads depth and prepared fog. The palette and water
    // state are only needed by the pass that actually marches the ray.
    if pass_.low != 0u && dbg != 3u && dbg != 4u && dbg != 5u {
        let f = fog_from_half(px, pass_);
        if f.a >= 0.0 {
            return vec4(color.rgb * f.a + f.rgb, color.a);
        }
        // A thin silhouette may have no representative coarse sample.
        // Use the same full-resolution ray and mist as fog_res 1 there.
    }
    look_init();
    let rel = cloud_fog_span(in.uv, pass_);
    let fogged = one_fog(color.rgb, rel);
    if dbg == 3u || dbg == 4u || dbg == 5u {
        return vec4(fogged, color.a);
    }
    return vec4(fogged + shower_light(rel, in), color.a);
}

fn fog_pass_enabled() -> bool {
    return !in_liquid() && open_sky() && scene.rt.x <= 2.5 && fog_cost() != 6u && one_fog_on();
}

// The one fog at half size each way (`core:fog_res` 2, effects-cost 12-05; Bliss's VL_RENDER_RESOLUTION 0.5,
// its default, method only): each half-size pixel marched for the top-left pixel of its 2 x 2, rgb what the
// fog adds and a what it lets through (`one_fog_parts`), for `fs_pre_taa` to bring up by depth. A quarter of
// the regular marches, plus full-resolution repairs at depth discontinuities.
@fragment
fn fs_pre_taa_half(in: VOut) -> @location(0) vec4<f32> {
    post_fog_weights = in.fog_weights;
    if !fog_pass_enabled() {
        return vec4(0.0, 0.0, 0.0, 1.0);
    }
    look_init();
    let pass_ = passes[in.pass_index];
    let full = vec2<i32>(textureDimensions(textures[render_target(pass_.depth)]));
    let at = min(vec2<i32>(in.clip.xy) * 2, full - vec2(1));
    let uv = (vec2<f32>(at) + 0.5) / vec2<f32>(full);
    let rel = cloud_fog_span(uv, pass_);
    // Decimating the full-size jitter sequence produces a visible grid
    // in bright mist. Stratify in the actual march grid instead.
    let px = floor(in.clip.xy) + 5.588238 * scene.frame.w;
    let fog = one_fog_parts(rel, px);
    return vec4(fog.rgb + shower_light(rel, in), fog.a);
}

// Interpolate between coarse rays centred at even full-resolution pixels.
// A separable tent also filters the jitter at the ray centres themselves,
// so alternating pixels don't retain the full variance of a single ray.
// Exclude unrelated depths, especially sky behind a leaf or a thin trunk.
fn fog_from_half(px: vec2<i32>, pass_: Pass) -> vec4<f32> {
    let half = textures[render_target(pass_.low - 1u)];
    let dt = textures[render_target(pass_.depth)];
    let edge = vec2<i32>(textureDimensions(half)) - vec2(1);
    let c = px / 2;
    let a = max(c - vec2(1), vec2(0));
    let b = min(c + vec2(1), edge);
    let phase = vec2<f32>(px % vec2(2));
    let wx = vec3(0.25 - 0.25 * phase.x, 0.5, 0.25 + 0.25 * phase.x);
    let wy = vec3(0.25 - 0.25 * phase.y, 0.5, 0.25 + 0.25 * phase.y);
    let d = textureLoad(dt, px, 0).r;
    var sum = vec4(0.0);
    var support = 0.0;
    let rows = vec3(a.y, c.y, b.y);
    for (var i = 0u; i < 3u; i++) {
        let l = vec2(a.x, rows[i]);
        let m = vec2(c.x, rows[i]);
        let r = vec2(b.x, rows[i]);
        let depths = vec3(textureLoad(dt, l * 2, 0).r, textureLoad(dt, m * 2, 0).r,
                          textureLoad(dt, r * 2, 0).r);
        let delta = abs(depths - vec3(d)) / max(d, 1e-7);
        let similarity = vec3(1.0) - smoothstep(vec3(0.01), vec3(0.08), delta);
        let sky = depths <= vec3(1e-7);
        let weights = wx * wy[i] * select(select(similarity, vec3(0.0), sky),
                                          select(vec3(0.0), vec3(1.0), sky), d <= 1e-7);
        support += dot(weights, vec3(1.0));
        sum += textureLoad(half, l, 0) * weights.x + textureLoad(half, m, 0) * weights.y
             + textureLoad(half, r, 0) * weights.z;
    }
    // Negative transmission requests the original full-resolution ray.
    if support < 0.05 {
        return vec4(0.0, 0.0, 0.0, -1.0);
    }
    return sum / support;
}

// Where the front is only a cloud, the fog marched to what stands behind it (Bliss: its clouds have
// no depth, the air is marched to the solid world or the sky's end and the clouds go under it,
// `vl = clouds · fog.a + fog`): the sky's span where only sky is behind, the land's distance where
// land is. As made (`base:look_fog_cloud_span` 2) a pixel with 0.5 % of cloud was marched to the
// cloud (300-2000 blocks) and the sky beside it to 1500 with another estimate: an edge along the
// cover line, the noon disc's (bliss_source_diff row 2, 11-28). The clouds keep their depth for TAA.
fn cloud_fog_span(uv: vec2<f32>, pass_: Pass) -> vec3<f32> {
    let front = view_depth(uv, pass_);
    let rel = view_from_depth(uv, front);
    if look_opt(OPT_FOG_CLOUD_SPAN, 1.0) > 1.5 || scene.soft_clouds.x < 0.5 || scene.behind.z < 0.5 {
        return rel;
    }
    let size = vec2<i32>(textureDimensions(textures[render_target(u32(scene.behind.y))]));
    let at = clamp(vec2<i32>(uv * vec2<f32>(size)), vec2(0), size - vec2(1));
    let d = textureLoad(textures[render_target(u32(scene.behind.y))], at, 0).r;
    // Unchanged opaque depth gives exactly the same reconstructed point.
    // No cloud coverage taps or second unprojection can extend that ray.
    if front == d && d > 1e-7 {
        return rel;
    }
    let cover = cloud_drawn_at(uv);
    if cover <= 0.0 {
        return rel;
    }
    var behind: vec3<f32>;
    if d <= 1e-7 {
        behind = normalize(rel) * MIST_MARCH_FAR;
    } else {
        let w = scene.inv_view_proj * vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
        behind = w.xyz / w.w;
        // Water and anything drawn after the copy keep their own depth.
        if length(behind) <= length(rel) + 1.0 {
            return rel;
        }
    }
    // Within and above the deck the first cloudy surface bounds the
    // fog march. The sky uses a sentinel distance which one_fog_parts
    // expands to the far plane. Expand it BEFORE interpolating, or the
    // first downward pixel suddenly loses kilometres of atmosphere.
    if scene.eye.y > BC_L0 && land_from_sky() {
        let dir = normalize(rel);
        let above = smoothstep(BC_L0, BC_L0 + 0.5 * BC_WIDTH, scene.eye.y);
        let down = smoothstep(0.0, 0.09, -dir.y);
        let opaque = smoothstep(0.35, 0.98, cover);
        let ground = select(length(behind), sky_march_span(), d <= 1e-7);
        let surface = min(ground, length(rel));
        var span = mix(ground, surface, above * down * opaque);
        // At grazing angles the depth proxy for the cloud's middle
        // diverges. Moisture along the ray limits visibility first.
        let layer = smoothstep(BC_L0, BC_L0 + 54.0, scene.eye.y)
            * (1.0 - smoothstep(BC_L1 - 65.0, BC_L1, scene.eye.y));
        let horizon = layer * smoothstep(0.1, 0.95, rain_amount())
            * (1.0 - smoothstep(0.025, 0.19, abs(dir.y)));
        span = mix(span, min(ground, 320.0), horizon * opaque);
        // Inside the deck there is no unique front plane. Stop the air
        // pass within the local cloud column when it is opaque. Otherwise
        // fog below projects distant terrain silhouettes through its roof.
        let inside = above * (1.0 - smoothstep(BC_TOWER_BASE - 36.0, BC_TOWER_BASE, scene.eye.y));
        span = mix(span, min(span, 0.5 * BC_WIDTH), inside * opaque);
        return dir * span;
    }
    return behind;
}

// Whether the clouds' pass drew at `uv` (any cloud there): Bliss's gather (`bliss_cloud_gather`,
// `sky.wgsl`) reads the trace's texel under the pixel and its four diagonal neighbours, so it
// draws (and writes its depth) one texel past where a bilinear read still finds none. Tested by one
// bilinear read, that ring round every cloud was marched only to the cloud's depth, not the sky's
// far end, and stood darker than the sky beside it: thin dark lines along the cover's edges, plainest
// in the night's blue air (the moon row, lc2/lc3, 12-05).
fn cloud_drawn_at(uv: vec2<f32>) -> f32 {
    let ti = u32(scene.soft_clouds.x - 1.0);
    let bilinear = textureSampleLevel(textures[ti], linear_clamp, uv, 0.0).a;
    // The caller only needs to know if any tap has coverage.
    if bilinear > 0.0 || !land_from_sky() {
        return bilinear;
    }
    let tsize = vec2<i32>(textureDimensions(textures[ti]));
    let home = vec2<i32>(uv * vec2<f32>(tsize));
    // Match the five cloud resolve locations, including clamped edges.
    // Read each alpha independently to avoid a serial maximum per fetch.
    let lo = clamp(home - vec2(1), vec2(0), tsize - 1);
    let hi = clamp(home + vec2(1), vec2(0), tsize - 1);
    let mid = textureLoad(textures[ti], clamp(home, vec2(0), tsize - 1), 0).a;
    let a = textureLoad(textures[ti], lo, 0).a;
    let b = textureLoad(textures[ti], hi, 0).a;
    let c = textureLoad(textures[ti], vec2(lo.x, hi.y), 0).a;
    let d = textureLoad(textures[ti], vec2(hi.x, lo.y), 0).a;
    return max(max(bilinear, mid), max(max(a, b), max(c, d)));
}

// A copy of the world before what is seen through is drawn (`Post::copy_behind`): its color and
// depth, for packs whose water bends and tints what lies under it (`scene.behind`).
struct BehindOut {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
}

@fragment
fn fs_copy_behind(in: VOut) -> BehindOut {
    let pass_ = passes[in.pass_index];
    let px = vec2<i32>(in.clip.xy);
    var out: BehindOut;
    out.color = textureLoad(textures[render_target(pass_.scene)], px, 0);
    out.depth = textureLoad(textures[render_target(pass_.depth)], px, 0).r;
    return out;
}

// ---- the HDR world's bloom and exposure (`post::Pyramid`, `core:bloom`) ----
// Linear light past 1 spills a soft glow round it at every scale, as a lens and the eye do, from a
// pyramid of the world's picture: each level half the one before (a 13-tap filter, the
// "next generation post processing" talk's, Jimenez, SIGGRAPH 2014), then back up, each level
// blended with the wider one over it, so the widest holds them all. No threshold: everything glows
// a little and the brightest most, which is what softens a bright sky's edges and the sun.

// A texel of the picture, finite and capped (one NaN or a sun texel of thousands would spread
// through every level).
fn bloom_tap(tex: u32, uv: vec2<f32>) -> vec3<f32> {
    let c = textureSampleLevel(textures[render_target(tex)], linear_clamp, uv, 0.0).rgb;
    let ok = all(c == c) && all(c < vec3(1e6));
    return select(vec3(0.0), min(max(c, vec3(0.0)), vec3(256.0)), ok);
}

// A texel of the world's picture for the pyramid's first level: a solid thing's (drawn depth) light
// at most `PYRAMID_SOLID_CAP`, the sky's (the sun's disc, sunlit cloud) all of it, so a metal's
// highlight and the sun mirrored in it (hundreds) don't spread a blot over the sky round it. (The
// dashed lines over the iron block, mm8-mm13a, were not this pyramid: those scripts ran in compare
// mode, pyramid off, and the old ring bloom ran instead; `post/bloom.wgsl` now keys on the HDR
// world.) A sunlit white face and a torch's flame stay under it.
const PYRAMID_SOLID_CAP: f32 = 4.0;

// Four taps' average, weighed down where it is bright (Karis's average): on the first level only,
// so a few sparkling texels don't flicker into big blots.
fn bloom_group(a: vec3<f32>, b: vec3<f32>, c: vec3<f32>, d: vec3<f32>, karis: bool) -> vec3<f32> {
    if !karis {
        return (a + b + c + d) * 0.25;
    }
    let wa = 1.0 / (1.0 + luma(a));
    let wb = 1.0 / (1.0 + luma(b));
    let wc = 1.0 / (1.0 + luma(c));
    let wd = 1.0 / (1.0 + luma(d));
    return (a * wa + b * wb + c * wc + d * wd) / (wa + wb + wc + wd);
}

// The first level's texel `at` of the world's picture, finite, and capped on solids: texel by texel,
// each by its own depth (filtered, a sky texel's tap at a bright edge took in the edge's highlight
// uncapped).
fn bloom_first_texel(pass_: Pass, at_: vec2<i32>, dims: vec2<i32>, dsize: vec2<i32>) -> vec3<f32> {
    let at = clamp(at_, vec2(0), dims - vec2(1));
    let raw = textureLoad(textures[render_target(pass_.scene)], at, 0).rgb;
    let ok = all(raw == raw) && all(raw < vec3(1e6));
    var c = select(vec3(0.0), min(max(raw, vec3(0.0)), vec3(256.0)), ok);
    let dat = clamp(vec2<i32>((vec2<f32>(at) + 0.5) / vec2<f32>(dims) * vec2<f32>(dsize)), vec2(0), dsize - vec2(1));
    if textureLoad(textures[render_target(pass_.depth)], dat, 0).r > 0.0 {
        c *= min(1.0, PYRAMID_SOLID_CAP / max(luma(c), 1e-6));
    }
    return c;
}

// A sampled tap's rgb as `bloom_tap` gives it: finite, 0 to 256.
fn bloom_finite(c: vec3<f32>) -> vec3<f32> {
    let ok = all(c == c) && all(c < vec3(1e6));
    return select(vec3(0.0), min(max(c, vec3(0.0)), vec3(256.0)), ok);
}

// Four taps' alphas (the meter's log) as the down pass sums them: a bad one as log(1e-5).
fn bloom_log_alpha(v: vec4<f32>) -> vec4<f32> {
    return select(vec4(log(1e-5)), v, (v == v) & (abs(v) < vec4(60.0)));
}

// One level down: `scene` the level above it (the world's picture for the first, `pad` 0).
@fragment
fn fs_bloom_down(in: VOut) -> @location(0) vec4<f32> {
    let pass_ = passes[in.pass_index];
    let src = pass_.scene;
    let t = 1.0 / vec2<f32>(textureDimensions(textures[render_target(src)]));
    let uv = in.uv;
    let first = pass_.pad == 0u;
    // The 13 taps (Jimenez's) a..m, at offsets of whole texels of the level above. Written out in
    // full, with no arrays: indexed arrays went to the GPU's slow local memory (lfh 12-05: level 0
    // 0.56 -> 2.6 ms on the 3060 laptop).
    var a = vec3(0.0);
    var b = vec3(0.0);
    var c = vec3(0.0);
    var d = vec3(0.0);
    var e = vec3(0.0);
    var f = vec3(0.0);
    var g = vec3(0.0);
    var h = vec3(0.0);
    var i = vec3(0.0);
    var j = vec3(0.0);
    var k = vec3(0.0);
    var l = vec3(0.0);
    var m = vec3(0.0);
    // (fxcost B2) Below the first, each tap's rgb and its alpha (the meter's log) from one sample.
    var al = vec4(0.0);
    var bl = vec4(0.0);
    var cl = vec4(0.0);
    var dl = 0.0;
    if first {
        // (fxcost B1, 12-04) Each tap a bilinear tap of capped texels, from the 6x6 texels they
        // cover, each read and capped once: the same sums, 36 colour and 36 depth reads a pixel in
        // place of 52 and 52.
        let dims = vec2<i32>(textureDimensions(textures[render_target(src)]));
        let dsize = vec2<i32>(textureDimensions(textures[render_target(pass_.depth)]));
        let p = uv * vec2<f32>(dims) - 0.5;
        let i0 = vec2<i32>(floor(p)) - vec2(2);
        let fr = p - floor(p);
        let t00 = bloom_first_texel(pass_, i0 + vec2(0, 0), dims, dsize);
        let t10 = bloom_first_texel(pass_, i0 + vec2(1, 0), dims, dsize);
        let t20 = bloom_first_texel(pass_, i0 + vec2(2, 0), dims, dsize);
        let t30 = bloom_first_texel(pass_, i0 + vec2(3, 0), dims, dsize);
        let t40 = bloom_first_texel(pass_, i0 + vec2(4, 0), dims, dsize);
        let t50 = bloom_first_texel(pass_, i0 + vec2(5, 0), dims, dsize);
        let t01 = bloom_first_texel(pass_, i0 + vec2(0, 1), dims, dsize);
        let t11 = bloom_first_texel(pass_, i0 + vec2(1, 1), dims, dsize);
        let t21 = bloom_first_texel(pass_, i0 + vec2(2, 1), dims, dsize);
        let t31 = bloom_first_texel(pass_, i0 + vec2(3, 1), dims, dsize);
        let t41 = bloom_first_texel(pass_, i0 + vec2(4, 1), dims, dsize);
        let t51 = bloom_first_texel(pass_, i0 + vec2(5, 1), dims, dsize);
        let t02 = bloom_first_texel(pass_, i0 + vec2(0, 2), dims, dsize);
        let t12 = bloom_first_texel(pass_, i0 + vec2(1, 2), dims, dsize);
        let t22 = bloom_first_texel(pass_, i0 + vec2(2, 2), dims, dsize);
        let t32 = bloom_first_texel(pass_, i0 + vec2(3, 2), dims, dsize);
        let t42 = bloom_first_texel(pass_, i0 + vec2(4, 2), dims, dsize);
        let t52 = bloom_first_texel(pass_, i0 + vec2(5, 2), dims, dsize);
        let t03 = bloom_first_texel(pass_, i0 + vec2(0, 3), dims, dsize);
        let t13 = bloom_first_texel(pass_, i0 + vec2(1, 3), dims, dsize);
        let t23 = bloom_first_texel(pass_, i0 + vec2(2, 3), dims, dsize);
        let t33 = bloom_first_texel(pass_, i0 + vec2(3, 3), dims, dsize);
        let t43 = bloom_first_texel(pass_, i0 + vec2(4, 3), dims, dsize);
        let t53 = bloom_first_texel(pass_, i0 + vec2(5, 3), dims, dsize);
        let t04 = bloom_first_texel(pass_, i0 + vec2(0, 4), dims, dsize);
        let t14 = bloom_first_texel(pass_, i0 + vec2(1, 4), dims, dsize);
        let t24 = bloom_first_texel(pass_, i0 + vec2(2, 4), dims, dsize);
        let t34 = bloom_first_texel(pass_, i0 + vec2(3, 4), dims, dsize);
        let t44 = bloom_first_texel(pass_, i0 + vec2(4, 4), dims, dsize);
        let t54 = bloom_first_texel(pass_, i0 + vec2(5, 4), dims, dsize);
        let t05 = bloom_first_texel(pass_, i0 + vec2(0, 5), dims, dsize);
        let t15 = bloom_first_texel(pass_, i0 + vec2(1, 5), dims, dsize);
        let t25 = bloom_first_texel(pass_, i0 + vec2(2, 5), dims, dsize);
        let t35 = bloom_first_texel(pass_, i0 + vec2(3, 5), dims, dsize);
        let t45 = bloom_first_texel(pass_, i0 + vec2(4, 5), dims, dsize);
        let t55 = bloom_first_texel(pass_, i0 + vec2(5, 5), dims, dsize);
        let w00 = (1.0 - fr.x) * (1.0 - fr.y);
        let w10 = fr.x * (1.0 - fr.y);
        let w01 = (1.0 - fr.x) * fr.y;
        let w11 = fr.x * fr.y;
        a = t00 * w00 + t10 * w10 + t01 * w01 + t11 * w11;
        b = t20 * w00 + t30 * w10 + t21 * w01 + t31 * w11;
        c = t40 * w00 + t50 * w10 + t41 * w01 + t51 * w11;
        d = t11 * w00 + t21 * w10 + t12 * w01 + t22 * w11;
        e = t31 * w00 + t41 * w10 + t32 * w01 + t42 * w11;
        f = t02 * w00 + t12 * w10 + t03 * w01 + t13 * w11;
        g = t22 * w00 + t32 * w10 + t23 * w01 + t33 * w11;
        h = t42 * w00 + t52 * w10 + t43 * w01 + t53 * w11;
        i = t13 * w00 + t23 * w10 + t14 * w01 + t24 * w11;
        j = t33 * w00 + t43 * w10 + t34 * w01 + t44 * w11;
        k = t04 * w00 + t14 * w10 + t05 * w01 + t15 * w11;
        l = t24 * w00 + t34 * w10 + t25 * w01 + t35 * w11;
        m = t44 * w00 + t54 * w10 + t45 * w01 + t55 * w11;
    } else {
        let sa = textureSampleLevel(textures[render_target(src)], linear_clamp, uv + t * vec2(-2.0, -2.0), 0.0);
        a = bloom_finite(sa.rgb);
        let sb = textureSampleLevel(textures[render_target(src)], linear_clamp, uv + t * vec2(0.0, -2.0), 0.0);
        b = bloom_finite(sb.rgb);
        let sc = textureSampleLevel(textures[render_target(src)], linear_clamp, uv + t * vec2(2.0, -2.0), 0.0);
        c = bloom_finite(sc.rgb);
        let sd = textureSampleLevel(textures[render_target(src)], linear_clamp, uv + t * vec2(-1.0, -1.0), 0.0);
        d = bloom_finite(sd.rgb);
        let se = textureSampleLevel(textures[render_target(src)], linear_clamp, uv + t * vec2(1.0, -1.0), 0.0);
        e = bloom_finite(se.rgb);
        let sf = textureSampleLevel(textures[render_target(src)], linear_clamp, uv + t * vec2(-2.0, 0.0), 0.0);
        f = bloom_finite(sf.rgb);
        let sg = textureSampleLevel(textures[render_target(src)], linear_clamp, uv + t * vec2(0.0, 0.0), 0.0);
        g = bloom_finite(sg.rgb);
        let sh = textureSampleLevel(textures[render_target(src)], linear_clamp, uv + t * vec2(2.0, 0.0), 0.0);
        h = bloom_finite(sh.rgb);
        let si = textureSampleLevel(textures[render_target(src)], linear_clamp, uv + t * vec2(-1.0, 1.0), 0.0);
        i = bloom_finite(si.rgb);
        let sj = textureSampleLevel(textures[render_target(src)], linear_clamp, uv + t * vec2(1.0, 1.0), 0.0);
        j = bloom_finite(sj.rgb);
        let sk = textureSampleLevel(textures[render_target(src)], linear_clamp, uv + t * vec2(-2.0, 2.0), 0.0);
        k = bloom_finite(sk.rgb);
        let sl = textureSampleLevel(textures[render_target(src)], linear_clamp, uv + t * vec2(0.0, 2.0), 0.0);
        l = bloom_finite(sl.rgb);
        let sm = textureSampleLevel(textures[render_target(src)], linear_clamp, uv + t * vec2(2.0, 2.0), 0.0);
        m = bloom_finite(sm.rgb);
        al = vec4(sa.a, sb.a, sc.a, sd.a);
        bl = vec4(se.a, sf.a, sg.a, sh.a);
        cl = vec4(si.a, sj.a, sk.a, sl.a);
        dl = sm.a;
    }
    let karis = pass_.pad == 0u;
    var sum = bloom_group(d, e, i, j, karis) * 0.5
        + (bloom_group(a, b, f, g, karis) + bloom_group(b, c, g, h, karis) + bloom_group(f, g, k, l, karis) + bloom_group(g, h, l, m, karis)) * 0.125;
    // The second pyramid's first level (`core:bloom_remix`: `low` 1 in its down passes): only the
    // light past Remix's threshold, as its bloom_downsample keeps it (`remix_bloom`).
    if pass_.low == 1u && karis {
        let p = remix_bloom();
        let u = exp2(clamp(fantasy_opt(OPT_REMIX_UNITS), -16.0, 16.0));
        sum *= smoothstep(0.0, p.x, dot(sum * u, vec3(0.2126, 0.7152, 0.0722)));
    }
    // The log of the light, carried down in alpha for the Remix grade's exposure (`fs_exposure`):
    // on the first level each tap's own luma, below it the taps' alphas, with the filter's plain
    // weights. So the narrowest level holds the mean of the log over the picture, where the log of
    // its colour is the log of an area's mean: there one lamp or the moon in the area weighs in full,
    // and a dark view with a few bright spots metered a stop or two too bright (the lighthouse at
    // night, d43: our median a third of Remix's). Remix's histogram takes each pixel's log.
    var lg = 0.0;
    if karis {
        let mw = remix_meter_weight(uv, vec2<f32>(textureDimensions(textures[render_target(src)])));
        lg = (log_tap_w(d, mw) + log_tap_w(e, mw) + log_tap_w(i, mw) + log_tap_w(j, mw)) * 0.125
            + (log_tap_w(a, mw) + log_tap_w(c, mw) + log_tap_w(k, mw) + log_tap_w(m, mw)) * 0.03125
            + (log_tap_w(b, mw) + log_tap_w(f, mw) + log_tap_w(h, mw) + log_tap_w(l, mw)) * 0.0625
            + log_tap_w(g, mw) * 0.125;
    } else {
        lg = dot(vec4(0.03125, 0.0625, 0.03125, 0.125), bloom_log_alpha(al))
            + dot(vec4(0.125, 0.0625, 0.125, 0.0625), bloom_log_alpha(bl))
            + dot(vec4(0.125, 0.125, 0.03125, 0.0625), bloom_log_alpha(cl))
            + 0.03125 * bloom_log_alpha(vec4(dl)).x;
    }
    return vec4(sum, lg);
}

// A tap's log luma for the exposure's mean (`fs_bloom_down`'s alpha), in the exposure's own luma.
fn log_tap(c: vec3<f32>) -> f32 {
    return log(max(select(luma(c), bliss_luma(c), bliss_chain()), 1e-5));
}
// RTX Remix's meter (`base:look_remix_meter`, option 142, 0 as made), with the Remix grade: each
// pixel's own EV100, log2(its Rec. 709 luma in Remix's units x 8), after its centre weight (the demo's
// exposureCenterMeteringEnabled, centerMeteringSize 0.75: 1 - r / 0.75, r from the middle with the
// width as 1) and clamped to [-2.5, 1.5] there (evMin, evMax; under 1e-5 the lowest), then the mean
// of those (exposureAverageMode 0) over the whole frame. Remix: auto_exposure_histogram.comp.slang,
// auto_exposure.comp.slang (dxvk-remix, MIT; read, not copied), the mod's rtx.conf; remix_source_diff
// "Sun and sky strength". Ours clamped only the mean, so dark parts never pulled it under the clamp.
// Carried as the log of the light that EV is in our units, so `fs_exposure` and `remix_light` read it
// as before.
const OPT_REMIX_METER: u32 = 142u;
fn remix_meter() -> bool {
    return remix_grade() && fantasy_opt(OPT_REMIX_METER) > 0.0;
}
fn remix_meter_weight(uv: vec2<f32>, size: vec2<f32>) -> f32 {
    let r = length((uv - 0.5) / vec2(1.0, size.x / max(size.y, 1.0)));
    return clamp(1.0 - r / 0.75, 0.0, 1.0);
}
fn log_tap_w(c: vec3<f32>, w: f32) -> f32 {
    if !remix_meter() {
        return log_tap(c);
    }
    let u = exp2(clamp(fantasy_opt(OPT_REMIX_UNITS), -16.0, 16.0));
    let l = luma(c) * u * w;
    let ev = select(clamp(log2(max(l, 1e-5) * 8.0), -2.5, 1.5), -2.5, l < 1e-5);
    return (ev - 3.0) * 0.6931472 - log(u);
}

// How much of the wider levels each level keeps on the way up: 1 weighs each level about as Bliss
// does its seven (1, 1/2, 1/3 ... of a normalised blur); 1.3 a little wider, for the glare round a
// low sun.
const BLOOM_SPREAD: f32 = 1.3;

// One level up: this level (`scene`) and the wider one over it (`low` - 1), filtered by a 3x3 tent.
@fragment
fn fs_bloom_up(in: VOut) -> @location(0) vec4<f32> {
    let pass_ = passes[in.pass_index];
    let wide = pass_.low - 1u;
    let t = 1.0 / vec2<f32>(textureDimensions(textures[render_target(wide)]));
    let uv = in.uv;
    var tent = bloom_tap(wide, uv) * 4.0;
    tent += (bloom_tap(wide, uv + vec2(t.x, 0.0)) + bloom_tap(wide, uv - vec2(t.x, 0.0)) + bloom_tap(wide, uv + vec2(0.0, t.y)) + bloom_tap(wide, uv - vec2(0.0, t.y))) * 2.0;
    tent += bloom_tap(wide, uv + t) + bloom_tap(wide, uv - t) + bloom_tap(wide, uv + vec2(t.x, -t.y)) + bloom_tap(wide, uv + vec2(-t.x, t.y));
    let here = bloom_tap(pass_.scene, uv);
    if bliss_chain() {
        // Bliss's seven levels from a quarter size (composite6-10, method only; gap table #6, 11-26):
        // the half-size level 0 holds none of its own, only the levels over it; levels 1-7 then
        // weigh as Bliss's 1, 1/2, 1/3, 1/5.5, 1/8, 1/10, 1/12 (normalised), each level keeping
        // `spread` of the wider ones (worked out so the shares come out exactly so; the narrowest,
        // level 7, its own). Ours had started at half size and stopped at 1/64: a halo about a
        // quarter as wide, and no soft veil over the whole picture.
        if pass_.pad == 0u {
            return vec4(tent / 16.0, 1.0);
        }
        let spread = array<f32, 6>(1.3235, 1.647, 1.4705, 1.6958, 1.4667, 0.8333)[min(pass_.pad - 1u, 5u)];
        return vec4((here + tent / 16.0 * spread) / (1.0 + spread), 1.0);
    }
    return vec4((here + tent / 16.0 * BLOOM_SPREAD) / (1.0 + BLOOM_SPREAD), 1.0);
}

// The exposure: how bright the view is, as the geometric mean of its luma (a dark forest floor and
// a bright sky both count, neither swamps), from the pyramid's narrowest level, the middle weighed
// most, eased over time as the eye does: toward brighter in under a second, toward darker over a
// few. r the eased log of it (a what r's half float lost), g the mean itself; last frame's in `low` - 1, the seconds since in
// `strength`, `spare` 1 when there is no last frame.
@fragment
fn fs_exposure(in: VOut) -> @location(0) vec4<f32> {
    let pass_ = passes[in.pass_index];
    var sum = 0.0;
    var weight = 0.0;
    // The rods' mean, Bliss's (deferred.vsh, method): over the middle 70 % of the view, evenly, the
    // geometric mean of its blue-weighed luma (0.07 0.22 0.71) in its units, each sample capped at
    // 0.08 before the mean (so a few bright lamps or stars do not blind the rods).
    var rod_sum = 0.0;
    for (var j = 0; j < 8; j++) {
        for (var i = 0; i < 8; i++) {
            let uv = (vec2(f32(i), f32(j)) + 0.5) / 8.0;
            var w = 1.0 - 0.7 * smoothstep(0.1, 0.75, length(uv - vec2(0.5)));
            var at = uv;
            // Bliss's chain meters as Bliss's eye (deferred.vsh, method only): evenly over the middle
            // 70 % of the view, no weight toward the centre (ours weighed the middle 3x the corners
            // over the whole view, so a bright sky at the top counted less than in Bliss's; exposure
            // metering row, 11-26). And its own luma (Rec. 601, `bliss_luma`).
            if bliss_chain() {
                w = 1.0;
                at = 0.5 + (uv - 0.5) * 0.7;
            }
            // Remix's meter: the whole frame, its weight already in each pixel's EV.
            if remix_meter() {
                w = 1.0;
                at = uv;
            }
            let px = bloom_tap(pass_.scene, at);
            var lg = log(max(select(luma(px), bliss_luma(px), bliss_chain()), 1e-5));
            // The Remix grade: the mean of each pixel's log (`fs_bloom_down`'s alpha), as Remix's
            // histogram meters, not the log of the level's area means.
            if remix_grade() {
                let a = textureSampleLevel(textures[render_target(pass_.scene)], linear_clamp, at, 0.0).a;
                if a == a && abs(a) < 60.0 {
                    lg = a;
                }
            }
            sum += w * lg;
            weight += w;
            let rod_px = dot(bloom_tap(pass_.scene, 0.5 + (uv - 0.5) * 0.7), vec3(0.07, 0.22, 0.71)) * BLISS_UNITS;
            rod_sum += log(clamp(rod_px, 1e-6, 0.08));
        }
    }
    let now = sum / weight;
    var eased = now;
    var rod = exp(rod_sum / 64.0);
    if pass_.spare == 0u {
        let last = textureLoad(textures[render_target(pass_.low - 1u)], vec2(0, 0), 0);
        // `base:look_auto_exposure` 0 with Bliss's chain (1 as made): the eye held where it has
        // adapted, for A/B shots whose light differs (path tracing's checks: its easing over
        // seconds otherwise brought a darker picture back up and a brighter one down, s3o; held
        // at the sunlit view's instead, a torch-lit cave came out black, s3p).
        if bliss_chain() && fantasy_opt(OPT_AUTO_EXPOSURE) < 0.5 && last.r == last.r && abs(last.r) < 50.0 && last.g > 0.0 {
            return last;
        }
        // The eased log in two halves (r, and what r's half float lost in a): the texel is
        // Rgba16Float, whose step near the night's -7 is 0.004, and a frame's easing at a few
        // hundred fps is under half that, so a lone r rounded back to last frame's and the meter
        // stalled up to a factor 2-3 from the view (the lighthouse at night 2.4x darker come in by
        // day than by night, d54, gap row 38).
        let before = last.r + select(0.0, last.a, last.a == last.a && abs(last.a) < 0.01);
        if before == before && abs(before) < 50.0 {
            // Adapt faster on entering bright light than on returning
            // to shade. Ease in log luminance using elapsed seconds.
            let brighter = now > before;
            let tau = select(select(2.5, 0.8, brighter), select(0.66, 0.28, brighter), bliss_chain());
            eased = mix(before, now, 1.0 - exp(-pass_.strength / tau));
        }
        // Eased as Bliss's, 0.985 of last frame's a frame at 60 fps (1.1 s), in light, not its log.
        if last.b == last.b && last.b > 0.0 {
            rod = mix(last.b, rod, 1.0 - exp(-pass_.strength / 1.1));
        }
    }
    let hi = unpack2x16float(pack2x16float(vec2(eased, 0.0))).x;
    return vec4(hi, exp(eased), clamp(rod, 0.00003051757, 65000.0), eased - hi);
}

// How much brighter or darker the view is taken for how bright it is (`mean`, the exposure's luma):
// a gentle log curve as Bliss's (0.18 / log2(2.5 L + 1.045)), relative to an average sunlit view so a
// clear day keeps the look as made, half of it applied (bright views stay bright, dark ones dark),
// and clamped: never more than a fifth brighter at night outdoors (nights stay dark), so a torch
// still matters.
const EXPOSURE_REF: f32 = 0.35;
fn exposure_abs() -> f32 {
    return clamp(fantasy_opt(OPT_EXPOSURE_ABS), 0.0, 1.0);
}
fn auto_exposure(mean: f32) -> f32 {
    let target_at = 0.18 / log2(2.5 * max(mean, 1e-5) + 1.045);
    let ref_at = 0.18 / log2(2.5 * EXPOSURE_REF + 1.045);
    // By day all of Bliss's curve, as its eye (dimensions/deferred.vsh:248-254 applies it in full):
    // a forest seen from below came out 1.4-1.9x darker than Bliss's while its own light, at a
    // matched vista, was already brighter (Trees, forest-exposure.md, 11-06): Bliss lifts a dark
    // forest about 4.8x over the open vista, half the curve lifted ours 1.6x. Times 0.83 so the open
    // vista stays where it was, and up to 4 (below). Trees' e3: forest mean 08/12/18 65/75/81
    // against Bliss's 71/71/73 (dev 41/49/55); the vista's land 84/97/96 (dev 87/100/100, Bliss
    // 85/109/98). Only with the sun up: night and the 05:00 blue hour keep half the curve.
    let day_e = smoothstep(0.0, 0.15, scene.sun.y) * select(0.0, 1.0, open_sky());
    var k = pow(target_at / ref_at, mix(0.5, 1.0, day_e)) * mix(1.0, 0.83, day_e);
    // Or by day Bliss's curve in its own units (`base:look_exposure_abs`): our light x41.
    let abs_k = (log2(2.5 * EXPOSURE_REF * 41.0 + 1.045)) / log2(2.5 * max(mean, 1e-5) * 41.0 + 1.045);
    k = mix(k, abs_k, day_e * exposure_abs());
    let night = smoothstep(0.0, -0.15, scene.sun.y) * select(1.0, 0.0, !open_sky());
    // Under rain the view is darker and stays so (a storm's mood; brought up, its mist went milky):
    // no brighter than as made, in a storm a little darker.
    let wet = rain_amount() * select(1.0, 0.0, !open_sky());
    // Before sunrise (the sun below, coming up in the east: `scene.sun.x` above 0) the night is
    // brought up less, 0.7 at most, so 04:00 stays dark as Bliss's (land luma 40 against 16 with
    // blue hour v4, 11-06); after sunset it keeps 1.2 (Bliss's 20:00 is brighter than ours).
    let ceiling = mix(1.2, 0.7, smoothstep(-0.2, 0.2, scene.sun.x));
    var lift = mix(mix(mix(2.0, 4.0, day_e), ceiling, night), 1.0 - 0.1 * scene.weather.w, wet);
    // Dark rooms (`base:look_dark_rooms`, 1 as made; Ronald, 12-04, after the campfire films: "Yes,
    // dark rooms"): under cover, by how little sky light reaches the eye (`scene.frame_look.y`, the
    // engine's, eased; level 6 and under all, 12 and over none), the eye never brightens the view: a
    // fire lights its pool and the walls past it stay dark. `open_sky` is the dimension's sky, not
    // the eye's: a shut room at noon took the day's lift (up to 4x), at night 2x, and a campfire's
    // room came out lit wall to wall (cf_on against cf_dark, 12-03). Under the open sky, by day and by
    // night, as before; a bright view is still brought down.
    // (Bliss's chain, the default, takes its exposure from `bliss_exposure`: capped there alike.)
    lift = min(lift, mix(lift, 1.0, dark_room_cover()));
    return clamp(k, 0.6, max(lift, 0.6));
}

// How strong the bloom is: a share of the glow mixed in (it keeps the light's sum), more in rain
// and fog, where the air itself scatters.
const BLOOM_MIX: f32 = 0.1;

// With Bliss's chain, triangular noise of one 8-bit step on the display's code (Bliss's final
// pass, method only; feature audit B20, 11-26): the night sky's and dusk's gradients band less.
// The target is sRGB, so the step is taken on the encoded value and decoded back.
fn output_dither(c: vec3<f32>, px: vec2<f32>) -> vec3<f32> {
    if !bliss_chain() {
        return c;
    }
    let f = f32(u32(scene.frame.w) % 64u);
    let a = fract(52.9829189 * fract(dot(px + f * 5.588238, vec2(0.06711056, 0.00583715))));
    let b = fract(52.9829189 * fract(dot(px + f * 7.17 + 41.0, vec2(0.06711056, 0.00583715))));
    let n = (a + b - 1.0) / 255.0;
    let x = clamp(c, vec3(0.0), vec3(1.0));
    let e = select(1.055 * pow(x, vec3(1.0 / 2.4)) - 0.055, x * 12.92, x <= vec3(0.0031308));
    let d = clamp(e + n, vec3(0.0), vec3(1.0));
    return select(pow((d + 0.055) / 1.055, vec3(2.4)), d / 12.92, d <= vec3(0.04045));
}

// Contrast-adaptive sharpening (AMD's CAS, its published method; Bliss runs it at 0.35-0.4) for the
// HDR world's last pass, `base:look_sharpen`: what it would add at `uv` from the world's own picture
// (`scene`, before the effects), added to the finished light, so the effects between stay as
// they are. The bloom's share of a blur and the curve's toe softened the canopy's fine detail
// (roughness 5.2 against today's 9.9 at spot C's noon).
fn sharpen_delta(scene_tex: u32, uv: vec2<f32>) -> vec3<f32> {
    let k = clamp(fantasy_opt(OPT_SHARPEN), 0.0, 1.0) * SHARPEN_KEEP;
    // None under the Remix grade (`base:look_remix_grade`): at 0.4 it doubled the path tracer's
    // denoised grain, |px - 3x3 median| 9.3 against 4.2 without (d69, the nave by noon; Remix 2.5).
    if k <= 0.0 || scene.frame.x < 0.5 || remix_grade() {
        return vec3(0.0);
    }
    let t = textures[render_target(scene_tex)];
    let size = vec2<i32>(textureDimensions(t));
    let px = clamp(vec2<i32>(uv * vec2<f32>(size)), vec2(1), size - vec2(2));
    let c = textureLoad(t, px, 0).rgb;
    let n = textureLoad(t, px + vec2(0, -1), 0).rgb;
    let s = textureLoad(t, px + vec2(0, 1), 0).rgb;
    let e = textureLoad(t, px + vec2(1, 0), 0).rgb;
    let w = textureLoad(t, px + vec2(-1, 0), 0).rgb;
    // On the light's log, so a bright sky and a dark forest are sharpened alike.
    let lc = log2(1.0 + luma(c));
    let ln = log2(1.0 + luma(n));
    let ls = log2(1.0 + luma(s));
    let le = log2(1.0 + luma(e));
    let lw = log2(1.0 + luma(w));
    let mn = min(lc, min(min(ln, ls), min(le, lw)));
    let mx = max(lc, max(max(ln, ls), max(le, lw)));
    let amp = sqrt(clamp(min(mn, 2.0 - mx) / max(mx, 1e-4), 0.0, 1.0));
    // Where the picture moves under temporal anti-aliasing (`scene.taa_frame`: how far each pixel
    // moved this frame), more: a gathered picture is read between its texels every frame it moves
    // and comes out softer while the camera turns (mc_forest mid-turn grain 7.3 against 10.4 still).
    // Up to the full CAS lobe and twice its push by 6 px a frame, held inside the neighbourhood so
    // edges don't ring. Only here, on the way to the screen: in the gathered picture itself it would
    // build up frame on frame.
    let moving = taa_motion_px(px, size);
    let m = smoothstep(0.75, 6.0, moving);
    let wt = -amp * mix(1.0 / 8.0, 1.0 / 5.0, clamp(k + m, 0.0, 1.0));
    let sharp = (c + (n + s + e + w) * wt) / (1.0 + 4.0 * wt);
    let pushed = c + (sharp - c) * (1.0 + m);
    if m <= 0.0 {
        // Still, or without the gathering: CAS as it was.
        return max(sharp, vec3(0.0)) - c;
    }
    let lo = min(c, min(min(n, s), min(e, w)));
    let hi = max(c, max(max(n, s), max(e, w)));
    return clamp(max(pushed, vec3(0.0)), lo, hi) - c;
}

// Fixed offsets let the compiler issue the eight neighbour reads together.
// The centre is already graded, including any effects applied by the pass.
fn sharpen_tap(rgb: vec3<f32>, c: vec3<f32>, lit: vec3<f32>, ex: f32, fk: FinishK) -> vec3<f32> {
    return srgb_enc(finish_bliss(max(lit + (rgb - c) * ex, vec3(0.0)), fk));
}

// Bliss's contrast-adaptive sharpening (its method, composite12; Ronald's SHARPENING 0.4), for the
// chain: on the finished display picture, after the curve, from the mean of the four diagonal 2x2
// blocks round the pixel (its four half-texel bilinear taps), as much less as the neighbourhood's
// spread is high. Ours sharpened the light before the curve, so highlights took it harder and the
// darks less (gap table #19, 11-26). The neighbours' finished values aren't drawn yet in this pass,
// so each is finished here: this pixel's light `lit` (exposed, with its bloom) plus the neighbour's
// difference in the world's picture at the same exposure, through `finish_picture`.
fn sharpen_display(scene_tex: u32, uv: vec2<f32>, lit: vec3<f32>, fin: vec3<f32>) -> vec3<f32> {
    let k = clamp(fantasy_opt(OPT_SHARPEN), 0.0, 1.0) * SHARPEN_KEEP;
    if k <= 0.0 || scene.frame.x < 0.5 {
        return fin;
    }
    let t = textures[render_target(scene_tex)];
    let size = vec2<i32>(textureDimensions(t));
    let px = clamp(vec2<i32>(uv * vec2<f32>(size)), vec2(1), size - vec2(2));
    let c = textureLoad(t, px, 0).rgb;
    var ex = CHAIN_EXPOSURE;
    if post_cost() == 21u {
        ex = bliss_exposure(VIEW_MEAN);
    }
    // `base:look_finish_hoist` (187): the finish's frame numbers once a pixel, not once a tap (`finish_k`);
    // only on Bliss's chain without the Remix grade, the one `sharpen_display` runs under. The same picture.
    let hoist = look_opt(OPT_FINISH_HOIST, 1.0) > 0.75 && bliss_chain() && !remix_grade() && !remix_grade_old() && look_debug() != 6u;
    let f = srgb_enc(fin);
    // Keep the reference loop's dynamically indexed array out of the
    // common path. Fold each diagonal directly into its quadrant.
    var a1: vec3<f32>;
    var a2: vec3<f32>;
    var a3: vec3<f32>;
    var a4: vec3<f32>;
    if hoist {
        let fk = finish_k();
        let e = sharpen_tap(textureLoad(t, px + vec2(1, 0), 0).rgb, c, lit, ex, fk);
        let s = sharpen_tap(textureLoad(t, px + vec2(0, 1), 0).rgb, c, lit, ex, fk);
        let n = sharpen_tap(textureLoad(t, px + vec2(0, -1), 0).rgb, c, lit, ex, fk);
        let w = sharpen_tap(textureLoad(t, px + vec2(-1, 0), 0).rgb, c, lit, ex, fk);
        a1 = (f + e + s + sharpen_tap(textureLoad(t, px + vec2(1, 1), 0).rgb, c, lit, ex, fk)) * 0.25;
        a2 = (f + e + n + sharpen_tap(textureLoad(t, px + vec2(1, -1), 0).rgb, c, lit, ex, fk)) * 0.25;
        a3 = (f + w + n + sharpen_tap(textureLoad(t, px + vec2(-1, -1), 0).rgb, c, lit, ex, fk)) * 0.25;
        a4 = (f + w + s + sharpen_tap(textureLoad(t, px + vec2(-1, 1), 0).rgb, c, lit, ex, fk)) * 0.25;
    } else {
        var d: array<vec3<f32>, 9>;
        d[4] = f;
        for (var i = 0; i < 9; i++) {
            if i == 4 { continue; }
            let x = textureLoad(t, px + vec2(i % 3 - 1, i / 3 - 1), 0).rgb;
            d[i] = srgb_enc(finish_picture(max(lit + (x - c) * ex, vec3(0.0))));
        }
        a1 = (d[4] + d[5] + d[7] + d[8]) * 0.25;
        a2 = (d[4] + d[5] + d[1] + d[2]) * 0.25;
        a3 = (d[4] + d[3] + d[1] + d[0]) * 0.25;
        a4 = (d[4] + d[3] + d[7] + d[6]) * 0.25;
    }
    // Compute the sharpening contrast in display-encoded sRGB.
    let m1 = (-0.5 * f + a1 + a2 + a3 + a4) / 3.5;
    // (Bliss counts its third tap twice in the spread.)
    let sd = abs(f - m1) + abs(a1 - m1) + abs(a2 - m1) + 2.0 * abs(a3 - m1) + abs(a4 - m1);
    let contrast = 1.0 - luma(sd) / 5.0;
    let out = f * (1.0 + k * contrast) - k / (1.0 - 0.5 / 3.5) * contrast * (m1 - 0.5 / 3.5 * f);
    return srgb_dec(clamp(out, vec3(0.0), vec3(1.0)));
}

fn srgb_enc(x_in: vec3<f32>) -> vec3<f32> {
    let x = clamp(x_in, vec3(0.0), vec3(1.0));
    return select(1.055 * pow(x, vec3(1.0 / 2.4)) - 0.055, x * 12.92, x <= vec3(0.0031308));
}

fn srgb_dec(e: vec3<f32>) -> vec3<f32> {
    return select(pow((e + 0.055) / 1.055, vec3(2.4)), e / 12.92, e <= vec3(0.04045));
}

// How far the pixel at `px` of an image `size` moved this frame, in pixels, from temporal
// anti-aliasing's count image (`scene.taa_frame`, g); 0 without it.
fn taa_motion_px(px: vec2<i32>, size: vec2<i32>) -> f32 {
    if scene.taa_frame.x < 0.5 {
        return 0.0;
    }
    let t = textures[u32(scene.taa_frame.x) - 1u];
    let dims = vec2<i32>(textureDimensions(t));
    let at = clamp(px * dims / max(size, vec2(1)), vec2(0), dims - 1);
    return textureLoad(t, at, 0).g;
}

// Bliss's bloomy fog (composite3/11, method only): the glow's share where the fog hides what lies
// behind, its BLOOMY_FOG 1.25 (Ronald's profile) x 0.75; in rain the fog's transmittance counts
// half (mix(T, 0.5 T + 0.5, rain)) but the share doubles (x (1 + rain)), so a storm's land is
// softened, not turned to milk. The air is not counted. (Bliss's x (1 - 0.3 purkinje) at night is
// not built: our Purkinje shift has no 0..1 strength to read.)
fn bloomy_fog(uv: vec2<f32>, pass_: Pass) -> f32 {
    let rain = rain_amount();
    // The same eye term gates the entire bank integral. In a closed
    // cave the multiply below is exactly zero, even with rain.
    if post_cost() == 25u || !one_fog_on() || in_liquid() || (land_from_sky() && eye_sky_k() <= 0.01) {
        return 0.0;
    }
    // Skip depth reconstruction and the weather mask when no fog hides the scene.
    let k_fog = fog_k();
    let hoist = look_opt(OPT_BANK_SKIP, 1.0) > 0.75;
    if hoist && fog_empty(k_fog) {
        return 0.0;
    }
    var hidden = bank_hidden(view_rel(uv, pass_), k_fog, hoist) * (1.0 - 0.5 * rain);
    // As the fog's own dimming (`fog_march_parts`' `seen`): only as much as the eye's sky light
    // (cubed) lets it dim, as Bliss mixes its fog's absorbance by it; in a cave at night about 0.6 of
    // the picture was mixed to the bloom where Bliss's stays clear (gap table #18, 11-26).
    if land_from_sky() {
        hidden *= clamp((eye_sky_k() - 0.01) / 0.99, 0.0, 1.0);
    }
    var k = clamp(hidden * 1.25 * 0.75 * (1.0 + rain), 0.0, 1.0);
    // Where a drop or flake lies, less of it (Bliss's composite3, method only: x clamp(1 - (drops x
    // 5)^2)): its rain shows only as these clearer streaks through the bloomy fog. The drops' cover
    // is the weather's motion w (x 2.5 there), where the land is lit from the physical sky.
    if land_from_sky() && scene.taa_frame.z > 0.5 {
        let m = textures[u32(scene.taa_frame.z) - 1u];
        let size = vec2<i32>(textureDimensions(m));
        let at = clamp(vec2<i32>(uv * vec2<f32>(size)), vec2(0), size - vec2(1));
        let drops = clamp(textureLoad(m, at, 0).w / 2.5, 0.0, 1.0);
        k *= clamp(1.0 - pow(drops * 5.0, 2.0), 0.0, 1.0);
    }
    return k;
}
// The point the pixel at `uv` shows, camera relative: on the sky (depth 0), the march's far end.
fn view_rel(uv: vec2<f32>, pass_: Pass) -> vec3<f32> {
    return view_from_depth(uv, view_depth(uv, pass_));
}

fn view_depth(uv: vec2<f32>, pass_: Pass) -> f32 {
    let size = vec2<i32>(textureDimensions(textures[render_target(pass_.depth)]));
    let at = clamp(vec2<i32>(uv * vec2<f32>(size)), vec2(0), size - vec2(1));
    return textureLoad(textures[render_target(pass_.depth)], at, 0).r;
}

fn view_from_depth(uv: vec2<f32>, d: f32) -> vec3<f32> {
    let w = scene.inv_view_proj * vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, max(d, 1e-7), 1.0);
    let rel = w.xyz / w.w;
    if d <= 1e-7 {
        return normalize(rel) * MIST_MARCH_FAR;
    }
    return rel;
}

// How much of the view at `uv` the mist covers (0 none to 1), from the mist volume (`froxels`) at
// the world's depth there; 0 without the volume.
fn mist_over(uv: vec2<f32>, pass_: Pass) -> f32 {
    if scene.froxels.x < 0.5 {
        return 0.0;
    }
    let size = vec2<i32>(textureDimensions(textures[render_target(pass_.depth)]));
    let at = clamp(vec2<i32>(uv * vec2<f32>(size)), vec2(0), size - vec2(1));
    let d = max(textureLoad(textures[render_target(pass_.depth)], at, 0).r, 1e-7);
    let w = scene.inv_view_proj * vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    let dist = min(length(w.xyz / w.w), FROXEL_FAR);
    let f = froxel_slice(dist);
    let k = i32(floor(f));
    let v = mix(froxel_at(uv, k - 1), froxel_at(uv, min(k, i32(FROXEL_SLICES) - 1)), fract(f));
    return clamp(1.0 - v.a, 0.0, 1.0);
}

// Whether the pixel at `uv` with depth `d` is the sky's: nothing drawn (depth 0), or a cloud (the
// clouds write their depth too). Land, never that high, is the rest. With the clouds counted as
// land, the sky's boost and dimming stopped at their faint edges (where they stop drawing), cut
// hard edges round the blue between them and a flat band under the deck's far end, and the clouds
// took the land's brightening instead (mc_forest noon cloud 228 against Bliss's 201, gr5).
fn sky_or_cloud(uv: vec2<f32>, d: f32) -> bool {
    if d <= 0.0 {
        return true;
    }
    let w = scene.inv_view_proj * vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    // The soft deck's far end: low over the horizon its looks reach the layer past `SOFT_REACH`,
    // and its depth is held at that distance, under the deck's height there, so the height test
    // below took a band of it for land (a dashed line at the deck's end that temporal
    // anti-aliasing, gathering the deck's faint edge, made a solid pale band: mc_forest noon, 11-06).
    // Only at that distance: distant terrain reaches past it (256 chunks), and its far land
    // stays land.
    if scene.soft_clouds.x > 0.5 && abs(length(w.xyz / w.w) - SOFT_REACH) < 4.0 {
        return true;
    }
    // The soft deck's underside (as the lightning's, `look.wgsl`), less a margin; the blocky
    // clouds' slab without soft ones.
    let lift = select(0.0, SOFT_LIFT * (1.0 - 0.7 * max(min(rain_amount() * 0.75 + scene.weather.w * 0.25, 1.0), scene.weather.w)), scene.soft_clouds.x > 0.5);
    return w.y / w.w > scene.clouds.z + lift - 20.0;
}

// How much of the sky's light the HDR world's veiling glare lays over the picture (`hdr_light`).
const GLARE_HDR: f32 = 0.02;
// The land's lift in the evening twilight (`hdr_light`).
const TWILIGHT_LAND_HDR: f32 = 1.55;

// The same exposure scales the centre and all neighbour deltas.
var<private> CHAIN_EXPOSURE: f32 = 0.0;

// Bliss's chain before its curve (`bliss_chain`): the bloom as now (its bloomy fog mixed, its
// bloom added), then its one exposure from the view's mean, at every hour.
fn chain_light(c: vec3<f32>, uv: vec2<f32>, pass_: Pass) -> vec3<f32> {
    var col = max(c, vec3(0.0));
    var mean = EXPOSURE_REF;
    if pass_.exposure != 0u {
        let t = textureLoad(textures[render_target(pass_.exposure - 1u)], vec2(0, 0), 0);
        if t.g == t.g && t.g > 0.0 {
            mean = t.g;
        }
        if t.b == t.b && t.b > 0.0 {
            VIEW_ROD = t.b;
        }
    }
    VIEW_MEAN = mean;
    LAND_PIXEL = 1.0;
    if remix_grade() && !remix_grade_old() {
        return remix_light(col, mean, uv, pass_);
    }
    if pass_.bloom != 0u {
        let glow = bloom_tap(pass_.bloom - 1u, uv);
        col = mix(col, glow, bloomy_fog(uv, pass_) * fantasy_opt(OPT_BLOOM));
        let r2 = dot(uv - vec2(0.5), uv - vec2(0.5));
        let lb = mean * BLISS_UNITS;
        let eye = pow(0.18 / log2(2.5 * lb + 1.045) * 0.62, 0.2);
        col += glow * clamp(0.5 * eye, 0.0, 1.0) * (1.5 - 2.0 * r2) * fantasy_opt(OPT_BLOOM);
    }
    if remix_grade_old() {
        return col * remix_light_old(mean, uv, pass_);
    }
    CHAIN_EXPOSURE = bliss_exposure(mean);
    return col * CHAIN_EXPOSURE;
}

// The demo's grade before its ACES (`remix_grade` 1; dxvk-remix c63f9dd9eb, its MIT passes
// auto_exposure.comp, local_tonemap/luminance, exposure_weight and final_combine, method; the numbers
// the demo's rtx.conf sets). No bloom: the demo's threshold (250 in its light) leaves a day without.
// Its exposure maps the view's mean (here the exposure pass's centre-weighted log mean, Remix's mean
// mode over its centre-metered histogram) to mid-grey, the mean clamped to -2.5..+1.5 EV100 in
// Remix's units (`OPT_REMIX_UNITS` from ours), times its local tonemap's exposure (`remix_exposure`). Its local tonemap
// fuses three exposures' lumas (x 2^-2.5, x 1, x 2^1.4, each through ACES in gamma 2.2), weighted
// by how near each lands to grey (exp(-sigma^2 (l - 0.4)^2 / 2), normalised); Remix blends them in a
// Laplacian pyramid from mip 3 with the weights' own mips and fits the result back at full size
// (guided upsampling). Here the weights come from the bloom's blur round the pixel and take the
// pixel's own lumas: the same at the large scale, softer at the edges between light and shade.
// The fused luma over the pixel's own (black level open) is its gain, eased to none under 0.007.
// Remix's bloom profile: x its threshold (its units), y its burn. The demo's day (250, 0.1) and its
// night profile (1, 1.5), by the sun under the horizon.
fn remix_bloom() -> vec2<f32> {
    let night = smoothstep(0.0, -0.1, scene.sun.y);
    return vec2(mix(250.0, 1.0, night), mix(0.1, 1.5, night));
}

const OPT_REMIX_LOCAL_PX: u32 = 114u;
// `base:look_remix_exposure` (option 118): Remix's local tonemap exposure, 0.214 as made (the demo's
// showcase ran with 0.15, its rtxremix.json; look.rs).
const OPT_REMIX_EXPOSURE: u32 = 118u;
fn remix_exposure() -> f32 {
    let x = fantasy_opt(OPT_REMIX_EXPOSURE);
    return select(0.21405728, x, x > 0.0);
}

fn remix_light(col: vec3<f32>, mean: f32, uv: vec2<f32>, pass_: Pass) -> vec3<f32> {
    let u = exp2(clamp(fantasy_opt(OPT_REMIX_UNITS), -16.0, 16.0));
    let l = clamp(mean * u, exp2(-2.5) * 0.125, exp2(1.5) * 0.125);
    let e = remix_exposure() * 0.18 / (l * (1.0 - 0.18)) * u;
    // Its bloom (bloom_downsample, _upsample, _composite, method): the first downsample keeps what
    // passes smoothstep(0, threshold, luma) in its units, the 8 levels are summed on the way back up
    // and added at 0.01 x its burn, before the exposure. The demo's day (threshold 250, burn 0.1)
    // leaves none; its night profile (threshold 1, burn 1.5) lays the halo round the storeroom's
    // amethyst and lanterns (gap rows 22, 33). Here over our pyramid's glow, which is a blur of the
    // picture at its own scale (`bloom_tap`): the threshold on the blurred light, the sum of 8 levels
    // as 8 of it. The night by the sun under the horizon.
    // With the second pyramid (`core:bloom_remix`, its widest level in `spare`'s bits from 1) the
    // threshold was taken before the blur, as Remix's; without it, on the blurred glow (a small
    // bright crystal then falls under it: d24).
    var c = col;
    let p = remix_bloom();
    if (pass_.spare >> 1u) != 0u {
        c += bloom_tap((pass_.spare >> 1u) - 1u, uv) * 8.0 * 0.01 * p.y;
    } else if pass_.bloom != 0u {
        let glow = bloom_tap(pass_.bloom - 1u, uv);
        let k = smoothstep(0.0, p.x, dot(glow * u, vec3(0.2126, 0.7152, 0.0722)));
        c += glow * k * 8.0 * 0.01 * p.y;
    }
    let x = c * e;
    var near = x;
    if pass_.bloom != 0u {
        // `base:look_remix_local_px` (option 114): the weights' light from the blur (0) toward the
        // pixel's own (1), as Remix's guided upsampling keeps them at a light/shade edge (row 31).
        near = mix(bloom_tap(pass_.bloom - 1u, uv) * e, x, clamp(fantasy_opt(OPT_REMIX_LOCAL_PX), 0.0, 1.0));
    }
    let hi = exp2(-2.5);
    let lo = exp2(1.4);
    let d = vec3(remix_luma(near * hi, false), remix_luma(near, false), remix_luma(near * lo, false)) - vec3(0.5 - 0.1);
    var w = exp(-0.5 * d * d * (3.5 * 3.5));
    w /= dot(w, vec3(1.0)) + 0.00001;
    let fused = dot(w, vec3(remix_luma(x * hi, false), remix_luma(x, false), remix_luma(x * lo, false)));
    let own = remix_luma(x, true) + 0.00001;
    var gain = max(fused, 0.0) / own;
    if remix_grade_no_local() {
        gain = 1.0;
    }
    if own <= 0.007 {
        gain = mix(1.0, gain, (own / 0.007) * (own / 0.007));
    }
    return x * gain;
}

// The first Remix test grade's exposure (`remix_grade` 2). Calibrated on the parity poses (s3g, 11-26): the
// whole way to the view's mean with the full +1.4 EV shadow lift washed every pose out past Remix's
// own frames (sRGB mean cherry 175 against 148, nave 145 against 72), where Bliss's log curve already
// lands near them (137, 66). So Bliss's view exposure, Remix's preference offset (-0.1 EV), and its
// local tonemap as a gain from the light round the pixel (the bloom's blur): up to +1.4 EV only in
// the deep shade, -2.5 EV where it is past white, eased between (Remix fuses exposures so; method).
fn remix_light_old(mean: f32, uv: vec2<f32>, pass_: Pass) -> f32 {
    let k = bliss_exposure(mean) * exp2(-0.1);
    if pass_.bloom == 0u {
        return k;
    }
    let near = luma(bloom_tap(pass_.bloom - 1u, uv)) * k * 0.389;
    let lift = 1.0 - smoothstep(0.004, 0.05, near);
    let hold = smoothstep(0.7, 4.0, near);
    return k * exp2(1.4 * lift - 2.5 * hold);
}

// The HDR world's light before the tone curve: the bloom mixed in and the exposure applied.
fn hdr_light(c: vec3<f32>, uv: vec2<f32>, pass_: Pass) -> vec3<f32> {
    if bliss_chain() {
        return chain_light(c, uv, pass_);
    }
    var col = max(c, vec3(0.0));
    // The sky a third more saturated by day (where nothing was drawn, depth 0): the curve's
    // shoulder takes colour out of a bright sky, and ours read grey-white where Bliss's is blue
    // overhead and gold toward a low sun (08:00, saturation 26 against 43). Not in rain.
    let size = vec2<i32>(textureDimensions(textures[render_target(pass_.depth)]));
    let px = clamp(vec2<i32>(uv * vec2<f32>(size)), vec2(0), size - vec2(1));
    let sky_px = sky_or_cloud(uv, textureLoad(textures[render_target(pass_.depth)], px, 0).r);
    LAND_PIXEL = select(1.0, 0.0, sky_px);
    if sky_px {
        let y = luma(col);
        // More as the sun climbs, where the land's saturation is taken down most (0.62 of it with a
        // high sun, `finish_picture`): the sky kept its blue, which already read paler than Bliss's
        // (mc_forest noon 22 against 31, 08:00 27 against 43).
        let open = smoothstep(0.0, 0.15, scene.sun.y) * (1.0 - rain_amount());
        // (Twice the first try's rise: 0.6 more was all taken back by the land's lower saturation
        // and the curve's shoulder, noon 22 still, gr2. At 1.2 the blue between the clouds went
        // past Bliss's, noon 67 against 48 (dev 33): 0.8.)
        // Only up the sky, not low over the horizon, where Bliss's stays pale haze: boosted there
        // the band between the clouds' far end and the land went deep blue, and the clouds' cut
        // edge along the far land's outline showed (mc_forest noon, gr5).
        let wv = scene.inv_view_proj * vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 1.0, 1.0);
        let view_dir = normalize(wv.xyz / wv.w);
        // With Bliss's sun (`OPT_SUN_DISC`) none of it toward the sun (gone within about 25°): a
        // low sun's glow, warm, pale on the horizon where this is off and boosted just above it,
        // stood as a saturated yellow-orange arc over the sun at 06:00 (lv11; with the mist, haze
        // and banks off still there).
        // Only with the sun low (gone by about 25° up): at noon it left the sky round the sun grey.
        // (A smooth fall with the angle, not a window: the window's edge, from 26° to 53° out, stood
        // as a cream disc round the low sun with a hard rim against the boosted blue, the seam that
        // outlived the sky's own layers; lkring1 r_up, lklobe2 at low strength.)
        let toward_sun = pow(max(dot(view_dir, normalize(scene.sun.xyz)), 0.0), 4.0) * clamp(fantasy_opt(OPT_SUN_DISC), 0.0, 1.0)
            * (1.0 - smoothstep(0.25, 0.45, scene.sun.y));
        let up = smoothstep(0.03, 0.3, view_dir.y) * (1.0 - toward_sun);
        // Most in the morning, less at noon: with the clouds counted as sky the noon blue between
        // them went to saturation 75 against Bliss's 48 and the clouds' shaded bellies steel blue,
        // while 08:00's stayed 35 against 45 (skf).
        let k = 1.0 + (1.3 - 0.9 * smoothstep(0.45, 0.8, scene.sun.y)) * open * up;
        col = max(vec3(y) + (col - vec3(y)) * k, vec3(0.0));
        // And dimmer by day: ours read brighter than Bliss's at every hour (mc_forest 08:00
        // 216 against 208, noon 217 against 192, 17:00 193 against 171). The day's brightening
        // below leaves it out (on it too, the 08:00 sky went to 224, gr2).
        // (30%: at 15% the sky, mostly bright cloud on the curve's shoulder, barely moved, noon 216
        // to 213, gr3.)
        // (25%: with the clouds dimmed too, 30% took the blue between them to 155 against 172, skf.)
        col *= 1.0 - 0.25 * open;
    }
    if pass_.bloom != 0u {
        let glow = bloom_tap(pass_.bloom - 1u, uv);
        let air = clamp(max(rain_amount(), air_mist()), 0.0, 1.0);
        // Bloomy fog (Bliss's): where mist covers the view (the mist volume's own opacity there,
        // `froxels`), it takes much more of the glow, so thick mist reads as soft light rather than
        // a grey wall, and its banks' noise melts.
        // Not in rain: its mist taking the glow too turned a storm's land to milk (the storm sheet,
        // 11-05), where Bliss's stays dark and readable.
        let fog = mist_over(uv, pass_) * (1.0 - 0.85 * rain_amount());
        // Or by day added on top, as Bliss's (`base:look_bloom_add`, read raw: 0 as made, 1 all the
        // way): the glow x 0.5 E^0.2 (0.23 at its noon exposure) x (1.5 - 2 r^2), so +35% at the
        // centre and +12% in the corners (`composite11.fsh:99, 141, 154`; Research's code read,
        // 11-22). The mist's share stays mixed.
        let add = clamp(fantasy_opt(OPT_BLOOM_ADD), 0.0, 1.0) * smoothstep(0.0, 0.15, scene.sun.y);
        let kept = BLOOM_MIX * (1.0 + air * (1.0 - rain_amount())) * (1.0 - add);
        col = mix(col, glow, clamp((kept + fog * 0.6) * fantasy_opt(OPT_BLOOM), 0.0, 0.8));
        // The mist banks' share too (`bank_hidden`), as Bliss's bloomy fog takes its fog's (its
        // BLOOMY_FOG 1.25 x 0.75: up to 0.94 of the glow where the mist hides all).
        col = mix(col, glow, bloomy_fog(uv, pass_) * fantasy_opt(OPT_BLOOM));
        let r2 = dot(uv - vec2(0.5), uv - vec2(0.5));
        // Bliss's E^0.2 follows its eye: a dark view it brings up gets more of the glow too (its
        // sunlit ravine's shade warm with the dirt's glow, 46 38 32 on the ceiling, where ours with
        // the noon vista's 0.234 stayed a blue grey, 61 71 92: PC lkhue1, 11-24). Ours relative to
        // the noon vista, where the exposure is about 1.
        var eye = 1.0;
        if pass_.exposure != 0u {
            let e = textureLoad(textures[render_target(pass_.exposure - 1u)], vec2(0, 0), 0).g;
            if e == e && e > 0.0 {
                eye = pow(pow(auto_exposure(e), fantasy_opt(OPT_AUTO_EXPOSURE)), 0.2);
            }
        }
        col += glow * 0.234 * eye * (1.5 - 2.0 * r2) * add * fantasy_opt(OPT_BLOOM);
    }
    // Veiling glare: a little of the sky's light over the whole picture, as a lens and the eye
    // scatter it, so the darkest shade is a dim sky blue, not black. In Bliss's own world (imported)
    // its shade is blue at every distance (sRGB 27 47 69 at noon), where ours went to 0 0 0 in the
    // curve's toe (Tester 2's calm noon: the shaded block sides; more fill light didn't lift them,
    // sh1b). Not at night or in rain.
    // As much as the view is bright (the exposure's mean against an average sunlit view's), as a
    // lens's glare is: at a fixed share of the sky's light, a dark forest's shade went a neutral
    // blue-grey (shaded leaves' hue 172-180°, saturation 0.17-0.20) where Bliss's is green and
    // near black (69-107°, 0.92-1.0); without the glare ours went green again (Trees' runs
    // trb_s2, Bliss's world, mc_world_forest). Open land keeps it.
    var lens = 1.0;
    if pass_.exposure != 0u {
        let m = textureLoad(textures[render_target(pass_.exposure - 1u)], vec2(0, 0), 0).g;
        if m == m && m > 0.0 {
            lens = clamp(m / EXPOSURE_REF, 0.0, 1.5);
        }
    }
    let p = palette();
    col += (p.zenith * 0.4 + p.horizon * 0.6) * GLARE_HDR * max(fantasy_opt(OPT_GLARE), 0.0) * lens * smoothstep(-0.05, 0.2, scene.sun.y) * (1.0 - rain_amount());
    if pass_.exposure != 0u {
        let e = textureLoad(textures[render_target(pass_.exposure - 1u)], vec2(0, 0), 0).g;
        if e == e && e > 0.0 {
            col *= pow(auto_exposure(e), fantasy_opt(OPT_AUTO_EXPOSURE));
            // The land a little dimmer against the sky with the sun 30-55° up: in Bliss's own world
            // the sky matched at every hour (08:00 204 against 208, noon 189 against 192), the land
            // was over it (113 against 89 at 08:00, 132 against 113 at noon; 17:00 115 against 113).
            // Not the sky (its own dim is above), not in rain.
            let morning = smoothstep(0.38, 0.52, scene.sun.y);
            let land = 1.0 - 0.2 * morning + 0.06 * smoothstep(0.6, 0.82, scene.sun.y);
            // The near land only, fading out from 300 to 900 blocks: on the far band too it took
            // mc_forest's noon far land from 135 to 109 (Bliss's 148, Far view's measure).
            let d = max(textureLoad(textures[render_target(pass_.depth)], px, 0).r, 1e-7);
            let wp = scene.inv_view_proj * vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
            let near = 1.0 - smoothstep(300.0, 900.0, length(wp.xyz / wp.w));
            col *= mix(1.0, land, (1.0 - rain_amount()) * select(1.0, 0.0, sky_px) * near * (1.0 - exposure_abs()));
            // Evening twilight, the sun just under the horizon in the west: the land lit up against the
            // sky, as Bliss's evening (its own world at 19:00: land 86 against a sky of 138, ours 60
            // against 162; a stronger exposure lifted both, tw1). Its morning at the same depth stays
            // a dark blue, as ours. Not out to the far ridges, which meet the sky's own colour, and
            // not into the night (dark by design).
            let dusk = smoothstep(0.05, -0.05, scene.sun.x) * smoothstep(0.03, -0.02, scene.sun.y) * smoothstep(-0.16, -0.08, scene.sun.y);
            let near_dusk = 1.0 - smoothstep(600.0, 1500.0, length(wp.xyz / wp.w));
            col *= mix(1.0, TWILIGHT_LAND_HDR, dusk * (1.0 - rain_amount()) * select(1.0, 0.0, sky_px) * near_dusk);
        }
    }
    return col;
}
