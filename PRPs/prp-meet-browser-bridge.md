# PRP: Google Meet browser bridge (Chrome extension + native messaging host)

A Chrome extension (Manifest V3; also Chromium, Edge and Brave) tells Scrivano when a
Google Meet call starts and ends, what the meeting is called, who takes part and who is
speaking. Scrivano stores that with the recording and uses the speaker timeline to put
participant names on the transcript. The extension never captures audio: Scrivano's
PulseAudio/PipeWire dual-track capture stays the only audio source.

Starting point: `main` at `72833c5` (version 2.1.0).

## 1. Project Overview

- **Project:** Meet browser bridge: a native messaging host binary (`scrivano-bridge`), a
  bridge listener inside the app, a browser extension, settings, health check and speaker
  labelling.
- **Pattern:** B. It is a new integration surface (IPC, an extension, packaging), but the
  recording and transcription pipeline stay as they are.
- **Users:** people who record Google Meet calls with Scrivano on Linux and want the
  transcript to say *who* spoke instead of "System audio".
- **Estimate:** 4–6 days (protocol and bridge ≈ 1.5, in-app listener, DB and labelling ≈ 1.5,
  extension ≈ 1.5, settings, health and packaging ≈ 1).
- **Principle:** the bridge is an **optional enhancement**. Scrivano without it behaves
  exactly as today (see §5, FR-0, a hard requirement).

## 2. Problem Statement

People who record Meet calls with Scrivano get two tracks: their microphone and "the
computer's sound". Every remote voice ends up under one label, "System audio". To know who
said what they rename voices or move segments by hand, one by one. They also have to
remember to press Record when the call starts and Finish when it ends, and the recording has
no link to the meeting (title, code, participants).

The browser already knows all of this: the Meet page shows the meeting code, the title,
the participant list and an active-speaker indicator. A desktop app cannot read it. A
browser extension can, and Chrome Native Messaging is the supported, local-only way to pass
it to a desktop program.

## 3. Success Criteria

- With the extension installed and integration enabled, a Meet call recorded with Scrivano
  stores the meet code, title, participant names and a speaker timeline with the recording.
- System-audio transcript segments are labelled with the participant who was the active
  speaker for most of the segment. The names appear wherever voices already appear:
  transcript view, voice menu, exports (TXT, MD, SRT, VTT, JSON, CSV) and AI notes.
- With "Start and stop automatically for Meet calls" on, joining a call starts a recording
  and leaving it finishes that recording (only one the bridge started).
- **Zero behaviour change without the extension** (FR-0): every existing test passes, and
  the new no-extension tests pass.
- No network access, no remote code and no audio in the extension. The socket only accepts
  peers with the same uid.
- `cargo fmt --check`, `cargo clippy --all-targets --features "audio-playback tray-icon" -- -D warnings`,
  `cargo test` (including `tests/i18n_audit.rs`) and `node --test` for the extension pass.

## 4. User Stories (Jobs-to-be-Done)

- When I record a Meet call, I want the transcript to show each colleague's name, so I don't
  have to label voices by hand.
- When I join a Meet call, I want Scrivano to start recording by itself (only if I asked for
  it), so I don't miss the beginning.
- When I leave the call, I want the recording that started automatically to finish by itself.
- When Scrivano records a call, I want a reminder in Meet to tell the others, so I ask for
  their consent.
- When I don't use the extension, I want Scrivano to work exactly as before, without nags.

## 5. Functional Requirements

### FR-0 (hard requirement): Scrivano never depends on the bridge

Scrivano works exactly as today when the extension is not installed, not connected, or the
integration is disabled or failing:

- Recording, transcription, speaker handling and exports never depend on the bridge. There
  are no blocking waits on it anywhere.
- Integration is **off by default**. While it is off no socket is created and no thread
  runs.
- No error dialog, toast or nag at start-up when the extension is absent. A listener that
  cannot bind **only logs**. Its state shows in Settings → System → "Browser integration"
  and in "Status & help" (an *optional* check that never counts as a problem).
