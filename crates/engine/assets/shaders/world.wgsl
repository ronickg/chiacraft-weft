
var<private> TRI_FLIP: array<u32, 6> = array<u32, 6>(1u, 2u, 3u, 1u, 3u, 0u);
var<private> AO: array<f32, 4> = array<f32, 4>(0.42, 0.62, 0.8, 1.0);
const WORLD_LIQUID: u32 = 1u;

struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // Textures (bindless indices) of this frame and the next.
    @location(1) @interpolate(flat) layer: u32,
    @location(2) color: vec3<f32>,
    @location(3) light: vec4<f32>,
    @location(4) dist: f32,
    @location(5) @interpolate(flat) layer2: u32,
    @location(6) @interpolate(flat) blend: f32,
    @location(7) clip_cube: vec3<f32>,
    // The face's tint, also in `color`; alone it colors emission.
    @location(8) tint: vec3<f32>,
    // Glow mask texture (LabPBR emission), all ones: none.
    @location(9) @interpolate(flat) glow: u32,
    // Block shader slot of the texture, 0 none, and the block coordinates for it.
    @location(10) @interpolate(flat) slot: u32,
    @location(11) pos: vec3<f32>,
    @location(12) @interpolate(flat) size: f32,
    // 1 on a see-through face with the same block behind it (`FACE_BACKED`): its holes are filled.
    // 2 on water (`WATER_TINT`); a far water top's depth from bit 8 (chiacraft).
    @location(13) @interpolate(flat) backed: u32,
    @location(14) rel: vec3<f32>,
    @location(15) @interpolate(flat) flags: u32,
}

fn shader_of(tex: u32) -> u32 {
    if tex >= arrayLength(&tex_shader) {
        return 0u;
    }
    return tex_shader[tex];
}

fn glow_of(tex: u32) -> u32 {
    if tex >= arrayLength(&glow_map) {
        return 0xffffffffu;
    }
    return glow_map[tex];
}

fn unpack_rgb(c: u32) -> vec3<f32> {
    return vec3<f32>(f32((c >> 16u) & 255u), f32((c >> 8u) & 255u), f32(c & 255u)) / 255.0;
}

fn column_tint(x: i32, z: i32, tint: u32) -> u32 {
    let t = i32(g.ids.w);
    let tx = ((x >> 4u) % t + t) % t;
    let tz = ((z >> 4u) % t + t) % t;
    let i = g.ids.z + u32(tz * t + tx) * 256u + u32((z & 15) * 16 + (x & 15));
    return biomes[i * g.extra.z + tint - 1u];
}

// Tint at a block corner: average of the four columns touching it, falling back to the face's
// own biome where colors are not uploaded yet.
fn tint_color(tint: u32, biome: u32, x: i32, z: i32) -> vec3<f32> {
    if tint == 0u {
        return vec3(1.0);
    }
    var sum = vec3(0.0);
    var n = 0.0;
    for (var k = 0; k < 4; k++) {
        let c = column_tint(x - 1 + (k & 1), z - 1 + (k >> 1u), tint);
        if c != 0u {
            sum += unpack_rgb(c);
            n += 1.0;
        }
    }
    if n > 0.0 {
        return sum / n;
    }
    return unpack_rgb(biomes[biome * g.extra.z + tint - 1u]);
}

struct Frame {
    a: u32,
    b: u32,
    blend: f32,
    size: f32,
}

fn texture_frame(name: u32) -> Frame {
    let base = tex_info[name * 4u];
    let info = tex_info[name * 4u + 1u];
    // A size of 0 would make every derivative NaN, and the sampler the smallest mip.
    let size = f32(max(tex_info[name * 4u + 2u], 1u));
    if info == 0u {
        return Frame(base, base, 0.0, size);
    }
    let count = info & 65535u;
    let total = f32((info >> 16u) & 32767u);
    let ticks = scene.light.z;
    let t = ticks - floor(ticks / total) * total;
    var acc = 0.0;
    for (var i = 0u; i < count; i++) {
        let e = frames[base + i];
        let d = f32(e >> 16u);
        if t < acc + d || i + 1u == count {
            let next = frames[base + (i + 1u) % count];
            var f = 0.0;
            if (info >> 31u) == 1u {
                f = (t - acc) / d;
            }
            return Frame(e & 65535u, next & 65535u, f, size);
        }
        acc += d;
    }
    return Frame(base, base, 0.0, size);
}

