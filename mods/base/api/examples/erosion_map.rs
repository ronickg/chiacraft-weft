//! The erosion filter's map (terrain-wins step 4): the land's heights shaded by a low sun from the
//! north-west, without the erosion (left) and with it (right), and the erosion alone (blue cut,
//! red raised), side by side. No game, no GPU: `land::height` and `land::erosion::erode`. Q4 maths,
//! a pixel a column `step` blocks apart.
//!
//!     cargo run -p base_api --example erosion_map -- <seed> <x> <z> <blocks across> <blocks a pixel> <out.png>

use base_api::land::{self as l};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let arg = |i: usize, d: i64| a.get(i).and_then(|s| s.parse().ok()).unwrap_or(d);
    let seed = arg(1, 1) as u64;
    let (cx, cz) = (arg(2, 0) as i32, arg(3, 0) as i32);
    let across = arg(4, 2048) as i32;
    let step = arg(5, 2).max(1) as i32;
    let out = a
        .get(6)
        .cloned()
        .unwrap_or_else(|| "erosion_map.png".into());
    let f = l::fields(seed);
    l::erosion::set_on(true);
    let n = (across / step) as usize;
    let (x0, z0) = (cx - across / 2, cz - across / 2);
    // Heights in blocks (f32) with and without the erosion, one more row and column for the shade.
    let m = n + 1;
    let (mut with, mut without, mut ero) = (vec![0f32; m * m], vec![0f32; m * m], vec![0f32; m * m]);
    for j in 0..m {
        for i in 0..m {
            let (x, z) = ((x0 + i as i32 * step) * 16, (z0 + j as i32 * step) * 16);
            let e = l::erosion(&f, x, z);
            let h = l::height(&f, x, z);
            with[j * m + i] = h as f32 / 16.0;
            without[j * m + i] = (h - e) as f32 / 16.0;
            ero[j * m + i] = e as f32 / 16.0;
        }
    }
    let w = n * 3;
    let mut img = vec![0u8; w * n * 3];
    let shade = |hs: &[f32], i: usize, j: usize| -> [u8; 3] {
        let h = hs[j * m + i];
        let (dx, dz) = (hs[j * m + i + 1] - h, hs[(j + 1) * m + i] - h);
        // A sun low in the north-west: lit where the ground faces up and toward -x, -z.
        let (nx, ny, nz) = (-dx / step as f32, 1.0, -dz / step as f32);
        let len = (nx * nx + ny * ny + nz * nz).sqrt();
        let lit = ((-nx * 0.6 + ny * 0.5 - nz * 0.6) / len / 1.0).clamp(0.0, 1.0);
        let sea = h <= base_api::SEA as f32;
        let base = if sea { [70.0, 110.0, 170.0] } else { [200.0 - (h - 64.0).clamp(0.0, 150.0) * 0.4, 190.0, 150.0] };
        let k = 0.25 + 0.85 * lit;
        [(base[0] * k).min(255.0) as u8, (base[1] * k).min(255.0) as u8, (base[2] * k).min(255.0) as u8]
    };
    for j in 0..n {
        for i in 0..n {
            let px = |k: usize, c: [u8; 3], img: &mut Vec<u8>| {
                let o = (j * w + k * n + i) * 3;
                img[o..o + 3].copy_from_slice(&c);
            };
            px(0, shade(&without, i, j), &mut img);
            px(1, shade(&with, i, j), &mut img);
            let e = ero[j * m + i];
            let v = (e.abs() * 16.0).min(255.0) as u8;
            px(2, if e < 0.0 { [255 - v, 255 - v, 255] } else { [255, 255 - v, 255 - v] }, &mut img);
        }
    }
    std::fs::write(&out, png(w, n, &img)).expect("write the map");
    let most = ero.iter().fold(0f32, |a, &e| a.max(e.abs()));
    let on: Vec<f32> = ero.iter().copied().filter(|e| *e != 0.0).collect();
    let mean = on.iter().sum::<f32>() / on.len().max(1) as f32;
    let mean_abs = on.iter().map(|e| e.abs()).sum::<f32>() / on.len().max(1) as f32;
    println!(
        "{out}: {n} x {n} a panel; eroded {:.0}% of columns, mean {mean:+.2}, mean |e| {mean_abs:.2}, most {most:.1} blocks",
        on.len() as f32 * 100.0 / ero.len() as f32
    );
}

/// An RGB image as a PNG, uncompressed (stored deflate blocks).
fn png(w: usize, h: usize, rgb: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity((w * 3 + 1) * h);
    for row in rgb.chunks(w * 3) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut z = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (i, c) in chunks.iter().enumerate() {
        z.push((i + 1 == chunks.len()) as u8);
        z.extend_from_slice(&(c.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(c.len() as u16)).to_le_bytes());
        z.extend_from_slice(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &v in &raw {
        a = (a + v as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10];
    let mut chunk = |kind: &[u8], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc(&body).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}

fn crc(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}
