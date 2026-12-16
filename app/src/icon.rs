//! The app icon, drawn in code: a rounded tile with a teal-to-blue gradient,
//! a prompt chevron and a cursor bar. Used for the window, the installed
//! shortcuts (.ico) and the uninstall entry.

/// Renders the icon as RGBA pixels.
pub fn render(size: u32) -> Vec<u8> {
    let s = size as f32;
    let mut px = vec![0u8; (size * size * 4) as usize];
    let radius = s * 0.22;
    let aa = 1.0f32.max(s / 256.0);
    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            // rounded-rectangle coverage
            let d = rounded_rect_sd(fx, fy, s * 0.04, s * 0.04, s * 0.96, s * 0.96, radius);
            let cover = smooth(aa - d, aa);
            if cover <= 0.0 {
                continue;
            }
            // diagonal gradient
            let t = ((fx + fy) / (2.0 * s)).clamp(0.0, 1.0);
            let top = [0x22 as f32, 0xc1 as f32, 0xc3 as f32];
            let bottom = [0x2f as f32, 0x5b as f32, 0xea as f32];
            let mut c = [
                top[0] + (bottom[0] - top[0]) * t,
                top[1] + (bottom[1] - top[1]) * t,
                top[2] + (bottom[2] - top[2]) * t,
            ];
            // chevron ">" and cursor bar "_"
            let w = s * 0.085;
            let d1 = seg_dist(fx, fy, s * 0.28, s * 0.32, s * 0.47, s * 0.50) - w * 0.5;
            let d2 = seg_dist(fx, fy, s * 0.47, s * 0.50, s * 0.28, s * 0.68) - w * 0.5;
            let d3 = seg_dist(fx, fy, s * 0.55, s * 0.68, s * 0.74, s * 0.68) - w * 0.5;
            let glyph = smooth(aa - d1.min(d2).min(d3), aa);
            for ch in &mut c {
                *ch += (255.0 - *ch) * glyph;
            }
            let i = ((y * size + x) * 4) as usize;
            px[i] = c[0] as u8;
            px[i + 1] = c[1] as u8;
            px[i + 2] = c[2] as u8;
            px[i + 3] = (cover * 255.0) as u8;
        }
    }
    px
}

fn smooth(v: f32, width: f32) -> f32 {
    (v / (2.0 * width)).clamp(0.0, 1.0)
}

fn rounded_rect_sd(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> f32 {
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    let hx = (x1 - x0) * 0.5 - r;
    let hy = (y1 - y0) * 0.5 - r;
    let qx = (x - cx).abs() - hx;
    let qy = (y - cy).abs() - hy;
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

fn seg_dist(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (vx, vy) = (bx - ax, by - ay);
    let (wx, wy) = (px - ax, py - ay);
    let t = ((wx * vx + wy * vy) / (vx * vx + vy * vy)).clamp(0.0, 1.0);
    let (dx, dy) = (wx - vx * t, wy - vy * t);
    (dx * dx + dy * dy).sqrt()
}

pub fn icon_data() -> egui::IconData {
    let size = 128;
    egui::IconData {
        rgba: render(size),
        width: size,
        height: size,
    }
}

/// A Windows .ico file with several sizes.
pub fn ico_bytes() -> Vec<u8> {
    use image::codecs::ico::{IcoEncoder, IcoFrame};
    let mut frames = Vec::new();
    for size in [16u32, 24, 32, 48, 64, 128, 256] {
        let rgba = render(size);
        if let Ok(f) = IcoFrame::as_png(&rgba, size, size, image::ExtendedColorType::Rgba8) {
            frames.push(f);
        }
    }
    let mut out = Vec::new();
    let _ = IcoEncoder::new(&mut out).encode_images(&frames);
    out
}

/// A square .png of the icon (for Linux desktop entries).
pub fn png_bytes(size: u32) -> Vec<u8> {
    use image::ImageEncoder;
    let mut out = Vec::new();
    let _ = image::codecs::png::PngEncoder::new(&mut out).write_image(&render(size), size, size, image::ExtendedColorType::Rgba8);
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn renders() {
        let px = super::render(32);
        assert_eq!(px.len(), 32 * 32 * 4);
        // centre is opaque, corner transparent
        let c = ((16 * 32 + 16) * 4 + 3) as usize;
        assert_eq!(px[c], 255);
        assert_eq!(px[3], 0);
        assert!(!super::ico_bytes().is_empty());
        assert!(super::png_bytes(64).starts_with(b"\x89PNG"));
    }
}
