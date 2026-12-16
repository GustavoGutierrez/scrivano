# Error codes

Every failure is `{"ok":false,"error":{"code","message",...details}}`. `code` is stable; the
message is for humans. Collected from `crates/*/src` (string literals and `CommandError`
constructors) and confirmed live where marked ✓. "Sent?" says whether input reached the page.

General rule: never retry blindly, never invent the missing data, and treat a cancelled or
timed-out mutation as possibly applied (inspect the page).

## Request and validation

| Code | Meaning | What to do |
| --- | --- | --- |
| `INVALID_ARGUMENT` ✓ | Value out of range or inconsistent (limits, `x`/`y` vs `ref`, `select` value+label, snapshot `scope` not found: message `SCOPE_NOT_FOUND: <sel>`) | Fix the params using `commands.md` limits |
| `COMMAND_ERROR` ✓ | Generic: serde errors (unknown field/method, missing `params`), `Unknown space`, `Maximum 8 live/closing spaces`, `Only HTTP(S) without credentials`, `ENGINE_UNAVAILABLE: …` (protocol-only build) | Read the message. Unknown space → `space.list`. Space limit → close spaces. Engine unavailable → build with `--features cef-engine` |
| `UNSUPPORTED_ACTION` | Feature not compiled in or not available on this platform (e.g. `crux` without the feature, `serve` without CEF) | Use a build/platform that supports it |
| `UNSUPPORTED_CONDITION` ✓ | `wait` `response` condition | Use `networkQuiet`, `selector` or `text` |
| `UNSUPPORTED_FORMAT` | Screenshot format other than png | Use png |
| `USE_PRESS` ✓ | Control character (`\n`, `\t`…) in `type`/`fill` text | Split text and send `press` `Enter`/`Tab` |
| `INVALID_KEY` ✓ | Unknown key or chord | Use the key names in `commands.md` § Input |
| `AX_UNAVAILABLE` | `snapshot`/`find` `mode:"ax"`: a DevTools step on the page failed (`step`, `retry:"mode:dom"`); never replaced silently by the DOM probe. A cross-origin frame whose own session fails is not an error: its nodes come from the DOM probe and say `derivation:"dom-js"` | Retry once, or use `mode:"dom"` |
| `UNKNOWN_SPACE` ✓ | `spaceName` / `space:"@name"` names no open space (spec 053) | `space.list` (each has `name`), or `space.create {name, reuse:true}` |
| `SPACE_NAME_TAKEN` ✓ | `space.create {name}` with a name an open space already has (`details.name`, `details.space`) | Pass `reuse:true` to get that space, or pick another name |

## Targets, refs and focus (nothing sent)

| Code | Meaning | What to do |
| --- | --- | --- |
| `STALE_REFERENCE` ✓ | Element removed/replaced, document navigated, frame gone, unknown ref, or (with `revision`) the DOM mutated since that snapshot | New `snapshot`, use its refs; drop `revision` unless you need strict mode |
| `NO_TARGET` ✓ | Point hits no actionable element | Snapshot and act by ref |
| `NO_FOCUS` ✓ | `type`/`fill`/`clear` without an editable focused element | Pass `ref`, or click the field and check `focus.after.editable` |
| `TARGET_OBSCURED` | Hit-test at the ref's point found another element (`obscuredBy` in details) | Close the overlay/modal (maybe `consent`), scroll, or pick the covering element |
| `OUT_OF_VIEWPORT` ✓ | Point outside the viewport (`point`/`viewport` or `x`,`y`,`width`,`height` in details) | Use a ref (auto scroll-into-view) or `scrollTo` first |
| `INVALID_TARGET` | `select` ref is not a `<select>` | Pick the `combobox` node of the select |
| `OPTION_NOT_FOUND` ✓ | `select` value/label not among the options | Snapshot the `<select>` and use an existing option |
| `UNSUPPORTED_FRAME` | Cross-origin ref used for `screenshot` element or `consent`, or frames nested > 4 cross-origin levels | Use clip capture / a same-origin target |
| `PROBE_FAILED` | The in-page probe did not answer | Check `status` (`phase`, `dialog`); retry later; do not guess targets |
| `DIALOG_OPEN` ✓ | A JS dialog blocks the page | `status.dialog`, then `dialog` accept/dismiss, or set `policy.dialogs` |
| `RENDERER_CRASHED` | Renderer process died (`phase:"crashed"`) | `navigate` or `reload` to recover; recordings stop with `rendererCrashed` |
| `ELEMENT_NOT_FOUND` | `click`/`hover`/`scrollTo`/`drag`/`act` `locator` matched no visible element (spec 041); with an exact name, `details.near` lists up to 5 `{ref, role, name}` whose name contains it | Use a `near` ref or `"exact":false`; check the role with `find` |
| `AMBIGUOUS_ELEMENT` | The pointer `locator` matched several visible elements; `details.candidates` (≤ 5) and `details.total` | Tighten the locator (name, `selector`) or act on one candidate `ref` |
| `DEVTOOLS_UNAVAILABLE` | `canopy style` with `state`: DevTools could not force the pseudo-class (nothing stays forced) | Retry once; read without `state` |

