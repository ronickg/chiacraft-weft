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
    @location(7) @interpolate(flat) strike: vec2<f32>,
}

// Core rain advances (3 + random) * 3/32 turns per tick at 20 Hz.
// Each turn spans four blocks. Apply the same speed scale
// to the falling phase, wind angle and length of a streak.
const RAIN_RATE = 0.375;
const RAIN_SPACING = 4.0 * RAIN_RATE;

fn rain_speed(seed: u32) -> f32 {
    return (3.0 + f32(seed & 255u) / 255.0) * 7.5 * RAIN_RATE;
}

// Advect coherent gusts with accumulated wind displacement. Multiplying
// absolute time by the current speed would jump when a front changes
// direction. Both ends of a strip sample the same world-space column.
fn rain_slope(column: vec2<f32>, wind: vec2<f32>, seed: u32) -> vec2<f32> {
    let air = weather_gust(column, scene.weather_flow.xy, wind);
    // Match the column's fall-rate variation. The soft limit keeps the
    // top inside the neighbourhood during strong winds.
    let speed = rain_speed(seed);
    return air * inverseSqrt(speed * speed + 2.56 * dot(air, air));
}

@vertex
fn vs(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VOut {
    let w = columns[ii];
    let c = CORNER[vi % 6u];
    // Extra columns from exposed lips and leaf undersides. Restrict
    // their quads to the narrow stream, with a fixed point of release.
    if w.air.w >= 3u {
        let leaf = w.air.w == 7u;
        let seed = w.data.z;
        let jitter = vec2(fall_hash(seed, vec2(11, 0)), fall_hash(seed, vec2(13, 0))) - 0.5;
        let lip = select(vec2(0.0, 1.0), vec2(1.0, 0.0), w.air.w <= 4u)
            * select(1.0, -1.0, (w.air.w & 1u) == 0u);
        let source = w.place.xz + select(0.425 * lip + jitter * (1.0 - abs(lip)) * 0.74, jitter * 0.76, leaf);
        let across = normalize(vec2(source.y, -source.x) + vec2(1e-5, 0.0));
        let height = w.place.w - w.place.y;
        let down = c.y * height;
        let flow = weather_gust(scene.eye.xz + source, scene.weather_flow.xy, wind_now());
        let lean = flow * inverseSqrt(400.0 + dot(flow, flow)) * select(0.24, 0.18, leaf);
        let at = source + (c.x - 0.5) * 0.12 * across + lean * down;
        var drip: VOut;
        drip.rel = vec3(at.x, w.place.w - down, at.y);
        drip.clip = scene.view_proj * vec4(drip.rel, 1.0);
        drip.uv = vec2((c.x - 0.5) * 0.12, down);
        drip.above_base = height - down;
        drip.air = w.air;
        drip.data = w.data;
        // Reject a cold source even if its landing point is below the snow line.
        let warm = rain_fog_at(scene.eye.y + w.place.w);
        drip.alpha = w.uv.w * warm * (1.0 - smoothstep(6.0, 8.5, length(source)));
        return drip;
    }
    var centre = w.place.xz;
    var strike = vec2(0.0);
    if w.wind.w > 0.0 && w.air.w == 1u && w.data.w < 64u {
        let hit = rain_strike(vec2<i32>(floor(scene.eye.xz + centre)));
        centre += hit.offset;
        strike = vec2(hit.age, hit.energy);
    }
    let across = normalize(vec2(centre.y, -centre.x) + vec2(1e-4, 0.0));
    let xz = centre + across * (c.x - 0.5);
    var world = vec3(xz.x, mix(w.place.w, w.place.y, c.y), xz.y);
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
    // Sample at both ends of each falling strip. Source runoff above
    // was emitted by a real roof or leaf and retains its own lifetime.
    let wpos = atmosphere_eye() + world;
    let cell = storm_cell(world.xz);
    out.alpha *= precipitation_volume(wpos, cell);
    out.above_base = dy;
    out.strike = strike;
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

// Analytic flakes and motion-blurred drops. Subpixel coverage scales
// with the projected width so a distant shower doesn't turn into bars.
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

// At distance y below the source, solve y = v0*t + g*t*t/2
// for the release time. Multiple beads can occupy a long fall without
// separate particles. A slow bead stretches as it picks up speed.
fn runoff_drop(in: VOut, px: f32) -> f32 {
    let seed = in.data.z;
    let leaf = in.air.w == 7u;
    let y = max(in.uv.y, 0.0);
    let rate = mix(0.68, 1.18, fall_hash(seed, vec2(8, 1))) * select(5.5, 1.6, leaf);
    let launch = select(0.9, 0.25, leaf);
    let speed = sqrt(launch * launch + 19.62 * y);
    let age = (speed - launch) / 9.81;
    let clock = (scene.params.w - age) * rate + fall_hash(seed, vec2(2, 4));
    let drop = vec2(i32(floor(clock + 0.5)), 3);
    let size = fall_hash(seed, drop);
    let radius = mix(0.005, 0.011, size) * select(1.0, 0.8, leaf);
    let width = max(radius, px * 0.7);
    let x = in.uv.x - (fall_hash(seed + 31u, drop) - 0.5) * 0.018 * smoothstep(0.0, 0.45, y);
    let dy = (fract(clock + 0.5) - 0.5) * speed / rate;
    let half_len = radius + speed * select(0.012, 0.007, leaf);
    let uv = vec2(x / width, dy / half_len);
    let bead = exp(-1.65 * dot(uv, uv)) * radius / width;
    let run = select(0.26 * exp(-x * x / 0.00005 - 4.0 * y) * local_rain(), 0.0, leaf);
    return min(1.0, bead + run);
}

// Leave a margin for spray on both sides of each drop.
fn rain_center(seed: u32, id: vec2<i32>) -> f32 {
    return 0.22 + 0.56 * fall_hash(seed + 7u, id);
}

// A jittered head inside each cell breaks the regular train of drops.
// Leave room for the trail and at least 0.9 blocks between impacts.
fn rain_head(seed: u32, id: vec2<i32>) -> f32 {
    return 0.25 + 0.6 * fall_hash(seed + 61u, id);
}

@fragment
fn fs(in: VOut) -> WeatherOut {
    look_init();
    // Across the strip (0..1 block, with snow's drift) and down it (blocks, falling with time).
    let x = fract(in.uv.x * 4.0);
    let y = in.uv.y * 4.0;
    // Blocks a pixel covers across the strip (before any branch: derivatives need every pixel).
    let px = max(fwidth(in.uv.x * 4.0), 1e-4);
    let drip = in.air.w >= 3u;
    if in.alpha <= 0.0 {
        discard;
    }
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
    if drip {
        if snow || in.alpha <= 0.0 {
            discard;
        }
        cover = runoff_drop(in, px * 0.25);
        impact = cover * (1.0 - smoothstep(0.0, 0.12, in.above_base));
    } else if snow {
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
        // y is phase minus world height. Slow only the phase so
        // climbing and clipping a column cannot move the shower.
        // One cell per CPU turn preserves its 1024-turn wrap.
        let lane = i32(floor(x * 4.0));
        let lx = fract(x * 4.0);
        let down = y * RAIN_RATE - (scene.eye.y + in.rel.y) * (1.0 - RAIN_RATE);
        let cycle = down / RAIN_SPACING + fall_hash(seed, vec2(lane, 0));
        let id = vec2(lane, i32(floor(cycle)) & 1023);
        let trail = fract(cycle) * RAIN_SPACING - rain_head(seed, id);
        if trail >= 0.0 && trail < 0.22 {
            let size = fall_hash(seed + 13u, id);
            let exposure = mix(0.009, 0.019, fall_hash(seed + 41u, id));
            let along = trail / (rain_speed(seed) * exposure);
            let dx = (lx - rain_center(seed, id)) * 0.25;
            // Spread a nearby drop's energy over its defocused footprint.
            // A narrow, fully lit centre reads as a wire against a dark sky.
            let radius = mix(0.0036, 0.0075, size);
            let defocus = 0.013 * (1.0 - smoothstep(1.0, 5.0, length(in.rel)));
            let width = sqrt(radius * radius + px * px + defocus * defocus);
            let across = exp(-0.85 * (dx / width) * (dx / width));
            let profile = smoothstep(0.0, 0.25, along) * (1.0 - smoothstep(0.35, 1.0, along));
            cover = across * profile * (radius / width) * (0.58 + 0.42 * size);
        }
        // The strongest impacts have a matching ring in film_rings.
        // Follow the same tilted strip as the finer rain. Fade in the
        // last metre of the fall and split the head at contact.
        if in.strike.y > 0.0 && in.above_base < 1.2 && abs(x - 0.5) < 0.12 {
            let age = in.strike.x;
            let energy = in.strike.y;
            let t = clamp(age / 0.115, 0.0, 1.0);
            let radius = 0.009 * energy;
            let spread = sqrt(radius * radius + px * px);
            let dx = abs(x - 0.5) - 0.075 * t;
            let h = max(-age, 0.0) * rain_speed(seed) + 0.20 * t * (1.0 - t) * energy;
            let half_length = mix(0.058, spread, smoothstep(-0.009, 0.006, age));
            let d = vec2(dx / spread, (in.above_base - h) / half_length);
            let drop = exp(-dot(d, d)) * (radius / spread) * (1.0 - smoothstep(0.65, 1.0, t))
                * (1.0 - smoothstep(0.65, 1.18, in.above_base));
            cover = max(cover, drop);
            impact = drop * smoothstep(-0.03, 0.0, age);
        }
        if in.air.w == 1u && in.above_base < 0.10 {
            // At the ground the phase counts down. Before this cell's
            // head arrives, the previous impact belongs to the next row.
            let landing = cycle + in.above_base / RAIN_SPACING;
            var hit = vec2(lane, i32(floor(landing)) & 1023);
            let at = fract(landing) * RAIN_SPACING;
            var age = rain_head(seed, hit) - at;
            if age < 0.0 {
                hit.y = (hit.y + 1) & 1023;
                age = RAIN_SPACING + rain_head(seed, hit) - at;
            }
            let energy = fall_hash(seed + 13u, hit);
            if age < 0.9 && energy > 0.5 {
                let side = (lx - rain_center(seed, hit)) * 0.25;
                let split = fall_hash(seed + 19u, hit);
                let primary = (side < 0.0) == (split < 0.5);
                let scatter = fall_hash(seed + select(23u, 29u, primary), hit);
                let lift = (0.012 + 0.036 * energy) * select(0.48, 1.0, primary);
                let t = min(age / (0.9 * sqrt(lift / 0.048)), 1.0);
                // Only airborne beads drift downwind. The impact itself
                // stays fixed even as the gust tilts the falling rain.
                let drift = in.drift * 0.032 * t * t;
                let room = min(lx, 1.0 - lx) * 0.25;
                let reach = (0.025 + 0.034 * scatter) * t + select(drift, -drift, side < 0.0);
                let radius = (0.004 + 0.004 * energy) * select(0.78, 1.0, primary);
                let blur = max(radius, px * 0.72);
                let delta = vec2(abs(side) - reach, in.above_base - 4.0 * lift * t * (1.0 - t));
                let bead = exp(-dot(delta, delta) / (blur * blur));
                let weight = select(0.64 * smoothstep(0.58, 0.84, energy), 1.0, primary);
                let spray = smoothstep(0.0, 0.022, room) * bead * weight * (radius * radius / (blur * blur))
                    * (1.0 - smoothstep(0.55, 1.0, t)) * (1.0 - smoothstep(5.0, 9.0, length(in.rel)));
                impact = max(impact, spray);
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
    let visible = select(max(cover * near, impact * smoothstep(0.45, 1.2, length(in.rel))),
        cover * smoothstep(0.22, 0.75, length(in.rel)) * 1.35, drip);
    // (Rain at 0.6 drew bright white lines over a storm's dark deck.)
    var strength = select(0.42, 0.95, snow);
    if land_from_sky() {
        // Preserve the independent weather mask when colour is disabled.
        strength = select(2.4, 0.95, snow) * max(fantasy_opt(OPT_WEATHER), 0.0);
        let near_mask = 1.0 - smoothstep(8.0, 10.0, length(in.rel.xz));
        let mask = min(cover * in.alpha * near_mask, 1.0);
        var a = min(visible * in.alpha * strength, 1.0);
        var colour = tint * light * 1.15;
        if !snow {
            // light_weather includes forward scattering and local lamps.
            // A translucent drop also reflects some of the sky. Gate that
            // component by actual sky access, including under tree cover.
            let sky_access = sample_light.x * sample_light.x;
            let sky = palette().ambient * 0.14 + palette().horizon * 0.042;
            let lamp = smoothstep(0.25, 0.90, max(sample_light.y, max(sample_light.z, sample_light.w)));
            let scatter = select(0.38 + 0.08 * lamp, 0.36, drip);
            a = min(a * scatter, 0.30) * (1.0 - smoothstep(7.5, 10.0, length(in.rel.xz)));
            colour = mix(tint, vec3(0.96), lamp) * (light + sky * sky_access);
        }
        return WeatherOut(vec4(display(colour), a), vec4(0.0, 0.0, -1.0, min(max(mask, a) * 2.5, 1.0)));
    }
    let a = min(visible * in.alpha * strength, 1.0);
    return WeatherOut(vec4(display(haze(tint * light * select(1.0, 1.15, snow), in.rel)), a), vec4(0.0, 0.0, -1.0, min(a * 2.5, 1.0)));
}
