// What cubes get drawn is decided here. `table` has every cube of the world with something opaque
// or cutout to draw; `cull` writes the draws of those in view and not behind what the last frame
// drew (distant terrain's tiles too, by their boxes). `depths` holds that frame's depth and under it ever smaller copies, each texel the farthest
// of those it covers. `test` does the same for the draws the CPU made, by zeroing their instances.
// The prelude (`gpu_layout::occlusion_prelude`) declares the bindings and `args`.

// The depth buffer has 1 at the near plane and 0 at infinity: farther is less.

// Levels of the pyramid under the depth, each texel the farthest of the 2 x 2 under it (the edge
// texel repeated where a size is odd). `depths` holds levels 1 and on (half size first): level 0
// is the depth texture itself, read here and never copied. A dispatch makes up to `args.count`
// levels from one (`args.size`): the first from `depths` at `args.src`, or from the depth texture
// `textures[args.pad - 1]` when `pad` isn't 0, written from `args.dst` on, one after the other;
// each next level from the last in workgroup memory, a 32 x 32 tile halving each time.
var<workgroup> tile: array<f32, 1024>;

fn source(x: u32, y: u32, s: vec2<u32>) -> f32 {
    if args.pad != 0u {
        return textureLoad(textures[args.pad - 1u], vec2<i32>(i32(x), i32(y)), 0).r;
    }
    return depths[args.src + y * s.x + x];
}

@compute @workgroup_size(32, 32)
fn down(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    halve(id, local, group, 32u);
}

// chiacraft (no-bindless-phones): the same with a 16 x 16 tile (up to 5 levels a dispatch), for
// GPUs whose workgroups stop under 1024 invocations (384 on the Mali-G52).
@compute @workgroup_size(16, 16)
fn down16(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>, @builtin(workgroup_id) group: vec3<u32>) {
    halve(id, local, group, 16u);
}

// A `t` x `t` tile of the levels from `args.size`, `t` the workgroup's side.
fn halve(id: vec3<u32>, local: vec3<u32>, group: vec3<u32>, t: u32) {
    var s = args.size;
    var d = (s + vec2<u32>(1u)) / 2u;
    // Out of the level is nearest of all, which a farthest-of never picks: as the edge repeated.
    var v = 1.0;
    if id.x < d.x && id.y < d.y {
        let lo = id.xy * 2u;
        let hi = min(lo + vec2<u32>(1u), s - vec2<u32>(1u));
        v = min(min(source(lo.x, lo.y, s), source(hi.x, lo.y, s)), min(source(lo.x, hi.y, s), source(hi.x, hi.y, s)));
        depths[args.dst + id.y * d.x + id.x] = v;
    }
    tile[local.y * t + local.x] = v;
    var dst = args.dst + d.x * d.y;
    var n = t;
    var origin = group.xy * t;
    s = d;
    for (var l = 1u; l < args.count; l++) {
        workgroupBarrier();
        d = (s + vec2<u32>(1u)) / 2u;
        n = n / 2u;
        origin = origin / 2u;
        let inside = local.x < n && local.y < n;
        var r = 1.0;
        if inside {
            let at = local.y * 2u * t + local.x * 2u;
            r = min(min(tile[at], tile[at + 1u]), min(tile[at + t], tile[at + t + 1u]));
        }
        workgroupBarrier();
        if inside {
            tile[local.y * t + local.x] = r;
            let g = origin + local.xy;
            if g.x < d.x && g.y < d.y {
                depths[dst + g.y * d.x + g.x] = r;
            }
        }
        dst += d.x * d.y;
        s = d;
    }
}

// Where `level` (1 and on) starts in `depths`, and how big it is.
fn level_of(level: u32) -> vec3<u32> {
    var s = (view.size + vec2<u32>(1u)) / 2u;
    var at = 0u;
    for (var l = 1u; l < level; l++) {
        at += s.x * s.y;
        s = (s + vec2<u32>(1u)) / 2u;
    }
    return vec3<u32>(at, s);
}

// chiacraft: a corner of the box a cube's records take, as `gpu_layout::pack_corner` keeps it.
fn corner(w: u32) -> vec3<f32> {
    return vec3<f32>(vec3<i32>((vec3<u32>(w) >> vec3<u32>(0u, 8u, 16u)) & vec3<u32>(255u)) - vec3<i32>(128));
}

fn tight() -> bool {
    return (view.pad.x & OCCLUSION_TIGHT) != 0u;
}

