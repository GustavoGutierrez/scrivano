# Scrivano for Google Meet — Agent Instructions

The extension in `chrome/` connects Google Meet to the Scrivano desktop app through Chrome
Native Messaging. Design, protocol and security model: `../PRPs/prp-meet-browser-bridge.md`.

## Quickstart

No build step, no package manager, no dependencies.

1. Open `chrome://extensions/` and turn on Developer mode.
2. Click **Load unpacked** and select `browser-extension/chrome`.
3. After edits, click the reload icon on the extension card and reload the Meet tab.
4. Logs: the service worker console (the "service worker" link on the card) and the Meet
   tab's DevTools console. Every line starts with `[Scrivano]`.
5. Tests: `node --test 'browser-extension/chrome/tests/*.test.mjs'`.

For a working connection Scrivano must run with Settings > System > Browser integration on,
and the host manifest must be installed (see `README.md`).

## JavaScript conventions

- Modern JavaScript (ES2022) as native ES modules. No transpiler, no bundler, no npm
  dependencies.
- Content scripts cannot be modules: `src/content/loader.js` (classic) dynamically imports
  `src/content/main.js`. Those modules are listed in `web_accessible_resources` for
  `https://meet.google.com/*` only.
- Pure logic (protocol builders, code parsing, backoff, speaker debounce, DOM readers)
  stays free of `chrome.*` so `node --test` can import it.
- Build DOM with `createElement` and `textContent`. Never use `innerHTML`, `eval`, remote
  scripts or network requests (a test enforces this).
- 2-space indentation, single quotes, semicolons.

## Architecture

| Component | File | Runs in |
|---|---|---|
| Content script | `src/content/main.js` (+ `meet-dom.js`, `speaker-tracker.js`, `chat-notice.js`, `late-joiners.js`, `moment-shortcut.js`, `presentation-tracker.js`, `runtime-guard.js`) | Meet tab (isolated world) |
| In-call panel | `src/content/scrivano-pill.js` (+ `brand.js` palette, `brand-mark.js` logo) | Meet tab: the ONLY floating element the extension adds |
| Service worker | `src/background/service-worker.js` | Extension worker; owns the native port |
| Popup | `src/popup/popup.{html,js,css}` | Toolbar popup |
| Shared | `src/shared/{protocol,meet-code,backoff}.js` | Imported by all of the above |
| Native host | `crates/scrivano-bridge` (Rust) | Process started by Chrome |
| App listener | `src/bridge/` (Rust) | Scrivano, `$XDG_RUNTIME_DIR/scrivano/bridge.sock` |

**Message flow:**

| From → To | Mechanism | Messages |
|---|---|---|
| Content → Service worker | `chrome.runtime.sendMessage` | `{kind:'meet_event', message}` (protocol message), `{kind:'dom_health'}`, `{kind:'get_status'}` |
| Popup → Service worker | `chrome.runtime.sendMessage` | `{kind:'get_status'}` → `{status, domHealth}` |
| Service worker → Host | `port.postMessage` (native messaging, 4-byte length + JSON) | `hello`, `get_status`, `meeting_started`, `participants`, `speaker_changed`, `speakers_changed`*, `self_identified`*, `consent_notice_sent`*, `moment_marked`*, `presentation_changed`*, `meeting_ended` |
| Host → App | Unix socket, JSON lines, same uid only | Same messages, validated again |
| App → Host → Service worker | Same path in reverse | `status{app_running, recording, auto_record_enabled, reason?, features?, recording_since_ms?}`, `error{code, message}` |
| Service worker → Content | `chrome.tabs.sendMessage` | `{kind:'status', status}` (drives the Scrivano panel) |
| Service worker → Popup | `chrome.storage.session` | `status`, `domHealth` |

\* Optional messages: sent only when the app's last `status` listed them in `features`
(`speakerMessage` / `selfMessage` / `consentNoticeMessage` in `protocol.js`); otherwise the
legacy `speaker_changed` (first name) is sent, and the self name and the notice proof are
skipped. `consent_notice_sent {meet_code, sent_at, participants[]}` (feature
`consent_notice_sent`) says the person sent the recording notice in the chat, with the other
participants present then (never your own name); the app stores it with the recording.
`moment_marked {meet_code, at_ms, kind}` (feature `moment_marked`; kind `none`, `decision`,
`task` or `important`) marks the current moment; `presentation_changed {meet_code, at_ms,
presenting, presenter?}` (feature `presentation_changed`) says someone started or stopped
presenting (`presenter` only while presenting, and only when Meet shows a name). The app
keeps both only while it records that meeting and turns them into transcript markers and
chapters. Older apps reject unknown types, so
new optional messages always go behind a feature, within the same `PROTOCOL_VERSION`. The
extension reads `status` fields one by one and ignores unknown ones. `reason` can be
`app_not_running` (from the host) or `terms_not_accepted` (Scrivano runs but its Terms of
Use were not accepted: it ignores automatic starts; the popup says why).
`recording_since_ms` (optional, apps from this version) is the epoch ms the recording clock
started from, pauses excluded, only while it runs; the panel shows "Recording · m:ss" with
it and just "Recording" without it.