- Recordings without bridge metadata keep the current labels ("Microphone" / "System
  audio"). An empty or missing timeline leaves every label unchanged.
- Bridge or database errors on the bridge path are logged and dropped. They never abort a
  recording or a transcription.

Tests (see §11): speaker assignment with an empty or missing timeline gives the current
labels; the transcription stage with no meeting rows writes today's labels; the bridge
state with integration disabled does nothing (no auto-start, no persistence); a socket bind
failure returns a typed error and leaves a `Failed` status without panicking; the health
report has no bridge check while integration is off.

### FR-1: Native messaging host `scrivano-bridge`

Chrome starts a **new host process for every `connectNative()`**, with stdin/stdout piped
to the extension. A running GUI cannot be that process, so a small relay binary is needed:

- New workspace crate `crates/scrivano-bridge` (binary `scrivano-bridge`). The shared types
  live in `crates/scrivano-bridge-protocol`, which mirrors `crates/scrivano-llm-protocol`:
  serde only, plus `libc` on Unix for the peer check.
- Chrome's stdio framing: a 4-byte **native-endian** length prefix, then UTF-8 JSON.
  Host → Chrome messages are at most **1 MiB**. Chrome → host messages above 64 KiB are
  discarded and answered with `error{code:"too_large"}`. A truncated frame (EOF inside the
  prefix or the body) ends the host.
- The host parses and validates every message (§FR-3) before relaying it. Invalid messages
  are answered with a typed `error` and never forwarded.
- It relays to the app over a Unix domain socket, `$XDG_RUNTIME_DIR/scrivano/bridge.sock`,
  as JSON lines (≤ 64 KiB per line). It checks that the server's uid is its own.
- If the app is not running (or integration is off, so nothing listens), the host answers
  `status{app_running:false, reason:"app_not_running"}`. It retries the connection every
  2 s and pushes a fresh `status` when the app appears or goes away. v1 **does not
  auto-launch** the GUI (future work, §11).

### FR-2: Bridge listener in the app

- Starts only when "Browser integration" is enabled. It stops (and removes the socket) when
  it is disabled.
- Socket dir `$XDG_RUNTIME_DIR/scrivano` is created with mode `0700`, and the listener
  refuses a directory owned by another uid. The socket file is `0600`. A stale socket file
  from a crash is removed if nothing answers on it.
- Every accepted connection is checked with `SO_PEERCRED`, and peers with another uid are
  closed at once.
- One thread per connection, with a 1 s read timeout. It answers requests and pushes
  `status` when the recording state changes (for the consent notice). At most 8 concurrent
  connections.
- Per-connection rate limits use token buckets: `speaker_changed` gets a burst of 20 and
  refills at 4/s; `participants` gets a burst of 5 and refills at 1/s. Excess messages are
  dropped and answered with `error{code:"rate_limited"}`.
- Meeting state machine (pure, unit-tested, `src/bridge/core.rs`):
  - `meeting_started`: becomes the current meeting. If a capture is running, the meeting is
    attached to it. If auto-record is on and nothing is recording, an auto-start is
    requested.
  - When a capture starts (any origin) while a meeting is current, the meeting is attached.
  - `participants`: the participant list is replaced (bounded) and stored if attached.
  - `speaker_changed`: stored only while attached, at the capture's *useful* time (pauses
    excluded) minus the browser→app latency (clamped to 0–2 s).
  - `meeting_ended`: `ended_at` is stored. If the running capture was **auto-started for
    this meet code**, Finish is dispatched through `ControlHub` (same path as the tray).
    Manual recordings are never stopped by the bridge.
  - A dropped connection does not end the meeting and never stops a recording.
- Auto-start is executed on the UI thread through the normal `begin_capture` path, so every
  existing safeguard (system-audio confirmation, saving in progress, folder errors) applies.
  The title defaults to the meeting title and the origin to "Google Meet". The hub's
  `Wake::Raise` is used, so a minimized window is restored and the person sees that
  recording began.

### FR-3: Protocol v1 (`protocol_version: 1`)

Every message is one JSON object with `protocol_version` and a `type` tag (snake_case).
Unknown types, unknown versions, wrong field types, oversized values and control characters
are rejected with a typed error. Nothing panics.

Extension → app:

