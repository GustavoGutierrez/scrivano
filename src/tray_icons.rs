//! RGBA tray icons: the Scrivano logo plus a status badge whose *shape* identifies the
//! state (dot, two bars, arrow onto a tray, triangle), so it reads without colour at
//! 16–24 px. Pure (no tray dependency) and unit-tested.

use crate::tray_model::TrayBadge;

/// Side of the generated icons in pixels (hosts scale it to 16–24 px).
pub const TRAY_ICON_SIZE: u32 = 32;

const LOGO_PNG: &[u8] = include_bytes!("../assets/favicons/favicon-48x48.png");

// Badge colours, chosen to stay readable on light and dark panels (each badge has a
// light outline). They mirror the app palette: destructive, warning, info.
const RED: [u8; 4] = [0xD9, 0x2D, 0x3A, 0xFF];
const AMBER: [u8; 4] = [0xF5, 0xB8, 0x3D, 0xFF];
const BLUE: [u8; 4] = [0x11, 0x68, 0x9B, 0xFF];
const INK: [u8; 4] = [0x10, 0x14, 0x17, 0xFF];
const OUTLINE: [u8; 4] = [0xFF, 0xFF, 0xFF, 0xFF];

/// Supersampling per axis used to anti-alias the badge shapes.
const SAMPLES: u32 = 4;

