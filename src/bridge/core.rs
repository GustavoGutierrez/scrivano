//! Meeting state of the browser bridge, as a pure state machine: messages from the
//! extension and capture start/end go in, [`Effect`]s come out. The listener executes the
//! effects (database writes, automatic finish, waking the UI); tests check them directly.

use scrivano_bridge_protocol::{
    ExtensionMessage, MomentKind, Status, StatusReason, SUPPORTED_FEATURES,
};

use crate::coordinator::SessionId;
use crate::meeting::MeetingRecord;

/// Browser-to-app delay that is subtracted from speaker changes (the event happened a
/// little before it arrived). Larger gaps are clock skew, not latency.
pub const MAX_LATENCY_MS: u64 = 2_000;

/// What the person chose in Ajustes → Sistema → "Integración con el navegador".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BridgeSettings {
    pub enabled: bool,
    pub auto_record: bool,
    /// The current Terms of Use were accepted (see [`crate::terms`]). Until then the
    /// bridge never asks for an automatic start and says why in its status.
    pub terms_accepted: bool,
}

/// The recording that is running, as the bridge sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureInfo {
    pub hub_session: SessionId,
    /// Capture session id (key of the meeting rows).
    pub session_id: String,
    /// Meet code the bridge started this recording for (automatic start), if any.
    pub auto_for: Option<String>,
}

/// Clock of the running recording (from the control hub).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ClockReading {
    /// Useful recorded seconds (pauses excluded).
    pub useful_secs: f64,
    /// The clock is advancing (recording, not paused or starting).
    pub running: bool,
    /// A recording is open (starting, recording, paused or saving).
    pub recording: bool,
}

/// Largest jump of the recording origin kept as sampling jitter (no new status).
const SINCE_JITTER_MS: u64 = 1500;

/// Epoch ms the recording clock would read zero from, while it runs: `now - useful`.
/// Small differences from `previous` (sampling jitter between the two clocks) keep
/// `previous`, so the status does not change every poll; pauses move it forward.
pub fn recording_since(clock: ClockReading, now_ms: u64, previous: Option<u64>) -> Option<u64> {
    if !clock.running || !clock.useful_secs.is_finite() || clock.useful_secs < 0.0 {
        return None;
    }
    let useful_ms = (clock.useful_secs * 1000.0).round() as u64;
    let since = now_ms.checked_sub(useful_ms).filter(|ms| *ms > 0)?;
    match previous {
        Some(old) if old.abs_diff(since) <= SINCE_JITTER_MS => Some(old),
        _ => Some(since),
    }
}

/// Meeting the person is in, according to the extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentMeeting {
    pub meet_code: String,
    pub title: Option<String>,
    pub url: String,
    pub started_at_ms: u64,
    pub participants: Vec<String>,
    /// Your own name in the call, once the extension reported it.
    pub self_name: Option<String>,
}

/// An automatic start the UI should perform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoStart {
    pub meet_code: String,
    pub title: Option<String>,
}

/// Side effect requested by the state machine.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    UpsertMeeting(MeetingRecord),
    SetParticipants {
        session_id: String,
        names: Vec<String>,
    },
    /// Who is speaking from `offset_sec` on (empty: nobody).
    SpeakerEvent {
        session_id: String,
        offset_sec: f64,
        names: Vec<String>,
    },
    SetSelfName {
        session_id: String,
        name: String,
    },
    MeetingEnded {
        session_id: String,
        at_ms: u64,
    },
    /// The recording notice was sent in the meeting chat.
    ConsentNoticeSent {
        session_id: String,
        sent_at_ms: u64,
        participants: Vec<String>,
    },
    /// The person marked a moment in Meet (`offset_sec` in the recording).
    MomentMarked {
        session_id: String,
        offset_sec: f64,
        kind: MomentKind,
    },
    /// Screen sharing changed (`offset_sec` in the recording).
    PresentationChanged {
        session_id: String,
        offset_sec: f64,
        presenting: bool,
        presenter: Option<String>,
    },
    /// Wake the UI: an automatic start is waiting in [`BridgeCore::take_auto_start`].
    RequestAutoStart,
    /// Finish this recording (it was started automatically for the meeting that ended).
    AutoStop(SessionId),
}

