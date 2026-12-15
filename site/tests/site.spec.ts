import { expect, test } from "@playwright/test";
import { ALLOWED_EXTERNAL_URLS, LINKS, VERSION } from "../src/lib/site";

const LOCALES = [
  { locale: "es", h1: /Tú conversa\.\s*Scrivano toma nota\./, other: "en", switchLabel: "English" },
  { locale: "en", h1: /You talk\.\s*Scrivano takes notes\./, other: "es", switchLabel: "Español" },
] as const;

for (const { locale, h1, other, switchLabel } of LOCALES) {
  test.describe(`/${locale}/`, () => {
    test("renders the landing page in its language", async ({ page }) => {
      const errors: string[] = [];
      page.on("pageerror", (e) => errors.push(String(e)));
      await page.goto(`/scrivano/${locale}/`);
      await expect(page.locator("html")).toHaveAttribute("lang", locale);
      await expect(page.getByRole("heading", { level: 1 })).toHaveText(h1);
      for (const id of ["demo", "features", "how", "productivity", "privacy", "gallery", "download", "extension", "faq"]) {
        await expect(page.locator(`section#${id}`)).toHaveCount(1);
      }
      await expect(page.getByRole("main")).toHaveCount(1);
      await expect(page.getByRole("contentinfo")).toHaveCount(1);
      expect(errors).toEqual([]);
    });

    test("shows the current version next to both download buttons", async ({ page }) => {
      await page.goto(`/scrivano/${locale}/`);
      const label = locale === "es" ? `Versión ${VERSION}` : `Version ${VERSION}`;
      for (const id of ["top", "download"]) {
        const line = page.locator(`#${id}`).getByText(label, { exact: true });
        await expect(line).toBeVisible();
        const notes = page.locator(`#${id} a[href="${LINKS.releaseNotes}"]`);
        await expect(notes).toBeVisible();
      }
    });

    test("declares hreflang alternates, canonical and social metadata", async ({ page }) => {
      await page.goto(`/scrivano/${locale}/`);
      const base = "https://gustavogutierrez.github.io/scrivano";
      await expect(page.locator('link[rel="alternate"][hreflang="es"]')).toHaveAttribute("href", `${base}/es/`);
      await expect(page.locator('link[rel="alternate"][hreflang="en"]')).toHaveAttribute("href", `${base}/en/`);
      await expect(page.locator('link[rel="alternate"][hreflang="x-default"]')).toHaveAttribute("href", `${base}/`);
      await expect(page.locator('link[rel="canonical"]')).toHaveAttribute("href", `${base}/${locale}/`);
      await expect(page.locator('meta[property="og:image"]')).toHaveAttribute("content", `${base}/og/og-${locale}.png`);
      await expect(page.locator('meta[name="twitter:card"]')).toHaveAttribute("content", "summary_large_image");
    });

    test("language switcher goes to the other locale and remembers it", async ({ page }) => {
      await page.goto(`/scrivano/${locale}/`);
      const menu = page.getByRole("button", { name: /^(Abrir menú|Open menu)$/ });
      if (await menu.isVisible()) await menu.click();
      await page.getByRole("navigation").first().getByRole("link", { name: switchLabel }).locator("visible=true").click();
      await expect(page).toHaveURL(new RegExp(`/scrivano/${other}/$`));
      await expect(page.locator("html")).toHaveAttribute("lang", other);
      expect(await page.evaluate(() => localStorage.getItem("locale"))).toBe(other);
    });

    test("every image has an alt attribute and real screenshots load", async ({ page }) => {
      await page.goto(`/scrivano/${locale}/`);
      const missing = await page.locator("img:not([alt])").count();
      expect(missing).toBe(0);
      const hero = page.locator("#top picture img");
      await expect(hero).toHaveJSProperty("complete", true);
      expect(await hero.evaluate((img: HTMLImageElement) => img.naturalWidth)).toBeGreaterThan(0);
    });

    test("internal links resolve and external links are only the allowed URLs", async ({ page, request }) => {
      await page.goto(`/scrivano/${locale}/`);
      const hrefs = await page.locator("a[href]").evaluateAll((as) =>
        as.map((a) => (a as HTMLAnchorElement).getAttribute("href") ?? ""),
      );
      const ids = new Set(await page.locator("[id]").evaluateAll((els) => els.map((e) => e.id)));
      const external = hrefs.filter((h) => /^https?:\/\//.test(h));
      for (const href of external) expect(ALLOWED_EXTERNAL_URLS).toContain(href);
      // The Snap Store, GitHub and Releases links must all be present.
      for (const url of Object.values(LINKS)) expect(external).toContain(url);

      for (const href of hrefs.filter((h) => h.startsWith("#"))) {
        expect(ids.has(href.slice(1)), `anchor ${href}`).toBe(true);
      }
      for (const href of new Set(hrefs.filter((h) => h.startsWith("/")))) {
        const res = await request.get(href);
        expect(res.status(), href).toBe(200);
      }
    });

    test("gallery lightbox is keyboard accessible", async ({ page }) => {
      await page.goto(`/scrivano/${locale}/#gallery`);
      const first = page.locator("#gallery ul button").first();
      await first.focus();
      await page.keyboard.press("Enter");
      const dialog = page.getByRole("dialog");
      await expect(dialog).toBeVisible();
      await expect(dialog.getByText(/^1 /)).toBeVisible();
      await page.keyboard.press("ArrowRight");
      await expect(dialog.getByText(/^2 /)).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(dialog).toBeHidden();
      await expect(first).toBeFocused();
    });

    test("gallery lightbox is a modal dialog that restores focus to its opener", async ({ page }) => {
      await page.goto(`/scrivano/${locale}/#gallery`);
      const third = page.locator("#gallery ul button").nth(2);
      await third.click();
      const dialog = page.getByRole("dialog");
      await expect(dialog).toBeVisible();
      // Native modal: the page behind is inert and focus starts inside the dialog.
      expect(await dialog.evaluate((d) => d.matches(":modal"))).toBe(true);
      expect(await dialog.evaluate((d) => d.contains(document.activeElement))).toBe(true);
      await expect(dialog.getByText(/^3 /)).toBeVisible();
      await dialog.getByRole("button", { name: /^(Cerrar|Close)/ }).click();
      await expect(dialog).toBeHidden();
      await expect(third).toBeFocused();
    });

    test("demo tabs follow the ARIA tabs keyboard pattern", async ({ page }) => {
      await page.goto(`/scrivano/${locale}/#demo`);
      const tabs = page.getByRole("tab");
      await expect(tabs).toHaveCount(4);
      await tabs.first().focus();
      await page.keyboard.press("ArrowDown");
      await expect(tabs.nth(1)).toBeFocused();
      await expect(tabs.nth(1)).toHaveAttribute("aria-selected", "true");
      await page.keyboard.press("End");
      await expect(tabs.nth(3)).toHaveAttribute("aria-selected", "true");
    });

    test("theme toggle switches and persists the theme", async ({ page }) => {
      await page.emulateMedia({ colorScheme: "light" });
      await page.goto(`/scrivano/${locale}/`);
      await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
      await page
        .getByRole("navigation")
        .first()
        .getByRole("button", { name: /tema oscuro|dark theme/i })
        .click();
      await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
      await page.reload();
      await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
    });

    test("theme toggle can return to following the system", async ({ page }) => {
      await page.emulateMedia({ colorScheme: "light" });
      await page.goto(`/scrivano/${locale}/`);
      const html = page.locator("html");
      const nav = page.getByRole("navigation").first();
      await expect(html).toHaveAttribute("data-theme-pref", "system");
      await nav.getByRole("button", { name: /tema oscuro|dark theme/i }).click();
      await expect(html).toHaveAttribute("data-theme-pref", "dark");
      // From an explicit choice that differs from the system, the next step is "system".
      await nav.getByRole("button", { name: /tema del sistema|system theme/i }).click();
      await expect(html).toHaveAttribute("data-theme-pref", "system");
      await expect(html).toHaveAttribute("data-theme", "light");
      expect(await page.evaluate(() => localStorage.getItem("theme"))).toBeNull();
      // While following the system, a system change applies immediately.
      await page.emulateMedia({ colorScheme: "dark" });
      await expect(html).toHaveAttribute("data-theme", "dark");
      await page.reload();
      await expect(html).toHaveAttribute("data-theme", "dark");
      await expect(html).toHaveAttribute("data-theme-pref", "system");
    });

    test("theme choice syncs across open tabs", async ({ context }) => {
      const a = await context.newPage();
      const b = await context.newPage();
      await a.emulateMedia({ colorScheme: "light" });
      await b.emulateMedia({ colorScheme: "light" });
      await a.goto(`/scrivano/${locale}/`);
      await b.goto(`/scrivano/${locale}/`);
      await expect(b.locator("html")).toHaveAttribute("data-theme", "light");
      await a
        .getByRole("navigation")
        .first()
        .getByRole("button", { name: /tema oscuro|dark theme/i })
        .click();
      await expect(b.locator("html")).toHaveAttribute("data-theme", "dark");
      await expect(b.locator("html")).toHaveAttribute("data-theme-pref", "dark");
    });

    test("FAQ answers open one at a time and work without scripts", async ({ page }) => {
      await page.goto(`/scrivano/${locale}/#faq`);
      const items = page.locator("#faq details");
      await items.nth(0).locator("summary").click();
      await expect(items.nth(0)).toHaveAttribute("open", "");
      await items.nth(1).locator("summary").click();
      await expect(items.nth(1)).toHaveAttribute("open", "");
      await expect(items.nth(0)).not.toHaveAttribute("open", "");
    });

    test("ships a CSP that the page never violates", async ({ page }) => {
      await page.addInitScript(() => {
        (window as unknown as { __csp: string[] }).__csp = [];
        document.addEventListener("securitypolicyviolation", (e) =>
          (window as unknown as { __csp: string[] }).__csp.push(`${e.violatedDirective} ${e.blockedURI}`),
        );
      });
      await page.goto(`/scrivano/${locale}/`);
      await expect(page.locator('meta[http-equiv="Content-Security-Policy"]')).toHaveAttribute(
        "content",
        /script-src 'self' 'sha256-/,
      );
      // Exercise the interactive parts: gallery dialog, FAQ, demo tabs, theme toggle.
      await page.locator("#gallery ul button").first().click();
      await page.keyboard.press("Escape");
      await page.locator("#faq summary").first().click();
      await page.getByRole("tab").nth(1).click();
      await page.evaluate(() => window.scrollTo(0, document.body.scrollHeight));
      await page.waitForTimeout(300);
      expect(await page.evaluate(() => (window as unknown as { __csp: string[] }).__csp)).toEqual([]);
    });
  });
}

test.describe("root", () => {
  test("redirects to English for an English browser", async ({ browser }) => {
    const context = await browser.newContext({ locale: "en-US" });
    const page = await context.newPage();
    await page.goto("/scrivano/");
    await expect(page).toHaveURL(/\/scrivano\/en\/$/);
    await context.close();
  });

  test("redirects to Spanish for a Spanish browser", async ({ browser }) => {
    const context = await browser.newContext({ locale: "es-CO" });
    const page = await context.newPage();
    await page.goto("/scrivano/");
    await expect(page).toHaveURL(/\/scrivano\/es\/$/);
    await context.close();
  });

  test("falls back to Spanish for other languages", async ({ browser }) => {
    const context = await browser.newContext({ locale: "de-DE" });
    const page = await context.newPage();
    await page.goto("/scrivano/");
    await expect(page).toHaveURL(/\/scrivano\/es\/$/);
    await context.close();
  });

  test("serves sitemap.xml and robots.txt", async ({ request }) => {
    const sitemap = await (await request.get("/scrivano/sitemap.xml")).text();
    expect(sitemap).toContain("https://gustavogutierrez.github.io/scrivano/es/");
    expect(sitemap).toContain('hreflang="en"');
    const robots = await (await request.get("/scrivano/robots.txt")).text();
    expect(robots).toContain("Sitemap: https://gustavogutierrez.github.io/scrivano/sitemap.xml");
  });
});

test.describe("cursor", () => {
  test("FAQ questions and other buttons show the pointer cursor", async ({ page }) => {
    await page.goto("/scrivano/es/");
    const question = page.locator("#faq summary").first();
    await expect(question).toHaveCSS("cursor", "pointer");
    await expect(page.locator("main button").first()).toHaveCSS("cursor", "pointer");
  });
});

test.describe("mobile menu", () => {
  test("opens, lists every section, closes on a link and on Escape", async ({ page }) => {
    await page.setViewportSize({ width: 375, height: 800 });
    await page.goto("/scrivano/es/");
    const toggle = page.getByRole("button", { name: "Abrir menú" });
    await expect(toggle).toBeVisible();
    await toggle.click();
    const close = page.getByRole("button", { name: "Cerrar menú" });
    await expect(close).toHaveAttribute("aria-expanded", "true");
    for (const label of ["Demo", "Funciones", "Privacidad", "Capturas", "Extensión", "Preguntas", "English"]) {
      await expect(page.getByRole("link", { name: label, exact: true }).last()).toBeVisible();
    }
    await page.getByRole("link", { name: "Preguntas", exact: true }).last().click();
    await expect(page).toHaveURL(/#faq$/);
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await toggle.click();
    await page.keyboard.press("Escape");
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await expect(toggle).toBeFocused();
  });

  test("is a light-dismiss popover: a click outside closes it", async ({ page }) => {
    // The fallback (no Popover API) handles click outside too; this checks the native path.
    await page.setViewportSize({ width: 375, height: 800 });
    await page.goto("/scrivano/es/");
    const toggle = page.getByRole("button", { name: /^(Abrir|Cerrar) menú$/ });
    await toggle.click();
    await expect(toggle).toHaveAttribute("aria-expanded", "true");
    await page.mouse.click(180, 700);
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await expect(page.getByRole("link", { name: "Preguntas", exact: true }).last()).toBeHidden();
  });

  test("is hidden on wide screens, where the links are in the bar", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto("/scrivano/en/");
    await expect(page.getByRole("button", { name: "Open menu" })).toBeHidden();
  });
});
