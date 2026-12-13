"use client";

import { Icon } from "./icons";

/**
 * Toggles between light and dark. The visible icon and the accessible name come from
 * CSS (`only-light` / `only-dark`), so they are right before hydration too.
 */
export function ThemeToggle({ toLight, toDark }: { toLight: string; toDark: string }) {
  function toggle() {
    const root = document.documentElement;
    const next = root.dataset.theme === "dark" ? "light" : "dark";
    root.dataset.theme = next;
    try {
      localStorage.setItem("theme", next);
    } catch {
      /* storage unavailable: the choice lasts for this page view */
    }
  }
  return (
    <button
      type="button"
      onClick={toggle}
      className="inline-flex size-11 items-center justify-center rounded-full text-fg hover:bg-surface-2"
    >
      <span className="only-light">
        <Icon name="moon" />
        <span className="sr-only">{toDark}</span>
      </span>
      <span className="only-dark">
        <Icon name="sun" />
        <span className="sr-only">{toLight}</span>
      </span>
    </button>
  );
}
