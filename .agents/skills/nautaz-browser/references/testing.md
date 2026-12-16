# Writing and running web E2E tests with Nautaz

Three ways to express a test, cheapest first:

| Style | Use when | Tool |
| --- | --- | --- |
| Gherkin feature | Readable acceptance tests with a closed, typed vocabulary (Cucumber Expressions: forms and form tables, role+name clicks, select/check/hover/drag/upload, `expect`-based assertions, embedded plans) plus project aliases (`--steps FILE`) | `nautaz gherkin` (`gherkin.md`); check steps first with `--dry-run`, browse them with `--list-steps`, fix typos with `suggest`; `@shared-space` on a `Rule` to keep one login across its scenarios, `--step-timeout` for slow pages |
| Typed `plan` | Deterministic sequences, one round trip per page state | `plan` / MCP `run` |
| Script with the client | Branching, loops, assertions on results, fixtures | `scripts/nautaz_client.py` or `nautaz cli` |

## Ground rules

- Prove behavior with a real CEF build (`--features cef-engine`); the default build only
  validates JSON. Never fake pages or results.
- Run headless and isolated: `env -u DISPLAY -u WAYLAND_DISPLAY nautaz serve --headless
  --socket <private dir>/nautaz.sock` with its own `NAUTAZ_ARTIFACTS`, `NAUTAZ_DOWNLOADS`,
  `NAUTAZ_UPLOADS` and a temporary profile (the default). Never `--xephyr` in automation.
- Serve fixtures on `127.0.0.1` (stdlib `http.server` is enough, see `scripts/demo_fixture.py`).
  Do not hit third-party sites from tests; never send real credentials.
- Verify effects through the page or the fixture server, not by trusting `accepted:true`.
- `cargo test --locked` rebuilds `target/debug/nautaz` without CEF. Run unit tests first, then
  `cargo build --locked --features cef-engine`, then live tests.

## Waits are the assertions

Never sleep blindly. Each check is a `wait` that either matches or fails with `WAIT_TIMEOUT`:

```json
{"method":"wait","params":{"space":"SP","condition":{"kind":"text","text":"Saved"},"timeoutMs":5000}}
{"method":"wait","params":{"space":"SP","condition":{"kind":"url","url":"http://127.0.0.1:8765/welcome","mode":"equals"}}}
{"method":"wait","params":{"space":"SP","condition":{"kind":"selector","selector":"#results li:nth-child(3)"}}}
{"method":"wait","params":{"space":"SP","condition":{"kind":"role","role":"alert","name":"Invalid password"}}}
{"method":"wait","params":{"space":"SP","condition":{"kind":"all","conditions":[{"kind":"url","url":"/cart"},{"kind":"text","text":"1 item"}]}}}
```

- `load` waits for the load event **and** the first painted frame; use it after every
  `navigate`.
- To check an outcome (not just wait for it), use `expect` (`commands.md` § expect): it
  retries like `wait` but fails with `EXPECT_FAILED` carrying `expected`, `actual` and
  candidates, and works as a `plan` step:

```json
{"method":"plan","params":{"space":"SP","steps":[{"op":"click","ref":"r6"},{"op":"expect","assert":{"kind":"url","url":"/welcome"}},{"op":"expect","assert":{"kind":"text","text":"Welcome"}}]}}
```
- `networkQuiet` (`idleMs` 100–10000, default 500): no request started, answered or finished for
  that long, with at most `maxInflight` requests still waiting for headers. Use it after actions
  that trigger XHR/fetch with no stable DOM marker. Pages with long-poll, SSE or WebSockets
  never go quiet: pass `maxInflight` (1–8) or wait for DOM text instead. Body transfer after the
  headers is not observed.
- Negative checks: snapshot with a `text` filter and assert `count == 0`; there is no "wait
  until absent" condition.
- Value checks: `snapshot` with `scope` on the field, `includeValues:true` and a large
  `valueMaxChars`; check `valueTruncated` before trusting a long value. Sensitive fields are
  always `[redacted]`.

## Plans as test steps

A plan is a compact, deterministic test body. Example: assert an error path and the success path.

```json
{"method":"plan","params":{"space":"SP","deadlineMs":15000,"stopOnError":true,"steps":[{"op":"navigate","url":"http://127.0.0.1:8765/login"},{"op":"wait","condition":{"kind":"load"}},{"op":"snapshot","limit":20},{"op":"click","ref":"r6"},{"op":"wait","condition":{"kind":"text","text":"Missing credentials"}},{"op":"fill","ref":"r3","text":"qa@example.test"},{"op":"fill","ref":"r5","text":"${password}"},{"op":"click","ref":"r6"},{"op":"wait","condition":{"kind":"url","url":"/welcome"}}],"variables":{"password":"<value the user gave you>"}}}
```

