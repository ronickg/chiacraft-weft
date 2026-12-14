// chiacraft's rain and snow: lit and graded like the world.
// Rain and snow: a strip standing in each column around the camera, one instance each. It turns
// toward the camera about the vertical only, so it stays upright wherever the camera looks.

var<private> CORNER: array<vec2<f32>, 6> = array<vec2<f32>, 6>(
    vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(1.0, 1.0), vec2(0.0, 0.0), vec2(1.0, 1.0), vec2(0.0, 1.0),
);

struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) data: vec4<u32>,
    @location(2) alpha: f32,
    @location(3) above_base: f32,
    @location(4) rel: vec3<f32>,
    @location(5) @interpolate(flat) drift: f32,
    @location(6) @interpolate(flat) air: vec4<u32>,
}

// Advect coherent gusts with accumulated wind displacement. Multiplying
// absolute time by the current speed would jump when a front changes
// direction. Both ends of a strip sample the same world-space column.
fn rain_slope(column: vec2<f32>, wind: vec2<f32>, seed: u32) -> vec2<f32> {
    let drift = scene.weather_flow.xy;
    let band = fire_noise2((column - drift) * 0.12, 51u);
    let eddy = fire_noise2((column - 0.68 * drift) * 0.31, 77u);
    let push = 1.0 + 0.56 * band + 0.15 * eddy;
    let air = wind * push + vec2(-wind.y, wind.x) * (0.21 * eddy);
    // Match the column's fall-rate variation. The soft limit keeps the
    // top inside the neighbourhood during strong winds.
    let speed = 10.5 + 3.5 * f32(seed & 255u) / 255.0;
    return air * inverseSqrt(speed * speed + 2.56 * dot(air, air));
}

