// base's land on the GPU (`land::gpu`): `customs` line by line, the same integers. Spliced into the
// engine's terrain shader after its prelude (`abi::GpuLandform`); its noise (`fbm`, `ramp`, `hash`,
// `fmix`, `div_floor`) is the engine's copy of `weft_noise::fixed`. The constants (`BL_*`) and the
// areas (`bl_area_*`) are written from the Rust ones (`land::gpu::source`); the sites near a job
// come in its tables (`land::gpu::tables`), worked out on the CPU as `customs` works them out:
// `jobs[t + ...]`, laid out as `BLT_*` says.

// The table's words from `t`.
// Past the buffer: 0 (the backends have no robust buffer access, and a read past it read garbage
// counts that looped the GPU past the driver's 2 s limit: gl6chk, 12-01).
fn bl_w(t: u32, i: u32) -> i32 {
    let at = t + i;
    if (at >= arrayLength(&jobs)) {
        return 0;
    }
    return jobs[at];
}

// Most records a table section holds: a count over it is garbage, read as none (the CPU's height
// then differs, which `core:terrain_check` shows), so no loop runs on for seconds.
const BL_MOST: u32 = 4096u;

// A section's count at `t + i`, 0 when it is not one (`BL_MOST`).
fn bl_n(t: u32, i: u32) -> u32 {
    let n = bl_w(t, i);
    if (n < 0 || u32(n) > BL_MOST) {
        return 0u;
    }
    return u32(n);
}

// A seed (`BL_SALTS`) from the table's seed block (its first word: where that starts, from `t`;
// a tile's tables share one).
fn bl_seed(t: u32, k: u32) -> u32 {
    return bitcast<u32>(bl_w(u32(i32(t) + bl_w(t, 0u)), k));
}

fn bl_fbm(t: u32, k: u32, x: i32, z: i32, scale: i32, octaves: u32) -> i32 {
    return fbm(bl_seed(t, k), x, z, scale, octaves);
}

// `Fields::continent`, `temperature`, `humidity`.
fn bl_continent(t: u32, x: i32, z: i32) -> i32 {
    return ((bl_fbm(t, BLS_CONTINENT, x, z, desc[D_CONT_SCALE], 4u) * 6554) >> 12u) + 614;
}

fn bl_temperature(t: u32, x: i32, z: i32) -> i32 {
    return (bl_fbm(t, BLS_TEMPERATURE, x, z, 1100 * 16, 3u) * 5734) >> 12u;
}

fn bl_humidity(t: u32, x: i32, z: i32) -> i32 {
    return (bl_fbm(t, BLS_HUMIDITY, x, z, 800 * 16, 3u) * 5734) >> 12u;
}

// The square root of `n`, rounded down (`u64::isqrt` for values under 2^32).
fn bl_isqrt(n: u32) -> u32 {
    var v = n;
    var x = 0u;
    var b = 1u << 30u;
    while (b > v) {
        b = b >> 2u;
    }
    while (b != 0u) {
        if (v >= x + b) {
            v = v - (x + b);
            x = (x >> 1u) + b;
        } else {
            x = x >> 1u;
        }
        b = b >> 2u;
    }
    return x;
}

// `a * b` (unsigned) as (low, high) words.
fn bl_mul32(a: u32, b: u32) -> vec2<u32> {
    let a0 = a & 65535u;
    let a1 = a >> 16u;
    let b0 = b & 65535u;
    let b1 = b >> 16u;
    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let mid = (p00 >> 16u) + (p01 & 65535u) + (p10 & 65535u);
    return vec2<u32>((p00 & 65535u) | (mid << 16u), a1 * b1 + (p01 >> 16u) + (p10 >> 16u) + (mid >> 16u));
}

fn bl_le64(a: vec2<u32>, b: vec2<u32>) -> bool {
    return a.y < b.y || (a.y == b.y && a.x <= b.x);
}

// `((a as i64 * b as i64) >> 12) as i32`, for `b` in 0..=4096.
fn bl_mul_shr12(a: i32, b: i32) -> i32 {
    let m = bl_mul32(u32(abs(a)), u32(b));
    // The magnitude shifted, then negated with floor's rounding for negative products.
    let q = (m.x >> 12u) | (m.y << 20u);
    if (a >= 0) {
        return i32(q);
    }
    let exact = (m.x & 4095u) == 0u;
    return -i32(q) - select(1, 0, exact);
}

// A preset's height times its area's strength (`masked`), with the strength given.
fn bl_masked(w: i32, height: i32) -> i32 {
    if (w > 0) {
        return (w * height) >> 12u;
    }
    return 0;
}

// ---- mesas ----

fn bl_mesa(t: u32, x: i32, z: i32) -> i32 {
    let w = bl_area_mesa(t, x, z);
    if (w == 0) {
        return 0;
    }
    let n = ramp(bl_fbm(t, BLS_MESAS, x, z, BL_MESA_SIZE, 4u), BL_MESA_FROM, BL_MESA_TO);
    if (n == 0) {
        return 0;
    }
    let v = (((n * w) >> 12u) * BL_MESA_HEIGHT) >> 12u;
    let step = max(BL_MESA_HEIGHT / BL_MESA_TIERS, 1);
    let d = div_floor(v, step);
    return d.x * step + min(d.y * ONE / max(BL_MESA_CLIFF, 1), step);
}

// ---- canyons ----

fn bl_canyon_line(t: u32, x: i32, z: i32) -> i32 {
    // The two warps, then the canyons at the warped point, from one `bl_fbm` call site.
    var w = vec2<i32>(x, z);
    for (var i = 0u; i < 2u; i++) {
        let f = bl_fbm(t, select(BLS_CANYON_WARP, BLS_CANYON_WARP_1, i == 1u), x, z, BL_CANYON_WARP_SCALE, 2u);
        w[i] += (f * BL_CANYON_WARP) >> 12u;
    }
    return abs(bl_fbm(t, BLS_CANYONS, w.x, w.y, BL_CANYON_SCALE, 3u));
}

// `canyons::cut` (which is 0 wherever `canyons::near` is false).
fn bl_canyon_cut(t: u32, x: i32, z: i32, base: i32) -> i32 {
    let w = bl_area_canyon(t, x, z);
    if (w == 0) {
        return 0;
    }
    let half = BL_CANYON_WIDTH;
    let d = bl_canyon_line(t, x, z);
    if (d >= half) {
        return 0;
    }
    var u = ONE - d * ONE / half;
    let depth = (BL_CANYON_DEPTH * ramp(w, 0, BL_CANYON_FULL)) >> 12u;
    let tier = BL_CANYON_TIER;
    let tiers = max(depth / tier, 1);
    u = min(u * 3 / 2, ONE);
    let span = max(ONE / tiers, 1);
    let kd = div_floor(u, span);
    let wall = ramp(kd.y, 0, span / 5);
    let down = min((kd.x * ONE / tiers) + ((wall * (ONE / tiers)) >> 12u), ONE);
    let cut = -((depth * down) >> 12u);
    return max(cut, min(BL_CANYON_FLOOR - base, 0));
}

// ---- karst ----

fn bl_karst_add(t: u32, x: i32, z: i32, base: i32) -> i32 {
    if (base < BL_SEA - BL_KARST_DEEPEST || bl_area_karst(t, x, z) == 0) {
        return 0;
    }
    let bx = x >> 4u;
    let bz = z >> 4u;
    let cx = div_floor(bx, BL_KARST_CELL).x;
    let cz = div_floor(bz, BL_KARST_CELL).x;
    let at = u32(bl_w(t, BLT_TOWERS));
    let n = bl_n(t, at);
    var add = 0;
    for (var k = 0u; k < n; k++) {
        let r = at + 1u + k * BLT_TOWER;
        let tcx = bl_w(t, r);
        let tcz = bl_w(t, r + 1u);
        if (abs(tcx - cx) > 1 || abs(tcz - cz) > 1) {
            continue;
        }
        let tx = bl_w(t, r + 2u);
        let tz = bl_w(t, r + 3u);
        let radius = bl_w(t, r + 4u);
        let height = bl_w(t, r + 5u);
        let reach = radius + radius / 2 + 1;
        if (abs(bx - tx) > reach || abs(bz - tz) > reach) {
            continue;
        }
        let ex = bx - tx;
        let ez = bz - tz;
        let d = i32(bl_isqrt(u32(ex * ex + ez * ez) * 256u));
        let wobble = bl_fbm(t, BLS_KARST_WOBBLE, x, z, 9 * 16, 2u);
        let rq = radius * 16;
        let rr = rq + ((rq * wobble) >> 12u) / 2;
        if (d >= rr) {
            continue;
        }
        let u = d * ONE / max(rr, 1);
        let side = ONE - ramp(u, BL_Q12_075, ONE);
        let dome = ONE - ((((u * u) >> 12u) * BL_Q12_012) >> 12u);
        let top = max(base, BL_SEA) + (((height * 16) * ((side * dome) >> 12u)) >> 12u);
        add = max(add, top - base);
    }
    return add;
}

