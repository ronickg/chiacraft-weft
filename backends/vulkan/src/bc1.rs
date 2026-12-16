//! Opt-in, opaque sRGB albedo only. Each BC1 block holds two RGB565
//! endpoints and sixteen indices. Reject high-error blocks and fall back
//! to uncompressed storage for the whole texture, including every mip.
fn pack([r, g, b]: [i32; 3]) -> u16 {
    (((r * 31 + 127) / 255) << 11 | ((g * 63 + 127) / 255) << 5 | (b * 31 + 127) / 255) as u16
}

fn unpack(v: u16) -> [i32; 3] {
    let v = i32::from(v);
    let [r, g, b] = [v >> 11, (v >> 5) & 63, v & 31];
    [r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2]
}

fn error(a: [i32; 3], b: [i32; 3]) -> i32 {
    (a[0] - b[0]).pow(2) + (a[1] - b[1]).pow(2) + (a[2] - b[2]).pow(2)
}

fn encode(block: &[[i32; 3]; 16], out: &mut Vec<u8>) -> Option<()> {
    let far = |p| *block.iter().max_by_key(|&&c| error(p, c)).unwrap();
    let first = far(block[0]);
    let (a, b) = (pack(first), pack(far(first)));
    let (hi, lo) = (a.max(b), a.min(b));
    let (x, y) = (unpack(hi), unpack(lo));
    let mix = |k| std::array::from_fn(|i| (x[i] * k + y[i] * (3 - k)) / 3);
    let colors = [x, y, mix(2), mix(1)];
    let mut bits = 0u32;
    let mut total = 0;
    for (i, &p) in block.iter().enumerate() {
        // Equal endpoints always choose zero, avoiding three-color mode's last index.
        let (distance, index) = colors
            .iter()
            .enumerate()
            .map(|(j, &c)| (error(c, p), j))
            .min()?;
        if distance > 32 * 32 {
            return None;
        }
        bits |= (index as u32) << (2 * i);
        total += distance;
    }
    if total > 16 * 16 * 16 {
        return None;
    }
    out.extend(hi.to_le_bytes());
    out.extend(lo.to_le_bytes());
    out.extend(bits.to_le_bytes());
    Some(())
}

pub(super) fn chain(size: u32, levels: &[Vec<u8>]) -> Option<Vec<Vec<u8>>> {
    if !(16..=512).contains(&size) || levels.is_empty() || levels.len() > size.ilog2() as usize + 1 {
        return None;
    }
    let mut result = Vec::with_capacity(levels.len());
    for (level, data) in levels.iter().enumerate() {
        let edge = (size >> level) as usize;
        if data.len() != edge * edge * 4 {
            return None;
        }
        let mut bytes = Vec::with_capacity(edge.div_ceil(4).pow(2) * 8);
        for y in (0..edge).step_by(4) {
            for x in (0..edge).step_by(4) {
                let mut block = [[0; 3]; 16];
                for (i, p) in block.iter_mut().enumerate() {
                    let row = (y + i / 4).min(edge - 1);
                    let col = (x + i % 4).min(edge - 1);
                    let start = 4 * (row * edge + col);
                    if data[start + 3] != 255 {
                        return None;
                    }
                    *p = std::array::from_fn(|c| i32::from(data[start + c]));
                }
                encode(&block, &mut bytes)?;
            }
        }
        result.push(bytes);
    }
    Some(result)
}
