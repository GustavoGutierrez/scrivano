import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";
import { ALLOWED_EXTERNAL_URLS, SUPPORT_LINKS } from "../src/lib/site";

// Privacy policy of the "Scrivano for Google Meet" extension, linked from the Chrome Web Store.
const BASE = "https://gustavogutierrez.github.io/scrivano";

const PAGES = [
  {
    locale: "es",
    other: "en",
    switchLabel: "English",
    h1: "Política de privacidad",
    statements: [
      "Ningún dato sale del equipo.",
      /solo se ejecuta en Google Meet \(meet\.google\.com\)/,
      "El código de la reunión (tomado de la dirección) y el título de la reunión que muestra la página.",
      /Los nombres de los participantes que muestra la página, incluido el del propio usuario/,
      /Quién está presentando su pantalla y en qué momento/,
      /solo para confirmar que se envió\. Esto ocurre en memoria: ignora todos los demás mensajes del chat y nunca guarda ni envía su contenido/,
      "Qué participante está hablando y en qué momento.",
      /únicamente a la aplicación Scrivano del mismo ordenador, mediante Chrome Native Messaging/,
      /no realiza ninguna petición de red, no incluye analítica ni rastreo, no carga código remoto y no utiliza cuentas/,
      /Nunca lee ni graba audio, vídeo/,
      /nunca lee el portapapeles/,
      /base de datos local del propio equipo\. Desde Scrivano se pueden consultar y eliminar/,
      /el almacenamiento de sesión del navegador, que se mantiene en memoria y se borra al cerrar el navegador/,
      /solo la posición del panel de Scrivano en la página \(dos números, x e y\)/,
      /no se venden, no se ceden ni se comparten con terceros/,
      "16 de diciembre de 2026",
    ],
  },
  {
    locale: "en",
    other: "es",
    switchLabel: "Español",
    h1: "Privacy Policy",
    statements: [
      "No data leaves your computer.",
      /only runs on Google Meet \(meet\.google\.com\)/,
      "The meeting code (from the address) and the meeting title shown on the page.",
      /The names of the participants shown on the page, including your own name/,
      /Who is presenting their screen, and when/,
      /only to confirm that you sent it\. This happens in memory: it ignores every other chat message and never stores or sends their content/,
      "Which participant is speaking, and when.",
      /only to the Scrivano app on the same computer, through Chrome Native Messaging/,
      /makes no network requests, includes no analytics or tracking, loads no remote code and uses no accounts/,
      /never reads or records audio, video/,
      /never reads the clipboard/,
      /local database on your computer\. You can review and delete them in Scrivano/,
      /the browser's session storage, which is kept in memory and cleared when the browser closes/,
      /only the position of the Scrivano panel on the page \(two numbers, x and y\)/,
      /not sold, transferred or shared with third parties/,
      "December 16, 2026",
    ],
  },
] as const;

for (const { locale, other, switchLabel, h1, statements } of PAGES) {
  const path = `/scrivano/${locale}/extension/privacy/`;

  test.describe(path, () => {
    test("renders the policy in its language with every key statement", async ({ page }) => {
      const errors: string[] = [];
      page.on("pageerror", (e) => errors.push(String(e)));
      await page.goto(path);
      await expect(page.locator("html")).toHaveAttribute("lang", locale);
      await expect(page.getByRole("heading", { level: 1 })).toHaveText(h1);
      const main = page.getByRole("main");
      for (const statement of statements) {
        await expect(main.getByText(statement).first()).toBeVisible();
      }
      await expect(main.locator('time[datetime="2026-12-16"]')).toHaveCount(1);
      await expect(main.locator(`a[href="${SUPPORT_LINKS.issues}"]`)).toBeVisible();
      await expect(page.getByRole("contentinfo")).toHaveCount(1);
      expect(errors).toEqual([]);
    });

    test("declares canonical, hreflang alternates and allows indexing", async ({ page }) => {
      await page.goto(path);
      await expect(page.locator('link[rel="canonical"]')).toHaveAttribute(
        "href",
        `${BASE}/${locale}/extension/privacy/`,
      );
      for (const lang of ["es", "en"]) {
        await expect(page.locator(`link[rel="alternate"][hreflang="${lang}"]`)).toHaveAttribute(
          "href",
          `${BASE}/${lang}/extension/privacy/`,
        );
      }
      const robots = page.locator('meta[name="robots"]');
      await expect(robots).toHaveAttribute("content", /index, follow/);
      await expect(robots).not.toHaveAttribute("content", /noindex/);
      await expect(page).toHaveTitle(/Scrivano/);
    });

    test("language switch goes to the same policy in the other language", async ({ page }) => {
      await page.goto(path);
      await page.getByRole("navigation").first().getByRole("link", { name: switchLabel }).click();
      await expect(page).toHaveURL(new RegExp(`/scrivano/${other}/extension/privacy/$`));
      await expect(page.locator("html")).toHaveAttribute("lang", other);
    });

    test("links resolve and external links are only the allowed URLs", async ({ page, request }) => {
      await page.goto(path);
      const hrefs = await page.locator("a[href]").evaluateAll((as) =>
        as.map((a) => (a as HTMLAnchorElement).getAttribute("href") ?? ""),
      );
      for (const href of hrefs.filter((h) => /^https?:\/\//.test(h))) {
        expect(ALLOWED_EXTERNAL_URLS).toContain(href);
      }
      for (const href of new Set(hrefs.filter((h) => h.startsWith("/")))) {
        const res = await request.get(href);
        expect(res.status(), href).toBe(200);
      }
    });

    test("ships a hash-based CSP that the page never violates", async ({ page }) => {
      await page.addInitScript(() => {
        (window as unknown as { __csp: string[] }).__csp = [];
        document.addEventListener("securitypolicyviolation", (e) =>
          (window as unknown as { __csp: string[] }).__csp.push(`${e.violatedDirective} ${e.blockedURI}`),
        );
      });
      await page.goto(path);
      await expect(page.locator('meta[http-equiv="Content-Security-Policy"]')).toHaveAttribute(
        "content",
        /script-src 'self' 'sha256-/,
      );
      await page.evaluate(() => window.scrollTo(0, document.body.scrollHeight));
      await page.waitForTimeout(300);
      expect(await page.evaluate(() => (window as unknown as { __csp: string[] }).__csp)).toEqual([]);
    });

    for (const scheme of ["light", "dark"] as const) {
      test(`has no axe violations (${scheme})`, async ({ page }) => {
        await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
        await page.goto(path);
        const results = await new AxeBuilder({ page })
          .withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"])
          .analyze();
        expect(results.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target).join(", ")}`)).toEqual([]);
      });
    }
  });
}

test("the landing footer links to the extension privacy policy", async ({ page }) => {
  await page.goto("/scrivano/en/");
  const link = page.getByRole("contentinfo").getByRole("link", { name: "Google Meet extension privacy" });
  await expect(link).toHaveAttribute("href", "/scrivano/en/extension/privacy/");
});

test("the sitemap lists the policy in both languages", async ({ request }) => {
  const sitemap = await (await request.get("/scrivano/sitemap.xml")).text();
  expect(sitemap).toContain(`<loc>${BASE}/es/extension/privacy/</loc>`);
  expect(sitemap).toContain(`<loc>${BASE}/en/extension/privacy/</loc>`);
});
