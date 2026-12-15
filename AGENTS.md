# Scrivano — Agent Guidelines

This document provides guidelines for agents working on the Scrivano codebase.

## Project Overview

Scrivano is a Rust desktop application that records system audio on Linux (via PulseAudio/PipeWire) and transcribes it locally using Whisper. The UI is built with egui/eframe.

---

## Build, Lint, and Test Commands

### Standard Commands

```bash
# Build the project
cargo build                    # Debug build
cargo build --release         # Optimized release build

# Run the application
cargo run                     # Run in debug mode
cargo run --release           # Run in release mode

# Run tests
cargo test                    # Run all unit and integration tests
cargo test --doc             # Run doctests only

# Run a single test
cargo test <test_name>       # Run specific test by name
cargo test --test <test_name> # Run specific integration test file

# Linting and formatting
cargo fmt                     # Format code (use --check to verify only)
cargo fmt --check            # Check formatting without modifying files

cargo clippy                 # Run lints
cargo clippy --all-targets --all-features  # Full linting
cargo clippy --fix           # Auto-fix clippy warnings

# Check everything before commit
cargo fmt --check && cargo clippy --all-targets && cargo test
```

### Project-Specific Dependencies

Some features require system libraries:
- **Audio capture**: Requires `libpulse-dev` (PulseAudio) or PipeWire development headers
- **Whisper compilation**: Requires `libclang-dev`
- **Audio playback (rodio)**: Requires `libasound2-dev` (ALSA)
- **Whisper models**: Not bundled. The app downloads them on demand (catalog in `src/models/catalog.rs`, pinned to a Hugging Face commit and verified by SHA-256) into `~/.local/share/scrivano/models` (`$SNAP_USER_COMMON/models` inside the snap). Files in an older `models/` folder are still found.
- **Silero VAD model**: Bundled in `assets/models/ggml-silero-v5.1.2.bin` (MIT, see `assets/models/README.md`) and embedded in the binary; on first use it is written to `<models dir>/vad/` and gates which speech regions reach Whisper (`src/voice_activity.rs`).

```bash
# On Debian/Ubuntu - Full dependencies for all features
sudo apt install libpulse-dev libasound2-dev libclang-dev

# Whisper models: download them from the app (assistant or Ajustes > Transcripción)
```

#### Feature Flags

| Feature | Required System Libraries | Description |
|---------|--------------------------|-------------|
| Default (without features) | None | Basic build without tray or audio playback |
| `audio-playback` | `libasound2-dev` | Native audio playback using rodio |
| `tray-icon` | `libxdo-dev` | System tray icon support |

```bash
# Build with audio playback support (requires libasound2-dev)
cargo build --release --features "audio-playback tray-icon"

# Build without native audio (works without ALSA)
cargo build --release --no-default-features
```

---

## MCP Tools Usage Guidelines

### Context7 - Library Research

**Always use Context7** when researching external libraries or crates. This provides accurate, up-to-date documentation with code examples.

```bash
# Use the context7_resolve-library-id tool to find the library
# Then use context7_query-docs to get documentation and examples
```

When to use:
- Adding new dependencies to Cargo.toml
- Understanding crate API and usage patterns
- Finding code examples for library features
- Checking library features and configuration

### DevForge - Development Utilities

**Use DevForge** for development tasks like:
- Text transformations (slugify, base64, UUID generation)
- Code formatting and metrics
- Date/time operations
- Color conversions
- JWT/加密 utilities
- Image processing
- Audio/video transformations

Do NOT use for:
- Web requests (use devforge_http_request instead)
- Documentation lookup (use Context7)

---

## MCP Integration Examples

### Context7 Example - Adding a new crate

```rust
// 1. Search for the library
context7_resolve_library_id(query: "rust audio playback library", libraryName: "rodio")

// 2. Get documentation
context7_query_docs(libraryId: "/rustaudio/rodio", query: "play audio file with sink")
```

### DevForge Example - Generate a UUID

```rust
devforge_text_uuid(kind: "uuid4")
```

---

## Design System Rules — MANDATORY

**CRITICAL**: All UI changes MUST comply with `.agents/rules/design-system.md`. This is an **absolute constraint** — no agent, subagent, or human may override these rules without documented PRP approval.

Before ANY UI change:
1. Read `.agents/rules/design-system.md`
2. Use constants from `src/ui/theme.rs` (never hardcode colors, fonts, or spacing)
3. Use helpers from `src/ui/components.rs` (never duplicate layout code)
4. Verify contrast ≥ 4.5:1 for body text (WCAG AA)
5. Font sizes never below 12px

