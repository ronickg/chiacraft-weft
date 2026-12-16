// Publish into the same bindless RGBA8 texture as the CPU. The emissive
// mask also includes solid cells which have no incident light probe.
var<immediate> dims: vec4<u32>;
@group(1) @binding(0) var<storage, read> atlas_words: array<u32>;
@group(1) @binding(1) var<storage, read> vox: array<u32>;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let side = dims.x;
    let x = u32(pos.x);
    let y = u32(pos.y);
    if (y < 12u * side) {
        return unpack4x8unorm(atlas_words[x + y * side * side]);
    }
    let p = vec3<u32>(x % side, x / side, y - 12u*side) + vec3<u32>(dims.z);
    let cell = p.x + dims.y * (p.y + dims.y * p.z);
    let m = vox[2u * cell + 1u];
    let emission = bitcast<vec3<f32>>(vec3<u32>(vox[m+4u], vox[m+5u], vox[m+6u]));
    return vec4<f32>(select(0.0, 1.0, any(emission > vec3<f32>(0.0))));
}
