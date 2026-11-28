// Contact shadows, their half-size part (`post_low`; upsampled by depth in `post/contact.wgsl`).
// Contact shadows (chiacraft's shader pack turns them on, `mods/base/src/shaderpack.rs`): how much
// of the space around each point is closed in by what is drawn near it, from the world's depth.
// Corners, the ground under an overhang, the foot of a wall and the gaps between leaves darken a
// little more than the blocks' own corner shading does; open ground and the sky stay as they are.
// Kept gentle on purpose (2 to 4% in shaded spots, Ronald's choice on 2026-11-04): the sun shadows
// do the visible shading, and stronger darkening here once darkened grass and the held hand.

const CONTACT_DIRS: i32 = 8;

// The surface's normal at `uv` from its neighbours' depth, taking on each axis the neighbour on the
// same surface (the nearer in depth), so block edges do not smear it. Two pixels out, not one: on a
// flat floor seen at a slant the next pixel's depth step was all rounding, and the normal it gave
// tipped by rows, which the rise test below turned into level bands across the floor (the stone
// floor with reflections off, mm8-mm9; with them on this pass never ran).
fn contact_normal(p: PostPixel, uv: vec2<f32>, pos: vec3<f32>) -> vec3<f32> {
    let px = 2.0 / p.size;
    let l = post_position(p, uv - vec2(px.x, 0.0)) - pos;
    let r = post_position(p, uv + vec2(px.x, 0.0)) - pos;
    let u = post_position(p, uv - vec2(0.0, px.y)) - pos;
    let d = post_position(p, uv + vec2(0.0, px.y)) - pos;
    let dx = select(-l, r, dot(r, r) < dot(l, l));
    let dy = select(-u, d, dot(d, d) < dot(u, u));
    // On a thin edge (a grass blade, a flower) both neighbours are on something else: no slope.
    let gap = length(pos) * 0.08 + 0.3;
    if min(dot(l, l), dot(r, r)) > gap * gap || min(dot(u, u), dot(d, d)) > gap * gap {
        return vec3(0.0);
    }
    var n = normalize(cross(dy, dx) + vec3(0.0, 1e-6, 0.0));
    if dot(n, pos) > 0.0 {
        n = -n;
    }
    return n;
}

// How much this pixel darkens (1 not at all), its directions turned by `turn` (0..1).
fn contact_dark(p: PostPixel, turn_in: f32) -> f32 {
    let depth = post_depth(p, p.uv);
    // The sky, or the eye in a liquid.
    if depth <= 0.0 || abs(scene.params.x - 0.6 * scene.params.y) > 0.5 {
        return 1.0;
    }
    let pos = post_position(p, p.uv);
    let dist = length(pos);
    // The hand (drawn with its own projection, within reach of the eye) and far away (noise).
    if dist < 1.6 || dist > 64.0 {
        return 1.0;
    }
    let n = contact_normal(p, p.uv, pos);
    if dot(n, n) < 0.5 {
        return 1.0;
    }
    // Look about a block around: its size on the screen at this distance.
    let reach = 1.2;
    let c = scene.view_proj * vec4(pos + vec3(reach, 0.0, 0.0), 1.0);
    let c0 = scene.view_proj * vec4(pos, 1.0);
    let radius = clamp(length(c.xy / c.w - c0.xy / c0.w) * 0.5, 2.0 / p.size.y, 0.12);
    let turn = turn_in * 6.2831853 / f32(CONTACT_DIRS);
    var closed = 0.0;
    // Strength under 0.75 (the Low setting): as dark, from half the directions.
    let cheap = p.strength < 0.75;
    let dirs = select(CONTACT_DIRS, CONTACT_DIRS / 2, cheap);
    for (var i = 0; i < dirs; i++) {
        let a = turn + f32(i) * 6.2831853 / f32(dirs);
        let dir = vec2(cos(a), sin(a) * p.size.x / p.size.y);
        // Two distances along each direction.
        for (var k = 1; k <= 2; k++) {
            let at = p.uv + dir * radius * (f32(k) * 0.5);
            if at.x < 0.0 || at.x > 1.0 || at.y < 0.0 || at.y > 1.0 {
                continue;
            }
            if post_depth(p, at) <= 0.0 {
                continue;
            }
            let to = post_position(p, at) - pos;
            let len = length(to);
            // What rises above the surface close by closes it in; far behind or below, not.
            let rise = max(dot(n, to / max(len, 1e-4)) - 0.35, 0.0);
            closed += rise * (1.0 - smoothstep(reach * 0.6, reach * 1.6, len));
        }
    }
    closed /= f32(CONTACT_DIRS) * 2.0;
    let fade = 1.0 - smoothstep(24.0, 64.0, dist);
    closed *= f32(CONTACT_DIRS) / f32(dirs);
    let dark = 1.0 - clamp(closed * 2.8, 0.0, 0.5) * fade * select(min(p.strength, 1.0), 1.0, cheap);
    return dark;
}

fn low(p: PostPixel) -> vec4<f32> {
    // Bliss's SSAO (base's `look_ssao`, option 81; on the land lit from the sky, options 70 and 71, as `land_from_sky`) in its place: nothing to work out.
    if scene.frame.x > 0.5 && scene.frame_look.x > 0.5 && scene.options[17][2] > 0.5 && scene.options[17][3] > 0.5 && scene.options[20][1] > 0.5 {
        return vec4(1.0, 0.0, 0.0, 1.0);
    }
    // Turned by a 4x4 ordered pattern over this half-size image (2x2 at Low), the same every frame,
    // as the far shade's (`post_low/far_ao.wgsl`): the full-size part averages each such block on
    // its own surface (`contact_filtered`), so every turn meets in a pixel and no grain is left.
    // (A hash per texel, white noise, came out as grain the upsampling could not average away.)
    let px = vec2<u32>(p.uv * p.size * 0.5);
    let bayer = array<u32, 16>(0u, 8u, 2u, 10u, 12u, 4u, 14u, 6u, 3u, 11u, 1u, 9u, 15u, 7u, 13u, 5u);
    let bayer2 = array<u32, 4>(0u, 2u, 3u, 1u);
    var turn = (f32(bayer[(px.y & 3u) * 4u + (px.x & 3u)]) + 0.5) / 16.0;
    if p.strength < 0.75 {
        turn = (f32(bayer2[(px.y & 1u) * 2u + (px.x & 1u)]) + 0.5) / 4.0;
    }
    return vec4(contact_dark(p, turn), 0.0, 0.0, 1.0);
}
