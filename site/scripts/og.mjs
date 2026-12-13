// Renders the 1200×630 Open Graph images (public/og/og-{es,en}.png) from the brand banner
// layout: logo, the localized headline and a real screenshot. Run with `npm run og`
// after `npm run images`; the outputs are committed. Uses Playwright's Chromium (or the
// system Chrome with OG_CHANNEL=chrome).
import { mkdir, readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";

const site = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const repo = path.resolve(site, "..");
const out = path.join(site, "public", "og");
await mkdir(out, { recursive: true });

const b64 = async (file) => (await readFile(file)).toString("base64");
const manrope = await b64(path.join(site, "src/fonts/manrope-latin-wght-normal.woff2"));
const inter = await b64(path.join(site, "src/fonts/inter-latin-wght-normal.woff2"));
const logo = await b64(path.join(repo, "assets/Scrivano.svg"));

const copy = {
  es: { a: "Tú conversa.", b: "Scrivano toma nota.", lead: "Graba, transcribe y escribe las notas de tus reuniones. Todo en tu equipo Linux." },
  en: { a: "You talk.", b: "Scrivano takes notes.", lead: "Records, transcribes and writes your meeting notes. All on your Linux computer." },
};

const browser = await chromium.launch(process.env.OG_CHANNEL ? { channel: process.env.OG_CHANNEL } : {});
const page = await browser.newPage({ viewport: { width: 1200, height: 630 }, deviceScaleFactor: 1 });
for (const locale of ["es", "en"]) {
  const shot = await b64(path.join(repo, `screenshots/${locale}/light/01-library-summary.png`));
  const t = copy[locale];
  await page.setContent(`<!doctype html><html lang="${locale}"><head><style>
    @font-face{font-family:Manrope;src:url(data:font/woff2;base64,${manrope}) format("woff2");font-weight:200 800}
    @font-face{font-family:Inter;src:url(data:font/woff2;base64,${inter}) format("woff2");font-weight:100 900}
    *{margin:0;box-sizing:border-box}
    body{width:1200px;height:630px;overflow:hidden;background:#193238;color:#fafcfa;font-family:Inter,sans-serif;position:relative}
    .glow{position:absolute;inset:0;background:radial-gradient(60% 70% at 10% 0%,rgba(155,223,89,.18),transparent 70%),radial-gradient(50% 60% at 100% 100%,rgba(69,227,160,.16),transparent 70%)}
    .text{position:absolute;left:64px;top:64px;width:560px}
    .brand{display:flex;align-items:center;gap:16px;font-family:Manrope;font-weight:700;font-size:40px}
    .brand img{width:72px;height:72px;background:#fff;border-radius:50%}
    h1{font-family:Manrope;font-weight:800;font-size:68px;line-height:1.02;letter-spacing:-.02em;margin-top:64px}
    h1 span{display:block;color:#9bdf59}
    p{margin-top:28px;font-size:26px;line-height:1.35;color:#d6e6dd}
    .shot{position:absolute;left:660px;top:96px;width:760px;border-radius:18px;border:2px solid #2c4a45;box-shadow:0 30px 60px rgba(0,0,0,.45)}
    .bars{position:absolute;left:64px;bottom:56px;display:flex;gap:7px;align-items:center}
    .bars i{display:block;width:7px;border-radius:4px;background:#15854a}
  </style></head><body><div class="glow"></div>
    <img class="shot" src="data:image/png;base64,${shot}" alt="">
    <div class="text"><div class="brand"><img src="data:image/svg+xml;base64,${logo}" alt="">Scrivano</div>
      <h1>${t.a}<span>${t.b}</span></h1><p>${t.lead}</p></div>
    <div class="bars">${[18, 34, 52, 26, 44, 60, 30, 48, 22, 40, 56, 28, 46, 20, 36, 54, 24, 42]
      .map((h) => `<i style="height:${h}px"></i>`)
      .join("")}</div>
  </body></html>`);
  await page.evaluate(() => document.fonts.ready);
  await page.screenshot({ path: path.join(out, `og-${locale}.png`), type: "png" });
  console.log(`og-${locale}.png`);
}
await browser.close();