Refs `r3`/`r5`/`r6` are those the in-plan `snapshot` issues for the demo login page in a fresh
space; when you do not know the refs ahead, run an observe plan first (recipe 2). Assert on
`completed:true`; on failure report `planError.code`, `stoppedAt` and the failing step's
`error`. Keep `deadlineMs` under ~19 s when the plan goes through `nautaz cli`/MCP (20 s client
timeout), or use `scripts/nautaz_client.py`.

## A minimal Python test

```python
import sys
sys.path.insert(0, "skills/nautaz-browser/scripts")
from nautaz_client import Nautaz, NautazError

nz = Nautaz()          # default socket; Nautaz("/path/nautaz.sock") otherwise
space = nz.call("space.create", {"viewport": {"width": 1280, "height": 800}})["space"]
try:
    nz.call("navigate", {"space": space, "url": "http://127.0.0.1:8765/search"})
    nz.call("wait", {"space": space, "condition": {"kind": "load"}})
    box = nz.call("snapshot", {"space": space, "role": "searchbox"})["nodes"][0]["ref"]
    nz.call("fill", {"space": space, "ref": box, "text": "refs"})
    nz.call("press", {"space": space, "key": "Enter"})
    nz.call("wait", {"space": space, "condition": {"kind": "text", "text": "Snapshot and refs"}})
    links = nz.call("snapshot", {"space": space, "role": "link", "scope": "#results"})["nodes"]
    assert [n["name"] for n in links] == ["Snapshot and refs"], links
    errors = nz.call("console", {"space": space, "level": "error"})["records"]
    assert not errors, errors
except NautazError as error:
    nz.call("screenshot", {"space": space})   # evidence for the failure
    raise
finally:
    nz.call("space.close", {"space": space})
```

## Freshness of screenshots

`status.frameGeneration` increases with each painted frame. To capture the result of an action:
read the generation before acting, act, then `screenshot` with `minGeneration: baseline+1`
(`STALE_FRAME` = not painted yet, retry shortly). A fresh frame proves something was painted,
not that the effect is visible: assert the effect with `wait`/`snapshot`.

## Evidence and replay

For a reviewable record of a test run:

