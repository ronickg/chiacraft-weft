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
// needs: flame_glow flame_seed flame_flicker fire_strength fire_time fire_noise fire_noise2
//
// `p.light` -1: the passes that only cut (`shader_cut`), -2: the sun's shadow map (a flame casts
// none).

const FLAME_GRID: vec2<f32> = vec2(10.0, 15.0);

fn shade(p: BlockPixel) -> vec4<f32> {
    // The torch's own textures (its stick and head, solid texels) as any block's, its glowing head
    // flickering with the flame (`flame_glow`).
    if p.albedo.a > 0.5 {
        if p.light.x < -0.5 {
            return p.albedo;
        }
        return flame_glow(p.albedo, p.light, p.uv, p.pos);
    }
    if p.light.x < -1.5 {
        return vec4(0.0);
    }
    // The torch's cell: the flame reaches up to 0.2 above it on a wall torch.
    let cell = vec3<i32>(floor(p.pos - vec3(0.0, 0.2, 0.0)));
    let seed = flame_seed(cell);
    // Fire at 0: no drawn flame, the plain torch (as with the pack off).
    let k = fire_strength();
    if k <= 0.0 {
        return vec4(0.0);
    }
    let t = fire_time();
    let s = u32(seed * 1048576.0) + 17u;
    let o = seed * 113.0;
    // (The second plane's texture runs mirrored, `blocks::torch_flame`: the two show different
    // tongues from one field.)
    let plane = 0.0;
    let fl = flame_flicker(seed, t);
    // Each texel's middle: x -1..1 across, y 0 at the bottom to 1 at the top.
    let q = (floor(clamp(p.uv, vec2(0.0), vec2(0.9999)) * FLAME_GRID) + 0.5) / FLAME_GRID;
    let x = (q.x - 0.5) * 2.0;
    let y = 1.0 - q.y;
    // Taller as it burns brighter.
    let h = clamp(0.8 + (fl.x - 1.0) * 0.75 + 0.07 * fire_noise(t * 3.1 + o, s), 0.55, 1.0);
    let r = y / h;
    // It leans with its draught (the light's sideways move) and its own slow sway, more higher up.
    let lean = (fl.y + fl.w) * 4.0 + 0.18 * k * fire_noise(t * 1.3 + o + plane, s + 1u);
    let xs = x - lean * r * r;
    // A teardrop sitting on the head: widest a fifth of the way up, pointed at the tip.
    let w = 0.78 * pow(max(1.0 - r, 0.0), 0.75) * smoothstep(-0.25, 0.22, r);
    // Tongues: noise scrolled upward, finer and stronger toward the tip.
    let rise = t * 3.4;
    let n = fire_noise2(vec2(xs * 2.1 + plane, y * 2.7 - rise) + vec2(o, o * 0.7), s + 2u) * 0.65
        + fire_noise2(vec2(xs * 4.3 - plane, y * 5.5 - rise * 1.6) + vec2(o * 1.3, o), s + 3u) * 0.35;
    var heat = 1.0 - abs(xs) / max(w, 1e-3) - r * 0.45 + n * mix(0.18, 0.55, clamp(r, 0.0, 1.0)) * min(k, 1.0);
    if r > 1.1 || heat < 0.1 {
        return vec4(0.0);
    }
    if p.light.x < -0.5 {
        return vec4(1.0);
    }
    var c = vec3(0.62, 0.12, 0.03);
    if heat > 0.72 {
        c = vec3(1.0, 0.93, 0.7);
    } else if heat > 0.5 {
        c = vec3(1.0, 0.72, 0.26);
    } else if heat > 0.28 {
        c = vec3(0.98, 0.42, 0.08);
    }
    // It gives light, so it is its own brightness, not the light on it.
    return vec4(c * 2.4 * fl.x, 1.0);
}