fn bl_karst_sink(t: u32, x: i32, z: i32, base: i32) -> i32 {
    let bx = x >> 4u;
    let bz = z >> 4u;
    let cx = div_floor(bx, BL_SINK_CELL).x;
    let cz = div_floor(bz, BL_SINK_CELL).x;
    let at = u32(bl_w(t, BLT_SINKS));
    let n = bl_n(t, at);
    for (var k = 0u; k < n; k++) {
        let r = at + 1u + k * BLT_SINK;
        if (bl_w(t, r) != cx || bl_w(t, r + 1u) != cz) {
            continue;
        }
        let ex = x - bl_w(t, r + 2u) * 16;
        let ez = z - bl_w(t, r + 3u) * 16;
        let d = i32(bl_isqrt(u32(ex * ex + ez * ez)));
        let rq = bl_w(t, r + 4u) * 16;
        if (d < rq) {
            return min(BL_SINK_BOTTOM - base, 0);
        } else if (d < rq + 32) {
            return -max((32 - (d - rq)) / 2, 0);
        }
        return 0;
    }
    return 0;
}

// ---- reefs ----

fn bl_reef_warm(t: u32, x: i32, z: i32) -> i32 {
    return ramp(bl_temperature(t, x, z), BL_REEF_WARM_FROM, BL_REEF_WARM_TO);
}

// `reefs::add` (0 where `warm` is under a half).
fn bl_reef_add(t: u32, x: i32, z: i32, base: i32) -> i32 {
    if (base >= BL_SEA || bl_reef_warm(t, x, z) < BL_Q12_05) {
        return 0;
    }
    // The shore distance of the column's node (`shore_distance`): records node x, z, distance;
    // none listed, no shore.
    let i = div_floor(x >> 4u, BL_REEF_STEP).x;
    let j = div_floor(z >> 4u, BL_REEF_STEP).x;
    let at = u32(bl_w(t, BLT_REEF));
    let n = bl_n(t, at);
    var d = -1;
    for (var k = 0u; k < n; k++) {
        let r = at + 1u + k * 3u;
        if (bl_w(t, r) == i && bl_w(t, r + 1u) == j) {
            d = bl_w(t, r + 2u);
            break;
        }
    }
    if (d < 0) {
        return 0;
    }
    let ground = base >> 4u;
    var goal = 0;
    if (d < BL_REEF_SHORE) {
        return 0;
    } else if (d < BL_REEF_OUT_0) {
        goal = clamp(ground, BL_SEA_BLOCKS - BL_REEF_LAGOON_1, BL_SEA_BLOCKS - BL_REEF_LAGOON_0);
    } else if (d <= BL_REEF_OUT_1) {
        let patches = bl_fbm(t, BLS_REEFS, x, z, BL_REEF_PATCH_SIZE, 3u);
        if (patches > BL_REEF_PATCHES) {
            goal = BL_SEA_BLOCKS - 2;
        } else {
            goal = max(ground, BL_SEA_BLOCKS - BL_REEF_LAGOON_1 - 1);
        }
    } else {
        goal = max(ground, BL_SEA_BLOCKS - BL_REEF_LAGOON_1 - 4);
    }
    return goal * 16 - base;
}

// ---- lakes ----

// `ground_on`: the ground before the lakes and rivers over `base`.
fn bl_ground_on(t: u32, x: i32, z: i32, base: i32) -> i32 {
    return base + bl_canyon_cut(t, x, z, base) + bl_karst_add(t, x, z, base) + bl_karst_sink(t, x, z, base) + bl_reef_add(t, x, z, base);
}


// One lake's cut (`lake_cut`) from its record at `r` (`BLT_LAKE` words: x, z, radius (Q4), depth
// (Q4), axis, stretch, wobble size (Q4), widest (Q4)); `ground` the ground before it.
fn bl_lake_cut(t: u32, x: i32, z: i32, r: u32, ground: i32) -> i32 {
    let bx = x >> 4u;
    let bz = z >> 4u;
    let axis = bl_axis(u32(bl_w(t, r + 4u)));
    let ux = axis.x;
    let uz = axis.y;
    let dx = bx - bl_w(t, r);
    let dz = bz - bl_w(t, r + 1u);
    let along = (dx * ux + dz * uz) / 64;
    var across = (dz * ux - dx * uz) / 64;
    across = across * bl_w(t, r + 5u) / 16;
    let d = i32(bl_isqrt(u32(along * along + across * across))) * 16;
    let rq = bl_w(t, r + 2u);
    let widest = bl_w(t, r + 7u);
    if (d >= widest + BL_LAKE_SHORE_MOST) {
        return 0;
    }
    let wobble = bl_fbm(t, BLS_LAKE_SHORE, x, z, bl_w(t, r + 6u), 4u);
    let rr = max(rq + ((((rq * wobble) >> 12u) * BL_LAKE_WOBBLE) >> 12u), 16 * 8);
    if (d >= rr + BL_LAKE_SHORE_MOST) {
        return 0;
    }
    var goal = 0;
    if (d < rr) {
        let tt = d * ONE / rr;
        let edge = BL_LAKE_EDGE;
        let shallow = BL_LAKE_SHALLOW;
        let shelf = BL_LAKE_SHELF;
        var bed = 0;
        if (tt >= edge) {
            bed = BL_SEA - shallow - (((shelf - shallow) * ramp(tt, ONE, edge)) >> 12u);
        } else {
            let u = tt * ONE / max(edge, 1);
            let bowl = ONE - ((u * u) >> 12u);
            let deepest = max(bl_w(t, r + 3u), shelf);
            bed = BL_SEA - shelf - (((deepest - shelf) * bowl) >> 12u);
        }
        let inner = ramp(tt, ONE, BL_LAKE_ISLAND_INNER);
        let n = bl_fbm(t, BLS_LAKE_ISLANDS, x, z, BL_LAKE_ISLAND_SIZE, 3u);
        let lift = (ramp(n, BL_LAKE_ISLANDS_FROM, BL_LAKE_ISLANDS_TO) * inner) >> 12u;
        let island = BL_SEA - 16 + ((BL_LAKE_ISLAND_TOP * lift) >> 12u);
        if (lift > 0) {
            goal = max(bed, island);
        } else {
            goal = bed;
        }
    } else {
        let rise = clamp((ground - BL_SEA) >> 4u, 0, BL_LAKE_SHORE_RISE);
        let beach = BL_LAKE_BEACH;
        let width = (BL_LAKE_SHORE_BLOCKS + ((BL_LAKE_SHORE_PER_BLOCK * rise) >> 4u)) * 16;
        if (d >= rr + beach + width) {
            return 0;
        }
        let tt = max(d - rr - beach, 0) * ONE / width;
        let eased = (((tt * tt) >> 12u) * (3 * ONE - 2 * tt)) >> 12u;
        goal = BL_SEA + (((ground - BL_SEA) * eased) >> 12u);
    }
    return min(goal - ground, 0);
}

