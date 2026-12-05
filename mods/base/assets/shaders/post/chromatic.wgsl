// Chromatic aberration (Shader settings' lens rows, `base:fx_chromatic`, 12-05; off by default):
// a lens bends red and blue a little differently, so towards the edges they part, red outwards
// and blue inwards, up to 3 pixels at the corners of a 1080p screen (on) or half that (low). Read
// from the world's own picture (`p.scene`), with what the effects before this one added to this
// pixel kept on top, as the depth of field does.
fn apply(p: PostPixel) -> vec4<f32> {
    if scene.rt.x > 2.5 {
        return p.color;
    }
    let from_mid = p.uv - vec2(0.5);
    // -1..1 across, the shift growing with the square of the way out (about 1 at the corners).
    let e = from_mid * 2.0;
    let shift = e * length(e) * 0.7 * (3.0 * p.size.y / 1080.0) / p.size * min(p.strength, 1.0);
    let here = textureSampleLevel(textures[p.scene], linear_clamp, p.uv, 0.0).rgb;
    let r = textureSampleLevel(textures[p.scene], linear_clamp, clamp(p.uv + shift, vec2(0.0), vec2(1.0)), 0.0).r;
    let b = textureSampleLevel(textures[p.scene], linear_clamp, clamp(p.uv - shift, vec2(0.0), vec2(1.0)), 0.0).b;
    let added = p.color.rgb - here;
    return vec4(max(vec3(r, here.g, b) + added, vec3(0.0)), p.color.a);
}
