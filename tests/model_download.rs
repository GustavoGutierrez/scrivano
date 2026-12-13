//! Real download from Hugging Face (network, ~574 MB): interrupted once mid-way, then
//! resumed with an HTTP range and verified against the pinned SHA-256.
//!
//! ```bash
//! SCRIVANO_MODELS_DIR=/path/to/models cargo test --release --test model_download \
//!     -- --ignored --nocapture
//! ```

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use scrivano::models::catalog::by_id;
use scrivano::models::download::{download, DownloadError};
use scrivano::models::online::UreqFetch;
use scrivano::models::{free_space_near, ModelStore};

#[test]
#[ignore = "network: downloads ~574 MB from huggingface.co"]
fn turbo_downloads_resumes_after_an_interruption_and_verifies() {
    let dir = PathBuf::from(std::env::var("SCRIVANO_MODELS_DIR").expect("SCRIVANO_MODELS_DIR"));
    let store = ModelStore::new(dir, vec![]);
    let model = by_id("whisper-large-v3-turbo-q5_0").expect("turbo");
    let _ = store.remove(model);
    let fetch = UreqFetch::new();
    let free = |path: &std::path::Path| free_space_near(path);

    // First attempt: stopped once 40 % has arrived.
    let cancel = AtomicBool::new(false);
    let start = Instant::now();
    let first = download(
        &fetch,
        &store,
        model,
        &free,
        &mut |p| {
            if p.fraction() >= 0.4 {
                cancel.store(true, Ordering::Relaxed);
            }
        },
        &cancel,
    );
    assert_eq!(first, Err(DownloadError::Cancelled));
    let partial = store.partial_bytes(model);
    println!(
        "interrupted at {partial} of {} bytes after {:.1} s",
        model.bytes,
        start.elapsed().as_secs_f64()
    );
    assert!(partial > 0 && partial < model.bytes);

    // Second attempt: continues from `partial` and checks the whole file's SHA-256.
    let start = Instant::now();
    let mut last = None;
    let path = download(
        &fetch,
        &store,
        model,
        &free,
        &mut |p| last = Some(p),
        &AtomicBool::new(false),
    )
    .expect("resumed download");
    println!(
        "resumed and verified in {:.1} s; last report: {:?}",
        start.elapsed().as_secs_f64(),
        last.map(|p| p.label())
    );
    assert_eq!(std::fs::metadata(&path).expect("file").len(), model.bytes);
    assert!(!store.part(model).exists());
}

/// The three text models of the embedded AI (~9 GB), skipping installed ones.
#[test]
#[ignore = "network: downloads ~9 GB from huggingface.co"]
fn text_models_download() {
    let dir = PathBuf::from(std::env::var("SCRIVANO_MODELS_DIR").expect("SCRIVANO_MODELS_DIR"));
    let store = ModelStore::new(dir, vec![]);
    let fetch = UreqFetch::new();
    let free = |path: &std::path::Path| free_space_near(path);
    for model in scrivano::models::catalog::of_kind(scrivano::models::ModelKind::Text) {
        if store.is_installed(model) {
            println!("{}: already installed", model.id);
            continue;
        }
        let start = Instant::now();
        let cancel = AtomicBool::new(false);
        let path = download(&fetch, &store, model, &free, &mut |_| {}, &cancel)
            .unwrap_or_else(|e| panic!("{}: {e:?}", model.id));
        println!(
            "{}: {} in {:.0} s",
            model.id,
            path.display(),
            start.elapsed().as_secs_f64()
        );
    }
}
