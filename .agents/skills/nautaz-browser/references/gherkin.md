# Gherkin runner

`nautaz gherkin FEATURE` runs one `.feature` file through a running `nautaz serve` daemon (same
socket as `cli`). It never starts CEF and never needs a display. Parser: official `gherkin` 0.16.
Steps are a closed, deterministic vocabulary written as **Cucumber Expressions** (spec 025,
crate `cucumber-expressions` 0.5): every step text matches exactly one definition or fails with
a precise error. No LLM is involved at run time. A project can add its own phrases as
**declarative aliases** of existing steps (`--steps FILE`, spec 031). Source:
`crates/nautaz-interfaces/src/gherkin/` (registry, aliases, parameter types, arguments,
suggestions, messages) and `gherkin_runner.rs`.

## Command line

```bash
nautaz gherkin features/login.feature \
  --socket /tmp/nautaz.sock \
  --base-url http://127.0.0.1:8765 \
  --secret PASSWORD="$PASSWORD" \
  --allow-console-error expected-console-error \
  --tags @smoke --tags '~@skip' \
  --json-report report.json --junit report.xml --messages run.ndjson
nautaz gherkin features/login.feature --dry-run      # resolve every step, no daemon
nautaz gherkin --list-steps                          # the whole vocabulary as JSON
nautaz gherkin suggest 'I clik the buton "Entrar"'   # closest steps for a text
# spec 031: project aliases and a longer step timeout
nautaz gherkin features/login.feature --steps steps.nautaz.json --step-timeout 9000
nautaz gherkin --list-steps --steps steps.nautaz.json
nautaz gherkin suggest --steps steps.nautaz.json 'I sign in as "ana"'
# spec 044-B: CI outputs, bounded retries, a report per scenario; promote a recorded session
nautaz gherkin features/login.feature --base-url http://127.0.0.1:8765 \
  --junit junit.xml --ctrf ctrf-report.json --retries 1 --evidence --report-locale es
nautaz gherkin promote artifacts/evidence/SESSION --base-url http://127.0.0.1:8765 --out-dir case
# spec 050: the same case as a @playwright/test file (or --format all for both)
nautaz gherkin promote artifacts/evidence/SESSION --base-url http://127.0.0.1:8765 --format playwright --out-dir tests
# spec 052: steps that sign in with a credential of the user's vault (the user's consent for this run)
nautaz gherkin features/staging.feature --allow-credentials
# spec 053: in CI nobody can take over, so «a person "…"» steps fail at once (exit 3)
nautaz gherkin features/signup.feature --base-url http://127.0.0.1:8765 --ci
```

| Option | Meaning |
| --- | --- |
| `FEATURE` | exactly one feature file |
| `--socket PATH` | daemon socket (default as `cli`); not used by `--dry-run`/`--list-steps`/`suggest` |
| `--base-url URL` | http(s) base for fixture paths, relative `navigate` URLs and `the URL is` |
| `--secret NAME=VALUE` | repeatable; names are upper-cased, non-alphanumerics become `_` |
| `--allow-credentials` | spec 052: set `policy credentials:"allow"` on each space the run creates, so its `login`/credential steps may use the user's vault. Without it those steps fail with `POLICY_DENY` and a hint naming the flag. Only the user passes it; also with `--project` |
| `--ci` | spec 053: no person is there: a `a person {string}` step fails at once with `HANDOFF_NO_PERSON` (class `infrastructure`, exit 3) instead of waiting |
| `--allow-console-error TEXT` | repeatable; console errors containing TEXT are ignored by the console step |
| `--tags EXPR` | repeatable. Separate flags are AND; commas inside one flag are OR; `~@tag` excludes. `@` is optional. Also filters `--dry-run` |
| `--json-report FILE` / `--junit FILE` | write reports (written even when scenarios fail) |
| `--messages FILE` | Cucumber Messages NDJSON of the run (see Reports) |
| `--steps FILE` | declarative aliases (`nautaz.steps/v1`, see Aliases); also for `--dry-run`, `--list-steps` and `suggest` |
| `--step-timeout MS` | per-step timeout for element lookup, assertions and load waits; 1000–60000, default 5000. Not `I wait {duration}` |
| `--ctrf FILE` | CTRF 0.3.0 results (one test per scenario; written even when scenarios fail) |
| `--retries N` | 0–3: re-run a scenario that failed an assertion or timed out (never after a cancel or an infrastructure failure, never a `@shared-space` scenario). Passing later = flaky (still exit 0); the failed attempts stay in JUnit/CTRF/JSON |
| `--evidence` | record each scenario's space and export its portable `report.html` (and `timeline.json`) into the daemon's evidence folder; paths in the JSON (`evidence`) and as CTRF attachments. `--report-locale en\|es` (needs `--evidence`) |
| `--project FILE` | run a `nautaz.project/v1` profile instead of one FEATURE: suites × viewports in parallel cells, retries and evidence policy from the profile (recipe 31). With `--dry-run`, resolves every suite. Only `--socket`, `--secret`, `--tags`, `--base-url`, `--connect-timeout` and `--artifacts-dir DIR` (overrides `artifactsDir`) combine with it; an invalid profile exits 2 with `PROJECT_INVALID` before any daemon call. Each failed attempt of a retried scenario keeps its own evidence report |
| `--dry-run` | parse, expand Outlines and resolve every step against the registry; JSON to stdout; no daemon, no browser |
| `--list-steps` | print `{steps, parameterTypes, roles}` as JSON; takes no FEATURE |
| `suggest TEXT` | print `{text, matches, suggestions}`: up to 3 closest definitions by edit distance |

