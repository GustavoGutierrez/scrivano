//! Voices of a recording (spec §7 "Voces"). A segment's `speaker_label` is a voice key
//! — the capture channel ("Micrófono", "Sistema") or a manual group ("Voz 1", "Voz 2",
//! "Sin identificar") — never a biometric identity. People can give each key a name per
//! recording ("Yo" for the microphone, a colleague's name for the system voice) and move
//! a segment to another voice by hand.
//!
//! Keys and the suggested alias are stored in the database in Spanish (they are data, and
//! part of what the AI reads); [`display_voice_name`] translates them when shown.

use std::collections::{BTreeMap, HashMap};

use rusqlite::{params, Connection, Result};

use crate::database::{bump_revision, TranscriptSegment};

pub const MIC: &str = "Micrófono"; // i18n-ignore
pub const SYSTEM: &str = "Sistema"; // i18n-ignore
pub const VOICE_1: &str = "Voz 1"; // i18n-ignore
pub const VOICE_2: &str = "Voz 2"; // i18n-ignore
pub const UNKNOWN: &str = "Sin identificar"; // i18n-ignore

/// Alias suggested for the microphone of a personal computer.
pub const ME: &str = "Yo"; // i18n-ignore

/// Keys offered when moving a segment to another voice.
pub const MANUAL_KEYS: [&str; 5] = [MIC, SYSTEM, VOICE_1, VOICE_2, UNKNOWN];

/// A voice key or name as shown in the interface: the stored defaults (the channel keys,
/// the manual groups and the suggested alias [`ME`]) are translated to the active
/// language; any other name (one the person typed) is shown as stored.
pub fn display_voice_name(name: &str) -> &str {
    match name {
        MIC => tr!(es: "Micrófono", en: "Microphone"),
        SYSTEM => tr!(es: "Sistema", en: "System audio"),
        VOICE_1 => tr!(es: "Voz 1", en: "Voice 1"),
        VOICE_2 => tr!(es: "Voz 2", en: "Voice 2"),
        UNKNOWN => tr!(es: "Sin identificar", en: "Unidentified"),
        ME => tr!(es: "Yo", en: "Me"),
        other => other,
    }
}

/// Names given to voice keys in one recording.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VoiceNames(HashMap<String, String>);

impl VoiceNames {
    /// The name to show for a voice key (its alias, or the key itself).
    pub fn display<'a>(&'a self, key: &'a str) -> &'a str {
        self.0.get(key).map(String::as_str).unwrap_or(key)
    }

    /// Name for a segment (`None` for legacy single-track segments without a voice).
    pub fn of_segment<'a>(&'a self, segment: &'a TranscriptSegment) -> Option<&'a str> {
        segment
            .speaker_label
            .as_deref()
            .filter(|k| !k.trim().is_empty())
            .map(|k| self.display(k))
    }

    /// [`display`](Self::display) translated for the interface ([`display_voice_name`]).
    /// Use `display` for what the AI reads or what is stored.
    pub fn display_label<'a>(&'a self, key: &'a str) -> &'a str {
        display_voice_name(self.display(key))
    }

    /// [`of_segment`](Self::of_segment) translated for the interface.
    pub fn label_of_segment<'a>(&'a self, segment: &'a TranscriptSegment) -> Option<&'a str> {
        self.of_segment(segment).map(display_voice_name)
    }

    pub fn alias(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }
}

