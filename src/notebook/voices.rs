//! Voices of a recording (spec §7 "Voces"). A segment's `speaker_label` is a voice key
//! — the capture channel ("Micrófono", "Sistema") or a manual group ("Voz 1", "Voz 2",
//! "Sin identificar") — never a biometric identity. People can give each key a name per
//! recording ("Yo" for the microphone, a colleague's name for the system voice) and move
//! a segment to another voice by hand.

use std::collections::{BTreeMap, HashMap};

use rusqlite::{params, Connection, Result};

use crate::database::{bump_revision, TranscriptSegment};

pub const MIC: &str = "Micrófono";
pub const SYSTEM: &str = "Sistema";
pub const VOICE_1: &str = "Voz 1";
pub const VOICE_2: &str = "Voz 2";
pub const UNKNOWN: &str = "Sin identificar";

/// Alias suggested for the microphone of a personal computer.
pub const ME: &str = "Yo";

/// Keys offered when moving a segment to another voice.
pub const MANUAL_KEYS: [&str; 5] = [MIC, SYSTEM, VOICE_1, VOICE_2, UNKNOWN];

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
}