| `type` | Fields | Bounds |
|---|---|---|
| `hello` | `extension_version` | ≤ 32 chars |
| `get_status` | — | — |
| `meeting_started` | `meet_code`, `title?`, `url`, `started_at` | code `^[a-z]{3}-[a-z]{4}-[a-z]{3}$`; title ≤ 200; url ≤ 512 and starts with `https://meet.google.com/`; time = epoch ms in (0, 2^53) |
| `participants` | `meet_code`, `names[]` | ≤ 250 names, each 1–100 chars after trimming |
| `speaker_changed` | `meet_code`, `name?` (null = nobody), `at` | name 1–100 chars |
| `meeting_ended` | `meet_code`, `at` | — |
| `speakers_changed`¹ | `meet_code`, `names[]`, `at` | ≤ 16 names (see 11b) |
| `self_identified`¹ | `meet_code`, `name` | name 1–100 chars (see 11b) |
| `consent_notice_sent`¹ | `meet_code`, `sent_at`, `participants[]` | like `participants`; time as above (see 11c) |
| `moment_marked`¹ | `meet_code`, `at_ms`, `kind` | kind `none` \| `decision` \| `task` \| `important`; time as above (see 11d) |
| `presentation_changed`¹ | `meet_code`, `at_ms`, `presenting`, `presenter?` | presenter 1–100 chars, only when `presenting` (see 11d) |

¹ Optional: sent only when the app's `status.features` lists the type.

App → extension:

| `type` | Fields |
|---|---|
| `status` | `app_running`, `recording`, `auto_record_enabled`, `reason?` (`"app_not_running"` \| `"terms_not_accepted"`), `features?` (optional message types the app accepts), `recording_since_ms?` (epoch ms the recording clock started from, pauses excluded; only while it runs) |
| `error` | `code` (`unsupported_version`, `invalid_message`, `too_large`, `rate_limited`, `internal`), `message` |

Example:

```json
{"protocol_version":1,"type":"speaker_changed","meet_code":"abc-defg-hij","name":"Laura Pérez","at":1765800000000}
```

### FR-4: Storage

Additive migration in `Database::init` (idempotent, tested on legacy databases). Rows are
keyed by the capture `session_id` and reach the recording through
`recording_sessions.recording_id`:

```sql
CREATE TABLE IF NOT EXISTS meeting_sessions (
  session_id TEXT PRIMARY KEY, source TEXT NOT NULL DEFAULT 'google_meet',
  meet_code TEXT NOT NULL, title TEXT, url TEXT,
  started_at_ms INTEGER, ended_at_ms INTEGER,
  participants TEXT NOT NULL DEFAULT '[]', created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
CREATE TABLE IF NOT EXISTS meeting_speaker_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL,
  offset_sec REAL NOT NULL, name TEXT);
```

- At most 20 000 speaker events per session. Discarding a capture deletes its meeting rows,
  and deleting a recording permanently deletes them too (participant names are personal
  data).
- Only **new** recordings get meeting data. Old recordings and old folders are never
  migrated (the same rule as per-recording folders).

### FR-5: Speaker labelling

- Pure function `meeting::assign_speakers(segments, events) -> Vec<Option<String>>`. The
  timeline is turned into spans: each event lasts until the next one, and the last one is
  open-ended. Each segment gets the name with the **largest overlap**. Ties go to the
  earliest-starting span, and no overlap gives `None`.
- Only **system-track** segments are relabelled. The microphone track stays "Microphone"
  (it is the local person). Without a name the label stays "System audio".
- Names are stored as voice keys in `transcript_segments.speaker_label`, so the existing
  voice machinery (aliases, "Change the voice" menu, exports, AI notes, owner validation)
  works unchanged. Re-transcribing re-applies the timeline.

### FR-6: Settings → System → "Browser integration"

- Toggle "Connect with the browser extension" (off by default) and an explanation.
- Toggle "Start and stop recording automatically for Meet calls" (off by default; enabled
  only when integration is on).
- Status line: listener state (off / listening / could not start + reason) and when the
  extension was last seen.
