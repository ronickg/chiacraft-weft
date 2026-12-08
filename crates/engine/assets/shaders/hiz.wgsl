// The last frame's depth pyramid, asked whether a box is hidden behind it: `occlusion.wgsl`'s
// (chiacraft, far-gpu-table 12-08: moved here as it was, shared with `far_cull.wgsl`). Goes after a
// prelude that declares `view: View` and `depths: array<f32>`.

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
