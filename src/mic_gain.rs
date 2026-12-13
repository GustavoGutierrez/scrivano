//! Low microphone gain: when to warn and what to say (pure logic, no audio server).
//!
//! A source volume of 49 % (−18.6 dB) left real recordings with speech around −40 dBFS and
//! barely 15 dB above the background. The warning is shown when the selected input is
//! muted, below [`LOW_VOLUME_PERCENT`], or when "Probar 10 segundos" heard a quiet voice.
//! The volume is only raised when the person presses the button, never silently.

/// Below this source volume (percent of the server's normal volume) the mic is "low".
pub const LOW_VOLUME_PERCENT: u32 = 85;
/// Volume set by "Subir volumen del micrófono" (percent).
pub const TARGET_VOLUME_PERCENT: u32 = 100;
/// In the test, a voice whose loudest peak stays below this (dBFS) is quiet.
pub const QUIET_TEST_PEAK_DBFS: f32 = -20.0;
/// In the test, a voice whose active level stays below this (dBFS RMS) is quiet.
pub const QUIET_TEST_ACTIVE_DBFS: f32 = -32.0;
/// While recording, active speech below this (dBFS RMS) for [`QUIET_LIVE_SECS`] is "low".
pub const QUIET_LIVE_DBFS: f32 = -35.0;
/// How long the live voice must stay quiet before the recording card says so (s).
pub const QUIET_LIVE_SECS: f64 = 10.0;
/// Below this (dBFS RMS) a 20 ms frame is a pause, not speech, for the live check.
pub const LIVE_SPEECH_GATE_DBFS: f32 = -50.0;

/// Where the volume is changed by hand (no arrows: the font may lack them). Spanish
/// reference: show [`system_settings_path`], which follows the interface language.
pub const SYSTEM_SETTINGS_PATH: &str = "Configuración > Sonido > Entrada"; // i18n-ignore

/// [`SYSTEM_SETTINGS_PATH`] in the interface language.
pub fn system_settings_path() -> &'static str {
    tr!(es: "Configuración > Sonido > Entrada", en: "Settings > Sound > Input")
}

/// Volume of an input as the audio server reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceVolume {
    /// Average of the channels, in percent of the normal volume (100 % = 0 dB).
    pub percent: u32,
    /// Channels of the source (kept when the volume is set).
    pub channels: u8,
    pub muted: bool,
}

impl SourceVolume {
    pub fn is_low(&self) -> bool {
        self.muted || self.percent < LOW_VOLUME_PERCENT
    }
}

/// Percent of a raw PulseAudio volume (`normal` is `PA_VOLUME_NORM`), rounded.
pub fn volume_percent(raw: u32, normal: u32) -> u32 {
    if normal == 0 {
        return 0;
    }
    ((u64::from(raw) * 100 + u64::from(normal) / 2) / u64::from(normal)) as u32
}

/// Source name to query: the "default" placeholders of the device list become the
/// server's alias for the default input.
pub fn source_query_name(id: &str) -> Option<&str> {
    let id = id.trim();
    if id.is_empty() || id.contains('\0') {
        return None;
    }
    if id == "default" {
        return Some("@DEFAULT_SOURCE@");
    }
    Some(id)
}

/// What "Probar 10 segundos" measured on the microphone track.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TestVoice {
    pub peak_dbfs: f32,
    /// RMS of the 20 ms frames with speech; `None` when nobody spoke.
    pub active_dbfs: Option<f32>,
}

impl TestVoice {
    /// Measures the microphone track of the test (`rate` Hz).
    pub fn measure(samples: &[f32], rate: u32) -> Self {
        let (peak, _) = crate::capture::level::peak_and_rms(samples);
        let mut meter = crate::capture::loudness::LevelMeter::new(rate);
        meter.push(samples);
        Self {
            peak_dbfs: crate::capture::level::amplitude_to_dbfs(peak),
            active_dbfs: meter.active_level_dbfs(),
        }
    }

    /// The person spoke, but quietly. Silence (nobody spoke) is not a gain problem.
    pub fn is_quiet(&self) -> bool {
        match self.active_dbfs {
            Some(active) => {
                self.peak_dbfs < QUIET_TEST_PEAK_DBFS || active < QUIET_TEST_ACTIVE_DBFS
            }
            None => false,
        }
    }
}