- Host manifest: "Install for my browsers" and "Remove" write or delete
  `com.scrivano.bridge.json` in each detected browser's `NativeMessagingHosts` folder:
  `~/.config/google-chrome`, `~/.config/chromium`, `~/.config/BraveSoftware/Brave-Browser`,
  `~/.config/microsoft-edge`. The manifest holds `path`, the absolute path of
  `scrivano-bridge` next to the app binary, and `allowed_origins` =
  `chrome-extension://fengdkpabpjfamabjklednejcjoabhaa/`.
- **Snap:** a strict snap cannot write hidden folders in the real home. Scrivano writes the
  manifest to `$SNAP_USER_COMMON/com.scrivano.bridge.json` (bridge path
  `/snap/bin/scrivano.bridge`) and shows the exact copy command with a "Copy command"
  button. Confinement is not weakened.

### FR-7: Health ("Status & help")

New optional group "Browser integration", present **only while integration is enabled**:
listener failed, manifest missing (or "can't check inside the snap"), extension not seen
yet, or OK with "last seen". It never counts as a problem. Its fix opens Settings → System.

### FR-8: Extension (`browser-extension/chrome/`)

- Plain JavaScript ES modules with no build step and no dependencies. Permissions are only
  `nativeMessaging` and `storage`. There is one content script on
  `https://meet.google.com/*`. Strict CSP: `script-src 'self'; object-src 'none'; base-uri 'none'`.
- Fixed ID through the manifest `key`: the Chrome Web Store item's public key, so unpacked
  and published builds share one ID. The store holds the private key; `package.sh` strips
  `key` from the store zip, because the store rejects it.
- Content script: a classic loader dynamically imports the module (exposed only to
  `meet.google.com` through `web_accessible_resources`; `use_dynamic_url` is not used, because
  it is unreliable with `chrome.runtime.getURL` imports, so Meet pages can detect the
  extension). It reads
  the meet code from the URL (`/[a-z]{3}-[a-z]{4}-[a-z]{3}/`) and detects in-call state,
  participants and the active speaker with a throttled `MutationObserver`. **All Meet DOM
  selectors live in `src/content/meet-dom.js`**, with several fallbacks each. If the
  participant or speaker selectors stop matching, it degrades to start/end events only.
  Speaker changes are debounced (stable for 400 ms).
- Service worker: owns the native port, reconnects with exponential backoff (1 s → 60 s),
  handles disconnects and `app_not_running`, and relays status to Meet tabs.
- Popup: is Scrivano running? Is it recording? Is auto-record on? Bilingual copy through
  `chrome.i18n` (`_locales/en`, `_locales/es`).
- Consent notice: while Scrivano records, the Meet tab shows a small, dismissible notice
  reminding the person to tell the participants. It is built with DOM APIs and
  `textContent` only, in a closed shadow root.

## 6. Non-Functional Requirements

- **Privacy:** no network requests, no remote code, no telemetry. Data stays in the local
  SQLite database.
- **Robustness:** every parser is bounded. A malformed peer can only cause its own
  connection to drop. The listener never blocks the UI thread, and DB writes happen on the
  listener thread with their own connection.
- **Performance:** the content script observes with a 250 ms throttle, and speaker events
  are at most 4/s sustained.
- **i18n:** every app string uses `tr!`/`trf!`, and the extension uses `chrome.i18n` (en, es).
- **Design system:** settings UI uses `components.rs` helpers and `theme.rs` tokens only.

## 7. Technical Constraints

- **Architecture diagram:**

```
 meet.google.com tab                      Chrome                       Scrivano (GUI process)
┌───────────────────┐  runtime msgs  ┌──────────────────┐ connectNative ┌──────────────────────────┐
│ content script    │ ─────────────▶ │ service worker   │ ────────────▶ │ scrivano-bridge (host,   │
│ meet-dom.js       │ ◀───────────── │ (owns the port)  │ ◀──────────── │ one per port, stdio)     │
│ consent notice    │   status       └──────────────────┘ 4-byte len NE └────────────┬─────────────┘
└───────────────────┘                        ▲ popup                     + JSON        │ JSON lines
                                             │                                         ▼ same uid (SO_PEERCRED)
                                                              $XDG_RUNTIME_DIR/scrivano/bridge.sock (0700/0600)
                                                                                       │
                                                      ┌────────────────────────────────▼───────────────┐
                                                      │ bridge listener thread → BridgeCore (pure)     │
                                                      │  ├─ ControlHub: Finish (auto-stop), useful time│
                                                      │  ├─ UI: auto-start via begin_capture           │
                                                      │  └─ SQLite: meeting_sessions / speaker events  │
                                                      └────────────────────────────────────────────────┘
                     transcription worker: assign_speakers(system segments, timeline) → speaker_label
```