// `lakes_on` with the ground before them `ground` (worked out by the caller: it is pure).
fn bl_lakes(t: u32, x: i32, z: i32, ground: i32) -> i32 {
    let bx = x >> 4u;
    let bz = z >> 4u;
    let cx = div_floor(bx, BL_LAKE_CELL).x;
    let cz = div_floor(bz, BL_LAKE_CELL).x;
    var cut = 0;
    // The basins' lakes of the 3 by 3 cells whose middles are within reach (the first `n`), then
    // the lakes at rivers' ends listed for the column's river cell (`nl`): one loop, so one
    // `bl_lake_cut` call site (NVIDIA inlines every call site).
    let at = u32(bl_w(t, BLT_LAKES));
    let n = bl_n(t, at);
    let rc = bl_river_cell(t, bx, bz);
    var nl = 0u;
    var l0 = 0u;
    if (rc != 0u) {
        let ns = bl_n(t, rc + 2u);
        nl = bl_n(t, rc + 3u);
        l0 = rc + 4u + ns * BLT_SEG;
    }
    for (var k = 0u; k < n + nl; k++) {
        var l = l0 + (k - n) * BLT_LAKE;
        if (k < n) {
            let r = at + 1u + k * (2u + BLT_LAKE);
            if (abs(bl_w(t, r) - cx) > 1 || abs(bl_w(t, r + 1u) - cz) > 1) {
                continue;
            }
            l = r + 2u;
            // `lake_middle`: the reach test is on the middle, which is the lake's own.
            if (abs(bx - bl_w(t, l)) > BL_LAKE_REACH || abs(bz - bl_w(t, l + 1u)) > BL_LAKE_REACH) {
                continue;
            }
        }
        cut = min(cut, bl_lake_cut(t, x, z, l, ground));
    }
    return cut;
}

// ---- rivers ----

// The column's river cell's record (`net::Region::cell`), 0 if the job's tables have none.
fn bl_river_cell(t: u32, bx: i32, bz: i32) -> u32 {
    let ci = div_floor(bx, BL_RIVER_NODE).x;
    let cj = div_floor(bz, BL_RIVER_NODE).x;
    let at = u32(bl_w(t, BLT_RIVERS));
    let n = bl_n(t, at);
    var r = at + 1u;
    for (var k = 0u; k < n; k++) {
        if (bl_w(t, r) == ci && bl_w(t, r + 1u) == cj) {
            return r;
        }
        r = r + 4u + bl_n(t, r + 2u) * BLT_SEG + bl_n(t, r + 3u) * BLT_LAKE;
    }
    return 0u;
}

fn bl_mountains(t: u32, x: i32, z: i32) -> i32 {
    return ONE - ramp(bl_area_mountains(t, x, z), BL_RIVER_MOUNTAINS_FROM, BL_RIVER_MOUNTAINS_TO);
}

struct BlShape {
    half: i32,
    depth: i32,
    floodplain: i32,
    strength: i32,
}

fn bl_shape(flow: i32, mountains: i32) -> BlShape {
    let size = ramp(flow, BL_RIVER_FLOW_1, BL_RIVER_FLOW_2);
    let strength = ramp(flow, BL_RIVER_FLOW_0, BL_RIVER_FLOW_1);
    return BlShape(
        max(BL_RIVER_HALF_0 + (((BL_RIVER_HALF_1 - BL_RIVER_HALF_0) * size) >> 12u), 16),
        BL_RIVER_DEPTH_0 + (((BL_RIVER_DEPTH_1 - BL_RIVER_DEPTH_0) * size) >> 12u),
        BL_RIVER_FLOOD_0 + (((BL_RIVER_FLOOD_1 - BL_RIVER_FLOOD_0) * size) >> 12u),
        (strength * mountains) >> 12u,
    );
}

fn bl_terraced(raise: i32) -> i32 {
    let step = BL_RIVER_TERRACE;
    let kf = div_floor(max(raise, 0), step);
    let bench = step - ((step * BL_RIVER_TERRACE_RISER) >> 12u);
    let u = ramp(kf.y, bench, step);
    let s = (((u * u) >> 12u) * (3 * ONE - 2 * u)) >> 12u;
    return kf.x * step + ((step * s) >> 12u);
}

// `Seg::place`: the meandered point's distance (Q4) from segment `r`'s middle line, and the flow.
fn bl_place(t: u32, r: u32, px: i32, pz: i32) -> vec2<i32> {
    let ax = bl_w(t, r);
    let az = bl_w(t, r + 1u);
    let ex = bl_w(t, r + 2u) - ax;
    let ez = bl_w(t, r + 3u) - az;
    let len2 = max(ex * ex + ez * ez, 1);
    let num = (px - ax) * ex + (pz - az) * ez;
    // `num * 4096 / len2` clamped to 0..=4096, without 64 bits: 4096 = 64 * 64.
    var tt = 0;
    if (num >= len2) {
        tt = 4096;
    } else if (num > 0) {
        let q1 = (num * 64) / len2;
        let r1 = (num * 64) % len2;
        tt = q1 * 64 + (r1 * 64) / len2;
    }
    let cx = ax + ex * tt / 4096 - px;
    let cz = az + ez * tt / 4096 - pz;
    let d = i32(bl_isqrt(u32(cx * cx + cz * cz)));
    let f0 = bl_w(t, r + 4u);
    let f1 = bl_w(t, r + 5u);
    return vec2<i32>(d, f0 + bl_mul_shr12(f1 - f0, tt));
}

fn bl_drain_rivers(t: u32, x: i32, z: i32, land: i32) -> i32 {
    let bx = x >> 4u;
    let bz = z >> 4u;
    let rc = bl_river_cell(t, bx, bz);
    if (rc == 0u) {
        return 0;
    }
    let ns = bl_n(t, rc + 2u);
    if (ns == 0u) {
        return 0;
    }
    // Both warps from one `bl_fbm` call site.
    var pw = vec2<i32>(x, z);
    for (var i = 0u; i < 2u; i++) {
        let f = bl_fbm(t, select(BLS_RIVER_WARP_X, BLS_RIVER_WARP_Z, i == 1u), x, z, BL_RIVER_WARP_SCALE, 2u);
        pw[i] += (f * BL_RIVER_WARP) >> 12u;
    }
    let px = pw.x;
    let pz = pw.y;
    let mountains = bl_mountains(t, x, z);
    if (mountains == 0) {
        return 0;
    }
    let h0 = land;
    var cut = 0;
    for (var k = 0u; k < ns; k++) {
        let r = rc + 4u + k * BLT_SEG;
        let srise = bl_w(t, r + 6u);
        let df = bl_place(t, r, px, pz);
        let d = df.x;
        let flow = df.y;
        let sh = bl_shape(flow, mountains);
        if (sh.strength == 0 || d >= sh.half + sh.floodplain + BL_RIVER_BANKS + BL_RIVER_VALLEY_PER_BLOCK * srise) {
            continue;
        }
        let rise = (h0 - BL_SEA) >> 4u;
        if (rise < 0) {
            return 0;
        }
        let deep = sh.strength;
        let flat = sh.half + ((sh.floodplain * deep) >> 12u);
        let banks = ((BL_RIVER_BANKS + BL_RIVER_VALLEY_PER_BLOCK * min(rise, srise)) * bl_shape(flow, ONE).strength) >> 12u;
        if (d >= flat + banks) {
            continue;
        }
        var goal = 0;
        if (d < sh.half) {
            let tt = d * ONE / sh.half;
            let bowl = ONE - ((tt * tt) >> 12u);
            goal = BL_SEA - 16 - (((sh.depth - 16) * bowl) >> 12u);
        } else if (d < flat) {
            goal = BL_SEA;
        } else {
            let tt = (d - flat) * ONE / max(banks, 1);
            let eased = (((tt * tt) >> 12u) * (3 * ONE - 2 * tt)) >> 12u;
            let raise = ((h0 - BL_SEA) * eased) >> 12u;
            let benches = ramp(flow, BL_RIVER_TERRACE_FLOW_0, BL_RIVER_TERRACE_FLOW_1);
            goal = BL_SEA + raise + (((bl_terraced(raise) - raise) * benches) >> 12u);
        }
        cut = min(cut, ((min(goal - h0, 0)) * deep) >> 12u);
    }
    return cut;
}

// `q12(hypot(dx, dz) / 1000)` for `d2 = dx² + dz²` (at most 2 * 56²): the n with
// (2n - 1)² * 15625 <= d2 * 2^20 < (2n + 1)² * 15625, exactly (`land::gpu` checks every d2 once).
fn bl_waystone_q12(d2: u32) -> i32 {
    let want = bl_mul32(d2, 1048576u);
    var n = u32(floor(4.096 * sqrt(f32(d2)) + 0.5));
    // Up or down to the n that fits.
    for (var k = 0; k < 4; k++) {
        if (n > 0u && !bl_le64(bl_mul32((2u * n - 1u) * (2u * n - 1u), 15625u), want)) {
            n = n - 1u;
        } else if (bl_le64(bl_mul32((2u * n + 1u) * (2u * n + 1u), 15625u), want)) {
            n = n + 1u;
        }
    }
    return i32(n);
}

