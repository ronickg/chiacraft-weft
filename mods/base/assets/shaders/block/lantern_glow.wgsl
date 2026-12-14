// An enclosed flame occupies much more of the image than a torch.
// Compress highlights before bloom, preserving the RGB ratios and
// leaving the illumination cast on nearby surfaces alone.
// needs: flame_glow

fn shade(p: BlockPixel) -> vec4<f32> {
    if p.light.x < -0.5 {
        return p.albedo;
    }
    let lit = flame_glow(p.albedo, p.light, p.uv, p.pos);
    let peak = max(lit.r, max(lit.g, lit.b));
    // Dark adaptation amplifies a small lamp in an otherwise dark
    // frame. Let more of the original radiance through in daylight.
    let day = smoothstep(-0.10, 0.35, scene.sun.y);
    let knee = mix(0.014, 0.18, day);
    if peak <= knee {
        return lit;
    }
    let excess = peak - knee;
    // A larger shoulder alone flattens all four panes to one value.
    // Retain the original variation of the frosted glass at high gain.
    let detail = smoothstep(0.02, 0.85, max(p.albedo.g, p.albedo.b));
    let shoulder = mix(mix(29.0, 17.0, detail), 2.8, day);
    let compressed = knee + excess / (1.0 + shoulder * excess);
    return vec4(lit.rgb * (compressed / peak), lit.a);
}
