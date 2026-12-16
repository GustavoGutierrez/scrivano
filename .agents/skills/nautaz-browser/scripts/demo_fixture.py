#!/usr/bin/env python3
"""Local demo pages for the nautaz-browser skill recipes (stdlib only, 127.0.0.1).

Usage: python3 demo_fixture.py [--port 8765]
Pages: /login /search /wizard /frames /dialogs /files /touch /long /console
Never expose this server beyond localhost; it exists only to try the recipes.
"""
import argparse
import http.server
import json
import urllib.parse

STYLE = "<style>body{font:16px sans-serif;margin:20px}label{display:block;margin:8px 0}</style>"

PAGES = {
    "/": "<title>Nautaz demo</title><h1>Nautaz demo</h1>"
    + "".join(f'<p><a href="{p}">{p}</a></p>' for p in
              ["/login", "/search", "/wizard", "/frames", "/dialogs", "/files", "/touch", "/long", "/console",
               "/session", "/notes", "/secret-form"]),
    "/login": """<title>Login</title><h1>Sign in</h1>
<label>Email <input aria-label="Email" type="email" autocomplete="off"></label>
<label>Password <input aria-label="Password" type="password"></label>
<button id="go" type="button">Sign in</button><p id="msg"></p>
<script>
document.getElementById('go').onclick = () => {
  const email = document.querySelector('[aria-label=Email]').value;
  const pass = document.querySelector('[aria-label=Password]').value;
  if (!email || !pass) { document.getElementById('msg').textContent = 'Missing credentials'; return; }
  document.cookie = 'session=' + encodeURIComponent(email) + '; path=/';
  history.pushState({}, '', '/welcome');
  document.body.innerHTML = '<h1>Welcome</h1><p>Signed in as ' + email.replace(/[<>&]/g, '') + '</p>';
};
</script>""",
    "/session": """<title>Session</title><h1>Session</h1><p id="s"></p>
<script>
const m = document.cookie.match(/(?:^|; )session=([^;]*)/);
document.getElementById('s').textContent = 'session=' + (m ? decodeURIComponent(m[1]) : 'none');
</script>""",
    "/notes": """<title>Notes</title><h1>Notes</h1>
<style>[contenteditable]{border:1px solid #888;min-height:2em;padding:4px}</style>
<div contenteditable aria-label="Comment" id="c"></div>
<div contenteditable="true" title="Bio" id="b"><p>Old bio</p></div>
<p id="echo">Echo: </p><p id="bio"></p>
<script>
document.getElementById('c').oninput = (e) => {
  document.getElementById('echo').textContent = 'Echo: ' + e.target.innerText.trim();
};
document.getElementById('b').oninput = (e) => {
  document.getElementById('bio').textContent = 'Bio: ' + e.target.innerText.trim();
};
</script>""",
    "/secret-form": """<title>Secret form</title><h1>Secret form</h1>
<label>Password <input aria-label="Password" type="password"></label>
<label>PIN <input aria-label="PIN" type="password"></label>
<button id="send" type="button">Send</button><p id="out"></p>
<script>
document.getElementById('send').onclick = () => {
  const n = (name) => document.querySelector(`[aria-label="${name}"]`).value.length;
  document.getElementById('out').textContent =
    `Received password (${n('Password')} chars) and PIN (${n('PIN')} chars)`;
};
</script>""",
    "/search": """<title>Search</title><h1>Search</h1>
<input aria-label="Query" type="search"><button id="s" type="button">Search</button>
<ol id="results"></ol>
<script>
const run = async () => {
  const q = document.querySelector('[aria-label=Query]').value;
  const r = await fetch('/api/search?q=' + encodeURIComponent(q));
  const items = await r.json();
  document.getElementById('results').innerHTML =
    items.map(i => '<li><a href="' + i.url + '">' + i.title + '</a></li>').join('');
};
document.getElementById('s').onclick = run;
document.querySelector('[aria-label=Query]').addEventListener('keydown', e => { if (e.key === 'Enter') run(); });
</script>""",
    "/wizard": """<title>Wizard</title><h1>Wizard</h1>
<div id="step1"><label>Full name <input aria-label="Full name"></label>
<label>Country <select aria-label="Country"><option value="">Choose</option>
<option value="es">Spain</option><option value="mx">Mexico</option></select></label>
<button id="next" type="button">Next</button></div>
<div id="step2" hidden><label><input type="checkbox" aria-label="Accept terms"> Accept terms</label>
<button id="submit" type="button">Submit</button></div><p id="done"></p>
<script>
next.onclick = () => { step1.hidden = true; step2.hidden = false; };
submit.onclick = () => {
  const ok = document.querySelector('[aria-label="Accept terms"]').checked;
  const c = document.querySelector('[aria-label=Country]').value;
  done.textContent = ok ? ('Done: ' + c) : 'Terms required';
};
</script>""",
    "/frames": """<title>Frames</title><h1>Frames</h1>
<iframe id="inner" src="/frame-child" width="400" height="120"></iframe>
<x-card></x-card><p id="out"></p>
<script>
customElements.define('x-card', class extends HTMLElement {
  constructor() { super(); const r = this.attachShadow({mode: 'open'});
    r.innerHTML = '<button type="button">Shadow button</button>';
    r.querySelector('button').onclick = () => { out.textContent = 'shadow clicked'; }; }
});
</script>""",
    "/frame-child": """<title>Child</title><button type="button"
onclick="parent.document.getElementById('out').textContent='frame clicked'">Frame button</button>""",
    "/dialogs": """<title>Dialogs</title><h1>Dialogs</h1>
<button id="c" type="button" onclick="r.textContent = confirm('Delete item?') ? 'confirmed' : 'cancelled'">Delete</button>
<button id="p" type="button" onclick="r.textContent = 'name=' + prompt('Your name?', 'anon')">Ask name</button>
<a href="/login" target="_blank">Open login in popup</a><p id="r"></p>""",
    "/files": """<title>Files</title><h1>Files</h1>
<a href="/download/report.txt">Download report</a>
<label>Attachment <input aria-label="Attachment" type="file"></label><p id="picked"></p>
<script>
document.querySelector('[aria-label=Attachment]').onchange = e =>
  { picked.textContent = 'picked ' + [...e.target.files].map(f => f.name).join(','); };
</script>""",
    "/touch": """<title>Touch</title><h1>Touch</h1>
<div id="pad" style="width:300px;height:200px;background:#ddd">pad</div><p id="log"></p>
<script>
for (const t of ['touchstart', 'touchend', 'contextmenu', 'click'])
  pad.addEventListener(t, e => { log.textContent += t + ' '; });
</script>""",
    "/long": """<title>Long</title><h1>Top</h1><div style="height:4000px"></div>
<button type="button" onclick="this.textContent='Bottom clicked'">Bottom button</button>""",
    "/console": """<title>Console</title><h1>Console</h1>
<script>console.log('hello from page'); console.error('expected-console-error');</script>""",
}

