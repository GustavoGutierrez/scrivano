// Generates optimized, responsive copies of the real app screenshots and the logo.
// Sources live in the repository root (../screenshots, ../assets); outputs go to
// public/img (gitignored). Existing outputs are kept, so re-runs are fast.
import { copyFile, mkdir, readdir, stat } from "node:fs/promises";
import { existsSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import sharp from "sharp";

const here = path.dirname(fileURLToPath(import.meta.url));
const site = path.resolve(here, "..");
const repo = path.resolve(site, "..");
const out = path.join(site, "public", "img");
const WIDTHS = [640, 960, 1440];

async function fresh(target, source) {
  if (!existsSync(target)) return false;
  const [t, s] = await Promise.all([stat(target), stat(source)]);
  return t.mtimeMs >= s.mtimeMs;
}

async function shots() {
  let made = 0;
  for (const locale of ["es", "en"]) {
    for (const theme of ["light", "dark"]) {
      const dir = path.join(repo, "screenshots", locale, theme);
      const dest = path.join(out, "shots", locale, theme);
      await mkdir(dest, { recursive: true });
      for (const file of (await readdir(dir)).filter((f) => f.endsWith(".png"))) {
        const src = path.join(dir, file);
        const name = file.replace(/\.png$/, "");
        const jobs = [];
        for (const w of WIDTHS) {
          const avif = path.join(dest, `${name}-${w}.avif`);
          const webp = path.join(dest, `${name}-${w}.webp`);
          if (!(await fresh(avif, src)))
            jobs.push(sharp(src).resize({ width: w }).avif({ quality: 60, effort: 4 }).toFile(avif));
          if (!(await fresh(webp, src)))
            jobs.push(sharp(src).resize({ width: w }).webp({ quality: 80 }).toFile(webp));
        }
        const png = path.join(dest, `${name}.png`);
        if (!(await fresh(png, src)))
          jobs.push(
            sharp(src)
              .resize({ width: 1440 })
              .png({ palette: true, quality: 90, compressionLevel: 9 })
              .toFile(png),
          );
        made += jobs.length;
        await Promise.all(jobs);
      }
    }
  }
  return made;
}

async function icons() {
  const dest = path.join(out, "icons");
  await mkdir(dest, { recursive: true });
  const favicons = path.join(repo, "assets", "favicons");
  for (const f of ["favicon.ico", "favicon-32x32.png", "favicon-180x180.png", "favicon-192x192.png", "favicon-512x512.png"]) {
    await copyFile(path.join(favicons, f), path.join(dest, f));
  }
  // The logo is drawn at small sizes in the page; a 128 px raster keeps it light.
  const logo = path.join(repo, "assets", "Scrivano.svg");
  await copyFile(logo, path.join(dest, "logo.svg"));
  for (const size of [64, 128]) {
    await sharp(logo, { density: 300 }).resize(size, size).webp({ quality: 90 }).toFile(path.join(dest, `logo-${size}.webp`));
    await sharp(logo, { density: 300 }).resize(size, size).png().toFile(path.join(dest, `logo-${size}.png`));
  }
}

const t0 = Date.now();
const made = await shots();
await icons();
console.log(`images: ${made} screenshot files generated, icons copied (${Date.now() - t0} ms)`);
