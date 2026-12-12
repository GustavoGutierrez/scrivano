//! Editable prompts per AI result (Ajustes → Prompts): the instructions ("system") and
//! the message template ("user") of each kind, with version history and "Restaurar
//! original".
//!
//! Instructions and data stay separate: the transcript only enters through the
//! `{fragmentos}` variable of the message, which must appear exactly once, and the
//! fixed data rules (prompt-injection resistance, literal quotes, existing ids) are
//! always appended by the app — they are not editable.
//!
//! Every saved change creates a new template version. Results made with an older
//! version are marked stale (kept as previous versions, like after editing the text).

use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use super::extract::instructions;
use super::model::ArtifactKind;

/// Variable that carries the transcript (required in the message template).
pub const VAR_FRAGMENTS: &str = "fragmentos";

/// Variables the templates may use, with their description.
pub const VARIABLES: [(&str, &str); 3] = [
    (
        VAR_FRAGMENTS,
        "La transcripción (obligatoria en el mensaje)",
    ),
    ("titulo", "El título de la grabación"),
    ("idioma", "El idioma de la reunión"),
];

/// Kinds whose prompts can be edited.
pub const EDITABLE: [ArtifactKind; 5] = ArtifactKind::PER_RECORDING;

/// Versions kept per kind (older ones are dropped).
pub const HISTORY_LIMIT: usize = 20;

/// Longest instructions accepted.
pub const MAX_PROMPT_CHARS: usize = 6_000;

/// The two editable parts of a prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptText {
    /// Instructions for the model.
    pub system: String,
    /// Message template; `{fragmentos}` is replaced by the transcript as JSON.
    pub user: String,
}

impl PromptText {
    /// What Scrivano ships with.
    pub fn original(kind: ArtifactKind) -> Self {
        Self {
            system: instructions(kind).to_string(),
            user: format!("{{{VAR_FRAGMENTS}}}"),
        }
    }
}

/// One saved version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptVersion {
    /// Template version (the original is 1).
    pub version: i64,
    /// Local date and time of the save ("2026-12-12 14:05").
    pub saved_at: String,
    pub text: PromptText,
}

/// A problem that blocks saving a prompt (plain Spanish).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptIssue {
    EmptyInstructions,
    TooLong,
    MissingFragments,
    RepeatedFragments,
    FragmentsInInstructions,
    UnknownVariable(String),
}

