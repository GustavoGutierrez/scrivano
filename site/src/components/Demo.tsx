"use client";

import { useCallback, useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import type { Locale } from "@/i18n/config";
import { fmt, type Dictionary } from "@/i18n";
import type { ShotId } from "@/lib/shots";
import { Icon, type IconName } from "./icons";
import { ThemedShot } from "./Shot";

const STEP_SHOTS: readonly ShotId[] = [
  "02-recording",
  "03-transcript-search",
  "01-library-summary",
  "05-ask-this-meeting",
];
const STEP_ICONS: readonly IconName[] = ["mic", "file", "list", "chat"];
const AUTOPLAY_MS = 5000;

/**
 * Simulated walkthrough built from real screenshots (ARIA tabs pattern). It never plays
 * on its own: the visitor starts it, and can pause it at any time (WCAG 2.2.2).
 */
export function Demo({
  locale,
  t,
  shots,
}: {
  locale: Locale;
  t: Dictionary["demo"];
  shots: Dictionary["shots"];
}) {
  // `previous` stays underneath while the new screenshot fades in (CSS animation).
  const [view, setView] = useState<{ active: number; previous: number | null }>({
    active: 0,
    previous: null,
  });
  const { active, previous } = view;
  const [playing, setPlaying] = useState(false);
  const baseId = useId();
  const tabs = useRef<(HTMLButtonElement | null)[]>([]);
  const total = t.steps.length;

  useEffect(() => {
    if (!playing) return;
    const timer = window.setInterval(
      () => setView((v) => ({ active: (v.active + 1) % total, previous: v.active })),
      AUTOPLAY_MS,
    );
    return () => window.clearInterval(timer);
  }, [playing, total]);

  const select = useCallback((index: number, focus = false) => {
    setView((v) => (v.active === index ? v : { active: index, previous: v.active }));
    if (focus) tabs.current[index]?.focus();
  }, []);

  function onKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
    const keys: Record<string, number> = {
      ArrowRight: (active + 1) % total,
      ArrowDown: (active + 1) % total,
      ArrowLeft: (active - 1 + total) % total,
      ArrowUp: (active - 1 + total) % total,
      Home: 0,
      End: total - 1,
    };
    const next = keys[event.key];
    if (next === undefined) return;
    event.preventDefault();
    setPlaying(false);
    select(next, true);
  }

  const step = t.steps[active];
  const shot = STEP_SHOTS[active];
  const previousShot = previous === null ? null : STEP_SHOTS[previous];

  return (
    <div className="grid gap-8 lg:grid-cols-[minmax(0,5fr)_minmax(0,8fr)] lg:items-start">
      <div>
        <div role="tablist" aria-label={t.tabsLabel} aria-orientation="vertical" className="grid gap-2">
          {t.steps.map((s, i) => {
            const selected = i === active;
            return (
              <button
                key={s.label}
                ref={(el) => {
                  tabs.current[i] = el;
                }}
                type="button"
                role="tab"
                id={`${baseId}-tab-${i}`}
                aria-selected={selected}
                aria-controls={`${baseId}-panel`}
                tabIndex={selected ? 0 : -1}
                onClick={() => {
                  setPlaying(false);
                  select(i);
                }}
                onKeyDown={onKeyDown}
                className={`group flex items-center gap-4 rounded-2xl border p-4 text-left transition-colors ${
                  selected
                    ? "border-accent bg-surface shadow-sm"
                    : "border-transparent hover:border-line hover:bg-surface"
                }`}
              >
                <span
                  className={`inline-flex size-10 shrink-0 items-center justify-center rounded-xl ${
                    selected ? "bg-accent-bg text-accent-fg" : "bg-surface-2 text-fg"
                  }`}
                >
                  <Icon name={STEP_ICONS[i]} />
                </span>
                <span className="min-w-0">
                  <span className="block font-mono text-xs text-muted">
                    {String(i + 1).padStart(2, "0")} · {s.label}
                  </span>
                  <span className="block font-semibold">{s.title}</span>
                </span>
              </button>
            );
          })}
        </div>
        <button
          type="button"
          onClick={() => setPlaying((p) => !p)}
          className="btn btn-secondary mt-4 text-sm"
        >
          <Icon name={playing ? "pause" : "play"} size={16} />
          {playing ? t.pause : t.play}
        </button>
      </div>

      <div
        role="tabpanel"
        id={`${baseId}-panel`}
        aria-labelledby={`${baseId}-tab-${active}`}
        tabIndex={0}
        className="relative"
      >
        <div className="shot-frame relative">
          <span className="absolute top-3 right-3 z-10 rounded-full bg-greenblack/90 px-3 py-1 font-mono text-xs text-warm">
            {t.badge}
          </span>
          <div className="relative aspect-[16/10]">
            {previousShot && previousShot !== shot && (
              <div key={`prev-${previousShot}`} className="absolute inset-0" aria-hidden="true">
                <ThemedShot
                  locale={locale}
                  id={previousShot}
                  alt=""
                  sizes="(min-width: 1024px) 680px, 100vw"
                />
              </div>
            )}
            <div key={shot} className={`absolute inset-0 ${previous === null ? "" : "shot-in"}`}>
              <ThemedShot
                locale={locale}
                id={shot}
                alt={shots[shot].alt}
                sizes="(min-width: 1024px) 680px, 100vw"
              />
            </div>
          </div>
        </div>
        <div className="mt-5" aria-live={playing ? "off" : "polite"}>
          <p className="font-mono text-xs text-muted">{fmt(t.stepOf, { n: active + 1, total })}</p>
          <h3 className="mt-1 text-xl font-bold">{step.title}</h3>
          <p className="mt-2 max-w-prose text-muted">{step.body}</p>
        </div>
      </div>
    </div>
  );
}
