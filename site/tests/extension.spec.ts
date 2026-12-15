import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";
import { extensionInstall } from "../src/lib/extension";
import { ALLOWED_EXTERNAL_URLS, EXTENSION_PUBLISHED, EXTENSION_STORE_URL } from "../src/lib/site";

// The "Scrivano for Google Meet" section of the landing page.

test.describe("extensionInstall()", () => {
  test("links to the Chrome Web Store once published", () => {
    expect(extensionInstall(true)).toEqual({ kind: "link", href: EXTENSION_STORE_URL });
  });
  test("is a 'coming soon' state while unpublished", () => {
    expect(extensionInstall(false)).toEqual({ kind: "soon" });
  });
  test("defaults to EXTENSION_PUBLISHED and the store URL is allowed", () => {
    expect(extensionInstall()).toEqual(extensionInstall(EXTENSION_PUBLISHED));
    expect(ALLOWED_EXTERNAL_URLS).toContain(EXTENSION_STORE_URL);
  });
});

const LOCALES = [
  {
    locale: "es",
    navLabel: "Extensión",
    store: "Instalar desde Chrome Web Store",
    soon: "Próximamente en Chrome Web Store",
    statements: [
      /no graba audio: eso lo hace Scrivano/,
      /Solo habla con la aplicación Scrivano de tu equipo/,
      /Scrivano funciona igual sin ella/,
      /Instala Scrivano o actualízalo a la última versión/,
      /Ajustes → Sistema .* «Conectar con la extensión del navegador» .* «Instalar en mis navegadores»/,
      /disponible en Linux, para Google Chrome, Chromium, Brave y Microsoft Edge/,
    ],
  },
  {
    locale: "en",
    navLabel: "Extension",
    store: "Install from the Chrome Web Store",
    soon: "Coming soon to the Chrome Web Store",
    statements: [
      /records no audio: Scrivano does that/,
      /only talks to the Scrivano app on your computer/,
      /Scrivano works the same without it/,
      /update it to the latest version/,
      /Settings → System .* “Connect with the browser extension” .* “Install for my browsers”/,
      /available on Linux, for Google Chrome, Chromium, Brave and Microsoft Edge/,
    ],
  },
] as const;

for (const { locale, navLabel, store, soon, statements } of LOCALES) {
  test.describe(`/${locale}/#extension`, () => {
    test("explains the extension, how to install it and links its privacy policy", async ({ page }) => {
      await page.goto(`/scrivano/${locale}/#extension`);
      const section = page.locator("section#extension");
      await expect(section).toHaveCount(1);
      for (const statement of statements) {
        await expect(section.getByText(statement).first()).toBeVisible();
      }
      await expect(section.locator("ol li")).toHaveCount(3);
      await expect(section.locator(`a[href="/scrivano/${locale}/extension/privacy/"]`)).toBeVisible();
      const img = section.locator("figure img");
      await img.scrollIntoViewIfNeeded();
      await expect(img).toHaveAttribute("alt", /.{40,}/);
      await expect(img).toHaveAttribute("width", "1280");
      await expect(img).toHaveAttribute("height", "800");
      await expect.poll(() => img.evaluate((i: HTMLImageElement) => i.naturalWidth)).toBeGreaterThan(0);
    });

    test("the install button follows EXTENSION_PUBLISHED", async ({ page }) => {
      await page.goto(`/scrivano/${locale}/#extension`);
      const section = page.locator("section#extension");
      if (EXTENSION_PUBLISHED) {
        await expect(section.getByRole("link", { name: store })).toHaveAttribute("href", EXTENSION_STORE_URL);
        await expect(section.getByText(soon)).toHaveCount(0);
      } else {
        await expect(section.getByRole("button", { name: soon })).toBeDisabled();
        await expect(section.locator(`a[href="${EXTENSION_STORE_URL}"]`)).toHaveCount(0);
      }
    });

    test("the main navigation links to the section", async ({ page }) => {
      await page.setViewportSize({ width: 1280, height: 800 });
      await page.goto(`/scrivano/${locale}/`);
      await expect(page.getByRole("navigation").first().getByRole("link", { name: navLabel, exact: true })).toHaveAttribute(
        "href",
        "#extension",
      );
    });

    for (const scheme of ["light", "dark"] as const) {
      test(`has no axe violations (${scheme})`, async ({ page }) => {
        await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
        await page.goto(`/scrivano/${locale}/#extension`);
        await page.locator("section#extension figure img").scrollIntoViewIfNeeded();
        const results = await new AxeBuilder({ page })
          .include("section#extension")
          .withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"])
          .analyze();
        expect(results.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target).join(", ")}`)).toEqual([]);
      });
    }
  });
}