/// See the module documentation.
#[derive(Debug, Default)]
pub struct BridgeCore {
    pub settings: BridgeSettings,
    meeting: Option<CurrentMeeting>,
    capture: Option<CaptureInfo>,
    pending_auto_start: Option<AutoStart>,
}

fn record_for(capture: &CaptureInfo, meeting: &CurrentMeeting) -> MeetingRecord {
    MeetingRecord {
        session_id: capture.session_id.clone(),
        meet_code: meeting.meet_code.clone(),
        title: meeting.title.clone(),
        url: Some(meeting.url.clone()),
        started_at_ms: Some(crate::bridge::ms_to_i64(meeting.started_at_ms)),
        ended_at_ms: None,
        participants: meeting.participants.clone(),
        self_name: meeting.self_name.clone(),
    }
}

/// Position of a speaker change in the recording: the useful time now, minus how long
/// the event took to arrive (bounded) while the clock runs.
pub fn speaker_offset(clock: ClockReading, now_ms: u64, at_ms: u64) -> f64 {
    if !clock.running {
        return clock.useful_secs.max(0.0);
    }
    let latency = now_ms.saturating_sub(at_ms).min(MAX_LATENCY_MS) as f64 / 1000.0;
    (clock.useful_secs - latency).max(0.0)
}

impl BridgeCore {
    pub fn new(settings: BridgeSettings) -> Self {
        BridgeCore {
            settings,
            ..Default::default()
        }
    }

    pub fn meeting(&self) -> Option<&CurrentMeeting> {
        self.meeting.as_ref()
    }

    pub fn capture(&self) -> Option<&CaptureInfo> {
        self.capture.as_ref()
    }

    /// The meeting is being recorded (its data is stored with the capture).
    fn attached(&self) -> Option<(&CaptureInfo, &CurrentMeeting)> {
        Some((self.capture.as_ref()?, self.meeting.as_ref()?))
    }

