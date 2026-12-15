# Scrivano for Google Meet (browser extension)

Optional companion for the Scrivano desktop app. While you are in a Google Meet call it
tells Scrivano:

- when the call starts and ends (Scrivano can start and finish the recording for you, if
  you turn that on),
- the meeting title and code,
- the participant names and who is speaking.

Scrivano stores this with the recording and labels the transcript with the names of the
people who spoke. **The extension does not record audio.** Scrivano still records your
microphone and the computer's sound itself. Without the extension Scrivano works exactly
the same.

Works in Google Chrome, Chromium, Brave and Microsoft Edge (Manifest V3).

## Privacy

Nothing leaves your computer. The extension makes no network requests, loads no remote
code and only talks to the Scrivano app on the same computer through Chrome Native
Messaging. See [`docs/privacy.html`](docs/privacy.html).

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
automatically are ever finished by the extension. While Scrivano records, Meet shows a
small reminder to tell the participants. Always ask for their consent.

## Development

- No build step and no dependencies: plain JavaScript ES modules.
- Tests: `node --test 'browser-extension/chrome/tests/*.test.mjs'` (Node 22 or newer).
- Package for the store: `bash browser-extension/chrome/package.sh` builds
  `browser-extension/chrome/dist/scrivano-meet-v<version>.zip`.
- Releases and the version checklist: see [`AGENTS.md`](AGENTS.md).

Protocol and architecture: `PRPs/prp-meet-browser-bridge.md`.
