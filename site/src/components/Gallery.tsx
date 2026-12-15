"use client";

import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import type { Locale } from "@/i18n/config";
import { fmt, type Dictionary } from "@/i18n";
import { SHOT_IDS, type Theme } from "@/lib/shots";
import { Icon } from "./icons";
import { Shot } from "./Shot";

/**
 * Screenshot grid (light/dark) with a lightbox on a native modal <dialog>: the browser
 * makes the rest of the page inert, traps focus in the top layer and closes on Escape;
 * focus goes back to the thumbnail that opened it.
 */
export function Gallery({
  locale,
  t,
  shots,
}: {
  locale: Locale;
  t: Dictionary["gallery"];
  shots: Dictionary["shots"];
}) {
  const [theme, setTheme] = useState<Theme>("light");
  // `index` survives closing so the content stays rendered during the exit transition.
  const [index, setIndex] = useState<number | null>(null);
  const [open, setOpen] = useState(false);
  const dialog = useRef<HTMLDialogElement>(null);
  // The thumbnail that opened the lightbox gets focus back when it closes.
  const opener = useRef<HTMLButtonElement | null>(null);
  const baseId = useId();
  const total = SHOT_IDS.length;

  useEffect(() => {
    const el = dialog.current;
    if (!el) return;
    if (open && !el.open) el.showModal();
    else if (!open && el.open) el.close();
  }, [open]);

  function onClose() {
    setOpen(false);
    opener.current?.focus();
  }

  // Start with the screenshots that match the site theme the visitor sees.
  useEffect(() => {
    if (document.documentElement.dataset.theme === "dark") setTheme("dark");
  }, []);
  const current = index === null ? null : SHOT_IDS[index];

  const go = (delta: number) =>
    setIndex((i) => (i === null ? i : (i + delta + total) % total));

  function onKeyDown(event: KeyboardEvent) {
    if (event.key === "ArrowRight") {
      event.preventDefault();
      go(1);
    } else if (event.key === "ArrowLeft") {
      event.preventDefault();
      go(-1);
    }
  }

  return (
    <>
      <div role="group" aria-label={t.themeLabel} className="mb-8 inline-flex rounded-full border border-line bg-surface p-1">
        {(["light", "dark"] as const).map((value) => (
          <button
            key={value}
            type="button"
            aria-pressed={theme === value}
            onClick={() => setTheme(value)}
            className={`min-h-11 rounded-full px-5 text-sm font-semibold transition-colors ${
              theme === value ? "bg-accent-bg text-accent-fg" : "text-fg hover:bg-surface-2"
            }`}
          >
            {value === "light" ? t.light : t.dark}
          </button>
        ))}
      </div>

      <ul className="grid gap-6 sm:grid-cols-2 lg:grid-cols-4">
        {SHOT_IDS.map((id, i) => (
          <li key={id}>
            <button
              type="button"
              onClick={(e) => {
                opener.current = e.currentTarget;
                setIndex(i);
                setOpen(true);
              }}
              aria-label={fmt(t.open, { caption: shots[id].caption })}
              className="group block w-full text-left"
            >
              <span className="shot-frame relative block transition-transform duration-200 group-hover:-translate-y-1">
                <Shot
                  locale={locale}
                  theme={theme}
                  id={id}
                  alt={shots[id].alt}
                  sizes="(min-width: 1024px) 270px, (min-width: 640px) 50vw, 100vw"
                />
                <span className="absolute right-2 bottom-2 inline-flex size-8 items-center justify-center rounded-full bg-greenblack/80 text-warm opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100">
                  <Icon name="expand" size={16} />
                </span>
              </span>
              <span className="mt-3 block text-sm font-medium">{shots[id].caption}</span>
            </button>
          </li>
        ))}
      </ul>

      <dialog
        ref={dialog}
        data-theme="dark"
        aria-labelledby={`${baseId}-title`}
        aria-describedby={`${baseId}-counter`}
        onKeyDown={onKeyDown}
        onClose={onClose}
        className="lightbox fixed inset-0 m-0 size-full max-h-none max-w-none flex-col items-center justify-center gap-4 overscroll-contain border-0 bg-transparent p-4 text-warm open:flex sm:p-8"
      >
        {current && index !== null && (
          <>
            <div className="flex w-full max-w-6xl items-center justify-between gap-4">
              <div>
                <h2 id={`${baseId}-title`} className="font-display text-lg font-bold">
                  {shots[current].caption}
                </h2>
                <p id={`${baseId}-counter`} className="font-mono text-sm text-mist">
                  {fmt(t.counter, { n: index + 1, total })}
                </p>
              </div>
              <button
                type="button"
                onClick={() => dialog.current?.close()}
                aria-label={t.close}
                className="inline-flex size-11 items-center justify-center rounded-full bg-charcoal text-warm hover:bg-forest"
              >
                <Icon name="close" />
              </button>
            </div>
            <div className="relative w-full max-w-6xl">
              <Shot
                key={`${current}-${theme}`}
                locale={locale}
                theme={theme}
                id={current}
                alt={shots[current].alt}
                sizes="(min-width: 1200px) 1152px, 100vw"
                eager
                imgClassName="block h-auto max-h-[75dvh] w-full rounded-xl object-contain"
              />
            </div>
            <div className="flex gap-3">
              <button
                type="button"
                onClick={() => go(-1)}
                aria-label={t.prev}
                className="inline-flex size-11 items-center justify-center rounded-full bg-charcoal text-warm hover:bg-forest"
              >
                <Icon name="left" />
              </button>
              <button
                type="button"
                onClick={() => go(1)}
                aria-label={t.next}
                className="inline-flex size-11 items-center justify-center rounded-full bg-charcoal text-warm hover:bg-forest"
              >
                <Icon name="right" />
              </button>
            </div>
          </>
        )}
      </dialog>
    </>
  );
}
