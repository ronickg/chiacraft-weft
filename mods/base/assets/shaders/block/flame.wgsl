// A torch's flame (living fire, 12-03; Ronald: "Torches and flames should look like real fire and
// actually flicker"), drawn on the two crossed planes over its head (`blocks::torch_flame`), whose
// texture (`torch_flame`) is clear: the shape and colour are all here, on the planes' 32 px grid
// (10 x 15 texels), so it stays a block game's pixel flame. The torch block's shader, so its
// stick's texture comes here too: a solid texel is drawn as any block's.
//
// A teardrop on the head, its edges and tip eaten by noise scrolled upward (tongues licking up and
// breaking off), leaning with its draught, taller and brighter as its flicker rises. Its flicker is
// its light's (`flame_flicker` with the same seed as `scene.flames`, `flame_seed`), so the flame
// and the pool it throws pulse together; every torch on its own, never a loop. Colour by heat in
// four steps: a near-white core, yellow, orange, a dark red rim. `base:fx_fire` 0: none drawn.
// The pack's own functions (look.wgsl): with the pack off this snippet is left out (its `needs`
// line, quietly) and the clear texture draws nothing, the plain (Minecraft) torch.
// needs: torch_flame_shade flame_glow flame_seed flame_flicker fire_strength fire_time fire_noise fire_noise2
//
// `p.light` -1: the passes that only cut (`shader_cut`), -2: the sun's shadow map (a flame casts
// none).

// The flame itself is the pack's `torch_flame_shade` (look.wgsl), shared with the soul torch.

fn shade(p: BlockPixel) -> vec4<f32> {
    return torch_flame_shade(p.albedo, p.light, p.uv, p.pos, false);
}