fn bl_line_rivers(t: u32, x: i32, z: i32, land: i32) -> i32 {
    // The line noise here, at x + s, x - s, z + s, z - s, then the width noise: one `bl_fbm`
    // call site (NVIDIA inlines every call site).
    let s = BL_RIVER_LINE_SLOPE;
    var f: array<i32, 6>;
    for (var i = 0u; i < 6u; i++) {
        let o = select(s * 16, -s * 16, (i & 1u) == 0u);
        let along = i >= 1u && i <= 4u;
        let px = x + select(0, o, along && i <= 2u);
        let pz = z + select(0, o, along && i >= 3u);
        let width = i == 5u;
        f[i] = bl_fbm(t, select(BLS_RIVER_LINES, BLS_RIVER_LINES_1, width), px, pz, select(BL_RIVER_LINE_SCALE, BL_RIVER_LINE_WIDTH_SIZE, width), 2u);
        if (i == 0u && abs(f[0]) > BL_Q12_03) {
            return 0;
        }
    }
    let n = f[0];
    let gx = f[1] - f[2];
    let gz = f[3] - f[4];
    let slope = max(i32(bl_isqrt(u32(gx * gx + gz * gz))), 1);
    let d = (abs(n) * 16 * 2 * s) / slope;
    let size = ramp(f[5], -BL_Q12_03, BL_Q12_03);
    let half = BL_RIVER_LINE_HALF_0 + (((BL_RIVER_LINE_HALF_1 - BL_RIVER_LINE_HALF_0) * size) >> 12u);
    let most = BL_RIVER_BANKS + BL_RIVER_VALLEY_PER_BLOCK * BL_RIVER_VALLEY_RISE;
    if (d >= half + BL_RIVER_LINE_FLOODPLAIN + most) {
        return 0;
    }
    let mountains = bl_mountains(t, x, z);
    if (mountains == 0) {
        return 0;
    }
    // Round a waystone: its nearest node within reach (on each axis).
    let bx = x >> 4u;
    let bz = z >> 4u;
    let at = u32(bl_w(t, BLT_WAYSTONES));
    let nw = bl_n(t, at);
    var near = 0xffffffffu;
    for (var k = 0u; k < nw; k++) {
        let dx = bl_w(t, at + 1u + 2u * k) - bx;
        let dz = bl_w(t, at + 2u + 2u * k) - bz;
        if (abs(dx) <= BL_RIVER_LINE_WAYSTONE_1 && abs(dz) <= BL_RIVER_LINE_WAYSTONE_1) {
            near = min(near, u32(dx * dx + dz * dz));
        }
    }
    var away = ONE;
    if (near != 0xffffffffu) {
        away = ramp(bl_waystone_q12(near), BL_RIVER_LINE_WAYSTONE_Q_0, BL_RIVER_LINE_WAYSTONE_Q_1);
    }
    let strength = (mountains * away) >> 12u;
    if (strength <= 0) {
        return 0;
    }
    let flat = half + BL_RIVER_LINE_FLOODPLAIN;
    let h0 = land;
    let rise = (h0 - BL_SEA) >> 4u;
    if (rise < 0) {
        return 0;
    }
    let banks = BL_RIVER_BANKS + BL_RIVER_VALLEY_PER_BLOCK * min(rise, BL_RIVER_VALLEY_RISE);
    if (d >= flat + banks) {
        return 0;
    }
    var goal = 0;
    if (d < half) {
        let tt = d * ONE / max(half, 1);
        let bowl = ONE - ((tt * tt) >> 12u);
        goal = BL_SEA - 16 - (((BL_RIVER_LINE_DEPTH - 16) * bowl) >> 12u);
    } else if (d < flat) {
        goal = BL_SEA;
    } else {
        let tt = (d - flat) * ONE / max(banks, 1);
        let eased = (((tt * tt) >> 12u) * (3 * ONE - 2 * tt)) >> 12u;
        goal = BL_SEA + (((h0 - BL_SEA) * eased) >> 12u);
    }
    return ((min(goal - h0, 0)) * strength) >> 12u;
}

// ---- volcanoes (`land/volcanoes.rs`) ----

fn bl_volcano_profile(kind: i32, s0: i32) -> i32 {
    let s = clamp(s0, 0, ONE);
    if (kind == 3) {
        return ONE - s;
    }
    if (kind == 1 || kind == 2) {
        let a = ONE - ((s * s) >> 12u);
        return (a * a) >> 12u;
    }
    let a = ONE - s;
    return (a * a) >> 12u;
}

fn bl_volcano_wave(ux: i32, uz: i32, k: i32, c: i32, s: i32) -> i32 {
    var re = c;
    var im = s;
    for (var i = 0; i < k; i++) {
        let r = (re * ux - im * uz) >> 12u;
        im = (re * uz + im * ux) >> 12u;
        re = r;
    }
    return re;
}

// One volcano's words at `r` (`Volcano::words`) at (`x`, `z`) (Q4) on ground `base`:
// `volcanoes::shape`.
fn bl_volcano_shape(t: u32, r: u32, x: i32, z: i32, base: i32) -> i32 {
    let ex = x - bl_w(t, r) * 16;
    let ez = z - bl_w(t, r + 1u) * 16;
    let foot = bl_w(t, r + 2u);
    let height = bl_w(t, r + 3u);
    let kind = bl_w(t, r + 7u);
    let d = i32(bl_isqrt(u32(ex * ex + ez * ez)));
    if (d >= foot) {
        return 0;
    }
    let s = d * ONE / foot;
    let sc = bl_w(t, r + 4u) * ONE / max(foot, 1);
    let flr = bl_w(t, r + 5u);
    if (s < sc) {
        let sf = (sc * BL_VOLCANO_FLOOR) >> 12u;
        if (s <= sf) {
            // A caldera's island (`Volcano::island`).
            let lake = bl_w(t, r + 14u);
            if (kind == 2 && lake != 0) {
                let island = max((lake << 4u) + 8 + BL_CALDERA_ISLAND_RISE - flr, 0);
                let ri = (bl_w(t, r + 4u) * BL_CALDERA_ISLAND) >> 12u;
                if (island > 0 && d < ri) {
                    return flr + island * (ri - d) / max(ri, 1) - base;
                }
            }
            return flr - base;
        }
        let rim = base + ((height * bl_volcano_profile(kind, sc)) >> 12u);
        let tt = (s - sf) * ONE / max(sc - sf, 1);
        let eased = (((tt * tt) >> 12u) * (3 * ONE - 2 * tt)) >> 12u;
        return flr + (((rim - flr) * eased) >> 12u) - base;
    }
    let flank = (height * bl_volcano_profile(kind, s)) >> 12u;
    let tt = (s - sc) * ONE / max(ONE - sc, 1);
    let w = (4 * tt * (ONE - tt)) >> 12u;
    let ux = ex * ONE / max(d, 1);
    let uz = ez * ONE / max(d, 1);
    let g = (3 * bl_volcano_wave(ux, uz, bl_w(t, r + 8u), bl_w(t, r + 9u), bl_w(t, r + 10u))
        + 2 * bl_volcano_wave(ux, uz, bl_w(t, r + 11u), bl_w(t, r + 12u), bl_w(t, r + 13u))) / 5;
    let amp = (height * BL_VOLCANO_RIBS) >> 12u;
    return flank + ((((amp * w) >> 12u) * g) >> 12u);
}

// `volcanoes::add`: the highest of the cones whose foot holds (`x`, `z`) (Q4).
fn bl_volcanoes(t: u32, x: i32, z: i32, base: i32) -> i32 {
    let bx = x >> 4u;
    let bz = z >> 4u;
    let at = u32(bl_w(t, BLT_VOLCANOES));
    let n = bl_n(t, at);
    var best = 0;
    var found = false;
    for (var k = 0u; k < n; k++) {
        let r = at + 1u + k * BLT_VOLCANO;
        let ex = bx - bl_w(t, r);
        let ez = bz - bl_w(t, r + 1u);
        let fb = bl_w(t, r + 2u) >> 4u;
        if (abs(ex) > fb + 8 || abs(ez) > fb + 8 || ex * ex + ez * ez >= fb * fb + 64) {
            continue;
        }
        let a = bl_volcano_shape(t, r, x, z, base);
        if (!found || a > best) {
            best = a;
        }
        found = true;
    }
    return best;
}

