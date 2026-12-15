// Post-build: adds a Content-Security-Policy <meta> to every exported HTML page.
// GitHub Pages cannot send headers, so the policy travels in the document. Next's static
// export inlines scripts (theme script, speculation rules, RSC payload chunks), so each
// page allows exactly its own inline scripts by SHA-256 hash; no 'unsafe-inline' for
// scripts. `frame-ancestors`, `report-uri` and `sandbox` are not honoured in a <meta>
// policy, so they are intentionally absent.
// Runs automatically after `npm run build` (npm `postbuild`).
import { createHash } from "node:crypto";
import { readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const out = path.join(path.resolve(path.dirname(fileURLToPath(import.meta.url)), ".."), "out");
const MARKER = 'http-equiv="Content-Security-Policy"';

function* htmlFiles(dir) {
  for (const name of readdirSync(dir)) {
    const file = path.join(dir, name);
    if (statSync(file).isDirectory()) yield* htmlFiles(file);
    else if (name.endsWith(".html")) yield file;
  }
}

/** Every inline (no `src`) <script> body, exactly as the browser hashes it. */
function inlineScripts(html) {
  const bodies = [];
  for (const match of html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/gi)) {
    if (/\bsrc\s*=/i.test(match[1])) continue;
    if (match[2].length > 0) bodies.push(match[2]);
  }
  return bodies;
}

function policy(hashes) {
  return [
    "default-src 'self'",
    `script-src 'self' ${hashes.join(" ")}`.trim(),
    "style-src 'self'",
    "img-src 'self' data:",
    "font-src 'self'",
    "connect-src 'self'",
    "manifest-src 'self'",
    "object-src 'none'",
    "base-uri 'self'",
    "form-action 'self'",
  ].join("; ");
}

let pages = 0;
for (const file of htmlFiles(out)) {
  let html = readFileSync(file, "utf8");
  if (html.includes(MARKER)) continue; // already processed
  const hashes = [
    ...new Set(
      inlineScripts(html).map(
        (body) => `'sha256-${createHash("sha256").update(body, "utf8").digest("base64")}'`,
      ),
    ),
  ];
  const meta = `<meta ${MARKER} content="${policy(hashes)}"/>`;
  // Right after the charset declaration (or <head>), so it precedes every script.
  const charset = html.match(/<meta charSet="utf-8"\s*\/?>/i);
  if (charset?.index !== undefined) {
    const at = charset.index + charset[0].length;
    html = html.slice(0, at) + meta + html.slice(at);
  } else {
    html = html.replace(/<head>/i, `<head>${meta}`);
  }
  writeFileSync(file, html);
  pages += 1;
}
console.log(`csp: policy added to ${pages} page(s)`);
