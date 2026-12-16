// chiacraft (far-gpu-table, 12-08): the draws of the settled far tiles, made here each frame from a
// table kept on the GPU (`client::world_render::far_table`), not by the CPU's far loop. One thread a
// tile: the same choices as `WorldRenderer::draw`'s `tile` (its frustum test, in the cubes' mask or
// past them, its ground kind, covered by cubes, the sides that face the camera, the runs of its
// groups), and its records appended to its bucket (`page * FAR_BUCKETS + slot`). A tile wholly behind
// the last frame's depth (`hidden`, as `occlusion.wgsl`'s `test` zeroed the CPU's records) writes none.
// The prelude (`gpu_layout::far_cull_prelude`) declares the bindings, the structs and `hidden`.

// What one tile's choices give its runs.
struct Tile {
    origin: vec4<i32>,
    page: u32,
    level: u32,
    ground: u32,
    covered: bool,
    behind: bool,
    hidden: bool,
    first: u32,
    count: u32,
    stride: u32,
    skip: u32,
}

fn slot_of(kind: u32, layer: u32) -> u32 {
    if layer == 1u {
        return 3u;
    }
    if layer == 2u {
        return 4u;
    }
    if kind == 6u {
        return 1u;
    }
    if kind == 7u {
        return 2u;
    }
    return 0u;
}

fn ground_slot(kind: u32) -> u32 {
    return select(select(0u, 1u, kind == 6u), 2u, kind == 7u);
}

// `tile`'s `draw`: one run of `len` quads from `s`, of `layer`, plants or not.
fn draw(t: Tile, layer: u32, s: u32, len: u32, plants: bool) {
    atomicAdd(&sums[min(t.level, 7u)], len);
    if layer == 0u && t.covered {
        return;
    }
    if t.behind && layer != 1u {
        atomicAdd(&sums[11u], len);
        if (far.flags & FAR_HORIZON_DROP) != 0u {
            return;
        }
    }
    var kind = 3u;
    if layer == 0u && !plants {
        kind = t.ground;
    }
    if layer == 0u {
        let k = ground_slot(kind);
        atomicAdd(&sums[8u + k], len);
        if (far.skip_kinds & (1u << k)) != 0u {
            return;
        }
    }
    if t.hidden {
        return;
    }
    if t.stride != 0u && layer == 0u && !plants && s < t.first + t.count {
        atomicAdd(&sums[12u], min(len, t.first + t.count - s));
    }
    if t.skip == 0u || layer != 0u || plants || s >= t.first + t.count {
        emit_run(t, layer, kind, s, len);
        return;
    }
    // Subtract hidden intervals only from ALWAYS. Coalesce the remaining
    // adjacent quads, even across a cluster boundary. Preserve any tail
    // belonging to BESIDE_CUBES in the last run.
    let end = s + len;
    var cursor = s;
    var mask = t.skip;
    var removed = 0u;
    while mask != 0u {
        let j = firstTrailingBit(mask);
        mask &= mask - 1u;
        let start = max(s, t.first + j * t.stride);
        let stop = min(end, t.first + min(t.count, (j + 1u) * t.stride));
        if stop <= start {
            continue;
        }
        if start > cursor {
            emit_run(t, layer, kind, cursor, start - cursor);
        }
        removed += stop - start;
        cursor = stop;
    }
    if cursor < end {
        emit_run(t, layer, kind, cursor, end - cursor);
    }
    if removed > 0u {
        atomicAdd(&sums[13u], removed);
    }
}

fn emit_run(t: Tile, layer: u32, kind: u32, s: u32, len: u32) {
    if (far.flags & FAR_PROBE_LEVELS) != 0u {
        atomicAdd(&sums[14u + min(t.level, 7u)], len);
    }
    let bucket = t.page * FAR_BUCKETS + slot_of(kind, layer);
    let at = buckets[bucket].base + atomicAdd(&buckets[bucket].count, 1u);
    let d = at * 5u;
    out_draws[d] = len * 6u;
    out_draws[d + 1u] = 1u;
    out_draws[d + 2u] = 0u;
    out_draws[d + 3u] = s * 4u;
    out_draws[d + 4u] = at;
    out_origins[at] = t.origin;
    // Preserve indexed commands for depth, fallback and non-mesh buckets.
    // Only compacted, visible runs are partitioned into 16-quad meshlets.
    if far.pad0 != 0u && layer == 0u && kind == 6u {
        if (far.flags & FAR_PROBE_LEVELS) != 0u {
            atomicAdd(&sums[24u], (len + 15u) / 16u);
            atomicAdd(&sums[25u], len);
        }
        let m = far.pad0 * 5u + at * 3u;
        out_draws[m] = (len + 15u) / 16u;
        out_draws[m + 1u] = 1u;
        out_draws[m + 2u] = 1u;
        out_origins[far.pad0 + at] = vec4<i32>(i32(s), i32(len), 0, 0);
    }
    atomicAdd(&sums[FAR_SUMS_BUCKETS + 2u * bucket], 1u);
    atomicAdd(&sums[FAR_SUMS_BUCKETS + 2u * bucket + 1u], len);
}

