//! The Clipee mark (cursive "cl" on an indigo rounded square), rasterised at any size.
//! Geometry is copied from `assets/icon.svg` (512×512 design space) so the tray icon
//! matches the brand file exactly.

/// Brand indigo `#4f46e5`.
pub const BRAND: (u8, u8, u8) = (0x4F, 0x46, 0xE5);

const DESIGN: f32 = 512.0;
const CORNER_RADIUS: f32 = 112.0;
/// `<g transform="translate(0 26)">` in the SVG.
const OFFSET_Y: f32 = 26.0;
const STROKE_WIDTH: f32 = 26.0;

/// The main stroke: `M205 205` followed by these cubic Béziers (control, control, end).
const START: (f32, f32) = (205.0, 205.0);
const CUBICS: [[f32; 6]; 7] = [
    [168.0, 196.0, 124.0, 240.0, 114.0, 294.0],
    [106.0, 338.0, 118.0, 366.0, 148.0, 366.0],
    [188.0, 366.0, 232.0, 318.0, 266.0, 272.0],
    [306.0, 218.0, 344.0, 156.0, 362.0, 102.0],
    [376.0, 58.0, 316.0, 50.0, 302.0, 116.0],
    [290.0, 182.0, 278.0, 262.0, 286.0, 314.0],
    [291.0, 348.0, 322.0, 354.0, 346.0, 338.0],
];

/// The tapered exit stroke (filled polygon) and its round tip.
const TAPER: [(f32, f32); 34] = [
    (353.6, 348.6),
    (357.4, 345.8),
    (361.2, 342.8),
    (364.9, 339.6),
    (368.5, 336.4),
    (371.9, 333.0),
    (375.3, 329.6),
    (378.6, 326.2),
    (381.8, 322.7),
    (384.9, 319.2),
    (387.9, 315.8),
    (390.9, 312.3),
    (393.8, 308.9),
    (396.6, 305.6),
    (399.4, 302.3),
    (402.1, 299.1),
    (404.8, 296.0),
    (391.2, 284.0),
    (388.5, 286.9),
    (385.7, 289.9),
    (382.8, 292.7),
    (379.8, 295.6),
    (376.7, 298.5),
    (373.4, 301.3),
    (370.1, 304.0),
    (366.7, 306.8),
    (363.3, 309.5),
    (359.8, 312.1),
    (356.3, 314.7),
    (352.7, 317.3),
    (349.2, 319.9),
    (345.6, 322.4),
    (342.1, 324.9),
    (338.4, 327.4),
];
const TIP: (f32, f32, f32) = (398.0, 290.0, 9.1);

/// The main stroke flattened into a polyline.
fn polyline() -> Vec<(f32, f32)> {
    const STEPS: usize = 24;
    let mut pts = vec![START];
    let mut p0 = START;
    for c in CUBICS {
        let (p1, p2, p3) = ((c[0], c[1]), (c[2], c[3]), (c[4], c[5]));
        for i in 1..=STEPS {
            let t = i as f32 / STEPS as f32;
            let u = 1.0 - t;
            let (a, b, cc, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            pts.push((
                a * p0.0 + b * p1.0 + cc * p2.0 + d * p3.0,
                a * p0.1 + b * p1.1 + cc * p2.1 + d * p3.1,
            ));
        }
        p0 = p3;
    }
    pts
}

fn dist_to_segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0)
    };
    let (cx, cy) = (a.0 + t * dx - p.0, a.1 + t * dy - p.1);
    (cx * cx + cy * cy).sqrt()
}

