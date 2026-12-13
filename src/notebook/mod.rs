//! The local "smart notebook" (spec §7–§8): structured AI outputs with evidence, jobs,
//! full-text search over segments, questions with citations and follow-up agendas.
//!
//! Everything here is UI-free and unit-tested. Language models (the embedded one,
//! Ollama, a local OpenAI-compatible server) are reached only through the
//! [`llm::TextGenerator`] trait, so tests run offline with a scripted backend.

pub mod artifacts;
pub mod ask;
pub mod chatgpt;
pub mod dates;
pub mod embedded;
pub mod extract;
pub mod followup;
pub mod jobs;
pub mod llm;
pub mod model;
pub mod openai_compat;
pub mod prompts;
pub mod remote;
pub mod schema;
pub mod search;
pub mod text;
pub mod validate;
pub mod voices;
pub mod worker;
