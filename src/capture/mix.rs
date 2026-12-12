//! Listening mix of the two tracks (spec §4.4: `0.5 × mic + 0.5 × sistema`, limited to ±1).

/// Mixes aligned blocks of both tracks into `out` (cleared first). The shorter input is
/// treated as silence past its end, so both tracks keep their full length.
pub fn mix_tracks(mic: &[f32], system: &[f32], out: &mut Vec<f32>) {
    out.clear();
    let len = mic.len().max(system.len());
    out.extend((0..len).map(|i| {
        let a = mic.get(i).copied().unwrap_or(0.0);
        let b = system.get(i).copied().unwrap_or(0.0);
        (0.5 * a + 0.5 * b).clamp(-1.0, 1.0)
    }));
}

/// Converts a float sample to PCM16, clamping to the valid range.
pub fn to_pcm16(sample: f32) -> i16 {
    if !sample.is_finite() {
        return 0;
    }
    (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
}

/// Converts a PCM16 sample to float (−1..=1).
pub fn from_pcm16(sample: i16) -> f32 {
    f32::from(sample) / f32::from(i16::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_is_half_of_each_track_and_keeps_both_voices() {
        let mut out = Vec::new();
        mix_tracks(&[0.4, -0.2, 0.0], &[0.2, 0.2, 0.6], &mut out);
        let expected = [0.3, 0.0, 0.3];
        for (o, e) in out.iter().zip(expected) {
            assert!((o - e).abs() < 1e-6);
        }
    }

    #[test]
    fn mix_is_limited_to_plus_minus_one() {
        let mut out = Vec::new();
        mix_tracks(&[1.5, -3.0], &[1.5, -1.0], &mut out);
        assert_eq!(out, vec![1.0, -1.0]);
    }

    #[test]
    fn shorter_track_counts_as_silence() {
        let mut out = vec![9.0; 10];
        mix_tracks(&[0.8, 0.8, 0.8], &[0.4], &mut out);
        assert_eq!(out.len(), 3);
        assert!((out[0] - 0.6).abs() < 1e-6);
        assert!((out[2] - 0.4).abs() < 1e-6);
    }

    #[test]
    fn pcm16_conversion_clamps_and_round_trips() {
        assert_eq!(to_pcm16(1.0), i16::MAX);
        assert_eq!(to_pcm16(-2.0), -i16::MAX);
        assert_eq!(to_pcm16(f32::NAN), 0);
        assert!((from_pcm16(to_pcm16(0.25)) - 0.25).abs() < 1e-4);
    }
}