/// Warning shown above the controls, if any.
pub fn warning_text(volume: Option<&SourceVolume>, test: Option<&TestVoice>) -> Option<String> {
    match volume {
        Some(v) if v.muted => Some(
            tr!(
                es: "Tu micrófono está silenciado: no se grabará tu voz.",
                en: "Your microphone is muted: your voice won't be recorded.",
            )
            .into(),
        ),
        Some(v) if v.is_low() => {
            let percent = percent_label(v.percent);
            Some(trf!(
                es: "Tu micrófono está muy bajo ({percent}). Tu voz se grabará suave y \
                 poco nítida.",
                en: "Your microphone is very low ({percent}). Your voice will be recorded faint \
                 and unclear.",
            ))
        }
        _ if test.is_some_and(TestVoice::is_quiet) => Some(
            tr!(
                es: "En la prueba tu voz se oyó muy baja. Acércate al micrófono o súbele \
                 el volumen.",
                en: "In the test your voice was very quiet. Move closer to the microphone or turn \
                 it up.",
            )
            .into(),
        ),
        _ => None,
    }
}

/// The button is offered only when raising the volume can help.
pub fn can_raise(volume: Option<&SourceVolume>) -> bool {
    volume.is_some_and(|v| v.muted || v.percent < TARGET_VOLUME_PERCENT)
}

/// "49 %" in Spanish (a space before the sign), "49%" in English.
pub fn percent_label(percent: u32) -> String {
    trf!(es: "{percent} %", en: "{percent}%")
}

/// Help next to the button.
pub fn help_text() -> String {
    let path = system_settings_path();
    trf!(
        es: "Sube el volumen de entrada de este micrófono al 100 % y quita el silencio si lo \
         tiene. Es lo mismo que hacerlo en {path}. Puedes volver a bajarlo \
         allí cuando quieras.",
        en: "Raises this microphone's input volume to 100% and unmutes it if needed. It's the \
         same as doing it in {path}. You can turn it down there whenever you want.",
    )
}

/// Message after pressing the button, from the volume read back afterwards. The bool is
/// `true` when it worked.
pub fn result_text(outcome: &Result<SourceVolume, String>) -> (bool, String) {
    match outcome {
        Ok(v) if !v.muted && v.percent >= TARGET_VOLUME_PERCENT => (true, {
            let percent = percent_label(v.percent);
            trf!(
                es: "Listo: el micrófono está ahora al {percent}.",
                en: "Done: the microphone is now at {percent}.",
            )
        }),
        _ => (false, {
            let path = system_settings_path();
            trf!(
                es: "No se pudo cambiar desde Scrivano. Ábrelo en {path} y sube \
                 el volumen del micrófono.",
                en: "Couldn't change it from Scrivano. Open {path} and turn up the \
                 microphone volume.",
            )
        }),
    }
}

/// Live "Voz baja" check of the recording card: fed with the mic's 20 ms RMS levels.
#[derive(Debug, Clone, Default)]
pub struct LiveVoiceCheck {
    /// Seconds of speech heard so far in the current window, and their energy.
    speech_secs: f64,
    energy: f64,
    /// The last full window of speech was quiet.
    quiet: bool,
}

impl LiveVoiceCheck {
    /// Adds a 20 ms (or `secs` long) frame with RMS `rms_dbfs`. Pauses are skipped, so
    /// the verdict covers [`QUIET_LIVE_SECS`] of actual speech.
    pub fn push(&mut self, rms_dbfs: f32, secs: f64) {
        if !rms_dbfs.is_finite() || rms_dbfs < LIVE_SPEECH_GATE_DBFS || secs <= 0.0 {
            return;
        }
        self.speech_secs += secs;
        self.energy += 10f64.powf(f64::from(rms_dbfs) / 10.0) * secs;
        if self.speech_secs >= QUIET_LIVE_SECS - 1e-6 {
            let level = 10.0 * (self.energy / self.speech_secs).log10();
            self.quiet = level < f64::from(QUIET_LIVE_DBFS);
            self.speech_secs = 0.0;
            self.energy = 0.0;
        }
    }

