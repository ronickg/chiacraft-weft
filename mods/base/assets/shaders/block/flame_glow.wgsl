// A fire block's own drawn flame flickering (living fire, 12-03): the campfire's flame planes and
// embers, the fire blocks, lanterns. Their art stays theirs; its fire texels (`fire_texel`) pulse
// with the block's light and shimmer on their own (`flame_glow` in look.wgsl), each block on its own
// noise. `base:fx_fire` 0, or the pack off (this snippet then left out, quietly: its `needs` line):
// drawn as any block.
// needs: flame_glow
//
// `p.light` -1: the passes that only cut (`shader_cut`), -2: the sun's shadow map: the art's alpha.

fn shade(p: BlockPixel) -> vec4<f32> {
    if p.light.x < -0.5 {
        return p.albedo;
    }
    return flame_glow(p.albedo, p.light, p.uv, p.pos);
}
