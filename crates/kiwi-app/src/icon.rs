//! The Kiwi icon, a kiwi bird drawn procedurally from signed distance
//! functions (no image assets or decoders needed), plus a tiny PNG encoder
//! used by the bundle script (`--export-icon`).

type V = (f32, f32);

fn len(x: f32, y: f32) -> f32 {
    (x * x + y * y).sqrt()
}

/// Approximate distance to an ellipse (good enough for anti-aliasing).
fn ellipse(p: V, c: V, r: V) -> f32 {
    let (x, y) = ((p.0 - c.0) / r.0, (p.1 - c.1) / r.1);
    (len(x, y) - 1.0) * r.0.min(r.1)
}

fn circle(p: V, c: V, r: f32) -> f32 {
    len(p.0 - c.0, p.1 - c.1) - r
}

/// Segment from `a` to `b` whose radius tapers from `ra` to `rb`.
fn capsule(p: V, a: V, b: V, ra: f32, rb: f32) -> f32 {
    let (pa, ba) = ((p.0 - a.0, p.1 - a.1), (b.0 - a.0, b.1 - a.1));
    let h = ((pa.0 * ba.0 + pa.1 * ba.1) / (ba.0 * ba.0 + ba.1 * ba.1)).clamp(0.0, 1.0);
    len(pa.0 - ba.0 * h, pa.1 - ba.1 * h) - (ra + (rb - ra) * h)
}

fn smin(a: f32, b: f32, k: f32) -> f32 {
    let h = (0.5 + 0.5 * (b - a) / k).clamp(0.0, 1.0);
    b + (a - b) * h - k * h * (1.0 - h)
}

/// Distance to the kiwi silhouette in unit coordinates (y down, the bird
/// fills roughly 0.1..0.9). Negative inside. The eye is a hole.
fn kiwi(p: V) -> f32 {
    // Round, pear-shaped body, highest at the back.
    let body = ellipse(p, (0.44, 0.52), (0.30, 0.235));
    let back = ellipse(p, (0.36, 0.47), (0.20, 0.17));
    let head = circle(p, (0.70, 0.39), 0.105);
    let mut d = smin(smin(body, back, 0.06), head, 0.09);
    // Long beak, curving down to the ground.
    let beak = capsule(p, (0.77, 0.42), (0.85, 0.55), 0.03, 0.022).min(capsule(p, (0.85, 0.55), (0.905, 0.73), 0.022, 0.012));
    d = smin(d, beak, 0.015);
    // Legs and feet.
    for (x, foot) in [(0.40f32, 0.075f32), (0.52, 0.075)] {
        let leg = capsule(p, (x, 0.70), (x - 0.012, 0.85), 0.03, 0.025);
        let toe = capsule(p, (x - 0.025, 0.855), (x - 0.01 + foot, 0.86), 0.021, 0.018);
        d = d.min(leg).min(toe);
    }
    let eye = circle(p, (0.725, 0.37), 0.02);
    d.max(-eye)
}

/// Coverage (0..1) of the kiwi at pixel (x, y) of a `size` square, with the
/// bird scaled into the square minus `pad` (fraction) on every side.
fn kiwi_coverage(x: u32, y: u32, size: u32, pad: f32) -> f32 {
    let s = size as f32;
    let inner = s * (1.0 - 2.0 * pad);
    // The bird spans about 0.14..0.92 × 0.23..0.88; centre it.
    let u = ((x as f32 + 0.5) - s * pad) / inner + 0.03;
    let v = ((y as f32 + 0.5) - s * pad) / inner + 0.055;
    (0.5 - kiwi((u, v)) * inner).clamp(0.0, 1.0)
}

/// RGBA pixels of the app icon: a rounded zinc square with a white kiwi.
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
            let w = kiwi_coverage(x, y, size, 0.15);
            for i in 0..3 {
                c[i] = c[i] * (1.0 - w) + 250.0 * w;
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
    mask(size, 0.02, [0, 0, 0])
}

/// White kiwi on transparent, for tinting in the UI (the sidebar logo).
pub fn logo(size: u32) -> Vec<u8> {
    mask(size, 0.0, [255, 255, 255])
}

fn mask(size: u32, pad: f32, rgb: [u8; 3]) -> Vec<u8> {
    let mut px = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let o = ((y * size + x) * 4) as usize;
            px[o..o + 3].copy_from_slice(&rgb);
            px[o + 3] = (kiwi_coverage(x, y, size, pad) * 255.0) as u8;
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
        // The bird is white in the middle of the body, the corner is clear.
        let body = ((33 * 64 + 28) * 4) as usize;
        assert!(px[body] > 240, "{}", px[body]);
        assert_eq!(px[3], 0);
        let png = encode_png(&px, 64, 64);
        assert_eq!(&png[1..4], b"PNG");
        assert_eq!(crc32(b"IEND"), 0xae42_6082);
    }
}