// ---- craters, tarns, streams ----

fn bl_craters(t: u32, x: i32, z: i32, base: i32) -> i32 {
    let bx = x >> 4u;
    let bz = z >> 4u;
    let cx = div_floor(bx, BL_CRATER_CELL).x;
    let cz = div_floor(bz, BL_CRATER_CELL).x;
    let at = u32(bl_w(t, BLT_CRATERS));
    let n = bl_n(t, at);
    for (var k = 0u; k < n; k++) {
        let r = at + 1u + k * BLT_CRATER;
        if (bl_w(t, r) != cx || bl_w(t, r + 1u) != cz) {
            continue;
        }
        let mx = bl_w(t, r + 2u);
        let mz = bl_w(t, r + 3u);
        if (abs(bx - mx) > BL_CRATER_REACH || abs(bz - mz) > BL_CRATER_REACH) {
            return 0;
        }
        let ex = x - mx * 16;
        let ez = z - mz * 16;
        let d = i32(bl_isqrt(u32(ex * ex + ez * ez)));
        let u = d * ONE / (bl_w(t, r + 4u) * 16);
        let out = BL_CRATER_RIM_OUT;
        if (u >= out) {
            return 0;
        }
        let rim = bl_w(t, r + 6u) * 16;
        let ground = bl_w(t, r + 7u);
        if (u < ONE) {
            let u2 = (u * u) >> 12u;
            let u6 = (((u2 * u2) >> 12u) * u2) >> 12u;
            return ground - (((bl_w(t, r + 5u) * 16) * (ONE - u2)) >> 12u) + ((rim * u6) >> 12u) - base;
        }
        let v = (out - u) * ONE / (out - ONE);
        let w = (v * v) >> 12u;
        let crest = ground + ((rim * w) >> 12u);
        return ((crest - base) * w) >> 12u;
    }
    return 0;
}

fn bl_tarns(t: u32, x: i32, z: i32, base: i32) -> i32 {
    let bx = x >> 4u;
    let bz = z >> 4u;
    let cx = div_floor(bx, BL_TARN_CELL).x;
    let cz = div_floor(bz, BL_TARN_CELL).x;
    let at = u32(bl_w(t, BLT_TARNS));
    let n = bl_n(t, at);
    for (var k = 0u; k < n; k++) {
        let r = at + 1u + k * BLT_TARN;
        if (bl_w(t, r) != cx || bl_w(t, r + 1u) != cz) {
            continue;
        }
        let mx = bl_w(t, r + 2u);
        let mz = bl_w(t, r + 3u);
        let radius = bl_w(t, r + 4u);
        let level = bl_w(t, r + 5u);
        let depth = bl_w(t, r + 6u);
        let dx = bx - mx;
        let dz = bz - mz;
        if (dx * dx + dz * dz > radius * radius) {
            return 0;
        }
        let ex = x - mx * 16;
        let ez = z - mz * 16;
        let d = i32(bl_isqrt(u32(ex * ex + ez * ez)));
        let rq = radius * 16;
        if (d > rq) {
            return 0;
        }
        let u = d * 4096 / rq;
        let deep = ((depth - 1) * (4096 - ((u * u) >> 12u))) >> 12u;
        let bed = level - 1 - deep;
        return min(bed * 16 + 8 - base, 0);
    }
    return 0;
}

fn bl_streams(t: u32, x: i32, z: i32, ground: i32) -> i32 {
    let bx = x >> 4u;
    let bz = z >> 4u;
    let at = u32(bl_w(t, BLT_STREAMS));
    let n = bl_n(t, at);
    var bed = 0x7fffffff;
    for (var k = 0u; k < n; k++) {
        let r = at + 1u + k * 3u;
        if (bl_w(t, r) == bx && bl_w(t, r + 1u) == bz) {
            bed = min(bed, bl_w(t, r + 2u));
        }
    }
    if (bed == 0x7fffffff) {
        return 0;
    }
    return min(bed * 16 + 8 - ground, 0);
}

// ---- the whole ----

// `customs` at (`x`, `z`) (Q4): the engine's sum of the landforms before this one is `below`, so
// the ground under the mesas (`base_ground`) is `below` plus the mesas and the erosion.
// ---- glaciers (`glaciers::add`) ----

// `cooled`: a climate value cooled by the height `h` (blocks) over the sea.
fn bl_cooled(v: i32, h: i32) -> i32 {
    return v - ((BL_SNOW_K * clamp(h - BL_SEA_BLOCKS, -32767, 32767)) >> 8u);
}

// 1 at the middle of `a..b`, 0 at its ends and past them (`glaciers::tent`).
fn bl_tent(v: i32, a: i32, b: i32) -> i32 {
    let mid = (a + b) / 2;
    return min(ramp(v, a, mid), ramp(v, b, mid));
}

// The ice and moraines over the ground `under + erosion` (`under` before the erosion).
fn bl_glacier(t: u32, x: i32, z: i32, under: i32, erosion: i32) -> i32 {
    if (bl_seed(t, BLS_GLACIERS_ON) == 0u) {
        return 0;
    }
    let rise = bl_area_rise(t, x, z);
    if (rise == 0) {
        return 0;
    }
    let cold = bl_cooled(bl_temperature(t, x, z), under >> 4u);
    if (cold >= BL_GLACIER_MORAINE_END) {
        return 0;
    }
    let r = ONE - min(abs(bl_fbm(t, BLS_MOUNTAINS, x, z, BL_GLACIER_WIDTH, 4u) * 2), ONE);
    if (r >= BL_GLACIER_SIDE) {
        return 0;
    }
    let ice = ramp(cold, BL_GLACIER_SNOUT, BL_GLACIER_WHOLE);
    let r2 = (r * r) >> 12u;
    var thick = 0;
    if (ice > 0 && r < BL_GLACIER_FILL) {
        let hills = ((bl_fbm(t, BLS_HILLS, x, z, BL_GLACIER_HILLS, 4u) * BL_GLACIER_HEIGHT) >> 12u) / 7;
        let top = BL_GLACIER_THICK - ((r2 * BL_GLACIER_THIN) >> 12u);
        let fill = ((rise * (top - hills)) >> 12u) - erosion;
        thick = (ice * max(fill, 0)) >> 12u;
        if (thick > BL_GLACIER_CREVASSE_THICK && abs(bl_fbm(t, BLS_CREVASSES, x, z, BL_GLACIER_CREVASSE_SCALE, 2u)) < BL_GLACIER_CREVASSE_WIDTH) {
            thick -= BL_GLACIER_CREVASSE_DEPTH;
        }
    }
    let side = (bl_tent(r, BL_GLACIER_FILL, BL_GLACIER_SIDE) * ice) >> 12u;
    let end = (bl_tent(cold, BL_GLACIER_SNOUT, BL_GLACIER_MORAINE_END) * ramp(r, BL_GLACIER_FILL, (BL_GLACIER_FILL * 3) / 4)) >> 12u;
    let moraine = (((BL_GLACIER_MORAINE * max(side, end)) >> 12u) * rise) >> 12u;
    return thick + moraine;
}

// ---- star dunes (`star_dunes::add`) ----

