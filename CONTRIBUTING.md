# Contributing to Scrivano

Thanks for wanting to help. Scrivano is a desktop app in Rust (egui/eframe) that records
audio, transcribes it locally with Whisper and writes meeting notes with a local AI model.
This guide covers how to report problems, propose changes and get a pull request merged.

Spanish or English are both fine in issues and pull requests.

## Ways to contribute

- **Report a bug.** Open an issue with:
  - the version (`Ajustes → Estado y ayuda` / `Settings → Status & help`, or `snap info scrivano`)
  - how you installed it (Snap Store, release binary, from source)
  - your distribution and audio stack (PipeWire or PulseAudio)
  - the steps to reproduce it, plus what you expected and what happened
  - logs from a terminal run (`scrivano` or `snap run scrivano`)

  **Do not attach recordings or transcripts of real people.**
- **Suggest a feature.** Open an issue first and describe the problem you want solved, before
  the solution. Larger changes are written up as a PRP in [`PRPs/`](PRPs/) before any code;
  [`PRPs/prp-windows-11.md`](PRPs/prp-windows-11.md) is an example.
- **Translate or fix copy.** The interface is in Spanish and English (see
  [Interface text](#interface-text)).
- **Send code.** See below.

## Security issues

Do not open a public issue for a vulnerability. Use GitHub's private reporting from the
repository's **Security** tab (**Report a vulnerability**). Include the version and the steps
to reproduce it.

## Development setup

Linux x86_64 with PulseAudio or PipeWire is the main platform.

```bash
# Debian/Ubuntu
sudo apt install build-essential cmake pkg-config libclang-dev libpulse-dev libasound2-dev
# Optional: system tray (feature `tray-icon`)
sudo apt install libxdo-dev
# Optional: GPU (feature `vulkan`)
sudo apt install libvulkan-dev glslc   # or the LunarG Vulkan SDK

cargo build                           # the app
cargo build -p scrivano-llm           # the integrated AI sidecar
cargo run
```

You don't need models in the repository. The app downloads the Whisper and AI models on
demand into `~/.local/share/scrivano/models`. **Never commit model files** (`*.bin`, `*.gguf`).

The landing page lives in [`site/`](site/). It is a static Next.js site published to GitHub
Pages:

```bash
cd site && npm ci && npm run dev    # local preview
npm run build && npm test           # build + Playwright tests
```

## Before opening a pull request

Run the same checks as CI. They must all pass with no warnings:

```bash
cargo fmt --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

If you changed `site/`, also run `npm run build && npm test` in `site/`.

### Rules for code changes

- **Tests first.** Every behaviour change or bug fix comes with a test that fails without it.
  Put unit tests in the same module (`#[cfg(test)]`) and integration tests in `tests/`. Tests
  that need real audio hardware are `#[ignore]` and say why.
- **No new `unwrap()`, `panic!` or `unsafe`** in production code. Return `Result` and use `?`.
  If `unsafe` is unavoidable (for example FFI), isolate it and document its safety invariant.
- **Never touch real user data in tests.** Use temporary directories. Don't read or write
  `~/.config/Scrivano`, `~/Scrivano` or `~/snap/scrivano`.
- **Platform code** goes behind `#[cfg(target_os = "...")]`. Linux must keep working exactly as
  before, and the macOS build must still compile.
- Follow the style and naming conventions in [`AGENTS.md`](AGENTS.md): rustfmt defaults,
  100-column lines, imports grouped std → external → crate.
- Keep dependencies to a minimum. Justify each new crate in the pull request.

### Interface changes

- Read [`.agents/rules/design-system.md`](.agents/rules/design-system.md) first. It is
  mandatory.
- Use the colours, fonts and spacing from `src/ui/theme.rs`, and the helpers from
  `src/ui/components.rs`. Never hard-code them.
- Body text needs a contrast of at least 4.5:1, and no font may be smaller than 12 px.
- Check both the light and the dark theme, and include screenshots in the pull request.

### Interface text

All user-facing text uses `tr!(es: "…", en: "…")`, `trf!` for templates and `trn!` for plurals
(from `src/i18n.rs`), always in both languages. `tests/i18n_audit.rs` fails on a missing
translation or a bare Spanish string. Mark strings that only look like copy (stored values,
parse tokens, AI prompts) with `// i18n-ignore`.

Write plainly: short sentences, everyday words, and errors that say what happened and what to
do next.

### Privacy

Scrivano promises that audio stays on the user's computer. Any change that sends data off the
machine must:

- be opt-in;
- show the provider, the model and the exact text before sending;
- keep credentials in the system keyring, never in `settings.toml` or in logs.

Telemetry is not accepted.

## Commits and pull requests

- Branch from `main` with a short descriptive name (`fix/mic-reconnect`, `feat/export-docx`).
- Use [Conventional Commits](https://www.conventionalcommits.org/): `feat:`, `fix:`, `docs:`,
  `refactor:`, `test:`, `build:`, `ci:` and `chore:`, with an optional scope, e.g.
  `fix(capture): reconnect after the device returns`. Write the subject in the imperative
  mood, in English.
- One logical change per commit; keep the tests with the code they cover.
- Keep pull requests small and focused. If a change is over ~400 changed lines, split it into
  a chain of pull requests.
- In the description, explain **what** changed and **why**, how you tested it, and include
  screenshots for UI changes. Link the related issue (`Closes #123`).
- Don't bump versions or edit `snap/` release files. Maintainers do that when releasing.

## Releases (maintainers)

Releases go through the security gate in
[`.agents/skills/security-release-gate/SKILL.md`](.agents/skills/security-release-gate/SKILL.md)
before pushing to `main`, creating a GitHub release or publishing the snap.

Publishing a GitHub release runs `.github/workflows/build-release.yml`, which builds and
attaches the Linux and macOS binaries.

## License

By contributing, you agree that your contributions are licensed under the [MIT License](LICENSE).