@vertex
fn vs(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VOut {
    let w = columns[ii];
    let c = CORNER[vi % 6u];
    let across = normalize(vec2(w.place.z, -w.place.x) + vec2(1e-4, 0.0));
    var world = vec3(w.place.x + across.x * (c.x - 0.5), mix(w.place.w, w.place.y, c.y), w.place.z + across.y * (c.x - 0.5));
    // Rain ends at the column that stopped it. The top moves with
    // camera height, so anchoring there dragged drops across roofs.
    let dy = world.y - w.place.y;
    let wind = wind_now();
    var slope = wind / max(10.0, length(wind) * 2.0);
    if w.wind.w > 0.0 && dot(wind, wind) > 0.0001 {
        let rain = 1.0 - smoothstep(-6.0, 6.0, scene.eye.y - SEA_LEVEL - scene.canopy.w);
        slope = mix(slope, rain_slope(scene.eye.xz + w.place.xz, wind, w.data.z), rain);
    }
    // When flying with no floor in range, the clip plane advances in
    // whole blocks. Use the continuous eye height for that case.
    let anchor = select(smoothstep(-10.0, -7.0, w.place.y), 0.0, w.air.w == 0u);
    let rain_y = mix(world.y, dy, anchor);
    let offset = select(wind / 7.0 * (world.y - w.place.w), slope * rain_y, w.wind.w > 0.0);
    world -= vec3(offset.x, 0.0, offset.y);
    var out: VOut;
    out.clip = scene.view_proj * vec4(world, 1.0);
    // The CPU supplies the phase at the top (c.y = 0). Subtracting
    // the strip length here made the whole shower jump on a climb.
    out.uv = vec2(w.uv.x + c.x * 0.25, w.uv.y + c.y * w.uv.z);
    out.data = w.data;
    let r = length(w.place.xz);
    // Hide changes to the set of columns as the camera crosses a block.
    let edge = smoothstep(0.72, 1.3, r) * (1.0 - smoothstep(8.2, 9.5, r));
    out.alpha = w.uv.w * select(1.0, edge, w.wind.w > 0.0);
    out.above_base = dy;
    out.drift = dot(slope, across);
    out.air = w.air;
    out.rel = world;
    return out;
}

// A hash of a column's seed and a cell in it, 0..1.
fn fall_hash(seed: u32, cell: vec2<i32>) -> f32 {
    var h = seed ^ (u32(cell.x) * 0x27d4eb2du) ^ (u32(cell.y) * 0x165667b1u);
    h = (h ^ (h >> 15u)) * 0x2c1b3c6du;
    h = (h ^ (h >> 12u)) * 0x297a2d39u;
    h = h ^ (h >> 15u);
    return f32(h & 0xffffffu) / 16777215.0;
}

// Drawn here, not from the picture's texels: as texels, rain's drops were thin vertical rectangles
// with hard edges, a stretch here and there of each strip, and snow's flakes a pixel or two, lost
// against a grey sky (Tester 2's weather sheet, 11-05). Rain is fine streaks, three lanes to a
// block, each a drop blurred by its fall (a block or so long, soft across and at its ends); snow
// round flakes a few centimetres across, tumbling a little as they come down. Both thinner than a
// pixel far off go fainter rather than wider, so a column far away is a soft veil, not a bar.
// Which is which by the precipitation's density (the engine's rain 0.1, snow 0.5; a mod's own
// picture, like ash, as flakes).
// Rain and snow over the world, and how much of the pixel they cover in the motion image's w
// (temporal anti-aliasing's reactive share: their streaks change every frame and would wash out
// gathered over frames; `taa.wgsl` takes that much more of this frame there). Its xy and depth say
// the camera's motion, which is what lies behind.
struct WeatherOut {
    @location(0) color: vec4<f32>,
    @location(1) motion: vec4<f32>,
}

@fragment
fn fs(in: VOut) -> WeatherOut {
    look_init();
    // Across the strip (0..1 block, with snow's drift) and down it (blocks, falling with time).
    let x = fract(in.uv.x * 4.0);
    let y = in.uv.y * 4.0;
    // Blocks a pixel covers across the strip (before any branch: derivatives need every pixel).
    let px = max(fwidth(in.uv.x * 4.0), 1e-4);
    let seed = in.data.z;
    // Up a mountain rain turns to snow above the snow line (`scene.canopy.w`, blocks above the sea:
    // the air's lapse, `vitals::air::LAPSE`), over a band about twelve blocks deep where both fall
    // (the Recrafted study, item 6). Its flakes come down at a fifth of the rain's pace.
    let height = scene.eye.y + in.rel.y - (SEA_LEVEL + scene.canopy.w);
    // Give each column a stable threshold. Sampling the falling rain
    // texture here made slow flakes blink across the mixed band.
    let mixed = fall_hash(seed + 53u, vec2<i32>(0));
    let above = in.data.w < 64u && height > (mixed - 0.5) * 12.0;
    let snow = in.data.w >= 64u || above;
    var cover = 0.0;
    var impact = 0.0;
    if snow {
        // Cells a quarter block each way; a flake in some of them, somewhere in the cell.
        // Above the line on a rain strip: the flakes' places along it in the strip's own blocks, and
        // only their fall slowed (scaling the whole of it stretched each flake five times tall).
        // y = falling phase - world height. Slow only the phase.
        // 3/16 gives 3072 flake cells per 4096-block phase wrap.
        let slow = y * 0.1875 - (scene.eye.y + in.rel.y) * 0.8125;
        let q = vec2(x * 4.0, select(y, slow, above) * 4.0);
        let period = select(16384, 3072, above);
        let row = i32(floor(q.y));
        let cell = vec2(i32(floor(q.x)), (row % period + period) % period);
        let h = fall_hash(seed, cell);
        if h < 0.45 {
            let h2 = fall_hash(seed + 17u, cell);
            let h3 = fall_hash(seed + 31u, cell);
            let sway = sin(fract(q.y) * 0.575 + h * 40.0) * 0.12;
            let at = vec2(0.25 + 0.5 * h2 + sway, 0.25 + 0.5 * h3);
            let r = mix(0.025, 0.05, h * 2.0) * 4.0;
            let d = length((fract(q) - at) * vec2(1.0, 1.0));
            let soft = max(r, px * 4.0 * 0.8);
            cover = (1.0 - smoothstep(soft * 0.5, soft, d)) * min((r * r) / (soft * soft), 1.0);
        }
    } else {
        // Each drop owns a landing point for its entire fall. Four
        // blocks per cycle divides the engine's 4096-block phase wrap.
        let lane = i32(floor(x * 3.0));
        let phase = fall_hash(seed, vec2(lane, 0));
        let cycle = y * 0.25 + phase;
        let id = vec2(lane, i32(floor(cycle)) & 1023);
        let jitter = fall_hash(seed + 13u, id);
        let lx = fract(x * 3.0);
        let dx = (lx - (0.34 + 0.32 * fall_hash(seed + 7u, id))) / 3.0;
        // Keep nearby streaks fine, with the original subpixel
        // coverage at distance so the storm still reads beyond lamps.
        let proximity = 1.0 - smoothstep(1.5, 6.0, length(in.rel));
        let width = mix(0.004, 0.009, jitter) * (1.0 - 0.43 * proximity);
        let soft = max(width, px * 0.72);
        let along = fract(cycle) * 4.0 / ((0.32 + 0.44 * jitter) * (1.0 - 0.32 * proximity));
        if along < 1.0 {
            let across = exp(-1.65 * (dx / soft) * (dx / soft));
            let ends = smoothstep(0.0, 0.22, along) * (1.0 - smoothstep(0.78, 1.0, along));
            cover = across * ends * (width / soft) * (1.0 - 0.30 * proximity);
        }
        if in.air.w == 1u && in.above_base < 0.10 {
            // Follow the last drop to its own lane and landing point.
            // Each side has an independent speed, lift and lifetime.
            // The second bead is occasional. No continuous jet connects
            // the beads to the floor.
            let landing = cycle + in.above_base * 0.25;
            let age = fract(-landing) * 4.0;
            if age < 2.1 {
                let hit = vec2(lane, i32(ceil(landing)) & 1023);
                let side = (lx - (0.34 + 0.32 * fall_hash(seed + 7u, hit))) / 3.0;
                let split = fall_hash(seed + 19u, hit);
                let primary = (side < 0.0) == (split < 0.5);
                let scatter = fall_hash(seed + select(23u, 29u, primary), hit);
                let energy = fall_hash(seed + 13u, hit);
                let lift = (0.025 + 0.063 * energy) * select(0.48, 1.0, primary);
                let t = min(age / (2.1 * sqrt(lift / 0.088)), 1.0);
                // Only airborne beads drift downwind. The impact itself
                // stays fixed even as the gust tilts the falling rain.
                let drift = in.drift * 0.045 * t * t;
                let reach = (0.034 + 0.044 * scatter) * t + select(drift, -drift, side < 0.0);
                let radius = (0.004 + 0.004 * energy) * select(0.78, 1.0, primary);
                let blur = max(radius, px * 0.72);
                let delta = vec2(abs(side) - reach, in.above_base - 4.0 * lift * t * (1.0 - t));
                let bead = exp(-dot(delta, delta) / (blur * blur));
                let weight = select(0.64 * smoothstep(0.58, 0.84, energy), 1.0, primary);
                impact = bead * weight * (radius * radius / (blur * blur))
                    * (1.0 - smoothstep(0.55, 1.0, t)) * (1.0 - smoothstep(5.0, 9.0, length(in.rel)));
                cover = max(cover, impact);
            }
        }
    }
    if cover < 0.004 {
        discard;
    }
    var sample_light = unpack_light(in.data.y);
    if !snow {
        let h = in.above_base;
        sample_light = mix(sample_light, unpack_light(in.air.x), clamp(h * 0.25, 0.0, 1.0));
        sample_light = mix(sample_light, unpack_light(in.air.y), clamp((h - 4.0) * 0.25, 0.0, 1.0));
        sample_light = mix(sample_light, unpack_light(in.air.z), clamp((h - 8.0) * 0.125, 0.0, 1.0));
        if any(scene.hand_light.rgb > vec3(0.0)) {
            sample_light = vec4(sample_light.x, max(sample_light.yzw, bliss_held_light(in.rel) * hand_flicker()));
        }
    }
    let light = light_weather(sample_light, in.rel);
    // Drops a pale grey-blue, flakes white; fading out right by the eye.
    let tint = select(vec3(0.78, 0.84, 0.92), vec3(1.0, 1.0, 1.04), snow);
    // Flakes from 3 blocks out, full by 8: nearer, each a soft disc a tenth of the screen wide, and over
    // the land below a snowy deck they read as dirt on the lens (wx_band2 y300, Planner 11-26).
    let near = smoothstep(select(0.85, 3.0, snow), select(3.4, 8.0, snow), length(in.rel));
    let lamp = smoothstep(0.18, 0.88, max(sample_light.y, max(sample_light.z, sample_light.w)));
    let glint = select(lamp * (1.0 - smoothstep(0.0, 0.42, scene.sun.y)), 0.0, snow);
    let visible = max(cover * near, impact * smoothstep(0.45, 1.2, length(in.rel)));
    // (Rain at 0.6 drew bright white lines over a storm's dark deck.)
    var strength = select(0.42, 0.95, snow);
    if land_from_sky() {
        // Over Bliss's mask (above) the flakes as before and the rain a faint streak, x the setting
        // (`base:look_weather`; 0 Bliss's own, the mask alone): with no colour at all neither rain
        // nor snow showed in a storm (wx_snow_B2, Planner 11-26).
        // (Rain at 0.12 did not show on open ground in a downpour, lksp_passBw lp_field_rain; dev's
        // 0.42 drew clear streaks. At 0.3 x 3 they still hardly showed; at 0.3 x 8 they read as rain,
        // grey over the stone and pale over the dark hillside, lksp_rainweightw. Thin as they are, a
        // pixel holds only part of a drop, so the rain's own strength is 2.4; snow stays as made.)
        strength = select(2.4, 0.95, snow) * max(fantasy_opt(OPT_WEATHER), 0.0);
        let near_mask = 1.0 - smoothstep(8.0, 10.0, length(in.rel.xz));
        let mask = min(cover * in.alpha * near_mask, 1.0);
        var a = min(visible * in.alpha * strength, 1.0);
        // Keep the daylight silhouette faint. Only locally lit
        // rain gets a bright core. Taper before the CPU column radius.
        if !snow {
            a = min(a * (0.28 + 0.52 * glint + 0.14 * impact), 0.62)
                * (1.0 - smoothstep(7.5, 10.0, length(in.rel.xz)));
        }
        // Rain lit as the air round it (the sky's light, not a shaded surface's): a drop is clear, so it
        // reads pale, not as a dark line over a bright sky.
        let wet_light = select(max(light, palette().ambient * 0.9 + palette().horizon * 0.25), light, snow);
        return WeatherOut(vec4(display(mix(tint, vec3(1.0), glint) * wet_light * select(1.0 + 0.95 * glint, 1.15, snow)), a), vec4(0.0, 0.0, -1.0, min(max(mask, a) * 2.5, 1.0)));
    }
    let a = min(visible * in.alpha * strength, 1.0);
    return WeatherOut(vec4(display(haze(tint * light * select(1.0, 1.15, snow), in.rel)), a), vec4(0.0, 0.0, -1.0, min(a * 2.5, 1.0)));
}
