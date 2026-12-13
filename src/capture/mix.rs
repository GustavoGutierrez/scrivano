//! Listening mix of the tracks.
//!
//! Spec deviation (§4.4 asked for `0.5 × mic + 0.5 × sistema`, limited to ±1): a fixed
//! average buried a quiet microphone ~23 dB under the system sound in real recordings.
//! Each track is now brought to the same active speech level first
//! ([`super::loudness`]), the tracks are summed with those gains ([`sum_with_gains`]) and
//! the sum goes through a look-ahead peak limiter at −1 dBFS instead of a hard clamp.

/// Sums aligned blocks of the tracks, each multiplied by its gain, into `out` (cleared
/// first). Shorter inputs count as silence past their end, so the longest length is kept.
/// The result is not limited: it must go through [`super::loudness::PeakLimiter`].
pub fn sum_with_gains(tracks: &[&[f32]], gains: &[f32], out: &mut Vec<f32>) {
    out.clear();
    let len = tracks.iter().map(|t| t.len()).max().unwrap_or(0);
    out.resize(len, 0.0);
    for (track, gain) in tracks.iter().zip(gains) {
        for (acc, s) in out.iter_mut().zip(track.iter()) {
            if s.is_finite() {
                *acc += s * gain;
            }
        }
    }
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
    fn tracks_are_summed_with_their_gains() {
        let mut out = Vec::new();
        sum_with_gains(
            &[&[0.4, -0.2, 0.0], &[0.2, 0.2, 0.6]],
            &[2.0, 0.5],
            &mut out,
        );
        let expected = [0.9, -0.3, 0.3];
        for (o, e) in out.iter().zip(expected) {
            assert!((o - e).abs() < 1e-6, "{o} vs {e}");
        }
    }

    #[test]
    fn shorter_track_counts_as_silence() {
        let mut out = vec![9.0; 10];
        sum_with_gains(&[&[0.8, 0.8, 0.8], &[0.4]], &[1.0, 1.0], &mut out);
        assert_eq!(out.len(), 3);
        assert!(
            (out[0] - 1.2).abs() < 1e-6,
            "not clamped here: the limiter does it"
        );
        assert!((out[2] - 0.8).abs() < 1e-6);
    }

    #[test]
    fn invalid_samples_count_as_silence() {
        let mut out = Vec::new();
        sum_with_gains(&[&[f32::NAN, 0.5]], &[1.0], &mut out);
        assert_eq!(out, vec![0.0, 0.5]);
    }

    #[test]
    fn pcm16_conversion_clamps_and_round_trips() {
        assert_eq!(to_pcm16(1.0), i16::MAX);
        assert_eq!(to_pcm16(-2.0), -i16::MAX);
        assert_eq!(to_pcm16(f32::NAN), 0);
        assert!((from_pcm16(to_pcm16(0.25)) - 0.25).abs() < 1e-4);
    }
}
