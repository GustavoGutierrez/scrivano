<p align="center">
  <img src="assets/banner/scrivano-hero.png" alt="Scrivano: You talk. Scrivano takes notes." width="100%">
</p>

<p align="center">
  <a href="https://snapcraft.io/scrivano"><img src="https://snapcraft.io/en/dark/install.svg" alt="Get it from the Snap Store"></a>
</p>

<p align="center">
  <b>English</b> · <a href="README.es.md">Español</a>
</p>

# Scrivano

Scrivano records your meetings, classes and voice notes on Linux, turns them into text
and writes the notes for you: a summary, the tasks with their owners and dates, and
the decisions. All of it runs on your own computer. Your audio never leaves it.

- **Records both sides of a call.** Your microphone and the computer's sound are saved
  as two separate tracks, so you can tell who said what.
- **Transcribes offline** with Whisper. Large v3 Turbo is the default; it uses your
  graphics card through Vulkan when there is one.
- **Writes the notes** with a local AI model: an executive summary, tasks, decisions and
  Jira drafts. Every point links to the second of the recording it came from.
- **Answers questions** about one meeting or a whole project, citing its sources.
- **Speaks your language.** The interface is in English or Spanish, and the notes are
  written in the language of each recording.

## Screenshots

| | |
|---|---|
| ![Library and executive summary](screenshots/en/light/01-library-summary.png) | ![Recording in progress with two tracks](screenshots/en/light/02-recording.png) |
| Library and executive summary | Recording: microphone and system sound on separate tracks |
| ![Transcript search](screenshots/en/light/03-transcript-search.png) | ![Tasks with owners and dates](screenshots/en/light/04-tasks.png) |
| Transcript search | Tasks with owners, dates and the quote they came from |
| ![Ask this meeting](screenshots/en/light/05-ask-this-meeting.png) | ![Integrated AI settings](screenshots/en/light/07-settings-ai.png) |
| Ask this meeting, with sources | Integrated AI: pick a model and download it once |

More in [`screenshots/`](screenshots): every view in English and Spanish, light and
dark themes. All the data shown is fictional.

## Features in 2.0

**Recording**
- Microphone and system audio as two tracks, with live waveform or spectrum, level
  meters and a "signal detected" check for each one.
- Pause, mark moments (then label them as a decision, task or important point), mute
  your own track, or discard. You can close the window while it records. Marked
  moments show in the transcript, reach the AI notes and go into Markdown and JSON
  exports.
- Optional *Clearer voice* equalizer and level boost for quiet microphones.
- Recordings interrupted by a crash or a power cut are recovered on the next start.

**Transcription**
- Whisper running locally (whisper.cpp). Models are downloaded on demand from a pinned
  Hugging Face commit and checked with SHA-256: Large v3 Turbo (574 MB, recommended),
  Large v3 Turbo best quality (874 MB), Medium and Small.
- GPU acceleration through Vulkan (NVIDIA, AMD, Intel), with a CPU fallback.
- Voices: "Me" for your microphone, and names you choose for the other people.
- Search the transcript, edit a segment, click any line to hear it.

**AI notes**
- Executive summary, full summary, tasks, decisions and Jira drafts. The AI suggests;
  you confirm, edit or discard.
- Each item keeps the quote and the timestamp it came from, and the app checks the
  quote really is in the transcript.
- *Ask this meeting*: questions about one recording or all the meetings of a category,
  answered with links to the moments that back them up.
- Project follow-up: pending tasks, changed decisions and open questions across the
  meetings of a category.
- Three ways to run the model, all local:
  - **Integrated AI** (recommended): llama.cpp in a separate process, no extra install.
    Models: Qwen 3.5 4B (2.7 GB), Gemma 4 E4B (5.0 GB), Qwen 3.5 2B (1.3 GB).
  - **Ollama**, with the models you already have.
  - **Any OpenAI-compatible server** on your computer (llama-server, LM Studio...).

**Library**
- Grouped by date, with categories, tags, favorites, search (Ctrl+K) and filters.
- Export to Markdown, TXT, SRT, WebVTT and JSON; tasks and Jira drafts to CSV or JSON.
- Trash that empties itself after the days you choose, and backups.

**Everywhere**
- English and Spanish interface, switchable live in Settings > System.
- Light and dark themes, interface size, reduced motion, keyboard shortcuts you can
  change, and an optional tray icon while recording.
- *Status & help* checks sound, models and AI, and tells you how to fix what fails.

## Performance

Measured once, on one machine: Large v3 Turbo transcribed 51.6 seconds of Spanish
speech in 0.78 seconds on an NVIDIA RTX 4070 Laptop GPU (Vulkan). Your numbers will
depend on your hardware and model.

## Install

```bash
sudo snap install scrivano
```

