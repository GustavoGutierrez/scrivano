# Auto-connection request for `scrivano` (draft, not posted)

Post this in the **store-requests** category of https://forum.snapcraft.io as the snap
publisher. Title suggestion:

> Auto-connect request: `audio-record` and `pulseaudio` for `scrivano`

---

Hello,

I'm the publisher of **scrivano** (https://snapcraft.io/scrivano), a desktop app that
records meetings, classes and voice notes and transcribes them **locally** with Whisper.
No audio or text leaves the device; there is no account, cloud service or telemetry.

I'd like to request **auto-connection** of these interfaces:

| Interface | Why the snap needs it |
|---|---|
| `audio-record` | Recording the microphone is the app's primary function. Without it the first recording a new user makes is silent. |
| `pulseaudio` | Scrivano talks to the PulseAudio / PipeWire-pulse server to list input and output devices (`pactl`) and to capture the output monitor, so the other person in a video call is recorded too. `audio-record` alone does not give access to device enumeration or monitor sources on core22. |

### Why manual connection is a problem for this snap

- The audience is non-technical (people recording their own meetings). Today they must
  open a terminal and run `sudo snap connect scrivano:audio-record` and
  `sudo snap connect scrivano:pulseaudio`, which most of them never do: the app looks
  broken (silent recordings).
- The app now detects missing connections itself (`snapctl is-connected`) and guides the
  user to *Settings > Applications > Scrivano*, but that page is not available on every
  desktop, and the user still has to find two switches before the first recording.
- Recording only starts after an explicit click on "Iniciar grabación"; a visible
  recording indicator and timer are always shown, and the first-run assistant reminds the
  user to inform participants before recording.

### Precedents

Other audio recording and conferencing snaps have `audio-record` (and, where device
selection is needed, `pulseaudio`) auto-connected, for example audio editors and
video-conferencing clients. Scrivano's use is the same: user-initiated capture in the
foreground of a desktop app.

### Details

- Snap name: `scrivano`
- Confinement: `strict`, base `core22`
- Source code: https://github.com/GustavoGutierrez/scrivano
- Plugs declared by the app: `audio-playback`, `audio-record`, `pulseaudio`, `network`,
  `home`, `removable-media`, `desktop`, `desktop-legacy`, `x11`, `wayland`, `unity7`,
  `opengl`. Only `audio-record` and `pulseaudio` are part of this request (the others are
  auto-connected already or not needed by default).

Thank you for considering it.
