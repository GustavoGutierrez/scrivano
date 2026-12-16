import { expect, type Page, test } from "@playwright/test";

// In-page navigation: the header links land on their section, and a "back to top"
// button appears once the visitor has scrolled down.

/** Waits until the page stops scrolling (smooth scrolling and late layout included). */
async function settle(page: Page) {
  let last = -1;
  await expect
    .poll(
      async () => {
        await page.waitForTimeout(150);
        const y = await page.evaluate(() => window.scrollY);
        const still = y === last;
        last = y;
        return still;
      },
      { timeout: 10_000 },
    )
    .toBe(true);
}

/** Distance from the viewport top to the section's heading. */
const headingTop = (page: Page, id: string) =>
  page.evaluate((s) => document.getElementById(`${s}-title`)!.getBoundingClientRect().top, id);

for (const locale of ["es", "en"] as const) {
  const install = locale === "es" ? "Instalar" : "Install";
  const backToTop = locale === "es" ? "Volver arriba" : "Back to top";

  test.describe(`/${locale}/ navigation`, () => {
    test("the header install button lands on the download section", async ({ page }) => {
      await page.goto(`/scrivano/${locale}/`);
      await page.getByRole("banner").getByRole("link", { name: install, exact: true }).click();
      await settle(page);
      const top = await headingTop(page, "download");
      expect(top).toBeGreaterThanOrEqual(0);
      expect(top).toBeLessThan(260);
    });

    test("every header section link lands on its section", async ({ page, isMobile }) => {
      test.skip(isMobile, "the desktop header lists the sections; mobile uses the menu");
      await page.goto(`/scrivano/${locale}/`);
      const ids = await page
        .getByRole("banner")
        .locator('nav > ul a[href^="#"]')
        .evaluateAll((links) => links.map((a) => a.getAttribute("href")!.slice(1)));
      expect(ids.length).toBeGreaterThan(3);
      for (const id of [...ids].reverse()) {
        await page.getByRole("banner").locator(`nav > ul a[href="#${id}"]`).click();
        await settle(page);
        const top = await headingTop(page, id);
        expect(top, `#${id}`).toBeGreaterThanOrEqual(0);
        expect(top, `#${id}`).toBeLessThan(260);
      }
    });

    test("a back-to-top button appears after scrolling and returns to the top", async ({ page }) => {
      await page.goto(`/scrivano/${locale}/`);
      const button = page.getByRole("link", { name: backToTop });
      await expect(button).toBeHidden();
      await page.evaluate(() => window.scrollTo({ top: 2500, behavior: "instant" }));
      await expect(button).toBeVisible();
      await button.click();
      await settle(page);
      expect(await page.evaluate(() => window.scrollY)).toBe(0);
      await expect(button).toBeHidden();
    });
  });
}
