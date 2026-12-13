//! Live visualization widgets of the capture tracks (spec §5): waveform and spectrum bars
//! ([`draw_bars`]), the segmented level meter ([`segmented_meter`]) and the dBFS readout
//! ([`format_dbfs`]). They only draw what the analysis thread published.

use eframe::egui::{self, Color32, Rect, Response, Sense, Stroke, Ui, Vec2, WidgetInfo};

use super::theme::*;
use crate::capture::level::{meter_fraction, METER_FLOOR_DBFS};

/// Bars shorter than this (points) are not drawn: silence shows no fake bars.
const MIN_BAR_HEIGHT: f32 = 0.5;
/// Segments whose lower edge is at or above this level (dBFS) are "hot".
const HOT_DBFS: f32 = -12.0;

/// Draws `values` (0..=1 each) as evenly spaced bars across the available width.
/// `mirrored` grows them from the centre line (waveform); otherwise from the bottom
/// (spectrum). A thin baseline marks the axis, so silence reads as a flat line.
pub fn draw_bars(
    ui: &mut Ui,
    values: &[f32],
    color: Color32,
    mirrored: bool,
    accessible: &str,
) -> Response {
    let p = palette(ui);
    let width = ui.available_width().max(MIN_TARGET);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, WAVEFORM_HEIGHT), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(egui::WidgetType::Other, accessible));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter_at(rect);
    let axis_y = if mirrored {
        rect.center().y
    } else {
        rect.bottom() - BORDER_WIDTH / 2.0
    };
    painter.hline(rect.x_range(), axis_y, Stroke::new(BORDER_WIDTH, p.border));
    if values.is_empty() {
        return response;
    }
    let slot = rect.width() / values.len() as f32;
    let bar_width = (slot * VIZ_BAR_FILL).max(BORDER_WIDTH);
    for (i, value) in values.iter().enumerate() {
        let height = value.clamp(0.0, 1.0) * rect.height();
        if !height.is_finite() || height < MIN_BAR_HEIGHT {
            continue;
        }
        let x = rect.left() + (i as f32 + 0.5) * slot;
        let y = if mirrored {
            rect.center().y
        } else {
            rect.bottom() - height / 2.0
        };
        let bar = Rect::from_center_size(egui::pos2(x, y), Vec2::new(bar_width, height));
        painter.rect_filled(bar, bar_width / 2.0, color);
    }
    response
}

/// Segments lit by a level in dBFS on the meter scale.
pub fn lit_segments(dbfs: f32, segments: usize) -> usize {
    (meter_fraction(dbfs) * segments as f32).round() as usize
}

/// Index of the segment holding the peak marker, if the peak is above the floor.
pub fn peak_segment(peak_dbfs: f32, segments: usize) -> Option<usize> {
    let lit = (meter_fraction(peak_dbfs) * segments as f32).ceil() as usize;
    lit.checked_sub(1)
        .map(|i| i.min(segments.saturating_sub(1)))
}

/// How a segment is coloured: the top of the scale warns before clipping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentTone {
    Normal,
    Hot,
    Clip,
}

pub fn segment_tone(index: usize, segments: usize) -> SegmentTone {
    if index + 1 >= segments {
        return SegmentTone::Clip;
    }
    let lower = METER_FLOOR_DBFS * (1.0 - index as f32 / segments as f32);
    if lower >= HOT_DBFS {
        SegmentTone::Hot
    } else {
        SegmentTone::Normal
    }
}

/// "-18 dBFS"; at or below the meter floor "< -60 dBFS". ASCII minus (font coverage).
pub fn format_dbfs(dbfs: f32) -> String {
    if !dbfs.is_finite() || dbfs <= METER_FLOOR_DBFS {
        format!("< {} dBFS", METER_FLOOR_DBFS.round() as i32)
    } else {
        format!("{} dBFS", dbfs.min(0.0).round() as i32)
    }
}

/// Segmented level meter: RMS lights the segments from the left, the held peak lights its
/// own segment. The level is also given as a number next to it (state never by colour
/// alone).
pub fn segmented_meter(
    ui: &mut Ui,
    rms_dbfs: f32,
    peak_dbfs: f32,
    color: Color32,
    accessible: &str,
) -> Response {
    let p = palette(ui);
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(LEVEL_METER_WIDTH, LEVEL_METER_HEIGHT),
        Sense::hover(),
    );
    let label = format!("{accessible}: {}", format_dbfs(rms_dbfs));
    response.widget_info(|| WidgetInfo::labeled(egui::WidgetType::ProgressIndicator, &label));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let segments = LEVEL_METER_SEGMENTS;
    let slot = rect.width() / segments as f32;
    let width = slot * VIZ_BAR_FILL;
    let lit = lit_segments(rms_dbfs, segments);
    let peak = peak_segment(peak_dbfs, segments);
    let painter = ui.painter_at(rect);
    for i in 0..segments {
        let x = rect.left() + (i as f32 + 0.5) * slot;
        let segment = Rect::from_center_size(
            egui::pos2(x, rect.center().y),
            Vec2::new(width, rect.height()),
        );
        let on = i < lit || peak == Some(i);
        let fill = if on {
            match segment_tone(i, segments) {
                SegmentTone::Normal => color,
                SegmentTone::Hot => p.warning,
                SegmentTone::Clip => p.destructive,
            }
        } else {
            p.surface_pressed
        };
        painter.rect_filled(segment, width / 4.0, fill);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_follow_the_meter_scale() {
        assert_eq!(lit_segments(0.0, 14), 14);
        assert_eq!(lit_segments(-60.0, 14), 0);
        assert_eq!(lit_segments(-120.0, 14), 0);
        assert_eq!(lit_segments(-30.0, 14), 7);
        assert_eq!(lit_segments(f32::NAN, 14), 0);
    }

    #[test]
    fn peak_marker_sits_in_the_segment_of_the_peak() {
        assert_eq!(peak_segment(-60.0, 14), None);
        assert_eq!(peak_segment(0.0, 14), Some(13));
        assert_eq!(peak_segment(6.0, 14), Some(13));
        // -6 dBFS is 90 % of the scale: segment 12 of 14 (0-based).
        assert_eq!(peak_segment(-6.0, 14), Some(12));
        assert_eq!(peak_segment(-59.0, 14), Some(0));
    }

    #[test]
    fn only_the_top_segments_warn() {
        assert_eq!(segment_tone(0, 14), SegmentTone::Normal);
        assert_eq!(segment_tone(11, 14), SegmentTone::Normal);
        assert_eq!(segment_tone(12, 14), SegmentTone::Hot);
        assert_eq!(segment_tone(13, 14), SegmentTone::Clip);
    }

    #[test]
    fn dbfs_readout_is_rounded_and_floored() {
        assert_eq!(format_dbfs(-18.4), "-18 dBFS");
        assert_eq!(format_dbfs(-6.02), "-6 dBFS");
        assert_eq!(format_dbfs(0.3), "0 dBFS");
        assert_eq!(format_dbfs(-60.0), "< -60 dBFS");
        assert_eq!(format_dbfs(f32::NEG_INFINITY), "< -60 dBFS");
    }
}
