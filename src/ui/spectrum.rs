//! Level bars for the live recording view.
//!
//! Not an FFT: the recent waveform window is split into equal time slices and each bar
//! shows the RMS level of its slice. With no audio (or while paused) the bars stay flat —
//! no fake animation.

use eframe::egui::{self, Pos2, Rect, Stroke, Vec2};

use super::theme::{Palette, BORDER_WIDTH};

/// Number of bars drawn across the canvas.
pub const SPECTRUM_BARS: usize = 48;
const MAX_BAR_HEIGHT: f32 = 35.0;
const BAR_ROUNDING: f32 = 2.0;

pub fn paint_spectrum_bars(
    samples: &[f32],
    smooth_values: &mut [f32],
    peak_values: &mut [f32],
    rect: Rect,
    painter: &egui::Painter,
    palette: &Palette,
) {
    let num_bars = SPECTRUM_BARS;
    let max_bar_height = MAX_BAR_HEIGHT;
    let center_y = rect.center().y;
    let bar_width = (rect.width() - 20.0) / num_bars as f32;
    let gap = bar_width * 0.25;
    let actual_bar_width = bar_width - gap;

    painter.line_segment(
        [
            Pos2::new(rect.min.x + 5.0, center_y),
            Pos2::new(rect.right() - 5.0, center_y),
        ],
        Stroke::new(BORDER_WIDTH, palette.border),
    );

    let mut target_values = vec![0.0f32; num_bars];
    if samples.len() >= 32 {
        let samples_per_band = samples.len() / num_bars;
        for (bar_idx, target_value) in target_values.iter_mut().enumerate() {
            let start = bar_idx * samples_per_band;
            let end = ((bar_idx + 1) * samples_per_band).min(samples.len());
            let mut sum_sq = 0.0;
            let mut count = 0;
            for sample in samples.iter().take(end).skip(start) {
                sum_sq += sample * sample;
                count += 1;
            }
            let rms = if count > 0 {
                (sum_sq / count as f32).sqrt()
            } else {
                0.0
            };
            *target_value = (rms * 12.0).min(1.0).powf(0.6);
        }
    }

    let smoothing = 0.35;
    let peak_decay = 0.92;

    for i in 0..num_bars {
        let current = smooth_values[i];
        let target = target_values[i];
        let smoothed = current + (target - current) * smoothing;
        smooth_values[i] = smoothed;

        if smoothed > peak_values[i] {
            peak_values[i] = smoothed;
        } else {
            peak_values[i] *= peak_decay;
        }

        let bar_h = smoothed * max_bar_height;
        let peak_h = peak_values[i] * max_bar_height;
        let x = rect.min.x + 10.0 + i as f32 * bar_width;

        let color = palette.track_mic;
        let bar_color = color.gamma_multiply(0.55 + smoothed * 0.45);

        if bar_h > 1.0 {
            painter.rect_filled(
                Rect::from_min_max(
                    Pos2::new(x, center_y - bar_h),
                    Pos2::new(x + actual_bar_width, center_y - 1.0),
                ),
                BAR_ROUNDING,
                bar_color,
            );
            painter.rect_filled(
                Rect::from_min_max(
                    Pos2::new(x, center_y + 1.0),
                    Pos2::new(x + actual_bar_width, center_y + bar_h),
                ),
                BAR_ROUNDING,
                bar_color,
            );

            if peak_h > bar_h + 3.0 {
                let peak_y = center_y - peak_h;
                let peak_rect = Rect::from_min_max(
                    Pos2::new(x, peak_y),
                    Pos2::new(x + actual_bar_width, peak_y + 3.0),
                );
                painter.rect_filled(peak_rect, BAR_ROUNDING, color);
            }
        } else {
            let dot_rect = Rect::from_center_size(
                Pos2::new(x + actual_bar_width / 2.0, center_y),
                Vec2::new(actual_bar_width, 2.0),
            );
            painter.rect_filled(dot_rect, BAR_ROUNDING, color.gamma_multiply(0.5));
        }
    }
}