RESULTS = [
    {"title": "Nautaz Browser overview", "url": "/"},
    {"title": "Snapshot and refs", "url": "/wizard"},
    {"title": "Gherkin runner", "url": "/login"},
    {"title": "Frames and shadow DOM", "url": "/frames"},
]


class Handler(http.server.BaseHTTPRequestHandler):
    def _send(self, status, body, ctype="text/html; charset=utf-8", extra=None):
        data = body.encode()
        self.send_response(status)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(data)))
        for key, value in (extra or {}).items():
            self.send_header(key, value)
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        url = urllib.parse.urlsplit(self.path)
        if url.path == "/api/search":
            q = urllib.parse.parse_qs(url.query).get("q", [""])[0].lower()
            hits = [r for r in RESULTS if q in r["title"].lower()] or RESULTS[:3]
            return self._send(200, json.dumps(hits[:3]), "application/json")
        if url.path == "/download/report.txt":
            return self._send(200, "nautaz demo report\n", "text/plain",
                              {"Content-Disposition": 'attachment; filename="report.txt"'})
        page = PAGES.get("/login" if url.path == "/welcome" else url.path)
        if page is None:
            return self._send(404, "<title>404</title>not found")
        return self._send(200, '<!doctype html><meta charset="utf-8">' + STYLE + page)

    def log_message(self, *_):
        pass


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--port", type=int, default=8765)
    args = parser.parse_args()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", args.port), Handler)
    print(f"demo fixture on http://127.0.0.1:{args.port}/", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