// What the star dunes add at a column: its own cell's dune, the higher of its cone and nearest arm.
fn bl_star_dune(t: u32, x: i32, z: i32) -> i32 {
    if (bl_seed(t, BLS_STAR_DUNES_ON) == 0u) {
        return 0;
    }
    let bx = x >> 4u;
    let bz = z >> 4u;
    let cx = div_floor(bx, BL_STAR_CELL).x;
    let cz = div_floor(bz, BL_STAR_CELL).x;
    let h = hash(bl_seed(t, BLS_STAR_DUNES), cx, 0, cz);
    if ((h & 4095u) >= u32(BL_STAR_CHANCE)) {
        return 0;
    }
    let g = fmix(h);
    let k = fmix(g);
    let span = u32(BL_STAR_CELL - 2 * BL_STAR_REACH);
    let px = cx * BL_STAR_CELL + BL_STAR_REACH + i32((h >> 12u) % span);
    let pz = cz * BL_STAR_CELL + BL_STAR_REACH + i32(g % span);
    let dx = bx - px;
    let dz = bz - pz;
    if (abs(dx) > BL_STAR_REACH || abs(dz) > BL_STAR_REACH || bl_area_star_dune(t, px * 16, pz * 16) < 2048) {
        return 0;
    }
    var radius = BL_STAR_RADIUS_MIN + i32((g >> 12u) % u32(BL_STAR_RADIUS_SPAN));
    let r16 = radius * 16;
    let high = r16 * BL_STAR_HIGH_MIN / 128 + ((i32(k % 4096u) * (r16 * BL_STAR_HIGH_SPAN / 128)) >> 12u);
    let diagonal = ((k >> 12u) & 1u) == 1u;
    var u = dx;
    var v = dz;
    if (diagonal) {
        radius = (radius * 181) >> 7u;
        u = dx + dz;
        v = dx - dz;
    }
    let a = abs(u);
    let b = abs(v);
    let r = max(a, b) + ((min(a, b) * 53) >> 7u);
    var out = 0;
    if (r < radius) {
        let c = ONE - r * ONE / radius;
        out = (high * ((c * c) >> 12u)) >> 12u;
    }
    var i = 0u;
    var along = a;
    var across = b;
    if (a >= b) {
        i = select(0u, 1u, u < 0);
    } else {
        i = select(2u, 3u, v < 0);
        along = b;
        across = a;
    }
    let share = BL_STAR_ARM_MIN + i32((k >> (13u + 4u * i)) & 15u) * BL_STAR_ARM_SPAN / 15;
    let arm = radius * share / 128;
    if (along < arm) {
        let e = ONE - along * ONE / arm;
        let width = ((radius * 58) >> 7u) * e / ONE + 4;
        if (across < width) {
            let s = ONE - across * ONE / width;
            let crest = (high * ((e * e) >> 12u)) >> 12u;
            out = max(out, (crest * s) >> 12u);
        }
    }
    return out;
}

// ---- rift valleys (`rifts::cut`) ----

fn bl_smooth(e: i32) -> i32 {
    return (((e * e) >> 12u) * (3 * ONE - 2 * e)) >> 12u;
}

// What the rift valleys change at a column whose ground is `ground`.
fn bl_rift(t: u32, x: i32, z: i32, ground: i32) -> i32 {
    if (bl_seed(t, BLS_RIFTS_ON) == 0u) {
        return 0;
    }
    let area = bl_area_rift(t, x, z);
    if (area == 0) {
        return 0;
    }
    let n = abs(bl_fbm(t, BLS_RIFTS, x, z, BL_RIFT_SIZE, 2u));
    if (n >= BL_RIFT_SHOULDER) {
        return 0;
    }
    let lift = (bl_smooth(ramp(n, BL_RIFT_SHOULDER, BL_RIFT_WALL)) * BL_RIFT_LIFT) >> 12u;
    var d = lift;
    if (n < BL_RIFT_WALL) {
        let wall = bl_smooth(ramp(n, BL_RIFT_WALL, BL_RIFT_FLOOR));
        let rise = ramp(bl_fbm(t, BLS_RIFT_FLOOR, x, z, BL_RIFT_FLOOR_SIZE, 1u), -BL_RIFT_FLOOR_SPREAD, BL_RIFT_FLOOR_SPREAD);
        let floor = BL_RIFT_BOTTOM + ((rise * BL_RIFT_FLOOR_RISE) >> 12u);
        let drop = min(floor - (ground + lift), 0);
        d += (wall * drop) >> 12u;
    }
    return (d * area) >> 12u;
}

// ---- escarpments (`escarpments::add`) ----

// What the escarpments add at a column: the plateau on the noise's high side, a step across the wall.
fn bl_escarpment(t: u32, x: i32, z: i32) -> i32 {
    if (bl_seed(t, BLS_ESCARPMENTS_ON) == 0u) {
        return 0;
    }
    let area = bl_area_escarpment(t, x, z);
    if (area == 0) {
        return 0;
    }
    let n = bl_fbm(t, BLS_ESCARPMENTS, x, z, BL_ESCARP_SIZE, 3u);
    if (n <= -BL_ESCARP_WALL) {
        return 0;
    }
    let e = ramp(n, -BL_ESCARP_WALL, BL_ESCARP_WALL);
    let step = (((e * e) >> 12u) * (3 * ONE - 2 * e)) >> 12u;
    let tall = ramp(bl_fbm(t, BLS_ESCARP_TALL, x, z, BL_ESCARP_TALL_SIZE, 1u), -2048, 2048);
    let high = BL_ESCARP_HIGH_MIN + ((tall * BL_ESCARP_HIGH_SPAN) >> 12u);
    return (((step * high) >> 12u) * area) >> 12u;
}

// ---- drumlins and eskers (`drumlins::add`) ----

// What the drumlins and eskers add at a column: its own cell's drumlin or an esker's ridge.
fn bl_drumlins(t: u32, x: i32, z: i32) -> i32 {
    if (bl_seed(t, BLS_DRUMLINS_ON) == 0u) {
        return 0;
    }
    let area = bl_area_drumlin(t, x, z);
    if (area == 0) {
        return 0;
    }
    let bx = x >> 4u;
    let bz = z >> 4u;
    var hill = 0;
    let cx = div_floor(bx, BL_DRUMLIN_CELL).x;
    let cz = div_floor(bz, BL_DRUMLIN_CELL).x;
    let h = hash(bl_seed(t, BLS_DRUMLINS), cx, 0, cz);
    if ((h & 4095u) < u32(BL_DRUMLIN_CHANCE)) {
        let g = fmix(h);
        let k = fmix(g);
        let span = u32(BL_DRUMLIN_CELL - 2 * BL_DRUMLIN_REACH);
        let dx0 = cx * BL_DRUMLIN_CELL + BL_DRUMLIN_REACH + i32((h >> 12u) % span);
        let dz0 = cz * BL_DRUMLIN_CELL + BL_DRUMLIN_REACH + i32(g % span);
        let dx = bx - dx0;
        let dz = bz - dz0;
        if (abs(dx) <= BL_DRUMLIN_REACH && abs(dz) <= BL_DRUMLIN_REACH && bl_area_drumlin(t, dx0 * 16, dz0 * 16) >= 2048) {
            var long = BL_DRUMLIN_LONG_MIN + i32((g >> 12u) % u32(BL_DRUMLIN_LONG_SPAN));
            let share = BL_DRUMLIN_NARROW_MIN + ((i32(k % 4096u) * BL_DRUMLIN_NARROW_SPAN) >> 12u);
            var narrow = max((long * share) >> 12u, 2);
            let fh = hash(bl_seed(t, BLS_DRUMLIN_FLOW), div_floor(dx0, BL_DRUMLIN_FLOW).x, 0, div_floor(dz0, BL_DRUMLIN_FLOW).x);
            let lie = (fh >> 8u) & 3u;
            if (lie >= 2u) {
                long = (long * 181) >> 7u;
                narrow = (narrow * 181) >> 7u;
            }
            let high = BL_DRUMLIN_HIGH_MIN + ((i32((k >> 16u) % 4096u) * BL_DRUMLIN_HIGH_SPAN) >> 12u);
            var u = dx;
            var v = dz;
            if (lie == 1u) {
                u = dz;
                v = dx;
            } else if (lie == 2u) {
                u = dx + dz;
                v = dx - dz;
            } else if (lie == 3u) {
                u = dx - dz;
                v = dx + dz;
            }
            if (u > 0) {
                long = long * BL_DRUMLIN_TAIL;
            }
            if (abs(u) < long && abs(v) < narrow) {
                let s = u * u * ONE / (long * long) + v * v * ONE / (narrow * narrow);
                if (s < ONE) {
                    let w = ONE - s;
                    hill = (high * ((w * w) >> 12u)) >> 12u;
                }
            }
        }
    }
    let n = abs(bl_fbm(t, BLS_ESKERS, x, z, BL_ESKER_SIZE, 2u));
    var esker = 0;
    if (n < BL_ESKER_WIDTH) {
        let e = ramp(n, BL_ESKER_WIDTH, 0);
        let sm = (((e * e) >> 12u) * (3 * ONE - 2 * e)) >> 12u;
        esker = (((sm * BL_ESKER_HIGH) >> 12u) * area) >> 12u;
    }
    return max(hill, esker);
}

