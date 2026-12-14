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
    let knee = mix(0.045, 0.22, day);
    if peak <= knee {
        return lit;
    }
    let excess = peak - knee;
    let compressed = knee + excess / (1.0 + mix(9.0, 2.2, day) * excess);
    return vec4(lit.rgb * (compressed / peak), lit.a);
}
