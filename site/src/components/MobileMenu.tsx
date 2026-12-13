"use client";

import { useEffect, useId, useRef, useState } from "react";
import type { Locale } from "@/i18n/config";
import { Icon } from "./icons";
import { LangSwitch } from "./LangSwitch";

/**
 * Section links for narrow screens: a button that opens a panel under the nav.
 * Closes on Escape (focus back on the button), on a link, or on a click outside.
 */
export function MobileMenu({
  links,
  openLabel,
  closeLabel,
  langTarget,
  langLabel,
}: {
  links: [string, string][];
  openLabel: string;
  closeLabel: string;
  langTarget: Locale;
  langLabel: string;
}) {
  const [open, setOpen] = useState(false);
  const panelId = useId();
  const root = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open) return;
    function onKey(event: KeyboardEvent) {
      if (event.key === "Escape") {
        setOpen(false);
        button.current?.focus();
      }
    }
    function onPointer(event: PointerEvent) {
      if (root.current && !root.current.contains(event.target as Node)) setOpen(false);
    }
    document.addEventListener("keydown", onKey);
    document.addEventListener("pointerdown", onPointer);
    return () => {
      document.removeEventListener("keydown", onKey);
      document.removeEventListener("pointerdown", onPointer);
    };
  }, [open]);

  const item = "flex min-h-11 items-center rounded-xl px-4 text-base font-medium hover:bg-surface-2";
  return (
    <div ref={root} className="md:hidden">
      <button
        ref={button}
        type="button"
        aria-expanded={open}
        aria-controls={panelId}
        aria-label={open ? closeLabel : openLabel}
        onClick={() => setOpen((v) => !v)}
        className="inline-flex size-11 items-center justify-center rounded-full text-fg hover:bg-surface-2"
      >
        <Icon name={open ? "close" : "menu"} />
      </button>
      <div
        id={panelId}
        hidden={!open}
        className="absolute inset-x-0 top-full mt-2 rounded-3xl border border-line bg-surface p-2 shadow-lg shadow-greenblack/10"
      >
        <ul>
          {links.map(([href, label]) => (
            <li key={href}>
              <a href={href} className={item} onClick={() => setOpen(false)}>
                {label}
              </a>
            </li>
          ))}
          <li className="mt-1 border-t border-line pt-1">
            <LangSwitch target={langTarget} label={langLabel} className={item} />
          </li>
        </ul>
      </div>
    </div>
  );
}