impl PromptIssue {
    pub fn message(&self) -> String {
        match self {
            PromptIssue::EmptyInstructions => "Las instrucciones no pueden quedar vacías.".into(),
            PromptIssue::TooLong => {
                format!("Las instrucciones son demasiado largas (máximo {MAX_PROMPT_CHARS} caracteres).")
            }
            PromptIssue::MissingFragments => {
                format!("El mensaje debe incluir {{{VAR_FRAGMENTS}}}: ahí va la transcripción.")
            }
            PromptIssue::RepeatedFragments => {
                format!("Usa {{{VAR_FRAGMENTS}}} una sola vez en el mensaje.")
            }
            PromptIssue::FragmentsInInstructions => format!(
                "Las instrucciones no pueden incluir {{{VAR_FRAGMENTS}}}: la transcripción va \
                 en el mensaje, separada de las instrucciones."
            ),
            PromptIssue::UnknownVariable(name) => format!(
                "La variable {{{name}}} no existe. Puedes usar: {}.",
                VARIABLES
                    .iter()
                    .map(|(v, _)| format!("{{{v}}}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
}

/// `{name}` placeholders in `text` (lowercase letters and `_` only; any other braces,
/// such as JSON examples, are plain text).
pub fn placeholders(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) => {
                let name = &after[..close];
                if !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
                    found.push(name.to_string());
                    rest = &after[close + 1..];
                } else {
                    rest = after;
                }
            }
            None => break,
        }
    }
    found
}

/// Everything that blocks saving `text`. Empty = valid.
pub fn validate(text: &PromptText) -> Vec<PromptIssue> {
    let mut issues = Vec::new();
    if text.system.trim().is_empty() {
        issues.push(PromptIssue::EmptyInstructions);
    }
    if text.system.chars().count() > MAX_PROMPT_CHARS
        || text.user.chars().count() > MAX_PROMPT_CHARS
    {
        issues.push(PromptIssue::TooLong);
    }
    let system_vars = placeholders(&text.system);
    let user_vars = placeholders(&text.user);
    if system_vars.iter().any(|v| v == VAR_FRAGMENTS) {
        issues.push(PromptIssue::FragmentsInInstructions);
    }
    match user_vars.iter().filter(|v| *v == VAR_FRAGMENTS).count() {
        0 => issues.push(PromptIssue::MissingFragments),
        1 => {}
        _ => issues.push(PromptIssue::RepeatedFragments),
    }
    let mut unknown: Vec<String> = system_vars
        .into_iter()
        .chain(user_vars)
        .filter(|v| !VARIABLES.iter().any(|(known, _)| known == v))
        .collect();
    unknown.dedup();
    issues.extend(unknown.into_iter().map(PromptIssue::UnknownVariable));
    issues
}

/// Replaces `{name}` placeholders in one pass (values are never scanned again, so a
/// title or a transcript containing `{…}` cannot inject another variable).
pub fn render(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let replaced = after.find('}').and_then(|close| {
            let name = &after[..close];
            vars.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (close, *v))
        });
        match replaced {
            Some((close, value)) => {
                out.push_str(value);
                rest = &after[close + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Saved prompts of every kind (`prompts.toml` next to `settings.toml`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PromptStore {
    /// History per kind key, oldest first. No entry = the original (version 1).
    kinds: BTreeMap<String, Vec<PromptVersion>>,
}

impl PromptStore {
    /// Current prompt of a kind.
    pub fn current(&self, kind: ArtifactKind) -> PromptText {
        self.history(kind)
            .last()
            .map(|v| v.text.clone())
            .unwrap_or_else(|| PromptText::original(kind))
    }

    /// Current template version of a kind (1 = the original, never edited).
    pub fn version(&self, kind: ArtifactKind) -> i64 {
        self.history(kind)
            .last()
            .map_or(kind.template_version(), |v| v.version)
    }

    pub fn history(&self, kind: ArtifactKind) -> &[PromptVersion] {
        self.kinds.get(kind.key()).map_or(&[], Vec::as_slice)
    }

    /// The current prompt is the shipped one.
    pub fn is_original(&self, kind: ArtifactKind) -> bool {
        self.current(kind) == PromptText::original(kind)
    }

    /// Saves `text` as the new version of `kind`. Returns the new version, or `None`
    /// when nothing changed.
    ///
    /// # Errors
    /// The validation problems; nothing is saved then.
    pub fn commit(
        &mut self,
        kind: ArtifactKind,
        text: PromptText,
        saved_at: &str,
    ) -> Result<Option<i64>, Vec<PromptIssue>> {
        let issues = validate(&text);
        if !issues.is_empty() {
            return Err(issues);
        }
        if text == self.current(kind) {
            return Ok(None);
        }
        let version = self.version(kind) + 1;
        let history = self.kinds.entry(kind.key().to_string()).or_default();
        history.push(PromptVersion {
            version,
            saved_at: saved_at.to_string(),
            text,
        });
        if history.len() > HISTORY_LIMIT {
            let drop = history.len() - HISTORY_LIMIT;
            history.drain(..drop);
        }
        Ok(Some(version))
    }

    /// Older prompts set in Ajustes → Prompts by earlier versions were appended to the
    /// shipped instructions; they become the first edited version.
    pub fn from_legacy(executive: &str, tasks: &str, decisions: &str, saved_at: &str) -> Self {
        let mut store = PromptStore::default();
        for (kind, extra) in [
            (ArtifactKind::Executive, executive),
            (ArtifactKind::Tasks, tasks),
            (ArtifactKind::Decisions, decisions),
        ] {
            if extra.trim().is_empty() {
                continue;
            }
            let mut text = PromptText::original(kind);
            text.system = format!("{}\n\n{}", text.system, extra.trim());
            if let Err(issues) = store.commit(kind, text, saved_at) {
                eprintln!(
                    "[prompts] no se pudo adoptar el prompt anterior de {}: {:?}",
                    kind.key(),
                    issues
                );
            }
        }
        store
    }

    /// Reads `path` (the default store when missing or unreadable; invalid versions are
    /// dropped so a broken file never reaches the model).
    pub fn load_from(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let mut store: PromptStore = toml::from_str(&text).ok()?;
        for history in store.kinds.values_mut() {
            history.retain(|v| validate(&v.text).is_empty());
        }
        store
            .kinds
            .retain(|key, history| ArtifactKind::from_key(key).is_some() && !history.is_empty());
        Some(store)
    }

    /// Writes `path` atomically.
    ///
    /// # Errors
    /// Serialization or I/O errors (the previous file stays).
    pub fn save_to(&self, path: &Path) -> anyhow::Result<()> {
        let text = toml::to_string_pretty(self)?;
        crate::settings_store::atomic_write(path, text.as_bytes())?;
        Ok(())
    }
}

/// Marks results of `kind` made with an older template version as stale (they are
/// kept as previous versions). Returns how many changed.
pub fn mark_stale(conn: &Connection, kind: ArtifactKind, version: i64) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE artifacts SET stale = 1
         WHERE kind = ?1 AND template_version < ?2 AND stale = 0",
        params![kind.key(), version],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(system: &str, user: &str) -> PromptText {
        PromptText {
            system: system.into(),
            user: user.into(),
        }
    }

    #[test]
    fn the_shipped_prompts_are_valid() {
        for kind in EDITABLE {
            assert_eq!(validate(&PromptText::original(kind)), vec![], "{kind:?}");
        }
    }

    #[test]
    fn the_transcript_placeholder_is_required_once_and_only_in_the_message() {
        assert_eq!(
            validate(&text("Resume.", "Datos:")),
            vec![PromptIssue::MissingFragments]
        );
        assert_eq!(
            validate(&text("Resume.", "{fragmentos} {fragmentos}")),
            vec![PromptIssue::RepeatedFragments]
        );
        assert_eq!(
            validate(&text("Resume {fragmentos}", "{fragmentos}")),
            vec![PromptIssue::FragmentsInInstructions]
        );
        assert_eq!(
            validate(&text("  ", "{fragmentos}")),
            vec![PromptIssue::EmptyInstructions]
        );
    }

    #[test]
    fn unknown_variables_are_refused_but_json_braces_are_text() {
        assert_eq!(
            validate(&text("Hola {nombre}", "{fragmentos}")),
            vec![PromptIssue::UnknownVariable("nombre".into())]
        );
        let json_example = text(
            "Devuelve {\"points\": []} y usa {titulo} en {idioma}.",
            "Reunión {titulo}:\n{fragmentos}",
        );
        assert_eq!(validate(&json_example), vec![]);
    }

    #[test]
    fn rendering_is_single_pass() {
        let out = render(
            "T={titulo} D={fragmentos} {otro} {",
            &[("titulo", "{fragmentos}"), ("fragmentos", "[1,2]")],
        );
        assert_eq!(out, "T={fragmentos} D=[1,2] {otro} {");
    }

    #[test]
    fn saving_creates_versions_and_restoring_the_original_is_a_new_version() {
        let mut store = PromptStore::default();
        let kind = ArtifactKind::Tasks;
        assert_eq!(store.version(kind), 1);
        assert!(store.is_original(kind));
        let edited = text("Solo tareas con fecha.", "{fragmentos}");
        assert_eq!(store.commit(kind, edited.clone(), "d1"), Ok(Some(2)));
        assert_eq!(store.current(kind), edited);
        assert_eq!(store.commit(kind, edited, "d2"), Ok(None), "unchanged");
        assert_eq!(
            store.commit(kind, PromptText::original(kind), "d3"),
            Ok(Some(3))
        );
        assert!(store.is_original(kind));
        assert_eq!(store.version(kind), 3);
        let versions: Vec<i64> = store.history(kind).iter().map(|v| v.version).collect();
        assert_eq!(versions, vec![2, 3]);
        assert_eq!(
            store.version(ArtifactKind::Executive),
            1,
            "other kinds untouched"
        );
    }

    #[test]
    fn invalid_prompts_are_never_saved() {
        let mut store = PromptStore::default();
        let err = store
            .commit(ArtifactKind::Executive, text("x", "sin datos"), "d")
            .expect_err("invalid");
        assert_eq!(err, vec![PromptIssue::MissingFragments]);
        assert!(store.history(ArtifactKind::Executive).is_empty());
    }

    #[test]
    fn history_is_capped() {
        let mut store = PromptStore::default();
        for i in 0..(HISTORY_LIMIT + 5) {
            store
                .commit(
                    ArtifactKind::Jira,
                    text(&format!("v{i}"), "{fragmentos}"),
                    "d",
                )
                .expect("valid");
        }
        let history = store.history(ArtifactKind::Jira);
        assert_eq!(history.len(), HISTORY_LIMIT);
        assert_eq!(
            history.last().map(|v| v.version),
            Some(HISTORY_LIMIT as i64 + 6)
        );
    }

    #[test]
    fn store_round_trips_and_drops_broken_entries() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("prompts.toml");
        let mut store = PromptStore::default();
        store
            .commit(
                ArtifactKind::Decisions,
                text("Solo decisiones.", "{fragmentos}"),
                "2026-12-12 10:00",
            )
            .expect("valid");
        store.save_to(&path).expect("save");
        assert_eq!(PromptStore::load_from(&path), Some(store));
        std::fs::write(
            &path,
            "[[kinds.tasks]]\nversion = 2\nsaved_at = \"d\"\n[kinds.tasks.text]\nsystem = \"x\"\nuser = \"sin\"\n",
        )
        .expect("write");
        let loaded = PromptStore::load_from(&path).expect("parsed");
        assert!(loaded.history(ArtifactKind::Tasks).is_empty());
    }

    #[test]
    fn legacy_custom_prompts_become_the_first_edited_version() {
        let store = PromptStore::from_legacy("Enfócate en fechas.", "", "  ", "d");
        let exec = store.current(ArtifactKind::Executive);
        assert!(exec
            .system
            .starts_with(instructions(ArtifactKind::Executive)));
        assert!(exec.system.ends_with("Enfócate en fechas."));
        assert_eq!(store.version(ArtifactKind::Executive), 2);
        assert!(store.is_original(ArtifactKind::Tasks));
    }

    #[test]
    fn a_new_template_version_makes_older_results_stale() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = crate::database::Database::open(&dir.path().join("r.db")).expect("db");
        let rid = db
            .insert_recording(crate::database::NewRecording {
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
        for kind in ["tasks", "decisions"] {
            db.conn()
                .execute(
                    "INSERT INTO artifacts (recording_id, revision, kind, json, model,
                     template_version, transcript_revision) VALUES (?1, 1, ?2, '{}', 'm', 1, 0)",
                    params![rid, kind],
                )
                .expect("artifact");
        }
        assert_eq!(
            mark_stale(db.conn(), ArtifactKind::Tasks, 2).expect("mark"),
            1
        );
        let stale: Vec<(String, bool)> = db
            .conn()
            .prepare("SELECT kind, stale FROM artifacts ORDER BY kind")
            .expect("prepare")
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows");
        assert_eq!(
            stale,
            vec![
                ("decisions".to_string(), false),
                ("tasks".to_string(), true)
            ]
        );
    }
}