**Consequence of violation**: UI changes that don't comply will be rejected in review. The design system is the single source of truth for all visual decisions.

See `.agents/skills/ui-redesign-scrivano/SKILL.md` for the implementation workflow.

---

## Code Style Guidelines

### Formatting

- Use `cargo fmt` with default settings (rustfmt)
- Maximum line length: 100 characters
- Use 4 spaces for indentation (no tabs)
- Use trailing commas in multi-line structs/enums

### Imports

- Use absolute paths for standard library: `use std::sync::Arc;`
- Group imports in this order:
  1. Standard library (`std`, `core`)
  2. External crates
  3. Local modules (`crate::`, `super::`)
- Use `use` for bringing items into scope; prefer bringing only what you need

### Naming Conventions

| Element | Convention | Example |
|---------|------------|---------|
| Modules | snake_case | `audio_capture` |
| Structs | PascalCase | `AudioBuffer` |
| Enums | PascalCase | `RecordingState` |
| Enum variants | PascalCase | `Recording`, `Stopped` |
| Functions | snake_case | `start_recording()` |
| Variables | snake_case | `audio_buffer` |
| Constants | SCREAMING_SNAKE_CASE | `MAX_BUFFER_SIZE` |
| Traits | PascalCase | `AudioSource` |
| Types (type aliases) | PascalCase | `AudioSamples` |

### Error Handling

- Use `Result<T, E>` for fallible operations; avoid `unwrap()` in production
- Prefer `thiserror` for library code (structured errors)
- Use `anyhow` for application code (simpler error handling)
- Use `?` operator for error propagation
- Use `expect()` with descriptive messages when unwrapping is acceptable

```rust
// Good: Custom error with thiserror
#[derive(Error, Debug)]
pub enum AppError {
    #[error("Audio device error: {0}")]
    Device(String),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

// Good: Using anyhow for application code
use anyhow::{Context, Result};

fn process_audio(path: &str) -> Result<Vec<f32>> {
    let data = std::fs::read(path)
        .context("Failed to read audio file")?;
    // ...
    Ok(data)
}
```

### Ownership and Borrowing

- Prefer borrowing over cloning: `fn process(data: &[f32])` over `fn process(data: Vec<f32>)`
- Use `Arc` for shared ownership across threads
- Use `Mutex` or atomic types for shared mutable state
- Explicitly annotate lifetimes where inference is insufficient

```rust
// Good: Borrow input
fn process_samples(samples: &[f32]) -> Vec<f32> {
    samples.iter().map(|&s| s * 2.0).collect()
}

// Good: Shared state with Arc
pub struct AppState {
    pub recording: Arc<AtomicBool>,
    pub buffer: Arc<Mutex<Vec<f32>>>,
}
```

### Unsafe Code

- Minimize use of `unsafe` blocks
- Document safety invariants for every `unsafe` block
- Prefer safe abstractions over unsafe code

### Documentation

- Add doc comments (`///`) for public APIs
- Include usage examples in documentation
- Document error conditions in function docs

---

## Project Structure

```
scrivano/
├── Cargo.toml                # Workspace: the app + the LLM sidecar crates
├── crates/
│   ├── scrivano-llm/         # Sidecar binary with llama.cpp (integrated AI)
│   └── scrivano-llm-protocol/# Messages between the app and the sidecar
├── src/
│   ├── main.rs               # Entry point
│   ├── i18n.rs               # Interface language (es/en): tr!/trf!/trn!, dates
│   ├── capture/              # Dual-track capture (PulseAudio/PipeWire), meters, spectrum
│   ├── models/               # Model catalog, verified downloads, machine profile
│   ├── notebook/             # AI notes: prompts, extraction, validation, ask, voices
│   ├── ui/                   # egui screens and components (see design-system rules)
│   ├── transcription.rs      # Whisper integration
│   ├── database.rs           # SQLite persistence
│   ├── export.rs             # Export (MD, TXT, SRT, VTT, JSON, CSV)
│   └── health.rs             # "Status & help" checks
├── tests/                    # Integration tests (incl. i18n_audit.rs)
├── assets/                   # Logo (Scrivano.svg), favicons, banner
├── PRPs/                     # Product Requirement Documents
├── openspec/                 # SDD specifications
└── AGENTS.md                 # This file
```

Whisper models are downloaded on demand by the app (Ajustes → Transcripción / the
first-run assistant) into `~/.local/share/scrivano/models`.

---

## Key Dependencies