- **Why a separate host binary:** Chrome spawns the host itself and talks over its
  stdin/stdout. Making the GUI the host would start a second GUI per port, which the
  single-instance lock forbids. A tiny relay keeps the GUI the single owner of devices and
  the database.
- **Why a Unix socket in `$XDG_RUNTIME_DIR`:** it is per-user, tmpfs, cleaned at logout and
  already used by the single-instance socket. `SO_PEERCRED` gives kernel-verified peer
  uids, so there are no ports, tokens or firewall prompts.
- **Snap:** snapd sets `XDG_RUNTIME_DIR=/run/user/$UID/snap.scrivano` for **every app of
  the snap**, so `scrivano` and `scrivano.bridge` share it, and the default AppArmor
  template allows sockets there. Chrome (deb) starts `/snap/bin/scrivano.bridge` like any
  program. **Limitation:** the Chromium *snap* cannot start native hosts outside its own
  confinement (it reads manifests from `~/snap/chromium/common/chromium/NativeMessagingHosts`
  and runs them inside its sandbox), so v1 supports deb/rpm/flatpak-less installs of Chrome,
  Chromium, Brave and Edge.
- **Platform:** the listener and host use Unix sockets and `SO_PEERCRED`/`getpeereid`,
  like `single_instance.rs`, so they are Unix-only today. The protocol crate is portable
  (only `peer` is `cfg(unix)`). Windows support follows `prp-windows-11.md` (named pipes, registry manifests).

## 8. Data Requirements

- Meeting rows and speaker events (§FR-4). Participant names are personal data: they are
  stored locally only, deleted with the recording, and never sent anywhere except to the
  AI provider the person already chose (as part of the transcript, like any voice name).
- Settings: `browser_integration` (bool, default false) and `meet_auto_record` (bool,
  default false) in `settings.toml`. Older files load with these defaults.

## 9. UI/UX Requirements

- Settings card "Browser integration" in Settings → System (design-system helpers:
  `card_frame`, `card_title_help`, `checkbox`, `secondary_button`, `ghost_button`,
  `callout`, `icon_text`). State is shown with icon + text, never colour alone.
- Health group and check as above.
- Extension popup: three status rows with text, not colour alone. Consent notice in Meet:
  one sentence, a dismiss button, and it does not come back for the same recording.

## 10. Risks & Assumptions

| Risk | Mitigation |
|---|---|
| Meet changes its DOM | Selectors isolated in one module with fallbacks; degrade to start/end; `selectorHealth()` reported in popup |
| Wrong speaker attribution (overlap, latency, echo) | Majority-overlap assignment; only system track relabelled; names are editable voice keys; manual "Change the voice" still works |
| Chrome Web Store publishing changes the ID | Upload a package that contains the same `key` (the store keeps that ID); otherwise update `EXTENSION_ID` and the `allowed_origins` together |
| Private key leak | Kept in `~/.config/scrivano-dev/` (0600), never in the repo; `*.pem` git-ignored |
| Abuse through the socket | same-uid only, bounded parsing, rate limits, no command can read data back except `status` |
| Recording without consent | Auto-record is opt-in and off by default; consent reminder in Meet; window raised on auto-start |
| Listener failure | Logs plus status only (FR-0) |

Assumptions: the person runs Chrome/Chromium/Brave/Edge from a deb/rpm (not the Chromium
snap); Meet shows an active-speaker indicator in the DOM.

## 11. Out of Scope (v1) and Test Plan

Out of scope: **tab audio capture** (`chrome.tabCapture` or `getDisplayMedia`) as an
alternative audio source is a future phase; auto-launching the GUI from the host; Zoom/Teams
web; Firefox (different manifest locations and IDs); Windows/macOS hosts; Chrome Web Store
publishing.