// All of the box from `lo` to `hi`, relative to this frame's camera, behind the last frame's depth.
fn hidden(cube_lo: vec3<f32>, cube_hi: vec3<f32>) -> bool {
    if view.hiz == 0u {
        return false;
    }
    let grow = vec3<f32>(view.moved.w);
    let lo = cube_lo + view.moved.xyz - grow;
    let hi = cube_hi + view.moved.xyz + grow;
    var small = vec2<f32>(1e9);
    var large = vec2<f32>(-1e9);
    var nearest = 0.0;
    for (var c = 0u; c < 8u; c++) {
        let p = vec3<f32>(
            select(lo.x, hi.x, (c & 1u) != 0u),
            select(lo.y, hi.y, (c & 2u) != 0u),
            select(lo.z, hi.z, (c & 4u) != 0u),
        );
        let clip = view.prev * vec4<f32>(p, 1.0);
        // Reaches behind that camera: there is nothing to go by.
        if clip.w < 0.05 {
            return false;
        }
        let ndc = clip.xyz / clip.w;
        small = min(small, ndc.xy);
        large = max(large, ndc.xy);
        nearest = max(nearest, ndc.z);
    }
    // Any of it off that frame's screen: what is there wasn't seen.
    if small.x < -1.0 || small.y < -1.0 || large.x > 1.0 || large.y > 1.0 {
        return false;
    }
    let screen = vec2<f32>(view.size);
    let a = vec2<f32>(small.x + 1.0, 1.0 - large.y) * 0.5 * screen;
    let b = vec2<f32>(large.x + 1.0, 1.0 - small.y) * 0.5 * screen;
    // Level 0, the depth itself, isn't kept: a box under 2 texels goes by level 1, a little farther.
    // chiacraft: one level finer with `OCCLUSION_FINER` (up to 4 texels a side, not 2): a box's
    // far corner texel no longer speaks for all of it.
    let finer = select(0, 1, (view.pad.x & OCCLUSION_FINER) != 0u);
    let level = u32(clamp(i32(ceil(log2(max(max(b.x - a.x, b.y - a.y), 1.0)))) - finer, 1, i32(max(view.levels - 1u, 1u))));
    let info = level_of(level);
    let top = vec2<u32>(screen) - vec2<u32>(1u);
    let from_ = min(vec2<u32>(a), top) >> vec2<u32>(level);
    let to = min(vec2<u32>(b), top) >> vec2<u32>(level);
    var far = 1.0;
    for (var y = from_.y; y <= to.y; y++) {
        for (var x = from_.x; x <= to.x; x++) {
            far = min(far, depths[info.x + y * info.y + x]);
        }
    }
    return nearest < far;
}

@compute @workgroup_size(256)
fn test(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= args.count {
        return;
    }
    // Distant terrain isn't in cubes: its tiles' boxes follow the draws' origins, two corners each.
    if i >= view.skip.x && i < view.skip.y {
        let at = args.count + 2u * (i - view.skip.x);
        let lo = vec3<f32>(origins[at].xyz) - view.cam_frac.xyz;
        let hi = vec3<f32>(origins[at + 1u].xyz) - view.cam_frac.xyz;
        if hidden(lo, hi) {
            draws[i * 5u + 1u] = 0u;
        }
        return;
    }
    let o = origins[i];
    if o.w != 0 {
        return;
    }
    let lo = vec3<f32>(o.xyz) * 16.0 - view.cam_frac.xyz;
    // chiacraft: a translucent draw (after the tiles) by its box, which follows the tiles' boxes.
    if tight() && i >= view.skip.y {
        let b = origins[args.count + 2u * (view.skip.y - view.skip.x) + (i - view.skip.y)];
        if hidden(lo + corner(u32(b.x)), lo + corner(u32(b.y))) {
            draws[i * 5u + 1u] = 0u;
        }
        return;
    }
    if hidden(lo, lo + vec3<f32>(16.0)) {
        draws[i * 5u + 1u] = 0u;
    }
}

fn put_draw(bucket: u32, rel: vec3<i32>, start: u32, quads: u32) {
    let at = buckets[bucket].base + atomicAdd(&buckets[bucket].count, 1u);
    let d = at * 5u;
    out_draws[d] = quads * 6u;
    out_draws[d + 1u] = 1u;
    out_draws[d + 2u] = 0u;
    out_draws[d + 3u] = start * 4u;
    out_draws[d + 4u] = at;
    out_origins[at] = vec4<i32>(rel, 0);
}

