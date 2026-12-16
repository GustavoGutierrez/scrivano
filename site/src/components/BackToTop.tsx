"use client";

import { useEffect, useState } from "react";
import { Icon } from "./icons";

/** How far down (px) the visitor must scroll before the button appears. */
const SHOW_AFTER = 600;

/**
 * A floating "back to top" link that appears once the page has been scrolled down.
 * It stays out of the accessibility tree and the tab order while hidden.
 */
export function BackToTop({ label }: { label: string }) {
  const [shown, setShown] = useState(false);

  useEffect(() => {
    const update = () => setShown(window.scrollY > SHOW_AFTER);
    update();
    window.addEventListener("scroll", update, { passive: true });
    return () => window.removeEventListener("scroll", update);
  }, []);

  return (
    <a
      href="#top"
      aria-label={label}
      title={label}
      hidden={!shown}
      className="btn btn-secondary fixed right-4 bottom-4 z-40 size-12 rounded-full p-0 shadow-lg shadow-greenblack/10 sm:right-6 sm:bottom-6"
    >
      <Icon name="arrowUp" size={20} />
    </a>
  );
}
