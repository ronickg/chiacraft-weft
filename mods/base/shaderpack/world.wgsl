// chiacraft's blocks and liquids: the engine's world shader with the pack's light. Plants and leaves
// move in the wind, and water shows the sky with a glint of the sun.

var<private> AO: array<f32, 4> = array<f32, 4>(0.45, 0.64, 0.82, 1.0);
// The corner shading as Bliss's (gap table #1, 11-26): vanilla's corner brightness (0.4, 0.6, 0.8,
// 1 for 3, 2, 1, 0 neighbours; ours the table above), o = 1 - that interpolated over the face, then
// (1 - o^2)^5 per pixel (all_solid.vsh:199, composite1.fsh:1183): 1, 0.815, 0.418, 0.107, so inner
// corners and creases go near black in the shade where our linear 0.45 floor left them flat-lit.
fn bliss_corner_ao(table: f32) -> f32 {
    let vanilla = clamp(0.4 + (table - 0.45) * (0.6 / 0.55), 0.4, 1.0);
    let o = 1.0 - vanilla;
    return pow(1.0 - o * o, 5.0);
}
var<private> NORMAL: array<vec3<f32>, 6> = array<vec3<f32>, 6>(
    vec3(-1.0, 0.0, 0.0), vec3(1.0, 0.0, 0.0), vec3(0.0, -1.0, 0.0), vec3(0.0, 1.0, 0.0), vec3(0.0, 0.0, -1.0), vec3(0.0, 0.0, 1.0),
);

// The engine's tint kinds come first, in this order (`content.rs`).
const TINT_GRASS: u32 = 1u;
const TINT_FOLIAGE: u32 = 2u;
const TINT_WATER: u32 = 3u;

struct VOut {
    // Invariant: cutout blocks' shading (`fs_cutout_shade`) draws where the depth equals what their
    // depth pass laid with the same vertex shader, which needs bit-identical positions.
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // Textures (bindless indices) of this frame and the next.
    @location(1) @interpolate(flat) layer: u32,
    // The tint, white under an overlay (which takes it).
    @location(2) color: vec3<f32>,
    @location(3) light: vec4<f32>,
    @location(4) dist: f32,
    @location(5) @interpolate(flat) layer2: u32,
    @location(6) @interpolate(flat) blend: f32,
    // Overlay texture + 1 (0: none) and the tint it takes.
    @location(7) @interpolate(flat) overlay: u32,
    @location(8) tint: vec3<f32>,
    // Glow mask texture (LabPBR emission), all ones: none.
    @location(9) @interpolate(flat) glow: u32,
    // Block shader slot of the texture, 0 none, and the block coordinates for it.
    @location(10) @interpolate(flat) slot: u32,
    @location(11) pos: vec3<f32>,
    @location(12) @interpolate(flat) size: f32,
    // Facing, camera-relative position, the corner shading alone.
    @location(13) normal: vec3<f32>,
    @location(14) rel: vec3<f32>,
    @location(15) ao: f32,
    // x tint kind, y 1 for a moving structure's blocks (not traced), z 1 for plants lit from above.
    @location(16) @interpolate(flat) kind: vec4<u32>,
    // Temporal anti-aliasing (`core:aa`): xy how far this vertex moved on the screen since last
    // frame (`screen_motion`), z 1 where that is its own (swaying), 0 for the camera's.
    @location(17) motion: vec3<f32>,
}

// The world's opaque and cutout surfaces: their color and their motion (`motion_texel`), which the
// engine keeps where the world's pass has a motion image and drops elsewhere.
struct WorldOut {
    @location(0) color: vec4<f32>,
    @location(1) motion: vec4<f32>,
}

fn world_out(in: VOut, c: vec4<f32>) -> WorldOut {
    return WorldOut(c, motion_texel(in.motion, in.clip.z));
}

