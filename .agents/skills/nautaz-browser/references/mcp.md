# MCP stdio server

`nautaz mcp [--socket PATH]` is a JSON-RPC 2.0 server over newline-delimited stdin/stdout. It
forwards every tool call to a running daemon on the same socket (`nautaz serve`, or the open
Nautaz desktop window, which serves the same socket); it never starts
CEF and never needs a display. stdout carries only JSON-RPC; logs go to stderr. Source:
`crates/nautaz-interfaces/src/mcp.rs`.

## Client configuration

Guided (spec 042): `nautaz connect` writes or shows the `nautaz` entry for a client, with the
canonical executable path (and `LD_LIBRARY_PATH` for a source build). It only touches the
`nautaz` entry; any other server in the file is left byte for byte.

```bash
nautaz connect list                                   # clients detected, scopes, current state
nautaz connect claude-code --scope project --project DIR   # preview: plan + fingerprint, writes nothing
nautaz connect claude-code --scope project --project DIR --apply --expect <fingerprint>
nautaz connect codex --apply                          # user scope, through `codex mcp add`
nautaz connect cursor --scope user --apply            # ~/.cursor/mcp.json
nautaz connect generic --manual                       # command + args + JSON to paste
nautaz connect cursor --scope user --revert           # removes only the entry Nautaz wrote
```

Clients: `claude-code` (project = `.mcp.json` edited by Nautaz; user = `claude mcp add-json -s
user`), `codex` (user scope only, through `codex mcp add|get|remove`; project scope =
`SCOPE_UNSUPPORTED` with the manual alternative), `cursor` (`~/.cursor/mcp.json` or
`<project>/.cursor/mcp.json`), `generic` (manual only). A second `--apply` is `unchanged`. A
`nautaz` entry Nautaz did not write is a `CONFLICT` and stays untouched; invalid JSON is
`CONFIG_INVALID`; a file changed since the preview is `CONFIG_CHANGED`; `--revert` refuses an
entry edited by hand (`REVERT_CONFLICT`). Add `--json` for one JSON object. Exit 0 ok, 1 failed,
2 usage.

Without a terminal, the desktop window has the same flow as an assistant: «Connect my agent»
(«Conectar mi agente») in the empty workspace or Settings › Agents. Choose the client, pick the
scope (and the project folder), review the diff of the `nautaz` entry (other servers are only
counted), Apply/Copy/Revert, then Verify runs the `doctor` stages against the window's socket
and shows configured / server checked / agent connected. It calls the same code as the CLI, so
the results, fingerprints and the entries it writes are identical. Point a person there when
they ask how to hook their agent up to the window.

`nautaz doctor [--json] [--socket PATH] [--client NAME] [--no-isolated]` checks, in order:
`executable`, `endpoint` (a running window or `serve` on the socket), `mcp` (starts `nautaz mcp`,
handshake, five tools) and `isolated` (opens a temporary space, loads a local fixture, reads a
marker, always closes the space). Per client it reports `configured`, `serverVerified` and
`agentConnected`; the last one is true only after the real host called `nautaz mcp` (its
`clientInfo` is recorded, name and version only; real names: `claude-code`, `codex-mcp-client`).
Every request it forwards carries that name as its `client` tag (one id per `nautaz mcp`
process), so the window and `activity` show which agent acted, and the user can pause or revoke
this session (`CONNECTION_PAUSED`/`CONNECTION_REVOKED`). The name is self-reported: it grants
nothing.
Each failed stage has `code`, `message` and `action`. Exit 0 all checked stages pass, 1 a stage
failed.

Manual configuration: the daemon must already run (`nautaz serve --headless`, or the Nautaz window when the user
wants to watch: then the tools act on the visible window; see `cli-and-daemon.md`). With a source
build every `nautaz` process, including `mcp`, needs `LD_LIBRARY_PATH` pointing at the directory
with `libcef.so`; the packaged launcher (`bin/nautaz`) sets it itself.

Claude Code (`-s project` writes `.mcp.json`; default scope is `local`):

```bash
claude mcp add nautaz -- nautaz mcp
claude mcp add nautaz -s project -e LD_LIBRARY_PATH=/path/to/nautaz/target/debug -- /path/to/nautaz/target/debug/nautaz mcp --socket /tmp/nautaz.sock
claude mcp list
```

`.mcp.json` (Claude Code project scope) or any client that takes `mcpServers`:

```json
{
  "mcpServers": {
    "nautaz": {
      "command": "/path/to/nautaz/target/debug/nautaz",
      "args": ["mcp", "--socket", "/tmp/nautaz.sock"],
      "env": {"LD_LIBRARY_PATH": "/path/to/nautaz/target/debug"}
    }
  }
}
```

Hosts that start MCP servers with a scrubbed environment (Codex passes neither
`XDG_RUNTIME_DIR` nor `USER`): on Linux `nautaz mcp` still finds the default socket through
`/run/user/<uid>` (Nautaz 0.7.0+). If `doctor` warns `ENDPOINT_ENV_DEPENDENT` (Nautaz listens on
a socket such a host would not find, e.g. a custom `XDG_RUNTIME_DIR`), run `nautaz connect`
again (it then writes `--socket`) or forward the variable (Codex:
`env_vars = ["XDG_RUNTIME_DIR"]` under `[mcp_servers.nautaz]`). Codex `exec` also asks to
approve each MCP tool call; for an unattended run allow them in Codex's own configuration for
that run (`default_tools_approval_mode="approve"`): that is host behavior, not a Nautaz error.

Generic clients: launch `nautaz mcp --socket <path>` as a stdio server. A 2025-11-25 client sends
`initialize`, then `notifications/initialized`, then `tools/list` / `tools/call`. A 2026-07-28
client sends no handshake: every request carries its version and capabilities in `_meta`
(below). Both work in the same process (dual-era server, spec 021).

## Protocol