Test plan:

- Protocol crate: (de)serialization of every message, validation bounds (each limit ±1),
  unknown type and version, control characters, framing (native-endian prefix, oversized
  inbound discarded, oversized outbound refused, truncated prefix and body), token bucket.
- Bridge crate: relay with a temp socket (round-trip, app not running answers
  `app_not_running`, invalid message gets an `error` and is not forwarded).
- App: `BridgeCore` state machine (attach, auto-start request, auto-stop only for
  auto-started, disabled = inert); listener (temp socket round-trip, bind failure handled,
  stale socket replaced); meeting store CRUD, cap and delete; migration on a legacy DB;
  `assign_speakers` (majority, ties, null speaker, gaps, empty timeline = current labels);
  manifest generation per browser, snap detection and copy command; health check present
  only when enabled; ID derived from the manifest key equals `EXTENSION_ID`.
- Extension (`node --test`): meet-code parsing, message builders and sanitising, backoff,
  speaker debounce, ID derivation from `manifest.json`.
- Manual (not automatable here): load unpacked in Chrome, join a real Meet, check status,
  auto-start/stop, labels and the consent notice.

## 11b. Follow-up (app 2.2.1, extension 0.1.1): your name, several speakers, split segments

**Your own voice gets your name.** The extension learns your name from your own tile
(the "Reframe"/"Backgrounds and effects" controls) and sends `self_identified {meet_code,
name}` once per meeting (again if it changes). The app keeps it with the meeting
(`meeting_sessions.self_name`, nullable, added by an idempotent migration) and labels
microphone segments with it; without it they stay "Micrófono".

