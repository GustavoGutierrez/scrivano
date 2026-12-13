//! Local models without Ollama: the catalog of downloadable models, where they are
//! stored, the resumable verified downloader, and what this machine can run.
//!
//! Model weights are never bundled with Scrivano: they are downloaded on demand from
//! Hugging Face, pinned to a commit and checked against their SHA-256.

pub mod catalog;
pub mod download;
pub mod machine;
pub mod manager;
pub mod online;
pub mod store;

use std::path::Path;

pub use catalog::{CatalogModel, Engine, ModelKind, Tier, CATALOG};
pub use download::{DownloadError, Fetch, Progress};
pub use machine::MachineProfile;
pub use manager::{DownloadManager, ModelState};
pub use store::ModelStore;

/// Free bytes on the disk of `path`, or of its nearest existing parent (the models
/// folder may not exist yet). Runs `df`: call it off the UI thread when possible.
pub fn free_space_near(path: &Path) -> Option<u64> {
    let existing = path.ancestors().find(|p| p.exists())?;
    crate::health::free_space(existing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_space_is_measured_on_the_nearest_existing_folder() {
        let tmp = tempfile::tempdir().expect("tmp");
        let missing = tmp.path().join("a/b/c");
        assert!(free_space_near(&missing).is_some_and(|free| free > 0));
    }
}
