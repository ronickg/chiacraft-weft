// Light shafts (chiacraft's shader pack turns them on, `mods/base/src/shaderpack.rs`): marched at half
// the size each way by their half-size part (`shaders/post_low/shafts.wgsl`, Research round 16 #5)
// and drawn here from it, filtered: a radial blur toward the sun is soft. Without the half-size
// image, marched here per pixel as before.
fn apply(p: PostPixel) -> vec4<f32> {
    // None of the pack's look path traced plain (`scene.rt.x` 3, `core:pt_plain`): the picture as
    // the engine draws it with no pack.
    if scene.rt.x > 2.5 {
        return p.color;
    }
    var s: vec4<f32>;
    // Off under the one fog (its march is this light, `post_low`'s gate): skip the filter too.
    if scene.frame.x > 0.5 && scene.options[18][0] > 0.5 {
        return p.color;
    }
    if p.low != 0u {
        s = post_low_at(p, p.uv);
    } else if POST_LOW_ONLY {
        // Composed for the half-size parts (`POST_LOW_ONLY`): the full-size march is left out.
        s = vec4(0.0);
    } else {
        s = shaft_glow(p);
    }
    // Strength 2 (`--shafts-debug`): how it sees the frame.
    if s.a > 1.5 {
        return vec4(s.rgb, 1.0);
    }
    return vec4(min(p.color.rgb + s.rgb * (1.0 - p.color.rgb * 0.5), vec3(1.0)), 1.0);
}
