//! The Kiwi icon, drawn procedurally (no image assets or decoders needed),
//! plus a tiny PNG encoder used by the bundle script (`--export-icon`).

/// RGBA pixels of the app icon: a rounded indigo square with a white wave.
pub fn app_icon(size: u32) -> Vec<u8> {
    let s = size as f32;
    let mut px = vec![0u8; (size * size * 4) as usize];
    let radius = s * 0.225;
    let margin = s * 0.08; // macOS icons leave a margin around the squircle
    let inner = s - 2.0 * margin;
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let a = rounded_rect_alpha(fx - margin, fy - margin, inner, inner, radius);
            if a <= 0.0 {
                continue;
            }
            // Vertical gradient.
            let t = ((fy - margin) / inner).clamp(0.0, 1.0);
            let top = [63.0, 63.0, 70.0]; // zinc-700
            let bottom = [9.0, 9.0, 11.0]; // zinc-950
            let mut c = [0.0f32; 3];
            for i in 0..3 {
                c[i] = top[i] + (bottom[i] - top[i]) * t;
            }
            // White wave: y = mid + amp * sin(...)
            let u = (fx - margin) / inner;
            let wave_y = margin + inner * (0.52 - 0.14 * (u * std::f32::consts::TAU * 0.85 - 0.6).sin());
            let thickness = inner * 0.075;
            let d = (fy - wave_y).abs();
            let in_band = u > 0.16 && u < 0.84;
            let w = if in_band { (1.0 - (d - thickness / 2.0).max(0.0) / 1.2).clamp(0.0, 1.0) } else { 0.0 };
            // Round caps.
            let cap = |cx: f32| {
                let cy = margin + inner * (0.52 - 0.14 * (cx * std::f32::consts::TAU * 0.85 - 0.6).sin());
                let dx = fx - (margin + inner * cx);
                let dy = fy - cy;
                (1.0 - ((dx * dx + dy * dy).sqrt() - thickness / 2.0).max(0.0) / 1.2).clamp(0.0, 1.0)
            };
            let w = w.max(cap(0.16)).max(cap(0.84));
            for i in 0..3 {
                c[i] = c[i] * (1.0 - w) + 255.0 * w;
            }
            let o = ((y * size + x) * 4) as usize;
            px[o] = c[0] as u8;
            px[o + 1] = c[1] as u8;
            px[o + 2] = c[2] as u8;
            px[o + 3] = (a * 255.0) as u8;
        }
    }
    px
}

/// Monochrome template icon for the macOS menu bar (black on transparent).
pub fn tray_icon(size: u32) -> Vec<u8> {
    let s = size as f32;
    let mut px = vec![0u8; (size * size * 4) as usize];
    let thickness = s * 0.13;
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let u = fx / s;
            let wave_y = s * (0.5 - 0.22 * (u * std::f32::consts::TAU * 0.85 - 0.6).sin());
            let d = (fy - wave_y).abs();
            let mut a = if (0.1..0.9).contains(&u) { (1.0 - (d - thickness / 2.0).max(0.0)).clamp(0.0, 1.0) } else { 0.0 };
            for cx in [0.1f32, 0.9] {
                let cy = s * (0.5 - 0.22 * (cx * std::f32::consts::TAU * 0.85 - 0.6).sin());
                let (dx, dy) = (fx - s * cx, fy - cy);
                a = a.max((1.0 - ((dx * dx + dy * dy).sqrt() - thickness / 2.0).max(0.0)).clamp(0.0, 1.0));
            }
            let o = ((y * size + x) * 4) as usize;
            px[o + 3] = (a * 255.0) as u8;
        }
    }
    px
}

fn rounded_rect_alpha(x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    if x < 0.0 || y < 0.0 || x > w || y > h {
        return 0.0;
    }
    let cx = x.clamp(r, w - r);
    let cy = y.clamp(r, h - r);
    let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
    (r - d + 0.5).clamp(0.0, 1.0)
}

// ---- minimal PNG encoder (stored deflate blocks) ----------------------------

fn crc32(data: &[u8]) -> u32 {
    let mut c: u32 = 0xffff_ffff;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &d in data {
        a = (a + d as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let mut body = kind.to_vec();
    body.extend_from_slice(data);
    out.extend_from_slice(&body);
    out.extend_from_slice(&crc32(&body).to_be_bytes());
}

/// Encode RGBA8 pixels as a PNG.
pub fn encode_png(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    let mut raw = Vec::with_capacity((width * height * 4 + height) as usize);
    for row in rgba.chunks((width * 4) as usize) {
        raw.push(0); // filter: none
        raw.extend_from_slice(row);
    }
    let mut z = vec![0x78, 0x01];
    let mut blocks = raw.chunks(65535).peekable();
    while let Some(b) = blocks.next() {
        z.push(if blocks.peek().is_none() { 1 } else { 0 });
        z.extend_from_slice(&(b.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(b.len() as u16)).to_le_bytes());
        z.extend_from_slice(b);
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut ihdr = vec![];
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_has_signature_and_icon_is_opaque_in_the_middle() {
        let px = app_icon(64);
        let mid = ((32 * 64 + 10) * 4) as usize;
        assert_eq!(px[mid + 3], 255);
        let png = encode_png(&px, 64, 64);
        assert_eq!(&png[1..4], b"PNG");
        assert_eq!(crc32(b"IEND"), 0xae42_6082);
    }
}
