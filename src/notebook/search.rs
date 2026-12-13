//! Full-text search over transcript segments (spec §8): FTS5 with bm25 ranking, scope
//! filters applied in SQL before anything is read (trash and out-of-scope meetings never
//! leave the database), and retrieval of neighbouring segments for questions.

use std::collections::BTreeSet;

use rusqlite::{params_from_iter, Connection, Result};

use super::schema::has_segment_search;
use super::text::{fts_match_expression, query_terms, snippet};
use crate::database::{segment_from_row, TranscriptSegment, SEGMENT_COLUMNS};
use crate::recording_filter::same_category;

/// Which meetings a search or a question may use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// Only the open recording (default for "Pregunta a esta reunión…").
    Recording(i64),
    /// Recordings of the same category ("proyecto").
    Project(String),
    /// The whole library (never the trash).
    Library,
}

/// Recordings outside the trash that `scope` covers.
pub fn recordings_in_scope(conn: &Connection, scope: &Scope) -> Result<Vec<i64>> {
    let mut stmt = conn.prepare(
        "SELECT id, category FROM recordings WHERE deleted_at IS NULL ORDER BY created_at, id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?))
    })?;
    let mut ids = Vec::new();
    for row in rows {
        let (id, category) = row?;
        let keep = match scope {
            Scope::Recording(only) => id == *only,
            Scope::Project(project) => category
                .as_deref()
                .is_some_and(|c| same_category(c, project)),
            Scope::Library => true,
        };
        if keep {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// A matching segment.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub segment: TranscriptSegment,
    /// bm25 score (lower is better); 0 for the fallback search.
    pub rank: f64,
}

fn id_list(ids: &[i64]) -> String {
    vec!["?"; ids.len()].join(", ")
}

/// Best matching segments of the recordings in `scope`, best first.
pub fn search_segments(
    conn: &Connection,
    query: &str,
    scope: &Scope,
    limit: usize,
) -> Result<Vec<Hit>> {
    let ids = recordings_in_scope(conn, scope)?;
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let Some(expression) = fts_match_expression(query) else {
        return Ok(Vec::new());
    };
    if !has_segment_search(conn) {
        return fallback_search(conn, query, &ids, limit);
    }
    let sql = format!(
        "SELECT {cols}, bm25(segment_search) AS rank
         FROM segment_search
         JOIN transcript_segments s ON s.id = segment_search.rowid
         JOIN recordings r ON r.id = s.recording_id
         WHERE segment_search MATCH ?1 AND r.deleted_at IS NULL
           AND s.recording_id IN ({list})
         ORDER BY rank LIMIT {limit}",
        cols = prefixed_columns("s"),
        list = id_list(&ids),
    );
    let mut values: Vec<rusqlite::types::Value> = vec![expression.into()];
    values.extend(ids.iter().map(|id| rusqlite::types::Value::Integer(*id)));
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(values), |row| {
        Ok(Hit {
            segment: segment_from_row(row)?,
            rank: row.get(9)?,
        })
    })?;
    rows.collect()
}