    /// Applies one validated message from the extension.
    pub fn handle(
        &mut self,
        message: ExtensionMessage,
        now_ms: u64,
        clock: ClockReading,
    ) -> Vec<Effect> {
        if !self.settings.enabled {
            return Vec::new();
        }
        match message {
            ExtensionMessage::Hello { .. } | ExtensionMessage::GetStatus {} => Vec::new(),
            ExtensionMessage::MeetingStarted {
                meet_code,
                title,
                url,
                started_at,
            } => {
                let same = self
                    .meeting
                    .as_ref()
                    .is_some_and(|m| m.meet_code == meet_code);
                let (participants, self_name) = match (&self.meeting, same) {
                    (Some(m), true) => (m.participants.clone(), m.self_name.clone()),
                    _ => (Vec::new(), None),
                };
                self.meeting = Some(CurrentMeeting {
                    meet_code: meet_code.clone(),
                    title: title.clone(),
                    url,
                    started_at_ms: started_at,
                    participants,
                    self_name,
                });
                let mut effects = Vec::new();
                if let Some((capture, meeting)) = self.attached() {
                    effects.push(Effect::UpsertMeeting(record_for(capture, meeting)));
                } else if self.settings.auto_record
                    && self.settings.terms_accepted
                    && !clock.recording
                    && !same
                {
                    self.pending_auto_start = Some(AutoStart { meet_code, title });
                    effects.push(Effect::RequestAutoStart);
                }
                effects
            }
            ExtensionMessage::Participants { meet_code, names } => {
                let Some(meeting) = self.meeting.as_mut().filter(|m| m.meet_code == meet_code)
                else {
                    return Vec::new();
                };
                meeting.participants = names.clone();
                match &self.capture {
                    Some(capture) => vec![Effect::SetParticipants {
                        session_id: capture.session_id.clone(),
                        names,
                    }],
                    None => Vec::new(),
                }
            }
            ExtensionMessage::SpeakerChanged {
                meet_code,
                name,
                at,
            } => self.speakers(&meet_code, name.into_iter().collect(), at, now_ms, clock),
            ExtensionMessage::SpeakersChanged {
                meet_code,
                names,
                at,
            } => self.speakers(&meet_code, names, at, now_ms, clock),
            ExtensionMessage::SelfIdentified { meet_code, name } => {
                let Some(meeting) = self.meeting.as_mut().filter(|m| m.meet_code == meet_code)
                else {
                    return Vec::new();
                };
                meeting.self_name = Some(name.clone());
                match &self.capture {
                    Some(capture) => vec![Effect::SetSelfName {
                        session_id: capture.session_id.clone(),
                        name,
                    }],
                    None => Vec::new(),
                }
            }
            ExtensionMessage::ConsentNoticeSent {
                meet_code,
                sent_at,
                participants,
            } => match self.attached() {
                Some((capture, meeting)) if meeting.meet_code == meet_code => {
                    vec![Effect::ConsentNoticeSent {
                        session_id: capture.session_id.clone(),
                        sent_at_ms: sent_at,
                        participants,
                    }]
                }
                _ => Vec::new(),
            },
            ExtensionMessage::MomentMarked {
                meet_code,
                at_ms,
                kind,
            } => match self.attached() {
                Some((capture, meeting)) if meeting.meet_code == meet_code => {
                    vec![Effect::MomentMarked {
                        session_id: capture.session_id.clone(),
                        offset_sec: speaker_offset(clock, now_ms, at_ms),
                        kind,
                    }]
                }
                _ => Vec::new(),
            },
            ExtensionMessage::PresentationChanged {
                meet_code,
                at_ms,
                presenting,
                presenter,
            } => match self.attached() {
                Some((capture, meeting)) if meeting.meet_code == meet_code => {
                    vec![Effect::PresentationChanged {
                        session_id: capture.session_id.clone(),
                        offset_sec: speaker_offset(clock, now_ms, at_ms),
                        presenting,
                        presenter,
                    }]
                }
                _ => Vec::new(),
            },
            ExtensionMessage::MeetingEnded { meet_code, at } => {
                if self
                    .meeting
                    .as_ref()
                    .is_none_or(|m| m.meet_code != meet_code)
                {
                    return Vec::new();
                }
                self.meeting = None;
                if self
                    .pending_auto_start
                    .as_ref()
                    .is_some_and(|p| p.meet_code == meet_code)
                {
                    self.pending_auto_start = None;
                }
                let mut effects = Vec::new();
                if let Some(capture) = self.capture.as_mut() {
                    effects.push(Effect::MeetingEnded {
                        session_id: capture.session_id.clone(),
                        at_ms: at,
                    });
                    // Only a recording the bridge started is finished by the bridge.
                    if capture.auto_for.as_deref() == Some(meet_code.as_str()) {
                        capture.auto_for = None;
                        effects.push(Effect::AutoStop(capture.hub_session));
                    }
                }
                effects
            }
        }
    }

    /// A change of the speaker set of `meet_code` (stored only while it is recorded).
    fn speakers(
        &self,
        meet_code: &str,
        names: Vec<String>,
        at: u64,
        now_ms: u64,
        clock: ClockReading,
    ) -> Vec<Effect> {
        match self.attached() {
            Some((capture, meeting)) if meeting.meet_code == meet_code => {
                vec![Effect::SpeakerEvent {
                    session_id: capture.session_id.clone(),
                    offset_sec: speaker_offset(clock, now_ms, at),
                    names,
                }]
            }
            _ => Vec::new(),
        }
    }

    /// A recording started (from any origin). A current meeting is attached to it.
    pub fn capture_started(&mut self, capture: CaptureInfo) -> Vec<Effect> {
        self.capture = Some(capture);
        if !self.settings.enabled {
            return Vec::new();
        }
        match self.attached() {
            Some((capture, meeting)) => vec![Effect::UpsertMeeting(record_for(capture, meeting))],
            None => Vec::new(),
        }
    }

