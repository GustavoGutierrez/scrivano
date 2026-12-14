# Security policy

Scrivano records conversations and stores transcripts, notes and API keys on the user's
computer, so we take security reports seriously.

## Supported versions

| Version | Supported |
|---|---|
| 2.0.x (latest release) | Yes |
| Older than 2.0 | No: please update |

Fixes ship in a new patch release (Snap Store `stable` and GitHub Releases). The macOS
build is experimental, but security fixes apply to it too.

## Reporting a vulnerability

**Please do not open a public issue, discussion or pull request for a vulnerability.**

Report it privately through GitHub:

1. Open the repository's **Security** tab.
2. Choose **Report a vulnerability**.
3. Include:
   - the affected version and how it was installed (snap, release binary, from source)
   - your operating system
   - what an attacker can do, and under which conditions
   - steps or a proof of concept to reproduce it
   - any fix you suggest

Never include real recordings, transcripts or credentials. Use synthetic data.

### What to expect

- An acknowledgement within **7 days**.
- An initial assessment (severity, whether we can reproduce it) within **14 days**.
- For confirmed issues, a fix and a GitHub security advisory. We will agree on a disclosure
  date with you, normally within 90 days of the report. We will credit you in the advisory
  unless you prefer otherwise.

Scrivano is maintained by one person in their spare time. These are targets, not
contractual deadlines.

## Scope

In scope, for example:

- Audio, transcripts, notes or credentials leaving the computer without the user's
  explicit consent, or bypassing the confirmation that shows the provider, model and text.
- API keys or sign-in tokens written to `settings.toml`, logs or other readable files, or
  the credentials fallback file (`credentials.json`) created without `0600` permissions.
- Model downloads that skip the pinned SHA-256 check, or a way to make the app load a
  tampered model or sidecar binary.
- Path traversal or arbitrary file writes through recording folders, imports or exports.
- Code execution through crafted audio files, model files or responses from AI servers.
- The snap gaining access beyond its declared interfaces.

Out of scope:

- Attacks that need an attacker who already controls the user's account or computer.
- Text that a configured AI server returns, as long as it is only shown or stored as text.
  The app treats it as untrusted.
- Remote providers that the user configured and approved, receiving the text the user
  agreed to send.
- Vulnerabilities in third-party dependencies with no demonstrated impact on Scrivano.
  Please report those upstream. Reports that do affect Scrivano are welcome.
- Missing hardening that cannot be exploited (for example, the lack of code signing on the
  experimental macOS build).

## How Scrivano protects data

- Recording, transcription and the integrated AI run locally. There is no telemetry.
- Sending text to a remote provider is opt-in, needs each host confirmed, and shows the
  exact text first.
- Credentials live in the system keyring: Secret Service on Linux, Keychain on macOS.
- Models are pinned to a fixed Hugging Face commit and verified by SHA-256.
- Every release passes a security gate before it is published: dependency audit, secret
  scan and artifact provenance.
