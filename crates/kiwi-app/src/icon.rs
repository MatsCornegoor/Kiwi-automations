//! The Kiwi icon: a "k" of three even, round-ended strokes (a long one rising
//! to the top right, two short ones curving out of it), drawn procedurally from signed distance functions (no image assets or decoders
//! needed), plus a tiny PNG encoder used by the bundle script
//! (`--export-icon`).

type V = (f32, f32);

fn len(x: f32, y: f32) -> f32 {
    (x * x + y * y).sqrt()
}

/// Distance to a round-ended stroke from `a` to `b`, `r` thick.
fn stroke(p: V, a: V, b: V, r: f32) -> f32 {
    let (pa, ba) = ((p.0 - a.0, p.1 - a.1), (b.0 - a.0, b.1 - a.1));
    let h = ((pa.0 * ba.0 + pa.1 * ba.1) / (ba.0 * ba.0 + ba.1 * ba.1)).clamp(0.0, 1.0);
    len(pa.0 - ba.0 * h, pa.1 - ba.1 * h) - r
}

/// Smooth minimum: a union whose joins are filleted over about `k`.
fn smin(a: f32, b: f32, k: f32) -> f32 {
    let h = (0.5 + 0.5 * (b - a) / k).clamp(0.0, 1.0);
    b + (a - b) * h - k * h * (1.0 - h)
}

/// The long stroke, from bottom left to top right.
const STEM: (V, V) = ((0.22, 0.84), (RIGHT, 0.14));

/// Where the two short strokes leave the long one (on its centre line).
const JOIN: V = (0.444, 0.56);

/// The vertical line all three strokes end on, at the right.
const RIGHT: f32 = 0.78;

/// Half the width of every stroke.
const WEIGHT: f32 = 0.042;

/// How much of the unit square the mark spans, around the centre.
const SCALE: f32 = 0.8;

/// Distance to the mark in unit coordinates (y down), negative inside.
fn mark(p: V) -> f32 {
    let p = (0.5 + (p.0 - 0.5) / SCALE, 0.5 + (p.1 - 0.5) / SCALE);
    let stem = stroke(p, STEM.0, STEM.1, WEIGHT);
    let arm = stroke(p, JOIN, (RIGHT, 0.535), WEIGHT);
    let leg = stroke(p, JOIN, (RIGHT, 0.84), WEIGHT);
    // Curve the short strokes into the long one and into each other...
    let joined = smin(smin(stem, arm, 0.06), leg, 0.06);
    // ...but only on their side of its centre line, so its other edge stays
    // straight.
    let ((ax, ay), (bx, by)) = STEM;
    let (dx, dy) = (bx - ax, by - ay);
    let far_side = -(dx * (p.1 - ay) - dy * (p.0 - ax)) / len(dx, dy);
    stem.min(joined.max(far_side)) * SCALE
}

/// Coverage (0..1) of the mark at pixel (x, y) of a `size` square. The
/// unit square is scaled by `1 - 2 * pad` around the centre (negative `pad`
/// zooms in).
fn coverage(x: u32, y: u32, size: u32, pad: f32) -> f32 {
    let s = size as f32;
    let inner = s * (1.0 - 2.0 * pad);
    let u = ((x as f32 + 0.5) - s * pad) / inner;
    let v = ((y as f32 + 0.5) - s * pad) / inner;
    (0.5 - mark((u, v)) * inner).clamp(0.0, 1.0)
}

/// Olive green behind the mark.
const BACKGROUND: [f32; 3] = [84.0, 107.0, 46.0];
/// Pale lime for the mark.
const INK: [f32; 3] = [228.0, 242.0, 170.0];

/// RGBA pixels of the app icon: a rounded olive square with a lime mark.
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
            let w = coverage(x, y, size, 0.0);
            let c: [f32; 3] = std::array::from_fn(|i| BACKGROUND[i] * (1.0 - w) + INK[i] * w);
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
    mask(size, [0, 0, 0])
}

/// White mark on transparent, for tinting in the UI (the sidebar logo).
pub fn logo(size: u32) -> Vec<u8> {
    mask(size, [255, 255, 255])
}

/// The mark alone, zoomed to the part inside the app icon's square.
fn mask(size: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut px = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let o = ((y * size + x) * 4) as usize;
            px[o..o + 3].copy_from_slice(&rgb);
            px[o + 3] = (coverage(x, y, size, -0.05) * 255.0) as u8;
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
        // The mark is lime where the strokes meet, the corner is clear.
        let join = ((35 * 64 + 29) * 4) as usize;
        assert_eq!(px[join + 1], INK[1] as u8);
        assert_eq!(px[3], 0);
        // The menu bar icon is opaque on the upper arm and clear beside it.
        let tray = tray_icon(64);
        assert!(tray[((35 * 64 + 39) * 4 + 3) as usize] > 200);
        assert_eq!(tray[((20 * 64 + 4) * 4 + 3) as usize], 0);
        let png = encode_png(&px, 64, 64);
        assert_eq!(&png[1..4], b"PNG");
        assert_eq!(crc32(b"IEND"), 0xae42_6082);
    }
}
