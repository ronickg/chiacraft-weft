//! Shallow relief for the base building tiles when a pack only supplies colour.
//! Work in texture space once, before the normal/roughness mip chains are built.
use super::{Grain, MatMaps};

#[derive(Clone, Copy)]
enum Surface {
    Boards,
    Bark,
    Masonry,
    Cobble,
    CutStone,
    Rock,
}

pub(super) fn wood_grain(name: &str) -> Option<Grain> {
    let tile = name.strip_prefix("base:block/")?.split('/').next()?;
    match tile {
        t if t.starts_with("planks_") => Some(Grain::U),
        t if t.starts_with("log_") && !t.ends_with("_top") => Some(Grain::V),
        _ => None,
    }
}

pub(super) fn from_color(name: &str, rgba: &[u8], size: u32) -> Option<MatMaps> {
    let tile = name.strip_prefix("base:block/")?.split('/').next()?;
    // CTM variants live under the tile's directory. Keep this to opaque,
    // low resolution building materials, where joints are drawn into the art.
    let grain = wood_grain(name);
    let surface = match tile {
        _ if grain == Some(Grain::U) => Surface::Boards,
        _ if grain == Some(Grain::V) => Surface::Bark,
        "cobblestone" | "mossy_cobblestone" => Surface::Cobble,
        "stonebrick"
        | "stone_bricks"
        | "cracked_stone_bricks"
        | "mossy_stone_bricks"
        | "bricks"
        | "deepslate_bricks"
        | "polished_blackstone_bricks" => Surface::Masonry,
        t if t.starts_with("stonebrick_") || t.starts_with("bricks_side_") => Surface::Masonry,
        "polished_blackstone"
        | "polished_limestone"
        | "polished_granite"
        | "polished_andesite"
        | "polished_diorite"
        | "polished_deepslate" => Surface::CutStone,
        "stone" | "blackstone" | "granite" | "andesite" | "diorite" => Surface::Rock,
        _ => return None,
    };
    if !(8..=64).contains(&size) || rgba.chunks_exact(4).any(|p| p[3] != 255) {
        return None;
    }

    // Relative contrast keeps a dark tile from becoming one large depression.
    // Use robust endpoints so a single stray pixel cannot flatten all the grain.
    let luma: Vec<u8> = rgba
        .chunks_exact(4)
        .map(|p| ((54 * p[0] as u32 + 183 * p[1] as u32 + 19 * p[2] as u32) >> 8) as u8)
        .collect();
    let mut sorted = luma.clone();
    sorted.sort_unstable();
    let trim = sorted.len() / 32;
    let low = sorted[trim] as f32;
    let span = sorted[sorted.len() - 1 - trim] as f32 - low;
    if span < 6.0 {
        return None;
    }
    // Depth in LabPBR height steps (one step is ~1 mm), dry smoothness
    // and pore volume. Solid rock needs grain alone, no parallax march.
    let (depth, smooth, pores) = match surface {
        Surface::Boards => (7.0, 40.0, 46.0),
        Surface::Bark => (11.0, 22.0, 51.0),
        Surface::Masonry => (22.0, 38.0, 29.0),
        Surface::Cobble => (34.0, 38.0, 29.0),
        Surface::CutStone => (9.0, 67.0, 12.0),
        Surface::Rock => (4.0, 27.0, 34.0),
    };
    let w = size as usize;
    let recess: Vec<f32> = luma
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let x = i % w;
            let y = i / w;
            // Follow the grain along boards and up trunks. Wrap at tile edges.
            let grain = match surface {
                Surface::Boards => (luma[y * w + (x + w - 1) % w] as f32 + luma[y * w + (x + 1) % w] as f32) * 0.5,
                Surface::Bark => (luma[((y + w - 1) % w) * w + x] as f32 + luma[((y + 1) % w) * w + x] as f32) * 0.5,
                _ => v as f32,
            };
            let dark = 1.0 - ((0.6 * v as f32 + 0.4 * grain - low) / span).clamp(0.0, 1.0);
            dark * (0.22 + 0.78 * dark)
        })
        .collect();

    // Keep the original fine grain in the finish. Displace broad features
    // and joints, so isolated pigment changes don't bend a plank.
    let neighbours = |i: usize| {
        let (x, y) = (i % w, i / w);
        [y * w + (x + w - 1) % w, y * w + (x + 1) % w, ((y + w - 1) % w) * w + x, ((y + 1) % w) * w + x]
    };
    let heights: Vec<f32> = recess
        .iter()
        .enumerate()
        .map(|(i, &dip)| {
            let [left, right, up, down] = neighbours(i).map(|j| recess[j]);
            let shape = match surface {
                Surface::Boards => {
                    let band = 0.5 * dip + 0.25 * (left + right);
                    band * band
                }
                Surface::Cobble => {
                    // Adjacent crosses share both centre samples. Blending in
                    // their midrange bounds a single step to 0.66 * 34 < 23,
                    // below POM_JUMP (24), even across the wrap seam.
                    let low = dip.min(left).min(right).min(up).min(down);
                    let high = dip.max(left).max(right).max(up).max(down);
                    0.66 * dip + 0.17 * (low + high)
                }
                _ => dip,
            };
            depth * shape
        })
        .collect();

    let mut normal = Vec::with_capacity(rgba.len());
    let mut spec = Vec::with_capacity(rgba.len());
    // Central differences of the same surface used for parallax. Limit
    // slopes at higher resolutions to keep highlights stable at a distance.
    let slope = size.min(24) as f32 / (2.0 * 4.0 * 255.0);
    let encode = |s: f32| ((1.0 + s * slope) * 127.5).round() as u8;
    for (i, &height) in heights.iter().enumerate() {
        let [left, right, up, down] = neighbours(i).map(|j| heights[j]);
        let ao = 255.0 - 3.6 * height;
        normal.extend_from_slice(&[encode(right - left), encode(down - up), ao.round() as u8, (255.0 - height).round() as u8]);
        // Dielectric F0. Stay below LabPBR's SSS range (blue > 64).
        let dip = recess[i];
        spec.extend_from_slice(&[(smooth * (1.0 - 0.65 * dip)) as u8, 10, (pores + 12.0 * dip) as u8, 255]);
    }
    Some(MatMaps { grain, spec, normal, lab: true, sss: None })
}
