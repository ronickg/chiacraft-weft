
enable wgpu_mesh_shader;
enable draw_index;

// This stage consumes only the compacted, visible runs of opaque open
// terrain. Share the indexed shader's corner decode, lighting and winding.
struct FarTriangle {
    @builtin(triangle_indices) indices: vec3<u32>,
}
struct FarMesh {
    @builtin(vertex_count) vertex_count: u32,
    @builtin(primitive_count) primitive_count: u32,
    @builtin(vertices) vertices: array<LodVaryings, 64>,
    @builtin(primitives) primitives: array<FarTriangle, 32>,
}
var<workgroup> far_mesh: FarMesh;

@mesh(far_mesh) @workgroup_size(64)
fn ms_lod_open(@builtin(local_invocation_index) lane: u32,
               @builtin(workgroup_id) group: vec3<u32>,
               @builtin(draw_index) draw: u32) {
    // Push constants are the capacity and bucket base. Quad ranges live
    // after the normal origins so the indexed depth pass stays unchanged.
    let slot = far_draw.base + draw;
    let run = vec2<u32>(origins[u32(far_draw.cube.x) + slot].xy);
    let first = group.x * 16u;
    let count = min(16u, run.y - first);
    if lane == 0u {
        far_mesh.vertex_count = count * 4u;
        far_mesh.primitive_count = count * 2u;
    }
    if lane < count * 4u {
        let vi = (run.x + first) * 4u + lane;
        far_mesh.vertices[lane] = lod_varyings(lod_vertex(vi, slot, false, false, false));
    }
    if lane < count * 2u {
        let v = 4u * (lane / 2u);
        let b = v + 1u + (lane & 1u);
        far_mesh.primitives[lane].indices = vec3(v, b, b + 1u);
    }
}