| Crate | Version | Purpose |
|-------|---------|---------|
| egui / eframe | 0.27 | UI framework |
| whisper-rs | 0.15 | Whisper transcription |
| llama-cpp-2 (sidecar) | see `crates/scrivano-llm` | Integrated local AI |
| tray-icon | 0.28 (feature `tray-icon`) | System tray (StatusNotifierItem) |
| libpulse-binding | 2 | Audio capture |
| rusqlite | 0.31 | SQLite database |
| chrono | 0.4 | Dates |
| anyhow / thiserror | 1 | Error handling |

---

## Interface language

The UI is bilingual (Spanish and English). Every user-facing string uses
`tr!(es: "…", en: "…")`, `trf!` (templates) or `trn!` (plurals) from `src/i18n.rs`;
`tests/i18n_audit.rs` fails on missing/untranslated pairs and on Spanish literals that
bypass the macros. Mark data that only looks like copy (stored values, parse tokens, AI
prompts) with `// i18n-ignore`.

---

## Common Patterns

### Audio Recording Thread

```rust
pub fn spawn_recorder(
    recording: Arc<AtomicBool>,
    buffer: Arc<Mutex<Vec<f32>>>,
) {
    thread::spawn(move || {
        let mut recorder = DesktopAudioRecorder::new()
            .expect("Failed to create audio recorder");
        
        while recording.load(Ordering::SeqCst) {
            if let Ok(frame) = recorder.read_frame() {
                let data = frame.pcm_data();
                buffer.lock().unwrap().extend_from_slice(data);
            }
        }
    });
}
```

### Thread-Safe State in egui

```rust
pub struct App {
    pub recording: Arc<AtomicBool>,
    pub audio_buffer: Arc<Mutex<Vec<f32>>>,
    pub transcript: Arc<Mutex<String>>,
}
```

---

## Testing Guidelines

- Write unit tests in the same module using `#[cfg(test)]`
- Write integration tests in `tests/` directory
- Include doctests in public API documentation
- Run `cargo test --doc` to verify doctests pass

### Testing Requirements (MANDATORY)

**Critical Rule**: Any significant change to the codebase MUST include tests for the modified or new functionality. This applies to:

1. **Core modules** (`audio.rs`, `transcription.rs`, `database.rs`, `ollama.rs`):
   - MUST have unit tests for public functions
   - MUST test error handling paths
   
2. **Export functionality** (`export.rs`):
   - MUST test all format outputs (TXT, Markdown, JSON, SRT, WebVTT)
   - MUST test timestamp formatting utilities

3. **Database operations**:
   - MUST test CRUD operations
   - MUST test schema migrations

4. **Ollama integration**:
   - MUST test API response parsing
   - MUST handle offline/unavailable scenarios gracefully (mock or skip)

**When to write tests**:
- Before implementing a new feature
- After fixing a bug (add regression test)
- When modifying existing functionality

**Test categories**:
| Category | Location | When Required |
|----------|----------|---------------|
| Unit tests | `src/module.rs` (#[cfg(test)]) | Always |
| Integration tests | `tests/*.rs` | For multi-module features |
| Doctests | In documentation | For public APIs |

---

## Validation Before Committing

Always run these commands before submitting code:

```bash
cargo fmt --check
cargo clippy --all-targets --all-features
cargo test
```

Fix any warnings or test failures before committing.

### Security Gate Before Publication

Before any `push` to `main`, GitHub release, or Snap publication, run the project security gate skill:

- `.agents/skills/security-release-gate/SKILL.md`

This gate is allowed to **block publication** on critical findings, version mismatches, or artifact provenance problems.

---

## Project Skills

This project includes specialized skills for common workflows:

| Skill | Trigger | Description |
|-------|--------|-------------|
| `release-automation` | "create release", "make release", "nueva versión", "tag version" | Automate version bumping, git tags, and GitHub releases |
| `snap-publish` | "publish snap", "snap store", "snapcraft upload" | Build and publish Scrivano to the Snap Store |
| `security-release-gate` | "push main", "release", "publish", "snap upload", "tag release" | Mandatory security gate for publication workflows; blocks on critical findings |
| `prp-writer` | " PRP", "product requirements", "create PRP" | Generate Product Requirements Prompts for new features |
| `rust-engineer` | Rust development, ownership/borrowing, async/tokio | Idiomatic Rust patterns, memory safety, async applications |
| `ui-redesign-scrivano` | "rediseñar UI", "implementar diseño", "componentes visuales", "tema claro", "tema oscuro", "crear componente", "nueva funcionalidad UI", "modificar interfaz" | Implements and enforces the light/dark meeting-notebook design system for ALL UI work — new features, modifications, and visual fixes |

**Loading skills**: Use the `skill` tool with the skill name when a matching task is identified.