pub fn load(conn: &Connection, recording_id: i64) -> Result<VoiceNames> {
    let mut stmt = conn
        .prepare("SELECT voice_key, display_name FROM recording_voices WHERE recording_id = ?1")?;
    let rows = stmt.query_map(params![recording_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(VoiceNames(rows.collect::<Result<HashMap<_, _>>>()?))
}

/// Names a voice in a recording (blank or equal to the key removes the name). Names are
/// part of what the AI reads, so results made before become stale.
pub fn rename(conn: &Connection, recording_id: i64, key: &str, name: Option<&str>) -> Result<()> {
    let name = name.map(str::trim).filter(|n| !n.is_empty() && *n != key);
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Deferred)?;
    let previous: Option<String> = tx
        .query_row(
            "SELECT display_name FROM recording_voices WHERE recording_id = ?1 AND voice_key = ?2",
            params![recording_id, key],
            |row| row.get(0),
        )
        .ok();
    if previous.as_deref() == name {
        return tx.commit();
    }
    match name {
        Some(name) => tx.execute(
            "INSERT INTO recording_voices (recording_id, voice_key, display_name)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(recording_id, voice_key) DO UPDATE SET display_name = excluded.display_name",
            params![recording_id, key, name],
        )?,
        None => tx.execute(
            "DELETE FROM recording_voices WHERE recording_id = ?1 AND voice_key = ?2",
            params![recording_id, key],
        )?,
    };
    bump_revision(&tx, recording_id)?;
    tx.commit()
}

/// Voice keys used by a recording's segments, in order of first appearance, with how
/// many segments each has.
pub fn keys_in_use(segments: &[TranscriptSegment]) -> Vec<(String, usize)> {
    let mut order: Vec<String> = Vec::new();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for key in segments
        .iter()
        .filter_map(|s| s.speaker_label.as_deref())
        .filter(|k| !k.trim().is_empty())
    {
        if !counts.contains_key(key) {
            order.push(key.to_string());
        }
        *counts.entry(key.to_string()).or_default() += 1;
    }
    order
        .into_iter()
        .map(|k| {
            let n = counts.get(&k).copied().unwrap_or(0);
            (k, n)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::{Database, NewRecording};
    use crate::notebook::artifacts::{self, NewArtifact};
    use crate::notebook::model::ArtifactKind;

    fn setup() -> (tempfile::TempDir, Database, i64) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("r.db")).expect("open");
        let id = db
            .insert_recording(NewRecording {
                filename: "a.txt",
                filepath: "/r/a.txt",
                created_at: "2026-10-20 10:00:00",
                duration_secs: 60.0,
                ollama_used: false,
                ollama_model: None,
                title: None,
                tags: None,
            })
            .expect("recording");
        (dir, db, id)
    }

    #[test]
    fn names_are_per_recording_and_blank_restores_the_key() {
        let (_d, db, rid) = setup();
        rename(db.conn(), rid, MIC, Some(" Yo ")).expect("rename");
        rename(db.conn(), rid, SYSTEM, Some("Laura")).expect("rename");
        let names = load(db.conn(), rid).expect("load");
        assert_eq!(names.display(MIC), "Yo");
        assert_eq!(names.display(SYSTEM), "Laura");
        assert_eq!(names.display(VOICE_1), VOICE_1);
        assert_eq!(load(db.conn(), rid + 1).expect("other").display(MIC), MIC);
        rename(db.conn(), rid, SYSTEM, Some("  ")).expect("clear");
        assert_eq!(load(db.conn(), rid).expect("load").display(SYSTEM), SYSTEM);
    }

    #[test]
    fn renaming_or_moving_a_segment_makes_ai_results_stale() {
        let (_d, db, rid) = setup();
        let seg = db
            .insert_track_segment(rid, 0.0, 1.0, "hola", "system", SYSTEM)
            .expect("seg");
        let json = serde_json::json!({"tasks": []});
        artifacts::insert(
            db.conn(),
            &NewArtifact {
                recording_id: Some(rid),
                project: None,
                kind: ArtifactKind::Tasks,
                json: &json,
                valid: true,
                issues: &[],
                warnings: &[],
                model: "m",
                template_version: 1,
                transcript_revision: 0,
                job_id: None,
            },
        )
        .expect("artifact");
        rename(db.conn(), rid, SYSTEM, Some("Laura")).expect("rename");
        let stale = |db: &Database| {
            artifacts::latest(db.conn(), rid, ArtifactKind::Tasks)
                .expect("q")
                .expect("row")
                .stale
        };
        assert!(stale(&db));
        let rev = db.transcript_revision(rid).expect("rev");
        db.set_segment_speaker(seg, VOICE_2).expect("move");
        assert_eq!(db.transcript_revision(rid).expect("rev"), rev + 1);
        db.set_segment_speaker(seg, VOICE_2).expect("same voice");
        assert_eq!(db.transcript_revision(rid).expect("rev"), rev + 1, "no-op");
        let segments = db.get_segments_by_recording(rid).expect("segments");
        assert_eq!(keys_in_use(&segments), vec![(VOICE_2.to_string(), 1)]);
    }

    #[test]
    fn stored_defaults_are_translated_only_when_shown() {
        use crate::i18n::{with_lang, Lang};
        let mut names = VoiceNames::default();
        names.0.insert(MIC.to_string(), ME.to_string());
        names.0.insert(SYSTEM.to_string(), "Laura".to_string());
        with_lang(Lang::En, || {
            assert_eq!(names.display_label(MIC), "Me");
            assert_eq!(names.display(MIC), "Yo", "stored value unchanged");
            assert_eq!(names.display_label(SYSTEM), "Laura");
            assert_eq!(names.display_label(VOICE_1), "Voice 1");
            assert_eq!(display_voice_name(UNKNOWN), "Unidentified");
        });
        with_lang(Lang::Es, || {
            assert_eq!(names.display_label(MIC), "Yo");
            assert_eq!(display_voice_name(SYSTEM), "Sistema");
        });
    }
}
