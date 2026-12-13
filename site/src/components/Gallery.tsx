"use client";

import * as Dialog from "@radix-ui/react-dialog";
import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import type { Locale } from "@/i18n/config";
import { fmt, type Dictionary } from "@/i18n";
import { SHOT_IDS, type Theme } from "@/lib/shots";
import { Icon } from "./icons";
import { Shot } from "./Shot";

/** Screenshot grid (light/dark) with an accessible lightbox (Radix Dialog). */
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
  const [open, setOpen] = useState<number | null>(null);
  // The thumbnail that opened the lightbox gets focus back when it closes.
  const opener = useRef<HTMLButtonElement | null>(null);
  const total = SHOT_IDS.length;

  // Start with the screenshots that match the site theme the visitor sees.
  useEffect(() => {
    if (document.documentElement.dataset.theme === "dark") setTheme("dark");
  }, []);
  const current = open === null ? null : SHOT_IDS[open];

  const go = (delta: number) =>
    setOpen((i) => (i === null ? i : (i + delta + total) % total));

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
                setOpen(i);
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

      <Dialog.Root open={open !== null} onOpenChange={(o) => !o && setOpen(null)}>
        <Dialog.Portal>
          <Dialog.Overlay className="fixed inset-0 z-50 bg-greenblack/85 backdrop-blur-sm" />
          <Dialog.Content
            onKeyDown={onKeyDown}
            onCloseAutoFocus={(e) => {
              e.preventDefault();
              opener.current?.focus();
            }}
            className="fixed inset-0 z-50 flex flex-col items-center justify-center gap-4 p-4 sm:p-8"
          >
            {current && (
              <>
                <div className="flex w-full max-w-6xl items-center justify-between gap-4 text-warm">
                  <div>
                    <Dialog.Title className="font-display text-lg font-bold">
                      {shots[current].caption}
                    </Dialog.Title>
                    <Dialog.Description className="font-mono text-sm text-mist">
                      {fmt(t.counter, { n: (open ?? 0) + 1, total })}
                    </Dialog.Description>
                  </div>
                  <Dialog.Close
                    aria-label={t.close}
                    className="inline-flex size-11 items-center justify-center rounded-full bg-charcoal text-warm hover:bg-forest"
                  >
                    <Icon name="close" />
                  </Dialog.Close>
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
                    imgClassName="block h-auto max-h-[75vh] w-full rounded-xl object-contain"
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
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog.Root>
    </>
  );
}