2025-11-25 (legacy, `initialize` handshake):

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"my-agent","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"ping"}
{"jsonrpc":"2.0","id":3,"method":"tools/list"}
```

2026-07-28 (modern, stateless, no `initialize`; `server/discover` is the optional probe):

```json
{"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{},"io.modelcontextprotocol/clientInfo":{"name":"my-agent","version":"1"}}}}
{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"workspace","arguments":{"action":"list"},"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}
```

- `initialize` → `{protocolVersion:"2025-11-25", capabilities:{tools:{listChanged:false}},
  serverInfo:{name:"nautaz", version}}` (also when the client asks for 2026-07-28: that revision
  has no `initialize`). `ping` → `{}` (2025-11-25 only; removed in 2026-07-28 → `-32601`).
- `server/discover` (2026-07-28) → `{resultType:"complete", supportedVersions:["2026-07-28",
  "2025-11-25"], capabilities:{tools:{}}, instructions, ttlMs, cacheScope:"public",
  _meta:{"io.modelcontextprotocol/serverInfo":{name,version}}}`.
- Era per request: `_meta` version `2026-07-28` (with `clientCapabilities` object) → modern;
  `2025-11-25` or no `_meta` version → legacy; any other version → `-32022` with
  `data:{supported:["2026-07-28","2025-11-25"], requested}`; modern request without
  `clientCapabilities`, or `server/discover` without a version → `-32602`.
- Notifications (`notifications/initialized`, `notifications/cancelled`, any message without
  `id`) get no response.
- `tools/call` → `{content:[{type:"text", text:"<result JSON>"}], isError}`. Daemon errors set
  `isError:true` and the text is `{"error":{"code","message"}}` (codes as in `errors.md`).
  2026-07-28 adds `resultType:"complete"`, `_meta.serverInfo` and `structuredContent` (the same
  JSON as the text: an object, or an array for `workspace list`); errors carry no
  `structuredContent`. 2026-07-28 `tools/list` adds `ttlMs`/`cacheScope` and a minimal
  `outputSchema` per tool.
- JSON-RPC errors: `-32700` parse error, `-32600` invalid request, `-32601` unknown method,
  `-32602` unknown tool or malformed `tools/call`. Unknown action/argument (checked before the
  daemon is called): `-32602` in 2025-11-25; in 2026-07-28 an `isError:true` result with code
  `INVALID_ARGUMENT`, so the model can fix the call.
- Annotations (hints, not authorization): `observe` `readOnlyHint:true`, local; `act` and `run`
  write, destructive, open world (they can submit forms); `workspace` (closes spaces, dissolves
  groups) writes, is destructive and open world (`group create` with a `url` loads pages);
  `inspect` (`console clear`, `evidence`) writes and is destructive, local. `idempotentHint` is
  left at its default (`false`) for every tool that writes. The same annotations in both eras.
- Sequential: one call at a time, client timeout 20 s per call, no streaming. It cannot read
  `notifications/cancelled` while a call is running; cancel with `nautaz cli cancel '{"space":"SP"}'` from another
  process. Unix-first.
- The catalog (`tools/list`) is 14 957 B of JSON (~3.7k tokens; 21.7 KB before spec 021, cap
  15 000 B), much smaller than loading every reference here. Plan steps list their field names
  only: they take the fields of the `act`/`observe` action of the same name. The `canopy`,
  `cookies` and `group` objects list only the actions that tool may send.

### Compact results

- `observe snapshot` is compact by default: per node `ref`, `role`, `name`, `depth`,
  `rect:[x,y,width,height]`, `tag` only without a specific role, flags only when not default
  (`editable:true`, `visible:false`, `sensitive`…), `value`/frame fields when present; no
  `path`/`childCount`; container names cut to 80 chars (`nameTruncated`). The result says
  `detail:"compact"` and, when truncated, a `hint` with the next `cursor`. About 57 % smaller.
  AX `states` stay; a `delta` keeps `removed`, compacts `added` nodes and `changed` rects.
  With `interactiveOnly:true` the nodes are action rows (spec 030): `ref`, `role`, `name`,
  `states`, `value` and flags that are not default, without `depth`, `rect` or an
  `editable:true` implied by a text-entry role; on a long form that is about half the tokens
  of the DOM compact snapshot. Need geometry? `detail:"full"` or `observe find`.
  With `mode:"ax"`, cross-origin iframes (`crossOriginFrames:true`, nested ones too) and a
  `scopeRef` `f<n>:r<m>` come from that frame's own accessibility tree (spec 036).
- `observe find` is compact by default: `rect` as an array, `visible`/`inViewport` only when false.
- `status` (`observe`, `workspace`, `inspect status`/`navigation`) drops `null`, empty lists
  and `…Dropped: 0` counters.
- `detail:"full"` (MCP-only argument, never sent to the daemon) returns the daemon JSON
  unchanged; use it when a script needs `path` or `rect.x`.
- `inspect console` (spec 051): a `stack` keeps every frame's URL, line, column, function and
  original position, but the source `snippet` only on the first frame that has one (the line
  that threw). `detail` does not apply; the CLI gives every snippet.
- `inspect heap` (spec 051 D4): only `space`, `action`, `id`, `name`, `path`, `bytes`,
  `takenAtMs`, `summary`, `comparison`, `snapshots`, `before`, `after` — the summary and the
  file path, never the snapshot.
- `observe screenshot` returns the PNG path; `inline:true` also returns the image as MCP
  `image` content (`image/png`, ≤ 2 MiB; above that `inlineSkipped` says why: use `clip`/`element`).

## Tools and their mapping

Each tool has a finite JSON Schema (`additionalProperties:false`) and an `action` (or `op`)
discriminator. Arguments not allowed for the chosen action are rejected with `-32602`.

### `workspace`

| `action` | Arguments | Daemon command |
| --- | --- | --- |
| `create` | `viewport?`, `profile?` (a QA profile name, `[a-z0-9][a-z0-9_-]{0,39}`), `name?` (`[a-z0-9-]`, ≤ 48), `reuse?` | `space.create` (spec 042-B: with `profile` the space opens on that QA profile, with the sign-in the user made in the window; `PROFILE_BUSY` while another space has it open; closing the space saves it. Spec 053: `name` lets you find the space again with `space:"@name"` (or `spaceName`) in any tool; `reuse:true` returns the open space of that name, `reused:true`; otherwise `SPACE_NAME_TAKEN`) |
| `list` | — | `space.list` |
| `profiles` | — | `profiles` `action:"list"` (spec 042-B: `{profiles:[{name, createdAt, lastUsedAt, busy, space?}], max}`). Creating and deleting QA profiles is the user's (CLI or window; delete needs `confirm`) and not in MCP |
| `group` | `group` (object: `action` `create`/`list`/`status`/`dissolve`/`presets` + its parameters as in `commands.md` § group) | `group` (spec 043-A: `create` opens 2–4 spaces with viewport presets and an optional `url`; `dissolve` `close:true` closes the members, a member leased by someone else stays open). `navigate`/`sync`/`update` go through `act`; `setPreset`/`resetPresets` (the user's saved presets) are not in MCP |
| `close` | `space`, `lease?` | `space.close` |
| `status` | `space`, `detail?` | `status` |
| `maximize` | `space`, `fitViewport?`, `lease?` | `layout` (`action:"maximize"`) |
| `restore` | — | `layout` (`action:"restore"`) |
| `layout` | — | `layout` (`action:"status"`) |
| `claim` | `space`, `owner?` (default `"mcp"`), `ttlMs?` | `space.claim` (spec 032): the `lease` token is returned **once**, here; keep it and pass it as `lease` to every later call on that space. It never appears in `status`, evidence or logs |
| `release` | `space`, `lease` | `space.release` |

### `observe`

| `action` | Arguments | Daemon command |
| --- | --- | --- |
| `snapshot` | `space`, `scope`, `role`, `text`, `limit`, `maxDepth`, `includeValues`, `valueMaxChars`, `cursor`, `crossOriginFrames`, `mode` (`dom`/`ax`), `interactiveOnly`, `scopeRef`, `delta`, `since`, `detail` | `snapshot` |
| `find` | `space`, `role`, `name`, `exact`, `text`, `selector` (one locator: they become `locator`), `mode`, `limit`, `includeHidden`, `detail` | `find` |
| `wait` | `space`, `condition` (required), `timeoutMs`, `pollMs` | `wait` (spec 053: `condition:{kind:"handoff"}` with `timeoutMs` up to 1,800,000 waits for the person to give control back; the call stays open that long) |
| `status` | `space`, `detail` | `status` |
| `screenshot` | `space`, `mode`, `ref`, `revision`, `clip`, `cursor`, `format`, `minGeneration`, `hideOverlays`, `inline` | `screenshot` |
| `text` | `space`, `scope`, `ref`, `revision`, `cursor`, `maxChars`, `format` (`plain`/`markdown`), `links`, `exclude`, `includeHidden`, `frames` | `text` |
| `html` | `space`, `selector`, `ref`, `revision`, `all`, `index`, `mode` (`outer`/`inner`), `cursor`, `maxChars`, `pretty`, `strip`, `maxDepth`, `frames` | `html` |
| `meta` | `space`, `sections`, `limit`, `maxChars` | `meta` |
| `pdf` | `space`, `media`, `paper`, `paperWidth`, `paperHeight`, `landscape`, `preferCssPageSize`, `margins`, `scale`, `printBackground`, `pageRanges`, `headerFooter`, `tagged`, `outline`, `lease` | `pdf` |
| `expect` | `space`, `assert` (required object, see `commands.md` § expect), `not`, `timeoutMs`, `pollMs`, `crossOriginFrames`, `lease` (only `updateBaseline`) | `expect` |
| `audit` | `space`, `rules`, `limit`, `includePasses`, `crossOriginFrames`, `assert` (boolean: `true` turns any `fail` into `EXPECT_FAILED` with `reason:"auditFailed"`; an object is refused with `-32602`), scope as one of `scopeRef`, `selector`, `role`+`name`, `text` (they become `scope`) | `audit` (no lease). Each non-pass finding carries `check`, a `run` step that reproduces it |

### `act` (direct commands, not the F54 `act` command)

| `action` | Arguments (+ `space`, `lease?`) | Daemon command |
| --- | --- | --- |
| `click` | `x`, `y`, `ref`, `revision`, `button`, `clickCount`, `modifiers` | `click` |
| `type`, `fill` | `text` (required), `ref`, `revision`; `fill` takes `credential` + `field` (`username`/`password`/`totp`) + `ref` instead of `text` (spec 052, never both) | `type`, `fill` |
| `login` | `credential` (required: a name from `inspect credentials`), `verify?`, `timeoutMs?` (spec 052). Works only after the user allowed the space (`policy credentials:"allow"` from the CLI or the window), otherwise `POLICY_DENY`; bound to the credential's origins (`CREDENTIAL_ORIGIN_MISMATCH`). Answer `{credential, origin, steps, verified, url}`, never a value | `login` |
| `clear` | `ref`, `revision` | `clear` |
| `press` | `key` (required) | `press` |
| `select` | `ref` (required), `revision`, `value`, `label` | `select` |
| `hover` | `x`, `y`, `ref`, `revision` | `hover` |
| `drag` | `from`, `to` (required objects), `steps`, `button`, `modifiers`, `revision` | `drag` |
| `touch` | `gesture` (required) | `touch` |
| `mouseMove` | `x`, `y` (required), `modifiers` | `mouseMove` |
| `wheel` | `x`, `y` (required), `deltaX`, `deltaY`, `modifiers` | `wheel` |
| `scroll` | `deltaY` (required; sent as `delta_y`, positive = up) | `scroll` |
| `scrollTo` | `x`, `y`, `ref`, `edge`, `revision` | `scrollTo` |
| `scrollBy` | `dx`, `dy` | `scrollBy` |
| `navigate` | `url` (required) | `navigate` |
| `back`, `forward`, `reload` | — | same |
| `dialog` | `dialogAction` (`accept`/`dismiss`, sent as `action`), `promptText` | `dialog` |
| `upload` | `files` (array, ≤ 8) | `upload` |
| `canopy` | `canopy` (object: Canopy `action` + its parameters, without `space`/`lease`) — only overlay changes (`enable`, `disable`, `reset`, `grid`, `pageRulers`, `xray`, `ruler add/remove/clear`, `draw add/remove/undo/clear`, `highlight`, `laser`, `annotate add/remove/clear`, `reference` with an `overlay` or `clear`, and `inspect`/`find`/`measure`/`breakpoints`/`diagnose`/`spacing`/`reference` with `highlight`/`draw`; `screenshot` inside any of them) | `canopy` |
| `cookies` | `space?`, `lease?`, `cookies` (object: cookies `action` + its parameters, without `space`/`lease`) — only changes (`import`, `clear`, `setDefault`); `import` takes `include` (`cookies`/`localStorage`/`sessionStorage`) and `origins` (spec 040, fresh space); sensitive sites need `allowSensitive` (only on the user's explicit request), `cf_clearance`/`__cf_bm` never imported; values never returned | `cookies` |
| `emulation` | `emulation` (object: the `emulation` fields, without `space`/`lease`): `network`, `cpuThrottling`, `geolocation`, `permissions`, `timezone`, `acceptLanguage`, the review simulations `forcedColors`, `contrast`, `reducedTransparency`, `visionDeficiency` (spec 043), `clear:[field…]` (removes those simulations, keeps the rest), … or `reset:true` | `emulation` |
| `policy` | `policy` (object: `routes`, `downloads`, `dialogs`, `popups`, …; `evaluate`, `state`, `heap` and `credentials` are refused with `-32602`: only the user sets them, with the `policy` command from the CLI or the window) | `policy` |
| `route` | `route` (object: `action` `add` + `rule`, `remove` + `id`, or `clear`) — `list` goes to `inspect` | `route` |
| `consent` | `consent` (object: `action:"reject"` + one target `selector`/`text`/`ref`) — **reject only** (spec 032). `accept` (or `acceptMarketing`) is refused with `CONSENT_REJECT_ONLY` (`-32602` in 2025-11-25): accepting cookies is the user's decision, with the CLI `consent` command | `consent` |
| `storage` | `storage` (object: `action` `set` + `items`, `remove` + `keys`, or `clear`; `origin?`, `area?`) — `list`/`get`/`indexedDb` go to `inspect` | `storage` |
| `evaluate` | `evaluate` (object: `expression` or `function` + `arg`, `frame?`, `world?`, `timeoutMs?`, `maxResultBytes?`). Announced always; answers `EVALUATE_DISABLED` unless the user started Nautaz with `--allow-evaluate`, and `POLICY_DENY` unless the user allowed the space. `world:"main"` (spec 033) also needs the user's `--allow-evaluate-main-world` and `policy evaluate:"main"`. Never ask to enable it | `evaluate` |
| `handoff` | `handoff` (object: `reason` (required for a request), `allowHeadless?`, `action?` `request` (default) or `cancel`) — spec 053. A person takes over the page (CAPTCHA, SMS/2FA, payment or legal confirmation); mutations of the space then answer `HANDOFF_PENDING` until the person gives control back. `take`/`return` are refused (`HANDOFF_RETURN_FORBIDDEN` from the daemon, whatever client name the host sends): only the person returns control, in the window or with the local CLI. The state is in `status.handoff` | `handoff` |
| `group` | `group` (object: `action` `navigate` (`group`, `url`, `leases?` = `{space: token}` per member), `sync` (`scroll?`, `navigation?`) or `update` (`leader?`, `name?`)); no `space`/`lease` at the top level | `group` (spec 043-A: `navigate` returns each member's result; a member leased by someone else fails with `LEASE_*` unless its token is in `leases`) |
| `state` | `state` (object: `action` `save`/`load`, **`name`** (a file name in the user's state folder, see `inspect artifacts`), `domains` \| `allDomains`, `allowSensitive?`, `overwrite?`, `encrypt?`) — spec 033. `path` is refused (`-32602`): absolute paths, `..`, sub-folders and symlinks are for the user's CLI. `load` only into a fresh space. Values never returned. `keyStatus`/`keyDelete` (the user's state key, spec 039) are refused | `state` |

The parameters of `emulation`, `policy`, `route`, `storage`, `evaluate`, `state`, `record`, `har` and `trace` travel in one
object named after the command (as with `canopy`/`cookies`); `space`/`lease` stay top-level and
are rejected inside it. The arguments are validated like the daemon does before it is called
(`-32602` for an invalid value, `route list` sent to `act` or `route add` sent to `inspect`).

### `run`

`space`, `steps` (required), `lease`, `deadlineMs`, `stopOnError`, `variables` (string values
only) → `plan`. Same step ops as `commands.md` § plan (including `expect`, `route`/`emulation`
since spec 032 — with the simulations and `clear` since spec 043 —, `audit` with `assert` and
`insights` with `rules`/`save`/`against`/`limit` since spec 051, `login` and `fill` with
`credential`/`field` since spec 052, `handoff` with `reason`/`allowHeadless?` since spec 053: it ends
the plan with `PLAN_HANDOFF` and `remainingSteps`),
except `evaluate`: a `run` with an `evaluate` step (or `allowEvaluate`) is rejected with `-32602`.
The `check` of an audit finding (`{"op":"audit","rules":[…],"scope":{…},"assert":true}`) and of a
`canopy style` read (`{"op":"canopy","action":"style",…,"expect":{…}}`) is a step as returned:
it fails while the defect is there and passes once it is fixed.

A failed `expect` (`EXPECT_FAILED`, `EXPECT_BASELINE_*`) is `isError:true` and its text keeps
the details: `{"error":{"code","message","details":{"reason","expected","actual","candidates"?…}}}`.
Handoff errors (`HANDOFF_*`, and `PLAN_HANDOFF` with its `remainingSteps`) keep their details the
same way (spec 053).

### `inspect`

| `action` | Arguments | Daemon command |
| --- | --- | --- |
| `capabilities` | — | `capabilities` (`profile` is an old alias, not in the schema) |
| `status`, `navigation` | `space`, `detail` | `status` |
| `resources` | `space`, `since`, `limit`, `type`, `status`, `urlContains` | `resources` with `summaryOnly:true` forced (no records, no `cursor`) |
| `console` | `space`, `since`, `limit`, `level`, `clear` | `console` (stacks compacted; `sourceMaps.dir` is CLI-only, refused with `-32602`: it reads local files) |
| `assets`, `frames` | `space` | `assets`, `frames` |
| `metrics` | `space`, `scope` (default `all`), `since`, `limit` | `metrics` |
| `insights` | `space`, `rules`, `save`, `against`, `crux`, `formFactor`, `limit` (flat; the last five are accepted but not in the schema) | `insights` (spec 051: findings with evidence, savings, hint; LCP/CLS/INP attribution; no lease) |
| `heap` | `space`, `lease`, `heap` (object: `action` `list`, `compare` + `before`/`after`/`top`, or `snapshot` + `name`/`top`) | `heap` (spec 051: answer reduced to summary + path; `snapshot` only works if the user already set `policy {"heap":"allow"}` with the CLI, otherwise `POLICY_DENY`) |
| `memory` | `space?` | `memory` (app total + per-space process RAM) |
| `activity` | `space`, `limit`, `since`, `kinds` | `activity` (commands answered + page events, never parameters) |
| `credentials` | — | `credentials` `action:"list"` (spec 052: `name`, `origins`, `totp`, `recipe`, `lastUsedMs` of the user's vault; never a username, password, TOTP secret or note). List only |
| `connections` | — | `connections` `action:"list"` (spec 042-B: the daemon's clients with `client`, `via`, `state`, counters; this session is the row whose `client` is your host's name). List only |
| `evidence` | `space`, `evidenceAction` (sent as `action`: `start`/`stop`/`status`/`export`/`exportPreview`), `captureFrames`, `maxEntries`, `maxFrames`, `maxFrameBytes`, `captureSnapshots`, `maxSnapshots`, `maxSnapshotBytes` (spec 050; the last two are accepted but not in the schema), `lease`, `report` (object, spec 044-A: `format`, `profile`, `locale`, `exclude`, `sections`, `expect`, `maxHtmlBytes`, `brand` — over MCP `brand` is only a saved brand id; an inline brand object is refused with `-32602`). `sections` hides sections by name, `replay` and `case` included (spec 044-B: `{"replay":false,"case":false}`); the options are checked before the daemon, so an unknown or unhideable section is `-32602` | `evidence` |
| `canopy` | `space`, `canopy` (object: Canopy `action` + parameters) — only reads (`status`, `inspect`, `measure`, `color`, `font`, `find`, `cssGrid`, `breakpoints`, `viewport`, `page`, `style` (also with `expect`: `EXPECT_FAILED` `reason:"styleMismatch"`), `align` (also with `assert`), `compare`, `diagnose`, `spacing`, `cascade` (spec 049; `save`/`against` included), `reference` without `overlay`/`draw`, `annotate list`, `ruler list`, `draw list`) | `canopy` (no lease) |
| `cookies` | `space?`, `cookies` (object: cookies `action` + parameters) — only reads (`sources`, `default`, `list`) | `cookies` (no lease) |
| `route` | `space`, `route` (object: `{"action":"list"}`) | `route` (no lease) |
| `record` | `space`, `lease`, `record` (object: `action` `start`/`stop`/`status` + options) | `record` (like `evidence`: an artifact, the page is untouched) |
| `har` | `space`, `har?` (object: `since`, `urlContains`, `resourceType`) | `har` (file path; no bodies) |
| `trace` | `space`, `lease`, `trace` (object: `action` `start`/`stop`/`status`, `categories`) | `trace` (one per process) |
| `storage` | `space`, `storage` (object: `action` `list`/`get` + `keys`/`indexedDb`, `origin?`, `area?`, `cursor?`, `limit?`) | `storage` (no lease; sensitive values `[redacted]`) |
| `artifacts` | `brand?` | `artifacts` `action:"dirs"` (spec 019: effective output folders and the default recording format; read-only — changing them is the user's call, through the CLI/socket `artifacts` command). Spec 044-A: `brand:"*"` lists the saved report brands (`reportBrands`), `brand:"<id>"` reads one (`reportBrand`). Creating, changing, deleting or choosing the default brand is not in MCP (CLI/socket only) |

A Canopy read sent to `act`, or an overlay change sent to `inspect`, is rejected with `-32602`
before the daemon is called; `space`/`lease` inside the `canopy` object are rejected too. In a
`run` plan, Canopy steps are flat: `{"op":"canopy","action":"highlight","selector":"h1","step":1}`
(sub-operation key `verb`, never `op`).

### Not exposed over MCP

`state` with a `path` (only `name` inside the state folder, spec 033), `state` in `inspect` and
in `run` plans, `policy.evaluate`/`policy.state`/`policy.heap` (spec 051: heap snapshots hold
every string of the page)/`policy.credentials` (spec 052: the user opens sign-in per space),
`credentials` `add`/`edit`/`remove` (spec 052: only the user's CLI `nautaz credentials` or the
window's Settings; no daemon command exists for them) and `evaluate` plan steps (the agent
cannot open evaluate for itself), `act` (F54 composite), `consent accept` (accepting cookies and
marketing is the user's decision; `reject` is available), `crux` (needs a key from the environment
and external network), `connections` `pause`/`resume`/`revoke` (spec 042-B: an agent must never
disable another agent, or lift a pause the user set on itself; only the list is exposed),
`profiles` `create`/`delete` (the user signs in and owns the QA profiles; delete needs their
confirmation), `handoff` `take`/`return` (spec 053: giving control back is the person's), `group` `setPreset`/`resetPresets` (the user's saved viewport presets), `cancel`
(the MCP server is sequential and does not read stdin during a call, so a cancel tool could
never run in time), `shutdown`, resource record listings, and `nautaz gherkin promote`
(spec 044-B: it is not a daemon command but an offline CLI that reads a timeline from a path and
writes `case.feature`/`case.plan.json` to a folder; the promoted case already reaches the agent
inside the exported report, section `case`, and turning a case into a run stays a user decision). Use
`nautaz cli` (or the socket) for those; they work on the same spaces because both talk to the
same daemon.

## Examples

Ids 10–18 and 21–25 form one session on the demo search page (`SP` = the space id
returned by id 10); 19 and 20 show the shape of other calls.

```json
{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"workspace","arguments":{"action":"create","viewport":{"width":1280,"height":800}}}}
{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"act","arguments":{"action":"navigate","space":"SP","url":"http://127.0.0.1:8765/search"}}}
{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"observe","arguments":{"action":"wait","space":"SP","condition":{"kind":"load"},"timeoutMs":5000}}}
{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"observe","arguments":{"action":"snapshot","space":"SP","role":"searchbox"}}}
{"jsonrpc":"2.0","id":14,"method":"tools/call","params":{"name":"act","arguments":{"action":"fill","space":"SP","ref":"r2","text":"gherkin"}}}
{"jsonrpc":"2.0","id":15,"method":"tools/call","params":{"name":"act","arguments":{"action":"press","space":"SP","key":"Enter"}}}
{"jsonrpc":"2.0","id":16,"method":"tools/call","params":{"name":"observe","arguments":{"action":"wait","space":"SP","condition":{"kind":"networkQuiet","idleMs":300}}}}
{"jsonrpc":"2.0","id":17,"method":"tools/call","params":{"name":"observe","arguments":{"action":"snapshot","space":"SP","role":"link","limit":5}}}
{"jsonrpc":"2.0","id":32,"method":"tools/call","params":{"name":"observe","arguments":{"action":"snapshot","space":"SP","mode":"ax","interactiveOnly":true}}}
{"jsonrpc":"2.0","id":33,"method":"tools/call","params":{"name":"observe","arguments":{"action":"find","space":"SP","role":"button","name":"Search"}}}
{"jsonrpc":"2.0","id":39,"method":"tools/call","params":{"name":"observe","arguments":{"action":"audit","space":"SP","rules":["contrast.text","form.label"]}}}
{"jsonrpc":"2.0","id":41,"method":"tools/call","params":{"name":"observe","arguments":{"action":"audit","space":"SP","rules":["img.alt"],"selector":"img.hero","assert":true}}}
{"jsonrpc":"2.0","id":42,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"canopy","space":"SP","canopy":{"action":"style","selector":".cta","properties":["color"],"expect":{"color":"rgb(255, 255, 255)"}}}}}
{"jsonrpc":"2.0","id":46,"method":"tools/call","params":{"name":"run","arguments":{"space":"SP","stopOnError":false,"steps":[{"op":"emulation","forcedColors":"active"},{"op":"audit","rules":["contrast.text"],"assert":true},{"op":"emulation","clear":["forcedColors"]}]}}}
{"jsonrpc":"2.0","id":40,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"canopy","space":"SP","canopy":{"action":"compare","spaces":["SP2"],"read":"style","selector":".cta","properties":["font-size"]}}}}
{"jsonrpc":"2.0","id":18,"method":"tools/call","params":{"name":"run","arguments":{"space":"SP","deadlineMs":10000,"steps":[{"op":"click","ref":"r6"},{"op":"wait","condition":{"kind":"url","url":"/login"}},{"op":"snapshot","role":"textbox","as":"fields"}]}}}
{"jsonrpc":"2.0","id":19,"method":"tools/call","params":{"name":"act","arguments":{"action":"dialog","space":"SP","dialogAction":"accept","promptText":"Ada"}}}
{"jsonrpc":"2.0","id":20,"method":"tools/call","params":{"name":"act","arguments":{"action":"touch","space":"SP","gesture":{"kind":"tap","x":100,"y":150}}}}
{"jsonrpc":"2.0","id":21,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"console","space":"SP","level":"error"}}}
{"jsonrpc":"2.0","id":22,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"metrics","space":"SP","scope":"page"}}}
{"jsonrpc":"2.0","id":51,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"insights","space":"SP","save":"before"}}}
{"jsonrpc":"2.0","id":52,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"insights","space":"SP","against":"before"}}}
{"jsonrpc":"2.0","id":53,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"heap","space":"SP","heap":{"action":"compare","before":"before","after":"after"}}}}
{"jsonrpc":"2.0","id":54,"method":"tools/call","params":{"name":"run","arguments":{"space":"SP","steps":[{"op":"insights","rules":["lcpBreakdown"],"as":"perf"}]}}}
{"jsonrpc":"2.0","id":32,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"memory"}}}
{"jsonrpc":"2.0","id":37,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"artifacts"}}}
{"jsonrpc":"2.0","id":38,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"artifacts","brand":"*"}}}
{"jsonrpc":"2.0","id":39,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"evidence","space":"SP","evidenceAction":"exportPreview","report":{"format":"html","locale":"es","brand":"nautaz"}}}}
{"jsonrpc":"2.0","id":49,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"evidence","space":"SP","evidenceAction":"exportPreview","report":{"format":"html","sections":{"replay":false,"case":false}}}}}
{"jsonrpc":"2.0","id":33,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"activity","space":"SP","kinds":["command","navigation"],"limit":20}}}
{"jsonrpc":"2.0","id":34,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"canopy","space":"SP","canopy":{"action":"measure","from":{"ref":"r4"},"to":{"ref":"r5"}}}}}
{"jsonrpc":"2.0","id":44,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"canopy","space":"SP","canopy":{"action":"diagnose","selector":".card .title","save":"title"}}}}
{"jsonrpc":"2.0","id":45,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"canopy","space":"SP","canopy":{"action":"cascade","selector":"#buy","properties":["color","padding"]}}}}
{"jsonrpc":"2.0","id":46,"method":"tools/call","params":{"name":"act","arguments":{"action":"canopy","space":"SP","lease":"TOKEN","canopy":{"action":"annotate","items":[{"selector":"#buy","label":"Covered by the toast"}],"screenshot":true}}}}
{"jsonrpc":"2.0","id":35,"method":"tools/call","params":{"name":"act","arguments":{"action":"canopy","space":"SP","canopy":{"action":"highlight","selector":"h1","step":1,"label":"Title"}}}}
{"jsonrpc":"2.0","id":36,"method":"tools/call","params":{"name":"run","arguments":{"space":"SP","steps":[{"op":"canopy","action":"grid","size":8},{"op":"canopy","action":"inspect","selector":"h1","as":"title"}]}}}
{"jsonrpc":"2.0","id":37,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"cookies","cookies":{"action":"sources"}}}}
{"jsonrpc":"2.0","id":38,"method":"tools/call","params":{"name":"act","arguments":{"action":"cookies","space":"SP","cookies":{"action":"import","domains":["gumroad.com"]}}}}
{"jsonrpc":"2.0","id":39,"method":"tools/call","params":{"name":"act","arguments":{"action":"cookies","space":"SP","cookies":{"action":"import","domains":["localhost"],"include":["cookies","localStorage"],"origins":["http://localhost:4200"]}}}}
{"jsonrpc":"2.0","id":40,"method":"tools/call","params":{"name":"act","arguments":{"action":"policy","space":"SP","policy":{"routes":"allow"}}}}
{"jsonrpc":"2.0","id":41,"method":"tools/call","params":{"name":"act","arguments":{"action":"route","space":"SP","route":{"action":"add","rule":{"url":"*/api/cart","fulfill":{"status":500,"contentType":"application/json","body":"{\"error\":\"boom\"}"}}}}}}
{"jsonrpc":"2.0","id":42,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"route","space":"SP","route":{"action":"list"}}}}
{"jsonrpc":"2.0","id":43,"method":"tools/call","params":{"name":"workspace","arguments":{"action":"claim","space":"SP","owner":"agent-a"}}}
{"jsonrpc":"2.0","id":44,"method":"tools/call","params":{"name":"act","arguments":{"action":"consent","space":"SP","lease":"LEASE","consent":{"action":"reject","selector":"#reject-all"}}}}
{"jsonrpc":"2.0","id":45,"method":"tools/call","params":{"name":"run","arguments":{"space":"SP","lease":"LEASE","steps":[{"op":"route","action":"add","rule":{"url":"*/api/cart","fulfill":{"status":500,"body":"{}"}}},{"op":"emulation","network":"slow3g"},{"op":"navigate","url":"http://127.0.0.1:8765/cart"}]}}}
{"jsonrpc":"2.0","id":46,"method":"tools/call","params":{"name":"workspace","arguments":{"action":"release","space":"SP","lease":"LEASE"}}}
{"jsonrpc":"2.0","id":54,"method":"tools/call","params":{"name":"workspace","arguments":{"action":"profiles"}}}
{"jsonrpc":"2.0","id":55,"method":"tools/call","params":{"name":"workspace","arguments":{"action":"create","profile":"qa-shop"}}}
{"jsonrpc":"2.0","id":56,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"connections"}}}
{"jsonrpc":"2.0","id":61,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"credentials"}}}
{"jsonrpc":"2.0","id":62,"method":"tools/call","params":{"name":"act","arguments":{"action":"login","space":"SP","credential":"staging-admin"}}}
{"jsonrpc":"2.0","id":63,"method":"tools/call","params":{"name":"act","arguments":{"action":"fill","space":"SP","ref":"r9","credential":"mfa-admin","field":"totp"}}}
{"jsonrpc":"2.0","id":64,"method":"tools/call","params":{"name":"run","arguments":{"space":"SP","steps":[{"op":"login","credential":"staging-admin","as":"who"},{"op":"expect","assert":{"kind":"url","url":"/dashboard","match":"contains"}}]}}}
{"jsonrpc":"2.0","id":65,"method":"tools/call","params":{"name":"workspace","arguments":{"action":"create","name":"checkout","reuse":true}}}
{"jsonrpc":"2.0","id":66,"method":"tools/call","params":{"name":"act","arguments":{"action":"handoff","space":"@checkout","handoff":{"reason":"Solve the CAPTCHA, then return control"}}}}
{"jsonrpc":"2.0","id":67,"method":"tools/call","params":{"name":"observe","arguments":{"action":"wait","space":"@checkout","condition":{"kind":"handoff"},"timeoutMs":1800000}}}
{"jsonrpc":"2.0","id":68,"method":"tools/call","params":{"name":"act","arguments":{"action":"handoff","space":"@checkout","handoff":{"action":"cancel"}}}}
{"jsonrpc":"2.0","id":69,"method":"tools/call","params":{"name":"run","arguments":{"space":"@checkout","steps":[{"op":"navigate","url":"http://127.0.0.1:8765/checkout"},{"op":"handoff","reason":"Confirm the payment, then return control"},{"op":"expect","assert":{"kind":"text","text":"Order placed"}}]}}}
{"jsonrpc":"2.0","id":57,"method":"tools/call","params":{"name":"workspace","arguments":{"action":"group","group":{"action":"create","presets":["mobile","tablet","desktop"],"url":"http://127.0.0.1:8765/search"}}}}
{"jsonrpc":"2.0","id":58,"method":"tools/call","params":{"name":"act","arguments":{"action":"group","group":{"action":"sync","group":"g1","scroll":true}}}}
{"jsonrpc":"2.0","id":59,"method":"tools/call","params":{"name":"act","arguments":{"action":"group","group":{"action":"navigate","group":"g1","url":"http://127.0.0.1:8765/cart","leases":{"SP2":"LEASE"}}}}}
{"jsonrpc":"2.0","id":60,"method":"tools/call","params":{"name":"workspace","arguments":{"action":"group","group":{"action":"dissolve","group":"g1","close":true}}}}
{"jsonrpc":"2.0","id":43,"method":"tools/call","params":{"name":"act","arguments":{"action":"emulation","space":"SP","emulation":{"geolocation":{"latitude":35.6762,"longitude":139.6503},"permissions":{"geolocation":"grant"},"timezone":"Asia/Tokyo","acceptLanguage":"ja-JP"}}}}
{"jsonrpc":"2.0","id":44,"method":"tools/call","params":{"name":"act","arguments":{"action":"emulation","space":"SP","emulation":{"network":"slow3g","cpuThrottling":4}}}}
{"jsonrpc":"2.0","id":47,"method":"tools/call","params":{"name":"act","arguments":{"action":"emulation","space":"SP","emulation":{"visionDeficiency":"deuteranopia","contrast":"more"}}}}
{"jsonrpc":"2.0","id":48,"method":"tools/call","params":{"name":"act","arguments":{"action":"emulation","space":"SP","emulation":{"clear":["visionDeficiency","contrast"]}}}}
{"jsonrpc":"2.0","id":45,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"har","space":"SP","har":{"urlContains":"/api/"}}}}
{"jsonrpc":"2.0","id":46,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"trace","space":"SP","trace":{"action":"start"}}}}
{"jsonrpc":"2.0","id":47,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"trace","space":"SP","trace":{"action":"stop"}}}}
{"jsonrpc":"2.0","id":48,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"record","space":"SP","record":{"action":"start","format":"mp4"}}}}
{"jsonrpc":"2.0","id":49,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"storage","space":"SP","storage":{"action":"get","keys":["theme"]}}}}
{"jsonrpc":"2.0","id":50,"method":"tools/call","params":{"name":"act","arguments":{"action":"storage","space":"SP","storage":{"action":"set","items":{"theme":"dark"}}}}}
{"jsonrpc":"2.0","id":51,"method":"tools/call","params":{"name":"act","arguments":{"action":"evaluate","space":"SP","evaluate":{"function":"(sel) => document.querySelectorAll(sel).length","arg":"h2"}}}}
{"jsonrpc":"2.0","id":52,"method":"tools/call","params":{"name":"act","arguments":{"action":"state","space":"SP","state":{"action":"save","name":"shop.json","domains":["shop.example.test"]}}}}
{"jsonrpc":"2.0","id":53,"method":"tools/call","params":{"name":"act","arguments":{"action":"state","space":"NEW","state":{"action":"load","name":"shop.json","domains":["shop.example.test"]}}}}
{"jsonrpc":"2.0","id":23,"method":"tools/call","params":{"name":"inspect","arguments":{"action":"evidence","space":"SP","evidenceAction":"start","captureFrames":true}}}
{"jsonrpc":"2.0","id":24,"method":"tools/call","params":{"name":"observe","arguments":{"action":"screenshot","space":"SP","mode":"clip","clip":{"x":0,"y":0,"width":320,"height":200},"inline":true}}}
{"jsonrpc":"2.0","id":25,"method":"tools/call","params":{"name":"observe","arguments":{"action":"text","space":"SP","format":"markdown","maxChars":5000}}}
{"jsonrpc":"2.0","id":26,"method":"tools/call","params":{"name":"observe","arguments":{"action":"html","space":"SP","selector":"form","strip":["scripts","styles"]}}}
{"jsonrpc":"2.0","id":27,"method":"tools/call","params":{"name":"observe","arguments":{"action":"meta","space":"SP","sections":["basic","robots"]}}}
{"jsonrpc":"2.0","id":28,"method":"tools/call","params":{"name":"observe","arguments":{"action":"pdf","space":"SP","paper":"Letter","margins":"none"}}}
{"jsonrpc":"2.0","id":29,"method":"tools/call","params":{"name":"observe","arguments":{"action":"expect","space":"SP","assert":{"kind":"text","text":"Pedido confirmado"},"timeoutMs":8000}}}
{"jsonrpc":"2.0","id":25,"method":"tools/call","params":{"name":"workspace","arguments":{"action":"close","space":"SP"}}}
{"jsonrpc":"2.0","id":26,"method":"tools/call","params":{"name":"workspace","arguments":{"action":"maximize","space":"SP"}}}
{"jsonrpc":"2.0","id":27,"method":"tools/call","params":{"name":"workspace","arguments":{"action":"restore"}}}
```

Result of a successful call (the `text` is the daemon `result` as compact JSON, in the compact
view for `snapshot`/`status`):

```jsonc
{"jsonrpc":"2.0","id":13,"result":{"content":[{"type":"text","text":"{\"count\":1,\"detail\":\"compact\",\"nodes\":[{\"ref\":\"r2\",\"role\":\"searchbox\",\"name\":\"Query\",\"depth\":3,\"rect\":[20,20,300,40],\"editable\":true}],...}"}],"isError":false}}
{"jsonrpc":"2.0","id":24,"result":{"content":[{"type":"text","text":"{\"path\":\"/…/screenshots/….png\",\"width\":320,\"height\":200,...}"},{"type":"image","mimeType":"image/png","data":"iVBORw0KGgo…"}],"isError":false}}
{"jsonrpc":"2.0","id":30,"result":{"content":[{"type":"text","text":"{\"error\":{\"code\":\"STALE_REFERENCE\",\"message\":\"STALE_REFERENCE:r9999\"}}"}],"isError":true}}
{"jsonrpc":"2.0","id":31,"error":{"code":-32602,"message":"Invalid params: unknown act action \"eval\""}}
```

The same call in 2026-07-28 (`_meta` version on the request):

```jsonc
{"jsonrpc":"2.0","id":3,"result":{"resultType":"complete","content":[{"type":"text","text":"[{\"id\":\"SP\",...}]"}],"structuredContent":[{"id":"SP",...}],"isError":false,"_meta":{"io.modelcontextprotocol/serverInfo":{"name":"nautaz","version":"0.1.x"}}}}
{"jsonrpc":"2.0","id":4,"result":{"resultType":"complete","content":[{"type":"text","text":"{\"error\":{\"code\":\"INVALID_ARGUMENT\",\"message\":\"unknown act action \\\"eval\\\"\"}}"}],"isError":true,"_meta":{...}}}
{"jsonrpc":"2.0","id":5,"error":{"code":-32022,"message":"Unsupported protocol version","data":{"supported":["2026-07-28","2025-11-25"],"requested":"1900-01-01"}}}
```
