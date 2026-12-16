// One group per active probe. The CPU builds the DDA and quadrature tables
// once, including signed offsets in the padded, x-major voxel volume.
struct RcParams {
    grid: u32, side: u32, rays: u32, bins: u32,
    directions: u32, outputs: u32, start: u32, count: u32,
}
struct RcLight { sky: vec3<f32>, lamps: vec3<f32> }
var<immediate> rc: RcParams;
@group(1) @binding(0) var<storage, read> vox: array<u32>;
@group(1) @binding(1) var<storage, read> tables: array<u32>;
@group(1) @binding(2) var<storage, read> probes: array<u32>;
@group(1) @binding(3) var<storage, read> parent_light: array<RcLight>;
@group(1) @binding(4) var<storage, read_write> result_words: array<u32>;
var<workgroup> merged: array<RcLight, 384>;
var<workgroup> incident: array<RcLight, 6>;

fn rgb_at(i: u32) -> vec3<f32> {
    return bitcast<vec3<f32>>(vec3<u32>(vox[i], vox[i+1u], vox[i+2u]));
}

fn trace_interval(origin: u32, probe_idx: u32, j: u32) -> RcLight {
    let entry = rc.rays + j * 2u;
    let start = tables[entry];
    let end = start + 3u * tables[entry+1u];
    var through = 1.0;
    var light: RcLight;
    for (var i = start; i < end; i += 3u) {
        let material = vox[2u * (origin + tables[i]) + 1u];
        let opacity = vox[material];
        let emission = rgb_at(material + 4u);
        if (opacity >= 15u) {
            let packed = vox[2u * (origin + tables[i+1u])];
            let sky = f32(packed & 255u) / 15.0;
            let rgb = vec3<f32>((vec3<u32>(packed) >> vec3<u32>(8,16,24)) & vec3<u32>(255)) / 15.0;
            let albedo = rgb_at(material + 1u);
            light.sky += albedo * (through * ((sky*sky)*(sky*sky)));
            light.lamps += (emission + albedo * (rgb * rgb) * 0.25) * through;
            return light;
        }
        let distance_in_cell = bitcast<f32>(tables[i+2u]);
        light.lamps += emission * (through * distance_in_cell);
        if (opacity != 0u) {
            through *= pow(1.0 - f32(opacity) / 15.0, distance_in_cell);
        }
    }
    for (var k = 0u; k < 8u; k++) {
        let tap = probe_idx + 2u + 2u * k;
        let w = bitcast<f32>(probes[tap+1u]);
        if (w > 0.0) {
            let far_light = parent_light[probes[tap] * rc.directions + j];
            light.sky += far_light.sky * (through * w);
            light.lamps += far_light.lamps * (through * w);
        }
    }
    return light;
}

fn corner_light(origin: u32, bin: u32) -> RcLight {
    var light = incident[bin];
    let strides = vec3<u32>(1u, rc.grid, rc.grid * rc.grid);
    for (var face = 0u; face < 6u; face++) {
        if (face / 2u == bin / 2u) { continue; }
        let d = strides[face / 2u];
        let wall = select(origin - d, origin + d, (face & 1u) != 0u);
        let mat = vox[2u * wall + 1u];
        if (vox[mat] < 15u || any(rgb_at(mat + 4u) > vec3<f32>(0.0))) { continue; }
        let albedo = rgb_at(mat + 1u);
        let incoming = incident[face ^ 1u];
        light.sky += incoming.sky * albedo * 0.125;
        light.lamps += incoming.lamps * albedo * 0.0625;
    }
    return light;
}

@compute @workgroup_size(64)
fn solve(@builtin(workgroup_id) group_id: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let id = group_id.x + group_id.y * 8192u;
    if (id >= rc.count) { return; }
    let probe_idx = rc.start + id * 18u;
    let origin = probes[probe_idx];
    for (var j = lane; j < rc.directions; j += 64u) {
        merged[j] = trace_interval(origin, probe_idx, j);
    }
    workgroupBarrier();
    for (var bin = lane; bin < rc.outputs; bin += 64u) {
        let entry = rc.bins + 2u * bin;
        let start = tables[entry];
        let end = start + 2u * tables[entry+1u];
        var light: RcLight;
        for (var i = start; i < end; i += 2u) {
            let sample_light = merged[tables[i]];
            let w = bitcast<f32>(tables[i+1u]);
            light.sky += sample_light.sky * w;
            light.lamps += sample_light.lamps * w;
        }
        if (rc.outputs == 6u) {
            incident[bin] = light;
        } else {
            // Two aligned vec3s, matching the RcLight array in the next shell.
            let base = 8u * (id * rc.outputs + bin);
            for (var c = 0u; c < 3u; c++) {
                result_words[base+c] = bitcast<u32>(light.sky[c]);
                result_words[base+4u+c] = bitcast<u32>(light.lamps[c]);
            }
        }
    }
    workgroupBarrier();
    if (rc.outputs == 6u && lane < 6u) {
        let light = corner_light(origin, lane);
        let stride = rc.side * rc.side * rc.side;
        let idx = probes[probe_idx+1u] + lane * stride;
        result_words[idx] = pack4x8unorm(vec4<f32>(sqrt(light.sky), 1.0));
        result_words[idx + 6u*stride] = pack4x8unorm(vec4<f32>(sqrt(light.lamps), 1.0));
    }
}
