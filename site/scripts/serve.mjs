// Prepares serve-root/scrivano (a copy of out/) so `serve` mounts the export under
// /scrivano exactly like GitHub Pages. `serve` skips dot folders, hence the plain name.
// Usage: npm run serve   (prepare + serve on http://localhost:4173/scrivano/)
import { cpSync, existsSync, mkdirSync, rmSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const site = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const root = path.join(site, "serve-root");

if (!existsSync(path.join(site, "out"))) {
  console.error("No out/ folder: run `npm run build` first.");
  process.exit(1);
}
rmSync(root, { recursive: true, force: true });
mkdirSync(root);
cpSync(path.join(site, "out"), path.join(root, "scrivano"), { recursive: true });
console.log("serve-root/scrivano ready");
