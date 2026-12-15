"use client";

import { THEME_CHANGE_EVENT, THEME_STORAGE_KEY, type ThemePref } from "@/lib/theme-script";
import { Icon } from "./icons";

/**
 * Cycles the theme: from "system" to the opposite theme, and from an explicit choice that
 * differs from the system back to "system" (so following the system is always reachable).
 * The inline theme script owns the state; this button only writes the choice and asks it
 * to re-apply. The visible icon and the accessible name come from CSS
 * (`data-theme-next`), so they are right before hydration too.
 */
export function ThemeToggle({
  toLight,
  toDark,
  toSystem,
}: {
  toLight: string;
  toDark: string;
  toSystem: string;
}) {
  function toggle() {
    const root = document.documentElement;
    const next = (root.dataset.themeNext ?? "dark") as ThemePref;
    root.dataset.themePref = next;
    try {
      if (next === "system") localStorage.removeItem(THEME_STORAGE_KEY);
      else localStorage.setItem(THEME_STORAGE_KEY, next);
    } catch {
      /* storage unavailable: the choice lasts for this page view */
    }
    window.dispatchEvent(new Event(THEME_CHANGE_EVENT));
  }
  return (
    <button
      type="button"
      onClick={toggle}
      className="inline-flex size-11 items-center justify-center rounded-full text-fg hover:bg-surface-2"
    >
      <span className="theme-next theme-next-dark">
        <Icon name="moon" />
        <span className="sr-only">{toDark}</span>
      </span>
      <span className="theme-next theme-next-light">
        <Icon name="sun" />
        <span className="sr-only">{toLight}</span>
      </span>
      <span className="theme-next theme-next-system">
        <Icon name="monitor" />
        <span className="sr-only">{toSystem}</span>
      </span>
    </button>
  );
}
