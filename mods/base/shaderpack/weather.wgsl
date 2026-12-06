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
    @location(3) dist: f32,
    @location(4) rel: vec3<f32>,
    // How far the strip's picture has fallen (its own offset, in its texture's units).
    @location(5) @interpolate(flat) fall: f32,
}

@vertex
fn vs(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VOut {
    let w = columns[ii];
    let c = CORNER[vi % 6u];
    let across = normalize(vec2(w.place.z, -w.place.x) + vec2(1e-4, 0.0));
    var world = vec3(w.place.x + across.x * (c.x - 0.5), mix(w.place.w, w.place.y, c.y), w.place.z + across.y * (c.x - 0.5));
    // Drops come in on the wind: higher up they are further upwind (rain falls about 7 m/s).
    world = vec3(world.x - wind_now().x / 7.0 * (world.y - w.place.w), world.y, world.z - wind_now().y / 7.0 * (world.y - w.place.w));
    var out: VOut;
    out.clip = scene.view_proj * vec4(world, 1.0);
    out.uv = vec2(w.uv.x + c.x * 0.25, w.uv.y + (c.y - 1.0) * w.uv.z);
    out.data = w.data;
    out.alpha = w.uv.w;
    out.dist = length(world);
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
        // Three lanes a block; in each a drop every three and a half blocks down.
        let lane = floor(x * 3.0);
        let lx = fract(x * 3.0);
        let h = fall_hash(seed, vec2(i32(lane), 0));
        let h2 = fall_hash(seed + 7u, vec2(i32(lane), 0));
        let period = 3.5;
        let k = floor(y / period + h);
        let hk = fall_hash(seed + 13u, vec2(i32(lane), i32(k)));
        // (bliss-rain 12-06, Ronald: "short, soft, see-through") 0.3 to 0.55 blocks: at 0.8 to 1.5 the
        // near drops crossed half the screen as long dark lines over a bright sky (bdc 17).
        let len = 0.3 + 0.25 * hk;
        let along = fract(y / period + h) * period / len;
        if along < 1.0 {
            let cx = 0.25 + 0.5 * h2;
            let dx = (lx - cx) / 3.0;
            let w = 0.012;
            let soft = max(w, px * 0.8);
            let across = exp(-(dx / soft) * (dx / soft) * 2.0);
            let ends = smoothstep(0.0, 0.25, along) * smoothstep(1.0, 0.55, along);
            cover = across * ends * (w / soft);
        }
    }
    if cover < 0.004 {
        discard;
    }
    // Where the land is lit from the physical sky, Bliss's weather (all_particles.fsh with WEATHER,
    // method only; Ronald, 11-25: "copy Bliss exactly"): no colour of its own, only its cover in
    // the motion image's w (as before, for the temporal anti-aliasing), which thins the bloomy fog
    // where a drop or flake lies (`bloomy_fog`). The drawing stays for the other looks. Only within
    // the 10 blocks round the eye Minecraft draws its weather in (fancy), which is all Bliss's mask
    // ever holds: ours reaches far. (The dark spots over lkwxA1's snow plains were far puddles, not
    // this: lkwxA2 kept them; 379efefc's gate took them.)
    let light = light_weather(unpack_light(in.data.y), in.rel);
    // Drops a pale grey-blue, flakes white; fading out right by the eye.
    let tint = select(vec3(0.78, 0.84, 0.92), vec3(1.0, 1.0, 1.04), snow);
    // Flakes from 3 blocks out, full by 8: nearer, each a soft disc a tenth of the screen wide, and over
    // the land below a snowy deck they read as dirt on the lens (wx_band2 y300, Planner 11-26).
    let near = smoothstep(select(1.5, 3.0, snow), select(6.0, 8.0, snow), length(in.rel));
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
        var a = min(cover * in.alpha * strength * near, 1.0);
        // (bliss-rain 12-06) The drops faint and only where Minecraft draws its weather, 10 blocks round
        // the eye (Bliss's, method only): out to the strips' end they made a curtain of dark lines over
        // the land and the sky; past the ring the fog's rain carries it. Snow as before.
        if !snow {
            a = min(a * 0.45, 0.35) * (1.0 - smoothstep(10.0, 16.0, length(in.rel.xz)));
        }
        // Rain lit as the air round it (the sky's light, not a shaded surface's): a drop is clear, so it
        // reads pale, not as a dark line over a bright sky.
        let wet_light = select(max(light, palette().ambient * 0.9 + palette().horizon * 0.25), light, snow);
        return WeatherOut(vec4(display(tint * wet_light * select(1.0, 1.15, snow)), a), vec4(0.0, 0.0, -1.0, min(max(mask, a) * 2.5, 1.0)));
    }
    let a = min(cover * in.alpha * strength * near, 1.0);
    return WeatherOut(vec4(display(haze(tint * light * select(1.0, 1.15, snow), in.rel)), a), vec4(0.0, 0.0, -1.0, min(a * 2.5, 1.0)));
}