    /// The recording `hub_session` was finished, discarded or failed.
    pub fn capture_ended(&mut self, hub_session: SessionId) {
        if self
            .capture
            .as_ref()
            .is_some_and(|c| c.hub_session == hub_session)
        {
            self.capture = None;
        }
    }

    /// The automatic start waiting for the UI (taken once).
    pub fn take_auto_start(&mut self) -> Option<AutoStart> {
        if !(self.settings.enabled && self.settings.auto_record && self.settings.terms_accepted) {
            self.pending_auto_start = None;
            return None;
        }
        // The meeting may have ended before the UI ran.
        let pending = self.pending_auto_start.take()?;
        self.meeting
            .as_ref()
            .is_some_and(|m| m.meet_code == pending.meet_code)
            .then_some(pending)
    }

    /// Settings changed. Turning integration off forgets the meeting.
    pub fn set_settings(&mut self, settings: BridgeSettings) {
        self.settings = settings;
        if !settings.enabled {
            self.meeting = None;
            self.pending_auto_start = None;
        }
        if !settings.auto_record {
            self.pending_auto_start = None;
        }
    }

    /// What the extension shows.
    pub fn status(&self, clock: ClockReading) -> Status {
        self.status_at(clock, 0, None)
    }

    /// [`Self::status`] with the recording origin for the extension's elapsed time
    /// (see [`recording_since`]); `now_ms == 0` leaves it out.
    pub fn status_at(&self, clock: ClockReading, now_ms: u64, previous: Option<u64>) -> Status {
        let mut status = self.status_inner(clock);
        if now_ms > 0 {
            status.recording_since_ms = recording_since(clock, now_ms, previous);
        }
        status
    }

