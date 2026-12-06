// A soul torch's flame (12-06): base's torch flame (`flame.wgsl`, the pack's `torch_flame_shade`)
// in soul fire's colours. With the pack off this snippet is left out and its clear flame texture
// draws nothing, the plain soul torch.
// needs: torch_flame_shade flame_glow flame_seed flame_flicker fire_strength fire_time fire_noise fire_noise2
//
// `p.light` -1: the passes that only cut (`shader_cut`), -2: the sun's shadow map (a flame casts
// none).

fn shade(p: BlockPixel) -> vec4<f32> {
    return torch_flame_shade(p.albedo, p.light, p.uv, p.pos, true);
}