// ---- inselbergs (`inselbergs::add`) ----

// What the inselbergs add at a column: its own cell's dome.
fn bl_inselberg(t: u32, x: i32, z: i32) -> i32 {
    if (bl_seed(t, BLS_INSELBERGS_ON) == 0u) {
        return 0;
    }
    let bx = x >> 4u;
    let bz = z >> 4u;
    let cx = div_floor(bx, BL_INSEL_CELL).x;
    let cz = div_floor(bz, BL_INSEL_CELL).x;
    let h = hash(bl_seed(t, BLS_INSELBERGS), cx, 0, cz);
    if ((h & 4095u) >= u32(BL_INSEL_CHANCE)) {
        return 0;
    }
    let g = fmix(h);
    let k = fmix(g);
    let span = u32(BL_INSEL_CELL - 2 * BL_INSEL_REACH);
    let ix = cx * BL_INSEL_CELL + BL_INSEL_REACH + i32((h >> 12u) % span);
    let iz = cz * BL_INSEL_CELL + BL_INSEL_REACH + i32(g % span);
    let dx = bx - ix;
    let dz = bz - iz;
    if (abs(dx) > BL_INSEL_REACH || abs(dz) > BL_INSEL_REACH) {
        return 0;
    }
    var long = BL_INSEL_LONG_MIN + i32((g >> 12u) % u32(BL_INSEL_LONG_SPAN));
    let share = BL_INSEL_NARROW_MIN + ((i32(k % 4096u) * BL_INSEL_NARROW_SPAN) >> 12u);
    var narrow = (long * share) >> 12u;
    let lie = (k >> 12u) & 3u;
    if (lie >= 2u) {
        long = (long * 181) >> 7u;
        narrow = (narrow * 181) >> 7u;
    }
    var u = dx;
    var v = dz;
    if (lie == 1u) {
        u = dz;
        v = dx;
    } else if (lie == 2u) {
        u = dx + dz;
        v = dx - dz;
    } else if (lie == 3u) {
        u = dx - dz;
        v = dx + dz;
    }
    if (abs(u) >= long || abs(v) >= narrow) {
        return 0;
    }
    let s = u * u * ONE / (long * long) + v * v * ONE / (narrow * narrow);
    if (s >= ONE || bl_area_inselberg(t, ix * 16, iz * 16) < 2048) {
        return 0;
    }
    let high = BL_INSEL_HIGH_MIN + ((i32((k >> 16u) % 4096u) * BL_INSEL_HIGH_SPAN) >> 12u);
    let s3 = (((s * s) >> 12u) * s) >> 12u;
    var up = (high * (ONE - s3)) >> 12u;
    if (s > BL_INSEL_SIDE) {
        let n = abs(bl_fbm(t, BLS_INSEL_GULLIES, x, z, BL_INSEL_GULLY_SIZE, 1u));
        let cut = ramp(n, BL_INSEL_GULLY, 0);
        up -= (((cut * BL_INSEL_GULLY_DEPTH) >> 12u) * s) >> 12u;
    }
    return max(up, 0);
}

// ---- atolls (`atolls::add`) ----

// What the atolls change at a column whose ground is `ground`: its own cell's atoll.
fn bl_atoll(t: u32, x: i32, z: i32, ground: i32) -> i32 {
    if (bl_seed(t, BLS_ATOLLS_ON) == 0u) {
        return 0;
    }
    let bx = x >> 4u;
    let bz = z >> 4u;
    let cx = div_floor(bx, BL_ATOLL_CELL).x;
    let cz = div_floor(bz, BL_ATOLL_CELL).x;
    let h = hash(bl_seed(t, BLS_ATOLLS), cx, 0, cz);
    if ((h & 4095u) >= u32(BL_ATOLL_CHANCE)) {
        return 0;
    }
    let g = fmix(h);
    let margin = BL_ATOLL_R_MAX + BL_ATOLL_SLOPE + 2;
    let span = u32(BL_ATOLL_CELL - 2 * margin);
    let ax = cx * BL_ATOLL_CELL + margin + i32((h >> 12u) % span);
    let az = cz * BL_ATOLL_CELL + margin + i32(g % span);
    let r = BL_ATOLL_R_MIN + i32((g >> 12u) % u32(BL_ATOLL_R_MAX - BL_ATOLL_R_MIN + 1));
    let d2 = (bx - ax) * (bx - ax) + (bz - az) * (bz - az);
    let inner = r - BL_ATOLL_RING;
    let foot = r + BL_ATOLL_SLOPE;
    if (d2 > foot * foot || bl_area_atoll(t, ax * 16, az * 16) < 2048) {
        return 0;
    }
    if (d2 <= inner * inner) {
        return BL_ATOLL_LAGOON - ground;
    }
    if (d2 <= r * r) {
        let n = bl_fbm(t, BLS_ATOLL_CHANNELS, x, z, BL_ATOLL_CHANNEL_SIZE, 1u);
        if (n > BL_ATOLL_CHANNELS) {
            return BL_ATOLL_CHANNEL - ground;
        }
        return BL_ATOLL_ISLE - ground;
    }
    let u = (d2 - r * r) * ONE / (foot * foot - r * r);
    return ((BL_ATOLL_RIM - ground) * (ONE - u)) >> 12u;
}

// ---- hoodoos (`hoodoos::add`) ----

// What the hoodoos add at a column: its own cell's spire's shaft or skirt.
fn bl_hoodoo(t: u32, x: i32, z: i32) -> i32 {
    if (bl_seed(t, BLS_HOODOOS_ON) == 0u) {
        return 0;
    }
    let bx = x >> 4u;
    let bz = z >> 4u;
    let cx = div_floor(bx, BL_HOODOO_CELL).x;
    let cz = div_floor(bz, BL_HOODOO_CELL).x;
    let h = hash(bl_seed(t, BLS_HOODOOS), cx, 0, cz);
    if ((h & 4095u) >= u32(BL_HOODOO_CHANCE)) {
        return 0;
    }
    let g = fmix(h);
    let margin = BL_HOODOO_R_MAX + 2;
    let span = u32(BL_HOODOO_CELL - 2 * margin);
    let sx = cx * BL_HOODOO_CELL + margin + i32((h >> 12u) % span);
    let sz = cz * BL_HOODOO_CELL + margin + i32(g % span);
    let r = BL_HOODOO_R_MIN + i32((g >> 12u) % u32(BL_HOODOO_R_MAX - BL_HOODOO_R_MIN + 1));
    let d2 = (bx - sx) * (bx - sx) + (bz - sz) * (bz - sz);
    let skirt = r + 1;
    if (d2 > skirt * skirt) {
        return 0;
    }
    let a = bl_area_hoodoo(t, sx * 16, sz * 16);
    if (a < 1024) {
        return 0;
    }
    var high = BL_HOODOO_LOW + i32((g >> 20u) % u32(BL_HOODOO_SPAN));
    if (d2 > r * r) {
        high = high / 3;
    }
    return ((high * 16) * a) >> 12u;
}

// ---- sea stacks (`sea_stacks::add`) ----

// What the sea stacks add at a column whose ground is `ground`: its own cell's stack only.
fn bl_sea_stack(t: u32, x: i32, z: i32, ground: i32) -> i32 {
    if (bl_seed(t, BLS_SEA_STACKS_ON) == 0u) {
        return 0;
    }
    let bx = x >> 4u;
    let bz = z >> 4u;
    let cx = div_floor(bx, BL_STACK_CELL).x;
    let cz = div_floor(bz, BL_STACK_CELL).x;
    let h = hash(bl_seed(t, BLS_SEA_STACKS), cx, 0, cz);
    if ((h & 4095u) >= u32(BL_STACK_CHANCE)) {
        return 0;
    }
    let g = fmix(h);
    let margin = BL_STACK_R_MAX + 1;
    let span = u32(BL_STACK_CELL - 2 * margin);
    let sx = cx * BL_STACK_CELL + margin + i32((h >> 12u) % span);
    let sz = cz * BL_STACK_CELL + margin + i32(g % span);
    let r = BL_STACK_R_MIN + i32((g >> 12u) % u32(BL_STACK_R_MAX - BL_STACK_R_MIN + 1));
    let d2 = (bx - sx) * (bx - sx) + (bz - sz) * (bz - sz);
    if (d2 > r * r || bl_area_sea_stack(t, sx * 16, sz * 16) < 2048) {
        return 0;
    }
    let top = BL_STACK_TOP_MIN + i32((g >> 20u) % u32(BL_STACK_TOP_SPAN));
    let cap = d2 * BL_STACK_CAP / (r * r);
    return max((top - cap) * 16 - ground, 0);
}

