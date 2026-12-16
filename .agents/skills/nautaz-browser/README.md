# nautaz-browser skill

Agent skill for driving Nautaz Browser (Rust host, Chromium via CEF 154) through the daemon
CLI, MCP stdio, stdin JSON lines and the Gherkin runner. `SKILL.md` is the entry point; detail
lives in `references/`, helpers in `scripts/`, demo features in `assets/`.

This directory is the canonical copy. `.agents/skills/nautaz-browser` in the repo is a relative
symlink to it.

## Install

From [skills.sh](https://skills.sh/gustavogutierrez/nautaz/nautaz-browser) (Claude Code, Codex, Cursor, Gemini CLI and more):

```bash
npx skills add GustavoGutierrez/nautaz --skill nautaz-browser
```

Manually, from a checkout of the repository:

Claude Code (personal, all projects):

```bash
mkdir -p ~/.claude/skills
ln -s "$PWD/skills/nautaz-browser" ~/.claude/skills/nautaz-browser     # or: cp -r
```

Claude Code (one project): link or copy it to `<project>/.claude/skills/nautaz-browser`.
Restart the session so the skill is discovered; it activates from the `description` triggers.
Pair it with the MCP server if you want tools instead of shell calls (`references/mcp.md`).

Other agents (Codex, Gemini, Cursor, custom harnesses): point them at `SKILL.md` (for example
from the project's `AGENTS.md`: "For browser work read `skills/nautaz-browser/SKILL.md`"), or
paste `SKILL.md` into the system prompt and keep `references/` readable on disk.

## Requirements

- Linux x86_64, a CEF build (`cargo build --locked --features cef-engine`) or the Linux bundle
  (`docs/release-linux.md`). No display needed (`--headless`).
- Python 3.10+ (stdlib only) for the scripts.

## Keep it accurate

Every request example in the docs is validated against the protocol parser:

```bash
cargo build --locked && cp target/debug/nautaz /tmp/nautaz-proto   # protocol-only build
python3 skills/nautaz-browser/scripts/check_examples.py --bin /tmp/nautaz-proto
```

Use ```` ```json ```` fences only for requests that must validate and ```` ```jsonc ```` for result
shapes. When the protocol changes (`crates/nautaz-protocol/src/command.rs`), update
`references/commands.md` and rerun the check.
