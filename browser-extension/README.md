# Scrivano for Google Meet (browser extension)

Optional companion for the Scrivano desktop app. While you are in a Google Meet call it
tells Scrivano:

- when the call starts and ends (Scrivano can start and finish the recording for you, if
  you turn that on),
- the meeting title and code,
- the participant names and who is speaking,
- while it records: the moments you mark (**Mark moment**, Ctrl+Alt+B) and when someone
  starts or stops presenting, so Scrivano can show markers and chapters in the
  transcript.

Scrivano stores this with the recording and labels the transcript with the names of the
people who spoke. **The extension does not record audio.** Scrivano still records your
microphone and the computer's sound itself. Without the extension Scrivano works exactly
the same.

Works in Google Chrome, Chromium, Brave and Microsoft Edge (Manifest V3).

## Privacy

Nothing leaves your computer. The extension makes no network requests, loads no remote
code and only talks to the Scrivano app on the same computer through Chrome Native
Messaging. It stores only the connection status (session storage) and the position of the
Scrivano panel on the page (local storage). It reads the chat only to confirm that you sent
its own heads-up, writes to the clipboard only when the chat box can't be filled, and never
reads the clipboard. See [`docs/privacy.html`](docs/privacy.html) and the site's
[privacy policy](https://gustavogutierrez.github.io/scrivano/en/extension/privacy/) (the one
the Chrome Web Store links to).

## Install (load unpacked)

1. Open `chrome://extensions` (or `brave://extensions`, `edge://extensions`).
2. Turn on **Developer mode**.
3. Click **Load unpacked** and select the `browser-extension/chrome` folder.
4. Check that the extension ID is `fengdkpabpjfamabjklednejcjoabhaa`. The fixed `key` in
   `manifest.json` makes it the same on every computer, and Scrivano only accepts this ID.

## Connect it to Scrivano

1. In Scrivano: **Settings > System > Browser integration**. Turn on **Connect with the
   browser extension** and save.
2. Press **Install for my browsers**. Scrivano writes the native messaging host manifest
   `com.scrivano.bridge.json` into each browser it finds:

   | Browser | Folder |
   |---|---|
   | Google Chrome | `~/.config/google-chrome/NativeMessagingHosts/` |
   | Chromium | `~/.config/chromium/NativeMessagingHosts/` |
   | Brave | `~/.config/BraveSoftware/Brave-Browser/NativeMessagingHosts/` |
   | Microsoft Edge | `~/.config/microsoft-edge/NativeMessagingHosts/` |

   The manifest points to `scrivano-bridge`, the small program next to the Scrivano binary
   that relays messages. It allows only `chrome-extension://fengdkpabpjfamabjklednejcjoabhaa/`.
3. Restart the browser if it was open. The extension popup should say **Scrivano: Connected**.

### Snap

A strict snap cannot write to hidden folders in your home. In the snap, **Install for my
browsers** saves the manifest to `~/snap/scrivano/common/com.scrivano.bridge.json` and
shows a command to copy it, with a **Copy command** button. Paste it into a terminal. The
manifest's `path` is `/snap/bin/scrivano.bridge`.

The Chromium *snap* cannot start programs from other snaps, so it is not supported. Use
Chrome, Brave or Edge from their .deb/.rpm packages.

### Manual manifest (any install)

```json
{
  "name": "com.scrivano.bridge",
  "description": "Scrivano browser bridge",
  "path": "/absolute/path/to/scrivano-bridge",
  "type": "stdio",
  "allowed_origins": ["chrome-extension://fengdkpabpjfamabjklednejcjoabhaa/"]
}
```

Save it as `com.scrivano.bridge.json` in the folder of your browser from the table above.

## Automatic recording and consent

With **Start and finish recording automatically for Meet calls** on (off by default),
joining a call starts a recording and leaving it finishes it. Only recordings that started
automatically are ever finished by the extension, and nothing starts until you accept
Scrivano's Terms of Use in the app. While Scrivano records, Meet shows one small, draggable
Scrivano panel: the elapsed time, an amber dot while the participants were not told yet,
**Mark moment** (plain, decision, task or important) and a reminder to tell the
participants. Its **Notify in chat** button writes a short
heads-up in the Meet chat that asks the participants to reply, for you to send (it never
sends it itself); if the chat can't be filled, the message is copied to the clipboard
instead. When someone joins after the heads-up, the reminder comes back. Once the extension
sees the heads-up in the chat, Scrivano saves the time and the participants present with the
recording.

**These tools help you inform people; they do not get consent for you.** If you use Scrivano, you are responsible for telling every participant, in good time and before you start, that the meeting is being recorded and transcribed, for getting their consent where the law requires it, and for complying with the laws of your country. Scrivano is a tool: its authors are not responsible for how recordings are used or for their legal consequences.
Where the law requires consent, silence often is not consent (for example under Colombia's
Ley 1581 de 2012). Respect anyone who says no and delete a recording when someone asks. If
you send a transcript to an AI provider, tell the participants that too. The popup shows a
short version of this note, with the full text one click away.

## Development

- No build step and no dependencies: plain JavaScript ES modules.
- Tests: `node --test 'browser-extension/chrome/tests/*.test.mjs'` (Node 22 or newer).
- Package for the store: `bash browser-extension/chrome/package.sh` builds
  `browser-extension/chrome/dist/scrivano-meet-v<version>.zip`.
- Releases and the version checklist: see [`AGENTS.md`](AGENTS.md).

Protocol and architecture: `PRPs/prp-meet-browser-bridge.md`.
