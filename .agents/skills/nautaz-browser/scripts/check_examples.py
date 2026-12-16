#!/usr/bin/env python3
"""Validate every request example in the skill docs against the real protocol parser.

Checked sources (SKILL.md and references/*.md):
  - ```json fences: each line (or the whole block) is a request {"method","params"} or an
    MCP JSON-RPC message {"jsonrpc":"2.0",...}. Objects with neither key (for example client
    config files) only have to be valid JSON. Use ```jsonc for result shapes (not checked).
  - `nautaz cli METHOD 'JSON'` lines in any fence.

Protocol requests go through a protocol-only binary (default build, no CEF): it parses and
validates exactly like the daemon, then answers ENGINE_UNAVAILABLE for space commands (and
CRUX_NO_API_KEY / CRUX_INTERNAL_URL for crux without a key). MCP `tools/call` examples go
through the real `nautaz mcp` mapping, using a stub socket that forwards each mapped command to
the same protocol-only binary, so tool arguments are validated end to end.

Usage:
  cargo build --locked && cp target/debug/nautaz /tmp/nautaz-proto   # before a CEF build
  python3 skills/nautaz-browser/scripts/check_examples.py --bin /tmp/nautaz-proto
Exit 0 when every example passes. A CEF build is refused (it would start a browser).
"""
import argparse
import json
import pathlib
import re
import socketserver
import subprocess
import sys
import tempfile
import threading

SKILL = pathlib.Path(__file__).resolve().parent.parent
FENCE = re.compile(r"^[ \t]*```(\w*)[ \t]*\n(.*?)^[ \t]*```", re.M | re.S)
CLI = re.compile(r"nautaz cli ([a-z][\w.]*)(?: '(\{.*?\})')?")
# Codes that prove the request parsed and validated; everything else is a doc bug.
ACCEPTED_CODES = {"CRUX_NO_API_KEY", "CRUX_INTERNAL_URL"}


def accepted(response):
    if response.get("ok"):
        return True
    error = response.get("error") or {}
    if error.get("code") in ACCEPTED_CODES:
        return True
    return error.get("code") == "COMMAND_ERROR" and error.get("message", "").startswith("ENGINE_UNAVAILABLE")


class Proto:
    """A persistent protocol-only process: one JSON line in, one out."""

    def __init__(self, binary):
        self.proc = subprocess.Popen([binary], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     text=True, env={"PATH": "/usr/bin:/bin"})
        self.lock = threading.Lock()

    def ask(self, line):
        with self.lock:
            self.proc.stdin.write(line.strip() + "\n")
            self.proc.stdin.flush()
            return json.loads(self.proc.stdout.readline())

    def close(self):
        self.proc.stdin.close()
        self.proc.wait(timeout=5)


def extract(path):
    text = path.read_text()
    # `nautaz cli` lines anywhere (fences or inline code). Shell splicing of a space id
    # ('{"space":"'"$SP"'"}') reads as the placeholder SP.
    shell = text.replace("'\"$SP\"'", "SP").replace("'$SP'", "SP")
    for cli in CLI.finditer(shell):
        line_no = shell[: cli.start()].count("\n") + 1
        request = {"method": cli.group(1)}
        if cli.group(2):
            try:
                request["params"] = json.loads(cli.group(2))
            except json.JSONDecodeError as error:
                yield path, line_no, "invalid-json", {"error": str(error), "line": cli.group(0)}
                continue
        yield path, line_no, "cli", request
    for match in FENCE.finditer(text):
        lang, body = match.group(1), match.group(2)
        line_no = text[: match.start()].count("\n") + 1
        if lang != "json":
            continue
        try:
            objects = [json.loads(body)]
        except json.JSONDecodeError:
            objects = []
            for offset, line in enumerate(body.splitlines()):
                if line.strip():
                    try:
                        objects.append(json.loads(line))
                    except json.JSONDecodeError as error:
                        yield path, line_no + 1 + offset, "invalid-json", {"error": str(error), "line": line}
        for obj in objects:
            if "jsonrpc" in obj:
                yield path, line_no, "mcp", obj
            elif "method" in obj:
                yield path, line_no, "request", obj
            else:
                yield path, line_no, "other", obj


def start_stub(proto, socket_path):
    class Handler(socketserver.StreamRequestHandler):
        def handle(self):
            line = self.rfile.readline().decode()
            self.wfile.write((json.dumps(proto.ask(line)) + "\n").encode())

    server = socketserver.ThreadingUnixStreamServer(socket_path, Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


class Mcp:
    def __init__(self, binary, socket_path):
        self.proc = subprocess.Popen([binary, "mcp", "--socket", socket_path], stdin=subprocess.PIPE,
                                     stdout=subprocess.PIPE, text=True)
        self.next = 1000

    def ask(self, message):
        message = dict(message)
        notification = "id" not in message
        if not notification:
            self.next += 1
            message["id"] = self.next
        self.proc.stdin.write(json.dumps(message) + "\n")
        self.proc.stdin.flush()
        return None if notification else json.loads(self.proc.stdout.readline())

    def close(self):
        self.proc.stdin.close()
        self.proc.wait(timeout=5)


def check_mcp(mcp, obj):
    response = mcp.ask(obj)
    if response is None:
        return True, "notification"
    if "error" in response:
        return False, json.dumps(response["error"])
    if obj.get("method") != "tools/call":
        return True, "ok"
    result = response["result"]
    if not result.get("isError"):
        return True, "ok"
    error = json.loads(result["content"][0]["text"]).get("error", {})
    return accepted({"ok": False, "error": error}), json.dumps(error)


def main():
    parser = argparse.ArgumentParser(description="Validate the skill's JSON examples.")
    parser.add_argument("--bin", required=True, help="protocol-only nautaz binary (default build)")
    parser.add_argument("--verbose", action="store_true")
    args = parser.parse_args()

    proto = Proto(args.bin)
    caps = proto.ask('{"id":"caps","method":"capabilities"}')
    if caps.get("result", {}).get("engine") != "none":
        print("refusing: --bin must be a protocol-only build (capabilities.engine == none)")
        return 2
    tmp = tempfile.mkdtemp(prefix="nz-check-")
    socket_path = str(pathlib.Path(tmp) / "stub.sock")
    server = start_stub(proto, socket_path)
    mcp = Mcp(args.bin, socket_path)

    files = [p for p in [SKILL / "SKILL.md"] if p.exists()] + [*sorted((SKILL / "references").glob("*.md"))]
    counts, failures = {}, []
    for path in files:
        for source, line, kind, obj in extract(path):
            counts[kind] = counts.get(kind, 0) + 1
            where = f"{source.relative_to(SKILL)}:{line}"
            if kind == "invalid-json":
                failures.append((where, obj["line"], obj["error"]))
                continue
            if kind == "other":
                continue
            if kind == "mcp":
                ok, detail = check_mcp(mcp, obj)
            else:
                request = {"id": "check", **obj}
                response = proto.ask(json.dumps(request))
                ok, detail = accepted(response), json.dumps(response.get("error") or "ok")
            if args.verbose or not ok:
                print(f"{'PASS' if ok else 'FAIL'} {where} {kind} {json.dumps(obj)[:160]}\n     -> {detail[:300]}")
            if not ok:
                failures.append((where, json.dumps(obj)[:200], detail))
    mcp.close()
    server.shutdown()
    proto.close()
    checked = sum(v for k, v in counts.items() if k in ("request", "cli", "mcp"))
    print(f"checked {checked} examples ({counts}); failures: {len(failures)}")
    for where, what, detail in failures:
        print(f"  {where}: {what}\n    {detail}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