// Both encodings enclose the drawn faces. Expand again for the
// 1/8-block bias, jitter and roundoff. Depth tests retain camera motion
// padding and abandon off-screen or near-plane crossings as for tiles.
fn cluster_hidden(i: u32, j: u32, side: u32, base: vec3<i32>, frac: vec3<f32>, refine: bool) -> bool {
    // FarEntry.pad stores a signed Y origin and a positive step in packed mode.
    let q = table[i].pad;
    let packed = table[i].clusters[select(j, j / 2u, q != 0u)];
    let w = vec3(packed[0], packed[1], packed[2]);
    if q == 0u {
        return bounds_hidden(w, side, base, frac, refine, true);
    }
    // Decode the same conservative intervals as far_table::clusters.
    let pair = w >> vec3((j & 1u) * 16u);
    let sx = max(1, table[i].size / 128);
    let step_size = vec3(sx, i32(q >> 16u), sx);
    let anchor = base + vec3(-32 * sx, bitcast<i32>(q << 16u) >> 16u, -32 * sx);
    let low = anchor + vec3<i32>(pair & vec3(255u)) * step_size;
    let high = anchor + vec3<i32>((pair >> vec3(8u)) & vec3(255u)) * step_size;
    return box_hidden(vec3<f32>(low) - frac, vec3<f32>(high) - frac, side, refine, true);
}

fn bounds_hidden(w: vec3<u32>, side: u32, base: vec3<i32>, frac: vec3<f32>, refine: bool, depth: bool) -> bool {
    let a = bitcast<vec3<i32>>(w << vec3(16u)) >> vec3(16u);
    let b = bitcast<vec3<i32>>(w) >> vec3(16u);
    let lo = vec3<f32>(base + a) - frac;
    let hi = vec3<f32>(base + b) - frac;
    return box_hidden(lo, hi, side, refine, depth);
}

fn box_hidden(lo: vec3<f32>, hi: vec3<f32>, side: u32, refine: bool, depth: bool) -> bool {
    // Apply the tile's facing test to the tighter box only for a single
    // normal. Mixed ranges (6) and eye-plane crossings stay conservative.
    if side < 6u {
        let axis = side % 3u;
        if select(hi[axis] < -1.0, lo[axis] > 1.0, side < 3u) {
            return true;
        }
    }
    let center = (lo + hi) * 0.5;
    let half = (hi - lo) * 0.5;
    let guard = 1.0 + 0.005 * (length(center) + length(half));
    for (var p = 0u; p < 4u; p++) {
        let plane = view.planes[p];
        if dot(plane, vec4(center, 1.0)) < -dot(abs(plane.xyz), half) - guard {
            return true;
        }
    }
    return depth && hidden_box(lo - vec3(1.0), hi + vec3(1.0), refine);
}

fn floor_div16(v: i32) -> i32 {
    return select(v / 16, (v - 15) / 16, v < 0);
}

