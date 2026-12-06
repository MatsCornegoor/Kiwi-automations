//! The Kiwi icon: the logo in `assets/logo.svg` (one straight-edged path),
//! drawn from its signed distance (no image decoders needed), plus a tiny
//! PNG encoder used by the bundle script (`--export-icon`).

use std::sync::OnceLock;

type V = (f32, f32);

/// How much of the unit square the logo's height fills.
const LOGO_HEIGHT: f32 = 0.64;

/// The logo's outline in unit coordinates (y down), centred.
fn outline() -> &'static [V] {
    static PTS: OnceLock<Vec<V>> = OnceLock::new();
    PTS.get_or_init(|| {
        let svg = include_str!("../assets/logo.svg");
        let d = svg.split(" d=\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or("");
        let nums: Vec<f32> = d.split(|c: char| c.is_ascii_alphabetic() || c == ' ' || c == ',').filter_map(|t| t.parse().ok()).collect();
        let pts: Vec<V> = nums.chunks_exact(2).map(|c| (c[0], c[1])).collect();
        let (mut lo, mut hi) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
        for &(x, y) in &pts {
            lo = (lo.0.min(x), lo.1.min(y));
            hi = (hi.0.max(x), hi.1.max(y));
        }
        let k = LOGO_HEIGHT / (hi.1 - lo.1);
        let c = ((lo.0 + hi.0) / 2.0, (lo.1 + hi.1) / 2.0);
        pts.iter().map(|&(x, y)| (0.5 + (x - c.0) * k, 0.5 + (y - c.1) * k)).collect()
    })
}

/// Distance to the logo in unit coordinates; negative inside.
fn footprint(p: V) -> f32 {
    let pts = outline();
    let mut best = f32::MAX;
    let mut inside = false;
    for i in 0..pts.len() {
        let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
        let (pa, ba) = ((p.0 - a.0, p.1 - a.1), (b.0 - a.0, b.1 - a.1));
        let h = ((pa.0 * ba.0 + pa.1 * ba.1) / (ba.0 * ba.0 + ba.1 * ba.1).max(1e-12)).clamp(0.0, 1.0);
        best = best.min((pa.0 - ba.0 * h).powi(2) + (pa.1 - ba.1 * h).powi(2));
        if (a.1 > p.1) != (b.1 > p.1) && p.0 < a.0 + (p.1 - a.1) / (b.1 - a.1) * (b.0 - a.0) {
            inside = !inside;
        }
    }
    if inside {
        -best.sqrt()
    } else {
        best.sqrt()
    }
}

/// Coverage (0..1) of the logo at pixel (x, y) of a `size` square. The
/// unit square is scaled by `1 - 2 * pad` around the centre (negative `pad`
/// zooms in).
fn coverage(x: u32, y: u32, size: u32, pad: f32) -> f32 {
    let s = size as f32;
    let inner = s * (1.0 - 2.0 * pad);
    let u = ((x as f32 + 0.5) - s * pad) / inner;
    let v = ((y as f32 + 0.5) - s * pad) / inner;
    (0.5 - footprint((u, v)) * inner).clamp(0.0, 1.0)
}

/// RGBA pixels of the app icon: a rounded zinc square with the white logo.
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
            let w = coverage(x, y, size, 0.0);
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
    mask(size, [0, 0, 0])
}

/// White logo on transparent, for tinting in the UI (the sidebar logo).
pub fn logo(size: u32) -> Vec<u8> {
    mask(size, [255, 255, 255])
}

/// The logo alone, zoomed to the part inside the app icon's square.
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
        // A pixel well inside the logo is white, the corner is clear.
        let d = |(x, y): (u32, u32)| footprint(((x as f32 + 0.5) / 64.0, (y as f32 + 0.5) / 64.0));
        let (x, y) = (0..64u32 * 64).map(|i| (i % 64, i / 64)).min_by(|a, b| d(*a).total_cmp(&d(*b))).unwrap();
        assert!(d((x, y)) < 0.0 && footprint((0.02, 0.02)) > 0.0);
        let inside = ((y * 64 + x) * 4) as usize;
        assert!(px[inside] > 240, "{}", px[inside]);
        assert_eq!(px[3], 0);
        // The menu bar icon is opaque on the logo and clear at its edge.
        let tray = tray_icon(64);
        assert!(tray.chunks_exact(4).any(|p| p[3] > 250));
        assert_eq!(tray[((32 * 64 + 1) * 4 + 3) as usize], 0);
        let png = encode_png(&px, 64, 64);
        assert_eq!(&png[1..4], b"PNG");
        assert_eq!(crc32(b"IEND"), 0xae42_6082);
    }
}
