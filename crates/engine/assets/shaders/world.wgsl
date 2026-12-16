
var<private> TRI_FLIP: array<u32, 6> = array<u32, 6>(1u, 2u, 3u, 1u, 3u, 0u);
// A full blocker contributes 0.2 instead of 1.0 to the four samples at
// a corner. Each blocked neighbour therefore costs (1 - 0.2) / 4.
// FACE_INNER accounts for the fourth sample on faces looking into leaves.
var<private> AO: array<f32, 4> = array<f32, 4>(0.4, 0.6, 0.8, 1.0);
const VEGETATION_CUTOUT: u32 = 4u;
const WORLD_LIQUID: u32 = 1u;
const COVER_WALL: u32 = 2u;

fn surface_normal_bits(n: vec3<f32>) -> u32 {
    return pack4x8snorm(vec4(n, 0.0)) << 8u;
}
const LOD_DIR_SHIFT: u32 = 2u;
const LOD_TINTED: u32 = 1u;
const LOD_BOX: u32 = 32u;
const LOD_CUTOUT: u32 = 64u;
const LOD_LEAVES: u32 = 128u;
// chiacraft (far-glass, 12-09): how lit the room behind a far window reads, of the wall's own light
// (`lod_face_color`, `core:far_glass_dark`).
const FAR_GLASS_ROOM: f32 = 0.3;
const COVER_SIZE_SHIFT: u32 = 8u;

struct VOut {
    // Invariant: cutout blocks' shading (`fs_cutout_shade`) draws where the depth equals what their
    // depth pass (`fs_cutout_depth`) laid with the same vertex shader: bit-identical positions.
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // Textures (bindless indices) of this frame and the next.
    @location(1) @interpolate(flat) layer: u32,
    @location(2) color: vec3<f32>,
    @location(3) light: vec4<f32>,
    @location(5) @interpolate(flat) layer2: u32,
    @location(6) @interpolate(flat) blend: f32,
    @location(7) clip_cube: vec3<f32>,
    // The face's tint, also in `color`; alone it colors emission.
    @location(8) tint: vec3<f32>,
    // Glow mask texture (LabPBR emission), all ones: none.
    @location(9) @interpolate(flat) glow: u32,
    // Block shader slot of the texture, 0 none, and the block coordinates for it.
    @location(10) @interpolate(flat) slot: u32,
    @location(12) @interpolate(flat) size: f32,
    // 1 on a see-through face with the same block behind it (`FACE_BACKED`): its holes are filled.
    // 4 on tinted cutouts for vegetation filtering.
    // 2 on water (`WATER_TINT`); a far water top's depth from bit 8 (chiacraft).
    @location(13) @interpolate(flat) backed: u32,
    @location(14) rel: vec3<f32>,
    @location(15) @interpolate(flat) flags: u32,
}

// chiacraft (far-vertex, 12-06): where a pixel is, the cubes' coordinates, and how far from the eye,
// from `rel`: no longer outputs of every vertex (`pos`, `dist`), which a tiled GPU writes to memory
// and reads back per pixel. `offsets[0]`, the world's, is 0, so this is the sum `vs_face`,
// `vs_quad` and `vs_forest` made.
fn world_at(in: VOut) -> vec3<f32> {
    return in.rel + vec3<f32>(g.cam_cube.xyz * 16) + g.cam_frac.xyz;
}

