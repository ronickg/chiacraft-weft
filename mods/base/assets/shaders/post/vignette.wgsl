// Vignette (Shader settings' lens rows, `base:fx_vignette`, 12-05; off by default): the corners
// darker, as a camera lens's fall-off, a third at most (on) or a sixth (low). Its own pass, so it
// is there whatever look the pack draws (bloom's own light vignette stays as it was: the LDR path's,
// off with Bliss's chain).
fn apply(p: PostPixel) -> vec4<f32> {
    if scene.rt.x > 2.5 {
        return p.color;
    }
    let d = length((p.uv - vec2(0.5)) * vec2(1.0, p.size.y / p.size.x)) * 2.0;
    let dark = 0.35 * smoothstep(0.4, 1.25, d) * min(p.strength, 1.0);
    return vec4(p.color.rgb * (1.0 - dark), p.color.a);
}