## Waits, act, plan, cancellation

| Code | Meaning | What to do |
| --- | --- | --- |
| `WAIT_TIMEOUT` ✓ | Condition not met in `timeoutMs` | Snapshot to see the real state; raise the timeout only with a reason |
| `ACT_TIMEOUT` ✓ | `act` wait/frame not reached; `actionApplied:true` | The action was sent: inspect before repeating |
| `CANCELLED` | `cancel` hit a running `wait`/`act`/`expect` (`cancelledAt`, `effectsMayHaveApplied`, `actionCompleted`) | Inspect the page |
| `EXPECT_FAILED` | `expect` assertion not met in `timeoutMs`; details `reason` (`mismatch`/`noMatch`/`ambiguous`/`sizeMismatch`/`environmentMismatch`), `expected`, `actual` (sensitive values `[redacted]`), `attempts`, `candidates?`, `lastProbeError?`; visual failures add `actualPath`/`diffPath` | Read `actual` and `candidates`; `ambiguous` → tighten the locator; `noMatch` → pick a candidate; do not just raise the timeout |
| `EXPECT_BASELINE_MISSING` | Visual `expect` without `<baselines>/<baseline>.png` (default `<screenshots>/baselines`, configurable with `artifacts setDirs` `baselines`; `path` in details) | Create it once with `updateBaseline:true` (needs the lease if the space is claimed); after moving the folder, copy the old PNG + JSON pairs |
| `EXPECT_BASELINE_INVALID` | The baseline file is not a readable PNG | Recreate it with `updateBaseline:true` |
| `PLAN_TIMEOUT` ✓ | Plan deadline exceeded (inside `planError`) | Read `steps`; resume from `stoppedAt` |
| `PLAN_CANCELLED` | Plan cancelled (`cancelled`, `completedSteps`, `effectsMayHaveApplied`) | Inspect the page |
| `PLAN_VARIABLE_MISSING` ✓ | `${name}` not defined | Add it to `variables` or produce it with `as` |
| `PLAN_VARIABLE_TOO_LARGE` | An `as` result exceeds 64 KiB | Narrow the step (snapshot `limit`/`role`/`scope`) |
| `LEASE_REQUIRED` ✓ | Space is claimed; no `lease` sent | Send your token, or wait for the owner |
| `LEASE_MISMATCH` | Wrong token | Use the token from your own `space.claim` |
| `LEASE_BUSY` | Another owner holds the lease | Use another space or wait for expiry |
| `CONNECTION_PAUSED` | The user paused this client (spec 042-B): the mutation was refused before reaching the page (nothing sent); reads still work | Stop mutating and tell the user; only they resume it (`connections resume`) |
| `CONNECTION_REVOKED` | The user revoked this client: every request is refused until it reconnects | Stop; tell the user. Do not reconnect to get around it |
| `CONNECTION_NOT_FOUND` | `connections` with an unknown id | `connections list` |
| `HANDOFF_PENDING` ✓ | The space waits for a person (spec 053): the mutation was refused, nothing sent; details `reason`, `state` (`requested`/`taken`), `elapsedMs`, `requestedBy`. Reads still work | `wait {condition:{kind:"handoff"}}`; never retry the mutation in a loop |
| `HANDOFF_STATE` ✓ | Invalid handoff transition: a second `request` while one is pending, `cancel` after the person took it, `take`/`return` without a pending one, or a handoff `wait` on a space with none | `handoff {action:"status"}` / `status.handoff` |
| `HANDOFF_RETURN_FORBIDDEN` ✓ | `take`/`return` from MCP, Gherkin or group sync: giving control back is the person's (window or local CLI), whatever client name is sent | Do not work around it: wait for the person |
| `HANDOFF_CANCELLED` ✓ | A handoff `wait` ended because the handoff was cancelled | Check `status.handoff`; decide with the user before acting |
| `HANDOFF_WITHDRAWN` | A handoff `wait` ended because the handoff was withdrawn (`withdrawnReason`: `lease ended`, `space closed`) | Re-claim the space if needed and ask again only if still blocked |
| `PLAN_HANDOFF` ✓ | The plan reached a `handoff` step: the steps before it ran, the handoff was requested; details `stoppedAt`, `handoff`, `steps`, `remainingSteps` | `wait {kind:"handoff"}`, then run `remainingSteps` as a new plan (fresh refs if `navigated`) |
| `PROFILE_EXISTS` / `PROFILE_NOT_FOUND` / `PROFILE_LIMIT` | `profiles create` of an existing name, an unknown name, or past 32 profiles | `profiles list` |
| `PROFILE_CONFIRM_REQUIRED` | `profiles delete` without `confirm:true` (erases its sign-in) | Never add `confirm` on your own: only the user deletes a profile |
| `PROFILE_UNAVAILABLE` | The QA profile's browser context did not start (10 s) | Retry once; check the store folder |