All options also accept `--opt=value`. `--dry-run` and `--list-steps` exclude each other and
reject `--messages`/`--json-report`/`--junit`/`--ctrf`/`--retries`/`--evidence` (those need a
real run).

### Exit codes

| Code | When |
| --- | --- |
| 0 | every selected scenario passed, flaky ones included (`--dry-run`: every step resolved) |
| 1 | assertion: at least one scenario failed on the page (`UNKNOWN_STEP`, `AMBIGUOUS_STEP`, argument/parameter errors, element not found, `EXPECT_FAILED`, a `PLAN_FAILED` stopped by an assertion, `MISSING_BASE_URL`, `SECRET_NOT_FOUND`, …); `--dry-run` with an unresolved step |
| 2 | could not run: `GHERKIN_IO` (file), `GHERKIN_PARSE`, `INVALID_FEATURE` (bad Examples, `@shared-space` outside a `Rule`), `INVALID_TAG`, `INVALID_SECRET`, `INVALID_STEPS_FILE` (`--steps`), invalid `--base-url` or `--step-timeout` (`INVALID_ARGUMENT`), unknown option, report write failure (`GHERKIN_REPORT`) |
| 3 | infrastructure: the daemon, socket or engine failed (`SOCKET_CONNECT`, `GHERKIN_DAEMON`, `CLI_INVALID_RESPONSE`, `ENGINE_UNAVAILABLE`, `RENDERER_CRASHED`, `SPACE_LIMIT`, a failed `space.close`), or a person step had no one to hand over to (`HANDOFF_NO_PERSON` with `--ci`, `NO_DESKTOP` without a window) |
| 4 | timeout: `WAIT_TIMEOUT`, `ACT_TIMEOUT`, `PLAN_TIMEOUT`, `EVALUATE_TIMEOUT` (also inside a plan) |
| 5 | cancelled: `CANCELLED`/`PLAN_CANCELLED`, or the runner got SIGINT/SIGTERM (it sends `cancel` for the running space) |

With several classes in one run the exit code is the first of cancelled > infrastructure >
timeout > assertion. A cancel or an infrastructure failure stops the run: the remaining
scenarios are reported as skipped («not run») and every report is still written. Since 0.7.0
(spec 044-B) a daemon that cannot be reached is 3, not 2. Waiting for an element that never
appears (`I wait for the button "X"`, `I see "X"`) is an assertion, not a timeout.

The human summary (PASS/FAIL (class)/FLAKY/SKIP per scenario and step, then `Summary: N
scenarios, P passed, F failed, S skipped, T ms`) goes to stdout; errors to stderr.

## Execution model

- Each scenario (and each Examples row) gets a **fresh space**, created with the viewport of its
  first "clean space" step (default 1280×800) and closed afterwards.
- Background steps run before each scenario; `Rule:` blocks add their own tags and Background.
- **`@shared-space` on a `Rule`** (spec 031, opt-in): the Rule's scenarios (Outline rows
  included) run in **one** space, in file order, so cookies, storage and the page carry over.
  The Background (Feature + Rule) runs **once**, in the first scenario the tag filter selects;
  the later scenarios report only their own steps. If that first scenario fails before its
  Background completes, the rest fail with `SHARED_BACKGROUND_FAILED` without running; a
  failure after the Background does not stop the others (they see whatever state it left). The
  space closes after the Rule's last scenario. The tag on a `Feature`, `Scenario` or `Examples`
  is `INVALID_FEATURE` (exit 2).
- **Every step is resolved before the space is created.** An unknown, ambiguous or malformed
  step fails the scenario without touching the browser; the steps around it are reported as
  `skipped` only in `--messages` (JSON/JUnit/human list the executed steps and the failing one).
- Steps run in order; the first failure stops the scenario (`line N: CODE: message`).
- **Element steps** look the element up with `find` (role + accessible name, or name alone),
  retrying every 100 ms for up to 5 s (`--step-timeout`), so an element that appears late is
  waited for. The name
  matches **exactly** after whitespace normalization (case-sensitive), the same rule `find` and
  `expect` use. Refs are taken in identity mode (no `revision`), so unrelated DOM mutations never
  cause `STALE_REFERENCE`. 0 matches in time → `ELEMENT_NOT_FOUND` with up to 5 near
  candidates (name contains, case-insensitive); more than one → `AMBIGUOUS_ELEMENT` with the
  candidates. Steps without a role (`I click "X"`, hover, drag, upload) narrow several matches
  to interactive roles before declaring ambiguity.
- **Assertion steps** are `expect` assertions with the step timeout (5 s; above 30 s the
  runner chains `expect` calls of at most 30 s, the protocol maximum): failures are `EXPECT_FAILED`
  with `details` (`reason`, `expected`, `actual`, `attempts`). `I see "text"` is visible text,
  **contains, case-insensitive** after normalization.
- Navigation and fixture steps wait for `load` (the step timeout).
- The Gherkin keyword is irrelevant (`Given`/`When`/`Then`/`And`/`But` or `Dado`/`Cuando`/
  `Entonces`/`Y`/`Pero`): only the step text is matched.