const EMPTY: u32 = 4294967295u;
// chiacraft (lod-ab, 11-29): a place put lately (`CubeTable::fresh`): not tested against the last
// frame's depth, which where cubes just took over from distant terrain is the far tile's, often over
// the blocks (the sky showed through for a frame: the "blue flash").
const FRESH: u32 = 1073741824u;
// chiacraft (lod-ab, 11-29): a bucket's fading twin (`world_render::FADING`): cubes in the band before
// where they end (`view.pad.y`: that end, blocks across from the camera, its low 16 bits, and the band
// from bit 16) draw there, with
// the pipelines that dither them into distant terrain; past the end they are distant terrain's.
const FADING: u32 = 8u;

@compute @workgroup_size(256)
fn cull(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= args.count {
        return;
    }
    var e = table[id.x];
    if e.bucket == EMPTY {
        return;
    }
    let fresh = (e.bucket & FRESH) != 0u;
    e.bucket = e.bucket & ~FRESH;
    let rel = e.cube - view.cam_cube.xyz;
    let corner0 = vec3<f32>(rel) * 16.0 - view.cam_frac.xyz;
    // chiacraft: the box its records take (`OCCLUSION_TIGHT`), else the whole cube.
    var lo = corner0;
    var hi = corner0 + vec3<f32>(16.0);
    if tight() {
        lo = corner0 + corner(e.lo);
        hi = corner0 + corner(e.hi);
    }
    let center = vec4<f32>((lo + hi) * 0.5, 1.0);
    // The box's half diagonal (a whole cube's 13.86).
    let reach = length(hi - lo) * 0.5;
    for (var p = 0u; p < 4u; p++) {
        if dot(view.planes[p], center) <= -reach {
            return;
        }
    }
    // chiacraft (turn-stutter, 12-06): the first phase of a turn's cull, the near cubes only (their
    // depth then culls the rest, `world_render::Second`).
    if (view.pad.x & OCCLUSION_NEAR) != 0u && length(clamp(vec3<f32>(0.0), lo, hi)) > f32(view.pad.x >> 16u) {
        return;
    }
    if !fresh && hidden(lo, hi) {
        return;
    }
    if view.pad.y != 0u {
        let end = f32(view.pad.y & 65535u);
        // The whole cube's columns (`corner0`), not the tight box: the band goes by columns.
        let near = length(clamp(vec2<f32>(0.0), corner0.xz, corner0.xz + vec2<f32>(16.0)));
        let far = length(max(abs(corner0.xz), abs(corner0.xz + vec2<f32>(16.0))));
        if near > end {
            return;
        }
        if far > end - f32(view.pad.y >> 16u) {
            e.bucket = e.bucket | FADING;
        }
    }
    if (e.bucket & 4u) != 0u {
        put_draw(e.bucket, rel, e.start, e.counts[0]);
        atomicAdd(&faces_drawn.count, e.counts[0]);
        return;
    }
    // Only the sides that face the camera, each run of neighbours one draw.
    var seen = array<bool, 6>((lo.x < 0.0), (lo.y < 0.0), (lo.z < 0.0), (hi.x > 0.0), (hi.y > 0.0), (hi.z > 0.0));
    var at = e.start;
    var run = 0u;
    var total = 0u;
    for (var rank = 0u; rank < 6u; rank++) {
        let n = (table[id.x].counts[rank / 2u] >> ((rank % 2u) * 16u)) & 65535u;
        if n == 0u {
            continue;
        }
        if seen[rank] {
            run += n;
            total += n;
        } else if run > 0u {
            put_draw(e.bucket, rel, at, run);
            at += run;
            run = 0u;
            at += n;
        } else {
            at += n;
        }
    }
    if run > 0u {
        put_draw(e.bucket, rel, at, run);
    }
    atomicAdd(&faces_drawn.count, total);
}

// chiacraft (lod-ab N4, 11-29): what the screen shows, for distant terrain's requests: a level of the
// pyramid (`args.size` its size, `args.src` where it starts in `depths`) copied into `draws`, a buffer
// the CPU reads back (`Occlusion::feedback`).
@compute @workgroup_size(256)
fn feedback(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= args.size.x * args.size.y {
        return;
    }
    draws[id.x] = bitcast<u32>(depths[args.src + id.x]);
}

// chiacraft (lod-ab, testkit, 11-29): the same copy for the in-flight measure (`Occlusion::read_flight`,
// `core:flight_measure`), apart from `feedback` so a build without it measures alike.
@compute @workgroup_size(256)
fn flight_copy(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= args.size.x * args.size.y {
        return;
    }
    draws[id.x] = bitcast<u32>(depths[args.src + id.x]);
}