    pub fn is_quiet(&self) -> bool {
        self.quiet
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Text of the recording card while the live voice is quiet (interface language).
pub fn live_quiet_text() -> &'static str {
    tr!(
        es: "Voz baja: acércate al micrófono o súbele el volumen.",
        en: "Quiet voice: move closer to the microphone or turn it up.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vol(percent: u32, muted: bool) -> SourceVolume {
        SourceVolume {
            percent,
            channels: 2,
            muted,
        }
    }

    #[test]
    fn raw_volumes_become_rounded_percentages() {
        // 0x10000 is PA_VOLUME_NORM; the user's source was at 32 112 (49 %).
        assert_eq!(volume_percent(0x10000, 0x10000), 100);
        assert_eq!(volume_percent(32_112, 0x10000), 49);
        assert_eq!(volume_percent(0, 0x10000), 0);
        assert_eq!(volume_percent(0x18000, 0x10000), 150);
        assert_eq!(volume_percent(5, 0), 0);
    }

    #[test]
    fn low_or_muted_inputs_warn_with_the_percentage() {
        assert_eq!(
            warning_text(Some(&vol(49, false)), None).as_deref(),
            Some("Tu micrófono está muy bajo (49 %). Tu voz se grabará suave y poco nítida.")
        );
        assert!(warning_text(Some(&vol(100, true)), None)
            .expect("muted")
            .contains("silenciado"));
        assert_eq!(warning_text(Some(&vol(85, false)), None), None);
        assert_eq!(warning_text(Some(&vol(100, false)), None), None);
        assert_eq!(warning_text(None, None), None);
    }

    #[test]
    fn a_quiet_test_warns_even_with_a_normal_volume() {
        let quiet = TestVoice {
            peak_dbfs: -18.0,
            active_dbfs: Some(-38.0),
        };
        let soft_peaks = TestVoice {
            peak_dbfs: -24.0,
            active_dbfs: Some(-28.0),
        };
        let good = TestVoice {
            peak_dbfs: -6.0,
            active_dbfs: Some(-22.0),
        };
        let nobody_spoke = TestVoice {
            peak_dbfs: -60.0,
            active_dbfs: None,
        };
        assert!(quiet.is_quiet() && soft_peaks.is_quiet());
        assert!(!good.is_quiet() && !nobody_spoke.is_quiet());
        assert!(warning_text(Some(&vol(100, false)), Some(&quiet))
            .expect("quiet")
            .contains("muy baja"));
        assert_eq!(warning_text(None, Some(&good)), None);
        assert_eq!(warning_text(None, Some(&nobody_spoke)), None);
        // A low volume is the more useful explanation.
        assert!(warning_text(Some(&vol(49, false)), Some(&quiet))
            .expect("low")
            .contains("49 %"));
    }

    #[test]
    fn the_test_measures_peak_and_active_level_of_the_voice() {
        let amp = 10f32.powf(-38.0 / 20.0) * std::f32::consts::SQRT_2;
        let mut samples: Vec<f32> = (0..96_000)
            .map(|i| amp * (2.0 * std::f32::consts::PI * 220.0 * i as f32 / 48_000.0).sin())
            .collect();
        samples.extend(std::iter::repeat_n(0.0, 96_000));
        let voice = TestVoice::measure(&samples, 48_000);
        assert!(
            (voice.peak_dbfs + 35.0).abs() < 0.2,
            "peak {}",
            voice.peak_dbfs
        );
        let active = voice.active_dbfs.expect("speech");
        assert!((active + 38.0).abs() < 0.5, "active {active}");
        assert!(voice.is_quiet());
        assert_eq!(TestVoice::measure(&[0.0; 48_000], 48_000).active_dbfs, None);
    }

    #[test]
    fn the_button_is_offered_only_when_raising_can_help() {
        assert!(can_raise(Some(&vol(49, false))));
        assert!(can_raise(Some(&vol(100, true))));
        assert!(!can_raise(Some(&vol(100, false))));
        assert!(!can_raise(Some(&vol(120, false))));
        assert!(!can_raise(None));
    }

    #[test]
    fn the_result_reports_the_volume_read_back() {
        assert_eq!(
            result_text(&Ok(vol(100, false))),
            (true, "Listo: el micrófono está ahora al 100 %.".to_string())
        );
        let (ok, text) = result_text(&Ok(vol(49, false)));
        assert!(!ok && text.contains(SYSTEM_SETTINGS_PATH));
        let (ok, text) = result_text(&Err("acceso denegado".into()));
        assert!(!ok && text.contains("Configuración > Sonido > Entrada"));
        assert!(help_text().contains(SYSTEM_SETTINGS_PATH));
    }

    #[test]
    fn default_placeholders_query_the_default_source_and_bad_names_none() {
        assert_eq!(source_query_name("default"), Some("@DEFAULT_SOURCE@"));
        assert_eq!(
            source_query_name("alsa_input.usb-MV-SILICON_GS3_20230215-00.analog-stereo"),
            Some("alsa_input.usb-MV-SILICON_GS3_20230215-00.analog-stereo")
        );
        assert_eq!(source_query_name(""), None);
        assert_eq!(source_query_name("a\0b"), None);
    }

    #[test]
    fn live_check_needs_ten_seconds_of_quiet_speech_and_ignores_pauses() {
        let mut check = LiveVoiceCheck::default();
        for _ in 0..400 {
            check.push(-40.0, 0.02); // 8 s of quiet speech
            check.push(-70.0, 0.02); // pauses do not count
        }
        assert!(!check.is_quiet(), "not yet 10 s of speech");
        for _ in 0..100 {
            check.push(-40.0, 0.02);
        }
        assert!(check.is_quiet());
        for _ in 0..500 {
            check.push(-22.0, 0.02);
        }
        assert!(!check.is_quiet(), "a normal voice clears it");
        check.push(f32::NAN, 0.02);
        check.clear();
        assert!(!check.is_quiet());
    }
}
