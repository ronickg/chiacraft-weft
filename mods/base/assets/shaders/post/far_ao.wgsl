// Far shade from the sky (chiacraft's shader pack turns it on, `mods/base/src/shaderpack.rs`): how
// much of the sky a point 24 blocks off and further cannot see for what stands round it, worked out
// at half the size each way (`shaders/post_low/far_ao.wgsl`) and averaged here over the block of
// half-size texels on this pixel's own surface, so its ordered start pattern leaves no grain and a
// darkening keeps to its surface. Without the half-size image, worked out here from four turns.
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
    var keep: f32;
    if p.low != 0u {
        keep = far_ao_filtered(p, select(4, 2, p.strength < 0.75));
    } else if POST_LOW_ONLY {
        // Composed for the half-size parts (`POST_LOW_ONLY`): the full-size work is left out.
        keep = 1.0;
    } else {
        // At full size (the half-size parts off, as the Max preset has them) no block to average
        // over: four rings evenly turned, 28 samples, so no pattern is left either.
        keep = (far_ao(p, 0.0) + far_ao(p, 0.25) + far_ao(p, 0.5) + far_ao(p, 0.75)) * 0.25;
    }
    // With base's `look_ao_power` (option 41, read raw: Bliss's strength) the shade falls on the
    // land, not on the haze in front of it, as Bliss's falls on the sky's light before its fog:
    // each colour shaded only by the share of it the air lets through (the pack's clear-air veil,
    // `haze_veil`, its Rayleigh part, restated here: the engine's own post.wgsl, compiled before
    // the pack's, has none of the pack's functions). Darkening it all, the shade's blue went with
    // it (lsK, 11-22: 5 10 29 at noon against Bliss's 0 19 65).
    if scene.options[10][1] > 0.0 && keep < 1.0 {
        let pos = post_position(p, p.uv);
        let dist = length(pos);
        let thin = exp(-max(pos.y, 0.0) / 90.0);
        let rayleigh = vec3(0.35, 0.6, 1.0) * 3.4e-4 * 1.6 * mix(0.45, 1.0, thin);
        let through = exp(-rayleigh * dist * smoothstep(90.0, 450.0, dist));
        return vec4(p.color.rgb * (vec3(1.0) - (1.0 - keep) * through), p.color.a);
    }
    return vec4(p.color.rgb * keep, p.color.a);
}

// The half-size share kept at this pixel from the `n` x `n` texels round it (4, or 2 at Low) on its
// own surface: any such block holds each of the start turns once, so their average has no grain.
fn far_ao_filtered(p: PostPixel, n: i32) -> f32 {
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
