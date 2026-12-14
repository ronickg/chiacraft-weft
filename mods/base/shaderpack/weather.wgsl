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
    // How far the strip's picture has fallen (its own offset, in its texture's units).
    @location(5) @interpolate(flat) fall: f32,
    @location(6) @interpolate(flat) air: vec4<u32>,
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
    let slope = wind / max(10.0, length(wind) * 2.0);
    // When flying with no floor in range, the clip plane advances in
    // whole blocks. Use the continuous eye height for that case.
    let anchor = select(smoothstep(-10.0, -7.0, w.place.y), 0.0, w.air.w == 0u);
    let rain_y = mix(world.y, dy, anchor);
    let offset = select(wind / 7.0 * (world.y - w.place.w), slope * rain_y, w.wind.w > 0.0);
    world -= vec3(offset.x, 0.0, offset.y);
    var out: VOut;
    out.clip = scene.view_proj * vec4(world, 1.0);
    out.uv = vec2(w.uv.x + c.x * 0.25, w.uv.y + (c.y - 1.0) * w.uv.z);
    out.data = w.data;
    let r = length(w.place.xz);
    // Hide changes to the set of columns as the camera crosses a block.
    let edge = smoothstep(0.72, 1.3, r) * (1.0 - smoothstep(8.2, 9.5, r));
    out.alpha = w.uv.w * select(1.0, edge, w.wind.w > 0.0);
    out.above_base = dy;
    out.air = w.air;
    out.rel = world;
    out.fall = w.uv.y;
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
    let mixed = fall_hash(seed + 53u, vec2<i32>(floor(vec2(x * 4.0, y))));
    let above = in.data.w < 64u && height > (mixed - 0.5) * 12.0;
    let snow = in.data.w >= 64u || above;
    var cover = 0.0;
    var impact = 0.0;
    if snow {
        // Cells a quarter block each way; a flake in some of them, somewhere in the cell.
        // Above the line on a rain strip: the flakes' places along it in the strip's own blocks, and
        // only their fall slowed (scaling the whole of it stretched each flake five times tall).
        let slow = (in.uv.y - in.fall) * 4.0 + in.fall * 4.0 * 0.2;
        let q = vec2(x * 4.0, select(y, slow, above) * 4.0);
        let cell = vec2<i32>(floor(q));
        let h = fall_hash(seed, cell);
        if h < 0.45 {
            let h2 = fall_hash(seed + 17u, cell);
            let h3 = fall_hash(seed + 31u, cell);
            let sway = sin(q.y * 0.575 + h * 40.0) * 0.12;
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
        let width = mix(0.004, 0.009, jitter);
        let soft = max(width, px * 0.72);
        let along = fract(cycle) * 4.0 / (0.32 + 0.44 * jitter);
        if along < 1.0 {
            let across = exp(-1.65 * (dx / soft) * (dx / soft));
            let ends = smoothstep(0.0, 0.22, along) * (1.0 - smoothstep(0.78, 1.0, along));
            cover = across * ends * width / soft;
        }
        if in.air.w == 1u && in.above_base < 0.15 {
            // Reconstruct the last drop to cross the floor here. Its
            // trailing end launches a pair of short outward arcs.
            let landing = cycle + in.above_base * 0.25;
            let age = fract(-landing) * 4.0;
            if age < 2.6 {
                let hit = vec2(lane, i32(ceil(landing)) & 1023);
                let side = (lx - (0.34 + 0.32 * fall_hash(seed + 7u, hit))) / 3.0;
                let t = age / 2.6;
                let reach = 0.09 * t;
                let lift = (0.065 + 0.05 * fall_hash(seed + 13u, hit)) * 4.0 * t * (1.0 - t);
                let radius = max(0.009, px * 0.7);
                let delta = vec2(abs(side) - reach, in.above_base - lift);
                let bead = exp(-dot(delta, delta) / (radius * radius));
                let fork = abs(abs(side) - in.above_base * 0.62);
                let jet = (1.0 - smoothstep(0.0, radius * 1.6, fork))
                    * (1.0 - smoothstep(lift * 0.65, lift + 0.005, in.above_base));
                impact = max(bead, jet * (1.0 - t)) * (1.0 - smoothstep(0.55, 1.0, t))
                    * (0.009 / radius) * (1.0 - smoothstep(5.0, 9.0, length(in.rel)));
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
            a = min(a * (0.28 + 0.68 * glint + 0.28 * impact), 0.77)
                * (1.0 - smoothstep(7.5, 10.0, length(in.rel.xz)));
        }
        // Rain lit as the air round it (the sky's light, not a shaded surface's): a drop is clear, so it
        // reads pale, not as a dark line over a bright sky.
        let wet_light = select(max(light, palette().ambient * 0.9 + palette().horizon * 0.25), light, snow);
        return WeatherOut(vec4(display(mix(tint, vec3(1.0), glint) * wet_light * select(1.0 + 1.35 * glint, 1.15, snow)), a), vec4(0.0, 0.0, -1.0, min(max(mask, a) * 2.5, 1.0)));
    }
    let a = min(visible * in.alpha * strength, 1.0);
    return WeatherOut(vec4(display(haze(tint * light * select(1.0, 1.15, snow), in.rel)), a), vec4(0.0, 0.0, -1.0, min(a * 2.5, 1.0)));
}
