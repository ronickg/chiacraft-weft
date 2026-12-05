// Contact shadows (chiacraft's shader pack turns them on, `mods/base/src/shaderpack.rs`): how much of
// the space around each point is closed in by what is drawn near it, from the world's depth. Worked
// out at half the size each way (`shaders/post_low/contact.wgsl`) and upsampled by depth here, so a
// darkening keeps to its own surface; without the half-size image, worked out here as before.
fn apply(p: PostPixel) -> vec4<f32> {
    // None of the pack's look path traced plain (`scene.rt.x` 3, `core:pt_plain`): the picture as
    // the engine draws it with no pack.
    if scene.rt.x > 2.5 {
        return p.color;
    }
    // Bliss's SSAO in the pack's lighting (base's `look_ssao`, option 81; on the land lit from the sky, options 70 and 71, as `land_from_sky`) takes this shade's place.
    if scene.frame.x > 0.5 && scene.frame_look.x > 0.5 && scene.options[17][2] > 0.5 && scene.options[17][3] > 0.5 && scene.options[20][1] > 0.5 {
        return p.color;
    }
    // Not on water (the world image's alpha, which the pack leaves at 0 for solid things and the
    // reflections before this keep; the engine passes it on to every effect since 11-28): its surface closes nothing in, and on the Mac (MoltenVK, M3
    // Max) a pool's flat top seen at a slant took level stripes from this pass, 8 pixels a pair,
    // 2 to 4% dark, over the whole water (Tester's macws1-9, 11-25: gone with fx_contact 0 alone,
    // not with post_low, froxels, reflections, TAA or the water's own terms; the PC's was smooth).
    if p.color.a > 0.02 {
        return p.color;
    }
    var dark: f32;
    if p.low != 0u {
        dark = contact_filtered(p, select(4, 2, p.strength < 0.75));
    } else if POST_LOW_ONLY {
        // Composed for the half-size parts (`POST_LOW_ONLY`): the full-size work is left out.
        dark = 1.0;
    } else {
        // At full size (the half-size parts off) one turn, the same on every pixel: no pattern.
        dark = contact_dark(p, 0.5);
    }
    return vec4(p.color.rgb * dark, p.color.a);
}

// The half-size darkening at this pixel from the `n` x `n` texels round it (4, or 2 at Low) on its
// own surface (as the far shade's `far_ao_filtered`): any such block holds each start turn once.
fn contact_filtered(p: PostPixel, n: i32) -> f32 {
    let low = textures[render_target(p.low - 1u)];
    let dims = vec2<i32>(textureDimensions(low));
    let f = p.uv * vec2<f32>(dims) - 0.5;
    let base = vec2<i32>(floor(f)) - vec2(n / 2 - 1);
    let here = length(post_position(p, p.uv));
    var sum = 0.0;
    var weight = 0.0;
    for (var j = 0; j < n * n; j++) {
        let at = clamp(base + vec2(j % n, j / n), vec2(0), dims - 1);
        let uv = (vec2<f32>(at) + 0.5) / vec2<f32>(dims);
        let there = length(post_position(p, uv));
        let w = select(1e-4, 1.0, abs(there - here) < 0.08 * here + 0.5);
        sum += textureLoad(low, at, 0).r * w;
        weight += w;
    }
    return sum / weight;
}
