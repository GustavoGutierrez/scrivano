import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";
import { ALLOWED_EXTERNAL_URLS, LEGAL_CONTROLLER, LEGAL_PATHS, SUPPORT_LINKS } from "../src/lib/site";

// The site's legal pages (Colombian law: Ley 1581 de 2012, Decreto 1377 de 2013).
const BASE = "https://gustavogutierrez.github.io/scrivano";

type Statement = string | RegExp;
interface PageCase {
  path: string;
  h1: Record<"es" | "en", string>;
  statements: Record<"es" | "en", Statement[]>;
  /** ISO date in the page's <time datetime>; defaults to 2026-12-15. */
  date?: string;
}

const PAGES: PageCase[] = [
  {
    path: LEGAL_PATHS.privacy,
    date: "2026-12-16",
    h1: { es: "Política de privacidad", en: "Privacy Policy" },
    statements: {
      es: [
        "Scrivano funciona en tu equipo.",
        /el responsable no recibe datos personales: no hay cuentas de usuario, formularios, analítica, telemetría/,
        /se descarga por HTTPS desde Hugging Face \(huggingface\.co\) y se comprueba con SHA-256/,
        /antes de cada envío, Scrivano te muestra el proveedor, el modelo y el texto exacto/,
        /La aplicación no envía telemetría ni comprueba actualizaciones por su cuenta/,
        /No usa cookies, analítica, publicidad ni recursos de terceros/,
      ],
      en: [
        "Scrivano runs on your computer.",
        /the controller receives no personal data: there are no user accounts, forms, analytics, telemetry/,
        /downloaded over HTTPS from Hugging Face \(huggingface\.co\) and verified with SHA-256/,
        /before every request, Scrivano shows you the provider, the model and the exact text/,
        /The app sends no telemetry and does not check for updates on its own/,
        /It uses no cookies, analytics, advertising or third-party resources/,
      ],
    },
  },
  {
    path: LEGAL_PATHS.dataProcessing,
    h1: { es: "Política de tratamiento de datos personales", en: "Personal Data Processing Policy" },
    statements: {
      es: [
        /Ley Estatutaria 1581 de 2012 y del Decreto 1377 de 2013, compilado en el Decreto Único Reglamentario 1074 de 2015/,
        /El Responsable no tiene acceso a ellos, no los recibe y no los trata/,
        /El Responsable no trata datos sensibles/,
        /Presentar ante la Superintendencia de Industria y Comercio quejas/,
        /Acceder en forma gratuita a sus datos personales/,
        /diez \(10\) días hábiles .* cinco \(5\) días hábiles/,
        /quince \(15\) días hábiles .* ocho \(8\) días hábiles/,
        /Las incidencias son públicas: no publiques en ellas datos personales/,
        /entra en vigor el 15 de diciembre de 2026/,
      ],
      en: [
        /Statutory Law 1581 of 2012 and Decree 1377 of 2013, compiled in Single Regulatory Decree 1074 of 2015/,
        /The controller cannot access them, does not receive them and does not process them/,
        /The controller does not process sensitive data/,
        /File complaints with the Superintendence of Industry and Commerce/,
        /Access their personal data being processed free of charge/,
        /ten \(10\) business days .* five \(5\) business days/,
        /fifteen \(15\) business days .* eight \(8\) business days/,
        /Issues are public: do not post personal data/,
        /takes effect on December 15, 2026/,
      ],
    },
  },
  {
    path: LEGAL_PATHS.cookies,
    date: "2026-12-16",
    h1: { es: "Política de cookies", en: "Cookie Policy" },
    statements: {
      es: [
        "Este sitio no usa cookies.",
        /El sitio de Scrivano no crea cookies/,
        /el tema que elegiste con el botón de tema/,
        /el idioma que elegiste con el selector de idioma/,
        /GitHub Pages/,
      ],
      en: [
        "This website uses no cookies.",
        /The Scrivano website sets no cookies/,
        /the theme you picked with the theme button/,
        /the language you picked with the language switch/,
        /GitHub Pages/,
      ],
    },
  },
  {
    path: LEGAL_PATHS.terms,
    date: "2026-12-16",
    h1: { es: "Términos de uso", en: "Terms of Use" },
    statements: {
      es: [
        /se distribuye bajo la licencia MIT/,
        /el software se proporciona «tal cual», sin garantía de ningún tipo/,
        /Grabar conversaciones sin el conocimiento o el consentimiento de los participantes puede ser ilegal/,
        /Estos términos se rigen por las leyes de la República de Colombia/,
        /jueces competentes de Bogotá D\. C\., Colombia/,
      ],
      en: [
        /distributed under the MIT license/,
        /the software is provided “as is”, without warranty of any kind/,
        /Recording conversations without the participants' knowledge or consent may be unlawful/,
        /governed by the laws of the Republic of Colombia/,
        /competent courts of Bogotá D\.C\., Colombia/,
      ],
    },
  },
];