## Captures

| Code | Meaning | What to do |
| --- | --- | --- |
| `NO_FRAME` | Nothing painted yet (`screenshot`/`record start` already wait up to 1.5 s for the first paint) | `wait` `load`, then capture |
| `STALE_FRAME` | Latest frame older than `minGeneration` | Retry shortly; CEF merges paints, require only `baseline+1` |
| `CAPTURE_TOO_LARGE` | > 8192 px per side or > 16,777,216 pixels | Use `clip`/`element` or a smaller viewport |
| `INVALID_CAPTURE_CLIP` | Negative/zero clip | Fix the rect |
| `CAPTURE_CLIP_OUT_OF_BOUNDS` | Clip outside the frame | Clip within `status.viewport` |
| `CAPTURE_ELEMENT_CLIPPED` | Element larger than the viewport | Use `fullPage` or a larger viewport |
| `CAPTURE_ELEMENT_EMPTY` | Element has a 0×0 rect | Capture a visible element |
| `CAPTURE_TIMEOUT` | Tile/frame not painted in time | Retry once; avoid `fullPage` on animating pages |
| `CAPTURE_TILE_OUT_OF_BOUNDS`, `INVALID_CAPTURE_IMAGE` | Internal stitching/image errors | Report; do not fabricate an image |
| `QUOTA_EXCEEDED` | Artifacts/evidence/recordings quota full (also a download `reason`) | `nautaz artifacts prune`, or raise `NAUTAZ_QUOTA_*` |

## Page features