// ---- basalt coasts (`basalt_coast::add`) ----

// What the basalt coast adds at a column whose ground is `ground`.
fn bl_basalt(t: u32, x: i32, z: i32, ground: i32) -> i32 {
    if (bl_seed(t, BLS_BASALT_ON) == 0u) {
        return 0;
    }
    let a = bl_area_basalt(t, x, z);
    if (a == 0) {
        return 0;
    }
    let k = ramp(bl_continent(t, x, z), 0, BL_BASALT_CLIFF_TO);
    let cliff = (k * BL_BASALT_CLIFF) >> 12u;
    let fill = max(BL_BASALT_SHELF - ground, 0);
    let cz = (z >> 4u) >> 1u;
    let cx = ((x >> 4u) + (cz & 1)) >> 1u;
    let step = i32((hash(bl_seed(t, BLS_BASALT_COLUMNS), cx, 0, cz) >> 16u) % u32(BL_BASALT_STEPS));
    return ((cliff + fill + step * 16) * a) >> 12u;
}

// ---- salt flats (`salt_flats::flatten`) ----

// What the salt flats change at a column whose ground is `ground`.
fn bl_salt_flat(t: u32, x: i32, z: i32, ground: i32) -> i32 {
    if (bl_seed(t, BLS_SALT_FLATS_ON) == 0u) {
        return 0;
    }
    let a = bl_area_salt_flat(t, x, z);
    if (a == 0) {
        return 0;
    }
    let w = (((a * a) >> 12u) * (3 * ONE - 2 * a)) >> 12u;
    var d = ((BL_SALT_LEVEL - ground) * w) >> 12u;
    if (a == ONE) {
        let n1 = abs(bl_fbm(t, BLS_SALT_CRACKS, x, z, BL_SALT_CRACK_SIZE, 1u));
        let n2 = abs(bl_fbm(t, BLS_SALT_CRACKS_2, x, z, BL_SALT_CRACK_SIZE, 1u));
        if (n1 < BL_SALT_CRACK || n2 < BL_SALT_CRACK) {
            d += 16;
        }
    }
    return d;
}

// ---- tepuis (`tepuis::add`) ----

// What the tepuis add at a column.
fn bl_tepui(t: u32, x: i32, z: i32) -> i32 {
    if (bl_seed(t, BLS_TEPUIS_ON) == 0u) {
        return 0;
    }
    let area = bl_area_tepui(t, x, z);
    if (area == 0) {
        return 0;
    }
    let n = bl_fbm(t, BLS_TEPUIS, x, z, BL_TEPUI_SIZE, 3u);
    if (n <= BL_TEPUI_TALUS_FROM) {
        return 0;
    }
    let wall = ramp(n, BL_TEPUI_FROM, BL_TEPUI_TOP_FROM);
    let talus = ramp(n, BL_TEPUI_TALUS_FROM, BL_TEPUI_FROM);
    let shape = (wall * (ONE - BL_TEPUI_SHARE) + talus * BL_TEPUI_SHARE) >> 12u;
    let tall = ramp(bl_fbm(t, BLS_TEPUI_TALL, x, z, BL_TEPUI_TALL_SIZE, 1u), -2048, 2048);
    let high = BL_TEPUI_LOW + ((tall * BL_TEPUI_SPAN) >> 12u);
    var rough = 0;
    if (wall != 0) {
        let r = (bl_fbm(t, BLS_TEPUI_TOP, x, z, BL_TEPUI_ROUGH_SIZE, 2u) * BL_TEPUI_ROUGH) >> 12u;
        rough = (r * wall) >> 12u;
    }
    return ((((shape * high) >> 12u) + rough) * area) >> 12u;
}

// ---- fjords (`fjords::cut`) ----

// What the fjords take from a column whose ground is `ground`.
fn bl_fjord(t: u32, x: i32, z: i32, ground: i32) -> i32 {
    if (bl_seed(t, BLS_FJORDS_ON) == 0u) {
        return 0;
    }
    let area = bl_area_fjord(t, x, z);
    if (area == 0) {
        return 0;
    }
    let n = abs(bl_fbm(t, BLS_FJORDS, x, z, BL_FJORD_SCALE, 2u));
    if (n >= BL_FJORD_WALL) {
        return 0;
    }
    let inland = ramp(bl_continent(t, x, z), BL_FJORD_INLAND_FROM, BL_FJORD_INLAND_TO);
    let drop = BL_FJORD_FLOOR + ((inland * BL_FJORD_RISE) >> 12u) - ground;
    if (drop >= 0) {
        return 0;
    }
    var m = ONE;
    if (n > BL_FJORD_CORE) {
        let u = ramp(n, BL_FJORD_WALL, BL_FJORD_CORE);
        m = (((u * u) >> 12u) * (3 * ONE - 2 * u)) >> 12u;
    }
    let s = (m * area) >> 12u;
    return (s * drop) >> 12u;
}

fn bl_land(x: i32, z: i32, below: i32, t: u32) -> i32 {
    let mesa = bl_mesa(t, x, z);
    // terrain-wins: the erosion (`erosion.wgsl`), when the world has it (`BLS_EROSION_ON`).
    var erosion = 0;
    if (bl_seed(t, BLS_EROSION_ON) != 0u) {
        erosion = bl_erode(t, x, z, below + mesa);
    }
    let flat = below + mesa + erosion;
    let volcano = bl_volcanoes(t, x, z, flat);
    let glacier = bl_glacier(t, x, z, below + mesa, erosion);
    let tepui = bl_tepui(t, x, z);
    let hoodoo = bl_hoodoo(t, x, z) + bl_inselberg(t, x, z) + bl_drumlins(t, x, z) + bl_escarpment(t, x, z) + bl_star_dune(t, x, z);
    let salt = bl_salt_flat(t, x, z, flat + volcano + glacier + tepui + hoodoo);
    let basalt = bl_basalt(t, x, z, flat + volcano + glacier + tepui + salt);
    let pillar = bl_sea_stack(t, x, z, flat + volcano + glacier + tepui + salt + basalt);
    let atoll = bl_atoll(t, x, z, flat + volcano + glacier + tepui + salt + basalt + pillar + hoodoo);
    let rift = bl_rift(t, x, z, flat + volcano + glacier + tepui + salt + basalt + pillar + hoodoo + atoll);
    let fjord = bl_fjord(t, x, z, flat + volcano + glacier + tepui + salt + basalt + pillar + hoodoo + atoll + rift);
    let base = flat + volcano + glacier + tepui + salt + basalt + pillar + hoodoo + atoll + rift + fjord;
    let canyons = bl_canyon_cut(t, x, z, base);
    var karst = bl_karst_sink(t, x, z, base);
    if (bl_area_karst(t, x, z) != 0) {
        karst += bl_karst_add(t, x, z, base);
    }
    var reefs = 0;
    if (bl_reef_warm(t, x, z) >= BL_Q12_05) {
        reefs = bl_reef_add(t, x, z, base);
    }
    let ground = base + canyons + karst + reefs;
    let lakes = bl_lakes(t, x, z, ground);
    let land = ground + lakes;
    let rivers = min(bl_drain_rivers(t, x, z, land), bl_line_rivers(t, x, z, land));
    let craters = bl_craters(t, x, z, land + rivers);
    let before = land + rivers + craters;
    let tarns = bl_tarns(t, x, z, before);
    let streams = bl_streams(t, x, z, before + tarns);
    return mesa + erosion + volcano + glacier + tepui + salt + basalt + pillar + hoodoo + atoll + rift + fjord + canyons + karst + reefs + lakes + rivers + craters + tarns + streams;
}