// A body's blocks have their own light and are lit as under open sky; where it is, the world has
// its say.
fn on_body(l: vec4<f32>, k: i32) -> vec4<f32> {
    if k == 0 {
        return l;
    }
    let w = unpack_light(bitcast<u32>(offsets[k * 3].w));
    // A leaning one (a falling tree) lit its own blocks as if nothing stood beside them, so a
    // trunk under its crown came out dark: lit as in the open.
    if offsets[k * 3 + 2].w > 0.5 {
        return max(l, w);
    }
    return vec4(min(l.x, w.x), max(l.yzw, w.yzw));
}

// `v` turned by quaternion `q` (x, y, z, w).
fn quat_turn(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    let t = 2.0 * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

// Each structure has three vec4 in `offsets`: its offset (and light), its rotation and its pivot
// in its own coordinates (chiacraft: a leaning body, a falling tree; upright for the rest).
fn finish(local: vec3<f32>, origin: vec4<i32>) -> vec4<f32> {
    var at = vec3<f32>(origin.xyz) * 16.0 + local;
    let k = origin.w;
    if k != 0 {
        // Its lean about its pivot first (chiacraft), then upstream's turn of the whole body.
        let pivot = offsets[k * 3 + 2].xyz;
        at = quat_turn(offsets[k * 3 + 1], at - pivot) + pivot;
        at = quat_vector(body_rotations[k], at);
    }
    let pos = at - g.cam_frac.xyz + offsets[k * 3].xyz;
    return vec4(pos, 1.0);
}

@vertex
fn vs_face(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VOut {
    let f = vi / 4u;
    let w0 = records[f * 4u];
    let w1 = records[f * 4u + 1u];
    let w2 = records[f * 4u + 2u];
    let w3 = records[f * 4u + 3u];
    let a = face_ao(w0);
    let flip = a.x + a.z < a.y + a.w;
    // Indexed as (0 1 2)(0 2 3); starting one corner later puts the diagonal on 1-3.
    var c = vi % 4u;
    if flip {
        c = (c + 1u) % 4u;
    }
    let dir = face_dir(w0);
    let local = face_pos(w0) + CORNERS[dir * 4u + c];
    let pos = finish(local, origins[ii]);
    var out: VOut;
    out.clip = scene.view_proj * pos;
    out.dist = length(pos.xyz);
    out.rel = pos.xyz;
    out.flags = 0u;
    out.uv = UVS[(c + 4u - ((w0 >> FACE_TURN_SHIFT) & FACE_TURN_MASK)) % 4u];
    out.backed = select(0u, 1u, (w0 & FACE_BACKED) != 0u);
    if ((w0 >> FACE_TINT_SHIFT) & TINT_MASK) == WATER_TINT {
        out.backed |= 2u;
    }
    let tex_id = w1 & FACE_TEX_MASK;
    let fr = texture_frame(tex_id);
    out.size = fr.size;
    out.layer = fr.a;
    out.layer2 = fr.b;
    out.blend = fr.blend;
    out.glow = glow_of(fr.a);
    out.light = on_body(corner_light(w2, w3, c), origins[ii].w);
    let o = origins[ii] + g.cam_cube;
    out.slot = shader_of(tex_id);
    out.pos = pos.xyz + vec3<f32>(g.cam_cube.xyz * 16) + g.cam_frac.xyz;
    let tint_kind = (w0 >> FACE_TINT_SHIFT) & TINT_MASK;
    var tint = vec3(1.0);
    if tint_kind != 0u {
        tint = tint_color(tint_kind, w1 >> FACE_BIOME_SHIFT, o.x * 16 + i32(local.x), o.z * 16 + i32(local.z));
    }
    out.tint = tint;
    var shade = SHADE[dir];
    if origins[ii].w != 0 {
        shade = normal_shade(quat_vector(body_rotations[origins[ii].w], FACE_DIRS[dir]));
    }
    // A face between leaves (`core:mc_leaves`, chiacraft): Minecraft's AO reads the leaf in front
    // as a quarter of 0.2, a fifth darker at every corner (Trees, stage 1).
    out.color = tint * shade * (AO[a[c]] - select(0.0, 0.2, (w0 & FACE_INNER) != 0u));
    return out;
}

@vertex
fn vs_quad(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VOut {
    let q = vi / 4u;
    let c = vi % 4u;
    let base = q * 8u;
    let p0 = quad_pos(records[base]);
    let p1 = quad_pos(records[base + 1u]);
    let p2 = quad_pos(records[base + 2u]);
    let local = quad_pos(records[base + c]);
    let w4 = records[base + 4u];
    let uvw = records[base + 5u];
    let uv = quad_uv_fine(uvw, records[base], records[base + 1u], records[base + 2u], records[base + 3u]);
    var uvs = array<vec2<f32>, 4>(vec2(uv.x, uv.w), vec2(uv.z, uv.w), vec2(uv.z, uv.y), vec2(uv.x, uv.y));
    var n = normalize(cross(p1 - p0, p2 - p1));
    if origins[ii].w != 0 {
        n = quat_vector(body_rotations[origins[ii].w], n);
    }
    // Face shading blended by normal; plants opt out like vanilla's crossed squares.
    var shade = normal_shade(n);
    if ((uvw >> QUAD_TINT_SHIFT) & QUAD_FLAT) != 0u {
        shade = 1.0;
    }
    let pos = finish(local, origins[ii]);
    var out: VOut;
    out.clip = scene.view_proj * pos;
    out.dist = length(pos.xyz);
    out.rel = pos.xyz;
    let light0 = records[base + 6u];
    var light1 = records[base + 7u];
    if ((uvw >> QUAD_TINT_SHIFT) & QUAD_CLIP) != 0u {
        let planes = vec3<u32>(light1) >> vec3<u32>(0u, 2u, 4u);
        let min_pos = -f32(QUAD_POS_OFFSET) / 16.0;
        let max_pos = f32(QUAD_POS_MASK - QUAD_POS_OFFSET) / 16.0;
        let lo = select(vec3(min_pos), vec3(0.0), (planes & vec3(1u)) != vec3(0u));
        let hi = select(vec3(max_pos), vec3(16.0), (planes & vec3(2u)) != vec3(0u));
        out.clip_cube = (local - lo) / (hi - lo) - 0.5;
        light1 = light0;
    }
    out.flags = select(0u, WORLD_LIQUID, origins[ii].w == 0 && ((uvw >> QUAD_TINT_SHIFT) & QUAD_LIQUID) != 0u);
    out.uv = uvs[c];
    let tex_id = w4 & FACE_TEX_MASK;
    let fr = texture_frame(tex_id);
    out.size = fr.size;
    out.layer = fr.a;
    out.layer2 = fr.b;
    out.blend = fr.blend;
    out.glow = glow_of(fr.a);
    out.light = on_body(corner_light(light0, light1, c), origins[ii].w);
    let o = origins[ii] + g.cam_cube;
    out.slot = shader_of(tex_id);
    out.pos = pos.xyz + vec3<f32>(g.cam_cube.xyz * 16) + g.cam_frac.xyz;
    let tint_kind = (uvw >> QUAD_TINT_SHIFT) & TINT_MASK;
    out.backed = select(0u, 2u, tint_kind == WATER_TINT);
    var tint = vec3(1.0);
    if tint_kind != 0u {
        tint = tint_color(tint_kind, w4 >> FACE_BIOME_SHIFT, o.x * 16 + i32(round(local.x)), o.z * 16 + i32(round(local.z)));
    }
    out.tint = tint;
    out.color = tint * shade;
    return out;
}

fn shade(in: VOut, albedo: vec4<f32>) -> vec4<f32> {
    let lit = shade_unfogged(in, albedo);
    return vec4(fogged(lit.rgb, plain_fog(in.dist, in.rel)), lit.a);
}

fn shade_unfogged(in: VOut, albedo: vec4<f32>) -> vec4<f32> {
    if any(abs(in.clip_cube) > vec3(0.5)) { discard; }
    var lit_color = lightmap(in.light, scene.params.z, scene.light.x, scene.light.y, scene.light.w, scene.environment.x);
    // chiacraft, test only: `--mc-121`, Minecraft 1.21.1's own lightmap (bit 4, `Client::scene`).
    if (u32(scene.behind.w) & 4u) != 0u {
        lit_color = lightmap_121(in.light, scene.params.z, scene.light.y, scene.light.w);
    }
    var light = in.color * min(vec3(1.0), lit_color + lightning_ground(scene, in.rel, in.light.x));
    // Glowing texels are lifted towards full brightness by their mask: lit = albedo * max(light,
    // emission), so they stay their own (tinted, unshaded) color in the dark.
    if in.glow != 0xffffffffu {
        let e = textureSampleLevel(textures[in.glow], nearest_clamp, in.uv, 0.0).r;
        light = max(light, in.tint * e);
    }
    if in.slot == 0u {
        // Vanilla multiplies the texel by its light in sRGB values (26.3 terrain.fsh: an RGBA8
        // atlas and framebuffer, nothing linearised). Linear albedo times light^2.2 matched that
        // only where sRGB is a 2.2 power; in its dark toe the product's dark channels lost up to
        // nine tenths, so leaves (red and blue low) came out too saturated and too dark in shade:
        // oak in shade 20 40 10 against vanilla's 25 42 16 (chiacraft, Trees, stage 1).
        return vec4(srgb_decode(srgb_encode(albedo.rgb) * light), albedo.a);
    }
    var linear_light: vec3<f32>;
    if light.r == light.g && light.r == light.b {
        linear_light = vec3(pow(light.r, 2.2));
    } else {
        linear_light = pow(light, vec3(2.2));
    }
    return block_shade(in.slot, BlockPixel(in.uv, albedo, linear_light, in.pos, scene.params.w));
}

// How far the fog has closed in at `dist`: vanilla's from 0.6 of the terrain's end, and (chiacraft)
// with distant terrain Distant Horizons' instead. With vanilla's only, from 0.6 of a 4096-block far
// end, the far land stood clear and dark under a pale horizon (Far view, 11-06: the imported Bliss
// world with shaders off, the strip under the horizon luma 83 against Minecraft + DH's 112). In a
// liquid (fog start not 0.6 of its end) only the liquid's.
fn plain_fog(dist: f32, rel: vec3<f32>) -> f32 {
    // chiacraft: vanilla 1.21.1's terrain fog (`Client::vanilla_fog`: the plain look with no distant
    // terrain, or `--mc-121`), a cylinder (the larger of
    // the flat distance and the height) and a smoothstep from start to end (`fog.glsl`).
    if (u32(scene.behind.w) & 1u) != 0u {
        let d = max(length(rel.xz), abs(rel.y));
        return select(smoothstep(scene.params.x, scene.params.y, d), 1.0, d >= scene.params.y);
    }
    let fog = fog_amount(dist, scene.params.x, scene.params.y);
    let near = f32(g.extra.w & 0x7FFFFFu) * 16.0;
    if abs(scene.params.x - 0.6 * scene.params.y) > 0.5 || near <= 0.0 || scene.params.y <= near {
        return fog;
    }
    // Distant Horizons' far fog at its defaults (3.3.4, `GlDhFogShader`, Ronald's own config: start
    // 0.4 and end 1.0 of its reach, exponential squared at density 2.5), with vanilla's fog off as DH
    // turns it off: none to 0.4 of the far end, half at 0.6, nearly all at 0.8. (Ours was a square
    // over the far half: 4% at 0.6, a third at 0.8.)
    let k = 2.5 * clamp((dist / scene.params.y - 0.4) / 0.6, 0.0, 1.0);
    return 1.0 - exp(-k * k);
}

// `c` taken toward the fog by `f`, in gamma as vanilla's screen and Distant Horizons mix it (in linear
// light the fog's brightness took more than its share).
fn fogged(c: vec3<f32>, f: f32) -> vec3<f32> {
    if f <= 0.0 {
        return c;
    }
    // Mixed in sRGB values as vanilla's apply_fog, with the target's exact curve (a 2.2 power
    // darkened dark fogged pixels as it did the leaves in `shade_unfogged`).
    return srgb_decode(mix(srgb_encode(c), srgb_encode(scene.fog_color.rgb), f));
}

// sRGB's exact curves, the ones the sRGB atlas and target apply in hardware.
fn srgb_encode(l: vec3<f32>) -> vec3<f32> {
    let c = max(l, vec3(0.0));
    return select(1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3(0.0031308));
}

fn srgb_decode(s: vec3<f32>) -> vec3<f32> {
    let c = max(s, vec3(0.0));
    return select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
}

// Nearest texels with antialiased borders (vanilla 26.1's sampleNearest): up close each texel
// keeps its color but its edge blends over one screen pixel, so blocks look clean, not jagged.
fn nearest_uv(size: f32, uv: vec2<f32>, du: vec2<f32>, dv: vec2<f32>) -> vec2<f32> {
    let inv_s = 1.0 / size;
    let t = uv * size;
    let r = round(t);
    let inv_pp = inverseSqrt(max(du * du + dv * dv, vec2(1e-10))) * inv_s;
    let off = clamp((t - r) * inv_pp + 0.5, vec2(0.0), vec2(1.0));
    return (r - 0.5 + off) * inv_s;
}

fn sample(in: VOut, nuv: vec2<f32>, du: vec2<f32>, dv: vec2<f32>) -> vec4<f32> {
    let a = textureSampleGrad(textures[in.layer], linear_mipped, nuv, du, dv);
    if in.blend <= 0.0 {
        return a;
    }
    let b = textureSampleGrad(textures[in.layer2], linear_mipped, nuv, du, dv);
    return mix(a, b, in.blend);
}

@fragment
fn fs_opaque(in: VOut) -> @location(0) vec4<f32> {
    let du = dpdx(in.uv);
    let dv = dpdy(in.uv);
    let nuv = nearest_uv(in.size, in.uv, du, dv);
    let albedo = sample(in, nuv, du, dv);
    clip_dry_liquid(in);
    return vec4(shade(in, albedo).rgb, 1.0);
}

// Mip level from the smaller screen derivative: a plant quad seen almost edge-on would otherwise
// pick a tiny mip whose averaged texels cover the whole quad and draw it as a solid strip.
fn sample_cutout(in: VOut, nuv: vec2<f32>, du: vec2<f32>, dv: vec2<f32>) -> vec4<f32> {
    let size = in.size;
    let t = in.uv * size;
    let lod = max(log2(max(min(length(du * size), length(dv * size)), 1e-6)), 0.0);
    let a = textureSampleLevel(textures[in.layer], linear_mipped, nuv, lod);
    if in.blend <= 0.0 {
        return a;
    }
    let b = textureSampleLevel(textures[in.layer2], linear_mipped, nuv, lod);
    return mix(a, b, in.blend);
}

// What a hole in a face with the same block behind it shows (`FACE_BACKED`): that block's leaves
// deeper in, its texture's own colour (the smallest mip, opaque texels only) in their shade, as
// Minecraft's fancy leaves draw the faces between leaves. Holes of the crown's outer shell opened
// on the sky: under a canopy, 11-20% sky where Minecraft and Bliss show 0.5% (Bliss's own world).
fn backed_hole(in: VOut, nuv: vec2<f32>) -> vec4<f32> {
    let avg = textureSampleLevel(textures[in.layer], linear_mipped, nuv, 16.0);
    return vec4(avg.rgb * 0.35, 1.0);
}

@fragment
fn fs_cutout(in: VOut) -> @location(0) vec4<f32> {
    let du = dpdx(in.uv);
    let dv = dpdy(in.uv);
    let nuv = nearest_uv(in.size, in.uv, du, dv);
    var albedo = sample_cutout(in, nuv, du, dv);
    clip_dry_liquid(in);
    // Vanilla's alpha test (GL_GREATER 0.1).
    if albedo.a <= 0.1 {
        if (in.backed & 1u) == 0u {
            discard;
        }
        albedo = backed_hole(in, nuv);
    }
    return vec4(shade(in, albedo).rgb, 1.0);
}

fn translucent_albedo(in: VOut) -> vec4<f32> {
    let du = dpdx(in.uv);
    let dv = dpdy(in.uv);
    let nuv = nearest_uv(in.size, in.uv, du, dv);
    return sample(in, nuv, du, dv);
}

fn translucent(in: VOut) -> vec4<f32> {
    return shade(in, translucent_albedo(in));
}

fn in_dry_hull(rel: vec3<f32>) -> bool {
    let count = u32(dry_volumes[0].origin.x);
    for (var i = 1u; i <= count; i++) {
        let hull = dry_volumes[i];
        let local = quat_vector(hull.inverse, rel - hull.origin.xyz);
        if any(local < hull.lo.xyz) || any(local >= hull.hi.xyz) {
            continue;
        }
        for (var j = u32(hull.origin.w); j < u32(hull.lo.w); j++) {
            let bounds = dry_volumes[j];
            if all(local >= bounds.lo.xyz) && all(local < bounds.hi.xyz) {
                return true;
            }
        }
    }
    return false;
}

fn clip_dry_liquid(in: VOut) {
    if (in.flags & WORLD_LIQUID) != 0u && in_dry_hull(in.rel) {
        discard;
    }
}

fn through_world_atmosphere(color: vec4<f32>, rel: vec3<f32>, pixel: vec2<f32>) -> vec4<f32> {
    if scene.atmosphere_extent.x != 0u {
        let dist = length(rel);
        let dir = rel / max(dist, 0.000001);
        let limit = select(dist, min(dist, scene.params.y), scene.environment.w >= 1.0);
        let s = scene.cloud;
        let exact_cloud = trace_cloud(s, dir, limit, scene);
        let resolved = resolve_rain(s, dir, limit, exact_cloud, scene, pixel);
        return vec4(resolved.rgb + color.rgb * (1.0 - resolved.a), color.a);
    }
    return through_cloud(color, rel, scene);
}

// The water's tint kind (`content`: core:grass, core:foliage, core:water come first). Its faces
// carry bit 2 of `backed`.
const WATER_TINT: u32 = 3u;
// The far sea floor's shade in gamma under the light that falls on the water (`fs_lod`): a bed some
// ten blocks down, sky light 5 of 15 (vanilla's curve 0.11) on sand, gravel and dirt.
const FAR_BED: f32 = 0.15;
// The far sea floor's own colour in gamma where its depth is known (`fs_lod`, `backed` >> 8): sand,
// gravel and dirt between, lit by the sky light the water above leaves it, a level a block, as
// vanilla's and Distant Horizons' floors (the shallows by a shore light, a deep lake near black).
const FAR_BED_ALBEDO: vec3<f32> = vec3(0.66, 0.6, 0.47);

fn to_gamma(c: vec3<f32>) -> vec3<f32> {
    return pow(max(c, vec3(0.0)), vec3(1.0 / 2.2));
}

@fragment
fn fs_translucent(in: VOut) -> @location(0) vec4<f32> {
    let albedo = translucent_albedo(in);
    let lit = shade(in, albedo);
    clip_dry_liquid(in);
    // Water over the world as it was before it (`scene.behind`), mixed as vanilla's 8-bit screen
    // mixes it, in gamma (chiacraft, stage 1 against vanilla + Distant Horizons): blended in linear
    // light the deep bed added next to nothing and the lakes stood flat and bright, (45, 86, 168)
    // where vanilla's are (47, 72, 122) with the bed and its seagrass showing. Written whole, so a
    // second water face behind it (a fall before a lake) is lost under it; glass blends as before.
    if (in.backed & 2u) != 0u && scene.behind.z > 0.5 {
        let px = vec2<i32>(in.clip.xy);
        // Nothing drawn under it (the sky's depth): over the dark sea floor far water lies on, as
        // Distant Horizons' own floor shows under vanilla's water there. At the cubes' edge their
        // water was drawn but no bed under it, and the far tile was left out: a pale ring of near
        // water over the sky's colour across every lake (stage 1, the bay at 400-530 blocks).
        if textureLoad(textures[u32(scene.behind.y)], px, 0).r <= 0.0 {
            return through_world_atmosphere(vec4(far_water(in, albedo), 1.0), in.rel, in.clip.xy);
        }
        let under = textureLoad(textures[u32(scene.behind.x)], px, 0).rgb;
        let mixed = mix(to_gamma(under), to_gamma(lit.rgb), lit.a);
        return through_world_atmosphere(vec4(pow(mixed, vec3(2.2)), 1.0), in.rel, in.clip.xy);
    }
    return through_world_atmosphere(lit, in.rel, in.clip.xy);
}

@fragment
fn fs_layers(in: VOut) -> @location(0) vec4<f32> {
    let color = translucent(in);
    clip_dry_liquid(in);
    return color;
}

// Water at `albedo`'s alpha over a dark sea floor, mixed in gamma, then fogged (`fs_lod`'s far water).
fn far_water(in: VOut, albedo: vec4<f32>) -> vec3<f32> {
    let lit = shade_unfogged(in, vec4(albedo.rgb, 1.0)).rgb;
    // The light alone: the tint taken out in linear light, as `shade_unfogged` put it in.
    var bed = FAR_BED * to_gamma(shade_unfogged(in, vec4(1.0)).rgb / max(pow(in.tint, vec3(2.2)), vec3(1e-4)));
    let depth = in.backed >> 8u;
    if depth > 0u {
        let left = vec4(max(15.0 - f32(depth), 0.0) / 15.0, 0.0, 0.0, 0.0);
        bed = FAR_BED_ALBEDO * lightmap(left, scene.params.z, scene.light.x, scene.light.y, scene.light.w, scene.environment.x);
    }
    let water = pow(mix(bed, to_gamma(lit), albedo.a), vec3(2.2));
    return fogged(water, plain_fog(in.dist, in.rel));
}

// Distant terrain (`client::lod`): a record is the `dir` face of a box in its tile, drawn with its
// block's texture laid block by block (its mips far off), its tint, and vanilla's
// corner shade (chiacraft, after upstream Weft f69243fd, PR #107; it was the texture's average
// colour, flat), full sky light. Its pixels in columns whose cubes show their ground are dropped
// (`lod_mask`); it sits a little lower so the cubes win along the edges.
fn lod_uv(dir: u32, p: vec3<f32>) -> vec2<f32> {
    if dir == 2u || dir == 3u {
        return p.xz;
    }
    if dir == 0u {
        return vec2(p.z, -p.y);
    }
    if dir == 1u {
        return vec2(-p.z, -p.y);
    }
    if dir == 4u {
        return vec2(-p.x, -p.y);
    }
    return vec2(p.x, -p.y);
}

@vertex
fn vs_lod(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VOut {
    let f = vi / 4u;
    let w0 = records[f * 4u];
    let w1 = records[f * 4u + 1u];
    // The corner shade (a smooth cell has none); the quad split along its lighter diagonal, as the
    // cubes' faces.
    var a = vec4<u32>(3u);
    // A water top's bits hold its depth (`lod_water_depth`), not a corner shade.
    let grid = lod_dir(w0) == LOD_FACE_GRID;
    let water = lod_tint(w0) == WATER_TINT;
    if !grid && !water {
        a = lod_ao(records[f * 4u + 3u]);
    }
    var c = vi % 4u;
    if a.x + a.z < a.y + a.w {
        c = (c + 1u) % 4u;
    }
    // A box's face, or a far tile's smooth cell (`lod_corner`, in the prelude).
    let corner = lod_corner(f, c, finish(vec3(0.0), origins[ii]).xyz);
    let dir = corner.dir;
    let local = corner.local;
    let pos = finish(local, origins[ii]);
    var out: VOut;
    out.clip = scene.view_proj * pos;
    out.dist = length(pos.xyz);
    out.rel = pos.xyz;
    let o = origins[ii] + g.cam_cube;
    out.pos = vec3<f32>(o.xyz * 16) + local;
    out.uv = lod_uv(dir, out.pos + vec3(0.0, 0.125, 0.0));
    let tex_id = w1 & FACE_TEX_MASK;
    let fr = texture_frame(tex_id);
    out.size = fr.size;
    out.layer = fr.a;
    out.layer2 = fr.b;
    out.blend = fr.blend;
    out.glow = 0xffffffffu;
    out.slot = 0u;
    out.light = vec4(1.0, 0.0, 0.0, 0.0);
    let kind = lod_tint(w0);
    out.backed = select(0u, 2u, kind == WATER_TINT);
    if water && !grid {
        out.backed |= lod_water_depth(records[f * 4u + 3u]) << 8u;
    }
    var tint = vec3(1.0);
    if kind != 0u {
        tint = unpack_rgb(biomes[corner.biome * g.extra.z + kind - 1u]);
    }
    out.tint = tint;
    // Overlays are upstream's face layers now, which distant tiles don't have.
    out.color = tint * SHADE[dir] * AO[a[c]];
    return out;
}

@fragment
fn fs_lod(in: VOut) -> @location(0) vec4<f32> {
    let half = i32(g.extra.w & 0x7FFFFFu);
    let col = vec2<i32>(floor(in.pos.xz / 16.0));
    let d = col - g.cam_cube.xz;
    if abs(d.x) <= half && abs(d.y) <= half {
        let w = 2 * half + 1;
        let i = u32(((col.y % w) + w) % w * w + ((col.x % w) + w) % w);
        if ((lod_mask[i / 32u] >> (i % 32u)) & 1u) != 0u {
            discard;
        }
    }
    let du = dpdx(in.uv);
    let dv = dpdy(in.uv);
    let nuv = nearest_uv(in.size, fract(in.uv), du, dv);
    var albedo = sample(in, nuv, du, dv);
    // Leaves far off as Distant Horizons colours them: the average of their opaque texels (its
    // `ClientBlockStateColorCache`, holes skipped). With Minecraft's dark leaf mips on (chiacraft,
    // test only, `core:mc_leaves`, bit 23) a smaller texel sums its opaque ones with the holes as
    // black, so over the opaque share (its alpha) it is their average again.
    if ((g.extra.w >> 23u) & 1u) != 0u && any(in.tint != vec3(1.0)) && albedo.a > 0.05 && albedo.a < 0.995 {
        albedo = vec4(albedo.rgb / albedo.a, albedo.a);
    }
    // Far water as Distant Horizons draws it (its `ColumnBox` keeps the sea floor's top under
    // water, drawn first; the water over it at the texture's alpha, mixed in gamma as vanilla's
    // screen mixes): over a bed that the water above has darkened (a block of sky light taken per
    // block of water, `DhLightingEngine`: lakes ten and more deep near black). Our far tiles have no
    // bed under their water, so it is that dark bed, lit as the water is. Drawn whole and lighter,
    // it was (44, 88, 169) against vanilla + DH's (43, 71, 126) (stage 1, the vista at noon).
    if (in.backed & 2u) != 0u {
        return vec4(far_water(in, albedo), 1.0);
    }
    // A cutout's clear texels (leaves' gaps) show its colour, not the unset texel's: white under a
    // tint, as the tint then colours it.
    let cover = smoothstep(0.1, 0.6, albedo.a);
    let tinted = any(in.tint != vec3(1.0));
    albedo = vec4(mix(select(albedo.rgb, vec3(1.0), tinted), albedo.rgb, cover), 1.0);
    return vec4(shade(in, albedo).rgb, 1.0);
}
