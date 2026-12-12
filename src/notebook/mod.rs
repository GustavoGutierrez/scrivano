//! The local "smart notebook" (spec §7–§8): structured AI outputs with evidence, jobs,
//! full-text search over segments, questions with citations and follow-up agendas.
//!
//! Everything here is UI-free and unit-tested. Ollama is reached only through the
//! [`llm::ChatBackend`] trait, so tests run offline with a scripted backend.

pub mod artifacts;
pub mod ask;
pub mod dates;
pub mod extract;
pub mod followup;
pub mod jobs;
pub mod llm;
pub mod model;
pub mod prompts;
pub mod schema;
pub mod search;
pub mod text;
pub mod validate;
pub mod voices;
pub mod worker;