fn prefixed_columns(alias: &str) -> String {
    SEGMENT_COLUMNS
        .split(", ")
        .map(|c| format!("{alias}.{c}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Without FTS5: every term must appear (accent- and case-insensitive).
fn fallback_search(conn: &Connection, query: &str, ids: &[i64], limit: usize) -> Result<Vec<Hit>> {
    let terms = query_terms(query);
    let mut stmt = conn.prepare(&format!(
        "SELECT {SEGMENT_COLUMNS} FROM transcript_segments WHERE recording_id IN ({})
         ORDER BY recording_id, start_sec",
        id_list(ids)
    ))?;
    let rows = stmt.query_map(params_from_iter(ids.iter()), segment_from_row)?;
    let mut hits = Vec::new();
    for row in rows {
        let segment = row?;
        let folded = super::text::normalize_for_match(segment.display_text());
        if terms.iter().any(|t| folded.split(' ').any(|w| w == t)) {
            hits.push(Hit { segment, rank: 0.0 });
            if hits.len() >= limit {
                break;
            }
        }
    }
    Ok(hits)
}

/// One recording found by its transcript (library search).
#[derive(Debug, Clone, PartialEq)]
pub struct LibraryHit {
    pub recording_id: i64,
    pub segment_id: i64,
    pub start_sec: f64,
    pub snippet: String,
}

/// Best transcript match of each recording in the library (for Ctrl+K).
pub fn library_matches(conn: &Connection, query: &str, limit: usize) -> Result<Vec<LibraryHit>> {
    let terms = query_terms(query);
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for hit in search_segments(conn, query, &Scope::Library, limit * 8)? {
        if !seen.insert(hit.segment.recording_id) {
            continue;
        }
        out.push(LibraryHit {
            recording_id: hit.segment.recording_id,
            segment_id: hit.segment.id,
            start_sec: hit.segment.start_sec,
            snippet: snippet(hit.segment.display_text(), &terms, 90),
        });
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

/// A segment chosen as context for a question.
#[derive(Debug, Clone, PartialEq)]
pub struct ContextSegment {
    pub segment: TranscriptSegment,
    /// `true` when it matched the question (neighbours are `false`).
    pub matched: bool,
}

/// Matching segments plus one neighbour on each side, without duplicates, grouped by
/// recording in time order, and cut to `max_chars` of text (best matches first).
pub fn retrieve_context(
    conn: &Connection,
    query: &str,
    scope: &Scope,
    max_hits: usize,
    max_chars: usize,
) -> Result<Vec<ContextSegment>> {
    let hits = search_segments(conn, query, scope, max_hits)?;
    let mut chosen: Vec<ContextSegment> = Vec::new();
    let mut used = 0;
    for hit in hits {
        let neighbours = neighbours_of(conn, &hit.segment)?;
        let group_len: usize = neighbours
            .iter()
            .filter(|n| !chosen.iter().any(|c| c.segment.id == n.id))
            .map(|n| n.display_text().chars().count())
            .sum();
        if used + group_len > max_chars && !chosen.is_empty() {
            break;
        }
        used += group_len;
        for segment in neighbours {
            let matched = segment.id == hit.segment.id;
            match chosen.iter_mut().find(|c| c.segment.id == segment.id) {
                Some(existing) => existing.matched |= matched,
                None => chosen.push(ContextSegment { segment, matched }),
            }
        }
    }
    // Questions that name nothing said word for word ("¿de qué se habló?") still need
    // the meeting: fill the rest of the budget with whole stretches of transcript, the
    // newest meetings first, in spoken order.
    let mut order = recordings_in_scope(conn, scope)?;
    order.reverse();
    'fill: for recording_id in order {
        for segment in segments_of(conn, recording_id)? {
            if chosen.iter().any(|c| c.segment.id == segment.id) {
                continue;
            }
            let len = segment.display_text().chars().count();
            if used + len > max_chars {
                break 'fill;
            }
            used += len;
            chosen.push(ContextSegment {
                segment,
                matched: false,
            });
        }
    }
    chosen.sort_by(|a, b| {
        a.segment
            .recording_id
            .cmp(&b.segment.recording_id)
            .then(a.segment.start_sec.total_cmp(&b.segment.start_sec))
            .then(a.segment.id.cmp(&b.segment.id))
    });
    Ok(chosen)
}

/// Every segment of a recording, in spoken order.
fn segments_of(conn: &Connection, recording_id: i64) -> Result<Vec<TranscriptSegment>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {SEGMENT_COLUMNS} FROM transcript_segments WHERE recording_id = ?1
         ORDER BY start_sec, id"
    ))?;
    let all = stmt
        .query_map([recording_id], segment_from_row)?
        .collect::<Result<_>>()?;
    Ok(all)
}

/// The segment and the ones right before and after it in the same recording.
fn neighbours_of(conn: &Connection, segment: &TranscriptSegment) -> Result<Vec<TranscriptSegment>> {
    let all = segments_of(conn, segment.recording_id)?;
    let Some(index) = all.iter().position(|s| s.id == segment.id) else {
        return Ok(vec![segment.clone()]);
    };
    let start = index.saturating_sub(1);
    let end = (index + 2).min(all.len());
    Ok(all[start..end].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::{Database, NewRecording};

    pub(crate) fn recording(db: &Database, title: &str, category: Option<&str>) -> i64 {
        let id = db
            .insert_recording(NewRecording {
                filename: "a.txt",
                filepath: "/r/a.txt",
                created_at: "2026-10-20 10:00:00",
                duration_secs: 60.0,
                ollama_used: false,
                ollama_model: None,
                title: Some(title),
                tags: None,
            })
            .expect("recording");
        db.set_recording_category(id, category).expect("category");
        id
    }

    fn library() -> (tempfile::TempDir, Database, i64, i64, i64) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("r.db")).expect("open");
        let alpha = recording(&db, "Alfa 1", Some("Proyecto Alfa"));
        let beta = recording(&db, "Beta 1", Some("Proyecto Beta"));
        let trashed = recording(&db, "Alfa vieja", Some("Proyecto Alfa"));
        for (i, text) in [
            "Buenos días a todos.",
            "El presupuesto de Alfa es de diez mil.",
            "Laura revisa la versión.",
            "Cerramos.",
        ]
        .iter()
        .enumerate()
        {
            db.insert_segment(alpha, i as f64 * 5.0, i as f64 * 5.0 + 4.0, text)
                .expect("seg");
        }
        db.insert_segment(beta, 0.0, 4.0, "El presupuesto de Beta es secreto.")
            .expect("seg");
        db.insert_segment(trashed, 0.0, 4.0, "Presupuesto antiguo en la papelera.")
            .expect("seg");
        db.move_to_trash(&[trashed]).expect("trash");
        (dir, db, alpha, beta, trashed)
    }

    #[test]
    fn scopes_never_mix_projects_and_never_include_the_trash() {
        let (_d, db, alpha, beta, _t) = library();
        let in_project = search_segments(
            db.conn(),
            "presupuesto",
            &Scope::Project("proyecto alfa".into()),
            10,
        )
        .expect("search");
        assert_eq!(in_project.len(), 1);
        assert_eq!(in_project[0].segment.recording_id, alpha);
        let everywhere =
            search_segments(db.conn(), "presupuesto", &Scope::Library, 10).expect("search");
        let recs: BTreeSet<i64> = everywhere.iter().map(|h| h.segment.recording_id).collect();
        assert_eq!(recs, BTreeSet::from([alpha, beta]));
        let only_beta =
            search_segments(db.conn(), "presupuesto", &Scope::Recording(beta), 10).expect("search");
        assert_eq!(only_beta.len(), 1);
    }

    #[test]
    fn search_is_accent_insensitive_and_ranked() {
        let (_d, db, alpha, _b, _t) = library();
        let hits = search_segments(db.conn(), "VERSION de laura", &Scope::Recording(alpha), 10)
            .expect("search");
        assert_eq!(hits[0].segment.display_text(), "Laura revisa la versión.");
        assert!(search_segments(db.conn(), "¿?", &Scope::Library, 10)
            .expect("search")
            .is_empty());
    }

    #[test]
    fn context_adds_neighbours_once_and_respects_the_limit() {
        let (_d, db, alpha, _b, _t) = library();
        let context = retrieve_context(
            db.conn(),
            "presupuesto laura",
            &Scope::Recording(alpha),
            8,
            10_000,
        )
        .expect("context");
        let texts: Vec<&str> = context.iter().map(|c| c.segment.display_text()).collect();
        assert_eq!(
            texts,
            vec![
                "Buenos días a todos.",
                "El presupuesto de Alfa es de diez mil.",
                "Laura revisa la versión.",
                "Cerramos."
            ]
        );
        assert_eq!(context.iter().filter(|c| c.matched).count(), 2);
        let small = retrieve_context(
            db.conn(),
            "presupuesto laura",
            &Scope::Recording(alpha),
            8,
            10,
        )
        .expect("context");
        assert_eq!(small.len(), 3, "only the best match and its neighbours fit");
    }

    #[test]
    fn a_general_question_about_one_meeting_gets_its_whole_transcript() {
        let (_d, db, alpha, _b, _t) = library();
        // Every word is a stopword: no keyword hit at all.
        let context = retrieve_context(
            db.conn(),
            "¿De qué se habló en esta reunión?",
            &Scope::Recording(alpha),
            8,
            10_000,
        )
        .expect("context");
        let texts: Vec<&str> = context.iter().map(|c| c.segment.display_text()).collect();
        assert_eq!(
            texts,
            vec![
                "Buenos días a todos.",
                "El presupuesto de Alfa es de diez mil.",
                "Laura revisa la versión.",
                "Cerramos."
            ]
        );
        assert!(context.iter().all(|c| !c.matched));
    }

    #[test]
    fn keyword_hits_come_first_and_the_rest_fills_the_budget_in_order() {
        let (_d, db, alpha, _b, _t) = library();
        // The "Laura" group (3 segments, 71 chars) leaves room for "Buenos días a todos.".
        let context = retrieve_context(db.conn(), "laura", &Scope::Recording(alpha), 8, 100)
            .expect("context");
        let texts: Vec<&str> = context.iter().map(|c| c.segment.display_text()).collect();
        assert_eq!(
            texts,
            vec![
                "Buenos días a todos.",
                "El presupuesto de Alfa es de diez mil.",
                "Laura revisa la versión.",
                "Cerramos."
            ]
        );
        assert_eq!(context.iter().filter(|c| c.matched).count(), 1);
        // Too little room for the rest: only the hit and its neighbours.
        let tight =
            retrieve_context(db.conn(), "laura", &Scope::Recording(alpha), 8, 80).expect("context");
        assert_eq!(tight.len(), 3);
    }

    #[test]
    fn without_hits_the_library_falls_back_to_the_newest_meetings() {
        let (_d, db, _alpha, beta, _t) = library();
        let context = retrieve_context(db.conn(), "¿Qué se decidió?", &Scope::Library, 8, 40)
            .expect("context");
        assert!(!context.is_empty());
        assert!(context.iter().all(|c| c.segment.recording_id == beta));
    }

    #[test]
    fn plural_and_longer_forms_of_a_word_match() {
        let (_d, db, alpha, _b, _t) = library();
        let hits = search_segments(db.conn(), "presupuestos", &Scope::Recording(alpha), 10)
            .expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(
            hits[0].segment.display_text(),
            "El presupuesto de Alfa es de diez mil."
        );
    }

    #[test]
    fn library_matches_give_one_snippet_per_recording() {
        let (_d, db, alpha, beta, _t) = library();
        let hits = library_matches(db.conn(), "presupuesto", 10).expect("matches");
        assert_eq!(hits.len(), 2);
        assert!(hits
            .iter()
            .any(|h| h.recording_id == alpha && h.snippet.contains("Alfa")));
        assert!(hits
            .iter()
            .any(|h| h.recording_id == beta && (h.start_sec - 0.0).abs() < 1e-9));
    }
}