fn in_polygon(p: (f32, f32), poly: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a.1 > p.1) != (b.1 > p.1) && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0 {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn in_tile(x: f32, y: f32) -> bool {
    if !(0.0..=DESIGN).contains(&x) || !(0.0..=DESIGN).contains(&y) {
        return false;
    }
    let r = CORNER_RADIUS;
    let cx = x.clamp(r, DESIGN - r);
    let cy = y.clamp(r, DESIGN - r);
    (x - cx).powi(2) + (y - cy).powi(2) <= r * r
}

fn in_mark(line: &[(f32, f32)], x: f32, y: f32) -> bool {
    let p = (x, y - OFFSET_Y);
    if (p.0 - TIP.0).powi(2) + (p.1 - TIP.1).powi(2) <= TIP.2 * TIP.2 {
        return true;
    }
    if in_polygon(p, &TAPER) {
        return true;
    }
    line.windows(2)
        .any(|w| dist_to_segment(p, w[0], w[1]) <= STROKE_WIDTH / 2.0)
}

/// Render the icon as `size × size` straight-alpha ARGB pixels (`0xAARRGGBB`), top row
/// first, with 4×4 supersampling for smooth edges.
pub fn render(size: u32) -> Vec<u32> {
    const SS: u32 = 4;
    let line = polyline();
    let scale = DESIGN / size as f32;
    let mut out = vec![0u32; (size * size) as usize];
    for py in 0..size {
        for px in 0..size {
            let (mut tile, mut mark) = (0u32, 0u32);
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = (px as f32 + (sx as f32 + 0.5) / SS as f32) * scale;
                    let y = (py as f32 + (sy as f32 + 0.5) / SS as f32) * scale;
                    if in_tile(x, y) {
                        tile += 1;
                        if in_mark(&line, x, y) {
                            mark += 1;
                        }
                    }
                }
            }
            if tile == 0 {
                continue;
            }
            let white = mark as f32 / tile as f32;
            let mix = |c: u8| (c as f32 * (1.0 - white) + 255.0 * white).round() as u32;
            let alpha = (tile as f32 / (SS * SS) as f32 * 255.0).round() as u32;
            out[(py * size + px) as usize] =
                (alpha << 24) | (mix(BRAND.0) << 16) | (mix(BRAND.1) << 8) | mix(BRAND.2);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(img: &[u32], size: u32, x: u32, y: u32) -> u32 {
        img[(y * size + x) as usize]
    }

    const INDIGO: u32 = 0xFF4F46E5;
    const WHITE: u32 = 0xFFFFFFFF;

    #[test]
    fn corners_are_transparent_and_background_is_brand() {
        let img = render(64);
        assert_eq!(px(&img, 64, 0, 0), 0);
        assert_eq!(px(&img, 64, 63, 63), 0);
        assert_eq!(px(&img, 64, 32, 4), INDIGO);
        assert_eq!(px(&img, 64, 4, 32), INDIGO);
    }

    #[test]
    fn mark_covers_what_the_svg_draws() {
        let line = polyline();
        // Bottom of the c bowl: (148, 366) + offset 26.
        assert!(in_mark(&line, 148.0, 392.0));
        // On the l downstroke near (286, 314).
        assert!(in_mark(&line, 286.0, 340.0));
        // Inside the tapered exit stroke and its round tip.
        assert!(in_mark(&line, 375.0, 340.0));
        assert!(in_mark(&line, 398.0, 316.0));
        // Inside the open c, and the corners, away from any stroke.
        assert!(!in_mark(&line, 190.0, 300.0));
        assert!(!in_mark(&line, 40.0, 40.0));
        assert!(in_tile(256.0, 256.0) && !in_tile(2.0, 2.0));
    }

    #[test]
    fn small_sizes_render_with_some_white() {
        for size in [16, 20, 24, 32, 48] {
            let img = render(size);
            assert_eq!(img.len(), (size * size) as usize);
            let bright = img.iter().filter(|&&p| (p >> 16) & 0xFF > 0xC0).count();
            assert!(bright >= (size as usize), "size {size}: {bright}");
        }
    }

    /// Write the icon to a BMP for eyeballing: `CLIPEE_ICON_DUMP=out.bmp cargo test -- --ignored`
    #[test]
    #[ignore]
    fn dump_bmp() {
        let Some(path) = std::env::var_os("CLIPEE_ICON_DUMP") else {
            return;
        };
        let size = 256u32;
        let img = render(size);
        let mut bmp = Vec::new();
        let data_len = size * size * 4;
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&(54 + data_len).to_le_bytes());
        bmp.extend_from_slice(&[0; 4]);
        bmp.extend_from_slice(&54u32.to_le_bytes());
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&(size as i32).to_le_bytes());
        bmp.extend_from_slice(&(-(size as i32)).to_le_bytes());
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&32u16.to_le_bytes());
        bmp.extend_from_slice(&[0; 24]);
        for p in img {
            // Composite on white so transparency is visible in any viewer.
            let a = (p >> 24) as f32 / 255.0;
            for shift in [0, 8, 16] {
                let c = ((p >> shift) & 0xFF) as f32;
                bmp.push((c * a + 255.0 * (1.0 - a)).round() as u8);
            }
            bmp.push(255);
        }
        std::fs::write(path, bmp).unwrap();
    }
}