// Whether this frame writes motion: temporal anti-aliasing on with the motion image (`core:aa` 1),
// with a last frame to come from.
fn taa_moving() -> bool {
    return scene.taa.z > 0.5 && scene.taa_frame.y > 0.5;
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

// `VOut::slot`: the block shader's slot in the low 16 bits, the surface's biome + 1 above them (0:
// not known) for the snow lying by height (`snow_cover`; terrain-wins, 12-02).
const SLOT_BIOME_MASK: u32 = 0xffff0000u;

fn slot_biome(biome: u32) -> u32 {
    return min(biome + 1u, 65535u) << 16u;
}

fn slot_shader(in: VOut) -> u32 {
    return in.slot & 0xffffu;
}

// A biome's snow by height (`vitals::air::SnowProfile::pack`: r the cover at the sea, g where more
// begins to lie and b where it is full, in 4-block steps) as the cover `up` blocks above the sea.
fn profile_cover(c: u32, up: f32) -> f32 {
    let sea = f32((c >> 16u) & 255u) / 255.0;
    let lo = f32((c >> 8u) & 255u) * 4.0;
    let hi = f32(c & 255u) * 4.0;
    if up <= lo || hi <= lo {
        return select(sea, 1.0, up >= hi);
    }
    return sea + (1.0 - sea) * clamp((up - lo) / (hi - lo), 0.0, 1.0);
}

// The snow lying on a surface at `pos` (world) of biome `biome1` - 1: its biome's profile at its
// height (the weather's, `seasons.rs` tells it as the tint kind `TINT_SNOW`), so a far desert is not
// dusted with the player's snow and winter's snow lies lower on far hills. Where the surface doesn't
// say (a near LOD cube, a merged far cell), use only its own loaded column.
// Using the camera's column here repainted an entire distant forest in one
// frame when flying over a different biome.
fn snow_cover(biome1: u32, pos: vec3<f32>) -> f32 {
    var c = 0u;
    var weight = 1.0;
    if biome1 != 0u {
        c = biomes[(biome1 - 1u) * g.extra.z + TINT_SNOW - 1u];
    } else {
        let cam = g.cam_cube.xyz * 16 + vec3<i32>(floor(g.cam_frac.xyz));
        // The tint area is `g.ids.w` chunks wide round the player's chunk, addressed modulo its
        // width: a column a chunk short of its edge is its own, not one that wrapped.
        let at = vec2<i32>(floor(pos.xz));
        let half = (i32(g.ids.w) - 1) / 2 - 1;
        let d = abs((at >> vec2(4u)) - (cam.xz >> vec2(4u)));
        if half > 0 && max(d.x, d.y) <= half {
            c = column_tint(at.x, at.y, TINT_SNOW) & 0xffffffu;
            // Ease unknown faces out before the last safe chunk. Use the
            // continuous camera position so crossing a chunk never steps it.
            let delta = abs(pos.xz - (vec2<f32>(g.cam_cube.xz * 16) + g.cam_frac.xz));
            let edge = f32(half) * 16.0;
            weight = 1.0 - smoothstep(max(0.0, edge - 32.0), edge, max(delta.x, delta.y));
        }
    }
    if c == 0u {
        return 0.0;
    }
    return profile_cover(c, pos.y - SEA_LEVEL) * weight;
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

fn tint_color(tint: u32, biome: u32, x: i32, z: i32) -> vec3<f32> {
    if tint == 0u {
        return vec3(1.0);
    }
    return blended_corner(tint, x, z, unpack_rgb(biomes[biome * g.extra.z + tint - 1u]));
}

// The pack also runs on engines without the per-column water history.
// Keep the original near tint there and never wrap a distant corner into it.
fn tint_history_start() -> u32 {
    let count = g.ids.w * g.ids.w;
    let start = (g.ids.z + count * 256u) * g.extra.z;
    return select(0u, start, count > 0u && start + count * 259u <= arrayLength(&biomes));
}

fn blended_corner(tint: u32, x: i32, z: i32, fallback: vec3<f32>) -> vec3<f32> {
    let history = tint_history_start();
    let t = i32(g.ids.w);
    if t == 0 {
        return fallback;
    }
    var sum = vec3(0.0);
    var n = 0.0;
    for (var k = 0; k < 4; k++) {
        let bx = x - 1 + (k & 1);
        let bz = z - 1 + (k >> 1u);
        let c = column_tint(bx, bz, tint);
        if c == 0u {
            continue;
        }
        var rgb = unpack_rgb(c);
        if history != 0u {
            let tx = ((bx >> 4u) % t + t) % t;
            let tz = ((bz >> 4u) % t + t) % t;
            let owner = history + 259u * u32(tz * t + tx);
            if bitcast<i32>(biomes[owner]) != (bx >> 4u) || bitcast<i32>(biomes[owner + 1u]) != (bz >> 4u) {
                continue;
            }
            if tint == TINT_WATER {
                let age = g.ids.y - biomes[owner + 2u];
                if age < 250u {
                    let old = biomes[owner + 3u + u32((bz & 15) * 16 + (bx & 15))];
                    let previous = select(fallback, unpack_rgb(old), old != 0u);
                    rgb = mix(previous, rgb, smoothstep(0.0, 250.0, f32(age)));
                }
            }
        }
        sum += rgb;
        n += 1.0;
    }
    if n > 0.0 {
        return sum / n;
    }
    return fallback;
}

// Use the same loaded colours on both sides of the dither band. Beyond it
// ease back to the tile's colour before the blended columns run out.
fn handover_tint(kind: u32, block_xz: vec2<i32>, rel: vec3<f32>, tile: vec3<f32>) -> vec3<f32> {
    let end = f32(g.extra.y & 65535u);
    let dist = length(rel.xz);
    if end <= 0.0 || dist >= end + 32.0 || tint_history_start() == 0u {
        return tile;
    }
    let near = blended_corner(kind, block_xz.x, block_xz.y, tile);
    return mix(near, tile, smoothstep(end, end + 32.0, dist));
}

// Variety A2 (Ronald, 12-03: "different tree colors"): a wood in stands a little warmer or cooler,
// as real woods are patchy, from a smooth noise of the world position some `STAND_SIZE` blocks across,
// so neighbouring trees share it. Near leaves (`stand_leaf`), far tiles' leaves (`vs_lod`) and the far
// trees (`fs_forest`) all take it from where they stand, so a tree keeps its colour from near to far.
// `STAND_HUE` how far: warm adds red and takes blue, cool the other way (some 9% at the full).
const STAND_SIZE: f32 = 18.0;
const STAND_HUE: f32 = 0.09;

fn stand_value(xz: vec2<f32>) -> f32 {
    let p = xz / STAND_SIZE;
    let i = vec2<i32>(floor(p));
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash3(vec3(i.x, 91, i.y));
    let b = hash3(vec3(i.x + 1, 91, i.y));
    let c = hash3(vec3(i.x, 91, i.y + 1));
    let d = hash3(vec3(i.x + 1, 91, i.y + 1));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y) * 2.0 - 1.0;
}

// The stand's tint at `xz` (world), a gamma-space factor on a leaf's tint.
fn stand_hue(xz: vec2<f32>) -> vec3<f32> {
    let n = stand_value(xz);
    let warm = vec3(1.0) + STAND_HUE * vec3(1.0, 0.4, -1.4);
    let cool = vec3(1.0) + STAND_HUE * vec3(-1.2, -0.5, 0.5);
    return mix(vec3(1.0), select(cool, warm, n > 0.0), clamp(abs(n) * 1.6, 0.0, 1.0));
}

// A cutout cube's fragment with its stand's colour on a leaf (`LEAF_CUBE`: a tinted cutout cube
// that is not grass).
fn stand_leaf(in: VOut) -> VOut {
    var o = in;
    if in.kind.z == 0u && in.kind.x != 0u && in.kind.x != TINT_GRASS && in.overlay == 0u {
        let h = stand_hue(in.pos.xz);
        o.tint = in.tint * h;
        o.color = in.color * pow(h, vec3(2.2));
    }
    return o;
}

struct Frame {
    a: u32,
    b: u32,
    blend: f32,
    size: f32,
}

fn texture_frame(name: u32) -> Frame {
    // Four words a texture (Weft 26.11.2): base, frames, size; a size of 0 would make every
    // derivative NaN, and the sampler the smallest mip.
    let base = tex_info[name * 4u];
    let info = tex_info[name * 4u + 1u];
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
// in its own coordinates (a leaning body, a falling tree; upright for the rest). Its faces'
// normals turn with it (`body_normal`).
fn finish(local: vec3<f32>, origin: vec4<i32>) -> vec4<f32> {
    var at = vec3<f32>(origin.xyz) * 16.0 + local;
    let k = origin.w;
    if k != 0 {
        let pivot = offsets[k * 3 + 2].xyz;
        at = quat_turn(offsets[k * 3 + 1], at - pivot) + pivot;
    }
    let pos = at - g.cam_frac.xyz + offsets[k * 3].xyz;
    return vec4(pos, 1.0);
}

// Where `finish` put this vertex last frame, camera relative as now (temporal anti-aliasing's
// motion): a moving structure's place and turn then, after the table's three vec4 a structure
// (`offsets[2].w` structures, then two vec4 each: offset, rotation). The world's own cubes stay.
fn finish_prev(local: vec3<f32>, origin: vec4<i32>) -> vec3<f32> {
    let k = origin.w;
    var at = vec3<f32>(origin.xyz) * 16.0 + local;
    if k == 0 {
        return at - g.cam_frac.xyz;
    }
    let base = (i32(offsets[2].w) + 1) * 3;
    let pivot = offsets[k * 3 + 2].xyz;
    at = quat_turn(offsets[base + k * 2 + 1], at - pivot) + pivot;
    return at - g.cam_frac.xyz + offsets[base + k * 2].xyz;
}

fn body_normal(n: vec3<f32>, k: i32) -> vec3<f32> {
    if k == 0 {
        return n;
    }
    return quat_turn(offsets[k * 3 + 1], n);
}

// ---- wind ----

// How far the wind moves what stands at `p` (world blocks) now; a function of the place alone, so
// leaves sharing a corner move together and show no cracks.
// How far the wind moves what sways at `p`: a lean the way it blows, stronger in its gusts, and a
// flutter that quickens with it. Calm air keeps a little life in the leaves.
fn wind(p_world: vec3<f32>) -> vec3<f32> {
    return wind_at(p_world, scene.params.w);
}

// `wind` at the shaders' clock `t` (`scene.taa.w`: last frame's, for the motion image).
fn wind_at(p_world: vec3<f32>, t: f32) -> vec3<f32> {
    // Far from spawn the sines would get huge arguments and lose their place (foliage jumps on
    // fast-math backends): positions are taken within 4096 blocks, a seam once every 4096.
    let p = vec3(p_world.x - floor(p_world.x / 4096.0) * 4096.0, p_world.y, p_world.z - floor(p_world.z / 4096.0) * 4096.0);
    let wind = wind_now();
    // Approximate the previous frame's flow for TAA. A small lag lets
    // the canopy follow the rain front rather than lead it.
    let dt = clamp(scene.params.w - t, 0.0, 0.1);
    let flow = scene.weather_flow.xy - (dt + 0.18) * wind;
    let air = weather_gust(p_world.xz, flow, wind);
    let s = min(length(air) / 9.0, 1.6);
    // Never scale elapsed time by instantaneous speed. A speed change
    // after a long session used to skip entire cycles of leaf motion.
    let q = t + dot(flow, vec2(0.062, 0.048));
    let a = sin(q * 1.7 + p.x * 0.63 + p.z * 0.41 + p.y * 0.2) * 0.6 + sin(q * 2.9 + p.x * 1.21 - p.z * 0.83) * 0.25;
    let b = sin(q * 1.3 + p.z * 0.71 - p.x * 0.37) * 0.5 + sin(q * 3.4 + p.z * 1.4 + p.x * 0.6) * 0.2;
    // Rain beats on the leaves and grass: they flutter more while it falls (Photon's 0.25 + 0.66 rain,
    // here on top of the wind's own; Research round 15).
    let beaten = 1.0 + 0.9 * local_rain();
    let flutter = vec3(a, 0.0, b) * (0.35 + 0.65 * s) * beaten;
    let lean = vec3(air.x, 0.0, air.y) * (1.3 / max(9.0, length(air) / 1.6));
    return flutter + lean;
}

// How far a plant's top at camera-relative `rel` (world `world`) is pushed aside by the player
// walking through it (the Recrafted study, item 7): away from the feet (the eye less 1.6) within
// about a block, flattened within half of one, out and down; only plants about the feet, so flying
// over a field parts nothing. (They spring back at once: a slow return needs a trail of where the
// player was, which the engine doesn't send.)
fn parted(rel: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    let base = rel + floor(world) + vec3(0.5, 0.0, 0.5) - world + vec3(0.0, 1.6, 0.0);
    let d = length(base.xz);
    let near = (1.0 - smoothstep(0.45, 1.1, d)) * (1.0 - smoothstep(1.2, 2.0, abs(base.y)));
    if near <= 0.0 {
        return vec3(0.0);
    }
    let away = select(vec2(1.0, 0.0), base.xz / max(d, 1e-4), d > 0.05);
    return vec3(away.x * 0.42, -0.3, away.y * 0.42) * near;
}

// chiacraft (`core:mc_leaves`, Ronald 12-04 "near only"): how far from the eye, in blocks, the
// faces between leaves of the same block are drawn as Minecraft's fancy leaves (`FACE_SAME_LEAF`);
// past it they are left out and the faces behind fill their holes as with the switch off. A face
// goes whole by its block's centre.
const MC_LEAVES_NEAR: f32 = 48.0;

fn mc_leaves_drawn() -> bool {
    return (g.extra.w & (1u << 23u)) != 0u;
}

// The depth pass and its Equal draw must use identical clip arithmetic,
// including leaf sway, the AO diagonal and moving structures.
@vertex
fn vs_face(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VOut {
    return face_vertex(vi, ii, false, false);
}

@vertex
fn vs_face_depth(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> @builtin(position) @invariant vec4<f32> {
    return face_vertex(vi, ii, true, true).clip;
}

@vertex
fn vs_face_coverage(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VOut {
    return face_vertex(vi, ii, true, false);
}

fn face_vertex(vi: u32, ii: u32, depth: bool, position_only: bool) -> VOut {
    let f = vi / 4u;
    let w0 = records[f * 4u];
    let w1 = records[f * 4u + 1u];
    let a = face_ao(w0);
    let flip = a.x + a.z < a.y + a.w;
    var c = vi % 4u;
    if flip {
        c = (c + 1u) % 4u;
    }
    let dir = face_dir(w0);
    let local = face_pos(w0) + CORNERS[dir * 4u + c];
    var pos = finish(local, origins[ii]);
    // chiacraft (`core:mc_leaves`, Ronald 12-04 "near only"): a face into the same leaf block past
    // `MC_LEAVES_NEAR` is left out; the faces behind fill their holes there (`backed_hole`).
    let near_leaf = length(finish(face_pos(w0) + vec3(0.5), origins[ii]).xyz) < MC_LEAVES_NEAR;
    if (w0 & FACE_SAME_LEAF) != 0u && !near_leaf {
        var gone: VOut;
        gone.clip = vec4(0.0, 0.0, -1.0, 1.0);
        return gone;
    }
    let o = origins[ii] + g.cam_cube;
    let world = vec3<f32>(o.xyz * 16) + local;
    let tint_kind = (w0 >> FACE_TINT_SHIFT) & TINT_MASK;
    // Leaves sway a little.
    var out: VOut;
    if tint_kind == TINT_FOLIAGE && origins[ii].w == 0 {
        let rest = pos.xyz;
        pos = vec4(rest + wind(world) * 0.035, 1.0);
        out.clip = scene.view_proj * pos;
        if !depth && taa_moving() {
            let was = rest + wind_at(world, scene.taa.w) * 0.035;
            out.motion = vec3(screen_motion(out.clip, scene.taa_prev * vec4(was, 1.0), scene.taa.xy), 1.0);
        }
    }
    // The near shadow pass bends its map toward the player (`core:shadow_warp`, Bliss's).
    out.clip = shadow_warp(scene.view_proj * pos, scene.shadow.z);
    if position_only {
        return out;
    }
    // A moving structure's blocks (a boat, a falling tree): where they were last frame.
    if !depth && origins[ii].w != 0 && taa_moving() {
        out.motion = vec3(screen_motion(out.clip, scene.taa_prev * vec4(finish_prev(local, origins[ii]), 1.0), scene.taa.xy), 1.0);
    }
    out.dist = length(pos.xyz);
    out.rel = pos.xyz;
    // A face's texture turned in quarters (Weft 26.11.2's block faces with a rotation).
    out.uv = UVS[(c + ((w0 >> FACE_TURN_SHIFT) & FACE_TURN_MASK)) % 4u];
    let tex_id = w1 & FACE_TEX_MASK;
    let fr = texture_frame(tex_id);
    out.size = fr.size;
    out.layer = fr.a;
    out.layer2 = fr.b;
    out.blend = fr.blend;
    out.slot = shader_of(tex_id) | slot_biome(w1 >> FACE_BIOME_SHIFT);
    out.pos = world;
    // A structure's blocks: where they are in the world (its own coordinates, turned and moved).
    if origins[ii].w != 0 {
        out.pos = pos.xyz + vec3<f32>(g.cam_cube.xyz * 16) + g.cam_frac.xyz;
    }
    // w: 2 on a see-through face with the same block behind it (`FACE_BACKED`), its holes filled
    // (distant terrain's crown flag is 1).
    out.kind = vec4(tint_kind, select(0u, 1u, origins[ii].w != 0), 0u, select(0u, 2u, (w0 & FACE_BACKED) != 0u && !(mc_leaves_drawn() && near_leaf)));
    // Overlay tint can affect alpha through a custom block shader only.
    if depth && slot_shader(out) == 0u {
        return out;
    }
    let w2 = records[f * 4u + 2u];
    let w3 = records[f * 4u + 3u];
    out.glow = glow_of(fr.a);
    out.light = on_body(corner_light(w2, w3, c), origins[ii].w);
    out.normal = body_normal(NORMAL[dir], origins[ii].w);
    out.ao = AO[a[c]];
    var tint = vec3(1.0);
    if tint_kind != 0u {
        tint = tint_color(tint_kind, w1 >> FACE_BIOME_SHIFT, o.x * 16 + i32(local.x), o.z * 16 + i32(local.z));
    }
    out.tint = tint;
    let ov = frames[g.extra.x + tex_id];
    if ov != 0u {
        out.overlay = texture_frame(ov - 1u).a + 1u;
        out.color = vec3(1.0);
    } else {
        out.overlay = 0u;
        // The tint is a gamma-space color; the pack lights in linear light.
        out.color = pow(tint, vec3(2.2)) * select(vec3(1.0), foliage_test(), tint_kind == TINT_GRASS || tint_kind == TINT_FOLIAGE);
    }
    return out;
}

// How much of a crossed plant whose foot (its block's centre) is at camera-relative `foot` stands:
// 1 to four fifths of `grass_reach`, 0 at it (`base:look_grass_reach`, as far as the cubes reach or
// nearer; Bliss draws Minecraft's grass to its 16 chunks, r25). 1 everywhere with the knob at 0, the
// old look, which thins them in the fragments instead (`cutout_thinned`).
fn plant_stand(foot: vec3<f32>) -> f32 {
    let r = grass_reach();
    if r <= 0.0 {
        return 1.0;
    }
    return 1.0 - smoothstep(r * 0.8, r, length(foot.xz));
}

fn grass_reach() -> f32 {
    let knob = fantasy_opt(OPT_GRASS_REACH);
    if knob <= 0.0 {
        return 0.0;
    }
    let view = fantasy_opt(OPT_VIEW) * 16.0;
    return select(knob, min(knob, view), view > 0.0);
}

@vertex
fn vs_quad(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VOut {
    let q = vi / 4u;
    let c = vi % 4u;
    let base = q * 8u;
    let p0 = quad_pos(records[base]);
    let p1 = quad_pos(records[base + 1u]);
    let p2 = quad_pos(records[base + 2u]);
    let p3 = quad_pos(records[base + 3u]);
    let local = quad_pos(records[base + c]);
    let w4 = records[base + 4u];
    let uvw = records[base + 5u];
    let uv = quad_uv_fine(uvw, records[base], records[base + 1u], records[base + 2u], records[base + 3u]);
    var uvs = array<vec2<f32>, 4>(vec2(uv.x, uv.w), vec2(uv.z, uv.w), vec2(uv.z, uv.y), vec2(uv.x, uv.y));
    // A quad squashed to nothing has no normal: up then, never NaN.
    let n = normalize(cross(p1 - p0, p2 - p1) + vec3(0.0, 1e-6, 0.0));
    let flat_ = ((uvw >> QUAD_TINT_SHIFT) & QUAD_FLAT) != 0u;
    let tint_kind = (uvw >> QUAD_TINT_SHIFT) & TINT_MASK;
    var pos = finish(local, origins[ii]);
    let o = origins[ii] + g.cam_cube;
    let world = vec3<f32>(o.xyz * 16) + local;
    var out: VOut;
    var gone = false;
    // Grass and flowers bend at the top and stay rooted.
    if (tint_kind == TINT_GRASS || tint_kind == TINT_FOLIAGE || flat_) && tint_kind != TINT_WATER && origins[ii].w == 0 {
        let lo = min(min(p0.y, p1.y), min(p2.y, p3.y));
        let hi = max(max(p0.y, p1.y), max(p2.y, p3.y));
        // The upper half of a double plant (`QUAD_STACKED`) moves whole, as the top of the half
        // below it does: wind and parting taken at its foot, where that top is. Bent from its own
        // foot, the halves came apart at the seam (tall grass, 12-02).
        let stacked = flat_ && ((uvw >> QUAD_TINT_SHIFT) & QUAD_STACKED) != 0u;
        let up = select(clamp((local.y - lo) / max(hi - lo, 0.001), 0.0, 1.0) * step(0.2, hi - lo), 1.0, stacked);
        let down = vec3(0.0, select(0.0, local.y - lo, stacked), 0.0);
        let at = world - down;
        var rest = pos.xyz;
        // Crossed plants stand as far as `grass_reach` and sink whole into the ground over its last
        // fifth, the upper half of a double plant with the lower: no line where they stop, and no
        // thinned smear (the old far look 1's dither, which the history blurred into pale ghosts).
        // The shadow passes run this too, so the shadows go with them.
        if flat_ {
            let foot = rest.y - (local.y - lo) - select(0.0, 1.0, stacked);
            let s = plant_stand(rest - (world - (floor(at) + vec3(0.5, 0.0, 0.5))));
            rest.y = foot + (rest.y - foot) * s;
            gone = s <= 0.0;
        }
        let part = parted(rest - down, at) * up;
        pos = vec4(rest + wind(floor(at) + vec3(0.5)) * 0.11 * up + part, 1.0);
        out.clip = scene.view_proj * pos;
        // (The parting follows the player, who moved too; taken as it is now.)
        if taa_moving() && up > 0.0 {
            let was = rest + wind_at(floor(at) + vec3(0.5), scene.taa.w) * 0.11 * up + part;
            out.motion = vec3(screen_motion(out.clip, scene.taa_prev * vec4(was, 1.0), scene.taa.xy), 1.0);
        }
    }
    // The near shadow pass bends its map toward the player (`core:shadow_warp`, Bliss's).
    out.clip = shadow_warp(scene.view_proj * pos, scene.shadow.z);
    if origins[ii].w != 0 && taa_moving() {
        out.motion = vec3(screen_motion(out.clip, scene.taa_prev * vec4(finish_prev(local, origins[ii]), 1.0), scene.taa.xy), 1.0);
    }
    // Sunk away: every corner at one point outside the view, nothing drawn.
    if gone {
        out.clip = vec4(2.0, 2.0, 2.0, 1.0);
    }
    out.dist = length(pos.xyz);
    out.rel = pos.xyz;
    out.uv = uvs[c];
    let tex_id = w4 & FACE_TEX_MASK;
    let fr = texture_frame(tex_id);
    out.size = fr.size;
    out.layer = fr.a;
    out.layer2 = fr.b;
    out.blend = fr.blend;
    out.glow = glow_of(fr.a);
    out.light = on_body(corner_light(records[base + 6u], records[base + 7u], c), origins[ii].w);
    out.slot = shader_of(tex_id) | slot_biome(w4 >> FACE_BIOME_SHIFT);
    out.pos = world;
    // A structure's blocks: where they are in the world (its own coordinates, turned and moved).
    if origins[ii].w != 0 {
        out.pos = pos.xyz + vec3<f32>(g.cam_cube.xyz * 16) + g.cam_frac.xyz;
    }
    // Crossed plants are lit as if they faced up, like the ground they grow from.
    out.normal = body_normal(select(n, vec3(0.0, 1.0, 0.0), flat_), origins[ii].w);
    out.ao = 1.0;
    out.kind = vec4(tint_kind, select(0u, 1u, origins[ii].w != 0), select(0u, 1u, flat_), 0u);
    var tint = vec3(1.0);
    if tint_kind != 0u {
        tint = tint_color(tint_kind, w4 >> FACE_BIOME_SHIFT, o.x * 16 + i32(round(local.x)), o.z * 16 + i32(round(local.z)));
    }
    out.tint = tint;
    let ov = frames[g.extra.x + tex_id];
    if ov != 0u {
        out.overlay = texture_frame(ov - 1u).a + 1u;
        out.color = vec3(1.0);
    } else {
        out.overlay = 0u;
        // The tint is a gamma-space color; the pack lights in linear light.
        out.color = pow(tint, vec3(2.2)) * select(vec3(1.0), foliage_test(), tint_kind == TINT_GRASS || tint_kind == TINT_FOLIAGE);
    }
    return out;
}

// ---- sun shadows ----

// Where the sun reaches: the engine's shadow map near the camera (trees, hills and houses cast
// shadows that move with the sun), the sky light alone beyond it, and never deep under cover. This
// file must not name the engine's block lookup: its name anywhere in it makes the engine upload
// the blocks around the camera every frame.
const PLANT_SHADOW_LIFT: f32 = 0.7;
// Traced shadows: the radius of the sun's (and moon's) disc the rays aim into (radians), with
// temporal anti-aliasing on (`rt_sun_soft`): soft edges that widen with the distance to what casts
// them. The real sun's is 0.0047; 0.012 as made, as shader packs' suns, reads as softer light
// (`base:look_sun_cone`, `sun_cone`).

// Traced shadows reach this far from the eye (blocks); the far shadow map (the terrain alone while
// tracing) takes over past it, over the last fifth. At view 32 the far land is most of the frame,
// and its long rays through thousands of distant tiles cost the most (Planner's sweep, 11-06: +4 ms
// On, +11 ms Ultra at 1080p).
const RT_REACH: f32 = 256.0;

// Past the shadows' reach (`OPT_SHADOW_REACH`, Bliss's shadow distance in the Bliss match): open
// to the sky (sky light 14 or more, as under one layer of leaves) in full sun, under cover none,
// faded in over the reach's last fifth, as Bliss's map fades into its lightmap mask. No map or ray
// is asked out there.
fn sky_sun_mask(in: VOut) -> f32 {
    return sky_sun_mask_cs(in, cloud_shadow(in.rel));
}
// (chiacraft, mac-shader-compile) With the clouds' shadow at `in.rel` already worked out (`cs`): the
// sun-shadow chain asks it once, not once per branch. Metal's compiler inlines every call, and each
// call of `cloud_shadow` here had been a copy of the whole cloud noise in the world shader (57 of
// them in fs_opaque), with LLVM's loop pass then minutes on it at a cold start.
fn sky_sun_mask_cs(in: VOut, cs: f32) -> f32 {
    // Where the land is lit from the physical sky, Bliss's fallback past its map: clamp((L - 0.8) x
    // 25) on its offset lightmap (composite1.fsh, method only).
    if land_from_sky() {
        let l = min(max(in.light.x - 0.05, 0.0) * 1.06, 1.0);
        return clamp((l - 0.8) * 25.0, 0.0, 1.0) * cs;
    }
    return smoothstep(0.86, 0.94, in.light.x) * cs;
}

// The pixel's sun shadow, once: `surface_light` and `mat_shine` both ask it for the same normal,
// and traced it is a soft shadow's rays each time (the same rays: the same pixel, frame and normal).
var<private> SHADOW_MEMO: vec4<f32> = vec4(0.0, 0.0, 0.0, -1.0);

// Path traced (`scene.rt.x` 2): an opaque block face (`PT_CAND`) the path tracer will light again
// (`pt_takes`) has its traced shadow and reflection thrown away, so they aren't traced here: the
// sky's mask and the blurred guess stand in (Planner, 11-25: path tracing at 60 on an RTX 3060,
// optimised, not downgraded). Leaves and plants keep theirs.
var<private> PT_CAND: bool = false;
// -1 not asked yet, 0 the world's pixel stays, 1 the path tracer takes it.
var<private> PT_TAKES: i32 = -1;
const PT_REACH_WORLD: f32 = 384.0;

// Whether the path tracer takes this pixel: its own test (`cs_trace`) is one ray from the eye that
// must meet terrain at this depth with nothing clear (water, glass) before it, within its reach.
// Where it fails (a floor seen through a pane or the pool's water) the world's pixel stays, with
// its rays: skipped there, those floors lost their shade (w18, the hall's pool). This face is
// opaque and the nearest the world drew, so only something see-through on the way can fail it:
// the ray asks for those alone (`rt_seen_through`), out past the face as far as the path tracer's
// test reaches (w19: the whole `rt_hit` cost the world's pass 2.8 ms). Asked only where a ray
// would be traced, once a pixel.
fn pt_takes(in: VOut) -> bool {
    if !PT_CAND {
        return false;
    }
    if PT_TAKES < 0 {
        let d = length(in.rel);
        PT_TAKES = 0;
        if d > 1e-3 && d <= PT_REACH_WORLD {
            // From the near plane, as `cs_trace`'s own test (a face through the eye is clipped).
            RT_GLASS_CLEAR = glass_remix();
            RT_ALPHA_EXACT = rt_alpha_exact();
            // (As `cs_trace` under `base:look_pt_cutout_drawn`: cutouts pass, the world drew them.)
            RT_CUTOUT_AT = select(0.0, d, cutout_drawn());
            if !rt_seen_through(in.rel / d * 0.05, in.rel / d, d * 1.02 + 0.15, 3u) {
                PT_TAKES = 1;
            }
            RT_CUTOUT_AT = 0.0;
        }
    }
    return PT_TAKES == 1;
}

fn sun_shadow(in: VOut, n: vec3<f32>) -> f32 {
    // Times the texture's own relief's shadow (parallax, `POM_SUN`; 1 without).
    if SHADOW_MEMO.w >= 0.0 && all(SHADOW_MEMO.xyz == n) {
        return SHADOW_MEMO.w * POM_SUN;
    }
    let s = sun_shadow_once(in, n);
    SHADOW_MEMO = vec4(n, s);
    return s * POM_SUN;
}

// (chiacraft) How near `pos`, on a face turned `n`, is to the foot of a block standing on that face
// beside it (a wall on a floor, a trunk on the ground): 1 within a twentieth of a block of it, 0 from
// three tenths out or with none. The sun's map softens its shadow there (`shadow_sliver_soft`): dev's
// seam fix, on both maps. (The flat map's exact fix of 11-28, wall_foot_fix, is gone: its 16 block
// lookups beside the ray queries made NVIDIA's compiler crash the traced world shader, d126-d132.)
fn wall_foot(pos: vec3<f32>, n: vec3<f32>) -> f32 {
    let a = abs(n);
    if max(a.x, max(a.y, a.z)) < 0.99 {
        return 0.0;
    }
    let c = vec3<i32>(floor(pos + n * 0.01));
    let f = pos - floor(pos + n * 0.01);
    var u = vec3<i32>(1, 0, 0);
    var v = vec3<i32>(0, 0, 1);
    var fu = f.x;
    var fv = f.z;
    if a.x > 0.5 {
        u = vec3(0, 1, 0);
        fu = f.y;
    } else if a.z > 0.5 {
        v = vec3(0, 1, 0);
        fv = f.y;
    }
    // Only the nearer neighbour on each axis can affect the 0.3-block ramp.
    let du = min(fu, 1.0 - fu);
    let dv = min(fv, 1.0 - fv);
    var d = 0.3;
    if du < d && solid_at(c + select(-u, u, fu > 0.5)) {
        d = du;
    }
    if dv < d && solid_at(c + select(-v, v, fv > 0.5)) {
        d = dv;
    }
    return 1.0 - smoothstep(0.05, 0.3, d);
}

// (chiacraft, mac-shader-compile) `sun_shadow` again for the same normal, after `surface_light` has
// asked it in `shade_soft_lit` (`mat_shine`, `rain_sun`): the memo's value, as `sun_shadow` returns it
// there. Metal's and NVIDIA's compilers inline every call, and each `sun_shadow` was a whole copy of
// the shadow chain though only the memo's branch could run.
fn sun_shadow_again() -> f32 {
    return SHADOW_MEMO.w * POM_SUN;
}

fn sun_shadow_once(in: VOut, n: vec3<f32>) -> f32 {
    let s = sun_shadow_mapped_or_mask(in, n);
    // Bliss's contact shadows toward the sun on top, the darker of the two (its min()), also past
    // the map's reach and on the far land (`screen_contact`; `base:look_contact_sun`).
    if s > 0.0 && land_from_sky() && fantasy_opt(OPT_CONTACT_SUN) > 0.5 {
        return min(s, screen_contact(in.rel, in.clip.xy));
    }
    return s;
}

// chiacraft (lod-ab, 11-28): past the shadows' reach, the far map where it holds the distant trees
// (`scene.shadow_far.z` 2, `core:shadow_far_trees`): the floor between far trees in their shade, as
// the near trees' floor is in the near map's. 1 without it (Bliss's mask alone).
// (shadow-mid, 12-03) Within the mid cascade's reach (`core:shadow_mid`, `scene.shadow_mid`: 400
// blocks, texels of 0.39 blocks at 2048 to the far map's block) its shade instead, handing over to
// the far map's at its edge: the far map's block-wide texels drew the floor's sun flecks as soft
// streaks there (hv1202 r16). Its cheap filter, as the far map's: four texels.
fn far_trees_shadow(in: VOut, n: vec3<f32>) -> f32 {
    var mid = vec2(1.0, 0.0);
    if scene.shadow_mid.z > 0.5 {
        var coverage = 1.0;
        // The middle map contains only loaded cubes. Near the streaming
        // edge its empty texels can light a whole beach until the next
        // column arrives. Hand off to the map with distant casters before
        // the cube boundary, including when the handover ring contracts.
        let edge = f32(g.extra.y & 65535u);
        if edge > 0.0 && scene.shadow_far.z >= 1.5 {
            let band = max(32.0, f32(g.extra.y >> 16u));
            coverage = 1.0 - smoothstep(max(0.0, edge - band), edge, length(in.rel.xz));
        }
        if coverage > 0.0 {
            let mid_reach = max(scene.shadow_mid.w * scene.shadow_mid.y * 0.5, 1.0);
            mid = shadow_in(scene.shadow_mid_view_proj, scene.shadow_mid, mid_reach, mid_reach * 3.0, in.rel, n, true);
            mid.y *= coverage;
        }
        if mid.y >= 0.999 {
            return mid.x;
        }
    }
    var far = 1.0;
    if scene.shadow_far.z >= 1.5 {
        let far_reach = max(scene.shadow_far.w * scene.shadow_far.y * 0.5, 1.0);
        let f = shadow_in(scene.shadow_far_view_proj, scene.shadow_far, far_reach, far_reach * 3.0, in.rel, n, true);
        far = mix(1.0, f.x, f.y);
    }
    return mix(far, mid.x, mid.y);
}

// (Each of the near and the far shade is asked at one place, the clouds' shadow once: see
// `sky_sun_mask_cs`. The same values as asking them in each branch.)
// The clouds' shadow at this pixel's `in.rel` as the chain last asked it, for the debug views after
// `surface_light` (7, 19) without a copy of their own.
var<private> CLOUD_PX: f32 = 1.0;
fn sun_shadow_mapped_or_mask(in: VOut, n: vec3<f32>) -> f32 {
    let cs = cloud_shadow(in.rel);
    CLOUD_PX = cs;
    let reach = fantasy_opt(OPT_SHADOW_REACH);
    var past = 0.0;
    if reach > 0.0 {
        past = smoothstep(reach * 0.8, reach + 16.0, in.dist);
    }
    var near = 0.0;
    if past < 1.0 {
        near = sun_shadow_near(in, n, cs);
    }
    var far = 0.0;
    if past > 0.0 {
        let mask = sky_sun_mask_cs(in, cs);
        if mask != 0.0 {
            far = mask * far_trees_shadow(in, n);
        }
    }
    if past >= 1.0 {
        return far;
    }
    if past > 0.0 {
        return mix(near, far, past);
    }
    return near;
}

fn sun_shadow_near(in: VOut, n: vec3<f32>, cs: f32) -> f32 {
    // Traced (`core:rt_shadows`, a GPU with ray queries): one ray toward the light through the
    // cubes and the distant terrain, by the leaves' holes, so no texels and no acne; still never
    // deep under cover. Its colour through stained glass is kept for later (`rt_sun`'s rgb); here
    // its brightness.
    // (The map is asked at one place below, for both its own way and the trace's fade into it.)
    let traces = !(scene.rt.x < 0.5 || in.dist >= RT_REACH);
    var traced = 0.0;
    var fade = 1.0;
    if traces {
        // A solid face turned from the light is in its own shade (leaves and plants let it through).
        if dot(n, light_dir()) <= 0.0 && in.kind.z == 0u && in.kind.x != TINT_FOLIAGE {
            return 0.0;
        }
        let c = min(canopy(), 1.0);
        // (Where the land is lit from the physical sky, no sky-light gate: Bliss's sun is its shadow's
        // alone, lighting cave mouths and overhangs the map or the ray reaches.)
        let cover = select(smoothstep(mix(0.3, 0.15, c), mix(0.8, 0.5, c), in.light.x), 1.0, land_from_sky());
        // Deep under cover (a cave, a room): no sun to trace.
        if cover <= 0.0 {
            return 0.0;
        }
        if pt_takes(in) {
            return cover;
        }
        RT_GLASS_CLEAR = glass_remix();
        RT_ALPHA_EXACT = rt_alpha_exact();
        let t = rt_sun_soft(in.rel, n, light_dir(), in.kind.z != 0u, sun_cone(), in.clip.xy, scene.rt.z > 0.5);
        traced = min(dot(t, vec3(1.0 / 3.0)), cover) * models_shadow(in.rel, n) * cs;
        fade = smoothstep(RT_REACH * 0.8, RT_REACH, in.dist);
        if fade <= 0.0 {
            return traced;
        }
    }
    let mapped = sun_shadow_mapped(in, n, cs);
    if !traces {
        return mapped;
    }
    return mix(traced, mapped, fade);
}

// Debug view 7's: the sun map's coverage, the clouds' shadow, the map's own shadow (`sun_shadow_mapped`).
var<private> SHADOW_DEBUG: vec3<f32> = vec3(0.0);
fn sun_shadow_mapped(in: VOut, n: vec3<f32>, cs: f32) -> f32 {
    let sky = smoothstep(0.75, 1.0, in.light.x);
    // A plant's blade asks the map from most of a block toward the sun: the blades round it, as
    // thin as a few of the map's texels, shaded each other in fine crossing stripes, pale and
    // banded tall grass up close at 3456 px (Ronald's Mac, 11-06; gone with shadows off). Trees,
    // walls and the player still shade it; the ground under it keeps the grass's shade.
    let lift = select(0.0, PLANT_SHADOW_LIFT, in.kind.z != 0u);
    var at = in.rel + light_dir() * lift;
    var at_n = n;
    // Bliss's leak guard (its shadow fix in Shadows.glsl, method only; gap table #13, 11-26): where
    // the sky light is under 0.1 (under a roof, in a cave mouth), the map is asked at the point pulled
    // toward its block's middle, 0.25 - 0.5 fract(pos + a quarter of its normal offset), with no
    // normal offset of its own, so a floor by a wall can't read the sunlit side through it.
    if land_from_sky() && in.light.x < 0.1 {
        let reach = max(min(in.dist / 80.0, 1.0), 0.05);
        at = in.rel + (0.25 - 0.5 * fract(in.pos + n * reach * 0.25));
        at_n = vec3(0.0);
    }
    SHADOW_SLIVER = wall_foot(in.pos, n);
    let mapped = shadow_at(at, at_n);
    // Under a forest's canopy the map's gaps let the sun through where the leaves cut the sky light
    // (`light_on`'s sunflecks).
    let c = min(canopy(), 1.0);
    // Where the land is lit from the physical sky, Bliss's: the map's own, its lightmap fallback
    // where the map isn't, with no sky-light gate (its cave walls took 3 % of the sun under ours).
    if land_from_sky() {
        let l = min(max(in.light.x - 0.05, 0.0) * 1.06, 1.0);
        SHADOW_DEBUG = vec3(mapped.y, cs, mapped.x);
        return mix(clamp((l - 0.8) * 25.0, 0.0, 1.0), mapped.x, mapped.y) * cs;
    }
    return mix(sky, min(mapped.x, smoothstep(mix(0.3, 0.15, c), mix(0.8, 0.5, c), in.light.x)), mapped.y) * cs;
}

// The shadow pass (`sun_shadows`): only depth, without the see-through texels of leaves and
// plants, so they cast dappled shade.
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

// A block shader's own cut (living fire, 12-03): where a block shader shades the texture
// (`slot_shader`), its returned alpha decides the cutout's holes in every pass that cuts (depth,
// shading, the path tracer's G-buffer, the shadow map), as an entity shader's does (docs/shaders.md):
// so a torch's flame (`base:flame`) draws its own moving shape on a texture that is clear. The
// shader is asked with the light at -1 (the shape only, no colour needed) or -2 (the sun's shadow
// map: a flame casts none). Without a block shader, the texture's alpha as before.
fn shader_cut(in: VOut, albedo: vec4<f32>) -> vec4<f32> {
    if slot_shader(in) == 0u {
        return albedo;
    }
    let a = block_shade(slot_shader(in), BlockPixel(in.uv, albedo, vec3(-1.0), in.pos, scene.params.w)).a;
    return vec4(albedo.rgb, a);
}

@fragment
fn fs_shadow(in: VOut) {
    // A plant's flat quad nearly edge-on to the light casts nothing: as a sliver it would draw a
    // dotted line of shadow across the ground. Its true facing, from how its surface runs.
    let facing = normalize(cross(dpdx(in.rel), dpdy(in.rel)) + vec3(0.0, 1e-9, 0.0));
    var a = textureSampleLevel(textures[in.layer], nearest_clamp, in.uv, 0.0).a;
    if slot_shader(in) != 0u {
        a = block_shade(slot_shader(in), BlockPixel(in.uv, vec4(1.0, 1.0, 1.0, a), vec3(-2.0), in.pos, scene.params.w)).a;
    }
    if a < 0.5 || (in.kind.z != 0u && abs(dot(facing, shadow_light_dir())) < 0.3) {
        discard;
    }
}

// The see-through layer from the sun into the near cascade's tint maps (the engine's
// `shadow_tint`, Bliss's coloured translucent shadows, method only; gap table #20, 11-26): the
// light a pane lets through: its hue (its colour normalised, no brightness), at a strength
// (1 - a^5)^0.2 of its opacity a, so a stained pane throws its full hue and a nearly opaque one
// little light; see-through texels (under 0.1) cast nothing. Water casts none here: its own body
// darkens what lies under it (`water_body_bliss`).
@fragment
fn fs_shadow_tint(in: VOut) -> @location(0) vec4<f32> {
    if in.kind.x == TINT_WATER {
        discard;
    }
    let albedo = translucent_albedo(in);
    if albedo.a < 0.1 {
        discard;
    }
    let s = pow(1.0 - pow(clamp(albedo.a, 0.0, 1.0), 5.0), 0.2);
    return vec4(max(normalize(albedo.rgb + vec3(1e-4)), vec3(1.0 - s)) * s, 1.0);
}

// ---- shading ----

// A leaf cube being shaded (the cutout passes set it: a cutout cube, `kind.z` 0, is leaves) and the
// sun's reach on it (`surface_light`), for its light through the leaves (`leaf_sss`).
var<private> LEAF_CUBE: bool = false;
// A crossed plant's face from the screen's derivatives, turned toward the eye (`BLADE_N`); zero for
// anything else. Called first thing in a cutout pass, where the derivatives are uniform.
// The test for a face seen edge-on is relative (sin^2 of the angle between the two derivatives),
// not absolute: a pixel's footprint shrinks with distance, and the old `dot(g, g) < 1e-12` was met
// by every blade within about 0.8 blocks of the eye at 1080p, which then took the sun as if facing
// up and blew out white-yellow by the camera (near-grass-glow, near-smooth l6_hill, 12-06).
fn blade_normal(in: VOut) -> vec3<f32> {
    let a = dpdx(in.rel);
    let b = dpdy(in.rel);
    let g = cross(a, b);
    if in.kind.z == 0u || dot(g, g) <= 1e-6 * dot(a, a) * dot(b, b) {
        return vec3(0.0);
    }
    let f = normalize(g);
    return select(f, -f, dot(f, in.rel) > 0.0);
}
var<private> LEAF_SHADOW: f32 = 1.0;
// The crown terms' share on a far crown face (`far_land_pre`): 1 for a crown, a merged leaf cell's
// `cell_crown_share` for the blend of its texel-lit and crown-lit light in one pass: the leaf sun's
// extra (`surface_light`) and the sun and sky through the leaves (`shade_soft_lit`) added at that
// share, as the two lightings mixed would add them.
var<private> CROWN_SHARE: f32 = 1.0;

// How strong the light through leaves is (HDR, `base:look_leaf_light`), 0 none.
fn leaf_light() -> f32 {
    return fantasy_opt(OPT_LEAF_LIGHT);
}

// The sun's light through a leaf of colour `col` (albedo times tint) in the HDR world, after Bliss's
// subsurface scattering for leaves (composite1.fsh, its SSS type 1; crew notes bliss-techniques.md
// 6.4): the colours under the leaf's own brightness are absorbed on the way through, so the light
// comes out a deep yellow-green, the more so the thicker the leaves it went through; a lobe toward
// the sun makes a crown seen against it glow up to about ten times. Bliss takes the brighter of the
// sun on the face and this; so does `shade_soft_lit`. Its canopy seen from below reads a saturated
// green mass with sparkles, where ours read grey (Trees, Bliss's own world, 11-06).
// The method after X0nk's Bliss (a Chocapic13' Shaders edit), written anew here; no code taken.
// A setting of its own, off by default: Ronald's Bliss (SSS type 3 and no LabPBR pack) has none,
// so the Bliss comparisons run without it (crew notes bliss-leaves.md).
// Seen from below, its light has gone through the whole leaf block: a quarter of the thin skin's
// at most, by the sun's reach (as thin, the canopy glowed yellow-lime, luma 160-180 against Bliss's
// 66-69; a floor of 0.15 for leaves in the crown's shade lit it all, Trees' sss1-sss3). The lobe
// toward the sun at half Bliss's (x3): at Bliss's x6 the crown over the camera glowed neon at 08:00.
// At noon its lit leaves 73 against Bliss's 66, hue 100 against 107 (trb_s3_lk4a, with Look's glare
// meter).
// `strength`: the leaf light setting's, or a LabPBR texture's own subsurface (`_s` blue over 64,
// `mat_sss`), the larger.
fn leaf_sss(in: VOut, col: vec3<f32>, strength: f32) -> vec3<f32> {
    let mu = dot(normalize(in.rel), light_dir());
    let phase = 1.0 + 3.0 * (exp2(-25.0 * sqrt(max(1.0 - mu, 0.0))) + 0.5 * exp(-10.0 * (1.0 - mu)));
    let depth = max(LEAF_SHADOW * 0.25, 0.01);
    let absorb = exp(-max(vec3(luma(col)) - col * vec3(1.0, 1.1, 1.2), vec3(0.0)) * (20.0 - 19.0 * depth));
    let open = smoothstep(0.4, 0.9, in.light.x);
    return palette().sun * light_strength() * depth * absorb * phase * open * strength;
}

// Whether the textures' own subsurface (LabPBR `_s` blue over 64) is read (`base:mat_sss`).
fn mat_sss_on() -> bool {
    return fantasy_opt(OPT_MAT_SSS) > 0.5;
}

// The sun through a far crown, Bliss's method for its Distant Horizons leaves (SSS 1.0 whatever SSS_TYPE;
// its composite1 sun SSS, method only): past the shadow map its scatter is the larger of exp(-10 x the
// screen-space blocker depth) and sqrt(shadow); we have no screen-space blocker depth there, so the
// shadow's floor alone (exact where nothing on screen stands between the leaf and the sun). The colours
// under the leaf's own brightness absorbed by (20 - 19 x scatter), and the lobe toward the sun x(1 + 6
// phase), up to about 10x. Sun only here; the sky's through them is at the call (with SSAO on).
fn far_crown_sss(in: VOut, col: vec3<f32>, shadow: f32) -> vec3<f32> {
    let mu = clamp(dot(normalize(in.rel), light_dir()), 0.0, 1.0);
    let phase = exp2(-25.0 * sqrt(1.0 - mu)) + 0.5 * exp(-10.0 * (1.0 - mu));
    let scatter = sqrt(clamp(shadow, 0.0, 1.0));
    let absorb = exp(-max(vec3(luma(col)) - col * vec3(1.0, 1.1, 1.2), vec3(0.0)) * (20.0 - 19.0 * scatter));
    return palette().sun * light_strength() * scatter * absorb * (1.0 + 6.0 * phase);
}

// Bliss's sun highlight on a surface with no material maps (specular.glsl, method only; Ronald's
// profile, Sun_specular_Strength 10, with vanilla textures: roughness 1, F0 0.02): GGX with D 1/pi,
// Schlick's Fresnel by Bliss's exponent, its visibility 1 / (LH^2 x 0.75 + 0.25), x n . l x 10 on
// the sun that reached the face (`LIGHT_SUN`), not by the albedo: a faint sheen with the sun
// behind, a strong untextured one on faces seen against a low sun (the gap list's lighting 17).
// In rain the same one lobe at the wet ground's roughness, 1 - `rain_smooth` (Bliss's rain makes the
// surface smoother and keeps its one specular lobe, method only; gap table extras, 11-26): `wet` the
// smoothness, 0 dry. It replaced `rain_sun` added on top of the dry sheen on this path.
fn bliss_sun_sheen(n: vec3<f32>, rel: vec3<f32>, wet: f32) -> vec3<f32> {
    let l = light_dir();
    let ndl = clamp((dot(n, l) * 255.0 - 15.0) / 240.0, 0.0, 1.0);
    if ndl == 0.0 || all(LIGHT_SUN == vec3(0.0)) {
        return vec3(0.0);
    }
    let v = -normalize(rel + vec3(0.0, 1e-6, 0.0));
    let h = normalize(l + v);
    let lh = clamp(dot(l, h), 0.0, 1.0);
    let f = 0.02 + 0.98 * exp2((-5.55473 * lh - 6.98316) * lh);
    let rough = max(1.0 - clamp(wet, 0.0, 1.0), 0.05);
    let a2 = rough * rough * rough * rough;
    let nh = clamp(dot(n, h), 0.0, 1.0);
    let den = nh * nh * (a2 - 1.0) + 1.0;
    let d = a2 / (3.14159 * den * den);
    let vis = 1.0 / (lh * lh * (1.0 - 0.25 * a2) + 0.25 * a2);
    return LIGHT_SUN * ndl * d * f * vis * 10.0;
}

// `paint` the tint the light takes (a biome's grass and leaf colour, `in.color`; white under snow).
// `base:mat_shadow_flat`: the mapped normal `SHADOW_FOR.xyz` (w 1 when set, by `shade_soft_lit`) asks the
// sun's map with the face's own `SHADOW_N` instead; any other normal as it is.
var<private> SHADOW_FOR: vec4<f32> = vec4(0.0);
var<private> SHADOW_N: vec3<f32> = vec3(0.0);
fn shadow_normal(n: vec3<f32>) -> vec3<f32> {
    return select(n, SHADOW_N, SHADOW_FOR.w > 0.5 && all(SHADOW_FOR.xyz == n));
}

// Y slices run across each row, six faces down for sky, six for lamps.
// The final band is an unfiltered mask of emitting blocks. Look just inside
// the face, independently of the air probes sampled outside it.
fn cascade_emitter(tex: u32, pos: vec3<f32>, width: f32) -> bool {
    let cell = floor(clamp(pos, vec3(0.0), vec3(width - 1.0)));
    let xy = vec2(cell.x + width * cell.y, cell.z + width * 12.0);
    return textureLoad(textures[tex], vec2<i32>(xy), 0).a > 0.5;
}

fn cascade_slice_pair(tex: u32, q: vec3<f32>, face: f32, width: f32) -> vec4<f32> {
    let uv = (q.xz + vec2(0.5) + width * vec2(floor(q.y), face)) / vec2(width * width, 13.0 * width);
    let a = textureSampleLevel(textures[tex], linear_clamp, uv, 0.0);
    let b = textureSampleLevel(textures[tex], linear_clamp, uv + vec2(1.0 / width, 0.0), 0.0);
    return mix(a, b, fract(q.y));
}

fn lamp_shadows_on() -> bool {
    if BAKED {
        return BAKE_OPT_177 > 0.5;
    }
    return fantasy_opt(OPT_LAMP_SHADOWS) > 0.5;
}

// Segment traversal for local emitters. Both ends are camera relative.
// Work within the eye's cube until the integer lookup to preserve the
// fractional part even far beyond the shader's wrapped noise domain.
fn lamp_path(emitter: vec3<f32>, receiver: vec3<f32>) -> f32 {
    let p = emitter + g.cam_frac.xyz;
    let delta = receiver - emitter;
    let step_dir = sign(delta);
    let stride = vec3(1.0) / max(abs(delta), vec3(1e-7));
    var next = select(fract(p), vec3(1.0) - fract(p), delta > vec3(0.0)) * stride;
    next = select(vec3(2.0), next, abs(delta) > vec3(1e-7));
    var cell = vec3<i32>(floor(p)) + g.cam_cube.xyz * 16;
    let len = length(delta);
    var transmission = 1.0;
    // The occupancy buffer is tagged per 16-cubed region. A short
    // ray usually stays in one region, even when it crosses many blocks.
    // The sentinel is outside the range of a signed cell shifted by four.
    var previous = vec3<i32>(0x7fffffff);
    var base = 0u;
    // Skip the emitter's own voxel. A ten-block segment crosses at
    // most ceil(10 * sqrt(3)) + 2 planes. Ties cross together.
    for (var i = 0; i < 22; i++) {
        let t = min(next.x, min(next.y, next.z));
        if t >= 1.0 {
            break;
        }
        let crossed = next <= vec3(t + 1e-6);
        cell += select(vec3(0), vec3<i32>(step_dir), crossed);
        next += select(vec3(0.0), stride, crossed);
        let cube = cell >> vec3(4u);
        if any(cube != previous) {
            base = solid_cube_base(cube);
            previous = cube;
        }
        if solid_at_base(cell, base) {
            let leave = min(1.0, min(next.x, min(next.y, next.z)));
            // A grazing corner should not flicker at full contrast.
            let vis = 1.0 - smoothstep(0.0, 0.075, (leave - t) * len);
            if vis < 0.001 {
                return 0.0;
            }
            transmission *= vis;
        }
    }
    return transmission;
}

// Round only convex edges of full, solid material cubes. A neighbouring
// cube on the same plane keeps the shared edge perfectly flat. Use the
// geometric face for visibility, precipitation and the texture frame.
fn eased_normal(in: VOut, m: Mat, mapped: vec3<f32>) -> vec3<f32> {
    if !m.has || in.dist >= 10.0 || pom_level() < 2u || in.glow != 0xffffffffu ||
        fantasy_opt(OPT_MAT_NORMALS) < 0.5 || scene.rt.x > 1.5 || LEAF_CUBE {
        return mapped;
    }
    let p = in.rel + g.cam_frac.xyz;
    let axis = round(in.normal);
    if dot(axis, axis) != 1.0 || abs(dot(p - round(p), axis)) > 0.001 {
        return mapped;
    }
    let offset = fract(p) - 0.5;
    let gap = vec3(0.5) - abs(offset) + abs(axis);
    let radius = 0.016;
    if min(gap.x, min(gap.y, gap.z)) >= radius {
        return mapped;
    }
    let cell = vec3<i32>(floor(p - axis * 0.01)) + g.cam_cube.xyz * 16;
    if !solid_at(cell) {
        return mapped;
    }
    var bend = sign(offset) * (vec3(1.0) - smoothstep(vec3(0.0), vec3(radius), gap));
    if bend.x != 0.0 && solid_at(cell + vec3(i32(sign(offset.x)), 0, 0)) { bend.x = 0.0; }
    if bend.y != 0.0 && solid_at(cell + vec3(0, i32(sign(offset.y)), 0)) { bend.y = 0.0; }
    if bend.z != 0.0 && solid_at(cell + vec3(0, 0, i32(sign(offset.z)))) { bend.z = 0.0; }
    let weight = 0.65 * max(dot(mapped, axis), 0.0) * (1.0 - smoothstep(5.0, 10.0, in.dist));
    return normalize(mapped + bend * weight);
}

// Integrate a small footprint on the air side of a block face. The
// centre cell is open, so only its three nearest neighbours can cover
// the footprint. The weights vanish at each neighbour change, including
// the diagonal at the end of a hedge. No depth history or camera jitter.
fn face_contact(in: VOut) -> f32 {
    if in.dist >= 23.0 || in.kind.y != 0u || in.kind.z != 0u || LEAF_CUBE ||
        !land_from_sky() || fantasy_opt(OPT_SSAO) <= 0.5 || scene.rt.x > 1.5 {
        return 1.0;
    }
    let axis = vec3<i32>(round(abs(in.normal)));
    let p = in.rel + g.cam_frac.xyz + in.normal * 0.025;
    let cell = vec3<i32>(floor(p)) + g.cam_cube.xyz * 16;
    let f = fract(p) - 0.5;
    let w = smoothstep(vec3(0.0), vec3(0.5), abs(f)) * 0.5;
    let u = axis.yzx;
    let v = axis.zxy;
    let a = dot(w, vec3<f32>(u));
    let b = dot(w, vec3<f32>(v));
    let dir = select(vec3(-1), vec3(1), f > vec3(0.0));
    let du = dir * u;
    let dv = dir * v;
    // Neighbours usually share one 16³ cube. At a boundary either
    // side may share the diagonal's tag, even at negative coordinates.
    let pu = cell + du;
    let pv = cell + dv;
    let pd = pu + dv;
    let cu = pu >> vec3(4u);
    let cv = pv >> vec3(4u);
    let cd = pd >> vec3(4u);
    let base = solid_cube_base(cd);
    var bu = base;
    var bv = base;
    if any(cu != cd) { bu = solid_cube_base(cu); }
    if any(cv != cd) { bv = solid_cube_base(cv); }
    let side_u = solid_at_base(pu, bu);
    let side_v = solid_at_base(pv, bv);
    let diagonal = solid_at_base(pd, base);
    let edges = select(0.0, a * (1.0 - b), side_u)
        + select(0.0, b * (1.0 - a), side_v);
    let closed = edges + select(0.0, a * b, diagonal);

    // Add a tight core using the same blockers. Taper along the edge
    // where a post ends, but keep coverage constant on a continuous wall.
    let gap = vec2(0.5) - abs(vec2(dot(f, vec3<f32>(u)), dot(f, vec3<f32>(v))));
    // A narrow contact and a softer shoulder. Reuse the same occupancy
    // samples so a line can only form beside a real blocker.
    let tight = vec2(1.0) - mix(smoothstep(vec2(0.0), vec2(0.06), gap),
                                smoothstep(vec2(0.0), vec2(0.23), gap), 0.56);
    let seam = max(select(0.0, tight.x * select(1.0 - b, 1.0, diagonal), side_u),
                   select(0.0, tight.y * select(1.0 - a, 1.0, diagonal), side_v));
    let contact = max(seam, select(0.0, tight.x * tight.y * 0.5, diagonal));
    let fade = 1.0 - smoothstep(14.0, 23.0, in.dist);
    return 1.0 - min(0.91, closed * 0.94 + contact * 0.46) * fade;
}

struct LampMask {
    held: f32,
    placed: f32,
    sheen: vec4<f32>,
}

fn lamp_mask(in: VOut) -> LampMask {
    var mask = LampMask(1.0, 1.0, vec4(1.0));
    if !lamp_shadows_on() || scene.rt.x > 1.5 || in.dist >= 22.0
        || in.kind.y != 0u || in.kind.z != 0u || LEAF_CUBE {
        return mask;
    }
    let q = in.rel + in.normal * 0.025;
    if any(scene.hand_light.rgb > vec3(0.0)) {
        let hand_range = distance(q, scene.hand.xyz);
        if hand_range < 10.0 {
            var visibility = lamp_path(scene.hand.xyz, q);
            if visibility > 0.0 {
                visibility *= lamp_relief(in, scene.hand.xyz - in.rel);
            }
            mask.held = mix(visibility, 1.0, smoothstep(9.0, 10.0, hand_range));
        }
    }
    let level = max(in.light.y, max(in.light.z, in.light.w)) * 15.0;
    if level <= 0.5 {
        return mask;
    }
    // Block light is a maximum, not a sum. Estimate each nearby
    // flame's share before attenuating it. Leave unmatched light alone.
    var covered = 0.0;
    var visible = 0.0;
    var projected = 0.0;
    let fade = 1.0 - smoothstep(16.0, 22.0, in.dist);
    for (var i = 0u; i < min(4u, u32(local_lamp_count())); i++) {
        let f = local_lamp(i);
        let delta = f.xyz - q;
        let reach = fade * (1.0 - smoothstep(7.0, 10.0, length(delta)));
        if reach <= 0.0 {
            continue;
        }
        let predicted = floor(f.w) - dot(abs(delta), vec3(1.0));
        let share = lamp_weight(i) * (1.0 - smoothstep(1.0, 4.0, abs(predicted - level)));
        if share <= 0.0 {
            continue;
        }
        // Do the material height lookups only for an unblocked path.
        var transmission = lamp_path(f.xyz, q);
        if transmission > 0.0 {
            transmission *= lamp_relief(in, f.xyz - in.rel);
        }
        let vis = mix(1.0, transmission, reach);
        mask.sheen[i] = vis;
        covered = max(covered, share);
        visible = max(visible, share * vis);
        // Only shape the matched direct component. The lightmap already
        // falls off with distance, and the probes supply diffuse bounce.
        let facing = clamp(dot(delta, in.normal) * inverseSqrt(max(dot(delta, delta), 0.01)), 0.0, 1.0);
        let response = mix(1.0, 0.64 + 0.43 * facing, reach);
        projected = max(projected, share * vis * response);
    }
    // Preserve indirect fill and apply this before mixing radiance probes.
    let direct = 0.52 * (visible - covered) + (projected - visible);
    mask.placed = 1.0 + smoothstep(0.5, 1.5, level) * direct;
    return mask;
}

// Use the unwrapped texture frame so a rotated log carries its fibres
// with it. Take derivatives before the material-dependent branches.
fn wood_axis(in: VOut, n: vec3<f32>, m: Mat) -> vec3<f32> {
    let px = dpdx(in.rel);
    let py = dpdy(in.rel);
    let tx = dpdx(in.uv);
    let ty = dpdy(in.uv);
    if !m.has || in.dist >= 24.0 || scene.rt.x > 1.5 {
        return vec3(0.0);
    }
    let axis = mat_grain(in.layer);
    if axis == 0u {
        return vec3(0.0);
    }
    let t = select(px * ty.y - py * tx.y, py * tx.x - px * ty.x, axis == 2u);
    let along = t - n * dot(t, n);
    return along * inverseSqrt(max(1e-24, dot(along, along)));
}

// Approximate fibre reflection after Marschner et al., Measuring and
// Modeling the Appearance of Finished Wood (2005). The peak occurs when
// light and view have opposite projections along a fibre. Squaring the
// mismatch keeps the response invariant to mirroring a tile.
fn fibre_peak(axis: vec3<f32>, v: vec3<f32>, l: vec3<f32>, sharpness: f32) -> f32 {
    // Normalise by the half-vector length. The original response
    // broadened to a flat band as view and light became opposed.
    let sum = v + l;
    let h2 = dot(sum, sum);
    let along = dot(axis, sum);
    let peak = exp2(-3.0 * sharpness * along * along / max(h2, 0.08));
    return peak * smoothstep(0.0, 0.08, h2);
}

// Shape only the light reaching the receiver. Keep the coloured lobe
// beneath the dielectric surface and soften it as the normals diverge.
fn wood_sheen(in: VOut, m: Mat, n: vec3<f32>, axis: vec3<f32>, light: vec3<f32>,
              mask: LampMask, wet: f32) -> vec3<f32> {
    let v = -normalize(in.rel);
    let sharpness = mix(6.0, 18.0, min(1.0, m.smoothness + 0.5 * wet)) / (1.0 + 18.0 * MAT_NVAR);
    let sun = min(light, LIGHT_SUN);
    let fill = max(light - sun, vec3(0.0));
    let direct = sun * fibre_peak(axis, v, light_dir(), sharpness);
    let sky = smoothstep(0.55, 1.0, in.light.x) * (0.5 + 0.5 * n.y);
    let sky_peak = fibre_peak(axis, v, vec3(0.0, 1.0, 0.0), sharpness * 0.32);
    var lamps = 0.0;
    let level = max(in.light.y, max(in.light.z, in.light.w));
    if level > 0.2 {
        for (var i = 0u; i < min(4u, u32(local_lamp_count())); i++) {
            let bulb = local_lamp(i);
            let to = bulb.xyz - in.rel;
            let l = to * inverseSqrt(max(dot(to, to), 0.01));
            let predicted = floor(bulb.w) - dot(abs(to), vec3(1.0));
            let match_k = 1.0 - smoothstep(1.0, 4.0, abs(predicted - level * 15.0));
            let facing = smoothstep(0.0, 0.35, dot(l, n));
            let k = lamp_weight(i) * mask.sheen[i] * match_k * facing;
            lamps = max(lamps, k * fibre_peak(axis, v, l, sharpness));
        }
    }
    lamps *= smoothstep(0.2, 0.6, level);
    if any(scene.hand_light.rgb > vec3(0.0)) {
        let to = scene.hand.xyz - in.rel;
        let l = to * inverseSqrt(max(dot(to, to), 0.01));
        let held = bliss_held_light(in.rel);
        let k = max(held.r, max(held.g, held.b)) * mask.held * max(dot(n, l), 0.0);
        lamps = max(lamps, k * fibre_peak(axis, v, l, sharpness));
    }
    // A continuous water layer hides the fibres under its own reflection.
    let amount = (0.12 + 1.8 * m.smoothness) * m.ao * (1.0 - 0.55 * wet * FILM_SHARE);
    let fade = 1.0 - smoothstep(10.0, 24.0, in.dist);
    return (direct + fill * max(0.78 * sky * sky_peak, lamps)) * amount * fade;
}

// Clip a finite pool of scattering to the camera and the visible
// surface. Two deterministic samples integrate its falloff and test
// visibility from the source, without temporal noise or a full ray march.
fn lamp_scatter(at: vec3<f32>, dir: vec3<f32>, depth: f32, radius: f32) -> f32 {
    let centre = dot(at, dir);
    let r2 = radius * radius;
    let d2 = max(0.0, dot(at, at) - centre * centre);
    if d2 >= r2 {
        return 0.0;
    }
    let span = sqrt(r2 - d2);
    let lo = max(0.0, centre - span);
    let hi = min(depth, centre + span);
    if hi <= lo {
        return 0.0;
    }
    var integral = 0.0;
    for (var j = 0; j < 2; j++) {
        let t = mix(lo, hi, select(0.211325, 0.788675, j == 1));
        let distance2 = d2 + (t - centre) * (t - centre);
        let k = max(0.0, 1.0 - distance2 / r2);
        integral += lamp_path(at, dir * t) * k * k / (0.7 + distance2);
    }
    return 0.5 * (hi - lo) * integral;
}

// The physical sky path omits the legacy surface glow. Add the light
// along the visible air segment, including in front of unlit terrain.
fn lamp_mist(rel: vec3<f32>) -> vec3<f32> {
    if !lamp_mist_on() || scene.rt.x > 1.5 || !land_from_sky() || in_liquid() || !open_sky() {
        return vec3(0.0);
    }
    let count = min(4u, u32(local_lamp_count()));
    let hand = scene.hand_light.rgb;
    if count == 0u && !any(hand > vec3(0.0)) {
        return vec3(0.0);
    }
    if air_mist() <= 0.0 && scene.weather_flow.w <= 0.0 && local_rain() <= 0.0 {
        return vec3(0.0);
    }
    let rain = max(local_rain(), scene.weather_flow.w * 0.35) * rain_fog_at(scene.eye.y);
    let wet = (0.012 * rain + 0.04 * air_mist()) * fog_strength();
    let medium = min(wet, 0.032) * (1.0 - cave_k()) * smoothstep(0.1, 0.75, scene.frame_look.y);
    if medium <= 0.00001 {
        return vec3(0.0);
    }
    let depth = max(length(rel), 0.001);
    let dir = rel / depth;
    var pooled = 0.0;
    for (var i = 0u; i < count; i++) {
        let f = local_lamp(i);
        let fade = 1.0 - smoothstep(11.0, 16.0, length(f.xyz));
        if fade > 0.0 {
            let k = floor(f.w) / 15.0;
            pooled += fade * lamp_weight(i) * k * k * lamp_scatter(f.xyz, dir, depth, 3.5);
        }
    }
    var glow = vec3(0.0);
    if pooled > 0.0 {
        glow = bliss_block_light(vec3(0.9)) * min(pooled, 2.5);
    }
    if any(hand > vec3(0.0)) {
        let carried = lamp_scatter(scene.hand.xyz, dir, depth, 2.0);
        glow += bliss_block_light(hand * 0.85) * carried * 0.4;
    }
    // In rain the screen fog pass handles the broad halo, including
    // empty sky. Keep a smaller voxel-shadowed component at surfaces.
    let share = select(0.0, local_rain() * rain_fog_at(scene.eye.y), one_fog_on());
    return glow * medium * mix(0.65, 0.32, share);
}

fn surface_light(in: VOut, n: vec3<f32>, paint: vec3<f32>, ao: f32, lamps_mask: LampMask) -> vec3<f32> {
    // The sky model clamps direct light to zero below 15/255. A dry
    // land LOD has no normal-mapped material or blade normal. Crowns
    // still need visibility for light transmitted through the leaves.
    let unlit_side = DRY && in.kind.y == 1u && in.kind.w == 0u && in.kind.x != TINT_WATER
        && !LEAF_CUBE && land_from_sky() && look_debug() == 0u && dot(n, light_dir()) * 255.0 <= 15.0;
    var shadow = 0.0;
    if !unlit_side {
        shadow = sun_shadow(in, shadow_normal(n));
    }
    var levels = vec4(in.light.x, in.light.yzw * lamps_mask.placed);
    var bounce = vec3(0.0);
    let rc = scene.radiance_cascades;
    if rc.x > 0.5 && in.kind.y == 0u && in.kind.z == 0u {
        // Sample the air on this face's side of the wall. Use the geometric normal so a
        // normal map can't move a sample into rock or flip between two irradiance lobes.
        let normal = normalize(in.normal);
        let q = in.rel - rc.yzw + 0.5 * normal - vec3(0.5);
        let tex = u32(rc.x) - 1u;
        let width = f32(textureDimensions(textures[tex], 0).y / 13u);
        let reach = width * 0.5 - 3.0;
        let edge = min(q, vec3(width - 1.0) - q);
        // Keep the visible fade centered on the camera while the grid snaps by four blocks.
        // The outer guard also keeps both Y taps in range if a fast camera outruns the worker.
        let fade = (1.0 - smoothstep(reach - max(4.0, reach * 0.3), reach, in.dist)) * smoothstep(0.0, 1.0, min(edge.x, min(edge.y, edge.z)));
        if fade > 0.0 && !cascade_emitter(tex, in.rel - rc.yzw - 0.01 * normal, width) {
            let axis = abs(normal);
            let face = select(select(4.0, 5.0, normal.z > 0.0), select(2.0, 3.0, normal.y > 0.0), axis.y >= axis.z);
            let side = select(face, select(0.0, 1.0, normal.x > 0.0), axis.x >= max(axis.y, axis.z));
            let sky = cascade_slice_pair(tex, q, side, width);
            let local = cascade_slice_pair(tex, q, side + 6.0, width);
            let valid = max(sky.a, 0.001);
            let weight = fade * smoothstep(0.0, 0.5, sky.a);
            let reflected = sky.rgb / valid;
            // The atlas already contains the colour of the surface that
            // bounced the sky. Give that term more weight on sheltered
            // faces without raising the ambient floor or lighting a sealed room.
            let shelter = 1.0 - smoothstep(0.72, 1.0, in.light.x) * (0.5 + 0.5 * normal.y);
            bounce = palette().ambient * reflected * reflected * ((1.5 + 1.35 * shelter) * weight * ao);

            // Both the block levels and the probe RGB encode square roots
            // of energy (radiance.rs). Blend in linear space before the
            // pack's light curve. The old sqrt-space blend lost the most
            // light where an occluded lamp met a bright indirect sample.
            // Limit the brightest channel without bleaching the bounce.
            let rgb = 1.6 * local.rgb / valid;
            let lamps = rgb / max(1.0, max(rgb.r, max(rgb.g, rgb.b)));
            let energy = mix(levels.yzw * levels.yzw, lamps * lamps, 0.55 * weight);
            levels = vec4(levels.x, sqrt(max(energy, vec3(0.0))));
        }
    }
    let incident = light_on_surface(n, levels, shadow, ao, in.pos, in.rel, lamps_mask.held);
    LIGHT_ALL += bounce;
    var light = paint * (incident + bounce);
    // Where the land is lit from the physical sky, leaves and plants as any block, as Ronald's Bliss
    // (SSS type 3 with no LabPBR pack: no light through them, no extra sun, no hold-back), apart
    // from the leaf light setting (`leaf_sss`, off as made): the crowns' back-light and leaf-sun
    // extra lit them where Bliss's stay plain (the gap list's lighting 14).
    if land_from_sky() {
        if LEAF_CUBE || (in.kind.y == 1u && in.kind.w != 0u) {
            LEAF_SHADOW = shadow;
        }
        // `look_leaf_sun` on leaves (not plants), as below: their sun times the knob, never below none.
        let k_sun = look_knob(OPT_LEAF_SUN);
        let leafy = in.kind.x == TINT_FOLIAGE || (in.kind.y == 1u && in.kind.w == 1u);
        if k_sun != 1.0 && leafy && in.kind.z == 0u {
            let extra = LIGHT_SUN * (k_sun - 1.0);
            light = max(light + paint * extra * select(1.0, CROWN_SHARE, in.kind.y == 1u), vec3(0.0));
            LIGHT_SUN = max(LIGHT_SUN + extra, vec3(0.0));
            LIGHT_ALL = max(LIGHT_ALL + extra, vec3(0.0));
        }
        return light;
    }
    // Leaves and plants let some sun through when it is behind them.
    // In the HDR world the light through leaves (`leaf_through`), the curve rolling its brights off
    // (the screen's hold-back below was for today's look).
    // Far crowns too, whatever their tint (distant terrain's crown flag, `in.kind.w`: spruce, birch
    // and tropical leaves keep their own colours), so near and far tops light alike (Far view).
    let crown = in.kind.y == 1u && in.kind.w == 1u;
    if (in.kind.x == TINT_FOLIAGE || in.kind.z != 0u || crown) && scene.frame.x > 0.5 {
        // More sun on the leaves' lit faces (`base:look_leaf_sun`, 2): our crowns' tops sat dull
        // beside Bliss's (light-range sweep lr1, 11-06: x2 took the canopy's roughness at 150
        // blocks 7.6/11.7 to 8.9/13.8; x3 no further, the curve rolls it off; darker shaded faces
        // took it down, not up).
        // Leaves only, not plants (`in.kind.z`): on tall grass it bleached the sunlit blades pale
        // yellow-white beside black gaps (Tester 2's calm noon, -470 520, HDR on against off).
        let k_sun = look_knob(OPT_LEAF_SUN);
        if k_sun != 1.0 && in.kind.z == 0u {
            let c_open = min(canopy(), 1.0);
            let open = smoothstep(mix(0.5, 0.25, c_open), mix(0.95, 0.55, c_open), in.light.x);
            let extra = palette().sun * light_strength() * sun_facing(n) * shadow * open * (k_sun - 1.0);
            // At 0 the lit faces lose their sun (`extra` takes it away): never below none.
            light = max(light + paint * extra, vec3(0.0));
            LIGHT_SUN = max(LIGHT_SUN + extra, vec3(0.0));
            LIGHT_ALL = max(LIGHT_ALL + extra, vec3(0.0));
        }
        // A leaf cube's light through it is `leaf_sss`'s (`shade_soft_lit`), from its colour, and
        // only with the leaf light on; off, none, as Ronald's Bliss (no SSS). With `leaf_through`'s
        // glow on every face, a crown's shaded sides took green sun light and the canopy from above
        // read an even green carpet: its shade 48 63 46 at noon against Bliss's 30 53 78; without it
        // 42 49 44, roughness 8.7 -> 10.2 (Bliss's world vista, trb_s7_lk10_v).
        if LEAF_CUBE {
            LEAF_SHADOW = shadow;
            return light;
        }
        // Plants half of it: with all of it tall grass in the sun went pale yellow-white beside black
        // gaps (Tester 2's calm noon, HDR on against off).
        return light + paint * palette().sun * leaf_through(in.rel, shadow, in.light.x) * select(1.0, 0.5, in.kind.z != 0u);
    }
    if in.kind.x == TINT_FOLIAGE || in.kind.z != 0u {
        // A low morning or evening sun full on a crown's side: light about as strong as on the tops
        // at noon, but on the light birch green seen from below it went through the curve as a
        // lime flash at 06:00-07:00 and 17:00-18:00 (Tester 2's forest hours, 11-05). Its brightest
        // part is held back while the sun is under about 45° (none at noon or at golden hour's
        // dim light), so leaves stay vivid at other hours.
        let back = max(-dot(normalize(in.rel), light_dir()), 0.0);
        light += paint * palette().sun * light_strength() * pow(back, 3.0) * 0.35 * shadow * smoothstep(0.5, 0.95, in.light.x);
        let low = 1.0 - smoothstep(0.5, 0.72, scene.sun.y);
        let lum = luma(light / max(paint, vec3(0.05)));
        light *= 1.0 / (1.0 + 0.9 * max(lum - 1.0, 0.0) * low);
        // And some colour out of the sunlit part: held back alone it kept a near-pure yellow-green
        // (sRGB 135 170 7, a gold morning sun has little blue), 3 % of the frame at 06:00 where it
        // was 6 % (PC run sh3); from a lower light up, a leaf by the eye at 18:00 stayed lime (sh3b).
        let hot = smoothstep(0.6, 1.3, lum) * low;
        light = mix(light, vec3(luma(light)) * vec3(0.9, 1.06, 0.86), hot * 0.2);
    }
    return light;
}

// The far ground's look (`core:far_look`; Ronald, 11-06, after Voxy and Distant Horizons): 1 small
// plants thin out, 2 the cubes' block-scale shading softens, 4 textures give way to their average
// colour, all with distance. Default 1 since 11-27: 2 lit far cliffs' sun-turned faces and 4
// smoothed their textures, where Bliss does neither.
fn far_look() -> u32 {
    // None of it path traced plain (`scene.rt.x` 3): the engine's world has no far look.
    if scene.rt.x > 2.5 {
        return 0u;
    }
    return g.extra.w >> 24u;
}

// How far a cube's shading has softened (far look 2): from 48 to 160 blocks its corner shade goes
// and its faces' normals lean halfway up, so one-block steps don't each draw a dark line.
fn far_soft(in: VOut) -> f32 {
    // Not leaves (`LEAF_CUBE`): see `far_flat`.
    if (far_look() & 2u) == 0u || LEAF_CUBE {
        return 0.0;
    }
    return smoothstep(48.0, 160.0, in.dist);
}

// The lamp is close to the camera even when the backdrop is far
// away. Dimming its glow by the entire distance to that backdrop
// changes its brightness when the view crosses a distant ridge.
fn terrain_display(c: vec3<f32>, in: VOut) -> vec3<f32> {
    return display(haze_lit(c, in.rel, in.light.x) + lamp_mist(in.rel));
}

// Only opaque faces write a reflection mask. Decode the parallax-adjusted
// material once and use the same texel for lighting and reflection.
fn shade(in: VOut, albedo: vec4<f32>, mirror: bool) -> vec4<f32> {
    if scene.rt.x > 2.5 && !mirror {
        return plain_shade(in, albedo, in.ao);
    }
    let mat = shade_mat(in, albedo.rgb);
    var lit: vec4<f32>;
    if scene.rt.x > 2.5 {
        lit = plain_shade(in, albedo, in.ao);
    } else {
        let surface = shade_soft_lit(in, albedo, far_soft(in), mat);
        lit = vec4(terrain_display(surface.rgb, in), surface.a);
    }
    if mirror {
        return vec4(lit.rgb, mirror_alpha(in, albedo.rgb, mat));
    }
    return lit;
}

// Differentiate the face's continuous UVs. Wrapping in a helper lane
// flips the frame for a 2x2 quad, leaving dashes in wet highlights.
fn mat_frame_uv(in: VOut) -> vec2<f32> {
    return select(fract(in.uv), in.uv, fantasy_opt(OPT_MAT_SEAM_UV) > 0.5);
}

fn shade_soft_lit(in: VOut, albedo_in: vec4<f32>, soft: f32, mat: Mat) -> vec4<f32> {
    let n0 = normalize(mix(normalize(in.normal), vec3(0.0, 1.0, 0.0), soft * 0.5));
    // A texture's material maps (LabPBR `_s`/`_n`, the showcase blocks': polished stone, glazed
    // tiles, metals, glass; `mat_at` in the prelude): its normal tilts the face's, and below a
    // metal loses its own diffuse light to the sun's highlight and the sky's reflection. Textures
    // without maps are as before.
    let n = eased_normal(in, mat, mat_normal(mat, n0, in.rel, mat_frame_uv(in)));
    let dnx = dpdx(n);
    let dny = dpdy(n);
    MAT_NVAR = min(0.5 * (dot(dnx, dnx) + dot(dny, dny)), 0.18);
    var corner = in.ao;
    if land_from_sky() {
        corner = bliss_corner_ao(in.ao);
    }
    // Use the stronger geometric blocker instead of multiplying two
    // estimates of the same corner. Keep full sun and material AO intact.
    let contact = face_contact(in);
    let ao = mix(min(corner, contact), 1.0, soft) * mat.ao;
    let grain = wood_axis(in, n, mat);
    var albedo = albedo_in;
    // Snow lying on the tops of blocks and leaves (not on plants, which it buries). The biome's
    // tint goes onto the light (`in.color`), so the snow takes it off there too: tinted with the
    // grass colour, snow on grass tops and leaves came out green, and past the snow layers the
    // land stayed green at any cover (Terrain's edge look, 11-04).
    var snow = 0.0;
    // Both factors in snow_on must be nonzero before looking up biome cover.
    if in.kind.z == 0u && n.y > 0.55 && in.light.x > 0.85 {
        snow = snow_on(n, in.pos, in.light.x, snow_cover(in.slot >> 16u, in.pos));
        albedo = vec4(mix(albedo.rgb, vec3(0.86, 0.9, 0.95), snow), albedo.a);
    }
    // The sun's map asked off the face's own normal (`base:mat_shadow_flat`), as Bliss's shadow fix: off
    // the mapped one, each texel's tilt moved the lookup and steep bevels (the slate's grout rows)
    // crossed the map's texel stairs in dashes.
    if fantasy_opt(OPT_MAT_SHADOW_FLAT) > 0.5 {
        SHADOW_FOR = vec4(n, 1.0);
        SHADOW_N = n0;
    }
    let lamps_mask = lamp_mask(in);
    var light = surface_light(in, n, mix(in.color, vec3(1.0), snow), ao, lamps_mask);
    // (Not where the land is lit from the physical sky: Ronald's Bliss has no emissive boost, EMISSIVE
    // type 3 with no LabPBR pack, and a lamp's face takes only its own block light, Bliss's steep
    // curve x its autoBrightness; the gap list's lighting 16.)
    if in.glow != 0xffffffffu && !land_from_sky() {
        let e = textureSampleLevel(textures[in.glow], nearest_clamp, select(in.uv, MAT_UV, MAT_LOD >= 0.0), 0.0).r;
        light = max(light, select(pow(in.tint, vec3(2.2)), vec3(1.0), in.overlay != 0u) * e * 1.7);
    }
    // There, a glowing texel lights its own face as a block light of `base:look_glow_core` would
    // (Bliss's curve and autoBrightness, `bliss_block_light`): a small core, not a lamp. The dim
    // glowers (foxfire, goblin's gold, glow mycena: light 2-3) took only their own, 0.5 % of a
    // torch's, and all but vanished at a new moon (gp_proof, 12-04); a brighter face keeps its own.
    // A flame's texels (pure red in its `_e`, the mask's g: a torch's tip, a lantern, a lit furnace)
    // take `base:look_glow_flame` instead (Bliss draws them at full: redstone-lights, 12-05).
    let core = clamp(fantasy_opt(OPT_GLOW_CORE), 0.0, 15.0);
    let flame = clamp(fantasy_opt(OPT_GLOW_FLAME), 0.0, 15.0);
    if in.glow != 0xffffffffu && land_from_sky() && max(core, flame) > 0.0 {
        let m = textureSampleLevel(textures[in.glow], nearest_clamp, select(in.uv, MAT_UV, MAT_LOD >= 0.0), 0.0);
        let e = m.r;
        let level = select(core, flame, m.g > 0.5);
        let own = bliss_block_light(vec3(level / 15.0)) / vec3(1.0, 0.75, 0.65);
        light = max(light, select(pow(in.tint, vec3(2.2)), vec3(1.0), in.overlay != 0u) * own * e);
    }
    let leafy = in.kind.z != 0u || in.kind.x == TINT_FOLIAGE || (LEAF_CUBE && in.kind.x != 0u);
    var lit: vec4<f32>;
    if slot_shader(in) == 0u {
        lit = vec4(albedo.rgb * light, albedo.a);
        if mat.has {
            let shine = mat_shine(in, mat, n, albedo.rgb, light, ao);
            lit = vec4(lit.rgb * (1.0 - 0.5 * mat.metal) * MAT_SKY_KEEP + shine, lit.a);
            lit = vec4(lit.rgb + mat_through(in, mat, albedo.rgb), lit.a);
        } else if land_from_sky() {
            let wet = rain_smooth(in.light.x, in.pos);
            lit = vec4(lit.rgb + bliss_sun_sheen(n, in.rel, select(wet, min(wet, 0.3), leafy)), lit.a);
        }
        // A low sun full on a bright, saturated yellow-green (the birch's untinted leaves, whose
        // own picture is that green, so `surface_light` never sees them as leaves): some of its
        // colour and brightness held back while the sun is under about 45°. A leaf by the eye at
        // 18:00 stayed lime, 3.5 % of the frame (PC sh3c). By colour, as no flag marks them.
        // (Not where the land is lit from the physical sky: Bliss has no such cut.)
        let low = select(1.0 - smoothstep(0.5, 0.72, scene.sun.y), 0.0, land_from_sky());
        let c = lit.rgb;
        if low > 0.0 && c.g > c.r && c.r > c.b {
            let sat = (c.g - c.b) / max(c.g, 1e-4);
            // (In linear light: the lime's sRGB 120 167 3 is red/green 0.72 on the screen, about 0.5
            // here, which a window of 0.5-0.72 missed: PC sh6.)
            // (Not only the bright: the 18:00 leaf is mid-bright, luma about 0.3 before the curve, and
            // lime by its colour alone; from 0.25 it hardly counted, 3 % of the frame left, PC sh6b.)
            let k = smoothstep(0.06, 0.22, luma(c)) * smoothstep(0.55, 0.85, sat) * smoothstep(0.25, 0.45, c.r / c.g) * low;
            lit = vec4(mix(c, vec3(luma(c)) * vec3(0.92, 1.05, 0.88), k * 0.175) * (1.0 - 0.18 * k), lit.a);
            // And its red pulled down, so it turns green rather than grey (Ronald: "a bit greener"):
            // the crown by the eye still read yellow-lime at 17:00-18:00, sRGB 88 125 3, hue 82
            // where noon's lit leaves are about 100 (Tester 2's f0d78419 hours, 11-06). At 0.55 of
            // its red, linear red/green 0.47 goes to about 0.26, hue about 95.
            lit = vec4(lit.r * mix(1.0, 0.55, k), lit.g, lit.b, lit.a);
        }
        // Leaves: the brighter of the sun on the face and the sun through the leaf (`leaf_sss`).
        // A leaf texture with its own subsurface (`mat_sss`: Remix's and LabPBR packs' leaves) takes
        // that lobe at its map's strength, even with the leaf light setting off.
        let leaf_k = max(leaf_light(), select(0.0, mat.sss, mat_sss_on()));
        if LEAF_CUBE && leaf_k > 0.0 && scene.frame.x > 0.5 {
            let col = albedo.rgb * mix(in.color, vec3(1.0), snow);
            let direct = palette().sun * light_strength() * sun_facing(n) * LEAF_SHADOW;
            lit = vec4(lit.rgb + col * max(leaf_sss(in, col, leaf_k) - direct, vec3(0.0)), lit.a);
        }
        // Far crowns (the far land's crown flag) where the land is lit from the physical sky: the
        // brighter of the sun on the face and the sun through the leaves (`far_crown_sss`), as Ronald's
        // Bliss gives every Distant Horizons leaf SSS whatever its SSS type (gap table #4, 11-26).
        // (`base:look_crown_test` 16 leaves this out, a sweep knob.)
        if land_from_sky() && in.kind.y == 1u && in.kind.w != 0u && scene.frame.x > 0.5 && (u32(fantasy_opt(OPT_CROWN_TEST)) & 16u) == 0u {
            let col = albedo.rgb * mix(in.color, vec3(1.0), snow);
            lit = vec4(lit.rgb + col * max(far_crown_sss(in, col, LEAF_SHADOW) - LIGHT_SUN, vec3(0.0)) * CROWN_SHARE, lit.a);
            // The sky's light through them (Bliss's Ambient_SSS, method only; gap table #4, 11-26),
            // with its SSAO on (`base:look_ssao`): the deeper the point lies in the crown (the
            // screen shade's second term), the more of the ambient x 2.5 comes through, the colours
            // under the leaf's brightness absorbed; x the sky light cubed and the SSAO's shade. The
            // indirect light becomes the brighter of the two.
            if fantasy_opt(OPT_SSAO) > 0.5 {
                // surface_light just filtered the same four depth-weighted
                // taps in light_on_bliss, including the transmission channel.
                let ao = SURFACE_SSAO;
                if ao >= 0.0 {
                    let depth = 1.0 - pow(SHADE_SSS, 3.0);
                    let absorb = exp(max(vec3(luma(col)) - col * vec3(1.0, 1.1, 1.2), vec3(0.0)) * -(15.0 - 10.0 * depth) * 0.01);
                    let sky = in.light.x * in.light.x * in.light.x;
                    let through = palette().ambient * 2.5 * depth * absorb * sky * pow(ao, 6.0);
                    let indirect = max(LIGHT_ALL - LIGHT_SUN, vec3(0.0));
                    lit = vec4(lit.rgb + col * max(through - indirect, vec3(0.0)) * CROWN_SHARE, lit.a);
                }
            }
        }
    } else {
        lit = block_shade(slot_shader(in), BlockPixel(in.uv, albedo, light, in.pos, scene.params.w));
    }
    // Apply the canopy response after texture, tint and transmission
    // meet. Some leaf variants bake pigment into the texture, others
    // use a biome tint. Treat the matching distant crown the same way.
    let crown = in.kind.y == 1u && in.kind.w == 1u;
    let foliage = in.kind.x == TINT_FOLIAGE || crown
        || (LEAF_CUBE && in.kind.x != 0u && in.kind.x != TINT_GRASS);
    if land_from_sky() && (foliage || in.kind.x == TINT_GRASS || in.kind.z != 0u || LEAF_CUBE) {
        // Some cutout vines carry their pigment entirely in the texture.
        // Use only the green excess so flowers and other cutouts stay intact.
        let pigment = albedo.rgb * in.color;
        let green = smoothstep(0.35, 0.85, (pigment.g - max(pigment.r, pigment.b)) / max(pigment.g, 1e-5));
        let direct = clamp(luma(LIGHT_SUN) / max(luma(LIGHT_ALL), 1e-6), 0.0, 1.0);
        let day = smoothstep(0.0, 0.28, scene.sun.y);
        let sky = smoothstep(0.0, 0.35, in.light.x);
        let lamps = max(in.light.y, max(in.light.z, in.light.w));
        let ambient = day * (1.0 - smoothstep(0.15, 0.65, lamps)) * (1.0 - snow);
        let weight = select(0.68 * green, 0.68, in.kind.x == TINT_GRASS);
        let fill = ambient * sky * (1.0 - 0.65 * direct) * select(weight, 1.0, foliage);
        let cloudy = rain_amount();
        // Diffuse sky reflected off the cuticle has less pigment than
        // transmitted sun. Rain darkens the underlying diffuse response.
        let sheen = vec3(0.74, 0.97, 1.28) * luma(lit.rgb);
        let shaded = mix(lit.rgb, sheen, mix(0.39, 0.56, cloudy))
            * mix(0.80, 0.66, cloudy);
        let leaf = mix(lit.rgb, shaded, fill);
        // The display grade boosts chroma even when little skylight reaches
        // the lower canopy. Compress the strongest greens before that grade.
        let soften = green * ambient * mix(0.26, 0.42, cloudy) * (1.0 - 0.5 * direct);
        lit = vec4(mix(leaf, vec3(0.78, 0.98, 1.18) * luma(leaf), soften), lit.a);
    }
    // The debug view: the sun's or the sky's light alone, on white (`look_debug` 1 and 2; 3 to 5 are
    // the mist banks', `bank_march`).
    let debug = look_debug();
    if debug == 1u || debug == 2u {
        return vec4(select(LIGHT_ALL - LIGHT_SUN, LIGHT_SUN, debug == 1u), lit.a);
    }
    // 17: the texel's colour under white light of this pixel's brightness (is the albedo read right?);
    // 18: the colour times this pixel's light alone, no shine, sheen or light through (slate grout, 11-29).
    if debug == 17u || debug == 18u {
        return vec4(select(albedo.rgb * dot(light, vec3(0.2126, 0.7152, 0.0722)), albedo.rgb * light, debug == 18u), lit.a);
    }
    if debug == 15u || debug == 16u {
        let filtered = max(screen_shade_at(in.rel, true), 0.0);
        var first = max(screen_shade_at(in.rel, false), 0.0);
        if debug == 16u {
            first = screen_ao(in.rel, n);
        }
        let open = pow(1.0 - sqrt(1.0 - filtered), 2.0);
        return vec4(clamp((1.0 - first) * 8.0, 0.0, 1.0), clamp((1.0 - filtered) * 8.0, 0.0, 1.0), 1.0 - open, lit.a);
    }
    // 7: where the sun's light is cut: r the clouds' shadow here, g 1 on distant terrain (`fs_lod`),
    // b the sun map's coverage where the map was asked (`SHADOW_DEBUG`).
    // 8: the weather's values about the player: r its snow cover, g its snowing, b the puddles.
    // 9: where the clouds' shadow map is read for this point: rg its uv, b 1 past the map.
    if debug == 9u {
        let uv = cloud_shadow_uv(in.rel);
        let past = select(0.0, 1.0, any(uv < vec2(0.0)) || any(uv > vec2(1.0)));
        return vec4(clamp(uv, vec2(0.0), vec2(1.0)), past, lit.a);
    }
    if debug == 8u {
        return vec4(clamp(scene.ground.x, 0.0, 1.0), clamp(scene.ground.y, 0.0, 1.0), clamp(scene.canopy.z, 0.0, 1.0), lit.a);
    }
    if debug == 7u {
        return vec4(CLOUD_PX, select(0.0, 1.0, in.kind.y == 1u), SHADOW_DEBUG.x, lit.a);
    }
    // 19: the sun past the map's reach: r the sky light (`in.light.x`), g the mask it gives
    // (`sky_sun_mask`), b how far past the map this point is (0 inside, 1 the mask alone).
    // (It was 17, which the albedo view above always took first.)
    if debug == 19u {
        let reach = fantasy_opt(OPT_SHADOW_REACH);
        let past = select(0.0, smoothstep(reach * 0.8, reach + 16.0, in.dist), reach > 0.0);
        return vec4(in.light.x, sky_sun_mask_cs(in, CLOUD_PX), past, lit.a);
    }
    // Rain on the ground (`rain_on_ground`, look.wgsl: the path tracer's pixels take it too).
    FILM_SHARE = 1.0;
    var wet_n = n;
    var film = 0.0;
    var absorbed = 0.0;
    // Use the geometric face for exposure. A bevel at the edge of a
    // brick should not switch between wall runoff and a standing pool.
    let top = n0.y > 0.6;
    let porous_wall = mat.has && mat.porosity > 0.0 && mat.metal < 0.5
        && abs(n0.y) < 0.2 && in.glow == 0xffffffffu;
    if !DRY && !leafy && (top || porous_wall) && in.dist < 24.0
        && fantasy_opt(OPT_RAIN_DARK) < 0.5 && !in_liquid() {
        let near = 1.0 - smoothstep(12.0, 24.0, in.dist);
        if top {
            let exposure = rain_fog_at(in.pos.y) * smoothstep(0.9, 1.0, in.light.x) * (1.0 - snow);
            if !remix_rain_on() &&
                max(local_rain(), max(ground_wet(), scene.canopy.z)) > 0.0 {
                var layer = WaterLayer(0.0, 0.0, 0.0, 0.0);
                if exposure > 0.0 {
                    layer = water_layer(in, mat, exposure, n0.y);
                }
                absorbed = layer.darkening * near;
                FILM_SHARE = mix(1.0, layer.coverage, near);
                FILM_FINISH = mix(rain_smooth(in.light.x, in.pos), layer.finish, near);
                film = FILM_FINISH;
                // The meniscus rises over fine bumps, with no change to
                // dry texels. Only active rainfall excites the water.
                let blur = clamp(MAT_NVAR * 4.0, 0.0, 0.62);
                let level = near * mix(film * (0.14 + 0.65 * blur), 0.93, layer.filled);
                wet_n = normalize(mix(n, n0, level));
                let strength = local_rain() * layer.filled * (1.0 - smoothstep(4.0, 9.0, in.dist));
                if strength > 0.001 {
                    let ripple = film_rings(g.cam_frac.xz + in.rel.xz, in.dist) * strength;
                    wet_n = normalize(wet_n + vec3(ripple.x, 0.0, ripple.y));
                }
            }
        } else if !remix_rain_on() && in.light.x > 0.82 {
            // Windward faces catch oblique rain. Retained moisture
            // decays independently of gust direction once the rain stops.
            let facing = clamp(-dot(wind_now(), n0.xz) * 0.14, 0.0, 1.0);
            let rain = local_rain() * (0.24 + 0.76 * facing);
            let retained = mix(ground_wet(), sqrt(ground_wet()), mat.porosity);
            let damp = max(rain, 0.40 * retained) * rain_fog_at(in.pos.y)
                * smoothstep(0.82, 1.0, in.light.x) * near * (1.0 - snow);
            absorbed = damp * (0.21 + 0.44 * mat.porosity);
            FILM_SHARE = 1.0 - damp * mat.porosity * 0.76;
            film = damp * (1.0 - mat.porosity) * 0.35;
            FILM_FINISH = mix(rain_smooth(in.light.x, in.pos), film, near);
        }
    }
    // A coating near a blocker sees less of the sky.
    if film > 0.0 {
        FILM_SHARE *= mix(0.36, 1.0, contact);
        FILM_NORMAL = wet_n;
    }
    if dot(grain, grain) > 0.5 && snow < 1.0 {
        let sheen = wood_sheen(in, mat, n, grain, light, lamps_mask, max(film, absorbed));
        lit = vec4(lit.rgb + sheen * sqrt(max(albedo.rgb, vec3(0.0))) * (1.0 - snow), lit.a);
    }
    let diffuse = lit.rgb * (1.0 - absorbed);
    let wet = rain_surface(diffuse, wet_n, in.rel, in.pos, in.light.x, leafy, film_finish(in));
    lit = vec4(mix(diffuse, wet, FILM_SHARE), lit.a);
    // An exposed water film and the dry surface share one lamp loop.
    // No second local highlight over a traced reflection or a light source.
    let dry_spec = mat.has && mat.smoothness > 0.0 && in.glow == 0xffffffffu
        && scene.rt.w < 0.5 && scene.rt.x < 1.5 && !leafy && !in_liquid();
    if (film > 0.0 || dry_spec) && in.dist < 14.0 {
        let finish = select(0.0, (1.0 - snow) * ao, dry_spec);
        lit = vec4(lit.rgb + lamp_sheen(in, wet_n, film, mat, lamps_mask, finish), lit.a);
    }
    if !leafy && fantasy_opt(OPT_RAIN_DARK) < 0.5 && !(land_from_sky() && slot_shader(in) == 0u && !mat.has) {
        lit = vec4(lit.rgb + rain_sun(in, wet_n) * FILM_SHARE, lit.a);
    }
    // The older sky retains its surface glow. The physical sky
    // scatters light from lamps and the hand in terrain_display.
    let glow = placed_in_fog(in.light.yzw * lamps_mask.placed, in.rel, in.pos, in.light.x);
    return vec4(lit.rgb + glow, lit.a);
}

// ---- plain (`scene.rt.x` 3: path traced with `core:pt_plain`) ----
//
// The surfaces the path tracer doesn't light again (past its reach, the far land, water and glass,
// plants) as the engine's own `world.wgsl` lights them with no pack: the texel times its tint, face
// shade, corner shade and the lightmap's curve, multiplied in sRGB values as vanilla does, then
// vanilla's fog (Distant Horizons' over the far land), with no snow, rain, materials, haze or
// `display`. The pack's look round the plain traced land made the frame greyer and darker than
// raster without the pack.

fn plain_srgb_encode(l: vec3<f32>) -> vec3<f32> {
    let c = max(l, vec3(0.0));
    return select(1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3(0.0031308));
}

fn plain_srgb_decode(s: vec3<f32>) -> vec3<f32> {
    let c = max(s, vec3(0.0));
    return select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
}

// The engine's `plain_fog`: vanilla's fog, and with distant terrain Distant Horizons' instead.
fn plain_fog_at(dist: f32) -> f32 {
    if test_air_off() && open_sky() {
        return 0.0;
    }
    let fog = fog_amount(dist, scene.params.x, scene.params.y);
    let near = f32(g.extra.w & 0x7FFFFFu) * 16.0;
    if abs(scene.params.x - 0.6 * scene.params.y) > 0.5 || near <= 0.0 || scene.params.y <= near {
        return fog;
    }
    let k = 2.5 * clamp((dist / scene.params.y - 0.4) / 0.6, 0.0, 1.0);
    return 1.0 - exp(-k * k);
}

fn plain_fogged(c: vec3<f32>, f: f32) -> vec3<f32> {
    if f <= 0.0 {
        return c;
    }
    return plain_srgb_decode(mix(plain_srgb_encode(c), plain_srgb_encode(scene.fog_color.rgb), f));
}

// The light on the surface in sRGB values, without its tint: face shade, corner shade `ao` and the
// lightmap (the engine's vertex colour times its lightmap, the tint left to `plain_lit`).
fn plain_light(in: VOut, ao: f32) -> vec3<f32> {
    let lit = lightmap(in.light, scene.params.z, scene.light.x, scene.light.y, scene.light.w, scene.environment.x);
    return normal_shade(normalize(in.normal)) * ao * min(vec3(1.0), lit + lightning_ground(scene, in.rel, in.light.x));
}

// The engine's `shade_unfogged`. The tint is the biome's in sRGB values (white under an overlay,
// which `with_overlay` tinted already).
fn plain_lit(in: VOut, albedo: vec4<f32>, ao: f32) -> vec4<f32> {
    var light = select(in.tint, vec3(1.0), in.overlay != 0u) * plain_light(in, ao);
    if in.glow != 0xffffffffu {
        let e = textureSampleLevel(textures[in.glow], nearest_clamp, in.uv, 0.0).r;
        light = max(light, in.tint * e);
    }
    if slot_shader(in) == 0u {
        return vec4(plain_srgb_decode(plain_srgb_encode(albedo.rgb) * light), albedo.a);
    }
    return block_shade(slot_shader(in), BlockPixel(in.uv, albedo, pow(light, vec3(2.2)), in.pos, scene.params.w));
}

// The engine's `shade`: lit, then fogged.
fn plain_shade(in: VOut, albedo: vec4<f32>, ao: f32) -> vec4<f32> {
    let lit = plain_lit(in, albedo, ao);
    return vec4(plain_fogged(lit.rgb, plain_fog_at(in.dist)), lit.a);
}

// The engine's `far_water`: the water at its alpha over a dark sea floor, mixed in gamma, fogged.
// Our far tiles don't carry the floor's depth, so it is the engine's bed for an unknown depth.
fn plain_far_water(in: VOut, albedo: vec4<f32>, ao: f32) -> vec3<f32> {
    let lit = plain_lit(in, vec4(albedo.rgb, 1.0), ao).rgb;
    let bed = 0.15 * plain_light(in, ao);
    let water = pow(mix(bed, pow(lit, vec3(1.0 / 2.2)), albedo.a), vec3(2.2));
    return plain_fogged(water, plain_fog_at(in.dist));
}

// The engine's `fs_translucent`: water over what was drawn before it (`scene.behind`), mixed in gamma
// as vanilla's screen mixes it, glass blended as it is; then the clouds' air before it.
fn plain_translucent(in: VOut) -> vec4<f32> {
    let albedo = translucent_albedo(in);
    var lit = plain_shade(in, albedo, in.ao);
    if in.kind.x == TINT_WATER && scene.behind.z > 0.5 {
        let px = vec2<i32>(in.clip.xy);
        if textureLoad(textures[u32(scene.behind.y)], px, 0).r <= 0.0 {
            lit = vec4(plain_far_water(in, albedo, in.ao), 1.0);
        } else {
            let under = pow(max(textureLoad(textures[u32(scene.behind.x)], px, 0).rgb, vec3(0.0)), vec3(1.0 / 2.2));
            let mixed = mix(under, pow(max(lit.rgb, vec3(0.0)), vec3(1.0 / 2.2)), lit.a);
            lit = vec4(pow(mixed, vec3(2.2)), 1.0);
        }
    }
    return through_cloud(lit, in.rel, scene);
}

// The material at this pixel: none for distant terrain, plants, models and far off (from 96 blocks).
fn shade_mat(in: VOut, albedo: vec3<f32>) -> Mat {
    if in.dist > 96.0 || in.kind.y != 0u || in.kind.z != 0u || slot_shader(in) != 0u {
        return mat_none();
    }
    // Where the entry placed the texel (`mat_place`: parallax's shifted texel, the albedo's mip),
    // else the face's own texel at full size.
    var m: Mat;
    if MAT_LOD >= 0.0 {
        m = mat_at_lod(in.layer, MAT_UV, MAT_LOD, albedo);
    } else {
        m = mat_at(in.layer, fract(in.uv), albedo);
    }
    // The settings (`base:mat_normals`, `base:mat_specular`): off, the faces flat and unshaded by
    // the map, or every texel rough stone (no shine, as a texture without maps).
    // Sharp parallax's side, its weight the vector's length.
    let wk = length(POM_WALL);
    if wk > 0.0 {
        m.n = normalize(mix(m.n, POM_WALL / wk, wk));
    }
    if fantasy_opt(OPT_MAT_NORMALS) < 0.5 {
        m.n = vec3(0.0, 0.0, 1.0);
        m.ao = 1.0;
    }
    if fantasy_opt(OPT_MAT_SPECULAR) < 0.5 {
        m.has = false;
        m.metal = 0.0;
        m.f0 = vec3(0.04);
        m.rough = 1.0;
        m.smoothness = 0.0;
    }
    return m;
}

// ---- material placement and parallax occlusion (notes/crew/plans/material-maps.md) ----

// The texel the material maps are read at and its mip level (-1: not placed, `shade_mat` reads
// the face's own at full size), and the sun's share the texture's own relief lets through
// (parallax self-shadowing), which `sun_shadow` multiplies in.
var<private> MAT_UV: vec2<f32> = vec2(0.0);
var<private> MAT_LOD: f32 = -1.0;
var<private> POM_SUN: f32 = 1.0;

// Reuse the eye ray's hit for the sun and matched nearby lamps. Tangents
// convert a world-space direction to UV travel per unit of height.
struct ReliefHit {
    ni: u32,
    uv: vec2<f32>,
    lod: f32,
    u: vec3<f32>,
    v: vec3<f32>,
    recess: f32,
    strength: f32,
}
var<private> RELIEF_HIT: ReliefHit;

fn relief_visibility(n: vec3<f32>, l: vec3<f32>, taps: i32, softness: f32) -> f32 {
    let hit = RELIEF_HIT;
    let cosine = dot(n, l);
    if hit.strength <= 0.0 || cosine <= 0.02 {
        return 1.0;
    }
    let travel = vec2(dot(l, hit.u), dot(l, hit.v)) / max(cosine, 0.14);
    // Use the largest blocker, so a wider sampling budget refines the
    // horizon without repeatedly darkening the very same occluder.
    var blocked = 0.0;
    for (var i = 1; i <= rolled(8); i++) {
        if i > taps { break; }
        let rise = hit.recess * f32(i) / f32(taps + 1);
        let uv = pom_wrap(hit.uv + travel * rise);
        let h = mat_height(hit.ni, uv, hit.lod);
        let excess = h - (1.0 - hit.recess + rise);
        let width = 0.012 + softness * rise;
        blocked = max(blocked, smoothstep(0.005, 0.005 + width, excess));
        if blocked >= 1.0 { break; }
    }
    return 1.0 - blocked * hit.strength * smoothstep(0.02, 0.10, cosine);
}

fn lamp_relief(in: VOut, delta: vec3<f32>) -> f32 {
    if RELIEF_HIT.strength <= 0.0 || in.dist >= 10.0 {
        return 1.0;
    }
    let l = delta * inverseSqrt(max(dot(delta, delta), 0.001));
    let vis = relief_visibility(in.normal, l, 3, 0.55);
    return mix(1.0, vis, 0.76 * (1.0 - smoothstep(5.0, 10.0, in.dist)));
}
// Sharp parallax's wall (`base:mat_pom_sharp`): where the ray met a texel's side, that side's normal in
// the texture's frame (x along u, y along v, as `Mat.n`) times how much of it to take (by the step's
// size), which `shade_mat` blends into the map's; zero elsewhere.
var<private> POM_WALL: vec3<f32> = vec3(0.0);
// The mapped normal's change across the pixel (Tokuyoshi and Kaplanyan 2021, geometric specular
// anti-aliasing: 2 x 0.25 x (|dn/dx|^2 + |dn/dy|^2), at most 0.18), added to the highlight's
// alpha^2 in `mat_shine`: bevels a pixel or less wide (the iron block's edges) sparkled.
var<private> MAT_NVAR: f32 = 0.0;
var<private> MAT_UV_SHARP: vec2<f32> = vec2(0.0);

// The parallax level (`base:mat_pom`): 0 off, 1 low, 2 high, 3 ultra.
fn pom_level() -> u32 {
    return mat_pom_level();
}

// How far out parallax runs at `level` (blocks): full to 60 % of it, faded to flat at it.
fn pom_far(level: u32) -> f32 {
    return select(select(16.0, 24.0, level >= 2u), 32.0, level >= 3u);
}

// Back into the face's tile: the textures are never tiled (clamped samplers), so a ray that
// leaves a block's face wraps round to its other side, as a run of the same block continues.
fn pom_wrap(uv: vec2<f32>) -> vec2<f32> {
    return select(uv, fract(uv), (uv < vec2(0.0)) | (uv > vec2(1.0)));
}

// Each smooth parallax ray keeps its last four heights through the
// march and refinement. The interpolation weights still change every
// step. Filter in f32 to keep steep bevels smooth at grazing angles.
struct PomFootprint {
    cell: vec2<i32>,
    heights: vec4<f32>,
}

fn pom_heights(ni: u32, cell: vec2<i32>, dims: vec2<i32>) -> vec4<f32> {
    let b = cell + vec2(1);
    if all(cell >= vec2(0)) && all(b < dims) {
        // A gather centred between the four texels returns BL, BR, TR, TL.
        return textureGather(3, textures[ni], nearest_clamp, vec2<f32>(b) / vec2<f32>(dims)).wzxy;
    }
    // pom_wrap limits uv to [0, 1]. At a tile edge the sampler
    // clamps, so fetch the wrapped pair on each axis explicitly.
    let a = select(cell, dims - vec2(1), cell < vec2(0));
    let z = select(b, vec2(0), b >= dims);
    return vec4(textureLoad(textures[ni], a, 0).a,
                textureLoad(textures[ni], vec2(z.x, a.y), 0).a,
                textureLoad(textures[ni], vec2(a.x, z.y), 0).a,
                textureLoad(textures[ni], z, 0).a);
}

fn pom_height(ni: u32, uv: vec2<f32>, lod: f32, dims: vec2<i32>, cache: ptr<function, PomFootprint>) -> f32 {
    if lod >= 1.0 {
        return mat_height(ni, uv, lod);
    }
    let p = uv * vec2<f32>(dims) - 0.5;
    let cell = vec2<i32>(floor(p));
    if any(cell != (*cache).cell) {
        (*cache).cell = cell;
        (*cache).heights = pom_heights(ni, cell, dims);
    }
    let f = p - floor(p);
    let h00 = (*cache).heights.x;
    let h10 = (*cache).heights.y;
    let h01 = (*cache).heights.z;
    let h11 = (*cache).heights.w;
    let top = pom_step_mix(h00, h10, f.x);
    let bottom = pom_step_mix(h01, h11, f.x);
    // Down the cell: steep where either column jumps.
    let fy = select(f.y, pom_steep(f.y), max(abs(h01 - h00), abs(h11 - h10)) >= POM_JUMP);
    return mix(top, bottom, fy);
}

// A hard jump between two neighbouring texels' heights (`assets::mat_mips` counts a change of 24 of
// 255 as big): blended over a whole texel, bilinear, a rivet's one-texel step became a diagonal ramp
// whose corners the march at a grazing view stretched into saw teeth along the iron's rivets and
// frame (mm9-mm13a; the step count and full-precision heights didn't touch them). Such a pair is
// blended over the middle quarter of the texel instead, nearly a wall, and still continuous (the
// march's refinement finds it); the bevels' gentle changes keep the bilinear ramp.
const POM_JUMP: f32 = 24.0 / 255.0;
fn pom_steep(f: f32) -> f32 {
    return clamp((f - 0.5) * 4.0 + 0.5, 0.0, 1.0);
}
fn pom_step_mix(a: f32, b: f32, f: f32) -> f32 {
    return mix(a, b, select(f, pom_steep(f), abs(b - a) >= POM_JUMP));
}

// The texture coordinate this pixel sees through its texture's relief (parallax occlusion
// mapping, Tatarchuk 2006; packs' method: Complementary's `pomEffects`, Null's Shrimple): the
// view ray marched down the height map (LabPBR `_n` alpha: 1 the face, 0 a quarter block in) until
// it passes under it, the hit refined between the last two steps, wrapped within the tile
// (`pom_wrap`), and from High the sun's ray walked back up from there for the texels' own shadow
// (`POM_SUN`). Cubes' faces, opaque and see-through (ice, glass; not water), with a height that
// has depth (`mat_relief`), near the camera. Its derivatives first (uniform control flow).
fn pom_uv(in: VOut, du: vec2<f32>, dv: vec2<f32>) -> vec2<f32> {
    let dp1 = dpdx(in.rel);
    let dp2 = dpdy(in.rel);
    let du1 = dpdx(in.uv);
    let du2 = dpdy(in.uv);
    let level = pom_level();
    let far = pom_far(level);
    if level == 0u || scene.rt.x > 2.5 || in.dist > far || in.kind.y != 0u || in.kind.z != 0u || slot_shader(in) != 0u || in.kind.x == TINT_WATER {
        return in.uv;
    }
    let ni = mat_relief(in.layer);
    if ni == 0xffffffffu {
        return in.uv;
    }
    // The face's frame: world blocks per unit of u and of v (the cotangent frame).
    let det = du1.x * du2.y - du2.x * du1.y;
    if abs(det) < 1e-14 {
        return in.uv;
    }
    let t = (dp1 * du2.y - dp2 * du1.y) / det;
    let b = (dp2 * du1.x - dp1 * du2.x) / det;
    let n = normalize(in.normal);
    let d = normalize(in.rel);
    let cos_v = -dot(d, n);
    if cos_v <= 0.02 {
        return in.uv;
    }
    let fade = smoothstep(far * 0.6, far, in.dist);
    // The depth at height 0 (blocks): LabPBR's quarter block times `base:mat_pom_depth`.
    // Relief also fades out at near-grazing angles, where long rays tore the tiles (mm3 shots).
    // Bound the lateral travel smoothly at grazing angles. Keep the
    // colour, normal and material maps on the same displaced coordinate.
    let graze = smoothstep(0.045, 0.26, cos_v);
    var depth = 0.25 * look_opt(OPT_MAT_POM_DEPTH, 1.0) * (1.0 - fade) * graze;
    // Framed lights have a shallow inset. Deep repeating relief wraps the
    // bright panel around the corner as the camera passes the lantern.
    if in.glow != 0xffffffffu {
        let edge = min(in.uv, vec2(1.0) - in.uv);
        depth = min(depth, 1.0 / max(in.size, 32.0)) * smoothstep(0.0, 0.15, min(edge.x, edge.y));
    }
    // Along the view ray, uv per block of depth; the full depth's offset (grazing capped at
    // about 2.9x depth: 5x tore iron and slate edges).
    let tdir = vec2(dot(d, t) / max(dot(t, t), 1e-8), dot(d, b) / max(dot(b, b), 1e-8));
    let span = tdir * depth * inverseSqrt(0.10 + 0.90 * cos_v * cos_v);
    let lod = mat_lod(in.size, du, dv);
    // More steps where the ray is long (grazing), Tatarchuk's rule, and for the smooth march at
    // least two a texel it crosses at the mip (up to twice the level's count): a rivet's top
    // (255 among 116-135 on the iron, half the depth in one texel) is under a texel wide where the
    // ray skims it, so steps a texel apart caught it in some pixels and missed it in their
    // neighbours, its edge a saw-tooth (mm8, mm9).
    let top = f32(select(select(16u, 32u, level >= 2u), 64u, level >= 3u));
    let texels = length(span * in.size / exp2(lod));
    let steps = max(max(mix(top, top * 0.5, cos_v), min(2.0 * texels, 2.0 * top)), 4.0);
    let step = 1.0 / steps;
    var f = 0.0;
    var h_prev = 1.0;
    var f_hit = -1.0;
    // Sharp (`base:mat_pom_sharp`, on as made): the height read texel by texel as the pixel art draws
    // it, the ray walked cell to cell across the texel grid at the mip (Amanatides and Woo's grid
    // walk; Complementary's and Shrimple's sharp parallax): each texel a flat-topped column, the hit
    // exact, on its top (the map's normal) or on its side (the side's normal, `POM_WALL`). Marched in
    // even steps, the side walls of pits and cracks came out as stacked slices (mm3 shots, 11-27).
    // 0 smooth, 1 auto (texel by texel where the texture's height is drawn in steps, `mat_stepped`;
    // smooth bevels, the iron's and slate's, marched smoothly: walked, they terraced, mm7), 2 always.
    let sharp = round(fantasy_opt(OPT_MAT_POM_SHARP));
    if sharp > 1.5 || (sharp > 0.5 && mat_stepped(in.layer)) {
        let li = floor(lod);
        let cells = max(in.size / exp2(li), 1.0);
        let p0 = in.uv * cells;
        let dd = span * cells;
        var cell = floor(p0);
        let sgn = vec2(select(-1.0, 1.0, dd.x >= 0.0), select(-1.0, 1.0, dd.y >= 0.0));
        let inv = vec2(select(1e30, 1.0 / abs(dd.x), abs(dd.x) > 1e-6), select(1e30, 1.0 / abs(dd.y), abs(dd.y) > 1e-6));
        var t_max = vec2(
            select(p0.x - cell.x, cell.x + 1.0 - p0.x, dd.x >= 0.0) * inv.x,
            select(p0.y - cell.y, cell.y + 1.0 - p0.y, dd.y >= 0.0) * inv.y,
        );
        var f_in = 0.0;
        var axis = -1;
        var h_last = 1.0;
        for (var i = 0; i < rolled(64); i++) {
            if f32(i) >= top {
                break;
            }
            let h = mat_height(ni, fract((cell + 0.5) / cells), li);
            let f_out = min(min(t_max.x, t_max.y), 1.0);
            if 1.0 - f_in <= h {
                // Below this texel's top as it came in: its side (or the face itself, first cell).
                f_hit = f_in;
                // The side's own normal by the step's size, blended into the map's: full from 1/8 of
                // the depth, none under 1/32, so a slope's small steps keep the map's normal (as
                // walls every texel edge of the slate's and iron's bevels showed as a dark ledge, mm6).
                let k = smoothstep(0.03125, 0.125, h - h_last);
                if axis == 0 {
                    POM_WALL = vec3(-sgn.x, 0.0, 0.0) * k;
                } else if axis == 1 {
                    POM_WALL = vec3(0.0, -sgn.y, 0.0) * k;
                }
                break;
            }
            if 1.0 - f_out <= h {
                f_hit = 1.0 - h;
                break;
            }
            if f_out >= 1.0 {
                break;
            }
            h_last = h;
            f_in = f_out;
            if t_max.x < t_max.y {
                cell.x += sgn.x;
                t_max.x += inv.x;
                axis = 0;
            } else {
                cell.y += sgn.y;
                t_max.y += inv.y;
                axis = 1;
            }
        }
        if f_hit < 0.0 {
            f_hit = 1.0;
        }
        // Inside the cell it met (on a side, the boundary would read either neighbour).
        let ph = clamp(p0 + dd * f_hit, cell + 0.002, cell + 0.998);
        f = -1.0;
        MAT_UV_SHARP = pom_wrap(ph / cells);
    }
    // Smooth: even steps down the ray, halved for a step after one where the height changed by more
    // than two steps' worth (a rivet's or bevel's edge, which even steps jumped over and drew as a
    // saw-tooth, mm8); the crossing then narrowed by halving the last step (3 times, 5 from High)
    // and placed between the two ends by their heights (the secant, from High).
    // -1 is a valid wrapped cell along either edge.
    var cache = PomFootprint(vec2(-2), vec4(0.0));
    var dims = vec2(0);
    if f >= 0.0 && lod < 1.0 {
        dims = vec2<i32>(textureDimensions(textures[ni], 0));
    }
    var st = step;
    for (var i = 0; i < rolled(192); i++) {
        if f < 0.0 {
            break;
        }
        if f32(i) >= steps * 1.5 || f >= 1.0 {
            break;
        }
        let fnext = min(f + st, 1.0);
        let h = pom_height(ni, pom_wrap(in.uv + span * fnext), lod, dims, &cache);
        if 1.0 - fnext <= h {
            var lo = f;
            var hi = fnext;
            var h_lo = h_prev;
            var h_hi = h;
            let halvings = select(3, 5, level >= 2u);
            for (var j = 0; j < rolled(5); j++) {
                if j >= halvings {
                    break;
                }
                let mid = 0.5 * (lo + hi);
                let hm = pom_height(ni, pom_wrap(in.uv + span * mid), lod, dims, &cache);
                if 1.0 - mid <= hm {
                    hi = mid;
                    h_hi = hm;
                } else {
                    lo = mid;
                    h_lo = hm;
                }
            }
            f_hit = hi;
            if level >= 2u {
                let a = (1.0 - lo) - h_lo;
                let c = h_hi - (1.0 - hi);
                f_hit = lo + (hi - lo) * clamp(a / max(a + c, 1e-5), 0.0, 1.0);
            }
            break;
        }
        st = select(step, step * 0.5, abs(h - h_prev) > 2.0 * step);
        f = fnext;
        h_prev = h;
    }
    if f_hit < 0.0 {
        f_hit = 1.0;
    }
    let uv = select(pom_wrap(in.uv + span * f_hit), MAT_UV_SHARP, f < 0.0);
    // The texels' own shadow (High on): from the hit up toward the sun, the highest a texel stands
    // over the ray darkens it, softly (Complementary's 1 - 4 * rise per step).
    let l = light_dir();
    let cos_l = dot(l, n);
    if level >= 2u && f_hit > 0.005 && depth > 0.0 {
        let weight = smoothstep(0.005, 0.035, f_hit) * (1.0 - fade) * graze;
        RELIEF_HIT = ReliefHit(ni, uv, lod, t * (depth / max(dot(t, t), 1e-8)),
            b * (depth / max(dot(b, b), 1e-8)), f_hit, weight);
        POM_SUN = relief_visibility(n, l, select(4, 8, level >= 3u), 0.20);
    }
    // Deep texels out of the sun (`base:mat_pom_deep`), as Bliss's grout: its POM writes the hit's depth
    // (all_solid.fsh, gl_FragDepth) and its shadow lookup pushes the point out by its normal offset,
    // max(distance / 128, 0.05) blocks (Shadows.glsl, method only), so a texel deeper under the face than
    // that falls in the face's own shadow: black grout, lit tile tops, darker lower bevels, near the eye
    // only. Here the same depth test smoothly (no acne: Ronald's "match without" the blotch). Its sun's
    // highlight goes too (`sun_shadow` carries `POM_SUN`). The slate's tan grout, sl5 11-29.
    // 1: dark where the depth passes the offset, as Bliss's compare (no bias; its filter softens it about
    // it, the researcher's bliss_source_diff section 10), the offset capped at a block as Bliss's; 2: from
    // 0.6 of it (darker grout, a little on the tile tops; the first try).
    let deep = round(fantasy_opt(OPT_MAT_POM_DEEP));
    if cos_l > 0.0 && deep > 0.5 {
        let b = clamp(in.dist / 128.0, 0.05, 1.0);
        let z = f_hit * depth;
        POM_SUN *= 1.0 - select(smoothstep(b * 0.9, b * 1.1, z), smoothstep(b * 0.6, b * 0.95, z), deep > 1.5);
    }
    return uv;
}

// Where the material maps are read (`MAT_UV`, `MAT_LOD`): the sharpened texel `nuv` the albedo
// was read at, at its mip.
fn mat_place(in: VOut, nuv: vec2<f32>, du: vec2<f32>, dv: vec2<f32>) {
    MAT_UV = nuv;
    MAT_LOD = mat_lod(in.size, du, dv);
}

// What a mirror at `rel` (camera relative) shows along `r` (unit) with traced reflections
// (`core:rt_reflections`, `scene.rt.w`): the first surface the ray meets (`rt_hit`), in its texel and
// tint, lit as the world lights it (its sky and block light, its sun through one more ray where
// shadows are traced, the sky light standing in otherwise), veiled by the air over the whole way
// from the eye; else the sky that way.
// `cone`: the ray spread over a cone this wide (radians), a different way each frame for temporal
// anti-aliasing to average (`rt_cone`, at pixel `px`): a rippled or rough mirror's blur, where one
// sharp ray drew a skylight's grid as a hard zigzag across the pool (rtr3_rt).
fn traced_view(rel: vec3<f32>, r_in: vec3<f32>, blur: f32, cone: f32, px: vec2<f32>) -> vec3<f32> {
    var r = rt_cone(r_in, cone, px);
    if r.y < 0.0 && r_in.y >= 0.0 {
        r = r_in;
    }
    RT_GLASS_CLEAR = glass_remix();
    RT_ALPHA_EXACT = rt_alpha_exact();
    let h = rt_hit(rel, r, 384.0, blur);
    if !h.hit {
        return sky_color(r);
    }
    var albedo = h.albedo.rgb;
    if h.tint != 0u {
        albedo *= pow(tint_color(h.tint, h.biome, i32(floor(h.world.x)), i32(floor(h.world.z))), vec3(2.2));
    }
    var sun = smoothstep(0.75, 1.0, h.light.x);
    if scene.rt.x > 0.5 && dot(h.n, light_dir()) > 0.0 {
        sun = min(sun, dot(rt_sun(h.rel, h.n, light_dir(), false), vec3(1.0 / 3.0)));
    }
    // The night's blue (`display`) goes by this pixel's own sky share, which `light_on` sets for the
    // surface it lights: kept, or a lamp-lit wall mirroring the skylit glass overhead took the glass's
    // share and turned a periwinkle band at its own brightness (RT modes, hall at 23:00; w9_blueband,
    // 11-25; the path tracer keeps it the same way).
    let share = NIGHT_SKY_SHARE;
    let lit = albedo * light_on(h.n, h.light, sun, 1.0, h.world, h.rel);
    NIGHT_SKY_SHARE = share;
    return haze_lit(lit, normalize(rel) * (length(rel) + h.t), h.light.x);
}

// Schlick's Fresnel for reflectance `f0` at `cos_v`.
fn mat_fresnel(f0: vec3<f32>, cos_v: f32) -> vec3<f32> {
    return f0 + (vec3(1.0) - f0) * pow(1.0 - clamp(cos_v, 0.0, 1.0), 5.0);
}

// What a material adds on its own (`mat_at`): the sun's highlight (GGX, Smith's visibility),
// through the same shadow as the rest of the light, and what's round it mirrored by Fresnel: the
// sky, blurred toward the zenith's colour the rougher it is, where the sky is open above it; under a
// roof the room's own light (`light`, what falls on the surface) instead. The screen's reflections
// (`post/reflect.wgsl`) mirror what's nearby on top (`mirror_alpha`). A metal reflects in its own
// colour (its albedo as F0, as NVIDIA's RTX mod does): with LabPBR's copper F0 and a bright sky,
// the hall's copper columns came out pale lavender like glass (PC rsb_hall_rt0, 11-06).
// What of the lit colour `mat_shine`'s mirror leaves (1 where it only adds; Bliss's rule replaces).
var<private> MAT_SKY_KEEP: vec3<f32> = vec3(1.0);
fn mat_shine(in: VOut, m_in: Mat, n: vec3<f32>, albedo: vec3<f32>, light: vec3<f32>, ao: f32) -> vec3<f32> {
    var m = m_in;
    if m.metal > 0.5 {
        m.f0 = albedo;
    }
    let v = -normalize(in.rel);
    let l = light_dir();
    let h = normalize(v + l);
    let ndl = max(dot(n, l), 0.0);
    let ndv = max(dot(n, v), 1e-4);
    let ndh = max(dot(n, h), 0.0);
    let a = max(m.rough, 0.03);
    let a2 = min(a * a + MAT_NVAR, 1.0);
    let dd = ndh * ndh * (a2 - 1.0) + 1.0;
    let d = a2 / (3.14159265 * dd * dd);
    let vis = 0.5 / max(ndl * sqrt(ndv * ndv * (1.0 - a2) + a2) + ndv * sqrt(ndl * ndl * (1.0 - a2) + a2), 1e-4);
    let f = mat_fresnel(m.f0, max(dot(v, h), 0.0));
    var out = vec3(0.0);
    if ndl > 0.0 && scene.sun.w > 0.0 {
        let sun = palette().sun * light_strength() * sun_shadow_again();
        if look_opt(OPT_MAT_SUN_BLISS, 1.0) < 1.5 {
            // Bliss's sun on a mapped texel (`base:mat_sun_bliss` 1, default; specular.glsl's GGX and
            // LIGHTSOURCE_REFLECTION, composite1's call, method only): r = (1 - smoothness)^2 as ours, then
            // alpha^2 = r^2.5, its Schlick by exp2, visibility 1 / (LH^2 (1 - r^2.5 / 4) + r^2.5 / 4), on the
            // sun x shadow x n.l with the GGX's own n.l, x Sun_specular_Strength 10. As made (2): Smith's
            // visibility, alpha^2 = r^2, no x 10: the slate's bevels missed Bliss's sun glints (sl, 11-28).
            let ab = max(pow(m.rough, 2.5), 1e-4);
            let db = ndh * ndh * (ab - 1.0) + 1.0;
            let lh = clamp(dot(l, h), 0.0, 1.0);
            let fb = m.f0 + (vec3(1.0) - m.f0) * exp2((-5.55473 * lh - 6.98316) * lh);
            let k2 = 0.25 * ab;
            out = ab / (3.14159265 * db * db) / (lh * lh * (1.0 - k2) + k2) * fb * ndl * ndl * sun * 10.0;
        } else {
            out = min(d * vis, 60.0) * f * ndl * sun;
        }
    }
    let r = reflect(-v, n);
    // Rough surfaces integrate a wider, more occluded hemisphere.
    // Keep direct sun and traced hits independent of ambient occlusion.
    let spec_open = select(mix(1.0, ao, 0.28 + 0.72 * a), 1.0, scene.rt.w > 0.5);
    MAT_SKY_KEEP = vec3(1.0);
    // The dry dielectric's mirror share should approach zero smoothly
    // with roughness. The old binary cutoff reflected sharp clouds on
    // matte stone at grazing angles. Only the separate water layer
    // should recover those reflections when the joints fill.
    // (chiacraft, mac-shader-compile) Both ways ask the traced view at one place, after each one's own
    // sky and in the same order as before: Metal's compiler inlines every call, and the two calls
    // had been two copies of the whole traced view in the water and glass shaders.
    let bliss = look_opt(OPT_MAT_SKY_BLISS, 1.0) < 1.5;
    var gate = 0.0;
    var mirror = false;
    var sky = vec3(0.0);
    if bliss {
        gate = clamp((in.light.x - 0.8) * 7.0, 0.0, 1.0);
        let response = luma(m.f0) * (1.0 - m.rough * 1.3);
        if m.metal < 0.5 && scene.rt.w < 0.5 {
            gate *= smoothstep(0.003, 0.024, response) * (1.0 - smoothstep(0.17, 0.70, sqrt(a2)));
            mirror = gate > 0.0;
        } else {
            mirror = gate > 0.0 && response > 0.01;
        }
        if mirror {
            sky = sky_map_at(r);
        }
    } else {
        let sky_seen = mix(sky_color(r), sky_color(vec3(0.0, 1.0, 0.0)), clamp(m.rough * 2.0, 0.0, 1.0));
        let open = smoothstep(0.8, 1.0, in.light.x);
        sky = mix(light * 0.5, sky_seen, open * open);
    }
    // Traced (`scene.rt.w`): what really lies that way, the room or the hills, off the screen too;
    // the rougher, the more it gives way to the blurred guess above.
    if (!bliss || mirror) && scene.rt.w > 0.5 && m.rough < 0.5 && !pt_takes(in) {
        sky = mix(traced_view(in.rel + n * 0.01, r, m.rough * 6.0, 0.01 + m.rough * 0.5, in.clip.xy), sky, smoothstep(0.1, 0.5, m.rough));
    }
    if bliss {
        if mirror {
            let horizon_b = smoothstep(-0.05, 0.3, dot(r, normalize(in.normal)));
            let k = spec_open * gate * horizon_b * mat_fresnel(m.f0, ndv);
            MAT_SKY_KEEP = 1.0 - k;
            out += sky * k;
        }
        return out;
    }
    // A rough surface mirrors little (its lobe is spread over the whole sky's dimmer average).
    let gloss = 1.0 - clamp(m.rough * 1.6, 0.0, 0.85);
    // Only what the face itself looks out at: a normal map's tilt (a mortar joint's groove) turned the
    // mirrored ray toward the open sky behind the face, and stone bricks in the shade showed a bright
    // blue line at every vertical joint (rt-sun-shadows' crop of NVIDIA's cathedral, 11-06; its path
    // tracer has the same term).
    let horizon = smoothstep(-0.05, 0.3, dot(r, normalize(in.normal)));
    out += mat_fresnel(m.f0, ndv) * sky * gloss * horizon * spec_open;
    return out;
}

// Share the water film from shade_soft_lit with the opaque pass's
// reflection mask. The sky, lamp highlights and screen hits must agree
// about which parts of the stone are smooth enough to mirror.
var<private> FILM_SHARE: f32 = 1.0;
// Negative outside the near material path. All reflections on a
// wet surface must agree about how smooth its water layer is.
var<private> FILM_FINISH: f32 = -1.0;
fn film_finish(in: VOut) -> f32 {
    if FILM_FINISH >= 0.0 {
        return FILM_FINISH;
    }
    FILM_FINISH = rain_smooth(in.light.x, in.pos);
    return FILM_FINISH;
}

// Share the actual film normal with the screen reflection's Fresnel term.
var<private> FILM_NORMAL: vec3<f32> = vec3(0.0, 1.0, 0.0);

// A compact damped wave. Both the leading crest and the return
// trough fade before the next strike, with zero slope at the centre.
fn strike_wave(d: f32, front: f32, width: f32) -> f32 {
    let x = (d - front) / width;
    return x * exp2(-1.6 * x * x);
}

fn film_rings(local: vec2<f32>, dist: f32) -> vec2<f32> {
    let origin = g.cam_cube.xz * 16;
    let cell_id = vec2<i32>(floor(local));
    let strike = rain_strike(origin + cell_id);
    let age = strike.age;
    var major = vec2(0.0);
    if age > 0.0 && age < 0.35 {
        let delta = fract(local) - 0.5 - strike.offset;
        let front = 0.76 * age;
        let envelope = smoothstep(0.0, 0.028, age) * (1.0 - smoothstep(0.08, 0.35, age));
        let width = 0.019 + 0.032 * age + 0.003 * dist;
        // The nearest possible block edge is 0.32 from the impact.
        let d = length(delta);
        if d < 0.315 {
            let lead = strike_wave(d, front, width);
            let echo = strike_wave(d, front - 0.066, width) * smoothstep(0.08, 0.14, age);
            major = delta / max(d, width) * (lead + 0.48 * echo) * (0.28 * strike.energy * envelope)
                * (1.0 - smoothstep(0.26, 0.315, d));
        }
    }
    // Smaller untracked strikes. Two cells per block keep the pattern
    // continuous as the camera origin shifts between cubes.
    let p = local * 2.0;
    let base = vec2<i32>(floor(p - 0.5));
    var slope = vec2(0.0);
    for (var i = 0; i < 4; i++) {
        let cell = base + vec2(i & 1, i >> 1u);
        let key = cell + origin * 2;
        let phase = cloud_hash(129u, key);
        let clock = scene.params.w * (1.15 + 0.7 * phase) + phase * 11.0;
        let age = fract(clock);
        let seed = u32(floor(clock));
        let jitter = vec2(cloud_hash(seed, key), cloud_hash(seed + 941u, key));
        let offset = p - vec2<f32>(cell) - (0.33 + 0.34 * jitter);
        let d = length(offset);
        let x = d - 0.62 * age;
        let wave = x * exp2(-125.0 * x * x);
        let fade = smoothstep(0.0, 0.09, age) * (1.0 - smoothstep(0.2, 1.0, age));
        slope += offset / max(d, 0.04) * wave * fade * (1.0 - smoothstep(0.65, 0.79, d));
    }
    return major + slope * 1.75;
}

// Damp pores change diffuse colour before enough water accumulates
// to form a smooth interface. Puddles outlive the faster ground-wet
// channel. Both amounts use the engine's weather history, never frame age.
struct WaterLayer {
    darkening: f32,
    coverage: f32,
    finish: f32,
    filled: f32,
}

fn water_layer(in: VOut, mat: Mat, exposure: f32, slope: f32) -> WaterLayer {
    let soil = in.kind.x == TINT_GRASS;
    let pores = clamp(select(select(0.25, 0.92, soil), mat.porosity, mat.has), 0.0, 1.0);
    let polish = select(0.18, mat.smoothness, mat.has);
    let stored = clamp(scene.canopy.z, 0.0, 1.0);
    let rain = local_rain();
    let damp = ground_wet();
    let saturation = mix(damp, sqrt(damp), pores);
    let absorbed = exposure * max(saturation, rain * (0.48 + 0.32 * pores));

    // A shared water line crosses recessed joints before the raised
    // surfaces. Work in LabPBR height units, independent of painted AO.
    let p = in.pos.xz;
    let basin = fire_noise2(p * 0.84, 137u);
    let grit = fire_noise2(p * 5.8, 139u) * (1.0 - smoothstep(5.0, 13.0, in.dist));
    let recess = select(0.0, smoothstep(0.006, 0.100, 1.0 - mat.height), mat.has);
    let flat = smoothstep(0.84, 0.995, slope);
    let supply = exposure * min(1.0, 0.26 * rain + 0.28 * damp + 0.86 * stored);
    // Local drainage caps the head on rough crowns even in sustained
    // rain. Joints share the same water level and fill before the stone.
    let crown = (1.0 - recess) * (1.0 - polish);
    let line = supply * (1.0 - 0.29 * crown) + 0.36 * basin + 0.055 * grit
        + 0.45 * recess - 0.28 * pores;
    let filled = flat * smoothstep(0.045, 0.34, supply) * smoothstep(0.38, 0.83, line);
    let skin = exposure * max(rain, damp * damp * 0.55);
    let coat = skin * (0.54 - 0.36 * pores + 0.15 * polish);
    let coverage = mix(coat, 0.99, filled);
    let finish = mix(skin * mix(0.44, 0.90, polish), 0.97, filled);
    let stain = max(absorbed, filled) * (0.13 + 0.43 * pores) * (1.0 - mat.metal);
    return WaterLayer(stain, coverage, finish, filled);
}

struct LampFinish {
    dry: vec3<f32>,
    sharpness: f32,
    film: f32,
    gloss: f32,
}

fn lamp_lobe(to: vec3<f32>, mirror: vec3<f32>, n: vec3<f32>, coat: LampFinish) -> vec3<f32> {
    let d2 = max(0.01, dot(to, to));
    let l = to * inverseSqrt(d2);
    let cosine = clamp(dot(l, mirror), 0.0, 1.0);
    let facing = max(0.0, dot(l, n));
    let base = coat.dry * exp2((cosine - 1.0) * coat.sharpness);
    var water = 0.0;
    if coat.film > 0.0 {
        let lateral = dot(l, cross(n, mirror));
        // Broaden along the view at grazing angles. Preserve a
        // narrower cross-streak across a continuous water film.
        let spread = (1.0 - cosine) * 0.48 + lateral * lateral * 1.24;
        // Resolve a narrow reflection inside the wet highlight. The
        // moving film normal steers it away from individual wave crests.
        let core = exp2(-spread * coat.gloss * 5.4);
        let skirt = exp2(-spread * coat.gloss * 0.48);
        // A broader reflection spreads the finite lamp over more area.
        let focus = min(1.0, coat.gloss / 152.0);
        water = (2.65 * core * focus + 0.22 * skirt) * coat.film;
    }
    return (base + vec3(water)) * facing / (1.0 + d2 * 0.09);
}

fn lamp_sheen(in: VOut, n: vec3<f32>, film: f32, mat: Mat, lamps_mask: LampMask, finish: f32) -> vec3<f32> {
    let bulbs = min(4u, u32(local_lamp_count()));
    let level = max(in.light.y, max(in.light.z, in.light.w));
    let hand = max(scene.hand_light.r, max(scene.hand_light.g, scene.hand_light.b));
    if (bulbs == 0u || level < 0.2) && hand <= 0.0 {
        return vec3(0.0);
    }
    let mirror = reflect(normalize(in.rel), n);
    let ndv = clamp(dot(n, mirror), 0.0, 1.0);
    let wet = clamp(film * FILM_SHARE, 0.0, 1.0);
    let rough = sqrt(min(1.0, mat.rough * mat.rough + MAT_NVAR));
    let polish = 1.0 - rough;
    // Fade the dry lobe under standing water. Keep rough stone broad,
    // and preserve a conductor's coloured Fresnel response.
    let f = mat_fresnel(mat.f0, max(0.35, ndv));
    let dry = f * (finish * (1.0 - wet) * polish * (0.5 + 2.5 * polish));
    var coat = LampFinish(dry, 3.0 + 68.0 * polish * polish, 0.0, 0.0);
    if film > 0.0 {
        // Smooth puddles carry a continuous image of the lamp. Break
        // it up only on exposed rough peaks, fading fine grain early.
        let relief = fire_noise2(in.pos.xz * 13.0, 141u);
        let breakup = mix(1.0, smoothstep(-0.7, 0.36, relief),
            0.68 * (1.0 - wet) * (1.0 - smoothstep(3.0, 8.0, in.dist)));
        let grazing = 1.0 - ndv;
        // Same dielectric Fresnel as the reflected scene. Compress the
        // peak of the unresolved lamp so it retains colour at grazing.
        let g2 = grazing * grazing;
        let fresnel = 0.02 + 0.98 * g2 * g2 * grazing;
        let gain = (0.62 + 4.0 * FILM_SHARE) * (0.48 + 1.88 * fresnel / (0.26 + fresnel));
        let finish_gloss = select(1.0, mix(0.42, 1.35, polish), mat.has);
        coat.gloss = mix(39.0 * finish_gloss, 152.0, wet);
        coat.film = wet * gain * breakup;
    }
    var sheen = vec3(0.0);
    if hand > 0.0 {
        sheen = lamps_mask.held * bliss_block_light(bliss_held_light(in.rel)) * lamp_lobe(scene.hand.xyz - in.rel, mirror, n, coat);
    }
    if level > 0.2 && bulbs > 0u {
        var peak = vec3(0.0);
        var total = vec3(0.0);
        for (var i = 0u; i < bulbs; i++) {
            let f = local_lamp(i);
            let to = f.xyz - in.rel;
            let predicted = floor(f.w) - dot(abs(to), vec3(1.0));
            let match_k = 1.0 - smoothstep(1.0, 4.0, abs(predicted - level * 15.0));
            let weight = lamp_weight(i) * lamps_mask.sheen[i];
            if weight * match_k <= 0.0 || dot(to, n) <= 0.0 {
                continue;
            }
            let reflected = weight * match_k * lamp_lobe(to, mirror, n, coat);
            peak = max(peak, reflected);
            total += reflected;
        }
        if any(peak > vec3(0.0)) {
            // Use the local light's hue but avoid attenuating its reflection
            // a second time by the diffuse lightmap's distance falloff.
            // The baked colour at the receiver has lost more blue and
            // green than the reflection of the lamp glass itself.
            let hue = in.light.yzw / level;
            let water = smoothstep(0.0, 0.48, film);
            let source = mix(hue, sqrt(hue), 0.83 * water) * mix(level, max(level, 0.94), water);
            // Keep the dry response. On standing water blend overlapping
            // lamps without summing their full diffuse light a second time.
            let reflected = peak + (total - peak) * (0.55 * wet);
            sheen += bliss_block_light(source) * reflected * smoothstep(0.2, 0.36, level);
        }
    }
    return sheen * (1.0 - smoothstep(9.0, 14.0, in.dist));
}

// Bliss's rain's sun on the wet ground (`rain_on_ground`'s smoothness, look.wgsl): GGX with
// Smith's visibility at F0 0.02, its roughness (1 - smoothness)^2, so the highlight sharpens as the
// rain strengthens; through the sun's shadow. Faded in over the first fifth of the wetness, where
// a nearly rough lobe would only add a grey sheen (a face without maps has no highlight dry).
fn rain_sun(in: VOut, n: vec3<f32>) -> vec3<f32> {
    let w = film_finish(in);
    if w <= 0.0 || scene.sun.w <= 0.0 {
        return vec3(0.0);
    }
    let v = -normalize(in.rel);
    let l = light_dir();
    let ndl = max(dot(n, l), 0.0);
    if ndl <= 0.0 {
        return vec3(0.0);
    }
    let h = normalize(v + l);
    let ndv = max(dot(n, v), 1e-4);
    let ndh = max(dot(n, h), 0.0);
    let a = max((1.0 - w) * (1.0 - w), 0.02);
    let a2 = a * a;
    let dd = ndh * ndh * (a2 - 1.0) + 1.0;
    let d = a2 / (3.14159265 * dd * dd);
    let vis = 0.5 / max(ndl * sqrt(ndv * ndv * (1.0 - a2) + a2) + ndv * sqrt(ndl * ndl * (1.0 - a2) + a2), 1e-4);
    let f = 0.02 + 0.98 * pow(1.0 - max(dot(v, h), 0.0), 5.0);
    let sun = palette().sun * light_strength() * sun_shadow_again();
    return min(d * vis, 60.0) * f * ndl * sun * smoothstep(0.0, 0.2, w);
}

// With Bliss's rain and `base:look_rain_mirror`, the wet ground's share for the screen's
// reflections (minus its Fresnel, as a smooth material's, `mirror_alpha`): HDR world only.
fn rain_mirror_alpha(in: VOut) -> f32 {
    if scene.frame.x < 0.5 || fantasy_opt(OPT_RAIN_DARK) >= 0.5 || fantasy_opt(OPT_RAIN_MIRROR) < 0.5 {
        return 0.0;
    }
    let w = film_finish(in);
    // Not leaves and plants: their holes and crossed quads trace as broken mirrors.
    if w <= 0.0 || in.kind.z != 0u || in.kind.x == TINT_FOLIAGE {
        return 0.0;
    }
    let normal = normalize(FILM_NORMAL);
    let ndv = clamp(dot(normal, -normalize(in.rel)), 0.0, 1.0);
    let f = 0.02 + 0.98 * pow(1.0 - ndv, 5.0);
    let gloss = 1.0 - clamp((1.0 - w) * (1.0 - w) * 1.6, 0.0, 0.85);
    // Taper the vertical faces too, as the sky reflection does.
    let slope = clamp(0.5 + 0.5 * in.normal.y, 0.0, 1.0);
    return -f * gloss * FILM_SHARE * slope * smoothstep(0.42, 0.9, w);
}

// Light that comes through a subsurface material (LabPBR `_s` blue over 64: blue ice, wax, the
// leaves of packs that set it): the day's sky and sun, scattered on its way through, in the
// material's own colour squared (deep blue for blue ice), the more the less sky reaches the face
// directly, so a tunnel through ice glows and its outside barely changes. A guess at thickness, not a
// trace: NVIDIA's showcase ice tunnel glowed deep blue where ours was grey (`notes/RTX_SHOWCASE.md`).
fn mat_through(in: VOut, m: Mat, albedo: vec3<f32>) -> vec3<f32> {
    if m.sss <= 0.0 || !mat_sss_on() {
        return vec3(0.0);
    }
    let day = smoothstep(-0.05, 0.25, scene.sun.w);
    let outside = sky_color(vec3(0.0, 1.0, 0.0)) * 0.6 + palette().sun * light_strength() * 0.25 * day;
    let hidden = 1.0 - 0.75 * smoothstep(0.3, 1.0, in.light.x);
    // In the face's own colour, its tint with it (a biome's leaf colour, `in.color`): untinted, a
    // leaf texture's grey came through beige. And a leaf cube only where the sky reaches it, as
    // `leaf_sss`: leaves have no thickness to hide light in, and in a room the sky never reached
    // (sky light 0) they glowed as untinted tan blots on black walls, the nave's stained-glass bays
    // (gap row 47 in raster, ptr42-44, 12-05). Ice keeps its glow where it hides the sky.
    let col = albedo * in.color;
    let open = select(1.0, smoothstep(0.4, 0.9, in.light.x), LEAF_CUBE);
    return col * col * m.sss * outside * hidden * open;
}

// The world image's alpha for an opaque pixel: SOLID_ALPHA, or for a smooth material (a polished
// floor, a metal, a glazed tile) minus how much it mirrors, which the screen's reflections then
// trace (`post/reflect.wgsl`; water writes its own positive share). Only with the HDR world, whose
// image keeps a negative alpha.
fn mirror_alpha(in: VOut, albedo: vec3<f32>, m: Mat) -> f32 {
    let wet = rain_mirror_alpha(in);
    if !m.has || scene.frame.x < 0.5 || m.smoothness <= 0.55 {
        return min(SOLID_ALPHA, wet);
    }
    let ndv = max(dot(normalize(in.normal), -normalize(in.rel)), 0.0);
    let f = mat_fresnel(select(m.f0, albedo, m.metal > 0.5), ndv);
    return min(-luma(f) * smoothstep(0.55, 0.9, m.smoothness), wet);
}

// ---- water ----

// The surface as heights (blocks): layers of smooth noise, each stretched into long crests and
// turned another 137.5° (the golden angle, so their grids never line up into a pattern), each
// sliding its own way at about 1.6 blocks a second, as Bliss builds its water (the idea, our code).
// No regular swells: two crossed sines made the repeating blobs Ronald found strange. Ripples a few
// blocks long, finer ones near a block; `detail` fades the finest out with distance (far off they
// only make moiré). A little higher in a strong wind.
fn wave_layer(p: vec2<f32>, t: f32, k: f32, cell: vec2<f32>, amp: f32) -> f32 {
    let a = k * 2.39996;
    let r = mat2x2<f32>(cos(a), sin(a), -sin(a), cos(a));
    let q = r * p;
    let along = vec2(1.6 * t, 0.0);
    let n = noise3(vec3((q - along) / cell, t * 0.08 + k * 17.0));
    return (n - 0.5) * amp;
}

fn wave_height(p: vec2<f32>, t: f32, detail: f32) -> f32 {
    let w = wind_now();
    let speed = length(w);
    // Advect crests without rotating distant water as wind turns.
    let q = mat2x2<f32>(0.8, -0.6, 0.6, 0.8) * (p - scene.weather_flow.xy * 0.08);
    var h = wave_layer(q, t, 0.0, vec2(6.0, 1.6), 0.10);
    h += wave_layer(q, t, 1.0, vec2(1.6, 6.0), 0.08);
    h += wave_layer(q, t, 2.0, vec2(3.2, 3.2), 0.07);
    // The finest ripples only where they show: past 56 blocks `detail` is 0 and their noise was
    // worked out for nothing, three times a pixel over all far water (Android port, 11-06).
    if detail > 0.0 {
        h += wave_layer(q, t * 1.3, 3.0, vec2(0.8, 0.8), 0.022) * detail;
    }
    return h * (0.7 + 0.3 * smoothstep(1.0, 8.0, speed));
}

// The surface's normal at `pos` (world) seen from `dist` blocks, per pixel. The slope is taken over
// a step that widens with distance, which smooths the far ripples away instead of letting them
// shimmer (Bliss's way), and flattens them a little more at a glancing look.
// Bliss's water height (waterBump.glsl's getWaterHeightmap, method only), where the land is lit
// from the physical sky: three taps of its smooth noise (`bc_b`, its texture's blue channel, cells
// 23.4 of its 512 texels), each turned by the golden angle from the one before, at tiles of 48 x 12,
// 12 x 48 and 32 x 32 blocks (cells about 2.2, 0.55 and 1.5 blocks), sliding 0.035 of a tile a
// second; a 600-block tile (cells 27 blocks) of the same noise, at least 0.1, shifts them by half
// itself and scales the sum / 60: calm patches and rough ones.
fn wave_bliss_height(samples: vec4<f32>) -> f32 {
    return (samples.x + samples.y + samples.z) / 60.0 * samples.w;
}
// The three normal taps move along one axis at a time. Reuse the four
// bc_value2 corners of the 600-block modulation field, interpolating at
// each tap's own coordinates. A step is at most 3.15 blocks, well below
// one cell (27.4 blocks). On a boundary only the next column or row is new.
fn wave_modulation(p: vec2<f32>, e: f32) -> vec3<f32> {
    let cell = 23.4 / 512.0;
    let q = p / 600.0 / cell;
    let next = (p + vec2(e)) / 600.0 / cell;
    let i = vec2<i32>(floor(q));
    let f = fract(vec4(q, next));
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash3(vec3(i, 11));
    let b = hash3(vec3(i + vec2(1, 0), 11));
    let c = hash3(vec3(i + vec2(0, 1), 11));
    let d = hash3(vec3(i + vec2(1, 1), 11));
    let low = mix(a, b, u.x);
    let high = mix(c, d, u.x);
    var x = mix(mix(a, b, u.z), mix(c, d, u.z), u.y);
    var z = mix(low, high, u.w);
    if i32(floor(next.x)) != i.x {
        x = mix(mix(b, hash3(vec3(i + vec2(2, 0), 11)), u.z),
                mix(d, hash3(vec3(i + vec2(2, 1), 11)), u.z), u.y);
    }
    if i32(floor(next.y)) != i.y {
        let row = mix(hash3(vec3(i + vec2(0, 2), 11)), hash3(vec3(i + vec2(1, 2), 11)), u.x);
        z = mix(high, row, u.w);
    }
    let values = vec3(mix(low, high, u.y), x, z);
    return clamp(0.5 + (values - 0.5) * 0.843, vec3(0.1), vec3(1.0));
}
// Its normal (getWaveNormal and the water's x 10, all_translucent.fsh): forward differences over a
// step of dist / 224 (at most 3) + 0.15, the slopes made ten times steeper.
fn wave_bliss_normal(pos: vec3<f32>, dist: f32) -> vec3<f32> {
    let t = scene.params.w;
    let e = min(dist / 224.0, 3.0) + 0.15;
    let large = wave_modulation(pos.xz, e);
    let h = wave_bliss_height(wave_taps(pos.xz, t, large.x));
    let dx = (wave_bliss_height(wave_taps(pos.xz + vec2(e, 0.0), t, large.y)) - h) / e;
    let dz = (wave_bliss_height(wave_taps(pos.xz + vec2(0.0, e), t, large.z)) - h) / e;
    let w = normalize(vec3(dx, dz, 1.0 - pow(abs(dx + dz), 2.0)));
    let b = w * 10.0 + vec3(0.0, 0.0, -9.0);
    return normalize(vec3(-b.x, b.z, -b.y));
}
// Bliss's water parallax (getParallaxDisplacement, method only): one step, the lookup slid back
// along the view's way across the surface by twice the wave's height x 16.5 (22 x 1.5 depth over
// 2 points) x the view's share along it.
fn wave_bliss_parallax(pos: vec3<f32>) -> vec3<f32> {
    let view = normalize(pos - scene.eye.xyz);
    let h = wave_bliss_height(wave_samples(pos.xz, scene.params.w)) * 2.0;
    return vec3(pos.x - h * view.x * 16.5, pos.y, pos.z - h * view.z * 16.5);
}
// How much of the sky the water mirrors by its sky light: Bliss's indoor gate (all_translucent's,
// method only) where the land is lit from the physical sky, (1 - (1 - min((lm - 0.6) x 3, 1))^0.5)^2,
// none under a roof; ours elsewhere, never under 0.15.
fn water_sky_gate(lm: f32) -> f32 {
    if land_from_sky() {
        let k = 1.0 - pow(1.0 - clamp((lm - 0.6) * 3.0, 0.0, 1.0), 0.5);
        return k * k;
    }
    return mix(0.15, 1.0, brightness_curve(lm));
}
fn wave_normal(pos: vec3<f32>, dist: f32, glance: f32) -> vec3<f32> {
    if land_from_sky() {
        let n = wave_bliss_normal(wave_bliss_parallax(pos), dist);
        // Keep the reflection stable at a low viewing angle without
        // damping the wind-driven swells. Both water meshes use this normal.
        return water_ripple_normal(n, pos.xz, normalize(scene.eye.xyz - pos), dist,
            scene.weather.xy, scene.weather_flow.xyz, scene.params.w);
    }
    let t = scene.params.w;
    let p = pos.xz;
    let detail = 1.0 - smoothstep(16.0, 56.0, dist);
    let e = 0.12 + min(dist / 200.0, 3.0);
    let h = wave_height(p, t, detail);
    let hx = wave_height(p + vec2(e, 0.0), t, detail);
    let hz = wave_height(p + vec2(0.0, e), t, detail);
    let k = mix(1.0, 0.5, smoothstep(24.0, 160.0, dist)) * mix(0.4, 1.0, smoothstep(0.05, 0.35, glance));
    let n = normalize(vec3(-(hx - h) / e * k, 1.0, -(hz - h) / e * k));
    return weather_chop(n, p, dist, wind_now(), scene.weather_flow.xy);
}

// How deep the water is under the surface at `pos` (world): blocks straight down to the first solid
// one, at most `WATER_PROBE` looked at (a few lookups per water pixel, nothing like a traced
// shadow). Deeper, or out where the client keeps no blocks (`solid_at` is false): deep.
const WATER_PROBE: i32 = 8;

fn water_depth(pos: vec3<f32>) -> f32 {
    let c = vec3<i32>(floor(pos - vec3(0.0, 0.05, 0.0)));
    for (var i = 0; i < WATER_PROBE; i++) {
        let b = c - vec3(0, i, 0);
        if solid_at(b) {
            return max(pos.y - f32(b.y + 1), 0.0);
        }
    }
    return f32(WATER_PROBE) + 2.0;
}

// How far `pos` on the surface is from land beside its block (blocks; 1 with none).
fn shore_distance(pos: vec3<f32>) -> f32 {
    let c = vec3<i32>(floor(pos - vec3(0.0, 0.05, 0.0)));
    let f = pos.xz - floor(pos.xz);
    // The widest foam band ends at 0.22 + 0.16 * noise, below
    // half a block. Only the nearer face on each axis can reach it.
    let edge = min(f, vec2(1.0) - f);
    let side = select(vec2(-1), vec2(1), f > vec2(0.5));
    var d = 1.0;
    if edge.x < 0.39 && solid_at(c + vec3(side.x, 0, 0)) {
        d = edge.x;
    }
    if edge.y < min(d, 0.39) && solid_at(c + vec3(0, 0, side.y)) {
        d = edge.y;
    }
    return d;
}

// The world copied before the water was drawn (`scene.behind`): its color (as it reached the screen)
// and where it is, camera relative, at screen position `uv`; w -1 where nothing was drawn.
fn behind_color(uv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(textures[u32(scene.behind.x)], linear_clamp, uv, 0.0).rgb;
}

fn behind_at(uv: vec2<f32>, size: vec2<f32>) -> vec4<f32> {
    let px = clamp(vec2<i32>(uv * size), vec2(0), vec2<i32>(size) - vec2(1));
    let d = textureLoad(textures[u32(scene.behind.y)], px, 0).r;
    if d <= 0.0 {
        return vec4(0.0, 0.0, 0.0, -1.0);
    }
    let p = scene.inv_view_proj * vec4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    return vec4(p.xyz / p.w, 1.0);
}

// How deep the water is under this surface pixel, from the blocks below (`water_depth`). The
// blocks are known only in a square about 112 blocks to each side of the camera (`solid_at`, the
// cubes within 7 of the camera's), and past it every water reads "deep": seen from high up, near
// water turned calm deep teal along a straight edge (the LOD worker's Mac views, 11-05). So the
// depth eases to "deep" over the square's last stretch, and the edge is a soft band instead.
// (Taking the depth from the bottom drawn behind instead showed dark stepped squares, a184e9e8.)
const PROBE_REACH: f32 = 112.0;

fn water_depth_seen(in: VOut) -> f32 {
    let out = max(abs(in.rel.x), abs(in.rel.z));
    if out >= PROBE_REACH - 8.0 {
        return f32(WATER_PROBE) + 2.0;
    }
    let probed = water_depth(in.pos);
    return mix(probed, f32(WATER_PROBE) + 2.0, smoothstep(PROBE_REACH - 40.0, PROBE_REACH - 8.0, out));
}

// Light playing on the bottom through the waves (`p` world xz): bright crossing lines that drift.
fn caustics(p: vec2<f32>) -> f32 {
    let t = scene.params.w;
    let q = p * 0.8;
    let a = 1.0 - abs(noise3(vec3(q.x + t * 0.25, t * 0.4, q.y)) * 2.0 - 1.0);
    let b = 1.0 - abs(noise3(vec3(q.x * 1.7 + 5.0, t * 0.55, q.y * 1.7 - t * 0.2)) * 2.0 - 1.0);
    return pow(a, 6.0) + 0.5 * pow(b, 8.0);
}

// The water's body lit as Bliss's (fogBehindTranslucent_pass's water march, method only), where the
// land is lit from the physical sky: its light scattered back between the surface and the floor,
// `way` blocks of water seen through. Two steps spaced 11^u along twice that way, at most 12 blocks,
// each lit by the sky's average with its clouds (the land's ambient, x Bliss's lightmap curve
// (1 - (1 - L)^0.5)^3 and its 0.3 v.y + 0.7) dimmed by the water above it, and by the land's sun
// through the surface's shadow, its fog's phase x 5 (`bank_phase`) and the water toward the sun (x
// 1.1); scattered by its dirt (0.24 x 0.7 / pi) and taken away again on the way out, each step
// summed in closed form. Its colour is the dirt's and the water's: a cyan-teal, bright toward the sun.
// Replaced on this path: the shallow teal, the navy deep, the biome tint, the texture's pattern, the
// grey mix and `water_body`.
// Water's colour (`base:look_water_style`, water-look 12-05; Ronald: today's water read dark
// grey-green and murky, he wants the clear, bright blue of Minecraft shader packs' water): the body
// (`water_body_bliss`) and the floor seen through it (`water_under`) take their medium here, per
// block: `eps`, how much of each colour is taken away (the water's own and its dirt's), `scatter`,
// how much light the water sends back. Style 0 is Bliss's, whose dirt (0.24 over every colour, a
// grey) is the murk. The others keep a little dirt only, so red goes first, the shallows show their
// floor and what the water sends back is blue (packs' clear water: absorption mostly red, little grey
// scatter; the method only, our numbers). 1 a clear sky blue, 2 a deep saturated blue, 3 turquoise
// shallows (`way`, blocks of water) into deep blue. `tint`: the biome's (`water_biome_tint`).
struct WaterMedium {
    eps: vec3<f32>,
    scatter: vec3<f32>,
}

fn water_medium(way: f32, tint: vec3<f32>) -> WaterMedium {
    let dirt = vec3(0.65, 0.85, 1.05);
    let s = water_style();
    if s == 1u {
        // Keep a cyan shelf over sunlit beds, fading toward blue in deep
        // channels. This changes only transmission and in-water scattering.
        let shelf = 1.0 - smoothstep(2.0, 12.0, way);
        let absorption = vec3(0.32, 0.086 - 0.030 * shelf, 0.052) + 0.045 * dirt;
        let scatter = vec3(0.0167, 0.037 + 0.009 * shelf, 0.046);
        return WaterMedium(absorption, scatter * tint);
    }
    if s == 2u {
        return WaterMedium(vec3(0.45, 0.15, 0.04) + 0.03 * dirt, 0.05 * vec3(0.22, 0.5, 1.0) * tint);
    }
    if s == 3u {
        let k = smoothstep(1.0, 8.0, way);
        let eps = mix(vec3(0.42, 0.045, 0.07), vec3(0.42, 0.12, 0.035), k) + 0.03 * dirt;
        return WaterMedium(eps, 0.06 * mix(vec3(0.25, 1.0, 0.85), vec3(0.22, 0.55, 1.0), k) * tint);
    }
    return WaterMedium(vec3(0.2629, 0.0565, 0.01011) + 0.24 * dirt, vec3(0.24 * 0.7 / 3.14));
}

// The biome's share of the water's colour (styles 1-3): its tint (`in.color`, linear) against base's
// usual water (`WATER_TINT`, 0x607ca0), so most biomes keep the style's blue and a swamp, a lagoon or
// a cold sea shift it, by 0.6 of their difference, at most about twice a colour. An untinted grey
// (no biome's colour) shifts nothing.
fn water_biome_tint(c: vec3<f32>) -> vec3<f32> {
    if water_style() == 0u || max(c.r, max(c.g, c.b)) - min(c.r, min(c.g, c.b)) < 0.01 {
        return vec3(1.0);
    }
    let usual = pow(vec3(96.0, 124.0, 160.0) / 255.0, vec3(2.2));
    let t = (c / max(luma(c), 1e-3)) / (usual / luma(usual));
    return clamp(mix(vec3(1.0), t, 0.6), vec3(0.4), vec3(2.0));
}

fn water_body_bliss(rel: vec3<f32>, way: f32, shadow: f32, sky_light: f32, tint: vec3<f32>) -> vec3<f32> {
    return water_scattering(rel, way, shadow, sky_light, water_medium(way, tint));
}

// One Beer-Lambert path to the viewer and a shorter diffuse path to
// the bed. Block skylight already accounts for depth on both meshes.
// Do not multiply another grey extinction term into all three channels.
fn water_transmission(medium: WaterMedium, through: f32, depth: f32) -> vec3<f32> {
    return exp(-medium.eps * (through + 0.65 * depth));
}

// Integral of exp(-rate * t) over [0, len]. Extinction is positive in
// every medium. Preserve the shallow limit where 1 - exp(-x) loses bits.
fn water_integral(rate: vec3<f32>, len: f32) -> vec3<f32> {
    let x = rate * len;
    return select((1.0 - exp(-x)) / rate, len * (1.0 - 0.5 * x), x < vec3(0.001));
}

fn water_scattering(rel: vec3<f32>, way: f32, shadow: f32, sky_light: f32, medium: WaterMedium) -> vec3<f32> {
    let p = palette();
    let eps = medium.eps;
    // Less suspended sediment in clear water. Keep the murky preset.
    let scatter = medium.scatter * select(0.62, 1.0, water_style() == 0u);
    let look = normalize(rel);
    let len = min(way, 12.0);
    // Both rays bend toward the surface normal as they enter water.
    // The underwater path stays finite even with the sun on the horizon.
    let cosines = vec2(look.y, light_dir().y);
    let underwater = sqrt(vec2(1.0) - (vec2(1.0) - cosines * cosines) / (1.33 * 1.33));
    let slope = underwater.x;
    let sun_slope = slope / underwater.y;
    let lm = clamp(sky_light, 0.0, 1.0);
    let ambient = max(p.ambient * pow(1.0 - pow(1.0 - lm, 0.5), 3.0) * (look.y * 0.3 + 0.7), vec3(0.0));
    // The same positive extinction multiplies both ambient terms at each tap.
    let sky = max(ambient, vec3(0.01, 0.2, 0.4) * 0.03 / BLISS_UNITS);
    let sun = p.sun * light_strength() * shadow * bank_phase(dot(look, light_dir()));
    // Each source attenuates on its way down and again on the way to
    // the eye. Both rates and the surface shadow stay constant along this
    // segment. Integrate directly so its length cannot vary with pixel hash.
    return scatter * (sky * water_integral(eps * (1.0 + slope), len)
                    + sun * water_integral(eps * (1.0 + sun_slope), len));
}

// Approximate a water pixel's long axis in blocks. The inverse projection
// gives tan(fov_y / 2), including camera rotation. Avoid screen derivatives
// across silhouettes and never sample the copy when it is unavailable.
fn water_footprint(dist: f32, view_y: f32) -> f32 {
    if scene.behind.z < 0.5 {
        return 0.0;
    }
    let height = f32(textureDimensions(textures[u32(scene.behind.x)]).y);
    let span = 2.0 * dist * length(scene.inv_view_proj[1].xyz) / height;
    return span / max(abs(view_y), 0.08);
}

// Match the distant bed, which has no refracted offset or caustics. Fade
// before the cube boundary and also where the small ripples go subpixel.
fn water_bed_detail(rel: vec3<f32>, view_y: f32) -> f32 {
    let reach = fantasy_opt(OPT_VIEW) * 16.0;
    let left = reach - max(abs(rel.x), abs(rel.z));
    let edge = select(1.0, smoothstep(8.0, 32.0, left), reach > 32.0);
    return edge * (1.0 - smoothstep(0.4, 1.4, water_footprint(length(rel), view_y)));
}

// What is seen through the surface at this pixel, as it reaches the screen: the bottom (or what
// stands in the water) bent by the waves (glass-like refraction, index 1.33), its colors taken away
// with depth (red first), light from the scattering water in their place, caustics on the bottom
// in the sun. w: how far the view goes through the water (blocks).
fn water_under(in: VOut, n: vec3<f32>, v: vec3<f32>, scatter: vec3<f32>, shadow: f32) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(textures[u32(scene.behind.x)]));
    let uv = in.clip.xy / size;
    let straight = behind_at(uv, size);
    // No floor in the opaque copy. Only this fallback needs the deep-water integral.
    if straight.w < 0.0 {
        if land_from_sky() {
            return vec4(display(water_body_bliss(in.rel, 12.0, shadow, in.light.x, water_biome_tint(in.color))), 8.0);
        }
        return vec4(display(scatter), 8.0);
    }
    var through = length(straight.xyz - in.rel);
    // Bent at the surface; where that lands on something standing above the water, unbent.
    var detail = 1.0;
    if land_from_sky() {
        detail = water_bed_detail(in.rel, v.y);
    }
    // Intersect the bent ray with the estimated bed plane. At grazing
    // angles the straight distance overshoots the bed by several blocks.
    var at = uv;
    var fb = straight;
    var aim = vec4(0.0);
    if detail > 0.0 {
        let bent = refract(-v, n, 1.0 / 1.33);
        let drop = max(in.rel.y - straight.y, 0.0);
        let ray_len = select(through, drop / max(-bent.y, 0.15), land_from_sky());
        aim = scene.view_proj * vec4(in.rel + bent * (detail * min(ray_len, 6.0)), 1.0);
    }
    if aim.w > 0.0 {
        let target_uv = vec2(aim.x / aim.w * 0.5 + 0.5, 0.5 - aim.y / aim.w * 0.5);
        // Feather refraction on the way out of the copied image. A hard
        // fallback snaps a whole band of the lake bed to the straight ray.
        let margin = min(target_uv, vec2(1.0) - target_uv);
        let valid = smoothstep(0.0, 0.055, min(margin.x, margin.y));
        let suv = mix(uv, target_uv, select(1.0, valid, land_from_sky()));
        let half_pixel = vec2(0.5) / size;
        if all(suv >= half_pixel) && all(suv <= vec2(1.0) - half_pixel) {
            let b = behind_at(suv, size);
            // A bank or tree can be farther from the eye but above this water plane.
            // Fall back to the straight sample at silhouettes, just as at screen edges.
            if b.w > 0.0 && b.y < in.rel.y - 0.05 && dot(b.xyz, b.xyz) > dot(in.rel, in.rel) {
                at = suv;
                fb = b;
                through = length(b.xyz - in.rel);
            }
        }
    }
    // (12-12) Where the cubes end the floor under near water can be distant terrain's ground, drawn lit
    // as open land (the cubes' floor carries its own dim light under the water): lit at its depth as
    // far water's bed is (`far_bed_light`), or the band where the cubes hand over stood a bright ring
    // round the near sea (shrS2_dbg: the ring in the raw under-surface alone).
    var bottom = behind_color(at);
    if !lod_taken(fb.xyz + vec3<f32>(g.cam_cube.xyz * 16) + g.cam_frac.xyz, 0u, at * size) {
        bottom *= far_bed_light(max(in.rel.y - fb.y, 0.0));
    }
    // Bliss's: the floor absorbed (below) and the body's own light added (`water_body_bliss`).
    if land_from_sky() {
        let medium = water_medium(through, water_biome_tint(in.color));
        let d = max(in.rel.y - fb.y, 0.0);
        let floor_t = water_transmission(medium, through, d);
        var seen_b = bottom * floor_t + display(water_scattering(in.rel, through, shadow, in.light.x, medium));
        // Only the direct share of the light forms caustics.
        let floor_world_b = in.pos + (fb.xyz - in.rel);
        let pal = palette();
        let direct = bliss_luma(pal.sun) * max(light_dir().y, 0.0) * shadow;
        let share = direct / max(direct + bliss_luma(pal.ambient) * clamp(in.light.x, 0.0, 1.0), 1e-6);
        // The caustic pattern modulates direct sunlight only.
        if share != 0.0 && d > 0.0 && detail > 0.0 {
            // Redistribute sunlight across the bed without overexposing
            // the sand. Deep water and overcast conditions lose contrast.
            let focus = clamp(caustics_bliss(floor_world_b), 0.35, 2.4);
            let contrast = detail * smoothstep(0.0, 0.75, d) * exp(-0.13 * d);
            let k = mix(1.0, focus, contrast);
            seen_b += bottom * floor_t * share * (k - 1.0);
        }
        return vec4(seen_b, through);
    }
    var gone = exp(-vec3(0.42, 0.11, 0.07) * through);
    let deep = display(scatter);
    var fill = deep;
    // As Bliss's (`OPT_WATER_ABSORB`): water's own coefficients and its dirt's, per block, over
    // twice the depth the view goes down (outdoors), never darker than a floor of eight blocks'
    // worth; the body's own light only as much as the water held (up to 12 blocks of it).
    let absorb = max(fantasy_opt(OPT_WATER_ABSORB), 0.0);
    if absorb > 0.0 {
        let coef = (vec3(0.263, 0.0565, 0.0101) + 0.15 * vec3(0.65, 0.85, 1.05)) * absorb;
        let d = 2.0 * through * max(abs(v.y), 0.05);
        gone = mix(exp(-2.0 * coef * d), exp(-8.0 * coef), 1.0 - exp(-0.1 * d));
        let l = min(through, 12.0);
        fill = deep * (vec3(1.0) - exp(-coef * l));
    }
    var seen = bottom * gone + fill * (vec3(1.0) - gone);
    // The sun's light focused by the waves onto the bottom, less as it goes deeper.
    let floor_world = in.pos + (fb.xyz - in.rel);
    let lightning = caustics(floor_world.xz) * light_strength() * shadow * exp(-through * 0.25) * smoothstep(0.1, 0.8, through);
    seen += bottom * gone * lightning * 0.9;
    return vec4(seen, through);
}

// Water seen from above: dark and clear looking down close by, the bottom showing through the
// shallows (lighter and greener there), blue and opaque where deep, a mirror of the sky toward the
// horizon (Fresnel), a path of sun glitter toward a low sun and a soft line of foam at the shore.
// The screen's reflections (`post/reflect.wgsl`) then mirror the hills into it.
// Water before the haze, for `translucent` to haze once: `pre` goes through the haze, `below` (the
// bottom seen through the surface, already veiled) is added after it. `cs`: the clouds' shadow at the
// pixel (`cloud_shadow(in.rel)`), asked once by `translucent` for this and `glass_remix_lit`.
struct WaterLit {
    pre: vec3<f32>,
    below: vec3<f32>,
    a: f32,
}

fn water(in: VOut, albedo: vec4<f32>, see_through: bool, cs: f32) -> WaterLit {
    let v = -normalize(in.rel);
    let top = in.normal.y > 0.5;
    // The surface from below, the eye in the water: not the texture's navy but the water's own
    // teal, bright straight up where the sky comes through (Snell's window, about 48° about the
    // vertical) and darker toward the sides, where it mirrors the water below. Tester 2's shots
    // had it a flat dark navy looking up while the water around was teal.
    // (Either face: from below it is usually the downward one, its normal pointing at the eye.)
    // A water face seen from inside the water that is not its surface: one the mesher draws where
    // the water meets a cube not loaded yet (at a chunk edge). Water inside water is not there; it
    // showed as flat dark-cyan boxes standing in the sea (Plants' reef, coral_under_w).
    // (Never with the eye out of liquid: a calm scene's shader has neither, `CALM`.)
    if !CALM && in_water() && abs(in.normal.y) <= 0.5 {
        discard;
    }
    // Bliss's surface from below (all_translucent's Snell's window, method only; gap table #8, 11-26),
    // where the land is lit from the physical sky: as much of it mirrors as (1.5 + n.view)^25, from
    // 0.02, so straight up a round window shows the sky, the bank and the trees behind it, sharp at
    // about 55-60 degrees off the vertical, and outside it the deep water's own tone (8 blocks of
    // absorption, lit by the sun's height). It was an opaque glowing teal sheet.
    if !CALM && in_water() && abs(in.normal.y) > 0.5 && v.y < 0.0 && land_from_sky() {
        let n = -wave_normal(in.pos, in.dist, -v.y);
        let f = mix(0.02, 1.0, pow(clamp(1.5 + dot(n, -v), 0.0, 1.0), 25.0));
        let deep = exp(-8.0 * vec3(0.2629, 0.0565, 0.01011)) * clamp(light_dir().y, 0.0, 1.0) / BLISS_UNITS;
        return WaterLit(deep, vec3(0.0), f);
    }
    if !CALM && in_water() && abs(in.normal.y) > 0.5 && v.y < 0.0 {
        let window = smoothstep(0.55, 0.85, -v.y);
        let sky = mix(0.6, 2.4, window) * mix(0.15, 1.0, brightness_curve(in.light.x));
        return WaterLit(underwater_color() * sky, vec3(0.0), 1.0);
    }
    // (Seen from under its top or from inside a liquid it is lit as glass: `water_plain`, in
    // `translucent`, which shares the glass's one copy of the lighting.)
    var n = normalize(in.normal);
    var depth = 3.0;
    let foam_strength = clamp(fantasy_opt(OPT_WATER_FOAM), 0.0, 1.0);
    let copied_floor = see_through && top && scene.behind.z > 0.5;
    var shore = 1.0;
    let flowing = land_from_sky() && abs(in.normal.y) < 0.9995;
    if top {
        // A sloped physical surface replaces this normal with its own below.
        if !flowing {
            n = wave_normal(in.pos, in.dist, v.y);
        }
        let rain = local_rain() * smoothstep(0.85, 1.0, in.light.x);
        // (Bliss's water takes no rain rings: none where the land is lit from the physical sky.)
        if rain > 0.0 && !land_from_sky() {
            let s = rain_rings(in.pos.xz) * rain;
            n = normalize(n + vec3(-s.x, 0.0, -s.y));
        }
        if !copied_floor || !land_from_sky() {
            depth = water_depth_seen(in);
        }
        if foam_strength > 0.0 {
            shore = shore_distance(in.pos);
        }
    }
    // Bliss's flowing water (all_translucent's flow, method only), where the land is lit from the
    // physical sky: on any face not quite level (falls, the sides and slopes of a stream) the waves
    // are looked up slid along the face's own way by its height plus 3 a second, so they run
    // downhill, and bent about that face (its frame turned from up). Ours kept those faces plain
    // mirrors (gap table, "Flowing / sloped water").
    if flowing {
        let f = normalize(in.normal);
        var q = in.pos;
        let way = f.xz / max(length(f.xz), 1e-4);
        q = vec3(q.x - (q.y + scene.params.w * 3.0) * way.x, q.y, q.z - (q.y + scene.params.w * 3.0) * way.y);
        let w = wave_bliss_normal(q, in.dist);
        // Up to the face: the turn about up x f by the angle between them (Rodrigues).
        let axis = vec3(f.z, 0.0, -f.x);
        let s = length(axis);
        var bent = w;
        if s > 1e-4 {
            let k = axis / s;
            let c = f.y;
            bent = w * c + cross(k, w) * s + k * dot(k, w) * (1.0 - c);
        }
        n = normalize(bent);
    }
    let ndv = max(dot(n, v), 0.02);
    // A near mirror at an ordinary look, as in the reference pictures: most of what it shows is
    // what it reflects (the screen's reflections, `post/reflect.wgsl`, use the same).
    // (^2: more of a mirror at a slant, toward Bliss's pale sky-mirror lakes; Water 12.) Now ^4
    // from 0.04 (`water_fresnel`, as the screen's reflections and far water): in Bliss's own world
    // its open water reads a muted navy, (91, 111, 134) at far3 at noon, where ours mirrored the
    // pale sky at (122, 141, 162) (Far view, 11-06).
    let fresnel = water_fresnel(ndv);
    // Shade on the water from the near shadow map only, fading to sunlit past it: the far map's
    // coarse texels shaded far water wrongly (duller, no sun's path), and the near map's edge, a
    // square seen at a slant, showed as a hard-edged rectangle of bright water (the LOD worker's
    // sea views, very likely Ronald's lake; it went with shadows off, 11-05).
    var near_map = vec2(1.0, 0.0);
    // Beyond the round cutoff shadow_in always returns full visibility.
    if length(in.rel.xz) <= near_reach() * 0.97 {
        near_map = shadow_in(scene.shadow_view_proj, scene.shadow, near_reach(), 400.0, in.rel, vec3(0.0, 1.0, 0.0), false);
    }
    // Traced (`core:rt_shadows`): the water's surface everywhere, as the land.
    if scene.rt.x > 0.5 && in.dist < RT_REACH {
        let up = vec3(0.0, 1.0, 0.0);
        RT_GLASS_CLEAR = glass_remix();
        RT_ALPHA_EXACT = rt_alpha_exact();
        let traced = vec2(dot(rt_sun_soft(in.rel, up, light_dir(), false, sun_cone(), in.clip.xy, scene.rt.z > 0.5), vec3(1.0 / 3.0)) * models_shadow(in.rel, up), 1.0);
        near_map = mix(traced, near_map, smoothstep(RT_REACH * 0.8, RT_REACH, in.dist));
    }
    let shadow = mix(1.0, min(near_map.x, smoothstep(0.3, 0.8, in.light.x)), near_map.y) * smoothstep(0.75, 1.0, max(in.light.x, near_map.y)) * cs;
    // Physical water uses its own scatter model. Only foam and the legacy
    // shader need the block light and the texture-based scatter below.
    var lit = vec3(0.0);
    if !land_from_sky() || foam_strength > 0.0 {
        lit = light_on(vec3(0.0, 1.0, 0.0), in.light, shadow, 1.0, in.pos, in.rel);
    }
    var scatter = vec3(0.0);
    if !land_from_sky() {
        let raw = in.color / max(max(in.color.r, max(in.color.g, in.color.b)), 1e-3);
        let soft = mix(vec3(luma(raw)), raw, 0.5);
        let tint = soft / max(luma(soft), 0.2) * 0.8;
        let pattern = mix(1.0, clamp(luma(albedo.rgb) / 0.55, 0.8, 1.2), 1.0 - smoothstep(8.0, 24.0, in.dist));
        // The biome's tint counts for more where it is deep; the shallows keep their own color.
        let shallow = vec3(0.07, 0.27, 0.20);
        // Deep water a murky teal, not near black: the light scattered back from inside it (Bliss's
        // "dirt" scatter) keeps it lit looking down (Tester 2's COL5 shots: deep water at 0.35 mean
        // brightness, a dark navy).
        let deep = WATER_DEEP;
        let deepness = 1.0 - exp(-0.35 * depth);
        let scatter_raw = mix(shallow, deep, deepness) * mix(vec3(1.0), tint, mix(0.15, 0.35, deepness)) * pattern * lit;
        // The water's own colour 40 % toward grey: at a slant ours read 0.31 saturation against Bliss's
        // 0.10-0.19 (Terrain's water sheet; Water 12).
        scatter = mix(vec3(luma(scatter_raw)), scatter_raw, 0.6) * water_body();
    }
    // How much of the bottom shows: the way through the water to it, longer at a slant; never all
    // of it, so even the shallowest water tints what lies under it.
    let through = exp(-0.28 * depth / max(v.y, 0.2)) * 0.82;
    let r = reflect(-v, n);
    // The sky toward the horizon more than the ripples' tilt would give: they tipped it up into the
    // darker blue overhead, where Bliss's lakes mirror the pale, hazy low sky (Tester 2's shots:
    // our lake's water 0.45 mean brightness against Bliss's 0.62).
    // (Tipped down by less now, 0.85 of the ripple's lift where it was half: halved, it mirrored the
    // palest band of the sky everywhere, where Bliss's open water mirrors a deeper blue.)
    // (The sky as seen: `sky_seen`.)
    sky_seen = 1.0;
    var refl = water_sky(land_from_sky(), normalize(vec3(r.x, max(r.y * water_sky_lift(), 0.03), r.z))) * water_sky_gate(in.light.x);
    sky_seen = 0.0;
    // Traced (`scene.rt.w`): the shore, the trees and what is under a roof, off the screen too, out to
    // the near land; the far water keeps the sky's guess.
    if scene.rt.w > 0.5 && in.dist < 256.0 {
        // The ripples' tilt a third as strong for the ray, and what it meets a little blurred: at
        // full tilt a sharp stained window broke into a loud mosaic across the pool (rtr2_rt).
        // (Bliss's screen reflections take the full normal.)
        let rn = select(normalize(mix(n, vec3(0.0, 1.0, 0.0), 0.65)), n, land_from_sky());
        let rr = reflect(-v, rn);
        let traced = traced_view(in.rel + vec3(0.0, 0.02, 0.0), normalize(vec3(rr.x, max(rr.y, 0.02), rr.z)), 1.5, 0.04, in.clip.xy);
        // As much as the screen's reflections gave it: Fresnel's share and a little more, the body
        // below being dark (`post/reflect.wgsl`'s amount), less looking steeply down.
        let amount = min(fresnel + 0.15 * (1.0 - smoothstep(0.5, 0.9, ndv)) * (1.0 - water_mirror()), 0.97);
        refl = mix(traced * amount / max(fresnel, 1e-3), refl, smoothstep(160.0, 256.0, in.dist));
    }
    var glint: vec3<f32>;
    // Use the same filtered sun reflection as the distant water.
    if land_from_sky() {
        glint = water_glint(n, v, shadow, water_footprint(in.dist, v.y));
    } else {
        // The sun's glitter: a narrow highlight (GGX) on the waves, so it lies in a path toward the sun.
        let l = light_dir();
        // Never a zero vector (light exactly behind the eye): its normalize would be NaN.
        let hv = normalize(l + v + vec3(0.0, 1e-4, 0.0));
        let nh = max(dot(n, hv), 0.0);
        let a2 = 0.0016;
        let dd = nh * nh * (a2 - 1.0) + 1.0;
        let spec = a2 / (3.14159 * dd * dd) * (0.02 + 0.98 * pow(1.0 - max(dot(v, hv), 0.0), 5.0)) * 0.25;
        // Toward a low sun the path stays orange: capped at 1.5 then (it was 8, and every channel went
        // white through the curve: Tester 2's golden-hour shots), so only its red nears white.
        // Sparkle: a much sharper highlight on the fine ripples close by, flickering as they move.
        let a2s = 0.00012;
        let ds = nh * nh * (a2s - 1.0) + 1.0;
        let near = 1.0 - smoothstep(12.0, 40.0, in.dist);
        let sparkle = a2s / (3.14159 * ds * ds) * 0.02 * near;
        glint = palette().sun * light_strength() * min(spec + sparkle, mix(40.0, 1.5, golden())) * shadow * smoothstep(0.0, 0.1, l.y + 0.05);
    }
    // Foam where it laps the land, in a wobbling line on the pixel grid.
    var under = vec4(0.0, 0.0, 0.0, 8.0);
    if copied_floor {
        under = water_under(in, n, v, scatter, shadow);
    }
    var wobble = 0.0;
    // Outside both bands, noise cannot change either smoothstep.
    if foam_strength > 0.0 && (shore < 0.39 || under.w < 0.41) {
        let px = floor(in.pos.xz * 16.0) / 16.0;
        wobble = noise3(vec3(px.x * 2.0, scene.params.w * 0.6, px.y * 2.0));
    }
    let foam = (1.0 - smoothstep(0.06, 0.22 + 0.16 * wobble, shore)) * 0.7 * foam_strength;
    // With the world's copy (`scene.behind`, drawn in the see-through pass): what lies under the
    // surface itself, bent by the waves, tinted by the true depth, with caustics, and foam wherever
    // the water meets something. Opaque from here: the water does its own mixing.
    if copied_floor {
        let foam_all = max(foam, (1.0 - smoothstep(0.05, 0.3 + 0.1 * wobble, under.w)) * 0.6 * foam_strength);
        let surface = refl * fresnel + glint + (lit * 0.9 + vec3(0.03)) * foam_all;
        var below = under.rgb * (1.0 - fresnel) * (1.0 - foam_all);
        // The bottom seen through the water lies under the same air as the surface: veiled by it too
        // (on the screen's colours, near enough), or a pond's pale floor stayed a saturated blue
        // under rain's mist when everything round it had gone grey (Tester 2's rain shots, 11-05).
        // With one fog (`one_fog_on`, Bliss's), the air's march veils the whole pixel, the floor
        // seen through the surface with it, as Bliss's fog over its composite: the floor keeps only
        // the border fade. Veiled here as well, the water's floor took the haze and the mist twice
        // (and kept the mist volume, `froxels`, read on the Bliss path for this alone; deferred
        // item, 11-26).
        if open_sky() {
            let d = length(in.rel);
            below *= 1.0 - smoothstep(scene.params.y * 0.84, scene.params.y, d);
            if !one_fog_on() {
                below *= vec3(1.0) - haze_veil(in.rel, d);
                // And the mist (`mist_kept`): veiled by the haze alone, rivers and lakes under a dawn
                // mist were bright cream ribbons with crisp edges, brighter than the mist round them
                // (Planner on Mist's m5 sheet, 11-06).
                below *= mist_kept(in.rel, smoothstep(0.25, 0.75, in.light.x));
            }
        }
        return WaterLit(surface, below, 1.0);
    }
    var body = scatter * (1.0 - through);
    if land_from_sky() {
        body = water_body_bliss(in.rel, depth, shadow, in.light.x, water_biome_tint(in.color));
    }
    let lost = (1.0 - fresnel) * through;
    let a = clamp(max(1.0 - lost, max(luma(glint), foam)), 0.02, 1.0);
    let c = (refl * fresnel + body * (1.0 - fresnel) + glint + (lit * 0.9 + vec3(0.03)) * foam) / a;
    return WaterLit(c, vec3(0.0), a);
}

// ---- texture sampling (the engine's) ----

// The texture footprint's scale for the mip level: 1, or under DLSS 2^(its mip bias)
// (`Scene::dlss.x`, NVIDIA's log2(render / output) - 1: the textures as sharp as at the
// screen's size, which the upscaler then keeps from aliasing).
fn mip_scale() -> f32 {
    return exp2(scene.dlss.x);
}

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

fn with_overlay(in: VOut, albedo: vec4<f32>, nuv: vec2<f32>, du: vec2<f32>, dv: vec2<f32>) -> vec4<f32> {
    if in.overlay == 0u {
        return albedo;
    }
    let ov = textureSampleGrad(textures[in.overlay - 1u], linear_mipped, nuv, du, dv);
    return vec4(mix(albedo.rgb, ov.rgb * pow(in.tint, vec3(2.2)), ov.a), albedo.a);
}

// Far look 4: from 64 to 192 blocks a block's texture gives way to its average colour (its
// smallest mip), as Distant Horizons' far blocks are one colour and Voxy's mips converge on it, so
// far grass, sand and leaves aren't grainy.
// Not leaves (`LEAF_CUBE`): a crown's texture and its faces' shading are what a forest shows from
// 60 to 200 blocks; flattened, crowns there were untextured light-green discs on dark gaps, "paper
// cut-outs" (rt-sun-shadows' spot C, 11-06), and Bliss's world vista's canopy smooth lime blobs where
// Bliss's keeps each crown's light and shade (Ronald, 08:00).
fn far_flat(in: VOut, albedo: vec4<f32>) -> vec4<f32> {
    if (far_look() & 4u) == 0u || LEAF_CUBE {
        return albedo;
    }
    let f = smoothstep(64.0, 192.0, in.dist);
    if f <= 0.0 {
        return albedo;
    }
    var avg = textureSampleLevel(textures[in.layer], linear_mipped, vec2(0.5), 16.0);
    if in.blend > 0.0 {
        avg = mix(avg, textureSampleLevel(textures[in.layer2], linear_mipped, vec2(0.5), 16.0), in.blend);
    }
    return vec4(mix(albedo.rgb, avg.rgb, f), albedo.a);
}

fn opaque(in: VOut) -> vec4<f32> {
    let du = dpdx(in.uv) * mip_scale();
    let dv = dpdy(in.uv) * mip_scale();
    let nuv = nearest_uv(in.size, pom_uv(in, du, dv), du, dv);
    mat_place(in, nuv, du, dv);
    var albedo = with_overlay(in, sample(in, nuv, du, dv), nuv, du, dv);
    // Fast leaves (`core:fast_leaves`, the Phone preset): a leaf cube drawn opaque fills its holes
    // with the leaves' own dark colour (`backed_hole`), with no discard (it turns off a tiled GPU's
    // early depth test and hidden-surface removal for the whole draw).
    if albedo.a < 0.5 {
        albedo = backed_hole(in, nuv);
    }
    albedo = far_flat(in, albedo);
    FILM_NORMAL = in.normal;
    return shade(in, albedo, true);
}

// What a hole in a face with the same block behind it shows (`FACE_BACKED`): that block's leaves
// deeper in, its texture's own colour (the smallest mip, opaque texels only) in their shade, as
// Minecraft's fancy leaves draw the faces between leaves. The crown's outer shell opened on the sky
// (faces between leaves aren't drawn, `cull_same`): under a canopy 11-20% sky where Minecraft and
// Bliss show 0.5% (Bliss's own world, mc_world_forest noon).
fn backed_hole(in: VOut, nuv: vec2<f32>) -> vec4<f32> {
    let avg = textureSampleLevel(textures[in.layer], linear_mipped, nuv, 16.0);
    return vec4(avg.rgb * 0.35, 1.0);
}

fn cutout_lod(size: f32, du: vec2<f32>, dv: vec2<f32>) -> f32 {
    return max(log2(max(min(length(du * size), length(dv * size)), 1e-6)), 0.0);
}

fn leaf_holes(in: VOut) -> bool {
    return scene.frame.x >= 0.5 && in.kind.z == 0u && fantasy_opt(OPT_LEAF_HOLES) >= 0.5 && scene.rt.x <= 2.5;
}

fn leaf_alpha(in: VOut, nuv: vec2<f32>, lod: f32) -> f32 {
    return textureSampleLevel(textures[in.layer], linear_mipped, nuv, max(lod - 1.0, 0.0)).a;
}

fn sample_cutout(in: VOut, nuv: vec2<f32>, du: vec2<f32>, dv: vec2<f32>) -> vec4<f32> {
    let lod = cutout_lod(in.size, du, dv);
    let a = textureSampleLevel(textures[in.layer], linear_mipped, nuv, lod);
    if in.blend <= 0.0 {
        return a;
    }
    let b = textureSampleLevel(textures[in.layer2], linear_mipped, nuv, lod);
    return mix(a, b, in.blend);
}

@fragment
fn fs_opaque(in: VOut) -> WorldOut {
    look_init();
    PT_CAND = scene.rt.x > 1.5 && in.kind.z == 0u && in.kind.x != TINT_FOLIAGE;
    return world_out(in, pass_tint(opaque(in), vec3(1.0, 0.15, 0.15), false));
}

@fragment
fn fs_cutout(in_leaf: VOut) -> WorldOut {
    // Keep derivatives ahead of discard. Stand tint affects only blocks
    // without overlays, so coverage never needs the colour adjustment.
    let blade = blade_normal(in_leaf);
    let du = dpdx(in_leaf.uv) * mip_scale();
    let dv = dpdy(in_leaf.uv) * mip_scale();
    if cutout_hidden(in_leaf) {
        discard;
    }
    let nuv = nearest_uv(in_leaf.size, in_leaf.uv, du, dv);
    let texel = sample_cutout(in_leaf, nuv, du, dv);
    var albedo = shader_cut(in_leaf, with_overlay(in_leaf, texel, nuv, du, dv));
    if albedo.a <= cutout_edge(in_leaf, nuv, du, dv, texel.a) {
        if in_leaf.kind.w != 2u {
            discard;
        }
        albedo = backed_hole(in_leaf, nuv);
    }
    look_init();
    let in = stand_leaf(in_leaf);
    LEAF_CUBE = in.kind.z == 0u;
    BLADE_N = blade;
    mat_place(in, nuv, du, dv);
    return world_out(in, pass_tint(vec4(shade(in, albedo, false).rgb, SOLID_ALPHA), vec3(1.0, 0.15, 0.15), false));
}

// ---- the path tracer's G-buffer (`core:path_traced`, the engine's `draw_gbuffer`) ----
// The opaque and cutout terrain drawn again where the world's pass left its depth (Equal), into
// what the path tracer and its denoisers read (reports/Path tracing plan.md; the denoisers'
// interface v1): the diffuse albedo (linear, none for a metal; a: metal), the shading normal
// (camera-relative world axes; w: perceptual roughness) and the specular colour (F0; a: the
// subsurface share).
// `base:look_pt_metal_diffuse`: the share of a metal's diffuse light the path tracer keeps.
const OPT_PT_METAL_DIFFUSE: u32 = 87u;

struct GbOut {
    @location(0) albedo: vec4<f32>,
    @location(1) normal: vec4<f32>,
    @location(2) spec: vec4<f32>,
}

fn gbuffer(in: VOut, albedo: vec4<f32>) -> GbOut {
    let paint = albedo.rgb * in.color;
    // Path traced plain (`scene.rt.x` 3): vanilla has no materials, so the texel's colour as it is,
    // the face's own normal, no shine. The maps' metal halved the colour the plain light multiplies
    // (sunlit nave floor 24 % darker than raster with a pack's maps, s1x 11-26).
    if scene.rt.x > 2.5 {
        // The alpha (metal otherwise) carries the texel's glow, as `plain_lit` reads it.
        var glow = 0.0;
        if in.glow != 0xffffffffu {
            glow = textureSampleLevel(textures[in.glow], nearest_clamp, in.uv, 0.0).r;
        }
        return GbOut(vec4(paint, glow), vec4(normalize(in.normal), 1.0), vec4(0.0));
    }
    let m = shade_mat(in, albedo.rgb);
    let n = mat_normal(m, normalize(in.normal), in.rel, mat_frame_uv(in));
    let metal = m.metal > 0.5;
    // No maps, no shine (as the world's pass, which adds `mat_shine` only with them): F0 0.
    let f0 = select(select(m.f0, paint, metal), vec3(0.0), !m.has);
    // A metal keeps a share of its diffuse light (`base:look_pt_metal_diffuse`, `OPT_PT_METAL_DIFFUSE`):
    // half as made, as the world's pass draws it (`lit * (1 - 0.5 * metal)`, our grade; with none,
    // the storeroom's iron and gold blocks traced near black, mirroring only the dark room,
    // pt1_rtxd_m2); 0 as Remix and physics have it, a metal only mirroring (gap row 14).
    let keep = clamp(fantasy_opt(OPT_PT_METAL_DIFFUSE), 0.0, 1.0);
    // The map's own AO (LabPBR `_n` blue) in the colour (material-maps, d62: the traced blue ice was flat).
    return GbOut(vec4(paint * m.ao * (1.0 - (1.0 - keep) * m.metal), m.metal), vec4(n, 1.0 - m.smoothness), vec4(f0, m.sss));
}

@fragment
fn fs_gb_opaque(in: VOut) -> GbOut {
    let du = dpdx(in.uv) * mip_scale();
    let dv = dpdy(in.uv) * mip_scale();
    let nuv = nearest_uv(in.size, pom_uv(in, du, dv), du, dv);
    mat_place(in, nuv, du, dv);
    return gbuffer(in, far_flat(in, with_overlay(in, sample(in, nuv, du, dv), nuv, du, dv)));
}

// Cut as `fs_cutout` cuts, so it lands where the world's pass drew.
@fragment
fn fs_gb_cutout(in: VOut) -> GbOut {
    if cutout_hidden(in) {
        discard;
    }
    let du = dpdx(in.uv) * mip_scale();
    let dv = dpdy(in.uv) * mip_scale();
    let nuv = nearest_uv(in.size, in.uv, du, dv);
    mat_place(in, nuv, du, dv);
    var albedo = shader_cut(in, with_overlay(in, sample_cutout(in, nuv, du, dv), nuv, du, dv));
    if albedo.a <= cutout_edge(in, nuv, du, dv, albedo.a) {
        if in.kind.w != 2u {
            discard;
        }
        albedo = backed_hole(in, nuv);
    }
    if in.kind.z == 0u {
        albedo = far_flat(in, albedo);
    }
    return gbuffer(in, albedo);
}

// Cutout blocks in two passes (the engine's `cutout_split`, on tiled GPUs): `fs_cutout`'s depth,
// its discards alone and no colour, then `fs_cutout_shade` where the depth is theirs, with no
// discard, so the GPU keeps hidden-surface removal for the shading (the same picture).
// Far look 1: small plants thin out from 40 to 96 blocks, so far ground isn't speckled with
// flowers and tufts a pixel or two across. Only those seen from above, on the ground below the eye:
// plants hanging overhead (the nave's vines, mm14b) are seen against the sky, where the thinned
// pixels showed as a dither of holes, the strands broken into dots.
fn cutout_thinned(in: VOut) -> bool {
    // Since 12-03 they stand to `grass_reach` instead (`plant_stand`): this with the knob at 0.
    if (far_look() & 1u) != 0u && in.kind.z != 0u && grass_reach() <= 0.0 {
        let below = 1.0 - smoothstep(-0.02, 0.05, in.rel.y / max(in.dist, 1e-3));
        let f = smoothstep(40.0, 96.0, in.dist) * below;
        let p = floor(in.clip.xy);
        return fract(52.9829189 * fract(0.06711056 * p.x + 0.00583715 * p.y)) < f;
    }
    return false;
}

// All passes must leave the same pixels to distant terrain. Writing
// depth for a fading leaf would hide the LOD behind its discarded color.
fn cutout_hidden(in: VOut) -> bool {
    return cutout_thinned(in) || band_left(in);
}

fn cutout_albedo(in: VOut) -> vec4<f32> {
    let du = dpdx(in.uv) * mip_scale();
    let dv = dpdy(in.uv) * mip_scale();
    let nuv = nearest_uv(in.size, in.uv, du, dv);
    mat_place(in, nuv, du, dv);
    let albedo = shader_cut(in, with_overlay(in, sample_cutout(in, nuv, du, dv), nuv, du, dv));
    if in.kind.w == 2u && albedo.a <= cutout_edge(in, nuv, du, dv, albedo.a) {
        return backed_hole(in, nuv);
    }
    return albedo;
}

// Cut as `fs_cutout` cuts (`cutout_edge`), so the shading finds its depth wherever it drew.
@fragment
fn fs_cutout_depth(in: VOut) {
    let du = dpdx(in.uv) * mip_scale();
    let dv = dpdy(in.uv) * mip_scale();
    // Backed holes are filled by the colour pass. Coverage at a leaf
    // edge is decided by the sharper mip alone, even during animation.
    if cutout_hidden(in) {
        discard;
    }
    if in.kind.w == 2u {
        return;
    }
    let nuv = nearest_uv(in.size, in.uv, du, dv);
    if slot_shader(in) == 0u {
        if leaf_holes(in) {
            if leaf_alpha(in, nuv, cutout_lod(in.size, du, dv)) <= 0.5 {
                discard;
            }
        } else if sample_cutout(in, nuv, du, dv).a <= 0.1 {
            discard;
        }
        return;
    }
    let a = shader_cut(in, with_overlay(in, sample_cutout(in, nuv, du, dv), nuv, du, dv)).a;
    if a <= cutout_edge(in, nuv, du, dv, a) {
        discard;
    }
}

@fragment
fn fs_cutout_shade(in_leaf: VOut) -> WorldOut {
    look_init();
    let in = stand_leaf(in_leaf);
    LEAF_CUBE = in.kind.z == 0u;
    BLADE_N = blade_normal(in);
    let albedo = cutout_albedo(in);
    return world_out(in, pass_tint(vec4(shade(in, albedo, false).rgb, SOLID_ALPHA), vec3(1.0, 0.15, 0.15), false));
}

// Where a cutout's texel is cut: at alpha 0.1, but in the HDR world a leaf cube (a cutout cube:
// leaves, `kind.z` 0) keeps its see-through holes at a distance, as Minecraft's 16 px leaves do
// under its 0.5 test (`cutout_mipped`): its alpha one mip sharper, cut at 0.5. Our 32 px leaves'
// mips average the holes away a level sooner, and at the 0.1 test from about 50 blocks every crown
// was a solid mat, where Bliss's stay speckled through to the dark inside (Trees' roughness gap,
// 11-06). `base:look_leaf_holes` 0 the old cut.
fn cutout_edge(in: VOut, nuv: vec2<f32>, du: vec2<f32>, dv: vec2<f32>, alpha: f32) -> f32 {
    // (Vanilla's 0.1 path traced plain, `scene.rt.x` 3, as the engine's `fs_cutout`.)
    if !leaf_holes(in) {
        return 0.1;
    }
    let lod = cutout_lod(in.size, du, dv);
    // At mip zero the sharper tap is exactly the base sample. Overlays
    // preserve alpha, but a custom block shader or animation can change it.
    var a = alpha;
    if lod > 0.0 || in.blend > 0.0 || slot_shader(in) != 0u {
        a = leaf_alpha(in, nuv, lod);
    }
    // The cut moved instead of the alpha: the same test, the sharper mip's alpha against 0.5.
    return select(1.0, -1.0, a > 0.5);
}

// Where the cubes end, they fade into distant terrain over a band (the engine's `fade_band`,
// `core:cube_fade_band`: `g.extra.y` from bit 16), so the edge isn't a line (Distant Horizons' fade).

// Whether this pixel, near where the cubes end (`g.extra.y` blocks across from the camera), is
// left to distant terrain: more of them the nearer the end, in a fine noise over the screen
// (interleaved gradient noise). A cube's pixel and the distant terrain's at the same place agree,
// so one of the two always draws it. The noise moves each frame (`scene.frame.w`, Jimenez's
// 5.588238 a frame): fixed on the screen, its dots stood still as a stipple over the mid canopy at
// view 12 (the Look session, 11-06); moving, they blend in time (and in a temporal AA's history).
fn faded(in: VOut) -> bool {
    return band_faded(in.rel, in.clip.xy);
}

// `faded` for the plain cutout and translucent fragments, which the engine also draws the band's
// meshes with (first-compile-2): the world's own cubes only. A world mesh the engine draws
// unfaded lies wholly nearer than the band (`far <= end - band` in its cull), where this is
// false; a moving structure's blocks (`kind.y`) are drawn past the end as before.
fn band_left(in: VOut) -> bool {
    return in.kind.y == 0u && (faded(in) || cube_fading_in(in));
}

// `faded` for a place `rel` from the camera at `pixel` (lod-ab 11-29: `g.extra.y` is the end in its low
// 16 bits, the band from bit 16; distant terrain asks it in `lod_taken`, so every far pixel the cubes
// leave is drawn, the ground's, a wall's, a sea's or a forest's).
fn band_faded(rel: vec3<f32>, pixel: vec2<f32>) -> bool {
    let end = f32(g.extra.y & 65535u);
    if end <= 0.0 {
        return false;
    }
    let band = max(f32(g.extra.y >> 16u), 1.0);
    let f = clamp((length(rel.xz) - (end - band)) / band, 0.0, 1.0);
    let p = floor(pixel) + 5.588238 * scene.frame.w;
    return fract(52.9829189 * fract(0.06711056 * p.x + 0.00583715 * p.y)) < f;
}

// The cubes near where they end (the engine draws only those meshes with these, so the rest keep
// early depth).
@fragment
fn fs_opaque_fade(in: VOut) -> WorldOut {
    look_init();
    if faded(in) || (in.kind.y == 0u && cube_fading_in(in)) {
        discard;
    }
    return world_out(in, pass_tint(opaque(in), vec3(1.0, 0.15, 0.15), false));
}

// A see-through face's picture, before it is lit.
fn translucent_albedo(in: VOut) -> vec4<f32> {
    return translucent_texel(in, false);
}

fn translucent_texel(in: VOut, skip_sample: bool) -> vec4<f32> {
    let du = dpdx(in.uv) * mip_scale();
    let dv = dpdy(in.uv) * mip_scale();
    // Ice and glass sink into their relief as opaque blocks do (`pom_uv`; water never: its swell is
    // its own), with their maps read where the ray lands.
    // pom_uv takes derivatives before the branch. Physical water uses
    // neither the sharpened texture coordinates nor the material mip.
    let uv = pom_uv(in, du, dv);
    if skip_sample {
        return vec4(1.0);
    }
    let nuv = nearest_uv(in.size, uv, du, dv);
    mat_place(in, nuv, du, dv);
    return with_overlay(in, sample(in, nuv, du, dv), nuv, du, dv);
}
// Water lit as glass is (`water`'s plain case): seen from under its top or with the eye in a liquid,
// and not one of the faces `water` hides or shows from below.
fn water_plain(in: VOut) -> bool {
    let v = -normalize(in.rel);
    if !CALM && in_water() && (abs(in.normal.y) <= 0.5 || v.y < 0.0) {
        return false;
    }
    return (in.normal.y > 0.5 && v.y <= 0.0) || in_liquid();
}
// Glass (anything see-through but water, and `water_plain`'s water) lit: its colour before the
// haze, and its alpha.
fn glass_lit(in: VOut, albedo: vec4<f32>, glass: bool) -> vec4<f32> {
    let m = shade_mat(in, albedo.rgb);
    let l = shade_soft_lit(in, albedo, far_soft(in), m);
    var a = l.a;
    // Glass with a material (the showcase's): what it mirrors isn't let through, so its share
    // of the pixel grows by its Fresnel, the more the glossier (a clear pane mirrors the sky
    // at a glancing look instead of fading with its alpha).
    if glass {
        // Plain glass and ice where the land is lit from the physical sky, as Bliss's translucents
        // (all_translucent, method only; gap table #17, 11-26): Schlick from f0 0.04 mirrors the sky
        // (dimming under cover as the water's does) and Bliss's sun glint, on top of the pane's own
        // light. Its share of the pixel grows by the Fresnel; nothing behind it changes colour yet
        // (the tint needs a multiply blend: engine).
        if !m.has && land_from_sky() {
            var n = normalize(in.normal);
            let v = -normalize(in.rel);
            if dot(n, v) < 0.0 {
                n = -n;
            }
            let ndv = clamp(dot(n, v), 0.0, 1.0);
            let f = 0.04 + 0.96 * pow(1.0 - ndv, 5.0);
            let r = reflect(-v, n);
            sky_seen = 1.0;
            let refl = water_sky(true, normalize(vec3(r.x, max(r.y, 0.03), r.z))) * water_sky_gate(in.light.x);
            sky_seen = 0.0;
            let sh = shadow_at(in.rel, n);
            // (The clouds' shadow at `in.rel` as `shade_soft_lit`'s sun just asked it: `CLOUD_PX`.)
            let glint = bliss_water_glint(n, v, mix(1.0, sh.x, sh.y) * CLOUD_PX);
            let a2 = 1.0 - (1.0 - a) * (1.0 - f);
            return vec4((l.rgb * a * (1.0 - f) + refl * f + glint) / max(a2, 1e-3), a2);
        }
        if m.has {
            let ndv = max(dot(normalize(in.normal), -normalize(in.rel)), 0.0);
            let f = luma(mat_fresnel(m.f0, ndv)) * (1.0 - clamp(m.rough * 1.6, 0.0, 0.85));
            a = a + (1.0 - a) * f;
        }
    }
    return vec4(l.rgb, a);
}
// `glass_remix` (option 140): no lit layer, and at 1 no tint. What lies behind shows at the block's
// transmission T (the blend's 1 - alpha), and the pane adds only its Fresnel reflection of the sky
// (dimmed under cover as the water's) and the sun's glint: alpha 1 - T, colour that reflection / alpha.
// Its colour before the haze (`pre`) and its alpha; at 2 (`glass_over`) also what lies behind, tinted,
// which the hazed front goes over at its full strength. `translucent` hazes it with the water and the
// glass (first-compile, 12-04: its own two `haze_lit`s were a fifth of `fs_translucent` once inlined,
// the shader every first start waits for).
struct RemixLit {
    pre: vec3<f32>,
    a: f32,
    behind: vec3<f32>,
    glass_over: bool,
}
fn glass_remix_lit(in: VOut, albedo: vec4<f32>, cs: f32) -> RemixLit {
    var n = normalize(in.normal);
    let v = -normalize(in.rel);
    if dot(n, v) < 0.0 {
        n = -n;
    }
    let ndv = clamp(dot(n, v), 0.0, 1.0);
    let f = glass_remix_f(ndv);
    let r = reflect(-v, n);
    sky_seen = 1.0;
    let refl = water_sky(true, normalize(vec3(r.x, max(r.y, 0.03), r.z))) * water_sky_gate(in.light.x);
    sky_seen = 0.0;
    let sh = shadow_at(in.rel, n);
    let glint = bliss_water_glint(n, v, mix(1.0, sh.x, sh.y) * cs);
    let t = glass_remix_t(ndv);
    let a = max(1.0 - t, 1e-3);
    // At 2, the pane's colour too, as Remix's 8-nave_day shows it (pink, yellow and orange panes, the
    // frame texels deeper; d137): what lies behind passes at T x lerp(0.97, the texel's sRGB colour,
    // its alpha), gamma-decoded (the mod's translucent interaction, remix_source_diff.md section 1),
    // read from the solid world's copy as Bliss's glass tint does, and the sky where it holds none.
    if glass_remix_tinted() && scene.behind.z > 0.5 {
        let tint = pow(mix(vec3(0.97), pow(max(albedo.rgb, vec3(0.0)), vec3(1.0 / 2.2)), albedo.a), vec3(2.2));
        let px = vec2<i32>(in.clip.xy);
        let size = vec2<f32>(textureDimensions(textures[u32(scene.behind.x)]));
        let b = behind_at(in.clip.xy / size, size);
        var back = vec3(0.0);
        if b.w > 0.0 {
            back = textureLoad(textures[u32(scene.behind.x)], px, 0).rgb;
        } else {
            back = sky_map_at(normalize(in.rel));
        }
        return RemixLit(refl * f + glint, 1.0, back * tint * t, true);
    }
    return RemixLit((refl * f + glint) / a, a, vec3(0.0), false);
}
fn translucent(in: VOut, water_only: bool) -> vec4<f32> {
    if scene.rt.x > 2.5 {
        return plain_translucent(in);
    }
    // Water and glass each lit, then one haze for both (one copy of it in the shader, as for distant
    // terrain in `lod_color`; Android port, 11-06). The same colours.
    var pre: vec3<f32>;
    var below = vec3(0.0);
    var a: f32;
    // Behind a pane with the solid world's copy (below): what shows through it, before the pane.
    var behind = vec3(0.0);
    var glass_over = false;
    // (One copy of the glass's lighting for glass and `water_plain`'s water: two made the shader
    // much slower to compile.)
    let is_water = water_only || in.kind.x == TINT_WATER;
    let remix = !is_water && glass_remix();
    let lit_water = is_water && !water_plain(in);
    // Only legacy water uses the animated texture. Physical water gets its
    // tint from the biome, including where the bottom is visible.
    let albedo = translucent_texel(in, lit_water && land_from_sky());
    // (pack-translucent, 12-05) The clouds' shadow at the pixel asked here once for the Remix glass
    // and the water, which each had their own copy of it (22k expressions); only one of them runs.
    var cs = 1.0;
    if remix || lit_water {
        cs = cloud_shadow(in.rel);
    }
    if remix {
        let g = glass_remix_lit(in, albedo, cs);
        pre = g.pre;
        a = g.a;
        behind = g.behind;
        glass_over = g.glass_over;
    } else if lit_water {
        let wl = water(in, albedo, true, cs);
        pre = wl.pre;
        below = wl.below;
        a = wl.a;
    } else {
        let g = glass_lit(in, albedo, !is_water);
        pre = g.rgb;
        a = g.a;
        // Bliss's glass tint (composite3's Glass_Tint, on in Ronald's profile; method only, gap table
        // #17, 11-26), where the land is lit from the physical sky: what lies behind a pane of 0.1
        // opacity or more takes the pane's hue (its colour without its brightness, x 0.9 + 0.1)
        // before the pane goes over it. Done here from the solid world's copy (`scene.behind`, the far
        // land in it too) and, where it holds no world, the sky and its clouds from the sky map
        // (`sky_map_at`, without the sun's and moon's discs and the stars): before, the sky behind a
        // pane took the plain blend toward the pane's colour (deferred item, 11-26).
        if !is_water && land_from_sky() && scene.behind.z > 0.5 && albedo.a >= 0.1 {
            // What lies behind takes the one fog from the eye to it first (Bliss's
            // fogBehindTranslucent pass over the solid picture, method only; gap table "Fog behind
            // translucents"), and the pane with it the one fog to the pane after (`fs_pre_taa`), as
            // Bliss's main march: land far behind a pane had kept none past the glass.
            let px = vec2<i32>(in.clip.xy);
            let size = vec2<f32>(textureDimensions(textures[u32(scene.behind.x)]));
            let b = behind_at(in.clip.xy / size, size);
            // (The fog and the haze each asked at one place, in the same order: once inlined, every
            // call is a whole copy, and the haze is the shader's biggest.)
            var back = vec3(0.0);
            var to = normalize(in.rel) * MIST_MARCH_FAR;
            if b.w > 0.0 {
                back = textureLoad(textures[u32(scene.behind.x)], px, 0).rgb;
                to = b.xyz;
            } else {
                back = sky_map_at(normalize(in.rel));
            }
            if one_fog_on() {
                back = one_fog(back, to);
            }
            let hue = normalize(albedo.rgb + vec3(1e-4)) * 0.9 + 0.1;
            behind = back * hue * (1.0 - a);
            glass_over = true;
        }
    }
    let front = display(haze_lit(pre, in.rel, in.light.x));
    if glass_over {
        return vec4(behind + front * a, 1.0);
    }
    return vec4(below + front, a);
}

// Near water (and glass) where the cubes end fades with them, distant terrain's water taking the
// pixels it leaves: otherwise the near water ran on over the band and stopped in the meshes' steps.
// The engine draws that band with this too (no fading twin: the pack's biggest compile once, not
// twice, first-compile-2; `band_left`).
@fragment
fn fs_translucent(in: VOut) -> @location(0) vec4<f32> {
    look_init();
    if band_left(in) {
        discard;
    }
    return pass_tint(translucent(in, false), vec3(0.15, 0.35, 1.0), true);
}

// A constant water predicate lets the driver remove glass and tinted
// background shading. Keep legacy water, fog and all reflection samples.
@fragment
fn fs_water_quads(in: VOut) -> @location(0) vec4<f32> {
    look_init();
    if band_left(in) {
        discard;
    }
    return pass_tint(translucent(in, true), vec3(0.15, 0.35, 1.0), true);
}

// A face's upper layers (a grass side's overlay; `mesher::UPPER`): what `fs_translucent` draws
// for them, without its water. Water is one layer and a liquid, never an upper one, so the
// picture is the same; the engine builds these pipelines apart from the translucent ones, and
// with the water's code each took as long to compile (NVIDIA about 42 s each, 6 per pack load).
@fragment
fn fs_layers(in: VOut) -> @location(0) vec4<f32> {
    look_init();
    // A plant's upper layer (tall_tallgrass's seed heads over its tinted blades) is cut out as the
    // plant under it is and lit as it is (`fs_cutout`): lit as glass, its empty texels took the
    // sky's Fresnel share and every panel showed as a pale pane (grass-sheet, 12-06).
    if in.kind.z != 0u {
        BLADE_N = blade_normal(in);
        let du = dpdx(in.uv) * mip_scale();
        let dv = dpdy(in.uv) * mip_scale();
        let nuv = nearest_uv(in.size, in.uv, du, dv);
        mat_place(in, nuv, du, dv);
        let albedo = sample_cutout(in, nuv, du, dv);
        if albedo.a <= cutout_edge(in, nuv, du, dv, albedo.a) {
            discard;
        }
        if scene.rt.x > 2.5 {
            return pass_tint(plain_shade(in, vec4(albedo.rgb, 1.0), in.ao), vec3(1.0, 0.15, 0.15), false);
        }
        return pass_tint(vec4(shade(in, vec4(albedo.rgb, 1.0), false).rgb, 1.0), vec3(1.0, 0.15, 0.15), false);
    }
    if scene.rt.x > 2.5 {
        return pass_tint(plain_shade(in, translucent_albedo(in), in.ao), vec3(1.0, 0.15, 0.15), false);
    }
    let g = glass_lit(in, translucent_albedo(in), true);
    return pass_tint(vec4(display(haze_lit(g.rgb, in.rel, in.light.x)), g.a), vec3(1.0, 0.15, 0.15), false);
}

// Distances (blocks) over which distant terrain's textures give way to their average color.
const LOD_DETAIL: vec2<f32> = vec2(220.0, 520.0);

// Only the quantities that vary on a tile face cross the rasterizer. Keep
// distance and both tint spaces interpolated exactly as on the full vertex.
struct LodVaryings {
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) rel_dist: vec4<f32>,
    @location(1) pos_ao: vec4<f32>,
    // Both box faces and billboards compute one normal for the whole quad.
    @location(2) @interpolate(flat) normal: vec3<f32>,
    // Plain lighting consumes tint, pack lighting consumes linear color.
    // Select on the vertex side to preserve interpolation in either space.
    @location(3) paint: vec3<f32>,
    @location(4) @interpolate(flat) material: vec4<u32>,
}

fn lod_varyings(v: VOut) -> LodVaryings {
    // Tint, geometry tag and crown class each fit a byte. Keep the
    // complete fade and masked-parent word separate, including its high bits.
    let tags = v.kind.x | (v.kind.y << 8u) | (v.kind.w << 16u);
    return LodVaryings(v.clip, vec4(v.rel, v.dist), vec4(v.pos, v.ao),
        v.normal, select(v.color, v.tint, scene.rt.x > 2.5), vec4(v.layer, v.slot, tags, v.kind.z));
}

fn lod_surface(v: LodVaryings) -> VOut {
    var face: VOut;
    face.clip = v.clip;
    face.rel = v.rel_dist.xyz;
    face.dist = v.rel_dist.w;
    face.uv = v.rel_dist.xz;
    face.pos = v.pos_ao.xyz;
    face.ao = v.pos_ao.w;
    face.normal = v.normal;
    face.color = v.paint;
    face.tint = v.paint;
    face.layer = v.material.x;
    face.slot = v.material.y;
    let tags = v.material.z;
    face.kind = vec4(tags & 255u, (tags >> 8u) & 255u, v.material.w, tags >> 16u);
    face.glow = 0xffffffffu;
    face.light = vec4(1.0, 0.0, 0.0, 0.0);
    return face;
}

// Distant terrain (`client::lod`): faces of boxes with their blocks' textures, laid over the
// world block by block (`lod_albedo`), under open sky. Upstream Weft's LOD records (the prelude's
// `lod_pos`, `lod_corner(w0, w2, w3, corner)`), placed as the engine's `lod_vertex` places them
// (lod-ab, 11-28: the pack still read the old far-grid records after the lod-paging merge, and
// world.wgsl did not build). Far plants (cross planes) are left out: this shader textures by
// world position and has no plane coordinates for them, the look it had before they existed.
fn lod_vertex(vi: u32, ii: u32, cut: bool, position_only: bool, coverage_only: bool) -> VOut {
    let origin = origins[ii];
    let data = u32(origin.w);
    var out: VOut;
    let f = vi / 4u;
    let w0 = records[f * 4u];
    let w1 = records[f * 4u + 1u];
    let w2 = records[f * 4u + 2u];
    let w3 = records[f * 4u + 3u];
    let dir_raw = lod_dir(w0);
    let covered = ((w3 >> LOD_FACE_COVER_SHIFT) & 1u) != 0u;
    let partial = ((w0 >> LOD_FACE_PARTIAL_SHIFT) & 1u) != 0u;
    let kind_raw = lod_tint(w0);
    // chiacraft (lod-ab step 2b): a far leaf box tinted from the table is leaves as any other. Only
    // on a covered face: elsewhere the field is the tint kind, and kind 3 is water (fc3: far water
    // tinted as grass, a pale yellow bay).
    let table_leaves = covered && kind_raw == LOD_FACE_TABLE_LEAVES;
    // chiacraft (forest-floor, 12-07): a far top with floor patches (`lod_set_floor`): its block
    // light bits hold its biome and whether its ground is tinted as grass; its tint field the
    // floor's share; word 1 the floor's colour.
    let floor = covered && kind_raw >= LOD_FACE_FLOOR;
    let floor_bits = ((w2 >> LOD_FACE_LIGHT_RG_SHIFT) & 63u) | (((w3 >> LOD_FACE_LIGHT_B_SHIFT) & 7u) << 6u);
    let floor_grass = floor && (floor_bits >> 8u) != 0u;
    let kind = select(kind_raw, LOD_FACE_FILLED_LEAVES, table_leaves);
    let plant = partial && covered && kind == LOD_FACE_PLANT;
    // A far plant past where the tufts stop (`grass_reach`) stands as a far tuft instead (`FAR_TUFT_*`):
    // its one record drawn as an upright plane turned to the eye (below). Ronald 12-03: tufts far
    // out like Bliss; 12-04: "where tufts must stop, darken the ground by its plant cover". Medium's
    // view of 8 ended the tufts at 128 blocks and its far ground stood pale beside Bliss + DH (r34:
    // median luma 126 against 90).
    let cover = plant && dir_raw == 0u && grass_reach() > 0.0;
    let dir = select(dir_raw, 3u, cover);
    // A tile the cubes cover whole, or a far plant (but the one face laid as cover): not drawn.
    if ((data >> LOD_DRAW_COVERED_SHIFT) & 1u) != 0u || (plant && !cover) {
        out.clip = vec4(0.0, 0.0, -1.0, 1.0);
        return out;
    }
    // A merged far cell of leaves (whole, not a box part) is leaves, not a grass wall.
    let cell_leaves = covered && !partial && kind == LOD_FACE_FILLED_LEAVES;
    let grass_wall = covered && !partial && dir != 3u && !cell_leaves;
    // chiacraft (12-04): a far leaf block's box (`lod_box`, always partial: a tree's leaves drawn
    // block by block, as the finest far tiles and box-model leaves are) is leaves too: lit as a
    // crown and given its stand's colour, as a merged cell. Without it Medium's spruce stands just
    // past the view of 8 stayed flat blue-grey boxes ("other covered", hv1202 r39 M80).
    let box_leaves = covered && partial && kind == LOD_FACE_FILLED_LEAVES;
    let far_leaves = cell_leaves || box_leaves;
    // chiacraft (worldpass, 12-05, `core:lod_cells_l1`): a level-1 tile's merged leaf cell stands in
    // for the leaf blocks' boxes the finer tiles draw, so it is shaded as they are (w 4). Crown-lit
    // (w 6) its lone trees came out lime beside the finer tiles' (lwc_5).
    let fine_cell = cell_leaves && ((data >> LOD_DRAW_FINE_SHIFT) & 1u) != 0u;
    // Vanilla's corner shade on the ground's box faces (`lod_ao`; after upstream Weft f69243fd),
    // the quad split along its lighter diagonal, as the cubes'.
    // chiacraft (farwater-depth, 12-06): a see-through sea's top carries its depth (1..15) in the
    // AO byte (the engine's `lod.rs`), not corner shade.
    // chiacraft (far-water-match, 12-08, `core:far_water_blend`): a sea top by a biome border carries
    // 0x80 | corner shares << 4 | depth in that byte, the other biome in its block light bits and more
    // shares in its sky bits (the engine's `lod_set_water_blend`): not corner shade either, and its
    // tint mixed per corner below. Read as shade it laid a dark one-block band along the border.
    let ao_byte = w3 >> 24u;
    let water_mix = dir == 3u && !covered && !partial && kind_raw == TINT_WATER && (ao_byte & 0x80u) != 0u && ao_byte != 0xFFu;
    let sea_top = (dir == 3u && !covered && !partial && kind_raw == TINT_WATER && ao_byte <= 15u) || water_mix;
    let a = select(lod_ao(w3), vec4(3u), grass_wall || cover || sea_top);
    var c = vi % 4u;
    if a.x + a.z < a.y + a.w {
        c = (c + 1u) % 4u;
    }
    let scale = exp2(f32((data >> LOD_DRAW_SCALE_SHIFT) & LOD_DRAW_SCALE_MASK));
    let corner = CORNERS[dir * 4u + c];
    let at = lod_corner(w0, w2, w3, corner);
    var local = (lod_pos(w0, w2) + at) * vec3(scale, 1.0, scale) - vec3(0.0, 0.125, 0.0);
    // chiacraft (lod-morph): fading over its parent, the ground slides to it (the engine's `lod_morph`).
    // A rigid box has the same signed plane distance at all four corners.
    // Skip tint and mask work on its back faces. Leave billboards, morph
    // slots, grazing faces and orthographic shadow maps to the rasterizer.
    let rigid = partial || ((data >> LOD_DRAW_MORPH_SHIFT) & LOD_DRAW_MORPH_MASK) == 0u;
    // lod_morph returns zero for rigid faces. Project their final position
    // once, sharing it between the facing test and both depth/color passes.
    if !rigid {
        local.y += lod_morph(data, w0, w2, at);
    }
    var pos = finish(local, vec4<i32>(origin.xyz, 0));
    if !cover && rigid && scene.view_proj[3].w == 0.0 {
        if dot(pos.xyz, FACE_DIRS[dir]) > 0.25 {
            out.clip = vec4(0.0, 0.0, -1.0, 1.0);
            return out;
        }
    }
    var tuft_normal = vec3(0.0, 1.0, 0.0);
    var tuft_root = vec3(0.0);
    if cover {
        // An upright tuft (Ronald 12-03: tufts far out like Bliss): a plane turned to the eye at a
        // spot in the plant's cell, on the ground its block stands on, as tall as the plant's model
        // (the record's box top, `detail::plant_record`) and narrower at its top. Flat squares on the
        // ground could only darken their own cell: at a slant Bliss's tufts hide the lit ground
        // behind them (hv66: a third more of the far hill in shade with 5 % of its cells planted).
        let cell = lod_pos(w0, w2);
        // chiacraft (far-tree-cover, 12-09, the engine's `core:far_plant_samples`): a coarse cell's
        // record may hold one of its samples (its x and z edges, sixteenths of the cell, round the
        // sample's block): stood there, as wide as its share of the cell. A whole-cell record as before.
        let edge = vec4<f32>(vec4<u32>(w3, w3 >> 5u, w3 >> 10u, w3 >> 15u) & vec4(31u)) / 16.0;
        let share = max(edge.y - edge.x, 1.0 / 16.0);
        let spot = select(0.5 * (edge.xz + edge.yw), far_cover_corner(cell, vec2(0.5)), share >= 1.0);
        // Plant AO stores the packed cell width (0xff on older tiles).
        let width = select(f32(ao_byte), 1.0, ao_byte == 255u);
        let foot = (cell + vec3(spot.x, 0.0, spot.y) * width) * vec3(scale, 1.0, scale) - vec3(0.0, 0.125, 0.0);
        tuft_root = foot;
        let eye = finish(foot, vec4<i32>(origin.xyz, 0)).xyz;
        // Turned so the top face's corners (x across, z up) keep their winding toward the eye.
        let side = normalize(vec2(eye.z, -eye.x) + vec2(1e-4, 0.0));
        let up = corner.z;
        let tall = lod_corner(w0, w2, w3, vec3(0.0, 1.0, 0.0)).y * FAR_TUFT_HEIGHT;
        let half = 0.5 * FAR_TUFT_WIDTH * pow(scale * width * share, FAR_TUFT_SPREAD) * mix(1.0, FAR_TUFT_TAPER, up) * (corner.x * 2.0 - 1.0);
        local = foot + vec3(side.x * half, up * tall, side.y * half);
        pos = finish(local, vec4<i32>(origin.xyz, 0));
        // Lit as an upright blade facing the eye, tipped a little up (`FAR_TUFT_TIP`): a high sun
        // barely reaches it, so at noon it stands dark against its lit ground as Bliss's do (hv69:
        // lit as the ground's top, a tuft came out as bright as the grass around it).
        tuft_normal = normalize(vec3(-eye.x, 0.0, -eye.z) * inverseSqrt(max(dot(eye.xz, eye.xz), 1e-6)) + vec3(0.0, FAR_TUFT_TIP, 0.0));
    }
    // chiacraft (prepass-cost, 12-05): `vs_lod_cut`'s faces whose every pixel `fs_lod` and
    // `fs_lod_depth` would leave out (`lod_hidden`, not `faded`): no triangle at all, in the far depth
    // prepass nor in its shading on that depth.
    if cut && !cover && (partial || abs(FACE_DIRS[dir].y) > 0.5) && lod_face_cut(w0, w2, w3, dir, scale, origin) {
        out.clip = vec4(0.0, 0.0, -1.0, 1.0);
        return out;
    }
    out.clip = scene.view_proj * pos;
    // Reverse-Z: a fallback wall sharing a plane with loaded geometry stays behind it.
    out.clip.z -= abs(out.clip.z) * 0.00001;
    // chiacraft (masked parent, LOD review M2 follow-up): a masked parent sits a little further back (1e-4 of its
    // distance: 0.2 b at 2 km), so where it draws over a child drawn in part the child's kept tiles win the depth
    // test instead of fighting it.
    if (data >> LOD_DRAW_MASKED_SHIFT) != 0u {
        out.clip.z -= abs(out.clip.z) * 0.0001;
    }
    if position_only {
        return out;
    }
    out.dist = length(pos.xyz);
    out.rel = pos.xyz;
    // LOD passes carry one flat texture ID. Depth, shadows and physical
    // water never need animation frames. Resolve them in lod_material only
    // for surviving color fragments, leaving interpolated biome tint here.
    out.layer = w1 & FACE_TEX_MASK;
    // No block shader; its biome for the snow lying (`snow_cover`), unless a merged far cell's
    // colour holds its place (`covered`).
    out.slot = select(select(slot_biome(w1 >> FACE_BIOME_SHIFT), 0u, covered), slot_biome(floor_bits & 255u), floor);
    // A little of the near blocks' corner shading: their slopes' sides darker than their tops.
    let o = origin + g.cam_cube;
    // A wall a little behind its box, as the engine's `lod_vertex`: it lies on the line between two
    // columns and is of the one it stands in (`lod_hidden`).
    // A blade belongs to the block supporting its root. Testing its tip
    // against the streamed cube or quadrant above could leave it floating.
    out.pos = vec3<f32>(o.xyz * 16) + select(local - FACE_DIRS[dir] * 0.25, tuft_root, cover);
    out.normal = select(FACE_DIRS[dir], tuft_normal, cover);
    out.ao = mix(0.85, 0.95, clamp(out.normal.y, 0.0, 1.0)) * mix(0.55, 1.0, f32(a[c]) / 3.0);
    // Not traced: it is past the blocks the client keeps. Its tint kind, so far water is drawn as
    // water (and far leaves as leaves); z the tile's fade between detail levels + 1 (`lod_faded`).
    let tint_kind = select(select(kind, 0u, covered), TINT_GRASS, floor_grass);
    out.kind = vec4(tint_kind, select(select(1u, 3u, partial), FAR_COVER_MARK, cover), (data & LOD_DRAW_FADE_MASK) + 1u, 0u);
    // chiacraft (masked parent, `core:lod_masked_parent`): a parent drawn over part of itself carries the quadrants
    // it draws and its level over the fade's 17 bits (`lod_quad_cut`; a masked parent is L1+, so level 0 is any other).
    if (data >> LOD_DRAW_MASKED_SHIFT) != 0u {
        out.kind.z |= (((data >> LOD_DRAW_QUADS_SHIFT) & LOD_DRAW_QUADS_MASK) << LOD_KIND_QUADS_SHIFT)
            | (((data >> LOD_DRAW_MASK_LEVEL_SHIFT) & LOD_DRAW_MASK_LEVEL_MASK) << LOD_KIND_LEVEL_SHIFT);
    }
    // Fades, masked parents, walls and water still need their exact
    // coverage. No pass reading only depth needs the crown or biome tint.
    if coverage_only {
        return out;
    }
    // y: 1 (not traced), and 2 for a box part's face (`lod_hidden`).
    // A merged far cell of leaves (an imported world's trees: blocks, not the forest's crowns) is
    // covered, so without a mark it reached the fragment with no crown flag and none of the crowns'
    // or leaves' light: flat blue-grey boxes against Bliss + Distant Horizons' green (hv1202 r22c).
    // Marked w 5 (`lod_color`): lit as a crown (the sun and sky through it), its colour from the
    // leaves' opaque texels and no turned-face shade (look_crown_test 32 + 8 + 2, the sweep's best:
    // green 11-21 % against 3-5 %, Bliss 17-24; Ronald 12-03 "Yes, make default").
    // Since 12-04 (bliss-medium, sheets mint_15_ab / mint_16_ab; Ronald "ah yes pls fix"): marked w 6,
    // lit both ways, the leaves' texel colour under the land's light (w 4) and the crown light above,
    // and the two mixed half and half (`fs_lod_far`, `cell_crown_share`), in one pass since 12-04: the
    // crown terms at half weight (`CROWN_SHARE`; two passes cost +0.4 ms at 15 on the 5090). Crown-lit alone, the far
    // jungle at the vista (15) and the far islands (16) came out flat bright mint where Bliss + DH's
    // are natural dark green; texel-lit alone, 16's islands went dark grey-blue, duller than Bliss
    // (far greens, median: 15 Bliss 97 176 152, crown-lit 81 186 152, texels 110 176 152; 16 109 161
    // 122 / 109 183 139 / 103 128 101).
    // `base:look_crown_test` (sweep, 0 as made): 128 leaves the cell unmarked (as before 12-03),
    // 32 gives it the full crown treatment (w 1), 64 only the opaque-texel colour (w 4, every far
    // leaf), 256 the merged cells' crown light of 12-03 alone (w 5); 512 / 1024 the blend at 0.3 /
    // 0.7 crown, for A/Bs.
    let ct = u32(fantasy_opt(OPT_CROWN_TEST));
    var w = 0u;
    if far_leaves && (ct & 128u) == 0u {
        if (ct & 32u) != 0u {
            w = 1u;
        } else if (ct & 64u) != 0u || box_leaves || fine_cell {
            // A leaf block's box: its leaves' texel colour only, no crown light. Lit as a crown, the
            // spruce stands at Medium's view edge came out lime and lit alike on every side where
            // Bliss's are dark green with dark undersides (hv1202 r44 M80: crown 94, texels 86,
            // Bliss 74).
            w = 4u;
        } else if (ct & 256u) != 0u {
            w = 5u;
        } else {
            w = 6u;
        }
    }
    // A far leaf face of the finer tiles (a leaf block's own textured face, tinted as leaves, not
    // merged into a cell), for the class debug below.
    let fine_leaf = !covered && kind != 0u && kind != TINT_GRASS && kind != TINT_WATER;
    // `look_crown_test` 2048 (debug, r26 F2 dark patch): each face drawn in its class's colour
    // (`lod_color`): w 10 merged leaf cell, 11 a finer tile's leaf face, 12 far plant, 13 grass wall,
    // 14 other covered, 15 other.
    if (ct & 2048u) != 0u {
        w = select(select(select(select(select(15u, 14u, covered), 13u, grass_wall), 12u, plant), 11u, fine_leaf || box_leaves), 10u, cell_leaves);
    }
    out.kind.w = w;
    var tint = vec3(1.0);
    if covered {
        // A covered face's own colour (rgb565 times the gain), as the engine's `lod_vertex`.
        let rgb = w1 >> FACE_BIOME_SHIFT;
        tint = f32(LOD_FACE_COVER_GAIN) * vec3(f32(rgb >> 11u) / 31.0, f32((rgb >> 5u) & 63u) / 63.0, f32(rgb & 31u) / 31.0);
        // A far plant's cover: its colour as the tuft's own shade and the shadow it casts show it.
        if cover {
            tint *= FAR_TUFT_SHADE * mix(FAR_TUFT_BASE, 1.0, corner.z);
        }
        // chiacraft (lod-ab step 2b, `core:lod_leaf_table`): a far leaf box carries its biome and
        // tint kind instead (`lod_leaf_table`), tinted from the live table as the cubes are.
        if table_leaves {
            // lod_leaf_table stores the biome even for untinted leaves.
            out.slot = slot_biome(rgb & 1023u);
            let k = rgb >> 10u;
            tint = vec3(1.0);
            if k != 0u {
                tint = unpack_rgb(biomes[(rgb & 1023u) * g.extra.z + k - 1u]);
                tint = handover_tint(k, o.xz * 16 + vec2<i32>(round(local.xz)), pos.xyz, tint);
            }
        }
        // chiacraft (forest-floor, 12-07): the ground tinted from the live table (the seasons), the
        // floor's colour mixed in after by its share, as the engine's `lod_floor_tint`.
        if floor {
            var ground = vec3(1.0);
            if floor_grass {
                ground = unpack_rgb(biomes[(floor_bits & 255u) * g.extra.z + TINT_GRASS - 1u]);
            }
            tint = mix(ground, tint, f32(kind_raw - LOD_FACE_FLOOR + 1u) / f32(LOD_FACE_FLOOR_LEVELS));
        }
        if grass_wall {
            out.ao = mix(out.ao, 1.0, 0.65);
        }
        // A merged far cell of leaves: its stand's colour too.
        if far_leaves {
            tint *= stand_hue(out.pos.xz);
        }
    } else if kind != 0u && frames[g.extra.x + (w1 & FACE_TEX_MASK)] == 0u {
        // Not with an overlay: then the tint is the overlay's, and far off only the base is drawn (a
        // cherry's pink blossom tinted whole came out brown-red).
        tint = unpack_rgb(biomes[(w1 >> FACE_BIOME_SHIFT) * g.extra.z + kind - 1u]);
        if water_mix {
            let b_bits = (w3 >> LOD_FACE_LIGHT_B_SHIFT) & 7u;
            let other = ((w2 >> LOD_FACE_LIGHT_RG_SHIFT) & 63u) | ((b_bits & 1u) << 6u);
            let shares = ((ao_byte >> 4u) & 7u) | (((w0 >> LOD_FACE_SKY_SHIFT) & 7u) << 3u) | ((b_bits >> 1u) << 6u);
            let ci = u32(corner.x > 0.5) + 2u * u32(corner.z > 0.5);
            tint = mix(tint, unpack_rgb(biomes[other * g.extra.z + kind - 1u]), f32((shares >> (2u * ci)) & 3u) / 3.0);
        }
        if sea_top && (u32(scene.behind.w) & 512u) != 0u {
            tint = handover_tint(kind, o.xz * 16 + vec2<i32>(round(local.xz)), pos.xyz, tint);
        }
        // Its stand's colour on a leaf (`stand_hue`), as the near leaves take it.
        if kind != TINT_GRASS && kind != TINT_WATER {
            tint *= stand_hue(out.pos.xz);
        }
    }
    out.tint = tint;
    out.color = pow(tint, vec3(2.2)) * select(vec3(1.0), foliage_test(), tint_kind == TINT_GRASS || tint_kind == TINT_FOLIAGE);
    return out;
}

// Same clip arithmetic and invariant as the equal-depth color pass. Open
// terrain has no fragment shader here, so no shading attributes are exported.
@vertex
fn vs_lod_depth_open(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> @builtin(position) @invariant vec4<f32> {
    return lod_vertex(vi, ii, false, true, true).clip;
}

@vertex
fn vs_lod_depth_mask(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> LodVaryings {
    return lod_varyings(lod_vertex(vi, ii, fantasy_opt(OPT_LOD_CUT) > 0.5, false, true));
}

@vertex
fn vs_lod_depth_edge(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> LodVaryings {
    return lod_varyings(lod_vertex(vi, ii, false, false, true));
}

@vertex
fn vs_lod(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> LodVaryings {
    return lod_varyings(lod_vertex(vi, ii, false, false, false));
}

// chiacraft (prepass-cost, 12-05): `vs_lod` for the far tiles in the cubes' mask laid first and
// then shaded on their depth (the engine's `lod_depth_pipes` and `lod_on_depth`, slot 0), with
// `base:look_lod_cut` (option 158, 1 as made): a top face or a box part's face lying wholly in
// one column and 16-block layer the cubes show, fully faded in, nearer than the band where the
// cubes end, has every pixel left out by `lod_hidden` (none `faded`), so it gets no triangle. Its
// vertices were the far prepass's and the far shading's cost: at Medium on the 3060 those tiles
// were 619k of the spawn's 1098k far quads (pw1b).
@vertex
fn vs_lod_cut(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> LodVaryings {
    return lod_varyings(lod_vertex(vi, ii, fantasy_opt(OPT_LOD_CUT) > 0.5, false, false));
}

// Whether every pixel of a far face (the record `w0`, `w2`, `w3` facing `dir`, cells `scale` wide,
// in the tile at `origin`) is one `fs_lod` leaves to the cubes: `lod_taken` true there (its column
// shown in part 0 at its layer, its fade done, out of the band) and `faded` false. Its four
// corners as `in.pos` (pushed back a quarter block, as `lod_vertex`'s) all in one column and one
// layer; each corner's distance from the camera, plus a block for the push, short of the band.
fn lod_face_cut(w0: u32, w2: u32, w3: u32, dir: u32, scale: f32, origin: vec4<i32>) -> bool {
    let o = vec3<f32>((origin + g.cam_cube).xyz * 16);
    let end = f32(g.extra.y & 65535u);
    let near = end - max(f32(g.extra.y >> 16u), 1.0) - 1.0;
    var lo = vec3(1e9);
    var hi = vec3(-1e9);
    for (var c = 0u; c < 4u; c++) {
        let local = (lod_pos(w0, w2) + lod_corner(w0, w2, w3, CORNERS[dir * 4u + c])) * vec3(scale, 1.0, scale) - vec3(0.0, 0.125, 0.0);
        let rel = finish(local, vec4<i32>(origin.xyz, 0)).xyz;
        if end > 0.0 && length(rel.xz) > near {
            return false;
        }
        let p = o + local - FACE_DIRS[dir] * 0.25;
        lo = min(lo, p);
        hi = max(hi, p);
    }
    // One column and layer: the corners' cells, the far edge's own (a corner on the line ends there).
    let a = floor(lo / 16.0);
    let b = ceil(hi / 16.0) - 1.0;
    if any(a != b) {
        return false;
    }
    let mid = (lo + hi) * 0.5;
    if !lod_shown(mid, 0u) {
        return false;
    }
    let half = i32(g.extra.w & 0x7FFFFFu);
    let w = 2 * half + 1;
    let col = vec2<i32>(floor(mid.xz / 16.0));
    let i = u32(((col.y % w) + w) % w * w + ((col.x % w) + w) % w);
    let header = 2u * ((u32(w * w) + 31u) / 32u);
    let fades = header + 2u + u32(w * w) * (lod_mask[header + 1u] & 0x7FFFFFFFu);
    return ((lod_mask[fades + i / 4u] >> ((i % 4u) * 8u)) & 255u) == 255u;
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

// A distant tile fading in or out between detail levels (the engine's `lod_fade_visible`): the
// pixels its fade (`vs_lod`'s `kind.z`, 0 for anything else) leaves out.
fn lod_faded(in: VOut) -> bool {
    let z = in.kind.z & LOD_KIND_FADE_BITS;
    if z == 0u {
        return false;
    }
    let fade = f32(z - 1u) / f32(LOD_DRAW_FADE_MASK) * 3.0 - 1.0;
    if fade > 1.0 {
        return false;
    }
    let t = lod_threshold(in.clip.xy);
    if fade < 0.0 {
        return t < fade + 1.0;
    }
    return t >= fade;
}

// chiacraft (masked parent, `core:lod_masked_parent`): `kind.z` of a far tile: the fade + 1 in its low 17 bits, then
// a masked parent's quadrants (bit x + 2 z) and its level (0: not masked; `vs_lod`).
const LOD_KIND_FADE_BITS: u32 = 0x1ffffu;
const LOD_KIND_QUADS_SHIFT: u32 = 17u;
const LOD_KIND_LEVEL_SHIFT: u32 = 21u;

// Whether this pixel of a masked parent lies in a quadrant its children's tiles draw (the engine's `lod_quad_cut`).
// Its tile's origin is a multiple of its size, so the quadrant is the parity of `pos` (a wall's taken a little
// behind it, in the column its box stands in) over half of it.
fn lod_quad_cut(in: VOut) -> bool {
    let level = (in.kind.z >> LOD_KIND_LEVEL_SHIFT) & 15u;
    if level == 0u {
        return false;
    }
    let half = f32(16u << level);
    let q = u32(i32(floor(in.pos.x / half)) & 1) + 2u * u32(i32(floor(in.pos.z / half)) & 1);
    return ((in.kind.z >> (LOD_KIND_QUADS_SHIFT + q)) & 1u) == 0u;
}

// Far water (distant terrain's): deep, a dark mirror of the sky with the sun's path on it, as Photon's
// and Bliss's far seas are (Planner, 11-05: "its far water is a flat dark mirror reflecting the sky").
// Through `water()` it took the near water's shallow depth and bottom, and read pale and milky.
// (Before the haze, which `lod_color` adds once for land and water.)
// Near and far water's share of what they mirror at a look `ndv` (cosine to the normal): a fourth
// power from 0.04, as the screen's reflections (`post/reflect.wgsl`). Muted navy water as Bliss's
// in its own world, not a pale mirror (Far view, 11-06).
fn water_fresnel(ndv: f32) -> f32 {
    let c = 1.0 - clamp(ndv, 0.0, 1.0);
    // Bliss's (`OPT_WATER_MIRROR`): a fifth power from 0.02.
    return mix(0.04 + 0.96 * pow(c, 4.0), 0.02 + 0.98 * pow(c, 5.0), water_mirror());
}
fn water_mirror() -> f32 {
    return clamp(fantasy_opt(OPT_WATER_MIRROR), 0.0, 1.0);
}
// The rise the mirrored sky is taken at: `WATER_SKY_LIFT`, or all of it with Bliss's mirror.
fn water_sky_lift() -> f32 {
    return mix(WATER_SKY_LIFT, 1.0, water_mirror());
}
// Deep water's colour (what its body sends back, times the light), near and far alike: a navy
// (was a murky teal, (0.022, 0.072, 0.066) near and (0.014, 0.045, 0.045) far).
const WATER_DEEP: vec3<f32> = vec3(0.018, 0.045, 0.085);
// How much of a reflected ray's rise the mirrored sky is taken at (lower: nearer the horizon's pale
// band), near and far alike.
const WATER_SKY_LIFT: f32 = 0.85;

// Bliss's sun on water (all_translucent's WATER_SUN_SPECULAR, method only): its direct light (the
// sun x n.l x the shadows) x one GGX at roughness 0.035 (^2.5, as its GGX takes it) from 0.02,
// Schlick in its exp2 form, its visibility term; no cap, no sparkle lobe, no horizon fade: a very
// bright, narrow path that the bloom spreads. Near and far water alike.
// What water and glass mirror along `dir`: where the land is lit from the physical sky (`bliss`) the
// sky with its clouds (`sky_map_at`, as Bliss's water reads its sky map; gap table #16, 11-26), else
// the sky alone.
fn water_sky(bliss: bool, dir: vec3<f32>) -> vec3<f32> {
    if bliss {
        return sky_map_at(dir);
    }
    return sky_color(dir);
}

// Glass retains its original highlight and visibility response.
fn bliss_water_glint(n: vec3<f32>, v: vec3<f32>, shadow: f32) -> vec3<f32> {
    return surface_glint(n, v, shadow, 0.0, false);
}

fn water_glint(n: vec3<f32>, v: vec3<f32>, shadow: f32, footprint: f32) -> vec3<f32> {
    return surface_glint(n, v, shadow, footprint, true);
}

fn surface_glint(n: vec3<f32>, v: vec3<f32>, shadow: f32, footprint: f32, water: bool) -> vec3<f32> {
    let l = light_dir();
    let nl = clamp(dot(n, l), 0.0, 1.0);
    if nl == 0.0 || shadow == 0.0 {
        return vec3(0.0);
    }
    let hv = normalize(l + v + vec3(0.0, 1e-4, 0.0));
    let nh = max(dot(n, hv), 0.0);
    // The shortest wave cells are about 0.55 blocks across. Use a
    // bounded slope variance estimate as the footprint spans those cells.
    let variance = smoothstep(0.10, 0.85, footprint);
    let rough = 0.00013 + 0.00045 * variance + 0.00032 * local_rain();
    let r = select(pow(0.035, 2.5), rough, water);
    let lh = clamp(dot(hv, l), 0.0, 1.0);
    let f_ggx = 0.02 + 0.98 * exp2((-5.55473 * lh - 6.98316) * lh);
    if water {
        // The sky draws a finite solar disc. In half-vector space its
        // transverse radius grows at grazing incidence. Broaden only
        // that axis, conserving the GGX lobe's integral. Without this
        // the sun can fall between samples across the reflection.
        let side = cross(n, v);
        let cross_slope = dot(hv, side);
        let tangent2 = max(1.0 - nh * nh, 0.0);
        let across2 = min(tangent2, cross_slope * cross_slope / max(dot(side, side), 1e-6));
        let disc = 0.000055 * smoothstep(0.0, 0.04, scene.sun.y) * clamp(fantasy_opt(OPT_SUN_DISC), 0.0, 1.0);
        let along = r + disc;
        let across = r + disc / max(lh * lh, 0.0025);
        let den = nh * nh + (tangent2 - across2) / along + across2 / across;
        let d_water = inverseSqrt(along * across) / (3.14159265 * den * den);
        // Height-correlated Smith visibility. Apply the incident cosine
        // once so the reflected sun stays visible at grazing angles.
        let nv = clamp(dot(n, v), 0.001, 1.0);
        let gv = nl * sqrt(nv * nv * (1.0 - r) + r);
        let gl = nv * sqrt(nl * nl * (1.0 - r) + r);
        let vis = 0.5 / max(gv + gl, 1e-5);
        let spec = nl * d_water * f_ggx * vis;
        // Integrate small unresolved facets in reflection space. The
        // disc contributes a compact core across the sun path and a
        // longer tail along the ripples. Keep terrain and cloud visibility.
        let reflected = reflect(-v, n);
        let delta = reflected - l;
        let ray_error = dot(delta, delta);
        var filtered = spec;
        if disc > 0.0 && ray_error < 0.12 {
            // At grazing angles cross-slope variation projects to a
            // narrow streak. Keep the disc and a footprint floor so
            // unresolved waves still give a continuous path.
            let grazing = 1.0 - smoothstep(0.06, 0.38, lh);
            let floor2 = mix(0.45, 0.075 + 0.10 * variance, grazing);
            let width2 = 4.0 * (disc + r * max(lh * lh, floor2));
            let height2 = 4.0 * (disc + r * mix(2.5, 1.35, grazing));
            // Resolve the reflected disc in its own tangent plane.
            // Chord distance in world Y used to collapse the long axis
            // as the sun rose. Horizontal and elevation slopes are
            // orthogonal here even on tilted facets.
            let horizontal = vec2(-l.z, l.x);
            let lateral = dot(delta.xz, horizontal);
            let dx2 = min(ray_error, lateral * lateral / max(dot(horizontal, horizontal), 1e-6));
            let radius2 = dx2 / width2 + (ray_error - dx2) / height2;
            let norm = inverseSqrt(width2 * height2) / 6.2831853;
            let solar = exp(-0.5 * radius2) * norm;
            let weight = (0.55 + 0.22 * grazing) * (1.0 - smoothstep(0.04, 0.12, ray_error))
                * smoothstep(0.0, 0.04, scene.sun.y) * smoothstep(0.0, 0.05, nl);
            // Short ripples carry the sun down the water toward the
            // viewer. Keep a narrow cross-section and a longer vertical
            // tail. Normalize both axes and fade into rough water.
            let resolve = grazing * (1.0 - local_rain()) * (1.0 - 0.65 * variance);
            let streak = exp(-0.5 * (2.6 * dx2 / width2 + 0.33 * (ray_error - dx2) / height2))
                * norm * sqrt(2.6 * 0.33);
            filtered = mix(spec, mix(solar, streak, 0.72 * resolve) * f_ggx, weight);
        }
        return palette().sun * light_strength() * (shadow * filtered);
    }
    let den = nh * nh * r - nh * nh + 1.0;
    let d_ggx = r / (3.14159265 * den * den);
    let k2 = 0.25 * r;
    return palette().sun * light_strength() * nl * shadow * (nl * d_ggx * f_ggx / (lh * lh * (1.0 - k2) + k2));
}

// chiacraft (shader-repair, 12-11): far water over the far ground drawn under it, as near water over
// its bed (`water_under`), in the passes drawn after the solid world's copy (`fs_lod_surface`,
// `fs_lod_far_water` call `far_bed_seen` first; `fs_lod`'s opaque pass has no copy yet). Before it far
// water was a body 12 blocks deep with no floor: pale teal beside the near water, which shows its dark
// bed, so from high up the cubes' water stood as a dark disc round the camera with a bright rim where
// the two met (flyFresh1, 157 blocks over a lake). The engine's far water got the same in
// far-water-match (`far_bed_behind`, 12-08); the pack's had not. `far_water_lit` takes the body over
// `FAR_THROUGH` blocks where the bed was found and leaves it, with the bed, in `FAR_BELOW` (x its share
// past the surface's mirror), which the pass adds after the haze, as `translucent` adds near water's
// `below`. The bed's lookup stays out of `lod_color`, which `fs_lod` and `fs_lod_end` share: inlined
// there it brought Apple's GPU compiler down on the calm versions (pack-lod-metal's crash, 12-05).
var<private> FAR_THROUGH: f32 = -1.0;
var<private> FAR_BED: vec3<f32> = vec3(0.0);
var<private> FAR_GONE: vec3<f32> = vec3(1.0);
var<private> FAR_BELOW: vec3<f32> = vec3(0.0);

// What of open land's light a floor `depth` blocks under still water keeps, as the cubes light theirs:
// the sky light falls by one a block of water (the engine's `light::step`, water's opacity), and the
// land's light takes it as `light_on_bliss` does, the sky's fill by Bliss's lightmap curve and the
// sun by its fallback gate (`sky_sun_mask_cs`), each weighed by its share of a level floor's light
// now; off the Bliss path the vanilla brightness curve and the old gate.
fn far_bed_light(depth: f32) -> vec3<f32> {
    let lm = clamp((15.0 - depth) / 15.0, 0.0, 1.0);
    let p = palette();
    let fill = p.ambient * 1.75 * look_knob(OPT_FILL);
    let sun = p.sun * light_strength() * max(light_dir().y, 0.0);
    var curve = brightness_curve(lm);
    var gate = smoothstep(0.86, 0.94, lm);
    var open = 1.0;
    if land_from_sky() {
        let steep = look_knob(OPT_SHADE);
        let l = min(max(lm - 0.05, 0.0) * 1.06, 1.0);
        curve = (pow(l, 15.0 * steep) * 2.0 + pow(l, 2.5 * steep)) * 0.5;
        gate = clamp((l - 0.8) * 25.0, 0.0, 1.0);
        open = 1.5;
    }
    return (fill * curve + sun * gate) / max(fill * open + sun, vec3(1e-5));
}

// The far ground under the far water pixel, seen through `FAR_THROUGH` blocks of it (left -1 where the
// copy shows nothing under the surface): water_under's floor, without its refraction and caustics (a
// far pixel is blocks wide), in `FAR_BED`. Where the land is lit from the physical sky the floor alone
// (`far_water_lit` adds the body over `FAR_THROUGH`); else the floor x what passes, `FAR_GONE`, and
// the old body's colour over the rest.
fn far_bed_seen(in: VOut) {
    if scene.behind.z < 0.5 {
        return;
    }
    let size = vec2<f32>(textureDimensions(textures[u32(scene.behind.x)]));
    let uv = in.clip.xy / size;
    let b = behind_at(uv, size);
    // Under the surface and behind it; past 64 blocks of water it is the far land beyond, not a bed.
    let through = length(b.xyz - in.rel);
    if b.w < 0.0 || b.y > in.rel.y - 0.05 || length(b.xyz) <= length(in.rel) || through > 64.0 {
        return;
    }
    // (12-12) As lit at the depth it lies: the far ground is drawn lit as open land, where the cubes' floor
    // under the water takes the sky light the water leaves it, so far shoals stood bright sand round the
    // near sea's dark deep floor (shrY2_dbg: the copy's bed sand-white past the cubes, near black).
    let bottom = behind_color(uv) * far_bed_light(max(in.rel.y - b.y, 0.0));
    FAR_THROUGH = through;
    if land_from_sky() {
        let medium = water_medium(through, water_biome_tint(in.color));
        FAR_BED = bottom * water_transmission(medium, through, max(in.rel.y - b.y, 0.0));
        return;
    }
    FAR_GONE = exp(-vec3(0.42, 0.11, 0.07) * through);
    FAR_BED = bottom * FAR_GONE;
}

// `FAR_BELOW` veiled as `water` veils near water's `below`: the view's far end and the air's veil
// (`HAZE_KEPT`, from the surface's own haze just before), and without the one fog the mist.
fn far_below_veiled(in: VOut) -> vec3<f32> {
    var b = FAR_BELOW;
    if open_sky() {
        b *= HAZE_KEPT;
        if !one_fog_on() {
            b *= mist_kept(in.rel, smoothstep(0.25, 0.75, in.light.x));
        }
    }
    return b;
}

fn far_water_lit(in: VOut) -> vec3<f32> {
    let v = -normalize(in.rel);
    let n = wave_normal(in.pos, in.dist, v.y);
    let ndv = max(dot(n, v), 0.02);
    let fresnel = water_fresnel(ndv);
    // The clouds' shadow here once (it was asked twice, for the light and the glint).
    let clouds = cloud_shadow(in.rel);
    FAR_BELOW = vec3(0.0);
    // Where the land is lit from the physical sky, far water as the near water's Bliss path (gap
    // table #7, 11-26): the mirrored sky at the near water's rise and dimming under cover, the
    // body's own light over its deepest way (12 blocks: far water has no floor to see), Bliss's
    // glint; the old navy x the light and the capped path changed colour at the far line.
    if land_from_sky() {
        let r = reflect(-v, n);
        sky_seen = 1.0;
        let refl = water_sky(true, normalize(vec3(r.x, max(r.y * water_sky_lift(), 0.03), r.z))) * water_sky_gate(in.light.x);
        sky_seen = 0.0;
        let body = water_body_bliss(in.rel, select(12.0, FAR_THROUGH, FAR_THROUGH >= 0.0), clouds, in.light.x, water_biome_tint(in.color));
        if FAR_THROUGH >= 0.0 {
            FAR_BELOW = (FAR_BED + display(body)) * (1.0 - fresnel);
            return refl * fresnel + water_glint(n, v, clouds, water_footprint(in.dist, v.y));
        }
        return refl * fresnel + body * (1.0 - fresnel) + water_glint(n, v, clouds, water_footprint(in.dist, v.y));
    }
    let lit = light_on(vec3(0.0, 1.0, 0.0), in.light, clouds, 1.0, in.pos, in.rel);
    var deep = WATER_DEEP * lit * water_body();
    if FAR_THROUGH >= 0.0 {
        FAR_BELOW = (FAR_BED + display(deep) * (vec3(1.0) - FAR_GONE)) * (1.0 - fresnel);
        deep = vec3(0.0);
    }
    let r = reflect(-v, n);
    sky_seen = 1.0;
    let refl = sky_color(normalize(vec3(r.x, max(r.y * water_sky_lift(), 0.02), r.z)));
    sky_seen = 0.0;
    let l = light_dir();
    let hv = normalize(l + v + vec3(0.0, 1e-4, 0.0));
    let nh = max(dot(n, hv), 0.0);
    let a2 = 0.0025;
    let dd = nh * nh * (a2 - 1.0) + 1.0;
    let spec = a2 / (3.14159 * dd * dd) * fresnel * 0.25;
    let glint = palette().sun * light_strength() * min(spec, mix(30.0, 1.5, golden())) * smoothstep(0.0, 0.1, l.y + 0.05) * clouds;
    let c = refl * fresnel + deep * (1.0 - fresnel) + glint;
    return c;
}

// How dark a far crown's side gets at its bottom (`vs_lod`).
const CROWN_UNDER: f32 = 0.5;
// Far canopy (Ronald, 11-05: "in distant horizons is still 100x better"; the Look session's gap
// sheet: Bliss + Distant Horizons' far forest reads as clumped crowns, lit tops and dark gaps, ours
// as even green fields): a crown's top is laid with crowns about `CROWN_CELL` blocks across, each a
// dome lit by the sun on its side and dark in the gaps between, where the far boxes are too coarse to
// draw single trees. x: how much of a dome is there (1 its top, 0 a gap), yz: which way it slopes.
const CROWN_CELL: f32 = 2.5;
// The domes' mean shade (`crown_clumps` over a cell), what a canopy too far for them still takes.
const CROWN_MEAN: f32 = 0.6;
fn crown_clumps(xz: vec2<f32>) -> vec3<f32> {
    let q = xz / CROWN_CELL;
    let base = vec2<i32>(floor(q));
    var best = 9.0;
    var to = vec2(0.0);
    for (var j = -1; j <= 1; j++) {
        for (var i = -1; i <= 1; i++) {
            let cell = base + vec2(i, j);
            let at = vec2<f32>(cell) + 0.15 + 0.7 * vec2(hash3(vec3(cell.x, 7, cell.y)), hash3(vec3(cell.x, 13, cell.y)));
            let d = q - at;
            let l = dot(d, d);
            if l < best {
                best = l;
                to = d;
            }
        }
    }
    let r = sqrt(best);
    return vec3(1.0 - smoothstep(0.35, 0.62, r), to / max(r, 1e-4) * smoothstep(0.05, 0.6, r));
}

// How much of a far crown's colour a face facing `n` keeps: all of it toward the sun, 0.4 turned away.
fn crown_shade(n: vec3<f32>) -> f32 {
    return mix(0.4, 1.0, smoothstep(-0.1, 0.5, dot(normalize(n), light_dir())));
}

// Whether cubes show the column at `pos` at its height (the engine's `shown_by_cubes`, `Lod::mask`):
// its ground (part 0) or its top (part 1, a sea's surface). Upstream Weft's mask since lod-paging:
// two column parts, then a bit per 16-block layer.
fn lod_shown(pos: vec3<f32>, part: u32) -> bool {
    let half = i32(g.extra.w & 0x7FFFFFu);
    let col = vec2<i32>(floor(pos.xz / 16.0));
    let d = col - g.cam_cube.xz;
    if abs(d.x) > half || abs(d.y) > half {
        return false;
    }
    let w = 2 * half + 1;
    let i = u32(((col.y % w) + w) % w * w + ((col.x % w) + w) % w);
    let words = (u32(w * w) + 31u) / 32u;
    let header = 2u * words;
    // chiacraft (lod-handover, 12-07): the stride's top bit, `core:lod_cube_handover`: by cube,
    // the layer bits alone (the engine's `shown_by_cubes`).
    let per_cube = (lod_mask[header + 1u] >> 31u) != 0u;
    if ((lod_mask[i / 32u + part * words] >> (i % 32u)) & 1u) == 0u && !per_cube {
        return false;
    }
    let layer = i32(floor(pos.y / 16.0)) - bitcast<i32>(lod_mask[header]);
    let stride = lod_mask[header + 1u] & 0x7FFFFFFFu;
    if layer < 0 || u32(layer) / 32u >= stride {
        return false;
    }
    let bit = u32(layer);
    return ((lod_mask[header + 2u + i * stride + bit / 32u] >> (bit % 32u)) & 1u) != 0u;
}

// Whether the cubes have the column at `pos` at this pixel (the engine's `cubes_have`): `lod_shown`,
// and for a column they took less than `core:lod_fade_ms` ago only the share of pixels its fade has
// reached (a byte a column after the layers; 255 done), the tile drawn in the rest (lod-ab N3).
fn lod_taken(pos: vec3<f32>, part: u32, pixel: vec2<f32>) -> bool {
    if !lod_shown(pos, part) {
        return false;
    }
    if band_faded(pos - (vec3<f32>(g.cam_cube.xyz * 16) + g.cam_frac.xyz), pixel) {
        return false;
    }
    let half = i32(g.extra.w & 0x7FFFFFu);
    let w = 2 * half + 1;
    let col = vec2<i32>(floor(pos.xz / 16.0));
    let i = u32(((col.y % w) + w) % w * w + ((col.x % w) + w) % w);
    let byte = cube_fade_byte(pos, false);
    return byte == 255u || lod_threshold(pixel) < f32(byte) / 254.0;
}

// chiacraft (cube-fade-in, 12-08): the fade byte of the column at `pos` for its cube there, 255 when
// that cube shows whole (the engine's `cube_fade_byte`): with `core:lod_cube_fade_in` only a column's
// new cubes (a layer word per column after the fade bytes) fade, the rest whole; a column with no new
// bits fades all of them (as before), or none when `only_new`.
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
    let header = 2u * ((cols + 31u) / 32u);
    let stride = lod_mask[header + 1u] & 0x7FFFFFFFu;
    let fades = header + 2u + cols * stride;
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
    let layer = i32(floor(pos.y / 16.0)) - bitcast<i32>(lod_mask[header]);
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
// column fades in (the engine's `cube_fading_in`), the complement of `lod_taken`; read a little away
// from the eye, inside the block whose face it is.
fn cube_fading_in(in: VOut) -> bool {
    let byte = cube_fade_byte(in.pos + normalize(in.rel) * 0.02, true);
    return byte != 255u && !(lod_threshold(in.clip.xy) < f32(byte) / 254.0);
}

// Whether real cubes stand where this distant tile pixel is: then the tile is left out (the engine's
// `fs_lod`). A wall between two columns stays until the column beside it draws cubes too, as a near
// column may leave out its side against it.
fn lod_hidden(in: VOut) -> bool {
    // chiacraft (load-priority, 12-06): a far water face where the cubes show the column's sea top
    // is theirs, though its ground is below their reach: a whole water cell standing in near a
    // teleport (`core:lod_stand_in`) stood over the cubes' lake as a pale slab.
    if in.kind.x == TINT_WATER && lod_taken(in.pos, 1u, in.clip.xy) {
        return true;
    }
    if !lod_taken(in.pos, 0u, in.clip.xy) {
        return false;
    }
    let n = in.normal;
    if in.kind.y == FAR_COVER_MARK || (in.kind.y & 2u) != 0u || abs(n.y) > 0.5 {
        return true;
    }
    let beside = in.pos + n * 0.5;
    return lod_shown(beside, 0u) || lod_shown(beside, 1u);
}

// Distant terrain into the far shadow map: hills and canopies past the render distance cast as the
// near blocks do, so far land has shade at a low sun and does not lie flat. Where cubes stand they
// cast instead, and the water's surface does not.
// A far plant's cover (`vs_lod`'s `cover`): marked in `kind.y`, lifted this far over its ground,
// drawn this dark (its tuft's shade and the shadow it casts), a square of this share of its cell's
// side (0.7 to 0.9 of it by the cell, set off from the middle by up to what is left), so the cells
// don't line up in a grid. A square, not a pattern cut out of the cell: a discard would cost the far
// land's open tiles (`fs_lod_open`) their hidden-surface removal on a phone's tiled GPU.
const FAR_COVER_MARK: u32 = 5u;
const FAR_COVER_SIDE: vec2<f32> = vec2(0.7, 0.9);
// A far tuft (`vs_lod`'s `cover`): its model's height times this, this wide at its foot (times the
// square root of its cell's side, so a coarser cell's one plant stands for a few), this share of
// that at its top, its colour this dark, and its foot this much darker again than its top.
const FAR_TUFT_HEIGHT: f32 = 1.0;
const FAR_TUFT_WIDTH: f32 = 0.9;
// chiacraft (far-tree-cover, 12-08): how a coarser cell's one tuft widens with its side (`scale`):
// 1, as wide as the cell's plants together, so a far level keeps its ground's cover in coarser
// shapes. It was 0.5 (the square root): the cover thinned by half each two levels, and at
// lod_detail 2 and 1 (the same land a level or two coarser) a savanna bank stood bare that 4
// drew dark with scrub (ftc39own1 against ftc25own1, right bank).
const FAR_TUFT_SPREAD: f32 = 1.0;
const FAR_TUFT_TAPER: f32 = 0.35;
const FAR_TUFT_SHADE: f32 = 0.7;
const FAR_TUFT_BASE: f32 = 0.6;
const FAR_TUFT_TIP: f32 = 0.3;

// Where corner `corner` (0 or 1 across x and z) of the cover square of the cell at `cell` lies in it.
fn far_cover_corner(cell: vec3<f32>, corner: vec2<f32>) -> vec2<f32> {
    let h = fract(sin(vec2(dot(cell.xz, vec2(12.9898, 78.233)), dot(cell.xz, vec2(39.3468, 11.135)))) * 43758.5453);
    let side = mix(FAR_COVER_SIDE.x, FAR_COVER_SIDE.y, h.x);
    let off = (1.0 - side) * vec2(h.y, fract(h.x * 7.13));
    return off + corner * side;
}

@fragment
fn fs_lod_shadow(v: LodVaryings) {
    let in = lod_surface(v);
    if lod_hidden(in) || in.kind.x == TINT_WATER || lod_faded(in) || in.kind.y == FAR_COVER_MARK || lod_quad_cut(in) {
        discard;
    }
}

@fragment
fn fs_lod(v: LodVaryings) -> @location(0) vec4<f32> {
    let in = lod_surface(v);
    // Where cubes show the ground they stand there, except for the pixels they leave as they fade.
    if (lod_hidden(in) && !faded(in)) || lod_faded(in) || lod_quad_cut(in) {
        discard;
    }
    look_init();
    return pass_tint(lod_color(lod_material(in), false), vec3(0.15, 1.0, 0.15), false);
}

// chiacraft (farcost, 12-04): `fs_lod`'s depth alone, cut where it cuts, laid before the world's
// pass (the engine's `lod_depth_pipes`, `core:lod_prepass`): `fs_lod` then shades only the pixels
// whose depth is its own, each once. The tiles outside the mask lay theirs with no fragment at all.
@fragment
fn fs_lod_depth(v: LodVaryings) {
    let in = lod_surface(v);
    if (lod_hidden(in) && !faded(in)) || lod_faded(in) || lod_quad_cut(in) {
        discard;
    }
}

// The tiles wholly outside the cubes' mask (the engine's `lod_open_pipe`): `fs_lod` without its
// discard, which never happens there. A tiled GPU then keeps hidden-surface removal for the far
// land: on the Pixel 10 (PowerVR) the discard alone cost a third of the world pass at the vista.
@fragment
fn fs_lod_open(v: LodVaryings) -> @location(0) vec4<f32> {
    let in = lod_surface(v);
    look_init();
    // (No `lod_faded` here either: a tile fading between detail levels is drawn whole for its moment.)
    return pass_tint(lod_color(lod_material(in), false), vec3(0.15, 1.0, 0.15), false);
}

// The tiles reaching toward where distant terrain ends (the engine's `lod_end_pipe`, past
// `END_FADE` of its reach): faded out over the last of it with a dither that moves each frame
// (`scene.frame.w`; temporal anti-aliasing averages it into a blend), so what is drawn behind shows
// through: the sky, or the cloud layer seen edge on. Distant Horizons fades its far edge into what
// lies behind the same way (`dh_fade`). Handed over to a colour worked out here instead, the last
// ridges stood about 20 brighter than the clouds behind them, flat cut-outs, whatever the colour
// (Far view, the forest vista 06-12, 11-06). Desktop only: on a phone's tiled GPU a `discard`
// costs the whole pass (Android keeps `fs_lod_open` there; measure on the Pixel first).
const END_FADE_FROM: f32 = 0.85;

// Whether `fs_lod_end` leaves this pixel out (its dither toward the end).
fn lod_end_cut(in: VOut) -> bool {
    let end = scene.params.y;
    let f = smoothstep(END_FADE_FROM * end, end, length(in.rel.xz));
    // Each pixel's threshold steps by the golden ratio a frame from its own place in the pattern,
    // so the few frames temporal anti-aliasing keeps cover the thresholds evenly and average to `f`.
    // (Thresholds drawn afresh each frame left about a tenth of noise in that average, which a
    // scripted run, the same frames each time, showed as fixed dots at the fringe: Far view, 11-06.)
    let p = floor(in.clip.xy);
    let t = fract(52.9829189 * fract(0.06711056 * p.x + 0.00583715 * p.y) + 0.618034 * scene.frame.w);
    return t < f || lod_faded(in) || lod_quad_cut(in);
}

@fragment
fn fs_lod_end(v: LodVaryings) -> @location(0) vec4<f32> {
    let in = lod_surface(v);
    if lod_end_cut(in) {
        discard;
    }
    look_init();
    return pass_tint(lod_color(lod_material(in), false), vec3(0.15, 1.0, 0.15), false);
}

// chiacraft (farcost): `fs_lod_end`'s depth alone (as `fs_lod_depth`).
@fragment
fn fs_lod_end_depth(v: LodVaryings) {
    let in = lod_surface(v);
    if lod_end_cut(in) {
        discard;
    }
}

// Upstream Weft's other distant passes in the pack's light (lod-ab, 11-28): the engine takes a pack's
// only when it has all six (`lod_engine_shader`), else draws them all with its own. Engine-lit next to
// the pack's tiles, far water came out pale over its sand floor and far forests dark blue-green
// against the near trees (the pack-on pair pk1).

// See-through distant surfaces (the engine's `fs_lod_surface`, `vs_lod`'s records drawn again over
// the ground with alpha): a sea's top as the pack's deep far water, opaque as before the lod-paging
// merge (no floor shows through), anything else at its texture's cover.
@fragment
fn fs_lod_surface(v: LodVaryings) -> @location(0) vec4<f32> {
    let in = lod_surface(v);
    if lod_faded(in) || lod_taken(in.pos, 1u, in.clip.xy) || lod_quad_cut(in) {
        discard;
    }
    // (After the solid world's copy: far water over the far ground under it, `far_bed_seen`.)
    look_init();
    if in.kind.x == TINT_WATER {
        far_bed_seen(in);
    }
    let surface = lod_material(in);
    let c = lod_color(surface, true);
    if in.kind.x == TINT_WATER {
        return pass_tint(vec4(c.rgb + far_below_veiled(in), 1.0), vec3(0.1, 1.0, 1.0), false);
    }
    return pass_tint(c, vec3(0.1, 1.0, 1.0), false);
}

// The coarsest far tiles (the engine's `vs_lod_far`): faces of a colour each, one tile per draw.
struct FarDraw {
    cube: vec3<i32>,
    step: i32,
    fade: f32,
    // chiacraft (far-slab, 12-07): the tile's first word in `records`, its slot in the slab.
    base: u32,
}

var<immediate> far_draw: FarDraw;

@vertex
fn vs_lod_far(@builtin(vertex_index) vi: u32) -> VOut {
    let at = far_draw.base + 8u + (vi / 6u) * 3u;
    let face = records[at];
    let y = records[at + 1u];
    let rgba = records[at + 2u];
    let dir = (face >> 10u) & 7u;
    let tri = array<u32, 6>(0u, 1u, 2u, 0u, 2u, 3u);
    let corner = CORNERS[dir * 4u + tri[vi % 6u]];
    let lo = f32(bitcast<i32>(y << 16u) >> 16u);
    let hi = f32(bitcast<i32>(y) >> 16u);
    // chiacraft (fartops): a ground top sloped through its corners (`far_sloped`, the engine's
    // prelude), lit by its corners' smooth normals.
    let sloped = far_sloped(vi / 6u, dir);
    var y_here = mix(lo, hi, corner.y);
    if sloped {
        y_here = far_corner_top(far_draw.base, face, corner);
    }
    let local = vec3(
        (f32(face & 31u) + corner.x) * f32(far_draw.step),
        y_here - 0.125,
        (f32((face >> 5u) & 31u) + corner.z) * f32(far_draw.step)
    );
    let rel = vec3<f32>(far_draw.cube) * 16.0 + local - g.cam_frac.xyz;
    var out: VOut;
    out.clip = scene.view_proj * vec4(rel, 1.0);
    out.clip.z -= abs(out.clip.z) * 0.00001;
    out.rel = rel;
    out.dist = length(rel);
    out.pos = rel + vec3<f32>(g.cam_cube.xyz * 16) + g.cam_frac.xyz - FACE_DIRS[dir] * 0.25;
    out.uv = out.pos.xz;
    out.normal = FACE_DIRS[dir];
    if sloped {
        out.normal = far_corner_normal(far_draw.base, face, corner, f32(far_draw.step));
    }
    out.ao = mix(0.85, 0.95, clamp(out.normal.y, 0.0, 1.0));
    out.light = vec4(1.0, 0.0, 0.0, 0.0);
    out.glow = 0xffffffffu;
    // Its colour, linear and tinted already (`TileTerrain::far_description`), as the albedo.
    out.tint = vec3<f32>((vec3(rgba) >> vec3(0u, 8u, 16u)) & vec3(255u)) / 255.0;
    out.color = vec3(1.0);
    // Share the engine's wet corner samples. At dry corners keep the face's mean wet colour.
    if dir == 3u && vi / 6u >= FAR_TILE_SOLID_MAX && (u32(scene.behind.w) & 4096u) != 0u {
        let wet = far_corner_water(far_draw.base, face, corner);
        if (wet >> 24u) != 0u {
            out.tint = vec3<f32>((vec3(wet) >> vec3(0u, 8u, 16u)) & vec3(255u)) / 255.0;
        }
        // The water body and its bed both read the biome from color. Plain lighting already
        // multiplies the tinted albedo by color, so it keeps a white multiplier.
        if scene.rt.x <= 2.5 {
            out.color = out.tint;
        }
    }
    out.size = 1.0;
    // z: the tile's fade + 1 as `vs_lod`'s (`lod_faded`), 0 when it is not fading.
    let fade = select(u32(clamp((far_draw.fade + 1.0) / 3.0, 0.0, 1.0) * f32(LOD_DRAW_FADE_MASK)) + 1u, 0u, far_draw.fade > 1.0);
    out.kind = vec4(0u, 1u, fade, 0u);
    // Its biome + 1 (the engine's face bits 13-20, 0 unknown) for `snow_cover`, as `slot_biome` puts it.
    out.slot = ((face >> 13u) & 255u) << 16u;
    return out;
}

// `lod_color`'s light on a far tile's own colour, then the haze (no texture to lay on it).
fn far_tile_color(in_far: VOut, water: bool) -> vec4<f32> {
    var in = in_far;
    in.kind = vec4(select(0u, TINT_WATER, water), 1u, 0u, 0u);
    let albedo = vec4(in.tint, 1.0);
    if scene.rt.x > 2.5 {
        let ao = 0.45 + 0.55 * clamp((in.ao / mix(0.85, 0.95, clamp(in.normal.y, 0.0, 1.0)) - 0.55) / 0.45, 0.0, 1.0);
        if water {
            return vec4(plain_far_water(in, albedo, ao), SOLID_ALPHA);
        }
        return vec4(plain_shade(in, albedo, ao).rgb, SOLID_ALPHA);
    }
    if (u32(fantasy_opt(OPT_CROWN_TEST)) & 2048u) != 0u {
        return vec4(1.0, 0.1, 0.9, SOLID_ALPHA);
    }
    var pre: vec3<f32>;
    if water {
        pre = far_water_lit(in);
    } else {
        pre = shade_soft_lit(in, albedo, far_soft(in) * smoothstep(450.0, 800.0, in.dist), shade_mat(in, albedo.rgb)).rgb;
    }
    return vec4(terrain_display(pre, in), SOLID_ALPHA);
}

@fragment
fn fs_lod_far(in: VOut) -> @location(0) vec4<f32> {
    if lod_faded(in) {
        discard;
    }
    if lod_taken(in.pos, 0u, in.clip.xy) && (in.normal.y > 0.5 || lod_shown(in.pos + in.normal * 0.5, 0u) || lod_shown(in.pos + in.normal * 0.5, 1u)) {
        discard;
    }
    look_init();
    return pass_tint(far_tile_color(in, false), vec3(0.15, 1.0, 0.15), false);
}

// A far tile's sea top: the pack's deep far water, opaque.
@fragment
fn fs_lod_far_water(in: VOut) -> @location(0) vec4<f32> {
    if lod_faded(in) || lod_taken(in.pos, 1u, in.clip.xy) {
        discard;
    }
    look_init();
    // (After the solid world's copy: far water over the far ground under it, `far_bed_seen`.)
    far_bed_seen(in);
    return pass_tint(vec4(far_tile_color(in, true).rgb + far_below_veiled(in), 1.0), vec3(0.1, 1.0, 1.0), false);
}

// Distant forests (the engine's `vs_forest`): a tree drawn as a quad facing the camera, its picture
// one of `FOREST_VIEWS` x `FOREST_ELEVATIONS` views. Its yaw and elevation in `blend` and `size`.
@vertex
fn vs_forest(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VOut {
    let data = u32(origins[ii].w);
    let scale = exp2(f32((data >> LOD_DRAW_SCALE_SHIFT) & LOD_DRAW_SCALE_MASK));
    return forest_vertex((vi / 4u) * 4u, vi % 4u, origins[ii].xyz, scale, (data & LOD_DRAW_FADE_MASK) + 1u);
}

// chiacraft (far-tree-cover #9, 12-07): a GPU-made far tile's groves (the engine's `far_trees`),
// after its samples, six vertices a grove, x/z in sixteenths of the tile's step; its fade as
// `vs_lod_far`'s.
@vertex
fn vs_forest_far(@builtin(vertex_index) vi: u32) -> VOut {
    let tri = array<u32, 6>(0u, 1u, 2u, 0u, 2u, 3u);
    let f = far_draw.base + FAR_TILE_TREES_AT + 4u + (vi / 6u) * 4u;
    let fade = select(u32(clamp((far_draw.fade + 1.0) / 3.0, 0.0, 1.0) * f32(LOD_DRAW_FADE_MASK)) + 1u, 0u, far_draw.fade > 1.0);
    return forest_vertex(f, tri[vi % 6u], far_draw.cube, f32(far_draw.step) / 16.0, fade);
}

// A tree record's quad corner `c`, its fade as `lod_faded` reads `kind.z` (0: none).
fn forest_vertex(f: u32, c: u32, cube: vec3<i32>, scale: f32, fade: u32) -> VOut {
    let xz = records[f];
    let y = records[f + 1u];
    let radius = bitcast<f32>(records[f + 2u]);
    let half = vec3(radius, f32(y >> 16u) * 0.5, radius);
    let center = vec3(f32(xz & 65535u) * scale, f32(i32(y << 16u) >> 16u) + half.y - 0.125, f32(xz >> 16u) * scale);
    let rel = finish(center, vec4<i32>(cube, 0)).xyz;
    let normal = normalize(-rel / half);
    let yaw = atan2(normal.x, select(1.0, normal.z, dot(normal.xz, normal.xz) > 1e-12));
    let right = vec3(cos(yaw), 0.0, -sin(yaw));
    let up = cross(normal, right);
    let corner = array<vec2<f32>, 4>(vec2(-1.0, -1.0), vec2(1.0, -1.0), vec2(1.0, 1.0), vec2(-1.0, 1.0))[c];
    let offset = (right * corner.x + up * corner.y) * sqrt(3.0) * half;
    var out: VOut;
    out.rel = rel + offset;
    out.clip = scene.view_proj * vec4(out.rel, 1.0);
    out.uv = corner * vec2(0.5, -0.5) + 0.5;
    out.layer = records[f + 3u] & 0xffffu;
    // The tree's biome + 1 (the engine's `instance_atlas`, 0 unknown) for `snow_cover`, as `slot_biome` puts it.
    out.slot = (records[f + 3u] >> 16u) << 16u;
    out.pos = vec3<f32>((cube + g.cam_cube.xyz) * 16) + center + offset;
    out.dist = length(out.rel);
    // Lit as a crown's top: the sun's side of it is what a far tree shows from above and around.
    out.normal = vec3(0.0, 1.0, 0.0);
    out.ao = 0.95;
    out.light = vec4(1.0, 0.0, 0.0, 0.0);
    out.color = vec3(1.0);
    out.tint = vec3(1.0);
    out.glow = 0xffffffffu;
    let pi = 3.14159265;
    out.blend = fract(yaw / (2.0 * pi) + 1.0) * f32(FOREST_VIEWS);
    out.size = (asin(clamp(normal.y, -1.0, 1.0)) / pi + 0.5) * f32(FOREST_ELEVATIONS - 1u);
    out.kind = vec4(TINT_FOLIAGE, 1u, fade, 0u);
    return out;
}

// chiacraft (lod-ab, 11-28): the distant trees into the far shadow map (`core:shadow_far_trees`,
// the engine's `forest_shadow_pipe`): each tree's quad turned to the sun, its picture the view
// from the sun's side and height, moved back to the tree's far side so its own crown stays in the
// sun while the floor behind it and the trees past it take its shade.
@vertex
fn vs_forest_shadow(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VOut {
    let f = (vi / 4u) * 4u;
    let xz = records[f];
    let y = records[f + 1u];
    let radius = bitcast<f32>(records[f + 2u]);
    let data = u32(origins[ii].w);
    let scale = exp2(f32((data >> LOD_DRAW_SCALE_SHIFT) & LOD_DRAW_SCALE_MASK));
    let half = vec3(radius, f32(y >> 16u) * 0.5, radius);
    let center = vec3(f32(xz & 65535u) * scale, f32(i32(y << 16u) >> 16u) + half.y - 0.125, f32(xz >> 16u) * scale);
    let rel = finish(center, vec4<i32>(origins[ii].xyz, 0)).xyz;
    let normal = shadow_light_dir();
    let yaw = atan2(normal.x, select(1.0, normal.z, dot(normal.xz, normal.xz) > 1e-12));
    let right = vec3(cos(yaw), 0.0, -sin(yaw));
    let up = cross(normal, right);
    let corner = array<vec2<f32>, 4>(vec2(-1.0, -1.0), vec2(1.0, -1.0), vec2(1.0, 1.0), vec2(-1.0, 1.0))[vi % 4u];
    let offset = (right * corner.x + up * corner.y) * sqrt(3.0) * half - normal * radius;
    var out: VOut;
    out.rel = rel + offset;
    out.clip = scene.view_proj * vec4(out.rel, 1.0);
    out.uv = corner * vec2(0.5, -0.5) + 0.5;
    out.layer = records[f + 3u] & 0xffffu;
    // The tree's biome + 1 (the engine's `instance_atlas`, 0 unknown) for `snow_cover`, as `slot_biome` puts it.
    out.slot = (records[f + 3u] >> 16u) << 16u;
    out.pos = vec3<f32>((origins[ii].xyz + g.cam_cube.xyz) * 16) + center + offset;
    out.dist = length(out.rel);
    out.normal = normal;
    out.ao = 1.0;
    out.light = vec4(1.0, 0.0, 0.0, 0.0);
    out.color = vec3(1.0);
    out.tint = vec3(1.0);
    out.glow = 0xffffffffu;
    let pi = 3.14159265;
    out.blend = fract(yaw / (2.0 * pi) + 1.0) * f32(FOREST_VIEWS);
    out.size = (asin(clamp(normal.y, -1.0, 1.0)) / pi + 0.5) * f32(FOREST_ELEVATIONS - 1u);
    out.kind = vec4(TINT_FOLIAGE, 1u, (data & LOD_DRAW_FADE_MASK) + 1u, 0u);
    return out;
}

// Its picture's coverage as `fs_forest` tests it (the nearest view, its mip by the texels a map
// texel covers); where cubes stand, theirs cast instead.
@fragment
fn fs_forest_shadow(in: VOut) {
    if lod_faded(in) || lod_taken(in.pos, 0u, in.clip.xy) {
        discard;
    }
    let du = dpdx(in.uv);
    let dv = dpdy(in.uv);
    let footprint = max(length(du), length(dv)) * f32(FOREST_FRAME);
    let level = clamp(log2(max(1.0, footprint)), 0.0, log2(f32(FOREST_FRAME)));
    let frame = vec2(u32(round(in.blend)) % FOREST_VIEWS, min(u32(round(in.size)), FOREST_ELEVATIONS - 1u));
    if forest_view(in.layer, in.uv, frame, level).a < 0.32 {
        discard;
    }
}

fn forest_view(layer: u32, local: vec2<f32>, frame: vec2<u32>, level: f32) -> vec4<f32> {
    let edge = 0.5 * exp2(ceil(level)) / f32(FOREST_FRAME);
    let uv = (vec2<f32>(frame) + clamp(local, vec2(edge), vec2(1.0 - edge))) / vec2(f32(FOREST_VIEWS), f32(FOREST_ELEVATIONS));
    let p = textureSampleLevel(textures[layer], linear_mipped, uv, level);
    return vec4(p.rgb * p.a, p.a);
}

// Only views near an angular boundary are blended (the engine's `forest_row`).
fn forest_row(layer: u32, uv: vec2<f32>, frame: vec2<u32>, weight: f32, level: f32) -> vec4<f32> {
    let first = forest_view(layer, uv, frame, level);
    if weight <= 0.0 {
        return first;
    }
    let next = vec2((frame.x + 1u) % FOREST_VIEWS, frame.y);
    return mix(first, forest_view(layer, uv, next, level), weight);
}

// A far land face's light before the haze (`fs_lod_far`): a crown's shade and clumps where `in.kind.w`
// marks one, a merged leaf cell's texel colour (`leaf_cell`, `cell_crown`), then the land's light.
fn far_land_pre(in: VOut, albedo_in: vec4<f32>, avg: vec4<f32>, leaf_cell: bool, cell_crown: bool, share: f32) -> vec3<f32> {
    var albedo = albedo_in;
    // `share`: the crown terms' weight, 1 on a crown; on a merged leaf cell's blend (`vs_lod` w 6)
    // the crown light's share, the rest lit as the texel-coloured cell (the land's corner shade, no
    // crown terms) in the same pass (`CROWN_SHARE`).
    CROWN_SHARE = share;
    // A crown's face: its own shade toward its bottom (`vs_lod`) at any distance, and on its top the
    // clumped crowns (`crown_clumps`), faded in where the far boxes stand for more than a tree and out
    // where a crown is under a couple of pixels (its domes would only shimmer).
    var lit_in = in;
    if leaf_cell {
        albedo = vec4(albedo.rgb / max(avg.a, 0.2), albedo.a);
    }
    if in.kind.w != 0u {
        // `base:look_crown_test`, a sweep knob (F2 forest, 12-02; 0 as made): bits leave out the
        // crown's bottom shade (1), its turned-face shade (2), the clumps (4), the sun and sky through it (16, at
        // `far_crown_sss`), and (8) take its
        // colour from the leaves' opaque texels (the average over the alpha): `core:mc_leaves`'s
        // mips count the holes as black, which a solid crown box shows as a darker leaf.
        let ct = u32(fantasy_opt(OPT_CROWN_TEST));
        // (A merged leaf cell always: `vs_lod`'s w 5.)
        if (ct & 8u) != 0u || cell_crown {
            albedo = vec4(albedo.rgb / max(avg.a, 0.2), albedo.a);
        }
        let turned = (ct & 2u) == 0u && !cell_crown;
        lit_in.ao = mix(in.ao, 0.95, share);
        if (ct & 1u) == 0u {
            albedo = vec4(albedo.rgb * mix(1.0, in.ao, share), albedo.a);
        }
        // The side of a crown turned from the sun is dark, the sky's light cut hard: Distant Horizons
        // + Bliss's far crowns are yellow-green where the sun falls and near black on their shaded
        // side and in the gaps, ours sat mid-green with the shade lifted by the sky (spot C sheet,
        // 11-05). Down to 0.4 of the albedo as a face turns away (`crown_shade`).
        if turned {
            albedo = vec4(albedo.rgb * crown_shade(in.normal), albedo.a);
        }
        if in.normal.y > 0.5 && (ct & 4u) == 0u {
            // Faded by the pixel's smaller side on the ground (seen at a slant its long side runs away
            // and spans blocks), and toward the domes' mean darkness, not to none: a canopy too far
            // for its crowns still lies darker than open ground, the shade between the trees in it.
            let fw = min(length(dpdx(in.pos.xz)), length(dpdy(in.pos.xz))) / CROWN_CELL;
            let amount = smoothstep(150.0, 260.0, in.dist) * share;
            let resolved = 1.0 - smoothstep(0.35, 1.0, fw);
            if amount > 0.0 {
                // Once the footprint covers a cell, only the mean and a flat normal
                // survive. Skip the nine-cell search but keep both shade terms below.
                var k = vec3(0.0);
                if resolved > 0.0 {
                    k = crown_clumps(in.pos.xz);
                }
                let shade = mix(CROWN_MEAN, mix(0.12, 1.15, k.x), resolved);
                albedo = vec4(albedo.rgb * mix(1.0, shade, amount), albedo.a);
                lit_in.normal = normalize(vec3(k.y * 1.5 * amount * resolved, 1.0, k.z * 1.5 * amount * resolved));
                // The dome's own slope turned from the sun is shaded too (its top's `crown_shade` was flat).
                if turned {
                    albedo = vec4(albedo.rgb * crown_shade(lit_in.normal) / crown_shade(in.normal), albedo.a);
                }
            }
        }
    }
    // From about 500 blocks out, where cells are 8 blocks and more (`lod::SLOPE_LEVEL`), a box's
    // walls lean halfway up as the slopes they stand for (`far_soft`, far look 2). Lit as upright
    // walls they got no sun at midday and a far snow range read stone-grey under thin white lines
    // (Far view, 11-05; the smooth tiles' facets had leaned toward the sun). Nearer, the 2-4 block
    // steps are steps and keep their shade: leaned there too, the land within 500 lost its relief.
    return shade_soft_lit(lit_in, albedo, far_soft(in) * smoothstep(450.0, 800.0, in.dist), mat_none()).rgb;
}

// The crown light's share in a merged leaf cell's mix (`vs_lod`'s w 6): half, or 0.3 / 0.7 with
// `base:look_crown_test` 512 / 1024 (A/Bs).
fn cell_crown_share() -> f32 {
    let ct = u32(fantasy_opt(OPT_CROWN_TEST));
    return select(select(0.5, 0.7, (ct & 1024u) != 0u), 0.3, (ct & 512u) != 0u);
}

@fragment
fn fs_forest(in_forest: VOut) -> @location(0) vec4<f32> {
    let du = dpdx(in_forest.uv);
    let dv = dpdy(in_forest.uv);
    let footprint = max(length(du), length(dv)) * f32(FOREST_FRAME);
    let level = clamp(log2(max(1.0, footprint)), 0.0, log2(f32(FOREST_FRAME)));
    let uv = nearest_uv(f32(FOREST_FRAME), in_forest.uv, du, dv);
    if lod_faded(in_forest) || lod_taken(in_forest.pos, 0u, in_forest.clip.xy) {
        discard;
    }
    let angles = vec2(in_forest.blend, in_forest.size);
    var weight = smoothstep(vec2(0.25), vec2(0.75), fract(angles));
    let base = vec2<u32>(angles) + select(vec2(0u), vec2(1u), weight == vec2(1.0));
    weight = select(weight, vec2(0.0), weight == vec2(1.0));
    let frame = vec2(base.x % FOREST_VIEWS, min(base.y, FOREST_ELEVATIONS - 1u));
    var p = forest_row(in_forest.layer, uv, frame, weight.x, level);
    if weight.y > 0.0 && frame.y + 1u < FOREST_ELEVATIONS {
        let next = vec2(frame.x, frame.y + 1u);
        p = mix(p, forest_row(in_forest.layer, uv, next, weight.x, level), weight.y);
    }
    if p.a < 0.32 {
        discard;
    }
    // Its picture already holds its tint and its own shade (`client::lod::forest`): lit as the far
    // tiles' crowns are, with no texture of its own to lay on. With their crown flag (`in.kind.w` 1):
    // the leaves' extra sun on lit faces and the sun and sky through them (`far_crown_sss`), as near
    // leaf cubes take theirs (`LEAF_CUBE`); without it they had only the plants' light through and
    // stood a darker olive than the near crowns beside them (pk2, lod-ab 11-28).
    look_init();
    var in = in_forest;
    in.kind = vec4(TINT_FOLIAGE, 1u, 0u, 1u);
    in.layer = 0u;
    in.size = 1.0;
    in.blend = 0.0;
    // Its stand's colour (`stand_hue`), as its near leaves take it.
    let albedo = vec4(p.rgb / p.a * pow(stand_hue(in_forest.pos.xz), vec3(2.2)), 1.0);
    if scene.rt.x > 2.5 {
        return pass_tint(vec4(plain_shade(in, albedo, 1.0).rgb, SOLID_ALPHA), vec3(1.0, 1.0, 0.1), false);
    }
    let pre = shade_soft_lit(in, albedo, 0.0, shade_mat(in, albedo.rgb)).rgb;
    return pass_tint(vec4(terrain_display(pre, in), SOLID_ALPHA), vec3(1.0, 1.0, 0.1), false);
}

fn lod_material(face: VOut) -> VOut {
    var surface = face;
    if face.kind.x != TINT_WATER || scene.rt.x > 2.5 {
        let fr = texture_frame(face.layer);
        surface.layer = fr.a;
        surface.layer2 = fr.b;
        surface.blend = fr.blend;
        surface.size = fr.size;
    }
    return surface;
}

// Carry the average mip's alpha through the translucent pass. Opaque
// draws reserve alpha for the reflection mask, even on cutout leaves.
fn lod_average(face: VOut) -> vec4<f32> {
    let avg = textureSampleLevel(textures[face.layer], linear_mipped, vec2(0.5), 16.0);
    if face.blend > 0.0 {
        return mix(avg, textureSampleLevel(textures[face.layer2], linear_mipped, vec2(0.5), 16.0), face.blend);
    }
    return avg;
}

fn lod_color(in_lod: VOut, translucent: bool) -> vec4<f32> {
    // `look_crown_test` 2048: `vs_lod`'s face classes (debug): cell green, fine leaf cyan, plant
    // yellow, grass wall orange, other covered blue, other grey; the coarsest tiles magenta.
    if in_lod.kind.w >= 10u {
        let cls = array<vec3<f32>, 6>(vec3(0.1, 0.9, 0.1), vec3(0.1, 0.9, 0.9), vec3(0.95, 0.9, 0.1), vec3(1.0, 0.5, 0.05), vec3(0.15, 0.25, 1.0), vec3(0.5));
        var alpha = 1.0;
        if translucent && in_lod.kind.x != TINT_WATER {
            alpha = lod_average(in_lod).a;
        }
        return vec4(cls[min(in_lod.kind.w - 10u, 5u)], alpha);
    }
    // What `vs_lod` always sets, set here again as constants: the compiler then drops the lighting
    // paths they rule out (block shaders, glow textures, placed lights, plants), which it cannot see
    // through the interpolants. The same colours from a smaller shader (Android port, 11-06).
    var in = in_lod;
    in.glow = 0xffffffffu;
    in.slot = in_lod.slot & SLOT_BIOME_MASK;
    in.overlay = 0u;
    in.light = vec4(1.0, 0.0, 0.0, 0.0);
    // `look_crown_test` 64: a merged leaf cell marked by `vs_lod` (w 4), not a crown.
    let leaf_cell = in_lod.kind.w == 4u;
    // A merged leaf cell lit as a crown (`vs_lod`'s w 5): a crown from here on (w 1).
    let cell_crown = in_lod.kind.w == 5u;
    // A merged leaf cell lit half each way (`vs_lod`'s w 6, the default): a crown from here on, and
    // lit again as a texel-coloured cell below.
    let cell_blend = in_lod.kind.w == 6u;
    in.kind = vec4(in_lod.kind.x, 1u, 0u, select(select(in_lod.kind.w, 0u, leaf_cell), 1u, cell_crown || cell_blend));
    // A texture per block, laid from the world position on the face's plane (top
    // faces and gentle slopes by x and z, walls by their side and height, up the right way), its
    // gradients from that unbroken position so block borders don't jump to a coarse mip. Far off
    // the mips make it the average color it was drawn in before (Distant Horizons 3.2 textures
    // its near levels the same way).
    // Derivatives must precede the distance branch. Only the detailed
    // texture sample needs a projection onto the face axes.
    let dx = dpdx(in.pos);
    let dy = dpdy(in.pos);
    var avg = vec4(0.0);
    var albedo = vec4(0.0);
    if in.kind.x != TINT_WATER || scene.rt.x > 2.5 {
        avg = lod_average(in);
        // A mip and a half coarser than the pixels ask, and only the nearer tiles' texture: farther
        // out the terraces' rows of top and wall texels beat into dashes, so it gives way to the
        // average between `LOD_DETAIL` blocks.
        let detail = 1.0 - smoothstep(LOD_DETAIL.x, LOD_DETAIL.y, in.dist);
        // A cutout's clear texels (leaves' gaps) show the average, not their unset color.
        albedo = avg;
        // Past `LOD_DETAIL.y` the texture counts for nothing: not sampled there (gradients given, so
        // the branch is safe), the same colour for less (Android port, 11-06).
        if detail > 0.0 {
            let n = abs(in.normal);
            var at = in.pos.xz;
            var d = vec4(dx.xz, dy.xz);
            if n.y < 0.5 {
                let east = n.x > n.z;
                at = vec2(select(in.pos.x, in.pos.z, east), -in.pos.y);
                d = vec4(select(dx.x, dx.z, east), -dx.y, select(dy.x, dy.z, east), -dy.y);
            }
            let t = sample(in, fract(at), d.xy * 2.8, d.zw * 2.8);
            albedo = vec4(mix(avg.rgb, t.rgb, t.a * detail), avg.a);
        }
    }
    // Far water is the same water as near: deep there (no blocks are kept that far), with its
    // Fresnel, the sky and the sun's path. Otherwise it would be a flat grey-blue lit like land, a
    // seam at the edge of the render distance. It is left out of the screen's reflections (solid in
    // the mask): looking out to sea, their march over every far-water pixel cost too much
    // (reports/performance.md).
    // Land and water each lit, then one haze for both: with a haze in each path the shader held two
    // copies of it and, on the Pixel 10, ran fewer pixels at once (far water without its own haze
    // was 6.9 ms of the vista's 44; Android port, 11-06). The same colours.
    // Path traced plain (`scene.rt.x` 3): the engine's `fs_lod`, vanilla's light on the texture with
    // its corner shade (`vs_lod` packs it with ours: taken back out to vanilla's 0.45 to 1) and
    // Distant Horizons' fog; none of the crowns' shade, the far water's mirror or the haze.
    if scene.rt.x > 2.5 {
        let base = mix(0.85, 0.95, clamp(in.normal.y, 0.0, 1.0));
        var ao = 0.45 + 0.55 * clamp((in.ao / base - 0.55) / 0.45, 0.0, 1.0);
        // (A crown's side holds its own shade toward its bottom there, not a corner's.)
        if in.kind.w != 0u && abs(in.normal.y) < 0.5 {
            ao = 1.0;
        }
        if in.kind.x == TINT_WATER {
            return vec4(plain_far_water(in, albedo, ao), SOLID_ALPHA);
        }
        let cover = smoothstep(0.1, 0.6, albedo.a);
        let flat_ = vec4(mix(select(albedo.rgb, vec3(1.0), any(in.tint != vec3(1.0))), albedo.rgb, cover), 1.0);
        return vec4(plain_shade(in, flat_, ao).rgb, select(SOLID_ALPHA, avg.a, translucent));
    }
    var pre: vec3<f32>;
    if in.kind.x == TINT_WATER {
        pre = far_water_lit(in);
    } else if METAL {
        // Apple's GPU compiler (`METAL`) keeps the two calls: with the one below it inlines the
        // land's whole light once and aborts (pack-lod-metal, 12-05: MTLCompilerService in LLVM's
        // `MCObjectStreamer::emitInstruction`, on fs_lod, fs_lod_end and fs_lod_surface).
        if cell_blend {
            pre = far_land_pre(in, albedo, avg, false, true, cell_crown_share());
        } else {
            pre = far_land_pre(in, albedo, avg, leaf_cell, cell_crown, 1.0);
        }
    } else {
        // (pack-lod-metal, 12-05) One call for the blend and the rest: two calls were two inlined
        // copies of the land's whole light (107k expressions each; fs_lod 301k -> 195k). The same
        // arguments: a blend (w 6) is never a marked cell (w 4), and lights as a crown with its
        // share.
        var share = 1.0;
        if cell_blend {
            share = cell_crown_share();
        }
        pre = far_land_pre(in, albedo, avg, leaf_cell, cell_crown || cell_blend, share);
    }
    return vec4(terrain_display(pre, in), select(SOLID_ALPHA, avg.a, translucent));
}