| Code | Meaning | What to do |
| --- | --- | --- |
| `NO_DIALOG` ✓ | `dialog` with nothing pending | Check `status.dialog` first |
| `INVALID_EMULATION` | Bad emulation value or `reset` combined with fields; also `geolocation` without `permissions.geolocation:"grant"` (or a grant without coordinates), latitude outside -90–90, longitude outside -180–180, accuracy ≤ 0 | Fix ranges (`commands.md`); set coordinates and the grant together |
| `UNSUPPORTED_EMULATION` | This CEF build rejected a field | Do not fake it; report |
| `INVALID_CONSENT_TARGET` | Bad action, not exactly one target, or target not a visible enabled button/link | Pick one precise target |
| `CONSENT_TARGET_NOT_FOUND` ✓ | No element for the selector/text | Snapshot the banner |
| `CONSENT_MARKETING_NOT_CONFIRMED` ✓ | `accept` without `acceptMarketing:true`; no click | Prefer `reject`; accept only when the user explicitly wants it |
| `CONSENT_REJECT_ONLY` | MCP `act consent` with `accept` or `acceptMarketing` (spec 032); nothing clicked | Use `reject`; if the user wants to accept, they run the CLI `consent` command themselves |
| `PATH_NOT_ALLOWED` ✓ | Upload path outside the uploads dir (`..`, `\`, symlink out) | Copy the file under `NAUTAZ_UPLOADS` and pass a relative path |
| `UPLOAD_NOT_FOUND` | Not a readable regular file | Check the path |
| `UPLOAD_TOO_LARGE` | Over the upload limit (default 4 GiB per file, 8 GiB total); `details.limit` is `maxFileBytes` or `maxTotalBytes` with the configured values | Smaller files, or (only if the user asks) `artifacts setUploadLimits` / Preferences > Attachments |
| `UPLOADS_UNAVAILABLE` | Uploads dir missing/unusable | Create it or set `--uploads-dir` |
| `POLICY_DENY`, `FILE_TOO_LARGE`, `NAME_COLLISION`, `DOWNLOAD_DIR_UNAVAILABLE` | Download record `reason` in `status.downloads` | `policy` `downloads:"allow"` and limits; check the downloads dir |
| `NOT_ARMED`, `UNSUPPORTED_MODE`, `MULTIPLE_NOT_ALLOWED` | `fileChooserEvents[].reason`: chooser opened without `upload`, folder/save chooser, several files for a single input | Arm with `upload` before clicking; match the input's `multiple` |
| `POLICY_BLOCK`, `BLANK_POPUP`, `UNSUPPORTED_URL`, `SPACE_LIMIT` | `popupEvents[].reason` for a refused popup | Change `policy.popups`, close spaces |
| `POLICY_DENY` (on `route add`) | Interception is off for the space (`policy.routes` deny, the default) | `policy` `routes:"allow"` (lease), only when the task needs mocks |
| `ROUTE_LIMIT` | Already 32 rules in the space | `route remove`/`clear` |
| `ROUTE_BODY_TOO_LARGE` | `fulfill.bodyFile` over 1 MiB (spec 032) | Use a smaller file |
| `PATH_NOT_ALLOWED` / `UPLOAD_NOT_FOUND` (on `route add`) | `fulfill.bodyFile` outside the uploads folder (`..`, other folder, symlink out) or missing | Put the file under `capabilities.uploads.dir` and pass a relative path |
| `ROUTE_NOT_FOUND` | `route remove` with an unknown id | `route list` |
| `INVALID_ARGUMENT` (route rule) | Not exactly one of `url`/`urlRegex` or of `abort`/`fulfill`/`continue`, bad status, header with CR/LF, body > 1 MiB, navigation fulfill without `contentType` | Fix the rule (`commands.md` § route) |
| `TRACE_BUSY` | A trace already runs (one per process, any space) | `trace status`/`stop` it first |
| `TRACE_NOT_STARTED` | `trace stop` without a running trace in that space | `trace start` |
| `TRACE_FAILED` | DevTools refused tracing or the stream could not be read | Report; retry once |
| `HAR_FAILED`, `ARTIFACT_WRITE_FAILED` | The HAR/trace file could not be written | Check the evidence folder (`artifacts dirs`) and disk |
| `STORAGE_ORIGIN_NOT_LOADED` | `storage` on an origin without a document in the space (`details.loaded` lists the reachable ones), or a space that has not navigated | Navigate there first, or pass one of `loaded` |
| `STORAGE_FAILED` | DevTools refused the storage call | Report; retry once |
| `STORAGE_SPACE_NOT_FRESH` | `cookies import` with `localStorage`/`sessionStorage` in `include` on a space that already navigated (spec 040) | Create a new space and import before navigating |
| `STORAGE_SOURCE_UNREADABLE` | The profile's `Local Storage/leveldb` or `Session Storage` cannot be copied, opened or read (corrupt LevelDB); the message names the profile path; nothing was imported, cookies included | Close and reopen the source browser, or pick another profile; do not retry in a loop |
| `STORAGE_IMPORT_FAILED` | Writing the imported web storage into the space failed (`details.effectsMayHaveApplied`, `details.session`) | `cookies clear` `session:ID`, then a new space and one retry |
| `STATE_PATH_INVALID` | `state` path relative, with `.`/`..`, folder missing, a symlink, not a regular file, inside a Nautaz folder (artifacts, evidence, downloads, profile), or (load) no such file | Ask the user for an absolute path in their own folder |
| `STATE_EXISTS` | `state save` onto an existing file | `overwrite:true` only if the user wants to replace it |
| `STATE_FORMAT` | Not a `nautaz.state/v1`/`v2` file (version, shape, size > 32 MiB); never echoes values | Save the state again with this Nautaz |
| `STATE_FILE_INVALID` | An encrypted state file (`v2`) failed authentication: a changed byte, header or `keyId` that does not match its key (spec 033) | The file was altered or damaged: save it again |
| `STATE_KEY_UNAVAILABLE` | Encrypted `save`/`load` without the key: no Secret Service (no session bus, locked or refused keyring) or the file's `keyId` is not in this user's keyring (another machine); `keyId` and `keySource` in the error | Unlock the keyring, use the machine that saved it, or ask the user for a plain (portable) file |
| `STATE_KEY_CONFIRM_REQUIRED` | `state keyDelete` without `confirm:true` (spec 039); the message says every file encrypted with that key becomes unreadable; `keyId` in the error | Never add `confirm` on your own: only the user decides to delete their key |
| `STATE_KEY_NOT_FOUND` | `state keyDelete` of a `keyId` the keyring does not hold (spec 039) | Check `state keyStatus` |
| `STATE_PATH_INVALID` (on `name`) | `name` empty, > 128 bytes, with `/`, `\`, `..` or a leading `.`, or a symlink in the state folder | Use a plain file name such as `shop.json` |
| `STATE_SPACE_NOT_FRESH` | `state load` into a space that already navigated | `space.create`, load, then `navigate` |
| `STATE_FAILED` | The file could not be written/read, or seeding `localStorage` failed (`effectsMayHaveApplied`, `cookieSession`) | Check the folder and disk; clear the session and retry in a new space |
| `POLICY_DENY` (on `state`) | `policy.state` is `deny` for the space | Only the user re-enables it |
| `EVALUATE_DISABLED` | The process was not started with `--allow-evaluate` (also refuses `policy {evaluate:"allow"}`); for `world:"main"` or `policy {evaluate:"main"}`, not started with `--allow-evaluate-main-world` | Do not enable it; use `find`/`text`/`html`/`storage`/`expect` (or the isolated world) |
| `POLICY_DENY` (on `evaluate`) | The space policy is `deny` (default), or `allow` for a `world:"main"` call (needs `main`) | Same: only the user allows it, with the `policy` command from the CLI |
| `EVALUATE_TIMEOUT` | Code ran past `timeoutMs` (stopped; `effectsMayHaveApplied:true`) or its promise never settled | Make it shorter; check the page state |
| `EVALUATE_EXCEPTION` | The code threw (first line of the message) | Fix the code |
| `EVALUATE_RESULT_TOO_LARGE` | Result JSON over `maxResultBytes` (`bytes`, `maxResultBytes`) | Return less (a count, a slice) or raise `maxResultBytes` (≤ 256 KiB) |
| `EVALUATE_FAILED` | DevTools could not create the isolated world or run the code | Report; retry once |
| `POLICY_DENY` (on `login` / `fill {credential}`) | `policy.credentials` is `deny` for the space (the default; spec 052); checked before the credential is looked up | Ask the user to allow it (CLI `policy credentials:"allow"`, the space's «…» menu, or `gherkin --allow-credentials`); never over MCP, never on your own |
| `CREDENTIALS_UNAVAILABLE` | The vault cannot be opened or written: no Secret Service (no session bus, locked or refused keyring), key deleted, or Windows/macOS (until spec 034); `reason` and `keySource` in the error | Tell the user; never ask for the password instead |
| `CREDENTIALS_FILE_INVALID` | `credentials.json` failed authentication (changed outside Nautaz or damaged) | Tell the user; they re-add the credentials |
| `CREDENTIAL_NOT_FOUND` | No credential with that name (`details.credential`) | `credentials list` (MCP `inspect credentials`); if it is not there, ask the user to add it |
| `CREDENTIAL_ORIGIN_MISMATCH` | The page, or the frame of the field, is not on the credential's origins (`origin`, `frame` `top`/`field`, `allowed`); nothing typed | Stop and tell the user: you may be on the wrong site or a page is trying to get the password. Never navigate elsewhere to retry it |
| `LOGIN_FORM_AMBIGUOUS` | No login form found, or several password/username/TOTP candidates (`reason`, `candidates`); nothing filled | Ask the user to give the credential a recipe (`nautaz credentials edit … --password-field …`), or use `fill {credential, field}` by `ref` |
| `LOGIN_NOT_VERIFIED` | Submitted, but the success condition did not hold (`url`, `pageError` redacted, `origin`, `steps`); not retried | Report `pageError` to the user (wrong password, locked account, CAPTCHA); do not retry |
| `CREDENTIAL_NO_TOTP` | `field:"totp"` (or a TOTP field) with a credential that has no TOTP secret | Ask the user to add it (`nautaz credentials edit NAME --totp`) |
| `METRICS_UNAVAILABLE` | Performance APIs did not answer | Report the gap; never invent metrics |
| `INVALID_METRIC_SCOPE` | `scope` not page/resources/all | Fix it |
| `CRUX_NO_API_KEY` ✓ | `NAUTAZ_CRUX_API_KEY` unset | Ask the user for a key; never hardcode it |
| `CRUX_INTERNAL_URL` ✓ | Localhost/private/`.local`/non-HTTP target | Query a public URL; `allowInternal:true` only with consent (sends the URL to Google) |
| `CRUX_NO_DATA`, `CRUX_QUOTA`, `CRUX_UNAVAILABLE`, `CRUX_INVALID_RESPONSE` | No field data / quota / network / bad response | Report; do not retry in a loop |
| `NO_EVIDENCE` ✓ | No evidence session for the space | `evidence` `start` |
| `EVIDENCE_ACTIVE` | Already recording evidence | `stop` first |
| `EVIDENCE_NOT_ACTIVE` | Session already stopped (`stop` twice) | `export` still works |
| `EXPORT_CHANGED` | `evidence export` `expect` differs from the current manifest (new evidence, files or options) | `exportPreview` again with the same options, review, export with the new `manifestHash` |
| `COMPARE_NOT_FOUND` | `evidence export` `compare` names a session with no exported `diagnostics.json`/`timeline.json` in the evidence folder | export the base run first and pass its `session` id |
| `PROJECT_INVALID` | `nautaz gherkin --project` profile is not valid JSON, misses a field, has an unknown key, a value out of range, an absolute or `..` path or a missing feature file (exit 2, before any daemon call) | fix the field named in the message; check with `--project FILE --dry-run` |
| `BRAND_NOT_FOUND` | Unknown report brand id (`artifacts` or `evidence export` `brand`) | `artifacts` `reportBrands` |
| `BRAND_READ_ONLY` | Tried to change or delete the built-in `nautaz` brand | Save a new id |
| `BRAND_LIMIT` | Already 32 saved report brands | Delete one |
| `BRAND_STORE_INVALID` | `report-brands.json` was edited by hand and no longer parses | Fix or remove the file |
| `BRAND_LOGO_NOT_FOUND`, `BRAND_LOGO_INVALID` | Logo file missing, or not PNG/JPEG/WebP/SVG ≤ 512 KiB | Pass another file |
| `RECORDING_UNAVAILABLE` ✓ | Binary built without `recording` | Rebuild with `--features cef-engine,recording` |
| `RECORDING_ACTIVE`, `NO_RECORDING` | Start twice / stop without start | Check `record status` |
| `RECORDING_LIMIT` | Already 2 concurrent recordings | Stop one |
| `RECORDING_RESOLUTION` | Viewport > 1920×1080 | `viewport` smaller first |
| `RECORDING_ENCODER`, `RECORDING_IO` | Encoder or file failure | Report; check disk/quota |
| `PROCESS_CRASHED`, `PROCESS_WAS_KILLED`, `PROCESS_OOM`, `ABNORMAL_TERMINATION` | Renderer termination reason (in `status.error`/events) | `reload`; reduce page load |

## Transport, daemon, display, profile

| Code | Meaning | What to do |
| --- | --- | --- |
| `SOCKET_CONNECT` ✓ | No daemon at the socket after the connect retry (10 s default) | Start `nautaz serve`, pass the right `--socket`, or raise `--connect-timeout` |
| `SOCKET_IO` ✓ | Read/write failure, including the 20 s client timeout | Keep calls short; the daemon may still be working |
| `SOCKET_BUSY` | A live daemon already owns the socket | Reuse it or pick another path |
| `SOCKET_STALE` | Socket file without a listener | Remove the file explicitly, then start |
| `SOCKET_BIND`, `SOCKET_ERROR` | Cannot bind/accept | Check permissions/path |
| `SOCKET_PATH_TOO_LONG` | Path exceeds the Unix limit | Shorter path |
| `SOCKET_INSECURE_DIR` | Socket dir is not private | Use a 0700 directory |
| `CLI_INVALID_RESPONSE` | Empty/non-JSON daemon reply | Check daemon stderr (`NAUTAZ_LOG=info`) |
| `DAEMON_ERROR` | Error without a code (fallback) | Read the message |
| `DISPLAY_REQUIRED` | Display mode or desktop window without `DISPLAY` | Use `--headless` / `serve` |
| `NO_DESKTOP` ✓ | `handoff` request without a Nautaz window (nobody could take control) (`layout` only reports it as `reason`, never an error) | Ask the user to open the window, or (only if they will use the CLI) `allowHeadless:true`: they return it with `nautaz cli handoff '{"space":"SP","action":"return"}'` |
| `PROFILE_BUSY` | Persistent profile locked by a live process, or (spec 042-B) a QA profile already open in another space of this or another Nautaz process | Close that space, or use another profile or the running daemon |
| `PROFILE_INVALID` | Bad profile directory | Fix `--profile`/`NAUTAZ_PROFILE` |

## MCP (JSON-RPC level and tool text)

| Code | Meaning |
| --- | --- |
| `-32700` | Parse error (line is not JSON) |
| `-32600` | Invalid request (`jsonrpc` not `"2.0"`, no method) |
| `-32601` | Method not found |
| `-32602` | Unknown tool, unknown action/argument, missing required argument |
| `MCP_INVALID_PARAMS`, `MCP_INVALID_REQUEST`, `MCP_INVALID_DAEMON_RESPONSE` | In `isError` text: request could not be built or the daemon reply was unusable |

## Gherkin runner

Step errors are resolved before the scenario's space exists (`--dry-run` shows them without a
daemon). Each failing step in the JSON report has `code` and redacted `details`.

| Code | Exit | Meaning |
| --- | --- | --- |
| `UNKNOWN_STEP` ✓ | 1 | Step text matches no definition; `details.suggestions` has up to 3 closest (`id`, `lang`, `expression`, `template`, `distance`). Same list: `nautaz gherkin suggest TEXT` |
| `AMBIGUOUS_STEP` | 1 | Step matches several definitions; `details.definitions` (`id/lang`) |
| `INVALID_STEP_PARAMETER` ✓ | 1 | A typed parameter is out of its domain (unknown `{role}`, `{duration}` over 60000 ms, bad `{state}`, viewport out of range) |
| `UNEXPECTED_STEP_ARGUMENT` ✓ | 1 | DataTable/DocString on a step that takes none |
| `MISSING_STEP_ARGUMENT` ✓ | 1 | `I fill the form:`/`I see the rows:`/`I type:`/`I run the plan:` without its table or DocString |
| `INVALID_STEP_TABLE` | 1 | Form table header is not `field`+`value`/`secret` (`campo`+`valor`/`secreto`), empty name, over 64 rows |
| `INVALID_STEP_DOCSTRING` | 1 | DocString over 64 KiB, or the plan JSON is invalid / sets `space`, `lease` or a `variables.secret_*` / has an empty `${secret_}` |
| `ELEMENT_NOT_FOUND` ✓ | 1 | No element with that role/name within the step timeout (5 s, `--step-timeout`); `details.candidates` lists up to 5 near names |
| `AMBIGUOUS_ELEMENT` ✓ | 1 | Several elements share the role/name; `details.candidates` (`ref`, `role`, `name`) |
| `EXPECT_FAILED` ✓ | 1 | An assertion step failed after the step timeout; `details` has `reason`, `expected`, `actual` |
| `PLAN_FAILED` | 1 | `I run the plan:` did not complete; `details.planError`, `stoppedAt`, `failedSteps` |
| `MISSING_BASE_URL` ✓ | 1 | Fixture/relative URL without `--base-url` |
| `SECRET_NOT_FOUND` ✓ | 1 | Secret not given by flag or env (also a `${secret_NAME}` of a `plan.run` DocString) |
| `SHARED_BACKGROUND_FAILED` ✓ | 1 | `@shared-space` Rule: the first scenario failed before its Background completed, so this one did not run |
| `JAVASCRIPT_ERROR` | 1 | Console error not in the allowlist |
| `HANDOFF_NO_PERSON` ✓ | 3 | «a person "…"» / «una persona "…"» step with `--ci`: no one can take over, so it fails at once (class `infrastructure`) |
| `WAIT_TIMEOUT` | 1 | Navigation/load wait failed |
| `GHERKIN_REGISTRY` | 1 | Internal: two step definitions overlap; every step fails with it (a build defect, never a feature problem) |
| `GHERKIN_IO` ✓, `GHERKIN_PARSE`, `INVALID_FEATURE` ✓, `INVALID_TAG` ✓, `INVALID_SECRET` ✓, `GHERKIN_DAEMON`, `GHERKIN_REPORT` | 2 | Cannot read/parse the feature, bad Examples or `@shared-space` outside a `Rule`, bad tag or secret flag, daemon problem, report not written |
| `INVALID_STEPS_FILE` ✓ | 2 | `--steps FILE` rejected, message `file:line: …`: JSON, unknown field, `schema`/`id`/`lang`, duplicate alias, bad expression, `{N}` out of range, 0 or > 32 steps, a sub-step that is unknown/ambiguous/has the wrong argument, an alias calling an alias, an overlap with another step |
| `INVALID_ARGUMENT` ✓ | 2 | Bad option value, e.g. `--step-timeout` outside 1000–60000 |

## Updates and artifacts (`nautaz update`, `nautaz artifacts`)

`UNKNOWN_KEY`, `BAD_SIGNATURE`, `ENVELOPE_INVALID`, `MANIFEST_INVALID`, `KEY_INVALID`,
`KEY_GENERATION_FAILED`, `KEY_WRITE_FAILED`, `ARTIFACT_SIZE_MISMATCH`, `ARTIFACT_HASH_MISMATCH`,
`ARTIFACT_VERSION_MISMATCH`, `ARTIFACT_LAYOUT_INVALID`, `ARTIFACT_UNREADABLE`, `HASH_FAILED`,
`UPDATE_WRONG_PLATFORM`, `UPDATE_DOWNGRADE`, `UPDATE_INCOMPATIBLE`, `UPDATE_ROLLED_BACK`,
`UPDATE_BUSY`, `UPDATE_INTERRUPTED`, `ROLLBACK_NOT_OLDER`, `ROLLBACK_INCOMPATIBLE`,
`ROLLBACK_UNAVAILABLE`, `VERSION_INVALID`, `JOURNAL_INVALID`, `INSTALL_IO`, `WRITE_FAILED`,
`UNSUPPORTED_PLATFORM`. These are release-engineering errors: report them, never bypass a
signature or downgrade check. Rules table in `docs/release-linux.md`.