for (const { path: pagePath, h1, statements, date = "2026-12-15" } of PAGES) {
  for (const locale of ["es", "en"] as const) {
    const other = locale === "es" ? "en" : "es";
    const path = `/scrivano/${locale}${pagePath}`;

    test.describe(path, () => {
      test("renders in its language with the key statements and the controller", async ({ page }) => {
        const errors: string[] = [];
        page.on("pageerror", (e) => errors.push(String(e)));
        await page.goto(path);
        await expect(page.locator("html")).toHaveAttribute("lang", locale);
        await expect(page.getByRole("heading", { level: 1 })).toHaveText(h1[locale]);
        const main = page.getByRole("main");
        for (const statement of statements[locale]) {
          await expect(main.getByText(statement).first()).toBeVisible();
        }
        await expect(main.locator(`time[datetime="${date}"]`)).toHaveCount(1);
        const contact = main.locator("#contact");
        await expect(contact.getByText(`${LEGAL_CONTROLLER.name} (`)).toBeVisible();
        await expect(contact.getByText(LEGAL_CONTROLLER.city)).toBeVisible();
        await expect(contact.locator(`a[href="${LEGAL_CONTROLLER.issues}"]`)).toBeVisible();
        await expect(contact.locator(`a[href="${LEGAL_CONTROLLER.linkedin}"]`)).toBeVisible();
        // No e-mail address and no identification number on the pages.
        await expect(main.locator('a[href^="mailto:"]')).toHaveCount(0);
        await expect(main).not.toContainText(/@\w+\.\w+|c[ée]dula|C\.C\./i);
        await expect(page.getByRole("contentinfo")).toHaveCount(1);
        expect(errors).toEqual([]);
      });

      test("declares canonical, hreflang alternates and allows indexing", async ({ page }) => {
        await page.goto(path);
        await expect(page.locator('link[rel="canonical"]')).toHaveAttribute("href", `${BASE}/${locale}${pagePath}`);
        for (const lang of ["es", "en"]) {
          await expect(page.locator(`link[rel="alternate"][hreflang="${lang}"]`)).toHaveAttribute(
            "href",
            `${BASE}/${lang}${pagePath}`,
          );
        }
        await expect(page.locator('link[rel="alternate"][hreflang="x-default"]')).toHaveAttribute(
          "href",
          `${BASE}/es${pagePath}`,
        );
        await expect(page.locator('meta[name="robots"]')).toHaveAttribute("content", /index, follow/);
        await expect(page).toHaveTitle(/Scrivano/);
      });

      test("language switch goes to the same page in the other language", async ({ page }) => {
        await page.goto(path);
        await page.getByRole("navigation").first().getByRole("link", { name: locale === "es" ? "English" : "Español" }).click();
        await expect(page).toHaveURL(new RegExp(`/scrivano/${other}${pagePath}$`));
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
}

test("the data processing policy names both request channels and the SIC", async ({ page }) => {
  await page.goto(`/scrivano/es${LEGAL_PATHS.dataProcessing}`);
  const attention = page.locator("#attention");
  await expect(attention.locator(`a[href="${SUPPORT_LINKS.linkedin}"]`)).toBeVisible();
  await expect(attention.locator(`a[href="${SUPPORT_LINKS.issues}"]`)).toBeVisible();
  await expect(page.locator(`#claims a[href="${SUPPORT_LINKS.sic}"]`)).toBeVisible();
  await expect(page.locator("#controller dl")).toContainText(LEGAL_CONTROLLER.name);
});

test("the cookie policy documents exactly the keys the site stores", async ({ page }) => {
  // Use the site like a visitor (theme toggle and language switch), then compare storage.
  await page.goto("/scrivano/es/");
  const nav = page.getByRole("navigation").first();
  await nav.getByRole("button", { name: /tema oscuro|tema claro/i }).click();
  const menu = page.getByRole("button", { name: "Abrir menú" });
  if (await menu.isVisible()) await menu.click();
  await nav.getByRole("link", { name: "English" }).locator("visible=true").click();
  await expect(page).toHaveURL(/\/scrivano\/en\/$/);
  const keys = await page.evaluate(() => Object.keys(localStorage).sort());
  expect(keys).toEqual(["locale", "theme"]);
  expect(await page.context().cookies()).toEqual([]);

  await page.goto(`/scrivano/en${LEGAL_PATHS.cookies}`);
  const documented = await page.locator("#storage li code").allTextContents();
  expect(documented.sort()).toEqual(keys);
});

for (const locale of ["es", "en"] as const) {
  test(`the footer links to every legal page (${locale})`, async ({ page }) => {
    await page.goto(`/scrivano/${locale}/`);
    const legal = page.getByRole("contentinfo").getByRole("navigation", {
      name: locale === "es" ? "Información legal" : "Legal information",
    });
    const hrefs = await legal.locator("a").evaluateAll((as) => as.map((a) => a.getAttribute("href")));
    expect(hrefs).toEqual([
      `/scrivano/${locale}/privacy/`,
      `/scrivano/${locale}/data-processing/`,
      `/scrivano/${locale}/cookies/`,
      `/scrivano/${locale}/terms/`,
      `/scrivano/${locale}/extension/privacy/`,
    ]);
  });
}

test("the sitemap lists every legal page in both languages", async ({ request }) => {
  const sitemap = await (await request.get("/scrivano/sitemap.xml")).text();
  for (const path of Object.values(LEGAL_PATHS)) {
    for (const locale of ["es", "en"]) {
      expect(sitemap).toContain(`<loc>${BASE}/${locale}${path}</loc>`);
    }
  }
});