**Several remote speakers at once.** `readActiveSpeakers` returns everyone speaking
(page order, no repeats; `[]` nobody; `undefined` unreadable markers, as before). The
tracker debounces *sets* (same names in another order = same set) and the extension sends
`speakers_changed {meet_code, names[], at}`. Storage keeps one `meeting_speaker_events`
row per change: the whole set as JSON in the new nullable `names_json` column and its
first name in the legacy `name` column (rows from 2.2.0 read as one-name sets; a
downgraded app still reads one speaker). The legacy `speaker_changed` maps to a one-name
set. `MAX_SPEAKER_EVENTS_PER_SESSION` still applies. A segment gets the set that covers
most of its duration (ties: earliest; no overlap: channel label), labelled in the
interface language with `i18n::join_names` ("Ana y Luis", "Ana, Luis y Marta" / "Ana and
Luis"). Speaking time in the meeting card counts every name of a set.

**Split system-track segments at speaker changes.** Whisper runs with token timestamps;
tokens are grouped into words (`transcription::words_from_tokens`, special tokens
dropped) and carried through the speech windows into track time. `speaker_split` (pure)
cuts a system-track segment before the word whose start is closest to each change of the
speaker set inside it, merges pieces shorter than 0.5 s or without text into a neighbour,
and merges neighbours that end up with the same label. Without a timeline, for the
microphone track, or without word times, segments stay exactly as before. Exports need no
change (pieces are ordinary segments).

**Compatibility.** Still `protocol_version: 1`; the new messages are additive. The app's
`status` lists `features: ["self_identified", "speakers_changed"]` (omitted when empty).
The extension sends the new messages only when the last status listed them, otherwise the
legacy `speaker_changed` (first name) and no self name. Extension 0.1.0 + app 2.2.1 and
extension 0.1.1 + app 2.2.0 both work. The host relays through the shared protocol crate,
so it accepts the new types with the app that ships it.

**Robustness.** After an extension reload or auto-update, the orphaned content script
in an open Meet tab tears itself down once (timers, observer, notice) instead of throwing
"Extension context invalidated" (`content/runtime-guard.js`).

Not verified automatically: the quality of Whisper's token timestamps on real meetings
(they are marked experimental in whisper.cpp), and Meet's multi-speaker markup beyond the
call checked on 2026-12-15.

## 11c. Follow-up: proof that the recording notice was sent, and late joiners

Colombian habeas data asks that everyone recorded is told. The consent notice's "Notify in
chat" fills Meet's chat box (the person presses Send; the extension never sends).

**Proof of sending.** After filling the box the extension watches the chat (up to 2 min)
for a new message containing the exact notice text. An emptied chat box is not a send (it
would record proof of a notice nobody saw). On a detected send only, the notice reads "Notice sent in the chat." and the
extension sends `consent_notice_sent {meet_code, sent_at, participants[]}` (the other
participants at that moment, never the person's own name; bounded like `participants`).
It is optional: advertised as `consent_notice_sent` in `status.features`, still
`protocol_version: 1`, never sent to apps that do not list it. The host relays it through
the shared crate; the app's listener rate-limits it with the participant updates.

**Storage.** While that meeting is being recorded the app appends a row to
`meeting_consent_notices (id, session_id, sent_at_ms, participants JSON, created_at)`
(index on `session_id, sent_at_ms`; created by the idempotent `meeting::migrate`; at most
200 rows per capture session; deleted with the session or the permanent delete of the
recording). A recording can have several notices. The meeting card of the recording lists
each one ("Aviso de grabación enviado en el chat · 10:03 · 5 participantes", names on
hover). The JSON export has no meeting metadata, so the notices are not exported.

**Late joiners.** The participants present when the notice was sent (or dismissed) are the
baseline. While recording, newcomers are collected and, after 15 s without new joins, the
notice returns (even if dismissed) naming them. People who leave and rejoin are not new;
the baseline resets with each recording and meeting.

Not verified in a live call: the chat message selectors and both send signals.

## 11d. Follow-up: whisper vocabulary, marked moments, presentation chapters, one panel

**Whisper vocabulary.** The initial prompt is the person's glossary first, then the
meeting's participant names (your own name included), then the meaningful words of the
meeting title (no stop words, numbers or words under 3 letters), deduplicated without case
and within the glossary's 600-character cap; the glossary is never dropped. Without meeting
data the prompt is exactly the glossary prompt.

**Marked moments.** `recording_moments (id, session_id, recording_id, offset_sec, kind,
label, source, created_at, legacy_highlight_id UNIQUE)`, created by the idempotent
`moments::migrate`, which copies the old `highlights` once. The app's "Mark" (button, tray,
Ctrl+Shift+M) is saved as kind `none`, source `app`; `moment_marked` from Meet (feature
`moment_marked`) is stored while that meeting is recorded, source `meet`, at the
recording offset of `at_ms` (latency bounded to 2 s, frozen while paused). The kind can be
changed and moments deleted in the recording's "Moments and chapters" card. Markers sit
above their segment in the transcript (click to play). They reach the AI notes (as
«marcas» on the segment where they happen) and Markdown/JSON exports (JSON key `moments`,
which replaces `highlights`). Deleted with the capture session or the recording. At most
500 per session.

**Presentation chapters.** `meeting_presentation_events (id, session_id, offset_sec,
presenting, presenter, created_at)` (at most 2000 per session). `chapters::chapters` (pure)
turns them into chapters: a start opens one, a stop or another presenter closes it, an
unknown presenter adopts a late name, chapters under 1 s are dropped, an open one ends with
the recording. Shown as dividers in the transcript and listed in the card; they reach the
AI notes and exports. The Meet selectors for presentations are **not verified in a live
call**; they fail soft (nobody presents). There are no join/leave chapters: participants
are stored as a set without times.

**Terms of Use.** Scrivano records nothing until the current terms (`terms::TERMS_VERSION`)
are accepted (first-run assistant or a one-time screen). Until then `status.reason` is
`terms_not_accepted`, `auto_record_enabled` is false and automatic starts are ignored.

**One panel in Meet.** The consent notice and the mark control are one draggable Scrivano
panel (`scrivano-pill.js`); only its position is stored (`chrome.storage.local`). Marking
also works with Ctrl+Alt+B outside text fields.

## 12. Open Questions

- Should the host auto-launch Scrivano when it is not running (needs a desktop-file launch
  that works inside and outside the snap)?
- ~~Should the local participant ("You") from Meet be used to name the microphone voice?~~
  Yes, since 2.2.1 (see 11b).
- Publish to the Chrome Web Store (same key) or keep load-unpacked only?
- Should a disconnect of the extension for longer than N minutes count as "meeting ended"?
