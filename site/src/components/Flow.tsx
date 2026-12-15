"use client";

import { useEffect, useRef, useState } from "react";
import type { Locale } from "@/i18n/config";
import type { Dictionary } from "@/i18n";
import type { ShotId } from "@/lib/shots";
import { ThemedShot } from "./Shot";

/**
 * Scrollytelling: on large screens the screenshot stays pinned while the steps scroll
 * past, and the step in the middle of the viewport picks the image. On small screens each
 * step simply shows its own image.
 */
export function Flow({
  locale,
  t,
  shots,
}: {
  locale: Locale;
  t: Dictionary["flow"];
  shots: Dictionary["shots"];
}) {
  const [active, setActive] = useState(0);
  const refs = useRef<(HTMLLIElement | null)[]>([]);

  useEffect(() => {
    const observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (entry.isIntersecting) {
            setActive(Number((entry.target as HTMLElement).dataset.index));
          }
        }
      },
      { rootMargin: "-45% 0px -45% 0px" },
    );
    for (const el of refs.current) if (el) observer.observe(el);
    return () => observer.disconnect();
  }, []);

  return (
    <div className="grid gap-10 lg:grid-cols-2 lg:gap-16">
      <ol className="grid gap-12 lg:gap-0">
        {t.steps.map((step, i) => {
          const id = step.shot as ShotId;
          return (
            <li
              key={step.title}
              ref={(el) => {
                refs.current[i] = el;
              }}
              data-index={i}
              className="lg:flex lg:min-h-[60svh] lg:items-center"
            >
              <div
                className={`border-l-4 pl-6 transition-colors duration-300 ${
                  i === active ? "lg:border-accent" : "lg:border-line"
                } border-accent`}
              >
                <p className="font-mono text-sm text-accent">{String(i + 1).padStart(2, "0")}</p>
                <h3 className="mt-2 text-2xl font-bold sm:text-3xl">{step.title}</h3>
                <p className="mt-3 max-w-prose text-lg text-muted">{step.body}</p>
                <div className="shot-frame mt-6 lg:hidden">
                  <ThemedShot locale={locale} id={id} alt={shots[id].alt} sizes="100vw" />
                </div>
              </div>
            </li>
          );
        })}
      </ol>
      <div className="hidden lg:block" aria-hidden="true">
        <div className="sticky top-28">
          <div className="shot-frame relative aspect-[16/10]">
            {t.steps.map((step, i) => {
              const id = step.shot as ShotId;
              return (
                <div
                  key={step.title}
                  className={`absolute inset-0 transition-opacity duration-500 ${
                    i === active ? "opacity-100" : "opacity-0"
                  }`}
                >
                  <ThemedShot locale={locale} id={id} alt="" sizes="(min-width: 1024px) 560px, 0px" />
                </div>
              );
            })}
          </div>
          <div className="mt-4 flex gap-2">
            {t.steps.map((step, i) => (
              <span
                key={step.title}
                className={`h-1.5 flex-1 rounded-full transition-colors ${
                  i <= active ? "bg-accent" : "bg-line"
                }`}
              />
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}
