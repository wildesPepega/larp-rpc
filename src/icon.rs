//! The tray and program icon, drawn in code: a retro sunset sun with a status dot.
//! Self-contained (no crate paths), because `build.rs` includes it to make the Windows `.ico`.

/// What the status dot shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Level {
    /// Waiting for larp.exe: grey.
    #[default]
    Waiting,
    /// Reading the game: green.
    Live,
    /// larp.exe runs but cannot be read: amber.
    Problem,
    /// No dot (the program icon, made by build.rs).
    #[allow(dead_code)]
    None,
}

/// `size` x `size` pixels, RGBA, straight alpha, rows top to bottom.
pub fn rgba(size: u32, level: Level) -> Vec<u8> {
    let s = size as f32;
    let mut out = vec![0u8; (size * size * 4) as usize];
    let (cx, cy, r) = (s * 0.5, s * 0.5, s * 0.47);
    let dot = match level {
        Level::Waiting => Some([128, 132, 142]),
        Level::Live => Some([35, 165, 90]),
        Level::Problem => Some([240, 178, 50]),
        Level::None => None,
    };
    let (dx, dy, dr) = (s * 0.76, s * 0.76, s * 0.20);
    let ring = dr + (s * 0.06).max(1.0);
    for y in 0..size {
        for x in 0..size {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            // the sun: a disc, yellow at the top to magenta at the bottom
            let mut a = cover(r - dist(px, py, cx, cy));
            let t = ((py - (cy - r)) / (2.0 * r)).clamp(0.0, 1.0);
            // in its lower part, horizontal gaps that grow downwards (only where they can be seen)
            if size >= 24 && t > 0.5 {
                let band = (t - 0.5) / 0.5 * 4.0;
                let gap = 0.15 + 0.1 * band.floor();
                if band.fract() < gap {
                    a = 0.0;
                }
            }
            let mut c = [
                lerp(255.0, 236.0, t),
                lerp(214.0, 54.0, t),
                lerp(90.0, 140.0, t),
                a,
            ];
            if let Some(dc) = dot {
                // a white ring, then the coloured dot, over the sun
                let d = dist(px, py, dx, dy);
                c = over([255.0, 255.0, 255.0, cover(ring - d)], c);
                c = over([dc[0] as f32, dc[1] as f32, dc[2] as f32, cover(dr - d)], c);
            }
            let i = ((y * size + x) * 4) as usize;
            for k in 0..3 {
                out[i + k] = c[k].round().clamp(0.0, 255.0) as u8;
            }
            out[i + 3] = (c[3] * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

fn dist(x: f32, y: f32, cx: f32, cy: f32) -> f32 {
    ((x - cx) * (x - cx) + (y - cy) * (y - cy)).sqrt()
}

/// Pixel coverage of an edge `d` pixels inside a shape.
fn cover(d: f32) -> f32 {
    (d + 0.5).clamp(0.0, 1.0)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// `top` over `bottom`; colours 0..255, alpha 0..1.
fn over(top: [f32; 4], bottom: [f32; 4]) -> [f32; 4] {
    let a = top[3] + bottom[3] * (1.0 - top[3]);
    if a <= 0.0 {
        return [0.0; 4];
    }
    let mix = |t: f32, b: f32| (t * top[3] + b * bottom[3] * (1.0 - top[3])) / a;
    [
        mix(top[0], bottom[0]),
        mix(top[1], bottom[1]),
        mix(top[2], bottom[2]),
        a,
    ]
}

/// A PNG (uncompressed deflate blocks: no compression library needed).
#[allow(dead_code)]
pub fn png(size: u32, level: Level) -> Vec<u8> {
    let px = rgba(size, level);
    let mut raw = Vec::with_capacity(px.len() + size as usize);
    for row in px.chunks_exact(size as usize * 4) {
        raw.push(0); // filter: none
        raw.extend_from_slice(row);
    }
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (i, b) in blocks.iter().enumerate() {
        z.push(u8::from(i + 1 == blocks.len()));
        z.extend_from_slice(&(b.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(b.len() as u16)).to_le_bytes());
        z.extend_from_slice(b);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + u32::from(x)) % 65_521;
        b = (b + a) % 65_521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());

    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    for (kind, data) in [(b"IHDR", ihdr), (b"IDAT", z), (b"IEND", Vec::new())] {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(&data);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &x in data {
        c ^= u32::from(x);
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
    }
    !c
}

/// A Windows `.ico` with uncompressed 32-bit images of the given sizes.
#[allow(dead_code)]
pub fn ico(sizes: &[u32], level: Level) -> Vec<u8> {
    let images: Vec<Vec<u8>> = sizes.iter().map(|&s| bmp_entry(s, level)).collect();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len();
    for (s, img) in sizes.iter().zip(&images) {
        let b = if *s >= 256 { 0 } else { *s as u8 };
        out.extend_from_slice(&[b, b, 0, 0, 1, 0, 32, 0]);
        out.extend_from_slice(&(img.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += img.len();
    }
    for img in images {
        out.extend_from_slice(&img);
    }
    out
}

fn bmp_entry(size: u32, level: Level) -> Vec<u8> {
    let px = rgba(size, level);
    let mut out = Vec::new();
    // BITMAPINFOHEADER; the height counts the colour image and the AND mask
    for v in [40u32, size, size * 2] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0; 24]);
    for y in (0..size).rev() {
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            out.extend_from_slice(&[px[i + 2], px[i + 1], px[i], px[i + 3]]);
        }
    }
    let row = size.div_ceil(32) * 4;
    out.extend(std::iter::repeat_n(0u8, (row * size) as usize));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_sun_and_dot() {
        let px = rgba(32, Level::Live);
        let at = |x: usize, y: usize| &px[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4];
        assert_eq!(at(0, 0)[3], 0); // corner: transparent
        assert_eq!(at(16, 6)[3], 255); // upper sun: opaque
        assert_eq!(at(24, 24), &[35, 165, 90, 255]); // dot centre
        assert_eq!(ico(&[16, 32], Level::None)[4], 2);
        let p = png(64, Level::None);
        assert_eq!(&p[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
    }
}