### In-call panel (`scrivano-pill.js`)

One floating element in a closed shadow root, shown only while Scrivano records this call.
Collapsed: the Scrivano mark, a red dot and "Recording · 12:34", plus an amber dot while the
notice is pending. Click, Enter or Space expands it: **Mark moment** and its three kinds
(also Ctrl+Alt+B, shown as a hint; hidden when the app does not advertise
`moment_marked`), **Notify in chat** with the notice state (pending → message ready →
sent HH:MM, or copied/failed), **Got it** (dismiss = the people in the call now are the
late-joiner baseline), the short responsibility note with the full text in a
`<details>`, and **Hide**. Recording start and late joiners open it for `ATTENTION_MS`
(8 s) and it collapses again unless the person touched it. It is draggable (pointer
events), kept inside the window, repositioned on resize, and only `{x, y}` is stored in
`chrome.storage.local` (`scrivanoPanelPosition`). Default: bottom-left, above Meet's
control bar. Region with `aria-label`, `aria-expanded` on the toggle, a polite live region,
a visible focus ring, no transitions under `prefers-reduced-motion`. Colours come from
`brand.js` (the app's dark theme; every text pair is at least 6.9:1); the logo is drawn
with `createElementNS` (no image files, no markup strings). Tests:
`tests/scrivano-pill.test.mjs`, `tests/brand-mark.test.mjs`.

All content-script calls to `chrome.*` go through `runtime-guard.js`: after an extension
reload or update the orphaned script tears itself down once instead of throwing
"Extension context invalidated".

The service worker validates every outgoing message again (`isValidOutgoing`). The host and
the app validate it a third time, with the same limits (`LIMITS` in `protocol.js` mirrors
`crates/scrivano-bridge-protocol`). Change both sides together and bump `PROTOCOL_VERSION`
for incompatible changes.

## Meet DOM

All Meet selectors are in `src/content/meet-dom.js`. Meet's markup is not an API and
changes. When detection breaks:

1. Open a real call. In the popup, **Speaker detection** says "Start and end only" when the
   participant or speaker selectors stop matching.
2. Inspect a participant tile and update `TILE_SELECTORS`, `TILE_NAME_SELECTORS` or
   `SPEAKING_SELECTORS`. Keep the old candidates as fallbacks.
3. Update the fake-DOM cases in `tests/meet-dom.test.mjs`.

Start and end detection (URL plus in-call controls) must keep working even when everything
else fails.

Presentations (`readPresentation`, `PRESENTATION_NAME_RE`, `SELF_PRESENTING_SELECTORS`,
`SELF_PRESENTING_TEXTS`) are **not verified in a live call yet**. They fail soft: any
error or unmatched markup reads as "nobody presents", so the worst case is no chapters.
`presentation-tracker.js` (pure) only reports a change after it holds for 1.5 s.

The mark shortcut is Ctrl+Alt+B (`moment-shortcut.js`), checked against Meet's documented
shortcuts (Ctrl+D, Ctrl+E, Ctrl+Alt+{M,H,C,P,T,K,J,S,I}, Shift+M, Shift+R, …) but not
against every OS or window-manager binding. It is ignored while typing in a text field.

The panel's **Notify in chat** button (`chat-notice.js`) uses `CHAT_INPUT_SELECTORS`
and `CHAT_TOGGLE_SELECTORS` (`findChatInput`, `findChatToggle`). These are **not verified in
a live call yet**. It only fills the chat box (never sends) and never overwrites a draft; if
the chat cannot be found within ~3 s it copies the message to the clipboard and says so in
the panel. Tests: `tests/chat-notice.test.mjs`.

After filling the box, `watchChatSent` waits up to 2 min for the person to press Send:
a new chat message containing the exact text (`CHAT_MESSAGE_SELECTORS`, `readChatMessages`).
This is **not verified in a live call yet**. An emptied chat box is deliberately not a send:
it would record proof of a notice nobody saw, so a broken selector means no record, never a
false one. Only a detected send changes the notice to "Notice sent HH:MM",
sends `consent_notice_sent` and sets the late-joiner baseline.

Late joiners (`late-joiners.js`, pure): the people in the call when the notice was sent (or
dismissed) are the baseline. While Scrivano records, anyone else who appears is collected
and, after 15 s without new joins, the notice comes back (even if dismissed) naming them
(first 3, then "and N more"), opening the panel for a few seconds. People in the baseline who leave and rejoin are not new. The
baseline resets when the recording stops or a new meeting starts. Tests:
`tests/late-joiners.test.mjs`.

Verified in a live call on 2026-12-15:

- Name: `span.notranslate:not([aria-hidden])` inside `[data-participant-id]`.
- Icons are `<i class="google-symbols notranslate">ligature</i>` or
  `<i class="google-material-icons notranslate">ligature</i>`; their text ("devices",
  "frame_person", …) is never a name (`isIcon`).
- Speaking: the ring `.IisKdb` loses the class `gjg47c` while that tile speaks
  (`.IisKdb:not(.gjg47c)`). Several tiles can speak at once; `readActiveSpeakers` returns
  all of them in page order.
- Your own tile has no `data-self-name`. It shows the "frame_person" / "visual_effects"
  controls only before joining or on hover, so `learnSelfNames` remembers the name then
  (`state.selfNames`) for the rest of the call.

## Manifest permissions

Only `nativeMessaging` and `storage`, plus one content script on `https://meet.google.com/*`.
No host permissions and no optional permissions. Any new permission needs a PRP update.

## Privacy texts stay in sync

Any change to what the extension reads, stores, sends or its permissions must update, in
the same change: `docs/privacy.html`, the site's `extensionPrivacy` document
(`site/src/i18n/es.ts` and `en.ts`, saying the same thing, with a new date and
`effectiveDateIso`), the extension paragraphs in `site/src/i18n/legal-{es,en}.ts` (privacy
and cookie policies), and the Chrome Web Store "Privacy practices" declarations (single
purpose, permission justifications, data types). `tests/privacy-sync.test.mjs` checks that
every declared permission, the content-script origin and every `chrome.storage.*` area the
code uses appear in those texts; it cannot check the rest, so read them.

The `key` field holds the Chrome Web Store item's **public** key (dashboard → Package → "View
public key"), so the unpacked extension has the same ID as the published one
(`fengdkpabpjfamabjklednejcjoabhaa`). The store keeps the private key; there is none to keep
locally. Never commit `*.pem`, `*.crx`, `*.zip`, `.env*`, `*.key` or `credentials.json` (all
git-ignored).

## Packaging

```bash
bash browser-extension/chrome/package.sh   # dist/scrivano-meet-v{VERSION}.zip
```

It needs `node` to read the version from `manifest.json`, and it packages production files
only through its `INCLUDE` allow-list (plus the repository `LICENSE`). It removes the `key`
field from the packaged manifest, because the Web Store rejects uploads that contain it. It refuses to build
if anything that looks like a private key or secret ends up in the package.

## Release (manual publishing)

1. Bump the version in every location (table below) and commit.
2. Tag `extension-vX.Y.Z` and push the tag. App releases use `vX.Y.Z` tags, and
   `extension-release.yml` only matches `extension-v*`.
3. The workflow checks that the tag equals `manifest.json`'s version, runs the tests and
   `package.sh`, and attaches the zip to its own GitHub Release.
4. Download the zip from the release and upload it **by hand** in the Chrome Web Store
   developer dashboard. There is no store API automation and no store credentials anywhere.

**Extension ID:** the store item already exists, and its ID `fengdkpabpjfamabjklednejcjoabhaa`
is what the host manifest's `allowed_origins` and `EXTENSION_ID` (Rust and JS) expect. If
the item were ever recreated, copy its new public key into `manifest.json` and update
`EXTENSION_ID` in `crates/scrivano-bridge-protocol/src/lib.rs` and `src/shared/protocol.js`
together.

## Version bump — all locations

| File | Line/Pattern | Notes |
|---|---|---|
| `browser-extension/chrome/manifest.json` | `"version": "X.Y.Z"` | **Source of truth.** `package.sh`, the release workflow and the `hello` message read it. |
| Git tag | `extension-vX.Y.Z` | Must equal the manifest version, or the workflow fails. |

The protocol version (`PROTOCOL_VERSION` in `src/shared/protocol.js` and
`crates/scrivano-bridge-protocol/src/lib.rs`) is separate. Bump it only for incompatible
message changes, on both sides at once.