1. `evidence` `start` (optionally `captureFrames:true`) before the steps.
2. Run the test.
3. `evidence` `export` → `<artifacts>/evidence/<session>/timeline.json` (`nautaz.evidence/v1`),
   `index.html` (static viewer, open it in any browser) and `frames/`, plus the portable
   report `report.html` (or `report.zip`) and `ctrf-report.json` (CTRF 0.3.0). To share it,
   `exportPreview` first, review the listed frames, then `export` with `expect` (the
   preview's `manifestHash`) and `exclude` for frames whose pixels show private data (recipe 27).
4. Attach the directory to the report. `timeline.json#/reexecution/plan` can re-run the
   session after you add a `snapshot` step and supply `${secret_N}` values (recipe 10).

Evidence never stores typed text, `promptText`, plan variables, lease tokens or sensitive
query values. With `recording` builds, `record` adds a WebM video (recipe 11).

The report has a **replay** (every step, page event and console error in order with the last
frame up to it; previous/next, play by time, a scrubber) that only shows the evidence, and a
**repeatable case** (Gherkin + plan, up to the first failure). Write the case files with
`nautaz gherkin promote` (recipe 28) and run them yourself: replaying and executing are
different actions.

## Tests in CI

`examples/ci/` is a copyable example (recipe 29): a fixture app with `/healthz`, a green suite
and a suite that fails on purpose, `run-qa.sh` (readiness wait, `nautaz serve --headless`,
`nautaz gherkin` with `--junit`, `--ctrf`, `--json-report`, `--evidence`, daemon always shut
down) and `.github/workflows/qa-example.yml` (uploads the reports with `if: always()`). Exit
codes tell an assertion (1) from infrastructure (3), a timeout (4) and a cancel (5);
`--retries N` marks a scenario that passes later as flaky (Surefire `flakyFailure`).

Since 0.7.0 a **project profile** (`nautaz.project/v1`, recipe 31) keeps those settings in the
repository: suites, tags, viewports, base URL, step timeout, concurrency, retries and evidence
policy. `nautaz gherkin --project FILE` validates it before touching the daemon (exit 2,
`PROJECT_INVALID` naming the field), runs suites × viewports in parallel cells and writes one
run folder with `summary.json`, a CTRF file for the whole run and a suite `report.html` that
links each scenario's evidence report, failed attempts of retries included.

## Cancellation in tests

From another process: `nautaz cli cancel '{"space":"SP","reason":"test timeout"}'`. The running
`wait`/`act`/`plan` returns `CANCELLED`/`PLAN_CANCELLED` within ~0.1 s; inspect the page before
continuing because effects may have applied. The MCP server cannot forward cancellation.

## The repository's own E2E suites

Run from the repo root after `cargo build --locked --features cef-engine` with
`export LD_LIBRARY_PATH=$PWD/target/debug`. Each script starts its own daemon, fixtures and
private session directory and cleans up.

```bash
# headless-native scripts
env -u DISPLAY -u WAYLAND_DISPLAY python3 examples/e2e_s3_linux.py $PWD/target/debug/nautaz
env -u DISPLAY -u WAYLAND_DISPLAY python3 examples/e2e_s2.py $PWD/target/debug/nautaz --headless
# scripts that insist on a DISPLAY value: force headless, no X server needed
env -u WAYLAND_DISPLAY NAUTAZ_HEADLESS=1 DISPLAY=:97 python3 examples/e2e_s2_plan.py $PWD/target/debug/nautaz
```

| Script | Covers |
| --- | --- |
| `smoke.py`, `e2e_s1.py` | basic stdin service, isolation, cursor (`e2e_s1` also checks the physical pointer) |
| `e2e_s2.py` | keyboard, navigation, refs, snapshot, waits, `act`, select/hover/drag, scroll, mouse |
| `e2e_s2_cli.py`, `e2e_s2_mcp.py`, `e2e_s2_plan.py`, `e2e_s2_gherkin.py` | daemon/CLI/leases, MCP, plans, Gherkin |
| `e2e_s3_gherkin025.py` | Gherkin spec 025: typed steps EN/ES, late element, form table, DocString, plan, mouse/upload steps, element and step errors, `--dry-run`, `--list-steps`, `suggest`, NDJSON validated with `jsonschema` |
| `e2e_s3_gherkin031.py` | Gherkin spec 031: aliases (`--steps`, `assets/demo_aliases.feature` on `demo_fixture.py`), `@shared-space` Rules, `--step-timeout` (7 s and 32 s elements), `${secret_…}` in plans never printed, `suggest` with roles, `contenteditable` fields |
| `e2e_s2_capture.py`, `e2e_s2_observability.py`, `e2e_s2_metrics.py`, `e2e_s2_crux.py` | captures, resources/console/assets, lab metrics, CrUX (mocked) |
| `e2e_s2_emulation.py`, `e2e_s2_consent.py`, `e2e_s2_touch.py`, `e2e_s2_frames.py` | emulation, consent, touch, cross-origin frames |
| `e2e_s2_dialogs.py`, `e2e_s2_files.py`, `e2e_s2_cancel.py`, `e2e_s2_profiles.py` | dialogs/popups, downloads/uploads, cancellation, profiles |
| `e2e_s2_evidence.py`, `e2e_s2_recording.py` | evidence replay, WebM recording (needs `recording` build, ffprobe) |
| `e2e_s3_report044.py` | portable report: preview/export/`EXPORT_CHANGED`, redaction, CSP, CTRF, ZIP, saved brands, MCP (`--shots DIR`) |
| `e2e_s2_gaps005.py`, `e2e_s2_refs007.py` | networkQuiet, scroll-into-view, truncation marks, stable refs |
| `e2e_s3_linux.py`, `e2e_s3_update.py` | headless/service/quotas (spec 004), signed updates on a bundle |
| `gate_s2_all.py` | the S2 gates (keyboard, parallel spaces, search, DOM changes, SPA/WebSocket, secrets, cancel/lease, crash, CLI vs MCP parity); results in `docs/gates-s2.md` |

Gates: `python3 examples/gate_s2_all.py $PWD/target/debug/nautaz --runs 3 --json gates.json`
(prefix with `NAUTAZ_HEADLESS=1 DISPLAY=:97` to run without a display). Each gate checks effects
from outside Nautaz via fixture reports, and classifies results as PASS, FAIL or GAP.

Token benchmarks (`bench/run.py`, `docs/benchmarks-s2.md`) compare strategies on a fixed corpus;
they back the strategy order in `SKILL.md`.
