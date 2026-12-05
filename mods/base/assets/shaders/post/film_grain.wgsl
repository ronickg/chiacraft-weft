// Film grain (Shader settings' lens rows, `base:fx_film_grain`, 12-05; off by default): a fine
// noise on each pixel, new every frame (`scene.frame.w`, which keeps counting under `/tick freeze`,
// and the shaders' clock), stronger in the shadows than the lights as film's, a few percent of the
// picture at most (on) or half that (low).
fn grain_hash(q: vec2<u32>) -> f32 {
    var h = q.x * 0x8da6b343u ^ q.y * 0xd8163841u;
    h = (h ^ (h >> 15u)) * 0x2c1b3c6du;
    h = (h ^ (h >> 12u)) * 0x297a2d39u;
    h = h ^ (h >> 15u);
    return f32(h) / 4294967295.0;
}

fn apply(p: PostPixel) -> vec4<f32> {
    if scene.rt.x > 2.5 {
        return p.color;
    }
    let px = vec2<u32>(p.uv * p.size);
    let seed = u32(scene.frame.w) * 7919u + u32(fract(p.time) * 1000.0) * 104729u;
    // Two hashes, so the grain is roughly normal rather than flat.
    let n = grain_hash(px + vec2(seed, seed * 3u)) + grain_hash(px * 3u + vec2(seed * 5u, seed)) - 1.0;
    let luma = dot(p.color.rgb, vec3(0.2126, 0.7152, 0.0722));
    let amount = 0.08 * min(p.strength, 1.0) * mix(1.0, 0.4, smoothstep(0.0, 1.0, luma));
    return vec4(max(p.color.rgb * (1.0 + n * amount), vec3(0.0)), p.color.a);
}