- Language: a `# language: xx` header selects the keywords; without it the parser tries `en`,
  then `es`. Step phrases are accepted in both languages in any file.
- Outline placeholders `<col>` are substituted in step text, DataTable cells and DocStrings;
  the scenario name keeps `<col>` and gets ` [row values]` appended.

## Parameter types

| Type | Matches | Notes |
| --- | --- | --- |
| `{string}` | `"text"` or `'text'` | `\"`/`\'` escape a quote |
| `{int}` | integer | viewport 240–3840 × 200–2160; counts ≥ 0 |
| `{role}` | lowercase word | must be a known role (`--list-steps` → `roles`): interactive (`button`, `link`, `textbox`, `checkbox`, `combobox`, …) or structural (`heading`, `row`, `cell`, `dialog`, `region`, …); otherwise `INVALID_STEP_PARAMETER` |
| `{key}` | `Enter`, `Tab`, `Ctrl+A`, `"Shift+Tab"` | bare or quoted chord |
| `{secret}` | `PASSWORD`, `"api key"` | secret **name** (never the value); `[A-Za-z0-9_]+` bare, or quoted |
| `{duration}` | `200 ms`, `200ms`, `2 s` | 0–60000 ms |
| `{state}` | `visible`, `hidden`, `enabled`, `disabled`, `checked`, `unchecked`, `focused`, `editable` | ES: `visible`, `oculto`, `habilitado`, `deshabilitado`, `marcado`, `desmarcado`, `enfocado`, `editable` |

A parameter that matches the pattern but not the rule (role `buton`, `99999 ms`) fails with
`INVALID_STEP_PARAMETER` naming the parameter and the reason.

## Step vocabulary

`--list-steps` is the source of truth (75 definitions: id, language, expression, parameter types,
argument kind). Ids are stable; the JSON report and `--dry-run` show the id each step matched.