/// Icon for `badge`: `size`×`size` RGBA bytes.
pub fn render(badge: TrayBadge, size: u32) -> Result<Vec<u8>, String> {
    let logo = image::load_from_memory(LOGO_PNG)
        .map_err(|e| format!("logo: {e}"))?
        .resize_exact(size, size, image::imageops::FilterType::Lanczos3)
        .to_rgba8();
    let mut pixels = logo.into_raw();
    if badge == TrayBadge::None {
        return Ok(pixels);
    }
    let s = size as f32;
    for py in 0..size {
        for px in 0..size {
            let mut acc = [0.0f32; 4];
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    // Badge space: 0..1 over the badge square (bottom-right 62 %).
                    let x = (px as f32 + (sx as f32 + 0.5) / SAMPLES as f32) / s;
                    let y = (py as f32 + (sy as f32 + 0.5) / SAMPLES as f32) / s;
                    let bx = (x - 0.38) / 0.62;
                    let by = (y - 0.38) / 0.62;
                    if let Some(c) = badge_sample(badge, bx, by) {
                        for (a, v) in acc.iter_mut().zip(c) {
                            *a += v as f32 / 255.0;
                        }
                    }
                }
            }
            let n = (SAMPLES * SAMPLES) as f32;
            let coverage = acc[3] / n;
            if coverage <= 0.0 {
                continue;
            }
            let i = ((py * size + px) * 4) as usize;
            let Some(dst) = pixels.get_mut(i..i + 4) else {
                continue;
            };
            // Premultiplied average of the samples, composited over the logo.
            for c in 0..3 {
                let src = acc[c] / n;
                let under = dst[c] as f32 / 255.0 * (dst[3] as f32 / 255.0);
                let out = src + under * (1.0 - coverage);
                let out_a = coverage + dst[3] as f32 / 255.0 * (1.0 - coverage);
                dst[c] = if out_a > 0.0 {
                    (out / out_a * 255.0).round().clamp(0.0, 255.0) as u8
                } else {
                    0
                };
            }
            let out_a = coverage + dst[3] as f32 / 255.0 * (1.0 - coverage);
            dst[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    Ok(pixels)
}

/// Colour of the badge at (`x`, `y`) in badge space (0..1), premultiplied by nothing:
/// opaque colours only, `None` outside the badge.
fn badge_sample(badge: TrayBadge, x: f32, y: f32) -> Option<[u8; 4]> {
    let (cx, cy) = (x - 0.5, y - 0.5);
    let r = (cx * cx + cy * cy).sqrt();
    match badge {
        TrayBadge::None => None,
        TrayBadge::Recording => disc(r, RED, None),
        TrayBadge::Paused => {
            let bar = (0.18..=0.40).contains(&x) || (0.60..=0.82).contains(&x);
            let inner = bar && (0.24..=0.76).contains(&y);
            disc(r, INK, inner.then_some(AMBER))
        }
        TrayBadge::Saving => {
            // Arrow pointing down onto a tray line.
            let stem = cx.abs() <= 0.08 && (0.18..=0.52).contains(&y);
            let head = (0.44..=0.68).contains(&y) && cx.abs() <= 0.68 - y;
            let tray = (0.74..=0.82).contains(&y) && cx.abs() <= 0.26;
            disc(r, BLUE, (stem || head || tray).then_some(OUTLINE))
        }
        TrayBadge::Failed => {
            // Upward triangle with an exclamation mark.
            let outer = triangle(x, y, 0.0);
            if !outer {
                return None;
            }
            if !triangle(x, y, 0.09) {
                return Some(OUTLINE);
            }
            let mark =
                cx.abs() <= 0.06 && ((0.36..=0.66).contains(&y) || (0.72..=0.82).contains(&y));
            Some(if mark { INK } else { AMBER })
        }
    }
}

/// Filled disc with a light outline and an optional glyph colour inside.
fn disc(r: f32, fill: [u8; 4], glyph: Option<[u8; 4]>) -> Option<[u8; 4]> {
    if r > 0.5 {
        None
    } else if r > 0.42 {
        Some(OUTLINE)
    } else {
        Some(glyph.unwrap_or(fill))
    }
}

/// Inside the upward triangle spanning the badge, shrunk by `inset`.
fn triangle(x: f32, y: f32, inset: f32) -> bool {
    let top = 0.04 + inset * 1.6;
    let bottom = 0.96 - inset;
    if y < top || y > bottom {
        return false;
    }
    let half = (y - top) / (bottom - top) * (0.5 - inset);
    (x - 0.5).abs() <= half
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [TrayBadge; 5] = [
        TrayBadge::None,
        TrayBadge::Recording,
        TrayBadge::Paused,
        TrayBadge::Saving,
        TrayBadge::Failed,
    ];

    fn alpha_mask(pixels: &[u8]) -> Vec<bool> {
        pixels.chunks(4).map(|p| p[3] > 128).collect()
    }

    /// Mask of the dark "ink" pixels inside the badge area: the glyph shape.
    fn glyph_mask(pixels: &[u8], size: u32) -> Vec<bool> {
        pixels
            .chunks(4)
            .enumerate()
            .map(|(i, p)| {
                let (x, y) = (i as u32 % size, i as u32 / size);
                let in_badge = x * 100 >= size * 40 && y * 100 >= size * 40;
                let luma = (p[0] as u32 * 3 + p[1] as u32 * 6 + p[2] as u32) / 10;
                in_badge && luma > 200
            })
            .collect()
    }

    #[test]
    fn every_badge_renders_at_tray_sizes() {
        for size in [16, 22, 24, TRAY_ICON_SIZE] {
            for badge in ALL {
                let px = render(badge, size).expect("logo decodes");
                assert_eq!(px.len(), (size * size * 4) as usize, "{badge:?} {size}");
            }
        }
    }

    #[test]
    fn badges_are_opaque_in_the_bottom_right_corner() {
        for badge in &ALL[1..] {
            let px = render(*badge, TRAY_ICON_SIZE).unwrap();
            let s = TRAY_ICON_SIZE;
            let (x, y) = (s * 69 / 100, s * 69 / 100);
            let i = ((y * s + x) * 4) as usize;
            assert_eq!(px[i + 3], 255, "{badge:?}");
        }
    }

    #[test]
    fn badges_differ_from_each_other_and_from_the_logo() {
        let icons: Vec<Vec<u8>> = ALL
            .iter()
            .map(|b| render(*b, TRAY_ICON_SIZE).unwrap())
            .collect();
        for i in 0..icons.len() {
            for j in i + 1..icons.len() {
                assert_ne!(icons[i], icons[j], "{:?} vs {:?}", ALL[i], ALL[j]);
            }
        }
    }

    #[test]
    fn states_differ_by_shape_not_only_colour() {
        // Light glyph pixels (outline + white marks) form a different shape per state.
        let s = TRAY_ICON_SIZE;
        let masks: Vec<Vec<bool>> = ALL[1..]
            .iter()
            .map(|b| glyph_mask(&render(*b, s).unwrap(), s))
            .collect();
        for i in 0..masks.len() {
            for j in i + 1..masks.len() {
                let diff = masks[i]
                    .iter()
                    .zip(&masks[j])
                    .filter(|(a, b)| a != b)
                    .count();
                assert!(diff >= 8, "{:?} vs {:?}: {diff}", ALL[i + 1], ALL[j + 1]);
            }
        }
    }

    #[test]
    fn plain_logo_keeps_its_transparent_corners() {
        let px = render(TrayBadge::None, TRAY_ICON_SIZE).unwrap();
        assert!(!alpha_mask(&px)[0], "top-left corner is transparent");
    }
}