@compute @workgroup_size(64)
fn far_cull(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= far.count {
        return;
    }
    let i = places[id.x];
    let e = table[i];
    if (e.flags & FAR_ENTRY_FREE) != 0u {
        return;
    }
    let cc = view.cam_cube.xyz;
    let frac = view.cam_frac.xyz;
    let o = e.org.xy;
    let y0 = e.org.z;
    let y1 = e.org.w;
    let size = e.size;
    let spill = e.spill;
    let half = vec3<f32>(f32(size), f32(y1 - y0), f32(size)) * 0.5;
    // Camera-relative in whole blocks first, then the camera's fraction: no f32 world positions.
    let lo = vec3<i32>(o.x - cc.x * 16, y0 - cc.y * 16, o.y - cc.z * 16);
    let center = vec3<f32>(lo) + half - frac;
    // Add 0.05 blocks to the CPU sphere so that rounding at the edge
    // keeps the tile in the parity check. Normal draws can tighten it below.
    let reach = length(half + vec3<f32>(f32(spill), 0.0, f32(spill))) + 0.05;
    // For settled ground, also test the tile box against each current view
    // plane. Its support radius is tighter than a sphere for tall cliffs.
    // Keep the sphere for the CPU parity check and free-facing vegetation.
    // Pad for the vertical bias, projection jitter and rounding at distance.
    let box_ok = (far.flags & FAR_CHECK) == 0u && e.counts[3][0] == 0u && e.counts[4][0] == 0u;
    let bound = half + vec3<f32>(f32(spill), 0.0, f32(spill));
    let guard = 1.0 + (length(center) + reach) * 0.005;
    for (var p = 0u; p < 4u; p++) {
        let plane = view.planes[p];
        let radius = select(reach, min(reach, dot(abs(plane.xyz), bound) + guard), box_ok);
        if !(dot(plane, vec4<f32>(center, 1.0)) > -radius) {
            return;
        }
    }
    let b_lo = vec3<i32>(lo.x - spill, lo.y, lo.z - spill);
    let b_hi = vec3<i32>(lo.x + size + spill, lo.y + (y1 - y0), lo.z + size + spill);
    let near_cubes = b_lo.x < far.masked.y && b_hi.x > far.masked.x && b_lo.z < far.masked.y && b_hi.z > far.masked.x;
    let col0 = vec2<i32>(floor_div16(o.x), floor_div16(o.y)) - far.cam_col;
    let col1 = vec2<i32>(floor_div16(o.x + size - 1), floor_div16(o.y + size - 1)) - far.cam_col;
    let mh = far.mask_half;
    let in_mask = col0.x <= mh && col1.x >= -mh && col0.y <= mh && col1.y >= -mh;
    let far_xz = length(vec2<f32>(abs(center.x) + half.x, abs(center.z) + half.z));
    let cull_covered = (far.flags & FAR_CULL_COVERED) != 0u;
    // The camera and the tile's columns from the camera's cube corner, in blocks.
    let c = frac.xz;
    let o_rel = vec2<f32>(f32(lo.x), f32(lo.z));
    // A settled tile's fade is 2: past 1.5.
    var past_cubes = false;
    if cull_covered && far.cubes_end >= 0.0 {
        let r = f32(spill + 2 * (size / i32(FAR_CELLS)) + 2);
        let a = o_rel - vec2<f32>(r);
        let b = a + vec2<f32>(f32(size) + 2.0 * r);
        past_cubes = length(clamp(c, a, b) - c) >= far.cubes_end + 1.0;
    }
    var ground = 6u;
    if (in_mask && !past_cubes) || (far.flags & FAR_OPEN) == 0u {
        ground = 3u;
    } else if (far.flags & FAR_END) != 0u && far_xz > far.end_from {
        ground = 7u;
    }
    var covered = false;
    if cull_covered && ground == 3u && near_cubes && (e.flags & FAR_ENTRY_COVER) != 0u && (far.flags & FAR_MASK_OK) != 0u {
        let first = e.cover.xy - far.cam_col;
        let last = e.cover.zw - far.cam_col;
        let m = max(max(abs(first.x), abs(first.y)), max(abs(last.x), abs(last.y)));
        if m <= far.window {
            let r = f32(spill + e.margin);
            let a = o_rel - vec2<f32>(r);
            let b = a + vec2<f32>(f32(size) + 2.0 * r);
            let d = length(max(abs(a - c), abs(b - c)));
            covered = (far.flags & FAR_FADE_FROM) == 0u || d + 1.0 <= far.fade_from;
        }
    }
    let extent = half + vec3<f32>(1.0) + vec3<f32>(f32(spill), 0.0, f32(spill));
    let s_lo = center - extent;
    let s_hi = center + extent;
    var seen = array<bool, 6>((s_lo.x < 0.0), (s_lo.y < 0.0), (s_lo.z < 0.0), (s_hi.x > 0.0), (s_hi.y > 0.0), (s_hi.z > 0.0));
    var pad = 0;
    if e.level == 0u {
        pad = i32(FAR_DETAIL_PAD);
    }
    var t: Tile;
    t.origin = vec4<i32>(o.x / 16 - cc.x - pad, -cc.y, o.y / 16 - cc.z - pad, e.data);
    t.page = e.page;
    t.level = e.level;
    t.ground = ground;
    t.covered = covered;
    t.behind = (e.flags & FAR_ENTRY_BEHIND) != 0u;
    // Restrict finer queries to settled, unmasked terrain without billboards.
    // The regular box test still handles the near handoff and moving foliage.
    let refine = box_ok && ground == 6u && (far.flags & FAR_REFINE) != 0u;
    t.hidden = (far.flags & FAR_CHECK) == 0u && hidden_box(vec3<f32>(b_lo) - frac, vec3<f32>(b_hi) - frac, refine);
    let split_end = ground == 7u && !near_cubes && e.pad != 0u;
    if !t.hidden && !covered && (ground == 6u || split_end) && e.cluster_stride > 0u && (far.flags & FAR_CLUSTERS) != 0u {
        t.first = e.offset;
        t.stride = e.cluster_stride;
        // Descend only into children intersecting a drawable side.
        // A range spanning two sides stays live if either side is seen.
        var candidates = 0u;
        for (var r = 0u; r < 6u; r++) {
            let n = table[i].counts[0][r];
            if seen[r] && n > 0u {
                let first = t.count / t.stride;
                let last = (t.count + n - 1u) / t.stride;
                candidates |= (0xffffffffu >> (31u - last)) & (0xffffffffu << first);
            }
            t.count += n;
        }
        let base = vec3(lo.x, -cc.y * 16, lo.z);
        // Set bits arrive in face order. Advance the side cursor at most
        // five times per tile, including empty and skipped directions.
        var rank = 0u;
        var side_end = table[i].counts[0][0];
        while candidates != 0u {
            let j = firstTrailingBit(candidates);
            candidates &= candidates - 1u;
            while rank < 5u && j * t.stride >= side_end {
                rank++;
                side_end += table[i].counts[0][rank];
            }
            let single = min(t.count, (j + 1u) * t.stride) <= side_end;
            if cluster_hidden(i, j, select(6u, rank, single), base, frac, refine) {
                t.skip |= 1u << j;
            }
        }
        // A disjoint hole can add one indirect command. Keep the original
        // page allocation even for 32 alternating visible and hidden groups.
        // End tiles here have at most three original runs (six ALWAYS sides).
        let extra = select(8u, 3u, split_end);
        if countOneBits(t.skip & ~(t.skip << 1u)) > extra {
            t.skip = 0u;
        }
    }
    // Its ground: `ALWAYS` by side then `BESIDE_CUBES` by side (seen there only near the cubes), runs of
    // neighbours drawn one draw (`runs`).
    var off = e.offset;
    var run_s = 0u;
    var run_len = 0u;
    for (var g = 0u; g < 12u; g++) {
        let r = g % 6u;
        let n = table[i].counts[g / 6u][r];
        let drawn = seen[r] && (g < 6u || near_cubes);
        if n > 0u && drawn {
            if run_len == 0u {
                run_s = off;
            }
            run_len += n;
        } else if n > 0u && run_len > 0u {
            draw(t, 0u, run_s, run_len, false);
            run_len = 0u;
        }
        off += n;
    }
    if run_len > 0u {
        draw(t, 0u, run_s, run_len, false);
        run_len = 0u;
    }
    // Its see-through surfaces (layer 2), by side.
    for (var r = 0u; r < 6u; r++) {
        let n = table[i].counts[2][r];
        if n > 0u && seen[r] {
            if run_len == 0u {
                run_s = off;
            }
            run_len += n;
        } else if n > 0u && run_len > 0u {
            draw(t, 2u, run_s, run_len, false);
            run_len = 0u;
        }
        off += n;
    }
    if run_len > 0u {
        draw(t, 2u, run_s, run_len, false);
    }
    let plants_at = off;
    let plants = e.counts[3][0];
    if plants > 0u {
        draw(t, 0u, plants_at, plants, true);
    }
    let forest = e.counts[4][0];
    if forest > 0u && (far.flags & FAR_FOREST) != 0u {
        // Rotating crowns use only the current view planes. Never trust
        // previous frame depth to remove an individual crown at a silhouette.
        if far.pad1 != 0u && !t.hidden && e.forest_bounds.w != 0u {
            let outside = bounds_hidden(e.forest_bounds.xyz, 6u, t.origin.xyz * 16, frac, false, false);
            if (far.flags & FAR_PROBE_LEVELS) != 0u {
                atomicAdd(&sums[22u], forest);
                if outside {
                    atomicAdd(&sums[23u], forest);
                }
            }
            // Keep the pre-cull level counters consistent with the other runs.
            t.hidden = outside;
        }
        draw(t, 1u, plants_at + plants, forest, false);
    }
}