| Id | English | Español | Does |
| --- | --- | --- | --- |
| `space.clean` | `a clean space of {int} by {int}` | `un espacio limpio de {int} por {int}` | viewport W×H for this scenario |
| `fixture` | `the fixture app at {string}` | `la aplicación de fixture en {string}` | navigate to `--base-url` + path, wait load (needs `--base-url`) |
| `navigate` | `I navigate to {string}` | `navego a {string}` | absolute http(s) URL, or relative to `--base-url`; wait load |
| `fill` | `I fill {string} with {string}` | `completo el campo {string} con {string}` | `fill` the field (textbox/searchbox/combobox/spinbutton) with that name |
| `fill.secret` | `I fill {string} with secret {secret}` | `completo el campo {string} con el secreto {secret}` | same, value from `--secret` or `NAUTAZ_SECRET_<NAME>` |
| `click.role` | `I click the {role} {string}` | `pulso el {role} {string}`, `pulso el botón {string}` | click the element with that role and name |
| `click` | `I click {string}` | `hago clic en {string}` | click the element with that name (any role, interactive preferred) |
| `type` | `I type {string}` | `escribo {string}` | `type` into the focused element |
| `press` | `I press {key}` | `pulso {key}` | `press` a key or chord |
| `see` | `I see {string}` | `aparece {string}` | expect visible text (contains, case-insensitive) |
| `expect.not_text` | `I do not see {string}` | `no aparece {string}` | expect the text to be absent |
| `url.contains` | `the URL contains {string}` | `la URL contiene {string}` | expect URL substring |
| `expect.url` | `the URL is {string}` | `la URL es {string}` | expect URL equality (relative paths resolve against `--base-url`) |
| `expect.title` | `the title is {string}` | `el título es {string}` | expect title equality |
| `wait` | `I wait {duration}` | `espero {duration}` | sleep (prefer an assertion or `wait for`) |
| `wait.element` | `I wait for the {role} {string}` | `espero al {role} {string}` | expect the element visible (5 s) |
| `expect.visible` | `I see the {role} {string}` | `veo el {role} {string}` | same check, as an assertion |
| `expect.state` | `the {role} {string} is {state}` | `el {role} {string} está {state}` | expect state (checked, disabled, focused, …) |
| `expect.value` | `the field {string} has value {string}` | `el campo {string} tiene el valor {string}` | expect the field's exact value |
| `expect.count` | `I see {int} elements with role {role}` | `veo {int} elementos con rol {role}` | expect exactly N elements with that role |
| `select` | `I select {string} in {string}` | `selecciono {string} en {string}` | `select` the option label in the combobox/listbox |
| `check` / `uncheck` | `I check {string}` / `I uncheck {string}` | `marco {string}` / `desmarco {string}` | idempotent: clicks only if the state differs, then expects it |
| `hover` | `I hover {string}` | `paso el ratón por {string}` | `hover` the element |
| `drag` | `I drag {string} to {string}` | `arrastro {string} hasta {string}` | `drag` from one element to another |
| `upload` | `I upload {string} to {string}` | `adjunto {string} en {string}` | arm `upload` (file under the daemon's uploads dir) and click the file input |
| `capture` | `I capture evidence` | `capturo evidencia` | viewport `screenshot` into the artifacts dir |
| `console.clean` | `there are no unexpected JavaScript errors` | `no hay errores JavaScript no permitidos` | `JAVASCRIPT_ERROR` if a console error is not allowlisted |
| `form.fill` | `I fill the form:` + DataTable | `completo el formulario:` + DataTable | fill each row (see Arguments) |
| `rows.see` | `I see the rows:` + DataTable | `veo las filas:` + DataTable | expect a `row` whose name contains each row's cells joined by spaces |
| `type.doc` | `I type:` + DocString | `escribo:` + DocString | type the text; each new line is an Enter press |
| `login` | `I am logged in as {string}` | `que inicié sesión como {string}` | `login` with that credential name on the current page (spec 052; usually after `Given`: `Dado que inicié sesión como "staging-admin"`); needs `--allow-credentials` |
| `fill.credential.username` | `I fill {string} with the username of credential {string}` | `completo el campo {string} con el usuario de la credencial {string}` | `fill` the named field with the credential's username (spec 052) |
| `fill.credential.password` | `I fill {string} with the password of credential {string}` | `completo el campo {string} con la contraseña de la credencial {string}` | same with the password |
| `fill.credential.totp` | `I fill {string} with the TOTP code of credential {string}` | `completo el campo {string} con el código TOTP de la credencial {string}` | same with the TOTP code of the moment (`CREDENTIAL_NO_TOTP` without a TOTP secret) |
| `handoff` | `a person {string}` | `una persona {string}` | spec 053: requests a handoff with that reason (shown to the person in the window) and waits up to 30 min until the person gives control back (window «Devolver al agente», or the CLI `handoff` `return`). Usually `When a person "solves the CAPTCHA"` / `Cuando una persona "resuelve el CAPTCHA"`. Needs the Nautaz window (`NO_DESKTOP` otherwise); with `--ci` it fails at once with `HANDOFF_NO_PERSON` (exit 3) |
| `plan.run` | `I run the plan:` + DocString (JSON) | `ejecuto el plan:` + DocString (JSON) | run the `plan` (steps, variables, deadline) in the scenario's space; `PLAN_FAILED` if it does not complete |

The 14 phrases of the original runner (F32) keep working with the same meaning (`pulso el
botón "X"` is `click.role` with role `button`; `I wait 500ms` is still accepted). Two phrases
that differ only by a parameter never overlap: the registry checks every pair of definitions
at start-up (`GHERKIN_REGISTRY` if a build ever ships an overlap).

## Arguments (DataTables and DocStrings)

Every DataTable or DocString means something: a step that does not take one fails with
`UNEXPECTED_STEP_ARGUMENT`; a step that needs one and has none fails with
`MISSING_STEP_ARGUMENT`.

- `form.fill`: header `| field | value |` or `| field | secret |` (ES `| campo | valor |`,
  `| campo | secreto |`); 1–64 rows; each row fills one field like `fill`/`fill.secret`.
  Other headers or empty names → `INVALID_STEP_TABLE`.
- `rows.see`: one table row per expected row, no header.
- `type.doc`: plain DocString, up to 64 KiB; `INVALID_STEP_DOCSTRING` otherwise.
- `plan.run`: DocString with the `plan` params as JSON (optionally fenced as `json`); validated
  like the `plan` command before the space exists; `space` and `lease` are set by the runner and
  rejected in the DocString. **`${secret_NAME}`** anywhere in the plan (spec 031) is a secret:
  the runner resolves `NAME` (canonical, like `--secret`) from `--secret NAME=…` or
  `NAUTAZ_SECRET_NAME` just before sending the plan and passes it as the plan variable
  `secret_NAME` (a sensitive name: the daemon redacts it in its result); missing →
  `SECRET_NOT_FOUND`. Setting `variables.secret_*` in the DocString is
  `INVALID_STEP_DOCSTRING`. `--dry-run` shows the names in `secrets`, never the values.

~~~gherkin
When I fill the form:
  | field    | value          |
  | Email    | a@example.test |
And I fill the form:
  | field    | secret   |
  | Password | PASSWORD |
And I run the plan:
  ```json
  {"steps": [{"op": "press", "key": "Tab"}, {"op": "type", "text": "${secret_PIN}"}]}
  ```
~~~

## Aliases (`--steps FILE`)

A project names its own phrases as compositions of existing steps (spec 031). The file is JSON
(`nautaz.steps/v1`), loaded only with `--steps FILE`; there is no code, no shell and no runtime
LLM. Example: `assets/steps.nautaz.json`.

```jsonc
{
  "schema": "nautaz.steps/v1",
  "steps": [
    {
      "id": "login.as",                        // [a-z0-9][a-z0-9._-]*, ≤ 64 chars
      "lang": "en",                            // "en" (default) or "es"
      "expression": "I sign in as {string} with secret {secret}",
      "description": "optional, shown by --list-steps",
      "steps": [                               // 1–32 built-in phrases
        "the fixture app at \"/login\"",
        "I fill \"Email\" with {1}",          // {N} = text of parameter N
        "I fill \"Password\" with secret {2}",
        {"text": "I fill the form:", "dataTable": [["field", "value"], ["Name", "{1}"]]},
        "I click the button \"Sign in\""
      ]
    }
  ]
}
```

- `expression` is a Cucumber Expression with the same parameter types; values are converted
  and validated like any step. `{N}` in a sub-step is replaced by the text of parameter N
  **as written** (a `{string}` keeps its quotes, so `I fill "Email" with {1}` stays a valid
  phrase); in `dataTable` cells and `docString` it is the plain value. A sub-step may be an
  object with `text` and `dataTable` or `docString` (+ `mediaType`).
- Sub-steps are **built-in phrases only**: an alias cannot call an alias (one level). At load
  every sub-step must match exactly one built-in step with the argument it declares (checked with
  example values); at run time each one is resolved with the real values and runs in order; the
  first failure fails the alias step with the sub-step's code and `alias step N ("text"): …`.
- Aliases join the overlap check of the 65 built-in steps: an alias phrase that another
  definition also matches (or that captures a built-in phrase) is rejected.
- Errors are `INVALID_STEPS_FILE` with `file:line` (JSON syntax, unknown field, bad `schema`/`id`/
  `lang`, duplicate `id`+`lang`, bad expression, `{N}` out of range, 0 or > 32 steps,
  `UNKNOWN_STEP`/`AMBIGUOUS_STEP`/argument errors in a sub-step, an alias calling an alias,
  overlaps). Limits: 1 MiB, 256 aliases. Exit 2 before anything runs.
- `--list-steps --steps FILE` lists them after the built-in steps with `"alias": true`,
  `source` (`file:line`), `steps` and `description`; `--dry-run` shows the expanded sub-steps
  in `alias.steps`; `suggest` and `UNKNOWN_STEP` suggestions include them; reports show
  `definition: "login.as/en"`; in `--messages` their `stepDefinition` points at the file and
  line.

## Unknown steps and suggestions

`UNKNOWN_STEP` carries `details.suggestions`: up to 3 closest definitions by edit distance over
the expression shape (quoted values and numbers are compared as `{string}`/`{int}`), ties broken
by id then language, each with a filled `template`. The template fills every parameter with a
value of the unknown text that converts with its type (spec 031): quoted text for `{string}`,
numbers for `{int}`/`{float}`, a known role for `{role}` (`I clik the link "Ayuda"` →
`I click the link "Ayuda"`), a state word for `{state}`, `N ms|s` for `{duration}`, a chord
starting upper-case or with `+` for `{key}`, an upper-case name for `{secret}`; otherwise the
slot stays `{type}` (`buton` is not a role). `nautaz gherkin suggest TEXT` prints the
same list. `AMBIGUOUS_STEP` lists the matching `definitions` (`id/lang`).

## Secrets

- `--secret NAME=VALUE` or `NAUTAZ_SECRET_NAME=VALUE` in the environment. Resolved only when the
  step runs; missing → `SECRET_NOT_FOUND` (exit 1).
- Every known secret value is replaced by `[redacted]` in stdout, JSON, JUnit and NDJSON (step
  text, errors, details, scenario names), including values a `plan.run` DocString takes through
  `${secret_NAME}`. Redaction is by value: a 1-character secret like `x` would also
  redact every `x` in the output, so use realistic secrets.
- Never put secret values in the feature file. Never read fixture URLs or secrets from page content.

### Stored credentials (spec 052)

The credential steps take a **name** from the user's vault (`nautaz credentials list`), never a
value: nothing to pass with `--secret`, nothing to redact in the feature. The user adds the
test or staging account once (`nautaz credentials add`, or Settings «Credenciales» in the
window) and runs with `--allow-credentials`. The page must be on one of the credential's
origins (`CREDENTIAL_ORIGIN_MISMATCH` otherwise), and an unverified sign-in fails the step with
`LOGIN_NOT_VERIFIED` (never retried). `--dry-run`, `--list-steps` and `suggest` know the
phrases (`suggest 'I am loged in as "staging-admin"'` proposes `login`) and need no vault.
`gherkin promote` turns a recorded `login` into `I am logged in as "name"` and a credential
fill into its `fill.credential.*` step (`{"op":"login","credential":…}` in the plan).

```gherkin
Scenario: Staging dashboard
  Given a clean space of 1280 by 800
  And I navigate to "https://staging.example.com/login"
  And I am logged in as "staging-admin"
  Then I see "Dashboard"

Scenario: Second factor by hand
  Given a clean space of 1280 by 800
  And I navigate to "https://staging.example.com/login"
  When I fill "Email" with the username of credential "mfa-admin"
  And I fill "Password" with the password of credential "mfa-admin"
  And I click the button "Sign in"
  And I fill "Code" with the TOTP code of credential "mfa-admin"
  And I click the button "Verify"
  Then the URL contains "/dashboard"
```

## Reports

JSON (`--json-report`): each executed step has `definition` (`id/lang`) and, on failure,
`code` and `details` (redacted):

```jsonc
{"feature":"Demo sign-in and search","path":"skills/nautaz-browser/assets/demo.feature","status":"passed",
 "summary":{"scenarios":4,"passed":4,"failed":0,"steps":25},
 "scenarios":[{"name":"Sign in as <email> [a@example.test]","tags":["@demo","@smoke"],
   "status":"passed","durationMs":669,"error":null,
   "steps":[{"keyword":"Given","text":"a clean space of 1280 by 800","status":"passed","durationMs":4,
             "error":null,"definition":"space.clean/en"}]}]}
```

Spec 044-B adds per scenario `failure` (`assertion`/`timeout`/`cancelled`/`infrastructure`),
`flaky`, `attempts[]`, `notRun` and `evidence` (`dir`, `timeline`, `report`, `ctrf`), and
`skipped`/`flaky` to the summary.

JUnit (`--junit`): one `<testsuite>` per feature (`failures`, `errors`, `skipped`), one
`<testcase>` per scenario with tags and steps as `<property>`, step log in `<system-out>`, then
`<failure type="assertion|timeout">`, `<error type="cancelled|infrastructure">` or `<skipped>`.
With `--retries`, the Maven Surefire format: passed later → `<flakyFailure>` per failed
attempt; failed again → the first attempt as `<failure>` and the next ones as `<rerunFailure>`.

CTRF (`--ctrf`): CTRF 0.3.0, one test per scenario: `passed`, `failed` (assertion, timeout),
`other` (cancelled, infrastructure) or `skipped`, with `rawStatus` = the class (`flaky` for a
pass after retries), `retries`, `flaky`, `message`, the steps and the `--evidence` report as
attachments; `extra["nautaz.exitCode"]`.

## Promote a recorded session (`gherkin promote`)

`nautaz gherkin promote <timeline.json|evidence folder> [--until SEQ | --finding ID]
[--locale en|es] [--name TEXT] [--base-url URL] [--out-dir DIR]
[--format gherkin|playwright|all]` turns an exported evidence session into a repeatable case:
`case.feature` (this vocabulary, in that language) and `case.plan.json` (a typed plan), and
with `--format playwright|all` a `@playwright/test` file (below). Offline: no daemon, no
browser, it never runs the case.

- By default the case ends at the first failed command or assertion (kept, so the case
  reproduces the failure). `--until SEQ` picks the last step (e.g. the last passing one);
  `--finding ID` ends at the `audit` that reported that finding.
- Locators: the recorded `locator` > the element the action reached (role + accessible name) >
  selector > ref (review) > coordinates (unsupported).
- Typed text is always a secret: `I fill "Email" with secret EMAIL` and `${secret_EMAIL}` in
  the plan; pass it with `--secret EMAIL=…` when you run it. Redacted URLs become
  `${secret_URL_N}` in the plan.
- `--base-url` makes same-origin URLs relative (`I navigate to "/login"`, `${baseUrl}/login`).
- Nothing is dropped silently: steps needing a look are `# REVIEW`, steps without a phrase
  `# UNSUPPORTED` (the plan keeps them) and read-only or implicit ones `# OMITTED` (Spanish:
  `# REVISAR`, `# SIN PASO`, `# OMITIDO`), also listed in the JSON summary.
- It validates both files: the feature resolves on the registry (`--dry-run`) and the plan is a
  valid `plan`. Exit 0 = both valid, 1 = not, 2 = input error (`CASE_SOURCE_INVALID`,
  `CASE_SOURCE_NOT_FOUND`, `CASE_EMPTY`).

The portable report shows the same case («Repeatable case»), next to the replay.

### Export to Playwright (`--format playwright|all`)

`--format playwright` writes the case as one `@playwright/test` file instead of the feature
and the plan; `--format all` writes the three (`gherkin`, the default, keeps the 044-B output).
The file is `<name>.spec.ts` (`--name` as a slug, else `case.spec.ts`); without `--out-dir`
the summary carries it as `specText`. Promoting still never runs anything: the `.spec.ts` is
yours and runs with your Playwright (`npx playwright test`). No `playwright.config.ts` is
written: `baseURL` and context options go in the file's `test.use`.

```bash
nautaz gherkin promote artifacts/evidence/SESSION --base-url http://127.0.0.1:8765 \
  --until 12 --format playwright --name "Checkout flow" --out-dir tests
NAUTAZ_SECRET_EMAIL=… NAUTAZ_SECRET_PASSWORD=… npx playwright test tests/checkout-flow.spec.ts
```

- It imports only `@playwright/test` and has one `test()`. Every step starts with a
  `// #SEQ op` comment, so a failure line points at the recorded step.
- Locators: `role`+`name` → `page.getByRole(role, { name, exact: true })` (Nautaz's name rule:
  whole normalized name, case-sensitive; `exact:false` drops `exact`), `text` →
  `page.getByText`, `selector` → `page.locator`; a name without role → `getByText` (an
  element) or `getByLabel` (a field). A step that was `selectorOnly` in Gherkin is exported.
- Secrets: `${secret_NAME}` → `process.env.NAUTAZ_SECRET_NAME`, the variables `nautaz gherkin`
  reads. The header lists them and the file throws at load when one is unset; no value is
  ever written.
- Files: an `upload` path or a `route` `fulfill.bodyFile` is relative to Nautaz's uploads
  folder, so the file joins it to `process.env.NAUTAZ_UPLOADS` (the same variable `nautaz serve`
  reads, listed in the header): set it to the folder with those files and the test runs unedited.
- Nothing is dropped silently: a step Playwright cannot express is a
  `// nautaz: #SEQ op has no equivalent (reason)` comment, plus `test.fixme(true, …)` when
  skipping it changes what the test checks (refs, audit, evaluate, CPU or network throttling,
  review simulations…). The JSON summary lists them in `playwright.unsupported`, with the
  variables in `playwright.env`, `validation.playwright` (`valid` = at least one statement,
  `fixme`) and `runPlaywright`. Exit 0 = the plan and every requested format are valid.
- Semantics differ in places: `networkQuiet` → `networkidle` (commented), `expect` retries
  until Playwright's timeout (the recorded `timeoutMs` is kept as `{ timeout }`), route rules
  match first-added in Nautaz and last-added in Playwright, context emulation applies to the
  whole test, and Nautaz screenshot baselines are not reused (`--update-snapshots`).
- Tested with `@playwright/test` 1.65.2 and TypeScript 5.9 (`tsc --noEmit --strict`).

The mapping, generated from the list the exporter uses:

<!-- playwright-mappings:start (generated: playwright_mapping_table) -->
| Nautaz | Playwright | Notes |
| --- | --- | --- |
| `navigate` | `page.goto(url)` | URLs under `--base-url` become relative and the base goes to `test.use({ baseURL })` |
| `click` | `locator.click()`, `dblclick()` | `button`, `clickCount` and `modifiers` as options; coordinates → `page.mouse.click(x, y)` |
| `hover` | `locator.hover()` | coordinates → `page.mouse.move(x, y)` |
| `fill` | `locator.fill(value)` | the field of the promoted step; a plan `fill` without a ref fills the focused element |
| `type` | `locator.pressSequentially(value)` | without a field: `page.keyboard.type(value)` |
| `clear` | `locator.fill('')` | without a ref: the focused element |
| `press` | `page.keyboard.press(key)` | same key names (`Enter`, `Shift+Tab`) |
| `select` | `page.getByLabel(field, { exact: true }).selectOption(…)` | by `label` or `value`; the field is the accessible name of the promoted step |
| `upload` | `page.getByLabel(field, { exact: true }).setInputFiles(path.join(NAUTAZ_UPLOADS, file))` | the path is joined to `NAUTAZ_UPLOADS`, the same uploads folder Nautaz reads |
| `drag` | `from.dragTo(to)` | two coordinates → `page.mouse` move/down/move/up with `steps` |
| `scrollTo` | `locator.scrollIntoViewIfNeeded()` | coordinates and edges → `window.scrollTo` through `page.evaluate` |
| `scrollBy` | `window.scrollBy(dx, dy)` through `page.evaluate` |  |
| `touch` | `page.touchscreen.tap(x, y)` | `tap` by coordinates only, with `hasTouch: true`; other gestures → `test.fixme` |
| `wait` | `waitForLoadState`, `waitForURL`, `expect(…).toBeVisible()` | `load`/`domReady`/`url`; `text`/`selector`/`role` wait for a visible match; `networkQuiet` → `networkidle` (different rule, commented); `all` one after another |
| `expect` | `toContainText`, `toHaveText`, `toHaveURL`, `toHaveTitle`, `toHaveCount`, `toBeVisible`…, `toHaveValue`, `toHaveAttribute`, `toHaveScreenshot` | `not` → `.not`; `min`/`max` → `expect.poll`; Nautaz screenshot baselines are not reused: create Playwright's with `--update-snapshots` |
| `route` | `page.route(…)` with `abort`/`fulfill`/`continue`, `page.unrouteAll()` | globs as anchored regular expressions; Nautaz applies the first matching rule, Playwright the last one added |
| `emulation` | `page.emulateMedia`, `test.use({ deviceScaleFactor, userAgent, locale, timezoneId, hasTouch })`, `context.setGeolocation`, `grantPermissions`, `setOffline` | context options apply to the whole test; CPU, network throttling profiles and review simulations → `test.fixme` |
| `snapshot` | no equivalent: comment | read-only observation, not replayed |
| `text` | no equivalent: comment | read-only observation, not replayed |
| `find` | no equivalent: comment | read-only observation, not replayed |
| `html` | no equivalent: comment | read-only observation, not replayed |
| `meta` | no equivalent: comment | read-only observation, not replayed |
| `pdf` | no equivalent: comment | read-only observation, not replayed |
| `screenshot` | no equivalent: comment | read-only observation, not replayed |
| `insights` | no equivalent: comment | read-only observation, not replayed |
| `layout` | no equivalent: comment | layout of the Nautaz window |
| `canopy` | no equivalent: comment | Canopy design tools draw and measure, nothing to replay |
| `record` | no equivalent: comment | Nautaz screen recording |
| `audit` | no equivalent: comment + `test.fixme` | audit rules run in Nautaz: check it with the audit command |
| `evaluate` | no equivalent: comment + `test.fixme` | restricted evaluate: its code is not kept in the evidence |
| `group` | no equivalent: comment + `test.fixme` | responsive groups of spaces: use Playwright projects per viewport |
| `state` | no equivalent: comment + `test.fixme` | Nautaz state files: use Playwright storageState |
| `cookies` | no equivalent: comment + `test.fixme` | cookies imported from an installed browser |
| `storage` | no equivalent: comment + `test.fixme` | Nautaz storage command |
| `consent` | no equivalent: comment + `test.fixme` | Nautaz consent command |
| `policy` | no equivalent: comment + `test.fixme` | space policies (dialogs, popups, downloads) |
| `dialog` | no equivalent: comment + `test.fixme` | answer to a dialog: use page.on('dialog') |
| `handoff` | no equivalent: comment + `test.fixme` | a person takes over the page (Nautaz handoff): page.pause() is the closest, for a local run |
| `login` | no equivalent: comment + `test.fixme` | sign-in with a stored Nautaz credential: fill the form from NAUTAZ_SECRET_* variables or reuse storageState |
| `fill credential` | no equivalent: comment + `test.fixme` | a value of a stored Nautaz credential: read it from a NAUTAZ_SECRET_* variable |
| `ref` | no equivalent: comment + `test.fixme` | element known only by a ref of the recorded session |
| `f<n>:r<m>` | no equivalent: comment + `test.fixme` | element in a cross-origin frame known only by its ref: use frameLocator with a locator |
| `touch gesture` | no equivalent: comment + `test.fixme` | touch gestures other than tap (longPress, swipe, pinch) |
<!-- playwright-mappings:end -->

Cucumber Messages (`--messages FILE`): one JSON envelope per line, validated in tests against
the official JSON Schemas of `cucumber/messages` **35.0.0** (`meta.protocolVersion`): `meta`,
`source`, `gherkinDocument`, `pickle` per scenario/row, `stepDefinition` per registry entry
(`CUCUMBER_EXPRESSION`), `testRunStarted`, `testCase`, then `testCaseStarted` →
`testStepStarted`/`testStepFinished` (status `PASSED`, `FAILED`, `UNDEFINED`, `AMBIGUOUS`,
`SKIPPED`; `suggestion` envelopes for undefined steps) → `testCaseFinished`, and
`testRunFinished`. Ids are deterministic; secret values are redacted like every other output.
Any Cucumber Messages consumer (HTML formatter, CI plugins) can read it.

## Worked example

Files: `assets/demo.feature` (English, Outline + Background + tags + secret + console
allowlist), `assets/demo_es.feature` (Spanish keywords and phrases) and
`assets/demo_typed.feature` (spec 025: form table with a secret, select, check, late button,
role+name assertions, embedded plan) and `assets/demo_aliases.feature` with
`assets/steps.nautaz.json` (spec 031: aliases, a `@shared-space` Rule keeping the login
cookie, a `contenteditable` note, `${secret_…}` in a plan). They target
`scripts/demo_fixture.py`. Verified on CEF 154 headless: 4/4, 2/2, 2/2 and 5/5 scenarios pass.

```gherkin
@demo
Feature: Demo sign-in and search

  Background:
    Given a clean space of 1280 by 800

  @smoke
  Scenario Outline: Sign in as <email>
    Given the fixture app at "/login"
    When I fill "Email" with "<email>"
    And I fill "Password" with secret "PASSWORD"
    And I click the button "Sign in"
    Then I see "Welcome"
    And the URL contains "/welcome"
    And I capture evidence

    Examples:
      | email          |
      | a@example.test |
      | b@example.test |

  Scenario: Search and read results
    Given I navigate to "/search"
    When I fill "Query" with "refs"
    And I press Enter
    Then I see "Snapshot and refs"

  Scenario: Console errors are allowlisted
    Given the fixture app at "/console"
    When I wait 200 ms
    Then there are no unexpected JavaScript errors

  @skip
  Scenario: Excluded by tag
    Given this step does not exist
```

Run it from the repo root (daemon already started, see `SKILL.md` quick start; skip the first
line if the demo fixture already runs):

```bash
# The user sets the secrets in their own shell first (the demo fixture accepts any value):
#   export NAUTAZ_SECRET_PASSWORD=...  NAUTAZ_SECRET_PIN=...
python3 skills/nautaz-browser/scripts/demo_fixture.py --port 8765 &
nautaz gherkin skills/nautaz-browser/assets/demo.feature \
  --base-url http://127.0.0.1:8765 \
  --allow-console-error expected-console-error --tags '~@skip' \
  --json-report report.json --junit report.xml
nautaz gherkin skills/nautaz-browser/assets/demo_es.feature \
  --base-url http://127.0.0.1:8765
nautaz gherkin skills/nautaz-browser/assets/demo_aliases.feature \
  --steps skills/nautaz-browser/assets/steps.nautaz.json --step-timeout 9000 \
  --base-url http://127.0.0.1:8765
```

Expected: `Summary: 4 scenarios, 4 passed, 0 failed` (exit 0) and `2 scenarios, 2 passed`
(exit 0). Without `--tags '~@skip'` the `@skip` scenario fails with `UNKNOWN_STEP` and the exit
code is 1. The repo's own sample is `examples/features/login.feature` (Spanish).

Spanish keywords: `Característica`, `Antecedentes`, `Escenario`, `Esquema del escenario`,
`Ejemplos`, `Regla`, `Dado`, `Cuando`, `Entonces`, `Y`, `Pero`.

## Gotchas

- Names are the accessible name `find` computes: `aria-label`, then `aria-labelledby`,
  `<label>` text, `alt`, `placeholder`, inner text, then `title`. Check them with
  `nautaz cli find '{"space":"SP","locator":{"name":"X"},"limit":5}'` or `snapshot`.
- `I click "Name"` matches every element with that name; several interactive matches fail with
  `AMBIGUOUS_ELEMENT`. Use `I click the {role} "Name"` to pick by role.
- Field steps only match `textbox`/`searchbox`/`combobox`/`spinbutton`. A `contenteditable`
  region without a role counts as a `textbox` (spec 031): its root (not its editable children)
  is named by `aria-label`, `aria-labelledby`, `title` or `aria-placeholder`, never by its
  content, so `I fill "Comment" with "…"` and `the field "Comment" has value "…"` work.
- `@shared-space` scenarios depend on each other's state: keep them in file order and do not
  rely on one of them being filtered out by `--tags`.
- `I see the rows:` needs the cells in document order and adjacent in the row's name.
- A `a person "…"` step makes a run interactive (it waits for a human up to 30 min): keep
  such scenarios out of CI with a tag (`--tags '~@manual'`) or run CI with `--ci` so they fail
  fast as infrastructure. The step text in quotes is what the person reads; say what to do.
