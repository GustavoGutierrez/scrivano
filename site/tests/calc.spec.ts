import { expect, test } from "@playwright/test";
import { estimate } from "../src/lib/calc";

test.describe("estimate()", () => {
  test("multiplies meetings by minutes, then by weeks", () => {
    expect(estimate({ meetingsPerWeek: 6, minutesPerMeeting: 15, weeksPerYear: 46 })).toEqual({
      minutesPerWeek: 90,
      hoursPerWeek: 1.5,
      hoursPerYear: 69,
    });
  });

  test("clamps negative, non-numeric and out-of-range input", () => {
    expect(estimate({ meetingsPerWeek: -3, minutesPerMeeting: 30, weeksPerYear: 40 }).hoursPerYear).toBe(0);
    expect(estimate({ meetingsPerWeek: Number.NaN, minutesPerMeeting: 30, weeksPerYear: 40 }).hoursPerWeek).toBe(0);
    expect(estimate({ meetingsPerWeek: 10, minutesPerMeeting: 30, weeksPerYear: 99 }).hoursPerYear).toBe(260);
  });
});

test.describe("calculator UI", () => {
  test("updates the estimate with the visitor's numbers (es)", async ({ page }) => {
    await page.goto("/scrivano/es/#productivity");
    await page.getByLabel("Reuniones por semana").fill("10");
    await page.getByLabel("Minutos tomando y pasando a limpio notas por reunión").fill("20");
    await page.getByLabel("Semanas de trabajo al año").fill("45");
    // 10 × 20 = 200 min/week = 3,3 h; × 45 / 60 = 150 h/year
    await expect(page.getByTestId("hours-week")).toHaveText("3,3");
    await expect(page.getByTestId("hours-year")).toHaveText("150");
  });

  test("formats numbers for English (en)", async ({ page }) => {
    await page.goto("/scrivano/en/#productivity");
    await page.getByLabel("Meetings per week").fill("4");
    await page.getByLabel("Minutes taking and cleaning up notes per meeting").fill("45");
    await page.getByLabel("Working weeks per year").fill("48");
    // 4 × 45 = 180 min = 3 h/week; × 48 = 144 h/year
    await expect(page.getByTestId("hours-week")).toHaveText("3");
    await expect(page.getByTestId("hours-year")).toHaveText("144");
  });
});