fn eye_dist(in: VOut) -> f32 {
    return length(in.rel);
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

fn column_tint(x: i32, z: i32, tint: u32, fallback: vec3<f32>) -> vec4<f32> {
    let t = i32(g.ids.w);
    if t == 0 {
        return vec4(0.0);
    }
    let tx = ((x >> 4u) % t + t) % t;
    let tz = ((z >> 4u) % t + t) % t;
    let slot = u32(tz * t + tx);
    // A far vertex can straddle the moving window before the next column arrives.
    // Reject a wrapped slot still owned by the other side of the view.
    let owner = (g.ids.z + u32(t * t) * 256u) * g.extra.z + 259u * slot;
    if bitcast<i32>(biomes[owner]) != (x >> 4u) || bitcast<i32>(biomes[owner + 1u]) != (z >> 4u) {
        return vec4(0.0);
    }
    let cell = u32((z & 15) * 16 + (x & 15));
    let i = g.ids.z + slot * 256u + cell;
    let packed = biomes[i * g.extra.z + tint - 1u];
    if packed == 0u {
        return vec4(0.0);
    }
    let rgb = unpack_rgb(packed);
    if tint == 1u || tint == 2u {
        // Independent clocks for first coverage and later blend revisions.
        // A wet shoreline update must not restart the canopy fade.
        let header = (g.ids.z + u32(t * t) * 256u) * g.extra.z + u32(t * t) * 259u + slot * 2u;
        let age = g.ids.y - biomes[header];
        let weight = smoothstep(0.0, 250.0, f32(age));
        let history = biomes[header + 1u];
        var current = rgb;
        // Another resident slot can evict this history, but cannot tint this column.
        if history != 0u && biomes[history] == slot {
            let revision = g.ids.y - biomes[history + 1u];
            if revision < 250u {
                let old = biomes[history + 2u + cell * 2u + (tint - 1u)];
                let previous = select(fallback, unpack_rgb(old), old != 0u);
                current = mix(previous, rgb, smoothstep(0.0, 250.0, f32(revision)));
            }
        }
        return vec4(current * weight, weight);
    }
    if tint == WATER_TINT {
        let age = g.ids.y - biomes[owner + 2u];
        if age < 250u {
            let old = biomes[owner + 3u + cell];
            let previous = select(fallback, unpack_rgb(old), old != 0u);
            return vec4(mix(previous, rgb, smoothstep(0.0, 250.0, f32(age))), 1.0);
        }
    }
    return vec4(rgb, 1.0);
}

// Tint at a block corner: average of the four columns touching it, falling back to the face's
// own biome where colors are not uploaded yet.
fn tint_color(tint: u32, biome: u32, x: i32, z: i32) -> vec3<f32> {
    if tint == 0u {
        return vec3(1.0);
    }
    return blended_corner(tint, x, z, unpack_rgb(biomes[biome * g.extra.z + tint - 1u]));
}

fn blended_corner(tint: u32, x: i32, z: i32, fallback: vec3<f32>) -> vec3<f32> {
    var sum = vec4(0.0);
    var ready = 0.0;
    for (var k = 0; k < 4; k++) {
        let sample = column_tint(x - 1 + (k & 1), z - 1 + (k >> 1u), tint, fallback);
        sum += sample;
        ready = max(ready, sample.a);
    }
    if sum.a > 0.0 {
        // Normalizing four equally young samples cancels their fade. Keep
        // the face colour until the oldest contributor has fully arrived.
        // An established neighbour already anchors the average at a seam.
        return mix(fallback, sum.rgb / sum.a, ready);
    }
    return fallback;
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

// Resolve backed holes progressively around the former 48-block boundary.
// Keep the next interior face alive until even the last exterior texel has
// closed. Its centre can be one block farther from the eye.
const LEAF_FILL_START: f32 = 40.0;
const LEAF_FILL_END: f32 = 56.0;
const MC_LEAVES_NEAR: f32 = LEAF_FILL_END + 1.0;

fn mc_leaves_on() -> bool {
    return (g.extra.w & (1u << 23u)) != 0u;
}

// Only cutout faces use these high bits of backed. Zero and one retain
// their cheap fully open and fully backed meanings outside the band.
// The low 15 bits of w0 identify a face within a cube, independent of
// lighting, camera origin and draw order.
fn leaf_backing(w0: u32, distance: f32) -> u32 {
    if distance <= LEAF_FILL_START {
        return 0u;
    }
    if distance >= LEAF_FILL_END {
        return 1u;
    }
    let fill = smoothstep(LEAF_FILL_START, LEAF_FILL_END, distance);
    return ((w0 & 0x7fffu) << 16u) | (u32(round(255.0 * fill)) << 8u);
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
    let interior = (w0 & FACE_SAME_LEAF) != 0u;
    let backed = (w0 & FACE_BACKED) != 0u;
    out.backed = select(0u, 1u, backed);
    if interior || (backed && mc_leaves_on()) {
        let distance = length(finish(face_pos(w0) + vec3(0.5), origins[ii]).xyz);
        if interior && distance >= MC_LEAVES_NEAR {
            out.clip = vec4(0.0, 0.0, -1.0, 1.0);
            return out;
        }
        if backed && mc_leaves_on() {
            out.backed = leaf_backing(w0, distance);
        }
    }
    out.clip = scene.view_proj * pos;
    out.rel = pos.xyz;
    out.flags = 0u;
    out.uv = UVS[(c + 4u - ((w0 >> FACE_TURN_SHIFT) & FACE_TURN_MASK)) % 4u];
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
    let tint_kind = (w0 >> FACE_TINT_SHIFT) & TINT_MASK;
    if tint_kind != 0u && tint_kind != WATER_TINT {
        out.backed |= VEGETATION_CUTOUT;
    }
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

// The crossed model spans 0.15 .. 0.85, rounded to the near mesh's 1/32
// grid. Keep the tips inside their owning column for both terrain masks.
const CROSS_RADIUS: f32 = 11.0 / 32.0;

// Both diagonals and both terrain representations use the same world cell.
// Only bits 16..27 of the polynomial are used, so wrapping u32 is sufficient.
fn grass_offset(cell: vec2<i32>) -> vec3<f32> {
    let seed = (bitcast<u32>(cell.x) * 3129871u) ^ (bitcast<u32>(cell.y) * 116129781u);
    let bits = (seed * seed * 42317861u + seed * 11u) >> 16u;
    let u = vec3<f32>(vec3<u32>(bits, bits >> 4u, bits >> 8u) & vec3(15u)) / 15.0;
    let drift = clamp((u.xz - 0.5) * 0.5, vec2(-0.15), vec2(0.15));
    return vec3(drift.x, (u.y - 1.0) * 0.2, drift.y);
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
    // Leave authored offsets, rotated models and clipped quads alone.
    let tint_kind = (uvw >> QUAD_TINT_SHIFT) & TINT_MASK;
    let flat = ((uvw >> QUAD_TINT_SHIFT) & QUAD_FLAT) != 0u;
    var at = local;
    if flat && tint_kind == 1u && origins[ii].w == 0 && ((uvw >> QUAD_TINT_SHIFT) & QUAD_CLIP) == 0u {
        let centre = (p0 + p2) * 0.5;
        if all(fract(centre) == vec3(0.5)) && all(abs(p0.xz - p2.xz) == vec2(2.0 * CROSS_RADIUS)) {
            at += grass_offset((origins[ii].xz + g.cam_cube.xz) * 16 + vec2<i32>(floor(centre.xz)));
        }
    }
    let pos = finish(at, origins[ii]);
    var out: VOut;
    out.clip = scene.view_proj * pos;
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
    out.backed = select(0u, 2u, tint_kind == WATER_TINT);
    if flat && tint_kind == 1u {
        out.backed |= VEGETATION_CUTOUT;
    }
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
    return vec4(fogged(lit.rgb, plain_fog(eye_dist(in), in.rel)), lit.a);
}

fn shade_unfogged(in: VOut, albedo: vec4<f32>) -> vec4<f32> {
    if any(abs(in.clip_cube) > vec3(0.5)) { discard; }
    return shade_unclipped(in, albedo);
}

// chiacraft (mc-match, 12-09): the world's lightmap, near and far alike: Minecraft 1.21.1's own
// (`lightmap_121`) under `--mc-121`, the Minecraft look or no shader pack (bit 4, `Client::scene`:
// Weft's soft knee took full daylight to 0.93, the plain look ~4-7% darker than vanilla, mc1), else
// Weft's. The far tiles read it too, so far land is lit as the near cubes are.
fn world_lightmap(light: vec4<f32>) -> vec3<f32> {
    if (u32(scene.behind.w) & 4u) != 0u {
        return lightmap_121(light, scene.params.z, scene.light.y, scene.light.w);
    }
    return lightmap(light, scene.params.z, scene.light.x, scene.light.y, scene.light.w, scene.environment.x);
}

// chiacraft (fast-leaves, 12-05): `shade` with no clip test, for cube faces (`clip_cube` comes from
// `vs_quad` only): no discard in `fs_opaque_face`.
fn shade_solid(in: VOut, albedo: vec4<f32>) -> vec4<f32> {
    let lit = shade_unclipped(in, albedo);
    return vec4(fogged(lit.rgb, plain_fog(eye_dist(in), in.rel)), lit.a);
}

fn shade_unclipped(in: VOut, albedo: vec4<f32>) -> vec4<f32> {
    let lit_color = world_lightmap(in.light);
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
    return block_shade(in.slot, BlockPixel(in.uv, albedo, linear_light, world_at(in), scene.params.w));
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
    return filtered_uv(size, uv, du, dv, false);
}

fn filtered_uv(size: f32, uv: vec2<f32>, du: vec2<f32>, dv: vec2<f32>, foliage: bool) -> vec2<f32> {
    let inv_s = 1.0 / size;
    let t = uv * size;
    let r = round(t);
    // Below one pixel per texel, snapping pulls samples toward texel
    // boundaries and makes leaf coverage pulse. Let the mip filter take over.
    let pixels = inverseSqrt(max(du * du + dv * dv, vec2(1e-10))) * inv_s;
    let inv_pp = max(vec2(select(0.0, 1.0, foliage)), pixels);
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

// chiacraft (lod-ab, 12-01, `core:pass_colour`, checks only): each pass draws its own flat colour,
// shaded by the picture's own brightness, so a frame shows which pass won each pixel: near solid
// cubes red, near water and glass blue (at their own cover), far ground green, far water cyan, far
// forests yellow; the sky as it is (`Scene::dlss.w`).
fn pass_tint(c: vec4<f32>, t: vec3<f32>, keep_alpha: bool) -> vec4<f32> {
    if scene.dlss.w < 0.5 {
        return c;
    }
    let l = dot(c.rgb, vec3(0.299, 0.587, 0.114));
    return vec4(t * (0.35 + 0.65 * clamp(l * 2.0, 0.0, 1.0)), select(1.0, c.a, keep_alpha));
}

@fragment
fn fs_opaque(in: VOut) -> @location(0) vec4<f32> {
    return pass_tint(opaque_color(in), vec3(1.0, 0.15, 0.15), false);
}

// chiacraft (fast-leaves, 12-05): the opaque cube faces' entry (`vs_face`), with no discard. A cube
// face is never a liquid (`WORLD_LIQUID` comes from `vs_quad` only), and `clip_dry_liquid`'s discard
// in `fs_opaque` made Mali mark all opaque terrain as changing coverage, which turns off its early
// depth update and hidden-surface removal (malioc, Mali-G52: "Modifies coverage: true").
@fragment
fn fs_opaque_face(in: VOut) -> @location(0) vec4<f32> {
    return pass_tint(opaque_color_solid(in), vec3(1.0, 0.15, 0.15), false);
}

// chiacraft (lod-ab, 11-29): the cubes in the band before where they end (`g.extra.y`: that end in its
// low 16 bits, blocks across from the camera, the band from bit 16), drawn by these (`world_render`'s
// fade pipelines; `occlusion.wgsl` sends them there), dither into distant terrain, which draws exactly
// the pixels they leave (`cubes_have`): the tile-to-cube switch is a dither over the band, not a snap.
fn cube_coverage(rel: vec3<f32>, byte: u32) -> f32 {
    // Arrival and distance can overlap. Two opposed comparisons with the
    // same rank erased the entire cube when both fades reached halfway.
    let arrived = min(f32(byte) / 254.0, 1.0);
    let end = f32(g.extra.y & 65535u);
    if end <= 0.0 {
        return arrived;
    }
    let band = max(f32(g.extra.y >> 16u), 1.0);
    return arrived * (1.0 - smoothstep(end - band, end, length(rel.xz)));
}

@fragment
fn fs_opaque_fade(in: VOut) -> @location(0) vec4<f32> {
    if cube_faded(in.rel, in.clip.xy) {
        discard;
    }
    return pass_tint(opaque_color(in), vec3(1.0, 0.15, 0.15), false);
}

@fragment
fn fs_cutout_fade(in: VOut) -> @location(0) vec4<f32> {
    if cube_faded(in.rel, in.clip.xy) {
        discard;
    }
    return pass_tint(cutout_color(in), vec3(1.0, 0.15, 0.15), false);
}

@fragment
fn fs_translucent_fade(in: VOut) -> @location(0) vec4<f32> {
    if cube_faded(in.rel, in.clip.xy) {
        discard;
    }
    return pass_tint(translucent_color(in), vec3(0.15, 0.35, 1.0), true);
}

fn opaque_color(in: VOut) -> vec4<f32> {
    let du = dpdx(in.uv);
    let dv = dpdy(in.uv);
    let nuv = nearest_uv(in.size, in.uv, du, dv);
    var albedo = sample(in, nuv, du, dv);
    // chiacraft, fast leaves (`core:fast_leaves`): a leaf cube drawn opaque fills its holes with
    // the leaves' own dark colour (`backed_hole`), with no discard.
    if albedo.a < 0.5 {
        albedo = backed_hole(in, nuv);
    }
    clip_dry_liquid(in);
    return vec4(shade(in, albedo).rgb, 1.0);
}

// `opaque_color` without the liquids' discard (`fs_opaque_face`).
fn opaque_color_solid(in: VOut) -> vec4<f32> {
    let du = dpdx(in.uv);
    let dv = dpdy(in.uv);
    let nuv = nearest_uv(in.size, in.uv, du, dv);
    var albedo = sample(in, nuv, du, dv);
    if albedo.a < 0.5 {
        albedo = backed_hole(in, nuv);
    }
    return vec4(shade_solid(in, albedo).rgb, 1.0);
}

// Squared major radius of the UV footprint. Rotating the screen axes
// leaves both this and the footprint area unchanged.
fn major_squared(du: vec2<f32>, dv: vec2<f32>) -> f32 {
    let xx = dot(du, du);
    let yy = dot(dv, dv);
    return 0.5 * (xx + yy + length(vec2(xx - yy, 2.0 * dot(du, dv))));
}

fn sample_cutout(in: VOut, nuv: vec2<f32>, du: vec2<f32>, dv: vec2<f32>, vegetation: bool) -> vec4<f32> {
    let size = in.size;
    var footprint = min(dot(du, du), dot(dv, dv));
    if vegetation {
        // Pick the mip by area. Cap the width at twice the minor axis
        // so grazing grass blades keep their cutouts. Using the shorter
        // screen derivative instead changes brightness during a turn.
        let area = abs(du.x * dv.y - du.y * dv.x);
        let minor2 = area * area / max(major_squared(du, dv), 1e-20);
        footprint = min(area, 4.0 * minor2);
    }
    let lod = 0.5 * log2(max(1.0, footprint * size * size));
    var a = textureSampleLevel(textures[in.layer], linear_mipped, nuv, lod);
    if in.blend > 0.0 {
        let b = textureSampleLevel(textures[in.layer2], linear_mipped, nuv, lod);
        a = mix(a, b, in.blend);
    }
    // Bilinear edge samples are fractional even on binary textures. Count
    // half coverage up close, easing to the ordinary 0.1 cutoff as the
    // footprint grows so distant blades survive. All passes use this mask.
    if vegetation {
        let threshold = mix(0.5, 0.1, smoothstep(0.0, 2.5, lod));
        a.a = select(0.0, a.a, a.a > threshold);
    }
    return a;
}

// Give each missing texture texel a stable switch distance. Using a
// screen-space threshold here would make holes sparkle as the eye turns.
// Depth and colour must agree on which texels see the inner leaves.
fn fill_cutout_hole(in: VOut) -> bool {
    let fill = (in.backed >> 8u) & 255u;
    if fill == 0u {
        return (in.backed & 1u) != 0u;
    }
    let texel = vec2<u32>(floor(in.uv * in.size));
    let key = (in.backed >> 16u) ^ (texel.x * 0x9e3779b9u) ^ (texel.y * 0x85ebca6bu);
    let hash = (key ^ (key >> 16u)) * 0x7feb352du;
    return (hash >> 24u) < fill || fill == 255u;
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
    return pass_tint(cutout_color(in), vec3(1.0, 0.15, 0.15), false);
}

// chiacraft (phone cutout split, 12-06): cutout blocks in two passes (the engine's `cutout_split`,
// on tiled GPUs): `fs_cutout`'s depth with its discards alone and no colour, then `fs_cutout_shade`
// where the depth is theirs (tested Equal), with no discard, so the GPU keeps hidden-surface removal
// for the shading and shades each leaf pixel once. The same picture as `fs_cutout`.
@fragment
fn fs_cutout_depth(in: VOut) {
    let du = dpdx(in.uv);
    let dv = dpdy(in.uv);
    let nuv = filtered_uv(in.size, in.uv, du, dv, (in.backed & VEGETATION_CUTOUT) != 0u);
    clip_dry_liquid(in);
    if sample_cutout(in, nuv, du, dv, (in.backed & VEGETATION_CUTOUT) != 0u).a <= 0.1 && !fill_cutout_hole(in) {
        discard;
    }
}

@fragment
fn fs_cutout_shade(in: VOut) -> @location(0) vec4<f32> {
    let du = dpdx(in.uv);
    let dv = dpdy(in.uv);
    let nuv = filtered_uv(in.size, in.uv, du, dv, (in.backed & VEGETATION_CUTOUT) != 0u);
    var albedo = sample_cutout(in, nuv, du, dv, (in.backed & VEGETATION_CUTOUT) != 0u);
    if albedo.a <= 0.1 {
        albedo = backed_hole(in, nuv);
    }
    return pass_tint(vec4(shade(in, albedo).rgb, 1.0), vec3(1.0, 0.15, 0.15), false);
}

fn cutout_color(in: VOut) -> vec4<f32> {
    let du = dpdx(in.uv);
    let dv = dpdy(in.uv);
    let nuv = filtered_uv(in.size, in.uv, du, dv, (in.backed & VEGETATION_CUTOUT) != 0u);
    var albedo = sample_cutout(in, nuv, du, dv, (in.backed & VEGETATION_CUTOUT) != 0u);
    clip_dry_liquid(in);
    // Vanilla's alpha test (GL_GREATER 0.1).
    if albedo.a <= 0.1 {
        if !fill_cutout_hole(in) {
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
    // chiacraft (first-compile, 12-05): one `trace_cloud` call site for both ways (NVIDIA inlines
    // every call site); the second is `through_cloud` written out, the same steps.
    let exact = scene.atmosphere_extent.x != 0u;
    let s = scene.cloud;
    if !exact && s.color.a <= 0.0 {
        return color;
    }
    let dist = length(rel);
    let dir = rel / max(dist, 0.000001);
    let cloud = trace_cloud(s, dir, dist, scene);
    if exact {
        let resolved = resolve_rain(s, dir, dist, cloud, scene, pixel);
        return vec4(resolved.rgb + color.rgb * (1.0 - resolved.a), color.a);
    }
    // `trace_atmosphere`'s rain veil, then `through_cloud`'s mix.
    var veil = cloud.color;
    if s.ids.x == 0xffffffffu {
        veil = composite_rain_veil(s, dir, dist, cloud, scene);
    }
    return vec4(mix(color.rgb, veil.rgb, veil.a), color.a);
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

// chiacraft (far-water-match, 12-08, `core:far_water_behind`, `scene.behind.w` bit 16): the far
// ground under a far water pixel as near water shows its bed: the opaque world's copy
// (`scene.behind`) at that pixel, its depth taken back to where it lies, and the sky light the water
// above it holds back taken away, a level a block (the copy's far ground is lit dry). In gamma; `a`
// 0 where there is no copy, the setting is off or nothing lies under it (the old floor then).
// Before it, far water was opaque over one sand colour lit by the cell's mean depth: at the
// handover a bay went from flat teal to see-through over its ledges in one frame (cg3G f997-998).
// `lit_wet`: the ground is already lit by the water over it (the CPU tiles, `lod.rs` `light_of`):
// with `core:far_water_behind` 2 (bit 32) it is taken as drawn, not darkened a second time.
fn far_bed_behind(clip: vec2<f32>, rel: vec3<f32>, lit_wet: bool) -> vec4<f32> {
    if scene.behind.z < 0.5 || (u32(scene.behind.w) & 16u) == 0u {
        return vec4(0.0);
    }
    let px = vec2<i32>(clip);
    let d = textureLoad(textures[u32(scene.behind.y)], px, 0).r;
    if d <= 0.0 {
        return vec4(0.0);
    }
    let size = vec2<f32>(textureDimensions(textures[u32(scene.behind.x)]));
    let uv = clip / size;
    let h = scene.inv_view_proj * vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    let bed = h.xyz / h.w;
    let deep = clamp(rel.y - bed.y, 0.0, 15.0);
    let full = world_lightmap(vec4(1.0, 0.0, 0.0, 0.0));
    let left = world_lightmap(vec4((15.0 - deep) / 15.0, 0.0, 0.0, 0.0));
    let under = to_gamma(textureLoad(textures[u32(scene.behind.x)], px, 0).rgb);
    if lit_wet && (u32(scene.behind.w) & 32u) != 0u {
        return vec4(under, 1.0);
    }
    return vec4(under * left / max(full, vec3(1e-4)), 1.0);
}

// chiacraft (far-water-match, 12-08, checks only, `core:far_water_debug`): bit 64, far water drawn
// in its path's colour (CPU tiles with a depth cyan, without magenta; GPU tiles with a depth yellow,
// without orange; near water blue); bit 128, any water as grey by the depth to what lies under it
// (`scene.behind`, white 15 blocks or more, red where nothing does).
fn water_debug(clip: vec2<f32>, rel: vec3<f32>, path: vec3<f32>) -> vec4<f32> {
    let bits = u32(scene.behind.w);
    // Bit 256 (`core:far_water_debug` 3): no water, the ground under it as drawn (`ground_debug`).
    if (bits & 256u) != 0u {
        if scene.behind.z < 0.5 || textureLoad(textures[u32(scene.behind.y)], vec2<i32>(clip), 0).r <= 0.0 {
            return vec4(1.0, 0.0, 0.0, 1.0);
        }
        return vec4(textureLoad(textures[u32(scene.behind.x)], vec2<i32>(clip), 0).rgb, 1.0);
    }
    if (bits & 64u) != 0u {
        return vec4(path, 1.0);
    }
    if scene.behind.z < 0.5 {
        return vec4(1.0, 0.0, 0.0, 1.0);
    }
    let px = vec2<i32>(clip);
    let d = textureLoad(textures[u32(scene.behind.y)], px, 0).r;
    if d <= 0.0 {
        return vec4(1.0, 0.0, 0.0, 1.0);
    }
    let size = vec2<f32>(textureDimensions(textures[u32(scene.behind.x)]));
    let uv = clip / size;
    let h = scene.inv_view_proj * vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    let deep = clamp(rel.y - h.y / h.w, 0.0, 15.0) / 15.0;
    return vec4(vec3(pow(deep, 2.2)), 1.0);
}

fn water_debugging() -> bool {
    return (u32(scene.behind.w) & 448u) != 0u;
}

// chiacraft (far-water-match, 12-08, `core:far_water_debug` 3, bit 256): far ground in its path's
// hue at its own brightness, the CPU tiles' green, the GPU tiles' orange (cubes as they are).
fn ground_debug(c: vec4<f32>, hue: vec3<f32>) -> vec4<f32> {
    if (u32(scene.behind.w) & 256u) == 0u {
        return c;
    }
    return vec4(c.rgb * hue, c.a);
}

@fragment
fn fs_translucent(in: VOut) -> @location(0) vec4<f32> {
    return pass_tint(translucent_color(in), vec3(0.15, 0.35, 1.0), true);
}

fn translucent_color(in: VOut) -> vec4<f32> {
    let albedo = translucent_albedo(in);
    let lit = shade(in, albedo);
    clip_dry_liquid(in);
    // Water over the world as it was before it (`scene.behind`), mixed as vanilla's 8-bit screen
    // mixes it, in gamma (chiacraft, stage 1 against vanilla + Distant Horizons): blended in linear
    // light the deep bed added next to nothing and the lakes stood flat and bright, (45, 86, 168)
    // where vanilla's are (47, 72, 122) with the bed and its seagrass showing. Written whole, so a
    // second water face behind it (a fall before a lake) is lost under it; glass blends as before.
    // chiacraft (first-compile, 12-05): one `through_world_atmosphere` call for the three cases,
    // the colour picked first: NVIDIA inlines every call site, and its cloud tracing three times
    // made this entry 59k expressions (11.8 s to compile on a 3060 laptop, the join's wait).
    var color = lit;
    if (in.backed & 2u) != 0u && water_debugging() {
        return water_debug(in.clip.xy, in.rel, vec3(0.1, 0.2, 1.0));
    }
    if (in.backed & 2u) != 0u && scene.behind.z > 0.5 {
        let px = vec2<i32>(in.clip.xy);
        // Nothing drawn under it (the sky's depth): over the dark sea floor far water lies on, as
        // Distant Horizons' own floor shows under vanilla's water there. At the cubes' edge their
        // water was drawn but no bed under it, and the far tile was left out: a pale ring of near
        // water over the sky's colour across every lake (stage 1, the bay at 400-530 blocks).
        if textureLoad(textures[u32(scene.behind.y)], px, 0).r <= 0.0 {
            color = vec4(far_water(in, albedo), 1.0);
        } else {
            let under = textureLoad(textures[u32(scene.behind.x)], px, 0).rgb;
            let mixed = mix(to_gamma(under), to_gamma(lit.rgb), lit.a);
            color = vec4(pow(mixed, vec3(2.2)), 1.0);
        }
    }
    return through_world_atmosphere(color, in.rel, in.clip.xy);
}

@fragment
fn fs_layers(in: VOut) -> @location(0) vec4<f32> {
    let color = translucent(in);
    clip_dry_liquid(in);
    return pass_tint(color, vec3(1.0, 0.15, 0.15), false);
}

// Water at `albedo`'s alpha over a dark sea floor, mixed in gamma, then fogged (`fs_lod`'s far water).
fn far_water(in: VOut, albedo: vec4<f32>) -> vec3<f32> {
    let lit = shade_unfogged(in, vec4(albedo.rgb, 1.0)).rgb;
    // The light alone: the tint taken out in linear light, as `shade_unfogged` put it in.
    var bed = FAR_BED * to_gamma(shade_unfogged(in, vec4(1.0)).rgb / max(pow(in.tint, vec3(2.2)), vec3(1e-4)));
    let depth = in.backed >> 8u;
    if depth > 0u {
        let left = vec4(max(15.0 - f32(depth), 0.0) / 15.0, 0.0, 0.0, 0.0);
        bed = FAR_BED_ALBEDO * world_lightmap(left);
    }
    let water = pow(mix(bed, to_gamma(lit), albedo.a), vec3(2.2));
    return fogged(water, plain_fog(eye_dist(in), in.rel));
}

// Distant terrain (upstream Weft's `client::lod`, taken whole on lod-upstream): tiles of boxes,
// forest impostors and see-through surfaces made on the CPU from the GPU's samples, and the
// coarsest tiles made and drawn on the GPU alone (`far_lod`).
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

// chiacraft (far-vertex, 12-06): a far vertex's outputs slimmed, 12 values where they were 23: a
// tiled GPU writes every varying of every vertex to memory and reads it back per pixel (Mali-G57:
// far ground ~0.1 ms per 1k quads, ~80% of it per quad). The flat values are packed into whole
// words, each unpacked with the sums that made it. `layers`: the texture's layer, the next frame's
// in the high 16 bits. `pattern`: a grass wall's pattern layer, the texture's size in the high 16
// bits. `light_fade`: the fade's 16 bits (`LOD_DRAW_FADE_MASK`), then the light
// (`lod_light_bits`, 12 bits), then a masked parent's level (`lod_quad_cut`). `tint`: the colour `shade` multiplies (`lod_tint_of`). The position, its
// distance and the column it is of come from `rel` (`lod_input`), as upstream's `far_column` takes
// them.
struct LodOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) layers: u32,
    @location(2) shade: f32,
    @location(3) @interpolate(flat) light_fade: u32,
    @location(4) @interpolate(flat) tint: u32,
    @location(5) @interpolate(flat) blend: f32,
    @location(6) @interpolate(flat) pattern: u32,
    @location(7) rel: vec3<f32>,
    @location(8) @interpolate(flat) flags: u32,
    // Water and table-tinted leaves interpolate their colour across the face.
    @location(9) corner_tint: vec4<f32>,
}

// A far plant (`flags`, above `COVER_SIZE_SHIFT`'s bits, which only a grass wall reads).
const LOD_PLANT: u32 = 0x1000000u;
// chiacraft (farwater-depth, 12-06): a far sea's depth (1-15) in `LodOut::flags` bits 8-11, under LOD_PLANT's bit
// (at 24 the odd depths read as plants: the cubes' mask was read at the column's middle). Bits 8 up are COVER_SIZE
// only with COVER_WALL, which no sea has.
const LOD_SEA_SHIFT: u32 = 8u;
// `LodOut::tint`'s kinds, in its top 2 bits: none (white), a covered face's rgb565 (times
// `LOD_FACE_COVER_GAIN`) and a biome colour's 0xRRGGBB (`unpack_rgb`).
const LOD_TINT_565: u32 = 0x40000000u;
const LOD_TINT_RGB: u32 = 0x80000000u;

fn lod_tint_of(t: u32) -> vec3<f32> {
    if (t & LOD_TINT_RGB) != 0u {
        return unpack_rgb(t & 0xffffffu);
    }
    if (t & LOD_TINT_565) != 0u {
        let rgb = t & 0xffffu;
        return f32(LOD_FACE_COVER_GAIN) * vec3(f32(rgb >> 11u) / 31.0, f32((rgb >> 5u) & 63u) / 63.0, f32(rgb & 31u) / 31.0);
    }
    return vec3(1.0);
}

// chiacraft (forest-floor, 12-07): a far top with floor patches (`lod_set_floor`): its ground
// tinted from the live biome table (the seasons), the floor's colour (`gain`, RGB565) mixed in after
// by its share (the tint field's level), as an RGB565 tint. Its block light bits hold the biome.
fn lod_floor_tint(gain: u32, kind: u32, w2: u32, w3: u32) -> u32 {
    let bits = ((w2 >> LOD_FACE_LIGHT_RG_SHIFT) & 63u) | (((w3 >> LOD_FACE_LIGHT_B_SHIFT) & 7u) << 6u);
    var ground = vec3(1.0);
    if (bits >> 8u) != 0u {
        ground = unpack_rgb(biomes[(bits & 255u) * g.extra.z]);
    }
    let share = f32(kind - LOD_FACE_FLOOR + 1u) / f32(LOD_FACE_FLOOR_LEVELS);
    let t = clamp(mix(ground, lod_tint_of(LOD_TINT_565 | (gain & 0xffffu)), share) / f32(LOD_FACE_COVER_GAIN), vec3(0.0), vec3(1.0));
    let q = vec3<u32>(round(t * vec3(31.0, 63.0, 31.0)));
    return LOD_TINT_565 | (q.x << 11u) | (q.y << 5u) | q.z;
}

// A far face's light bits (`lod_light`'s): sky, then red, green and blue, 3 bits each.
fn lod_light_bits(w0: u32, w2: u32, w3: u32) -> u32 {
    let rg = (w2 >> LOD_FACE_LIGHT_RG_SHIFT) & 63u;
    let b = (w3 >> LOD_FACE_LIGHT_B_SHIFT) & 7u;
    let sky = (w0 >> LOD_FACE_SKY_SHIFT) & 7u;
    return sky | (rg << 3u) | (b << 9u);
}

// `lod_light` from `lod_light_bits`, with its sums.
fn lod_light_of(bits: u32) -> vec4<f32> {
    let sky = bits & 7u;
    let rg = (bits >> 3u) & 63u;
    let b = (bits >> 9u) & 7u;
    return vec4<f32>(select(f32(sky) * 2.0 / 15.0, 1.0, sky == 7u), vec3<f32>(f32(rg & 7u), f32((rg >> 3u) & 7u), f32(b)) * 2.0 / 15.0);
}

// Terrain has no block shader, clipping volume or emission. A grass wall uses its own pattern.
fn lod_input(v: LodOut) -> VOut {
    var out: VOut;
    out.clip = v.clip;
    out.uv = v.uv;
    out.layer = v.layers & 0xffffu;
    out.layer2 = v.layers >> 16u;
    out.blend = v.blend;
    out.color = select(lod_tint_of(v.tint), v.corner_tint.rgb, v.corner_tint.a > 0.5) * v.shade;
    out.light = lod_light_of(v.light_fade >> 16u);
    out.size = f32(v.pattern >> 16u);
    out.backed = bitcast<u32>(f32(v.light_fade & LOD_DRAW_FADE_MASK) / f32(LOD_DRAW_FADE_MASK) * 3.0 - 1.0);
    out.rel = v.rel;
    let dir = (v.flags >> LOD_DIR_SHIFT) & FACE_DIR_MASK;

    out.flags = (v.flags & 255u) | surface_normal_bits(FACE_DIRS[dir]);
    out.glow = 0xffffffffu;
    return out;
}

// The point of a far face the cubes' mask is read at. A
// wall lies on the line between two columns: it is of the one its box stands in, a little behind
// it, or the mask's pick between them flickers along it. A plant is of the column it stands in
// (its tile's scale is 1: `FAR_PLANT_LEVELS` under `PACKED_LEVEL`).
fn lod_at(v: LodOut) -> vec3<f32> {
    let at = v.rel + vec3<f32>(g.cam_cube.xyz * 16) + g.cam_frac.xyz;
    if (v.flags & LOD_PLANT) != 0u {
        return vec3(floor(at.x) + 0.5, at.y, floor(at.z) + 0.5);
    }
    return at - FACE_DIRS[(v.flags >> LOD_DIR_SHIFT) & FACE_DIR_MASK] * 0.25;
}

fn lod_tile_covered(data: u32) -> bool {
    return ((data >> LOD_DRAW_COVERED_SHIFT) & 1u) != 0u;
}

@vertex
fn vs_lod(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> LodOut {
    return lod_vertex(vi, ii);
}

fn lod_vertex(vi: u32, ii: u32) -> LodOut {
    let origin = origins[ii];
    let data = u32(origin.w);
    var out: LodOut;
    if lod_tile_covered(data) {
        out.clip = vec4(0.0, 0.0, -1.0, 1.0);
        return out;
    }
    let f = vi / 4u;
    let w0 = records[f * 4u];
    let w1 = records[f * 4u + 1u];
    let w2 = records[f * 4u + 2u];
    let w3 = records[f * 4u + 3u];
    let dir = lod_dir(w0);
    let covered = ((w3 >> LOD_FACE_COVER_SHIFT) & 1u) != 0u;
    let partial = ((w0 >> LOD_FACE_PARTIAL_SHIFT) & 1u) != 0u;
    let kind_raw = lod_tint(w0);
    // chiacraft (lod-ab step 2b): a far leaf box tinted from the table is leaves as any other. Only
    // on a covered face: elsewhere the field is the tint kind, and kind 3 is water (fc3: far water
    // tinted as grass, a pale yellow bay).
    let table_leaves = covered && kind_raw == LOD_FACE_TABLE_LEAVES;
    // chiacraft (forest-floor, 12-07): a far top with floor patches (`lod_set_floor`).
    let floor = covered && kind_raw >= LOD_FACE_FLOOR;
    let kind = select(kind_raw, LOD_FACE_FILLED_LEAVES, table_leaves);
    let plant = partial && covered && kind == LOD_FACE_PLANT;
    let plant_flags = (w2 >> LOD_FACE_HALF_SHIFT) & LOD_FACE_EDGE_MASK;
    let plant_table = (plant_flags & 16u) != 0u;
    // chiacraft: a merged far cell of leaves (whole, not a box part) is leaves, not a grass wall:
    // as one, its light bits were read as a pattern and its gaps filled with the bare tint, pale
    // and flat (lu25 hills, Manager 11-28).
    let cell_leaves = covered && !partial && kind == LOD_FACE_FILLED_LEAVES;
    let grass_wall = covered && !partial && dir != 3u && !cell_leaves;
    // chiacraft (farwater-depth, 12-06): a see-through sea's top carries its depth over the ground
    // (1..15) in the AO byte (`lod.rs`), not shade: to `fs_lod_surface` in the flags' top byte.
    // chiacraft (far-water-match, 12-08, `core:far_water_blend`, `scene.behind.w` bit 512): a sea top by
    // a biome border (AO byte 0x80 | corner bits << 4 | depth, `lod.rs` `water_blend_of`) carries the
    // other biome and its corners' shares (`lod_set_water_blend`): its tint is the two waters mixed
    // by k/3 at each corner below, interpolated across the cell, as the cubes blend.
    let ao_byte = w3 >> 24u;
    // Read from the record alone, not bit 512: a tile built with the setting on and still shown
    // after it is turned off would read its corner shares as shade (dark corners) until remade.
    let water_mix = dir == 3u && !covered && kind_raw == WATER_TINT && (ao_byte & 0x80u) != 0u && ao_byte != 0xFFu;
    let sea_depth = select(
        select(0u, ao_byte, dir == 3u && !covered && !partial && kind_raw == WATER_TINT && ao_byte <= 15u),
        select(0u, ao_byte & 15u, !partial),
        water_mix
    );
    let a = select(lod_ao(w3), vec4(3u), plant || grass_wall || sea_depth != 0u || water_mix);
    var c = vi % 4u;
    if a.x + a.z < a.y + a.w {
        c = (c + 1u) % 4u;
    }
    let scale = exp2(f32((data >> LOD_DRAW_SCALE_SHIFT) & LOD_DRAW_SCALE_MASK));
    let corner = CORNERS[dir * 4u + c];
    var shape = lod_corner(w0, w2, w3, corner);
    let u = select(corner.x, corner.z, dir < 2u);
    if plant {
        // The packed X/Z edge pairs are the endpoints of the plane.
        let packed = vec4<u32>(w3, w3 >> 5u, w3 >> 10u, w3 >> 15u) & vec4(LOD_FACE_EDGE_MASK);
        let edge = select(vec4<f32>(packed) / 16.0, vec4(0.0, 1.0, 0.0, 1.0), plant_table);
        // Plant AO stores the packed cell width (0xff on older tiles).
        let width = select(f32(ao_byte), 1.0, ao_byte == 255u);
        // Block-resolution grass follows the near mesh. A coarser sample
        // represents multiple plants and keeps one stable diagonal.
        let base = lod_pos(w0, w2).xz;
        let cell = (origin.xz + g.cam_cube.xz) * 16 + vec2<i32>(base * scale);
        let key = bitcast<u32>(cell.x) * 0x9e3779b9u ^ bitcast<u32>(cell.y) * 0x85ebca6bu;
        let reversed = select(((key ^ (key >> 16u)) & 1u) != 0u, dir == 1u, width == 1.0);
        var offset = vec3(0.0);
        if width == 1.0 && scale == 1.0 && plant_table && (plant_flags & TINT_MASK) == 1u {
            offset = grass_offset(cell);
        }
        let center = (edge.xz + edge.yw) * (0.5 * width) + offset.xz;
        let axis = (edge.yw - edge.xz) * width * vec2(1.0, select(1.0, -1.0, reversed));
        // The terrain pipeline culls back faces. Pick the visible winding
        // for each plane using its centre, identical for all four vertices.
        let to_eye = g.cam_frac.xz - vec2<f32>(origin.xz) * 16.0 - (base + center) * scale;
        let facing = dot(vec2(-axis.y, axis.x), to_eye) >= 0.0;
        // East and west have opposite corner orders. Start both planes
        // at their first endpoint before choosing the winding.
        let along = select(corner.z, 1.0 - corner.z, dir == 1u);
        let side = select(0.5 - along, along - 0.5, facing);
        let point = center + axis * (side * select(0.75, 2.0 * CROSS_RADIUS, width == 1.0));
        let height = f32((w2 >> (LOD_FACE_HALF_SHIFT + 5u)) & LOD_FACE_EDGE_MASK) / 16.0;
        shape = vec3(point.x, height * corner.y + offset.y, point.y);
    }
    // chiacraft (lod-morph): fading over its parent, the ground slides to it (`lod_morph`).
    shape.y += lod_morph(data, w0, w2, shape);
    // Keep the waterline recessed. Solids use the actual block plane in
    // the handover, with the clip-depth bias below breaking coplanar ties.
    // Ease back to the distant mesh offset well beyond the cube boundary.
    let grid = (lod_pos(w0, w2) + shape) * vec3(scale, 1.0, scale);
    let radius = max(256.0, f32(g.extra.w & 0x7fffffu) * 16.0);
    let distance_xz = length(vec2<f32>(origin.xz) * 16.0 + grid.xz - g.cam_frac.xz);
    let water = !covered && kind == WATER_TINT;
    let drop = select(smoothstep(radius, radius + 128.0, distance_xz), 1.0, water);
    let local = grid - vec3(0.0, 0.125 * drop, 0.0);
    let pos = finish(local, vec4<i32>(origin.xyz, 0));
    out.clip = scene.view_proj * pos;
    // Reverse-Z: a fallback wall sharing a plane with loaded geometry stays behind it.
    out.clip.z -= abs(out.clip.z) * 0.00001;
    // chiacraft (masked parent, LOD review M2 follow-up): a masked parent sits a little further back (1e-4 of its
    // distance: 0.2 b at 2 km), so where it draws over a child drawn in part the child's kept tiles win the depth
    // test instead of fighting it.
    if (data >> LOD_DRAW_MASKED_SHIFT) != 0u {
        out.clip.z -= abs(out.clip.z) * 0.0001;
    }
    var fade = data & LOD_DRAW_FADE_MASK;
    out.rel = pos.xyz;
    out.flags = (dir << LOD_DIR_SHIFT) | select(0u, LOD_BOX, partial) | select(0u, LOD_CUTOUT, (partial && covered && !floor) || cell_leaves);
    out.flags |= sea_depth << LOD_SEA_SHIFT;
    let o = origin + g.cam_cube;
    let world = vec3<f32>(o.xyz * 16) + grid;
    out.uv = lod_uv(dir, world);
    if plant {
        out.uv = vec2(select(1.0 - u, u, dir == 0u || dir == 5u), 1.0 - corner.y);
        out.flags |= LOD_PLANT;
    }
    let tex_id = w1 & FACE_TEX_MASK;
    let fr = texture_frame(tex_id);
    var pattern_layer = 0u;
    out.blend = fr.blend;
    var light = lod_light_bits(w0, w2, w3);
    if ((partial && covered) || cell_leaves) && kind == LOD_FACE_FILLED_LEAVES {
        out.flags |= LOD_LEAVES;
    }
    var tint_bits = 0u;
    var shade = select(SHADE[dir] * AO[a[c]], 1.0, plant);
    if covered {
        let rgb = w1 >> FACE_BIOME_SHIFT;
        tint_bits = LOD_TINT_565 | (rgb & 0xffffu);
        if plant {
            let plant_kind = plant_flags & TINT_MASK;
            var tint = vec3(1.0);
            if plant_kind != 0u {
                if plant_table {
                    let biome = (w3 >> 10u) & 1023u;
                    tint = unpack_rgb(biomes[biome * g.extra.z + plant_kind - 1u]);
                } else {
                    // A partial sample uses the endpoint bits for geometry.
                    // Remove the texture mean already in its tuft colour.
                    let mean = unpack_rgb(tex_info[tex_id * 4u + 3u]);
                    let gain = lod_tint_of(tint_bits);
                    let recovered = min(gain / max(mean, vec3(1.0 / 31.0)), vec3(1.0));
                    tint = select(gain, recovered, mean > vec3(0.0));
                }
                let end = f32(g.extra.y & 65535u);
                let dist = length(pos.xz);
                if end > 0.0 && dist < end + 32.0 {
                    let block = o.xz * 16 + vec2<i32>(round(local.xz));
                    let near = blended_corner(plant_kind, block.x, block.y, tint);
                    tint = mix(near, tint, smoothstep(end, end + 32.0, dist));
                }
            }
            out.corner_tint = vec4(tint, 1.0);
        }
        // chiacraft (lod-ab step 2b, `core:lod_leaf_table`): a far leaf box carries its biome and
        // tint kind instead (`lod_leaf_table`), tinted from the live table as the cubes are.
        if table_leaves {
            let k = rgb >> 10u;
            tint_bits = 0u;
            if k != 0u {
                tint_bits = LOD_TINT_RGB | (biomes[(rgb & 1023u) * g.extra.z + k - 1u] & 0xffffffu);
            }
        }
        if floor {
            tint_bits = lod_floor_tint(rgb, kind_raw, w2, w3);
            light &= 7u;
        }
        if grass_wall {
            // The texture represents the grass emerging from the lower step.
            shade = mix(SHADE[dir], 1.0, 0.65);
            let pattern_id = (w3 >> LOD_FACE_PATTERN_LOW_SHIFT)
                | (((w2 >> LOD_FACE_LIGHT_RG_SHIFT) & LOD_FACE_PATTERN_MID_MASK) << 8u)
                | (((w3 >> LOD_FACE_LIGHT_B_SHIFT) & LOD_FACE_PATTERN_HIGH_MASK) << 14u);
            let pattern = texture_frame(pattern_id);
            out.flags |= COVER_WALL | (u32(pattern.size) << COVER_SIZE_SHIFT);
            pattern_layer = pattern.a;
            light &= 7u;
        }
    } else if water_mix {
        let b_bits = (w3 >> LOD_FACE_LIGHT_B_SHIFT) & 7u;
        let other = ((w2 >> LOD_FACE_LIGHT_RG_SHIFT) & 63u) | ((b_bits & 1u) << 6u);
        let corners = ((ao_byte >> 4u) & 7u) | (((w0 >> LOD_FACE_SKY_SHIFT) & 7u) << 3u) | ((b_bits >> 1u) << 6u);
        let own = unpack_rgb(biomes[(w1 >> FACE_BIOME_SHIFT) * g.extra.z + kind - 1u]);
        let near = unpack_rgb(biomes[other * g.extra.z + kind - 1u]);
        let at = u32(corner.x > 0.5) + 2u * u32(corner.z > 0.5);
        out.corner_tint = vec4(mix(own, near, f32((corners >> (2u * at)) & 3u) / 3.0), 1.0);
        // The face's flat tint (what reads `tint` alone): its own water.
        tint_bits = LOD_TINT_RGB | (biomes[(w1 >> FACE_BIOME_SHIFT) * g.extra.z + kind - 1u] & 0xffffffu);
        // Under the open sky: the sky bits hold corner shares.
        light = 7u;
    } else if kind != 0u {
        tint_bits = LOD_TINT_RGB | (biomes[(w1 >> FACE_BIOME_SHIFT) * g.extra.z + kind - 1u] & 0xffffffu);
    }
    // Match the cubes' blended biome colours throughout the handover. Ease back to
    // the tile's own tint over 32 blocks beyond it. Keep the same varying active at
    // every vertex of a face, including corners outside the window or still loading.
    let sea = !covered && !partial && dir == 3u && kind == WATER_TINT && (u32(scene.behind.w) & 512u) != 0u;
    // Ordinary grass and foliage carry the tint kind directly. Covered faces
    // reuse those bits for the shape, except for leaves with a packed table key.
    // Read the same four columns as the cube during the entire cross-fade.
    let land = !covered && (kind == 1u || kind == 2u);
    let live_kind = select(kind, (w1 >> FACE_BIOME_SHIFT) >> 10u, table_leaves);
    if land || sea || (table_leaves && live_kind != 0u) {
        var color = select(lod_tint_of(tint_bits), out.corner_tint.rgb, water_mix);
        let end = f32(g.extra.y & 65535u);
        let dist = length(pos.xz);
        if end > 0.0 && dist < end + 32.0 {
            let block = o.xz * 16 + vec2<i32>(round(local.xz));
            let near = blended_corner(live_kind, block.x, block.y, color);
            color = mix(near, color, smoothstep(end, end + 32.0, dist));
        }
        // vs_face interpolates the product. Interpolating tint and AO
        // separately adds cross terms at shadowed biome boundaries.
        out.corner_tint = vec4(color * shade, 1.0);
        shade = 1.0;
    }
    if any(lod_tint_of(tint_bits) != vec3(1.0)) {
        out.flags |= LOD_TINTED;
    }
    out.shade = shade;
    out.tint = tint_bits;
    out.layers = (fr.a & 0xffffu) | (fr.b << 16u);
    out.pattern = (pattern_layer & 0xffffu) | (u32(fr.size) << 16u);
    // chiacraft (masked parent, `core:lod_masked_parent`): a parent drawn over part of itself carries the
    // quadrants it draws in its fade's low 4 bits (at most 0.0007 off) and its level in the top 4 (light
    // takes 12 bits from 16): `lod_quad_cut`. Level 0 there is every other tile (a masked parent is L1+).
    var masked_level = 0u;
    if (data >> LOD_DRAW_MASKED_SHIFT) != 0u {
        fade = (fade & ~LOD_DRAW_QUADS_MASK) | ((data >> LOD_DRAW_QUADS_SHIFT) & LOD_DRAW_QUADS_MASK);
        masked_level = (data >> LOD_DRAW_MASK_LEVEL_SHIFT) & LOD_DRAW_MASK_LEVEL_MASK;
    }
    out.light_fade = fade | ((light & 0xfffu) << 16u) | (masked_level << 28u);
    return out;
}

// chiacraft (masked parent): whether this fragment of a masked parent lies in a quadrant it leaves to its
// children's tiles (`lod_vertex`'s bits). Its tile's origin is a multiple of its size, so the quadrant is the
// parity of the world position over half of it, taken at `lod_at` (a wall in the column its box stands in).
fn lod_quad_cut(v: LodOut) -> bool {
    let level = v.light_fade >> 28u;
    if level == 0u {
        return false;
    }
    let half = f32(16u << level);
    let at = lod_at(v);
    let q = u32(i32(floor(at.x / half)) & 1) + 2u * u32(i32(floor(at.z / half)) & 1);
    return ((v.light_fade >> q) & 1u) == 0u;
}

// Whether cubes show the column at `pos`, distant terrain giving way to them there: its ground
// (part 0) or its top (part 1, a sea's surface).
fn shown_by_cubes(pos: vec3<f32>, part: u32) -> bool {
    // chiacraft: the low 23 bits; the rest carry `core:mc_leaves` and `core:far_look` (`Globals`).
    let half = i32(g.extra.w & 0x7FFFFFu);
    let col = vec2<i32>(floor(pos.xz / 16.0));
    let d = col - g.cam_cube.xz;
    if abs(d.x) > half || abs(d.y) > half {
        return false;
    }
    let w = 2 * half + 1;
    let i = u32(((col.y % w) + w) % w * w + ((col.x % w) + w) % w);
    let words = (u32(w * w) + 31u) / 32u;
    let mask_header = 2u * words;
    // chiacraft (lod-handover, 12-07): the stride's top bit, `core:lod_cube_handover`: the layer
    // bits alone say which cubes are the cubes' (`Lod::update_mask`), with no column test first.
    let per_cube = (lod_mask[mask_header + 1u] >> 31u) != 0u;
    let shown = ((lod_mask[i / 32u + part * words] >> (i % 32u)) & 1u) != 0u;
    if !shown && !per_cube {
        return false;
    }
    let layer = i32(floor(pos.y / 16.0)) - bitcast<i32>(lod_mask[mask_header]);
    let stride = lod_mask[mask_header + 1u] & 0x7FFFFFFFu;
    if layer < 0 || u32(layer) / 32u >= stride {
        return false;
    }
    let bit = u32(layer);
    return ((lod_mask[mask_header + 2u + i * stride + bit / 32u] >> (bit % 32u)) & 1u) != 0u;
}

// chiacraft (lod-ab, lu29): whether cubes draw the column beside a distant wall, its ground or
// only its sea's top: a deep sea's ground is below the cubes' reach, and the wall stood over the
// near water as a solid face from a pier's deck down (the far column's ground at the deck).
fn shown_beside(pos: vec3<f32>) -> bool {
    // chiacraft (lod-redesign, 12-09): no longer forced false past where the cubes start to fade.
    // That kept every far wall in the band standing beside cube-drawn columns, and a far column
    // whose ground is a cap (imported mushrooms, flower heads) stood as a pillar there in every
    // hored arm (PIL, ho1). The band's dither already complements per pixel (`cubes_have`).
    return shown_by_cubes(pos, 0u) || shown_by_cubes(pos, 1u);
}

// Fixed-point interleaved gradient noise. Keep both sides of the fade on
// identical pixel ranks without a repeating 4x4 checkerboard. The phase
// stays zero without temporal filtering and visits all 16 strata with it.
fn lod_threshold(pixel: vec2<f32>) -> f32 {
    let p = vec2<u32>(pixel);
    let gradient = (p.x * 1128388u + p.y * 97931u) & 0xffffffu;
    let rank = (((gradient >> 8u) * 13563u) >> 16u) + 112u * u32(scene.taa_frame.w);
    return (f32(rank & 255u) + 0.5) / 256.0;
}

// chiacraft (lod-ab N3): whether the cubes have the column at `pos` at this pixel: `shown_by_cubes`,
// and for a column they took less than `core:lod_fade_ms` ago only the share of pixels its fade has
// reached (a byte a column after the layers, `Lod::update_mask`; 255 done), the tile drawn in the rest.
fn cubes_have(pos: vec3<f32>, rel: vec3<f32>, part: u32, pixel: vec2<f32>) -> bool {
    if !shown_by_cubes(pos, part) {
        return false;
    }
    // The mask uses a point inside the owner. Distance uses the surface
    // itself, exactly as the near pass does, even along a vertical wall.
    return lod_threshold(pixel) < cube_coverage(rel, cube_fade_byte(pos, false));
}

// chiacraft (cube-fade-in, 12-08): the fade byte (`Lod::update_mask`) of the column at `pos` for its
// cube there, 255 when that cube shows whole. With `core:lod_cube_fade_in` a column's "new" bits
// (a layer word set per column after the fade bytes) say which of its cubes the fade is for: only
// those fade, the rest of the column shows whole, so a tower's cube added to a column already shown
// fades on its own. A column with no new bits fades all its cubes (as before), or none when `only_new`.
fn cube_fade_byte(pos: vec3<f32>, only_new: bool) -> u32 {
    let half = i32(g.extra.w & 0x7FFFFFu);
    let col = vec2<i32>(floor(pos.xz / 16.0));
    let d = col - g.cam_cube.xz;
    if abs(d.x) > half || abs(d.y) > half {
        return 255u;
    }
    let w = 2 * half + 1;
    let cols = u32(w * w);
    let i = u32(((col.y % w) + w) % w * w + ((col.x % w) + w) % w);
    let mask_header = 2u * ((cols + 31u) / 32u);
    let stride = lod_mask[mask_header + 1u] & 0x7FFFFFFFu;
    let fades = mask_header + 2u + cols * stride;
    let byte = (lod_mask[fades + i / 4u] >> ((i % 4u) * 8u)) & 255u;
    if byte == 255u {
        return 255u;
    }
    let news = fades + (cols + 3u) / 4u + i * stride;
    if news + stride > arrayLength(&lod_mask) {
        return select(byte, 255u, only_new);
    }
    var any = 0u;
    for (var k = 0u; k < stride; k++) {
        any |= lod_mask[news + k];
    }
    if any == 0u {
        return select(byte, 255u, only_new);
    }
    let layer = i32(floor(pos.y / 16.0)) - bitcast<i32>(lod_mask[mask_header]);
    if layer < 0 || u32(layer) / 32u >= stride {
        return 255u;
    }
    let bit = u32(layer);
    if ((lod_mask[news + bit / 32u] >> (bit % 32u)) & 1u) != 0u {
        return byte;
    }
    return 255u;
}

// chiacraft (cube-fade-in, 12-08): a pixel a cube new to its column leaves to the far tile while the
// column fades in (`cube_fade_byte`): the exact complement of `cubes_have`, so each pixel shows one
// of the two. The point is moved a little away from the eye, into the block whose face it is, so a
// face on a cube's border reads its own cube. The fade pipelines draw cubes put lately (`CubeTable`'s
// `FADE_IN`); a cube in no new bits draws whole.
fn cube_faded(rel: vec3<f32>, pixel: vec2<f32>) -> bool {
    let pos = rel + normalize(rel) * 0.02 + vec3<f32>(g.cam_cube.xyz * 16) + g.cam_frac.xyz;
    let byte = cube_fade_byte(pos, true);
    return lod_threshold(pixel) >= cube_coverage(rel, byte);
}

// chiacraft (lod-handover, 12-07): a tile shown for the first time, with no coarser or finer tile
// drawn before it to fade from (a new root at the reach's edge, all of them after a /tp), comes out
// of the fog colour: a `backed` between 1 and 2 is how far its fade has got (`Lod::draw_frontier`,
// `core:lod_first_fade_ms`); 2 and over is a tile shown whole.
fn first_fade(c: vec4<f32>, backed: u32) -> vec4<f32> {
    let f = bitcast<f32>(backed);
    if f <= 1.0 || f >= 1.995 {
        return c;
    }
    return vec4(fogged(c.rgb, 2.0 - f), c.a);
}

fn lod_fade_visible(fade: f32, pixel: vec2<f32>) -> bool {
    // Normal LOD tiles are always visible.
    if fade > 1.0 {
        return true;
    }
    // Use a different ordering for parent/child selection so overlapping
    // cube fades do not systematically remove one level of the pair.
    let threshold = lod_threshold(pixel.yx);

    if fade < 0.0 {
        return threshold >= fade + 1.0;
    }

    return threshold < fade;
}

// Forest atlases contain already tinted, directionally shaded views.
// The view indices and their weights are uniform over the entire tree.
struct ForestOut {
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) rel: vec3<f32>,
    @location(2) @interpolate(flat) layer: u32,
    @location(3) @interpolate(flat) fade: f32,
    @location(4) @interpolate(flat) frame: vec2<u32>,
    @location(5) @interpolate(flat) weight: vec2<f32>,
    @location(6) @interpolate(flat) vertical: vec2<f32>,
    @location(7) polar_uv: vec2<f32>,
}

@vertex
fn vs_forest(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> ForestOut {
    let data = u32(origins[ii].w);
    let scale = exp2(f32((data >> LOD_DRAW_SCALE_SHIFT) & LOD_DRAW_SCALE_MASK));
    let fade = f32(data & LOD_DRAW_FADE_MASK) / f32(LOD_DRAW_FADE_MASK) * 3.0 - 1.0;
    return forest_vertex((vi / 4u) * 4u, vi % 4u, origins[ii].xyz, scale, fade);
}

// chiacraft (far-tree-cover #9, 12-07): a GPU-made far tile's groves (`terrain.wgsl` `far_trees`),
// after its samples, six vertices a grove, x/z in sixteenths of the tile's step.
@vertex
fn vs_forest_far(@builtin(vertex_index) vi: u32) -> ForestOut {
    let tri = array<u32, 6>(0u, 1u, 2u, 0u, 2u, 3u);
    let f = far_draw.base + FAR_TILE_TREES_AT + 4u + (vi / 6u) * 4u;
    return forest_vertex(f, tri[vi % 6u], far_draw.cube, f32(far_draw.step) / 16.0, far_draw.fade);
}

// A tree record's quad corner `c` (upstream Weft's `vs_forest`, chiacraft: shared with `vs_forest_far`).
fn forest_vertex(f: u32, c: u32, cube: vec3<i32>, scale: f32, fade: f32) -> ForestOut {
    let xz = records[f];
    let y = records[f + 1u];
    let radius = bitcast<f32>(records[f + 2u]);
    // Records keep tile-local x/z, signed ground height, model height, horizontal radius and atlas.
    let half = vec3(radius, f32(y >> 16u) * 0.5, radius);
    let center = vec3(f32(xz & 65535u) * scale, f32(i32(y << 16u) >> 16u) + half.y - 0.125, f32(xz >> 16u) * scale);
    let rel = finish(center, vec4<i32>(cube, 0)).xyz;
    // Select the view in object space. Coarse groves are wider but keep their physical height.
    let normal = normalize(-rel / half);
    let horizontal = length(normal.xz);
    let facing = select(vec2(0.0, 1.0), normal.xz / max(horizontal, 1e-6), horizontal > 1e-6);
    let right = vec3(facing.y, 0.0, -facing.x);
    let up = cross(normal, right);
    let corner = array<vec2<f32>, 4>(vec2(-1.0, -1.0), vec2(1.0, -1.0), vec2(1.0, 1.0), vec2(-1.0, 1.0))[c];
    let offset = (right * corner.x + up * corner.y) * sqrt(3.0) * half;
    var out: ForestOut;
    out.rel = rel + offset;
    out.clip = scene.view_proj * vec4(out.rel, 1.0);
    out.uv = corner * vec2(0.5, -0.5) + 0.5;
    out.layer = records[f + 3u] & 0xffffu;
    out.fade = fade;

    let pi = 3.14159265;
    let yaw = atan2(facing.x, facing.y);
    let angles = vec2(fract(yaw / (2.0 * pi) + 1.0) * f32(FOREST_VIEWS),
        (asin(clamp(normal.y, -1.0, 1.0)) / pi + 0.5) * f32(FOREST_ELEVATIONS - 1u));
    // A narrow angular blend made crowns turn in short jumps. Keep
    // exact atlas views near the centre of each sector and ease between.
    let weight = smoothstep(vec2(0.125), vec2(0.875), fract(angles));
    let base = vec2<u32>(angles) + select(vec2(0u), vec2(1u), weight == vec2(1.0));
    out.weight = select(weight, vec2(0.0), weight == vec2(1.0));
    out.frame = vec2(base.x % FOREST_VIEWS, min(base.y, FOREST_ELEVATIONS - 1u));

    // In the orthographic bake a vertical trunk projects to cos(pitch)
    // times its height. Align it in both rows before blending. Ease out
    // above 30 degrees as the top of the crown takes over the silhouette.
    let rows = vec2(f32(out.frame.y)) + vec2(0.0, 1.0);
    let projected = sin(rows * (pi / f32(FOREST_ELEVATIONS - 1u)));
    let correction = smoothstep(0.70710678, 0.8660254, horizontal);
    out.vertical = mix(vec2(1.0), projected / max(horizontal, 0.70710678), correction);

    // At either pole the eight yaw views differ only by rotation. Project
    // into the bake's yaw-zero basis so the silhouette stays fixed as the
    // billboard swings under the camera. The bottom row has reversed up.
    let turn = select(-facing.x, facing.x, normal.y >= 0.0);
    let uv = out.uv - 0.5;
    out.polar_uv = 0.5 + facing.y * uv + turn * vec2(uv.y, -uv.x);
    return out;
}

// The atlas has no padding. Share a clamped footprint between both yaw
// views, keeping trilinear filtering wherever it cannot cross a border.
struct ForestSample {
    uv: vec2<f32>,
    coarse: vec2<f32>,
    level: f32,
    fraction: f32,
}

fn forest_view(layer: u32, frame: vec2<u32>, tap: ForestSample) -> vec4<f32> {
    let grid = vec2(f32(FOREST_VIEWS), f32(FOREST_ELEVATIONS));
    let origin = vec2<f32>(frame);
    var p = textureSampleLevel(textures[layer], linear_mipped, (origin + tap.uv) / grid, tap.level);
    if tap.fraction > 0.0 {
        let q = textureSampleLevel(textures[layer], linear_mipped, (origin + tap.coarse) / grid, tap.level + 1.0);
        p = mix(p, q, tap.fraction);
    }
    return vec4(p.rgb * p.a, p.a);
}

fn forest_row(layer: u32, uv: vec2<f32>, frame: vec2<u32>, weight: f32, level: f32, edge: f32) -> vec4<f32> {
    let coarse = clamp(uv, vec2(edge), vec2(1.0 - edge));
    let split = fract(level) > 0.0 && any(uv != coarse);
    let fine = clamp(uv, vec2(0.5 * edge), vec2(1.0 - 0.5 * edge));
    let tap = ForestSample(select(coarse, fine, split), coarse,
        select(level, floor(level), split), select(0.0, fract(level), split));
    let first = forest_view(layer, frame, tap);
    if weight <= 0.0 {
        return first;
    }
    let next = vec2((frame.x + 1u) % FOREST_VIEWS, frame.y);
    return mix(first, forest_view(layer, next, tap), weight);
}

@fragment
fn fs_forest(in: ForestOut) -> @location(0) vec4<f32> {
    let du = dpdx(in.uv);
    let dv = dpdy(in.uv);
    let pole_dx = dpdx(in.polar_uv);
    let pole_dy = dpdy(in.polar_uv);
    let world = in.rel + vec3<f32>(g.cam_cube.xyz * 16) + g.cam_frac.xyz;
    if !lod_fade_visible(in.fade, in.clip.xy) || cubes_have(world, in.rel, 0u, in.clip.xy) {
        discard;
    }
    let size = f32(FOREST_FRAME);
    let footprint = sqrt(major_squared(du, dv)) * size;
    // The last two atlas levels lose the transparent border. In the
    // one-texel view the coverage correction can fill the whole quad.
    // Preserve at least four texels across each individual tree view.
    let level = clamp(log2(max(1.0, footprint)), 0.0, max(0.0, log2(size) - 2.0));
    let edge = 0.5 * exp2(ceil(level)) / size;
    var p: vec4<f32>;
    if in.frame.y == 0u || in.frame.y == FOREST_ELEVATIONS - 1u {
        let uv = filtered_uv(size, in.polar_uv, pole_dx, pole_dy, true);
        p = forest_row(in.layer, uv, vec2(0u, in.frame.y), 0.0, level, edge);
    } else {
        let scale = vec2(1.0, in.vertical.x);
        let uv = filtered_uv(size, (in.uv - 0.5) * scale + 0.5, du * scale, dv * scale, true);
        p = forest_row(in.layer, uv, in.frame, in.weight.x, level, edge);
    }
    if in.weight.y > 0.0 {
        let next = in.frame + vec2(0u, 1u);
        var q: vec4<f32>;
        if next.y == FOREST_ELEVATIONS - 1u {
            let uv = filtered_uv(size, in.polar_uv, pole_dx, pole_dy, true);
            q = forest_row(in.layer, uv, vec2(0u, next.y), 0.0, level, edge);
        } else {
            let scale = vec2(1.0, in.vertical.y);
            let uv = filtered_uv(size, (in.uv - 0.5) * scale + 0.5, du * scale, dv * scale, true);
            q = forest_row(in.layer, uv, next, in.weight.x, level, edge);
        }
        p = mix(p, q, in.weight.y);
    }
    if p.a < 0.32 {
        discard;
    }
    // No block program, emission mask or liquid clipping on a baked tree.
    var surface: VOut;
    surface.rel = in.rel;
    surface.color = vec3(1.0);
    surface.light = vec4(1.0, 0.0, 0.0, 0.0);
    surface.glow = 0xffffffffu;
    let color = shade_solid(surface, vec4(p.rgb / p.a, 1.0));
    return pass_tint(first_fade(color, bitcast<u32>(in.fade)), vec3(1.0, 1.0, 0.1), false);
}

@fragment
fn fs_lod(v: LodOut) -> @location(0) vec4<f32> {
    let in = lod_input(v);
    let du = dpdx(in.uv);
    let dv = dpdy(in.uv);
    if !lod_fade_visible(bitcast<f32>(in.backed), in.clip.xy) || lod_quad_cut(v) {
        discard;
    }
    let at = lod_at(v);
    if cubes_have(at, v.rel, 0u, in.clip.xy) {
        let dir = (v.flags >> LOD_DIR_SHIFT) & FACE_DIR_MASK;
        // A near column may omit a side against its neighbor. Keep the wall
        // across the boundary until that neighboring column also draws cubes.
        if (v.flags & LOD_BOX) != 0u || dir == 2u || dir == 3u || shown_beside(at + FACE_DIRS[dir] * 0.5) {
            discard;
        }
    }
    let c = lod_face_color(v, in, du, dv, false);
    if c.a == 0.0 {
        discard;
    }
    return pass_tint(first_fade(ground_debug(c, vec3(0.4, 1.0, 0.4)), in.backed), vec3(0.15, 1.0, 0.15), false);
}

// chiacraft (low-end Android, 12-04): the tiles wholly outside the cubes' mask (the engine's
// `lod_open_pipe`, kind 6): `fs_lod` without its discard, which never happens there but costs a
// tiled GPU its hidden-surface removal for the whole draw. Until now only the pack had it, so with
// shaders off every distant tile took `fs_lod`: on a Mali-G57 distant terrain cost ~23 ms of a
// 52 ms world pass whatever its distance, detail or draw count. Far plants, the cutouts with
// clear texels, stay on `fs_lod` (`plants` in `draw_world`); a tile fading between detail levels
// is drawn whole for its moment, as the pack's is.
@fragment
fn fs_lod_open(v: LodOut) -> @location(0) vec4<f32> {
    let in = lod_input(v);
    let du = dpdx(in.uv);
    let dv = dpdy(in.uv);
    return pass_tint(first_fade(ground_debug(lod_face_color(v, in, du, dv, true), vec3(0.4, 1.0, 0.4)), in.backed), vec3(0.15, 1.0, 0.15), false);
}

// A distant face's colour, `fs_lod`'s and `fs_lod_open`'s. A cutout's clear texel (not leaves)
// comes back with alpha 0 for `fs_lod` to leave out, or with `filled` its texture's average
// colour (`fs_lod_open`, which can't leave it out).
// lod_input leaves clip_cube zero. Keep the quad clipping discard out of fs_lod_open,
// including the cutout path. Both paths use the same light and fog as shade.
fn lod_face_color(v: LodOut, in: VOut, du: vec2<f32>, dv: vec2<f32>, filled: bool) -> vec4<f32> {
    let uv = fract(in.uv);
    let nuv = filtered_uv(in.size, uv, du, dv, (v.flags & (LOD_LEAVES | LOD_PLANT)) != 0u);
    // Match cutout_color's mip choice on foliage. A grazing plant
    // otherwise becomes a solid strip as it changes representation.
    var albedo: vec4<f32>;
    if (v.flags & (LOD_LEAVES | LOD_PLANT)) != 0u {
        albedo = sample_cutout(in, nuv, du, dv, true);
    } else {
        albedo = sample(in, nuv, du, dv);
    }
    if (v.flags & LOD_CUTOUT) != 0u {
        if (v.flags & LOD_LEAVES) != 0u {
            // mip_chain_dark already counts holes as black. Match a backed cube
            // leaf instead of multiplying its mip by coverage a second time.
            if mc_leaves_on() {
                if albedo.a <= 0.1 {
                    albedo = backed_hole(in, nuv);
                }
            } else {
                albedo = vec4(albedo.rgb * albedo.a, 1.0);
            }
        } else if albedo.a <= 0.1 {
            if !filled {
                return vec4(0.0);
            }
            albedo = vec4(textureSampleLevel(textures[in.layer], linear_mipped, vec2(0.5), 16.0).rgb, 1.0);
        } else if albedo.a < 0.99 {
            // chiacraft (far-glass-cut, 12-09): a cut-out box's see-through texels (a glass pane's,
            // a window in a partial cell) took this way and skipped `core:far_glass_dark` below, so
            // they drew at their own full light: the cathedral's rose a pale blob in the cold Run 4
            // arm (R4C f126-131, rose box luma 80-83 against 64-69 in the other arms). The same mix.
            let cdir = (v.flags >> LOD_DIR_SHIFT) & FACE_DIR_MASK;
            if (u32(scene.behind.w) & 2048u) != 0u && (v.flags & LOD_TINTED) == 0u && cdir != 2u && cdir != 3u {
                albedo = vec4(albedo.rgb * mix(FAR_GLASS_ROOM, 1.0, albedo.a), 1.0);
            }
        }
        return vec4(shade_solid(in, albedo).rgb, 1.0);
    }
    let cover = smoothstep(0.1, 0.6, albedo.a);
    let tinted = (v.flags & LOD_TINTED) != 0u;
    let alpha = albedo.a;
    albedo = vec4(mix(select(albedo.rgb, vec3(1.0), tinted), albedo.rgb, cover), 1.0);
    // chiacraft (far-glass, 12-09, `core:far_glass_dark`, `scene.behind.w` bit 1024): a far wall of
    // see-through texels (glass, stained glass: untinted, alpha under 1) is opaque, so it drew its
    // own bright texels where the cubes show them over the dim room behind: the cathedral's rose
    // window a bright blob until its cubes came (Ronald, 12-09). Mixed toward that room by the
    // texel's alpha, as the cubes' blend over a dark inside. Walls only: a far ice top stays as it was.
    let dir = (v.flags >> LOD_DIR_SHIFT) & FACE_DIR_MASK;
    if (u32(scene.behind.w) & 1024u) != 0u && !tinted && dir != 2u && dir != 3u && alpha < 0.99 {
        albedo = vec4(albedo.rgb * mix(FAR_GLASS_ROOM, 1.0, alpha), 1.0);
    }
    if (v.flags & COVER_WALL) != 0u {
        let leaf_uv = filtered_uv(f32(v.flags >> COVER_SIZE_SHIFT), uv, du, dv, true);
        let plant = textureSampleGrad(textures[v.pattern & 0xffffu], linear_mipped, leaf_uv, du, dv);
        let leaf = dot(plant.rgb, vec3(0.2126, 0.7152, 0.0722));
        albedo = vec4(albedo.rgb * mix(0.75, 1.25 + 0.35 * leaf, plant.a), 1.0);
    }
    return vec4(shade_solid(in, albedo).rgb, 1.0);
}

// A see-through surface far off (a sea), as a near liquid's top is drawn: its picture's own
// alpha over the ground under it.
@fragment
fn fs_lod_surface(v: LodOut) -> @location(0) vec4<f32> {
    let in = lod_input(v);
    let du = dpdx(in.uv);
    let dv = dpdy(in.uv);
    if !lod_fade_visible(bitcast<f32>(in.backed), in.clip.xy) || lod_quad_cut(v) {
        discard;
    }
    if cubes_have(lod_at(v), v.rel, 1u, in.clip.xy) {
        discard;
    }
    let nuv = nearest_uv(in.size, fract(in.uv), du, dv);
    let albedo = sample(in, nuv, du, dv);
    // chiacraft (farwater-depth, 12-06): a sea whose depth is known (`vs_lod`, flags >> LOD_SEA_SHIFT) over
    // its bed lit as the water above leaves it, a sky level a block, mixed in gamma as near water
    // mixes over the bed it shows (`translucent_color`): before it, one flat blue over a floor lit
    // dry (rvl 12-06, the lakes at poses 15 and 16 a whole band apart from the real chunks).
    let depth = select(0u, (v.flags >> LOD_SEA_SHIFT) & 15u, (v.flags & COVER_WALL) == 0u);
    if water_debugging() && albedo.a < 0.999 {
        return water_debug(in.clip.xy, in.rel, select(vec3(1.0, 0.0, 1.0), vec3(0.0, 1.0, 1.0), depth != 0u));
    }
    if depth != 0u {
        let lit = shade_unfogged(in, vec4(albedo.rgb, 1.0)).rgb;
        let left = vec4(f32(15u - min(depth, 15u)) / 15.0, 0.0, 0.0, 0.0);
        var bed = FAR_BED_ALBEDO * world_lightmap(left);
        var water = pow(mix(bed, to_gamma(lit), albedo.a), vec3(2.2));
        var c = vec4(fogged(water, plain_fog(eye_dist(in), in.rel)), 1.0);
        // chiacraft (far-water-match): over the far ground drawn under it, as near water.
        let behind = far_bed_behind(in.clip.xy, in.rel, true);
        if behind.a > 0.0 {
            let top = to_gamma(fogged(lit, plain_fog(eye_dist(in), in.rel)));
            c = vec4(pow(mix(behind.rgb, top, albedo.a), vec3(2.2)), 1.0);
        }
        return pass_tint(first_fade(through_world_atmosphere(c, in.rel, in.clip.xy), in.backed), vec3(0.1, 1.0, 1.0), false);
    }
    return pass_tint(first_fade(through_world_atmosphere(shade(in, albedo), in.rel, in.clip.xy), in.backed), vec3(0.1, 1.0, 1.0), false);
}

struct FarDraw {
    cube: vec3<i32>,
    step: i32,
    fade: f32,
    // chiacraft (far-slab, 12-07): the tile's first word in `records`, its slot in the slab.
    base: u32,
}

var<immediate> far_draw: FarDraw;

struct FarOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) rel: vec3<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
    @location(2) @interpolate(flat) dir: u32,
    // chiacraft (farwater-depth): a water top's depth over its ground (`terrain.wgsl`), 1..15.
    @location(3) @interpolate(flat) depth: u32,
    // chiacraft (far-water-corners, 12-11, `core:far_water_corners`, `scene.behind.w` bit 4096): a water
    // top's colour at each corner, its corner sample's water where that is wet, interpolated across the
    // cell (`fs_lod_far_water`); otherwise the face's own colour.
    @location(4) wet: vec3<f32>,
}

@vertex
fn vs_lod_far(@builtin(vertex_index) vi: u32) -> FarOut {
    return far_vertex(vi);
}

fn far_vertex(vi: u32) -> FarOut {
    let at = far_draw.base + 8u + (vi / 6u) * 3u;
    let face = records[at];
    let y = records[at + 1u];
    let rgba = records[at + 2u];
    let dir = (face >> 10u) & 7u;
    let tri = array<u32, 6>(0u, 1u, 2u, 0u, 2u, 3u);
    let corner = CORNERS[dir * 4u + tri[vi % 6u]];
    let lo = f32(bitcast<i32>(y << 16u) >> 16u);
    let hi = f32(bitcast<i32>(y) >> 16u);
    // chiacraft (fartops): a ground top sloped through its corners (`far_sloped`, the prelude's).
    var y_here = mix(lo, hi, corner.y);
    if far_sloped(vi / 6u, dir) {
        y_here = far_corner_top(far_draw.base, face, corner);
    }
    let local = vec3(
        (f32(face & 31u) + corner.x) * f32(far_draw.step),
        y_here - 0.125,
        (f32((face >> 5u) & 31u) + corner.z) * f32(far_draw.step)
    );
    let rel = vec3<f32>(far_draw.cube) * 16.0 + local - g.cam_frac.xyz;
    var clip = scene.view_proj * vec4(rel, 1.0);
    clip.z -= abs(clip.z) * 0.00001;
    let color = vec4<f32>((vec4(rgba) >> vec4(0u, 8u, 16u, 24u)) & vec4(255u)) / 255.0;
    let depth = select(0u, u32(clamp(hi - lo, 0.0, 15.0)), dir == 3u);
    // chiacraft (far-water-corners, 12-11): one colour a water cell, the mean of its wet corners, drew
    // a biome border as hard straight steps along the cells (16-64 blocks at 300 m and more: the river's
    // grey-green swamp band, flyFresh2 202 s). Each corner's own water instead, blended across the cell.
    var wet = color.rgb;
    if dir == 3u && vi / 6u >= FAR_TILE_SOLID_MAX && (u32(scene.behind.w) & 4096u) != 0u {
        let w = far_corner_water(far_draw.base, face, corner);
        if (w >> 24u) != 0u {
            wet = vec3<f32>((vec3(w) >> vec3(0u, 8u, 16u)) & vec3(255u)) / 255.0;
        }
    }
    return FarOut(clip, rel, color, dir, depth, wet);
}

fn far_lit(in: FarOut) -> vec4<f32> {
    // chiacraft: lit as `shade_unfogged` lights a block (vanilla's sRGB product, no sun shadow
    // map here) and fogged as `shade` fogs it.
    let sky_light = world_lightmap(vec4(1.0, 0.0, 0.0, 0.0));
    let light = min(vec3(1.0), sky_light + lightning_ground(scene, in.rel, 1.0)) * SHADE[in.dir];
    // Its colour is linear (`TileTerrain::far_description`): in sRGB values times the light.
    let lit = srgb_decode(srgb_encode(in.color.rgb) * light);
    return vec4(fogged(lit, plain_fog(length(in.rel), in.rel)), in.color.a);
}

@fragment
fn fs_lod_far(in: FarOut) -> @location(0) vec4<f32> {
    let p = in.rel + vec3<f32>(g.cam_cube.xyz * 16) + g.cam_frac.xyz - FACE_DIRS[in.dir] * 0.25;
    if !lod_fade_visible(far_draw.fade, in.clip.xy) {
        discard;
    }
    if cubes_have(p, in.rel, 0u, in.clip.xy) && (in.dir == 3u || shown_beside(p + FACE_DIRS[in.dir] * 0.5)) {
        discard;
    }
    return pass_tint(ground_debug(vec4(far_lit(in).rgb, 1.0), vec3(1.0, 0.55, 0.15)), vec3(0.15, 1.0, 0.15), false);
}

@fragment
fn fs_lod_far_water(in_water: FarOut) -> @location(0) vec4<f32> {
    // chiacraft (far-water-corners): its colour as blended across the cell (`far_vertex`'s `wet`).
    var in = in_water;
    in.color = vec4(in_water.wet, in_water.color.a);
    let p = in.rel + vec3<f32>(g.cam_cube.xyz * 16) + g.cam_frac.xyz - vec3(0.0, 0.25, 0.0);
    if !lod_fade_visible(far_draw.fade, in.clip.xy) || cubes_have(p, in.rel, 1u, in.clip.xy) {
        discard;
    }
    if water_debugging() {
        return water_debug(in.clip.xy, in.rel, select(vec3(1.0, 0.5, 0.0), vec3(1.0, 1.0, 0.0), in.depth != 0u));
    }
    if in.depth == 0u {
        return pass_tint(through_world_atmosphere(far_lit(in), in.rel, in.clip.xy), vec3(0.1, 1.0, 1.0), false);
    }
    // chiacraft (farwater-depth, 12-06): over its bed lit as the water above leaves it, mixed in
    // gamma, as `fs_lod_surface` and near water (`translucent_color`): one flat blue before.
    let sky_light = world_lightmap(vec4(1.0, 0.0, 0.0, 0.0));
    let light = min(vec3(1.0), sky_light + lightning_ground(scene, in.rel, 1.0)) * SHADE[in.dir];
    let lit = srgb_decode(srgb_encode(in.color.rgb) * light);
    let left = vec4(f32(15u - min(in.depth, 15u)) / 15.0, 0.0, 0.0, 0.0);
    let bed = FAR_BED_ALBEDO * world_lightmap(left);
    let water = pow(mix(bed, to_gamma(lit), in.color.a), vec3(2.2));
    var c = vec4(fogged(water, plain_fog(length(in.rel), in.rel)), 1.0);
    // chiacraft (far-water-match): over the far ground drawn under it, as near water.
    let behind = far_bed_behind(in.clip.xy, in.rel, false);
    if behind.a > 0.0 {
        let top = to_gamma(fogged(lit, plain_fog(length(in.rel), in.rel)));
        c = vec4(pow(mix(behind.rgb, top, in.color.a), vec3(2.2)), 1.0);
    }
    return pass_tint(through_world_atmosphere(c, in.rel, in.clip.xy), vec3(0.1, 1.0, 1.0), false);
}
