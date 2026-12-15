"use client";

import { useEffect, useId, useRef, useState } from "react";
import type { Locale } from "@/i18n/config";
import { Icon } from "./icons";
import { LangSwitch } from "./LangSwitch";

const supportsPopover = () =>
  typeof HTMLElement !== "undefined" && Object.hasOwn(HTMLElement.prototype, "popover");

/**
 * Section links for narrow screens: a button that opens a native popover under the nav.
 * The browser handles light dismiss (click outside), Escape and the top layer; the panel
 * also closes when a link is followed. Browsers without the Popover API get the same
 * panel toggled with `hidden` (Escape and click outside are handled here then).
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
  const [native, setNative] = useState(true);
  const panelId = useId();
  const root = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);

  // Mirror the popover state (however it changed) into aria-expanded and the label.
  useEffect(() => {
    const el = panel.current;
    if (!el) return;
    if (!supportsPopover()) {
      setNative(false);
      return;
    }
    const onToggle = (event: Event) => setOpen((event as ToggleEvent).newState === "open");
    el.addEventListener("toggle", onToggle);
    return () => el.removeEventListener("toggle", onToggle);
  }, []);

  // Fallback only: Escape and click outside, which the Popover API provides natively.
  useEffect(() => {
    if (native || !open) return;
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
  }, [native, open]);

  function close() {
    if (native) panel.current?.hidePopover();
    else setOpen(false);
  }

  const item = "flex min-h-11 items-center rounded-xl px-4 text-base font-medium hover:bg-surface-2";
  return (
    <div ref={root} className="lg:hidden">
      <button
        ref={button}
        type="button"
        popoverTarget={native ? panelId : undefined}
        aria-expanded={open}
        aria-controls={panelId}
        aria-label={open ? closeLabel : openLabel}
        onClick={native ? undefined : () => setOpen((v) => !v)}
        className="inline-flex size-11 items-center justify-center rounded-full text-fg hover:bg-surface-2"
      >
        <Icon name={open ? "close" : "menu"} />
      </button>
      <div
        ref={panel}
        id={panelId}
        popover={native ? "auto" : undefined}
        hidden={!native && !open}
        className="menu-panel fixed inset-x-3 top-[4.75rem] bottom-auto m-0 w-auto rounded-3xl border border-line bg-surface p-2 text-fg shadow-lg shadow-greenblack/10 lg:hidden"
      >
        <ul>
          {links.map(([href, label]) => (
            <li key={href}>
              <a href={href} className={item} onClick={close}>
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