If the snap cannot hear your microphone or the computer's sound, connect its audio
interfaces:

```bash
sudo snap connect scrivano:audio-record
sudo snap connect scrivano:pulseaudio
```

On first start, an assistant checks your sound devices and downloads the recommended
transcription model.

### Requirements

- Linux on x86_64 with PulseAudio or PipeWire (with its PulseAudio layer).
- Optional: a graphics card with a Vulkan driver for faster transcription and AI notes.
- The integrated AI needs a CPU with AVX2 (most CPUs from 2013 on).
- Disk: about 0.6 GB for the recommended transcription model, plus 1.3 to 5 GB for an
  AI model if you want notes.

## Build from source

```bash
# Debian/Ubuntu
sudo apt install build-essential cmake pkg-config libclang-dev libpulse-dev libasound2-dev

# The app (CPU only)
cargo build --release
# The integrated AI sidecar (CPU only)
cargo build --release -p scrivano-llm

./target/release/scrivano
```

**GPU (Vulkan).** Install the [Vulkan SDK](https://vulkan.lunarg.com/) (it provides
`glslc`), or on Ubuntu `sudo apt install libvulkan-dev glslc`, then:

```bash
cargo build --release --features vulkan                  # Whisper on the GPU
cargo build --release -p scrivano-llm --features vulkan  # AI notes on the GPU
```

The app looks for `scrivano-llm` next to its own executable, so keep both in the same
folder (`target/release/` already does). `SCRIVANO_LLM_SIDECAR` points to another path.
Optional features: `tray-icon` (needs `libxdo-dev`) and `audio-playback` (on by
default, needs `libasound2-dev`).

## Privacy

- Audio, transcripts and notes stay on your computer: recordings in the folder you
  choose (`~/Scrivano/recordings` by default), the library in
  `~/.config/Scrivano/recordings.db`. The snap keeps both under `~/snap/scrivano/`.
- The only downloads are the models you pick, from Hugging Face, verified by checksum.
- AI requests go to the integrated model, or to the Ollama or OpenAI-compatible server
  address you configure.
- Optional remote providers (an OpenAI-compatible server over https, OpenRouter, or your
  ChatGPT plan through OpenAI's "Sign in with ChatGPT" for open-source apps) send the
  meeting text off your computer. Each host must be confirmed once, and every request
  shows the provider, model and exact text before it is sent.
- API keys and sign-in sessions are stored in the system keyring (Secret Service), never
  in `settings.toml`. In the snap this needs
  `sudo snap connect scrivano:password-manager-service`; without it they are stored in a
  file only you can read (`~/.config/Scrivano/credentials.json`, mode 0600, not
  encrypted), and "Status & help" says so.
- No telemetry.

## Responsible use

If you use Scrivano, you are responsible for telling every participant, in good time and
before you start, that the meeting is being recorded and transcribed, for getting their
consent where the law requires it, and for complying with the laws of your country.
Scrivano is a tool: its authors are not responsible for how recordings are used or for
their legal consequences. The first-run assistant asks you to accept the
[Terms of Use](https://gustavogutierrez.github.io/scrivano/en/terms/) before the first
recording; see also the
[Privacy Policy](https://gustavogutierrez.github.io/scrivano/en/privacy/).

## Architecture

| Part | What it does | Where |
|---|---|---|
| Interface | egui/eframe screens, design system, i18n | `src/ui/`, `src/ui/theme.rs`, `src/i18n.rs` |
| Capture | Dual-track PulseAudio/PipeWire capture, meters, spectrum, recovery | `src/capture/` |
| Transcription | Whisper (whisper-rs) | `src/transcription.rs` |
| Models | Catalog, verified downloads, hardware profile | `src/models/` |
| AI notes | Prompts, extraction, quote validation, questions, voices | `src/notebook/` |
| Integrated AI | llama.cpp in a sidecar process | `crates/scrivano-llm/` |
| Storage | SQLite library | `src/database.rs` |
| Export | MD, TXT, SRT, VTT, JSON, CSV | `src/export.rs` |

## Contributing

Issues and pull requests are welcome. Read [`CONTRIBUTING.md`](CONTRIBUTING.md) first. Before opening one:

```bash
cargo fmt --check && cargo clippy --workspace --all-targets && cargo test --workspace
```

Read [`AGENTS.md`](AGENTS.md) for code conventions and
[`.agents/rules/design-system.md`](.agents/rules/design-system.md) before changing the
interface. User-facing text goes through `tr!` in both languages; `tests/i18n_audit.rs`
fails when a translation is missing.

## Support

Scrivano is free. If it saves you time, you can
[buy me a coffee on Ko-fi](https://ko-fi.com/gustavogutierrezmercado).

## License

[MIT](LICENSE)
