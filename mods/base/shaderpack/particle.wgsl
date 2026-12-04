// chiacraft's particles: lit and graded like the world.
// Particles: camera-facing quads, one instance each, all kinds in one draw per blend mode.

var<private> CORNER: array<vec2<f32>, 6> = array<vec2<f32>, 6>(
    vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(1.0, 1.0), vec2(0.0, 0.0), vec2(1.0, 1.0), vec2(0.0, 1.0),
);

struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) quad: vec2<f32>,
    @location(2) @interpolate(flat) data: vec4<u32>,
    @location(3) @interpolate(flat) life: f32,
    @location(4) dist: f32,
    @location(5) rel: vec3<f32>,
}

@vertex
fn vs(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VOut {
    let p = particles[ii];
    let c = CORNER[vi % 6u];
    var across = scene.right.xyz;
    var down = -scene.up.xyz;
    var stretch = p.pos_size.w;
    if p.extra.y >= 2.0 {
        // A streak along its motion (blown sand): as long as `extra.y - 2`, its width across it
        // turned to the camera.
        let c2 = cos(p.extra.w);
        down = vec3(c2 * cos(p.extra.z), sin(p.extra.w), c2 * sin(p.extra.z));
        let side = cross(down, p.pos_size.xyz);
        across = select(scene.right.xyz, normalize(side), length(side) > 1e-4);
        stretch = max(p.extra.y - 2.0, p.pos_size.w);
    } else if p.extra.y > 0.5 {
        // A card that turns in 3D (a falling leaf): flat, then tipped by `extra.w` about the line
        // its heading `extra.z` gives.
        let h = vec2(cos(p.extra.z), sin(p.extra.z));
        across = vec3(h.x, 0.0, h.y);
        down = vec3(-h.y, 0.0, h.x) * cos(p.extra.w) + vec3(0.0, sin(p.extra.w), 0.0);
    }
    let world = p.pos_size.xyz + across * (c.x - 0.5) * p.pos_size.w + down * (c.y - 0.5) * stretch;
    var out: VOut;
    out.clip = scene.view_proj * vec4(world, 1.0);
    let r = vec4<f32>(f32(p.data.z & 255u), f32((p.data.z >> 8u) & 255u), f32((p.data.z >> 16u) & 255u), f32(p.data.z >> 24u)) / 255.0;
    out.uv = mix(r.xy, r.zw, c);
    out.quad = c;
    out.data = p.data;
    out.life = p.extra.x;
    out.dist = length(world);
    out.rel = world;
    return out;
}

fn unpack_color(c: u32) -> vec4<f32> {
    let v = vec4<f32>(f32((c >> 24u) & 255u), f32((c >> 16u) & 255u), f32((c >> 8u) & 255u), f32(c & 255u)) / 255.0;
    return vec4(pow(v.rgb, vec3(2.2)), v.a);
}

// The light on a particle (no facing: `light_round`'s), but under cover as on the surfaces about
// it: the sky's light falls off steeply under leaves (`light_on`'s Bliss curve) and the sun reaches
// it only where the sky is open. With `light_round`'s half sun wherever there is some sky light,
// falling leaves glowed lime in a forest's shade, in front of near-black leaves (Trees, Bliss's own
// world at 08:00, 11-06). In the open the same light as before.
fn particle_light(light: vec4<f32>, rel: vec3<f32>) -> vec3<f32> {
    // With the land lit from the physical sky, in the land's own units: Bliss's particle light
    // (`light_weather`: its sky curve, minimum light, shadowed sun) and the lamps as the surfaces
    // take them (`bliss_block_light`, / BLISS_UNITS), and the held light the same way. Below, the
    // engine's lamp light (x 1.4, unscaled) and floor (`scene.light`'s, 0.04 at least) are some 30
    // times the land's: in a dark room a campfire's smoke went cream-white over walls lit a deep
    // orange, and bloomed (cf_on, dr_room, living fire 12-04), at any exposure.
    if land_from_sky() {
        var c = light_weather(light, rel);
        if !CALM {
            let lamp = fire_lit(light.yzw, rel);
            let held = bliss_held_light(rel) * hand_flicker();
            c += (bliss_block_light(max(lamp, held)) - bliss_block_light(lamp)) * FIRE_GAIN;
        }
        return c;
    }
    let p = palette();
    let steep = (pow(light.x, 15.0) * 2.0 + pow(light.x, 2.5)) / 3.0;
    let sky = mix(steep, brightness_curve(light.x), smoothstep(0.9, 1.0, light.x));
    var c = p.ambient * sky * 0.85;
    c += p.sun * light_strength() * 0.5 * smoothstep(0.85, 1.0, light.x);
    var held = vec3(0.0);
    if !CALM {
        held = held_light(rel, vec3(0.0));
    }
    // A lamp's light as the room's surfaces take it (`fire_lit`, `FIRE_GAIN`: smoke flickers with its
    // fire), but half: a sprite faces the camera, not the lamp, and smoke scatters its light all
    // round, about half of what the room's surfaces, at their slants, send back. At full it was lit
    // as a surface facing the fire head-on, from the fire's own cell (level 15, the light's
    // yellow-white): a campfire's grey smoke went white once the exposure lifted a dark room, and
    // bloomed (cf_on, living fire 12-04: smoke sRGB 238 212 156 over a floor of 194 101 1).
    // The sky's and sun's light as before.
    c += block_light(max(fire_lit(light.yzw, rel), held), vec3(0.0)) * FIRE_GAIN * 0.5 * block_by_day(light.x);
    c += vec3(max(brightness_curve(scene.light.x) * 0.25, mix(0.006, 0.03, scene.light.y)));
    return c;
}

fn shade(in: VOut) -> vec4<f32> {
    let albedo = textureSampleLevel(textures[in.data.y & PARTICLE_TEX_MASK], nearest_clamp, in.uv, 0.0);
    var color = unpack_color(in.data.x);
    color = particle_shade(in.data.y >> PARTICLE_SLOT_SHIFT, ParticleFrag(in.quad, albedo, color, in.life, scene.params.w));
    if in.data.w != 0xffffffffu {
        color = vec4(color.rgb * particle_light(unpack_light(in.data.w), in.rel), color.a);
    } else {
        // Fullbright particles (sparks, flames) glow.
        color = vec4(color.rgb * 1.5, color.a);
    }
    let sky = select(1.0, unpack_light(in.data.w).x, in.data.w != 0xffffffffu);
    var rgb = color.rgb;
    // Under water (bubbles): a little lighter than the water's teal, not flat grey, and the ones
    // right at the eye (a bubble rising past the lens filled the screen as a hard pixel ring,
    // Tester 2's under-water shots) blend into the water.
    if in_water() {
        let teal = underwater_color();
        rgb = mix(rgb, teal * 2.0 + vec3(0.02, 0.04, 0.04), 0.6);
        rgb = mix(teal, rgb, smoothstep(0.8, 2.5, length(in.rel)));
    }
    return vec4(display(haze_lit(rgb, in.rel, sky)), color.a);
}

@fragment
fn fs_cutout(in: VOut) -> @location(0) vec4<f32> {
    look_init();
    let c = shade(in);
    if c.a < 0.5 {
        discard;
    }
    // Alpha 0, as every solid writes it: the world image's alpha is the effects' water mask (a mirror
    // below 0), and at 1 a cut-out particle read as water to the reflections.
    return vec4(c.rgb, 0.0);
}

@fragment
fn fs_blend(in: VOut) -> @location(0) vec4<f32> {
    look_init();
    let c = shade(in);
    if c.a < 0.01 {
        discard;
    }
    return c;
}
