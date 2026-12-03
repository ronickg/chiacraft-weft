// SPDX-License-Identifier: MPL-2.0
//
// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy
// of the MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.
//
// `land::erosion` on the GPU, the same integers: Rune Skovbo Johansen's erosion filter (runevision,
// 2026, MPL-2.0), as `erosion.rs` writes it again (its header says what we changed). Spliced in by
// `land::gpu::source` after its constants: `erosion::wgsl` puts this file's constants (`BLE_*`)
// in front. It asks `land::gpu` for the seeds `BLS_HILLS`, `BLS_MOUNTAINS` and
// `BLS_EROSION_0..2`, the areas `bl_area_rise`, `bl_area_hills` and `bl_area_hills_inland`, and
// `bl_isqrt`; the engine's prelude for `hash` and `div_floor`. Every product fits 32 bits (the
// Rust holds the base slope to 4 for that).

fn ble_isqrt(v: i32) -> i32 {
    if (v <= 0) {
        return 0;
    }
    return i32(bl_isqrt(u32(v)));
}

fn ble_ease_out(t: i32) -> i32 {
    let v = ONE - clamp(t, 0, ONE);
    return ONE - ((v * v) >> 12u);
}

fn ble_pow_inv(t: i32) -> i32 {
    let u = ONE - clamp(t, 0, ONE);
    return ONE - ((u * ble_isqrt(u << 12u)) >> 12u);
}

fn ble_sin(q: i32) -> i32 {
    let p = ((q + ONE / 2) & (ONE - 1)) - ONE / 2;
    let y = p * (ONE / 2 - abs(p)) / 256;
    return y + ((922 * (((y * abs(y)) >> 12u) - y)) >> 12u);
}

fn ble_bell(d2: i32) -> i32 {
    let t = ONE - d2 * ONE / BLE_REACH;
    if (t <= 0) {
        return 0;
    }
    return (((t * t) >> 12u) * t) >> 12u;
}

fn ble_unit(x: i32, z: i32) -> vec2<i32> {
    let l = ble_isqrt(x * x + z * z);
    if (l == 0) {
        return vec2<i32>(ONE, 0);
    }
    return vec2<i32>(x * ONE / l, z * ONE / l);
}

fn ble_phacelle(seed: u32, x: i32, z: i32, cell: i32, dir: vec2<i32>) -> vec2<i32> {
    let ix = div_floor(x, cell).x;
    let iz = div_floor(z, cell).x;
    let fx = (x - ix * cell) * ONE / cell;
    let fz = (z - iz * cell) * ONE / cell;
    let perp = vec2<i32>(-dir.y, dir.x);
    var c = 0;
    var s = 0;
    var w_sum = 0;
    for (var j = -1; j <= 2; j++) {
        for (var i = -1; i <= 2; i++) {
            let h = hash(seed, ix + i, 0, iz + j);
            let rx = i32(h & 0xFFFu) - 2048;
            let rz = i32((h >> 12u) & 0xFFFu) - 2048;
            let vx = fx - i * ONE - rx;
            let vz = fz - j * ONE - rz;
            let w = ble_bell((vx * vx + vz * vz) >> 12u);
            if (w == 0) {
                continue;
            }
            let phase = (((vx * perp.x + vz * perp.y) >> 12u) * BLE_TURNS) >> 12u;
            c += ble_sin(phase + ONE / 2) * w;
            s += ble_sin(phase + ONE / 4) * w;
            w_sum += w;
        }
    }
    if (w_sum == 0) {
        return vec2<i32>(0, 0);
    }
    let cc = c / w_sum;
    let ss = s / w_sum;
    let m = max(ble_isqrt(cc * cc + ss * ss), BLE_FLOOR);
    return vec2<i32>(cc * ONE / m, ss * ONE / m);
}

fn ble_relief(t: u32, x: i32, z: i32, rise: i32, hills: i32) -> i32 {
    var v = 0;
    if (rise > 0) {
        let n = bl_fbm(t, BLS_MOUNTAINS, x, z, BLE_RANGE_WIDTH, BLE_RELIEF_OCTAVES) * 2;
        let r = ONE - min(ble_isqrt(n * n + BLE_CREST * BLE_CREST), ONE);
        v += (((r * r) >> 12u) * ((BLE_RANGE_HEIGHT * rise) >> 12u)) >> 12u;
    }
    if (hills > 0) {
        v += (bl_fbm(t, BLS_HILLS, x, z, BLE_HILLS_SIZE, BLE_RELIEF_OCTAVES) * hills) >> 12u;
    }
    return v;
}

// `erosion::erode` at (`x`, `z`) (Q4) over ground `under` (the engine's `below` plus the mesas).
// The ranges' fade (Q12): a smoothstep over their rise (`ranges_fade`).
fn ble_ranges(rise: i32) -> i32 {
    let r = ramp(rise, BLE_RANGES_FROM, BLE_RANGES_TO);
    return (((r * r) >> 12u) * (3 * ONE - 2 * r)) >> 12u;
}

fn bl_erode(t: u32, x: i32, z: i32, under: i32) -> i32 {
    let rise = bl_area_rise(t, x, z);
    let ranges = ble_ranges(rise);
    if (ranges == 0) {
        return 0;
    }
    let hills = (bl_area_hills(t, x, z) * BLE_HILLS_COAST + bl_area_hills_inland(t, x, z) * BLE_HILLS_INLAND) >> 12u;
    if (rise == 0 && hills == 0) {
        return 0;
    }
    let d = BLE_STEP;
    let gx = clamp((ble_relief(t, x + d, z, rise, hills) - ble_relief(t, x - d, z, rise, hills)) * ONE / (2 * d), -4 * ONE, 4 * ONE);
    let gz = clamp((ble_relief(t, x, z + d, rise, hills) - ble_relief(t, x, z - d, rise, hills)) * ONE / (2 * d), -4 * ONE, 4 * ONE);
    let slope = ble_isqrt(gx * gx + gz * gz);
    let shore = ramp(under, BLE_SHORE_FROM, BLE_SHORE_TO);
    var mask = (((ble_ease_out(slope * ONE / BLE_FULL_SLOPE) * shore) >> 12u) * ranges) >> 12u;
    if (mask == 0) {
        return 0;
    }
    let u = ble_unit(gx, gz);
    var sx = (u.x * BLE_ASSUMED) >> 12u;
    var sz = (u.y * BLE_ASSUMED) >> 12u;
    var fade = 0;
    var total = 0;
    for (var o = 0u; o < BLE_OCTAVES; o++) {
        let dir = ble_unit(sx, sz);
        let p = ble_phacelle(bl_seed(t, BLS_EROSION_0 + o), x, z, BLE_CELL >> o, dir);
        let sg = sign(p.y);
        sx += (dir.y * sg * BLE_GULLY) >> 12u;
        sz -= (dir.x * sg * BLE_GULLY) >> 12u;
        let faded = fade + (((p.x - fade) * mask) >> 12u);
        total += (faded * (BLE_DEPTH >> o)) >> 12u;
        fade = faded;
        mask = (ble_pow_inv(mask) * ble_ease_out((abs(p.y) * BLE_ONSET) >> 12u)) >> 12u;
    }
    return total;
}
