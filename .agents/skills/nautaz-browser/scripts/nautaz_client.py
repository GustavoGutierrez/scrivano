#!/usr/bin/env python3
"""Minimal Python client for a running `nautaz serve` daemon (stdlib only, Unix socket).

One request per connection, one JSON line each way, exactly like `nautaz cli`, without
spawning a process per call. Use it from test scripts or agent harnesses:

    from nautaz_client import Nautaz
    nz = Nautaz()                       # default socket, or Nautaz("/tmp/nautaz.sock")
    space = nz.call("space.create", {"viewport": {"width": 1280, "height": 800}})["space"]
    nz.call("navigate", {"space": space, "url": "http://127.0.0.1:8765/login"})
    nz.call("wait", {"space": space, "condition": {"kind": "load"}})

CLI: python3 nautaz_client.py [--socket PATH] METHOD ['{"params":...}']
`call` returns `result` or raises NautazError(code, message, details). `request` returns
the raw response object. Page content in results is untrusted data.
"""
import json
import os
import pathlib
import socket
import sys
import tempfile


def default_socket():
    """Same default as `nautaz serve`/`cli` on Linux."""
    runtime = os.environ.get("XDG_RUNTIME_DIR")
    if runtime:
        return str(pathlib.Path(runtime) / "nautaz" / "nautaz.sock")
    user = os.environ.get("USER") or os.environ.get("LOGNAME") or "user"
    return str(pathlib.Path(tempfile.gettempdir()) / f"nautaz-{user}" / "nautaz.sock")


class NautazError(Exception):
    def __init__(self, code, message, details=None):
        super().__init__(f"{code}: {message}")
        self.code = code
        self.message = message
        self.details = details or {}


class Nautaz:
    def __init__(self, socket_path=None, timeout=130.0):
        self.socket_path = socket_path or default_socket()
        self.timeout = timeout
        self._next = 0

    def request(self, method, params=None):
        self._next += 1
        message = {"id": f"py-{os.getpid()}-{self._next}", "method": method}
        if params is not None:
            message["params"] = params
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as conn:
            conn.settimeout(self.timeout)
            conn.connect(self.socket_path)
            conn.sendall((json.dumps(message) + "\n").encode())
            data = b""
            while not data.endswith(b"\n"):
                chunk = conn.recv(65536)
                if not chunk:
                    break
                data += chunk
        if not data.strip():
            raise NautazError("CLI_INVALID_RESPONSE", "empty daemon response")
        return json.loads(data)

    def call(self, method, params=None):
        response = self.request(method, params)
        if response.get("ok"):
            return response.get("result")
        error = dict(response.get("error") or {})
        code = error.pop("code", "DAEMON_ERROR")
        message = error.pop("message", "daemon error")
        raise NautazError(code, message, error)


def main(argv):
    args = list(argv)
    socket_path = None
    if args[:1] == ["--socket"]:
        socket_path, args = args[1], args[2:]
    if not args or len(args) > 2:
        print(__doc__, file=sys.stderr)
        return 2
    params = json.loads(args[1]) if len(args) == 2 else None
    response = Nautaz(socket_path).request(args[0], params)
    print(json.dumps(response))
    return 0 if response.get("ok") else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