    fn status_inner(&self, clock: ClockReading) -> Status {
        Status {
            app_running: true,
            recording: clock.recording,
            auto_record_enabled: self.settings.enabled
                && self.settings.auto_record
                && self.settings.terms_accepted,
            reason: (!self.settings.terms_accepted).then_some(StatusReason::TermsNotAccepted),
            features: SUPPORTED_FEATURES.iter().map(|f| f.to_string()).collect(),
            recording_since_ms: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODE: &str = "abc-defg-hij";
    const NOW: u64 = 1_765_800_000_000;

    fn started(code: &str) -> ExtensionMessage {
        ExtensionMessage::MeetingStarted {
            meet_code: code.into(),
            title: Some("Sync".into()),
            url: format!("https://meet.google.com/{code}"),
            started_at: NOW,
        }
    }

    fn speaker(name: Option<&str>, at: u64) -> ExtensionMessage {
        ExtensionMessage::SpeakerChanged {
            meet_code: CODE.into(),
            name: name.map(str::to_string),
            at,
        }
    }

    fn ended() -> ExtensionMessage {
        ExtensionMessage::MeetingEnded {
            meet_code: CODE.into(),
            at: NOW + 1,
        }
    }

    fn idle() -> ClockReading {
        ClockReading::default()
    }

    fn running(secs: f64) -> ClockReading {
        ClockReading {
            useful_secs: secs,
            running: true,
            recording: true,
        }
    }

    fn capture(id: u64, auto_for: Option<&str>) -> CaptureInfo {
        CaptureInfo {
            hub_session: SessionId(id),
            session_id: format!("s{id}"),
            auto_for: auto_for.map(str::to_string),
        }
    }

    fn enabled(auto_record: bool) -> BridgeCore {
        BridgeCore::new(BridgeSettings {
            enabled: true,
            auto_record,
            terms_accepted: true,
        })
    }

    #[test]
    fn disabled_integration_is_inert() {
        let mut core = BridgeCore::new(BridgeSettings {
            enabled: false,
            auto_record: true,
            terms_accepted: true,
        });
        assert!(core.handle(started(CODE), NOW, idle()).is_empty());
        assert!(core.capture_started(capture(1, None)).is_empty());
        assert!(core
            .handle(speaker(Some("Ana"), NOW), NOW, running(3.0))
            .is_empty());
        assert!(core.handle(ended(), NOW, running(4.0)).is_empty());
        assert_eq!(core.take_auto_start(), None);
        assert!(core.meeting().is_none());
    }

    #[test]
    fn meeting_without_recording_stores_nothing() {
        let mut core = enabled(false);
        assert!(core.handle(started(CODE), NOW, idle()).is_empty());
        let participants = ExtensionMessage::Participants {
            meet_code: CODE.into(),
            names: vec!["Ana".into()],
        };
        assert!(core.handle(participants, NOW, idle()).is_empty());
        assert!(core
            .handle(speaker(Some("Ana"), NOW), NOW, idle())
            .is_empty());
        assert_eq!(core.take_auto_start(), None, "auto-record is off");
        assert_eq!(core.meeting().expect("current").participants, vec!["Ana"]);
    }

    #[test]
    fn manual_recording_attaches_and_is_never_stopped() {
        let mut core = enabled(true);
        core.handle(
            ExtensionMessage::Participants {
                meet_code: CODE.into(),
                names: vec!["early".into()],
            },
            NOW,
            idle(),
        );
        // Already recording when the call starts: no auto-start, the meeting attaches.
        core.capture_started(capture(1, None));
        let effects = core.handle(started(CODE), NOW, running(10.0));
        assert!(
            matches!(&effects[..], [Effect::UpsertMeeting(r)] if r.session_id == "s1" && r.meet_code == CODE)
        );
        let effects = core.handle(speaker(Some("Ana"), NOW - 500), NOW, running(10.0));
        assert_eq!(
            effects,
            vec![Effect::SpeakerEvent {
                session_id: "s1".into(),
                offset_sec: 9.5,
                names: vec!["Ana".into()]
            }]
        );
        let effects = core.handle(ended(), NOW, running(20.0));
        assert_eq!(
            effects,
            vec![Effect::MeetingEnded {
                session_id: "s1".into(),
                at_ms: NOW + 1
            }],
            "a manual recording is never finished by the bridge"
        );
    }

    #[test]
    fn auto_start_then_auto_stop_only_for_that_meeting() {
        let mut core = enabled(true);
        assert_eq!(
            core.handle(started(CODE), NOW, idle()),
            vec![Effect::RequestAutoStart]
        );
        let auto = core.take_auto_start().expect("pending");
        assert_eq!(auto.meet_code, CODE);
        assert_eq!(auto.title.as_deref(), Some("Sync"));
        assert_eq!(core.take_auto_start(), None, "taken once");
        let effects = core.capture_started(capture(7, Some(CODE)));
        assert!(matches!(&effects[..], [Effect::UpsertMeeting(r)] if r.session_id == "s7"));
        // Another meeting's end does nothing.
        let other_end = ExtensionMessage::MeetingEnded {
            meet_code: "zzz-zzzz-zzz".into(),
            at: NOW,
        };
        assert!(core.handle(other_end, NOW, running(5.0)).is_empty());
        let effects = core.handle(ended(), NOW, running(30.0));
        assert_eq!(
            effects,
            vec![
                Effect::MeetingEnded {
                    session_id: "s7".into(),
                    at_ms: NOW + 1
                },
                Effect::AutoStop(SessionId(7))
            ]
        );
        assert!(
            core.handle(ended(), NOW, running(30.0)).is_empty(),
            "only once"
        );
    }

    #[test]
    fn auto_start_is_dropped_when_the_meeting_ends_first_or_setting_turns_off() {
        let mut core = enabled(true);
        core.handle(started(CODE), NOW, idle());
        core.handle(ended(), NOW, idle());
        assert_eq!(core.take_auto_start(), None);
        core.handle(started(CODE), NOW, idle());
        core.set_settings(BridgeSettings {
            enabled: true,
            auto_record: false,
            terms_accepted: true,
        });
        assert_eq!(core.take_auto_start(), None);
        // A repeated start of the same meeting (page reload) does not ask again.
        let mut core = enabled(true);
        core.handle(started(CODE), NOW, idle());
        core.take_auto_start();
        assert!(core.handle(started(CODE), NOW, idle()).is_empty());
    }

    #[test]
    fn recording_in_progress_blocks_auto_start() {
        let mut core = enabled(true);
        assert!(core
            .handle(
                started(CODE),
                NOW,
                ClockReading {
                    recording: true,
                    ..idle()
                }
            )
            .is_empty());
    }

    #[test]
    fn capture_end_detaches() {
        let mut core = enabled(false);
        core.handle(started(CODE), NOW, idle());
        core.capture_started(capture(1, None));
        core.capture_ended(SessionId(2));
        assert!(core.capture().is_some(), "another session's end is ignored");
        core.capture_ended(SessionId(1));
        assert!(core
            .handle(speaker(Some("Ana"), NOW), NOW, idle())
            .is_empty());
    }

    #[test]
    fn speaker_offsets_subtract_bounded_latency() {
        assert_eq!(speaker_offset(running(10.0), NOW, NOW - 300), 9.7);
        assert_eq!(speaker_offset(running(10.0), NOW, NOW - 60_000), 8.0);
        assert_eq!(speaker_offset(running(10.0), NOW, NOW + 5_000), 10.0);
        assert_eq!(speaker_offset(running(0.5), NOW, NOW - 2_000), 0.0);
        let paused = ClockReading {
            useful_secs: 42.0,
            running: false,
            recording: true,
        };
        assert_eq!(speaker_offset(paused, NOW, NOW - 1_000), 42.0);
    }

    #[test]
    fn speaker_sets_and_the_legacy_single_speaker_give_the_same_events() {
        let mut core = enabled(false);
        core.handle(started(CODE), NOW, idle());
        core.capture_started(capture(1, None));
        let set = ExtensionMessage::SpeakersChanged {
            meet_code: CODE.into(),
            names: vec!["Ana".into(), "Luis".into()],
            at: NOW,
        };
        assert_eq!(
            core.handle(set, NOW, running(4.0)),
            vec![Effect::SpeakerEvent {
                session_id: "s1".into(),
                offset_sec: 4.0,
                names: vec!["Ana".into(), "Luis".into()]
            }]
        );
        let nobody = ExtensionMessage::SpeakersChanged {
            meet_code: CODE.into(),
            names: vec![],
            at: NOW,
        };
        assert!(matches!(
            &core.handle(nobody, NOW, running(5.0))[..],
            [Effect::SpeakerEvent { names, .. }] if names.is_empty()
        ));
        // Legacy `speaker_changed` from extension 0.1.0: a one-name set, or nobody.
        assert!(matches!(
            &core.handle(speaker(None, NOW), NOW, running(6.0))[..],
            [Effect::SpeakerEvent { names, .. }] if names.is_empty()
        ));
        // Another meeting's speakers are ignored.
        let other = ExtensionMessage::SpeakersChanged {
            meet_code: "zzz-zzzz-zzz".into(),
            names: vec!["X".into()],
            at: NOW,
        };
        assert!(core.handle(other, NOW, running(7.0)).is_empty());
    }

    #[test]
    fn your_own_name_is_kept_with_the_meeting_and_stored_with_the_capture() {
        let me = |code: &str, name: &str| ExtensionMessage::SelfIdentified {
            meet_code: code.into(),
            name: name.into(),
        };
        let mut core = enabled(false);
        assert!(
            core.handle(me(CODE, "Gus"), NOW, idle()).is_empty(),
            "no meeting yet"
        );
        core.handle(started(CODE), NOW, idle());
        // Known before the recording starts: stored when it attaches.
        assert!(core.handle(me(CODE, "Gus"), NOW, idle()).is_empty());
        let effects = core.capture_started(capture(1, None));
        assert!(
            matches!(&effects[..], [Effect::UpsertMeeting(r)] if r.self_name.as_deref() == Some("Gus"))
        );
        // A page reload restarts the same meeting and keeps the name.
        let effects = core.handle(started(CODE), NOW, running(1.0));
        assert!(
            matches!(&effects[..], [Effect::UpsertMeeting(r)] if r.self_name.as_deref() == Some("Gus"))
        );
        // Learned while recording: stored right away.
        assert_eq!(
            core.handle(me(CODE, "Gustavo"), NOW, running(2.0)),
            vec![Effect::SetSelfName {
                session_id: "s1".into(),
                name: "Gustavo".into()
            }]
        );
        assert!(core
            .handle(me("zzz-zzzz-zzz", "X"), NOW, running(2.0))
            .is_empty());
    }

    #[test]
    fn status_advertises_the_optional_messages() {
        let status = enabled(false).status(idle());
        assert_eq!(
            status.features,
            vec![
                "self_identified".to_string(),
                "speakers_changed".to_string(),
                "consent_notice_sent".to_string(),
                "moment_marked".to_string(),
                "presentation_changed".to_string()
            ]
        );
    }

    #[test]
    fn consent_notices_are_stored_only_while_that_meeting_is_recorded() {
        let notice = |code: &str, at: u64| ExtensionMessage::ConsentNoticeSent {
            meet_code: code.into(),
            sent_at: at,
            participants: vec!["Ana".into(), "Luis".into()],
        };
        let mut core = enabled(false);
        assert!(
            core.handle(notice(CODE, NOW), NOW, idle()).is_empty(),
            "no meeting yet"
        );
        core.handle(started(CODE), NOW, idle());
        assert!(
            core.handle(notice(CODE, NOW), NOW, idle()).is_empty(),
            "not recording: nothing to attach it to"
        );
        core.capture_started(capture(1, None));
        assert_eq!(
            core.handle(notice(CODE, NOW + 5), NOW + 6, running(3.0)),
            vec![Effect::ConsentNoticeSent {
                session_id: "s1".into(),
                sent_at_ms: NOW + 5,
                participants: vec!["Ana".into(), "Luis".into()],
            }]
        );
        assert!(core
            .handle(notice("zzz-zzzz-zzz", NOW), NOW, running(4.0))
            .is_empty());
        core.capture_ended(SessionId(1));
        assert!(core.handle(notice(CODE, NOW), NOW, idle()).is_empty());
    }

    #[test]
    fn meet_marks_become_recording_offsets_only_while_that_meeting_is_recorded() {
        let mark = |code: &str, at: u64| ExtensionMessage::MomentMarked {
            meet_code: code.into(),
            at_ms: at,
            kind: MomentKind::Decision,
        };
        let mut core = enabled(false);
        assert!(
            core.handle(mark(CODE, NOW), NOW, idle()).is_empty(),
            "no meeting"
        );
        core.handle(started(CODE), NOW, idle());
        assert!(
            core.handle(mark(CODE, NOW), NOW, idle()).is_empty(),
            "not recording"
        );
        core.capture_started(capture(1, None));
        // Marked 500 ms before it arrived, 60 s into the recording.
        assert_eq!(
            core.handle(mark(CODE, NOW - 500), NOW, running(60.0)),
            vec![Effect::MomentMarked {
                session_id: "s1".into(),
                offset_sec: 59.5,
                kind: MomentKind::Decision,
            }]
        );
        // A skewed browser clock is bounded; a paused recording keeps its position.
        assert_eq!(
            core.handle(mark(CODE, NOW - 60_000), NOW, running(60.0)),
            vec![Effect::MomentMarked {
                session_id: "s1".into(),
                offset_sec: 58.0,
                kind: MomentKind::Decision,
            }]
        );
        let paused = ClockReading {
            useful_secs: 42.0,
            running: false,
            recording: true,
        };
        assert_eq!(
            core.handle(mark(CODE, NOW - 500), NOW, paused),
            vec![Effect::MomentMarked {
                session_id: "s1".into(),
                offset_sec: 42.0,
                kind: MomentKind::Decision,
            }]
        );
        assert!(core
            .handle(mark("zzz-zzzz-zzz", NOW), NOW, running(61.0))
            .is_empty());
        core.capture_ended(SessionId(1));
        assert!(core.handle(mark(CODE, NOW), NOW, idle()).is_empty());
    }

    #[test]
    fn presentation_changes_are_stored_only_while_that_meeting_is_recorded() {
        let change =
            |presenting: bool, presenter: Option<&str>| ExtensionMessage::PresentationChanged {
                meet_code: CODE.into(),
                at_ms: NOW,
                presenting,
                presenter: presenter.map(str::to_string),
            };
        let mut core = enabled(false);
        core.handle(started(CODE), NOW, idle());
        assert!(core
            .handle(change(true, Some("Ana")), NOW, idle())
            .is_empty());
        core.capture_started(capture(2, None));
        assert_eq!(
            core.handle(change(true, Some("Ana")), NOW + 1_000, running(10.0)),
            vec![Effect::PresentationChanged {
                session_id: "s2".into(),
                offset_sec: 9.0,
                presenting: true,
                presenter: Some("Ana".into()),
            }]
        );
        assert_eq!(
            core.handle(change(false, None), NOW, running(20.0)),
            vec![Effect::PresentationChanged {
                session_id: "s2".into(),
                offset_sec: 20.0,
                presenting: false,
                presenter: None,
            }]
        );
        let mut off = BridgeCore::new(BridgeSettings::default());
        assert!(off
            .handle(change(false, None), NOW, running(1.0))
            .is_empty());
    }

    #[test]
    fn recording_since_is_stable_while_the_clock_runs() {
        let running = ClockReading {
            useful_secs: 754.0,
            running: true,
            recording: true,
        };
        assert_eq!(recording_since(running, NOW, None), Some(NOW - 754_000));
        // Small sampling jitter keeps the previous value (no status churn).
        let jitter = ClockReading {
            useful_secs: 754.9,
            ..running
        };
        assert_eq!(
            recording_since(jitter, NOW + 300, Some(NOW - 754_000)),
            Some(NOW - 754_000)
        );
        // After a pause the origin moves forward by the paused time.
        assert_eq!(
            recording_since(running, NOW + 60_000, Some(NOW - 754_000)),
            Some(NOW + 60_000 - 754_000)
        );
        // Paused or idle: unknown (the panel shows "Recording" without a time).
        let paused = ClockReading {
            running: false,
            ..running
        };
        assert_eq!(recording_since(paused, NOW, Some(NOW - 754_000)), None);
        assert_eq!(recording_since(idle(), NOW, None), None);
        // Never before the epoch or zero.
        let long = ClockReading {
            useful_secs: 1e12,
            ..running
        };
        assert_eq!(recording_since(long, NOW, None), None);
    }

    #[test]
    fn without_accepted_terms_auto_start_is_ignored_and_the_status_says_why() {
        let mut core = BridgeCore::new(BridgeSettings {
            enabled: true,
            auto_record: true,
            terms_accepted: false,
        });
        assert!(
            !core
                .handle(started(CODE), NOW, idle())
                .contains(&Effect::RequestAutoStart),
            "no automatic start before the terms are accepted"
        );
        assert_eq!(core.take_auto_start(), None);
        let status = core.status(idle());
        assert_eq!(status.reason, Some(StatusReason::TermsNotAccepted));
        assert!(!status.auto_record_enabled);
        assert!(status.app_running);
        // Accepting them restores the normal behaviour.
        core.set_settings(BridgeSettings {
            enabled: true,
            auto_record: true,
            terms_accepted: true,
        });
        assert_eq!(core.status(idle()).reason, None);
        core.handle(ended(), NOW, idle());
        assert_eq!(
            core.handle(started(CODE), NOW, idle()),
            vec![Effect::RequestAutoStart]
        );
    }

    #[test]
    fn status_reflects_settings_and_clock() {
        let core = enabled(true);
        let status = core.status(running(1.0));
        assert!(status.app_running && status.recording && status.auto_record_enabled);
        assert_eq!(status.reason, None);
        let core = enabled(false);
        assert!(!core.status(idle()).auto_record_enabled);
    }
}
