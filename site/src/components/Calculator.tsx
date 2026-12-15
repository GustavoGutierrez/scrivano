"use client";

import { useId, useMemo, useState } from "react";
import type { Locale } from "@/i18n/config";
import type { Dictionary } from "@/i18n";
import { estimate, LIMITS, type EstimateInput } from "@/lib/calc";

type Field = keyof EstimateInput;

/** Example starting values; the visitor replaces them with their own. */
const DEFAULTS: EstimateInput = { meetingsPerWeek: 6, minutesPerMeeting: 15, weeksPerYear: 46 };

export function Calculator({ locale, t }: { locale: Locale; t: Dictionary["calculator"] }) {
  const [values, setValues] = useState<Record<Field, string>>({
    meetingsPerWeek: String(DEFAULTS.meetingsPerWeek),
    minutesPerMeeting: String(DEFAULTS.minutesPerMeeting),
    weeksPerYear: String(DEFAULTS.weeksPerYear),
  });
  const id = useId();
  const number = useMemo(
    () => new Intl.NumberFormat(locale, { maximumFractionDigits: 1 }),
    [locale],
  );
  const result = estimate({
    meetingsPerWeek: Number(values.meetingsPerWeek),
    minutesPerMeeting: Number(values.minutesPerMeeting),
    weeksPerYear: Number(values.weeksPerYear),
  });

  const fields: { key: Field; label: string; step: number }[] = [
    { key: "meetingsPerWeek", label: t.meetings, step: 1 },
    { key: "minutesPerMeeting", label: t.minutes, step: 5 },
    { key: "weeksPerYear", label: t.weeks, step: 1 },
  ];

  return (
    <div className="card grid gap-8 p-6 sm:p-8 lg:grid-cols-2 lg:gap-12">
      <form className="grid content-start gap-5" onSubmit={(e) => e.preventDefault()}>
        {fields.map((f) => (
          <div key={f.key} className="grid gap-2">
            <label htmlFor={`${id}-${f.key}`} className="font-medium">
              {f.label}
            </label>
            <input
              id={`${id}-${f.key}`}
              name={f.key}
              type="number"
              inputMode="numeric"
              autoComplete="off"
              min={LIMITS[f.key].min}
              max={LIMITS[f.key].max}
              step={f.step}
              value={values[f.key]}
              onChange={(e) => setValues((v) => ({ ...v, [f.key]: e.target.value }))}
              className="min-h-12 w-full rounded-xl border border-line bg-bg px-4 font-mono text-lg text-fg"
            />
          </div>
        ))}
        <p className="font-mono text-xs text-muted">{t.formula}</p>
      </form>

      <div className="flex flex-col justify-between gap-6 rounded-2xl bg-surface-2 p-6">
        <div>
          <p className="kicker">{t.estimateLabel}</p>
          <output
            htmlFor={fields.map((f) => `${id}-${f.key}`).join(" ")}
            aria-live="polite"
            className="mt-4 grid gap-4 sm:grid-cols-2"
          >
            <span className="block">
              <span className="block text-sm text-muted">{t.resultWeek}</span>
              <span className="font-display text-4xl font-extrabold" data-testid="hours-week">
                {number.format(result.hoursPerWeek)}
              </span>{" "}
              <span className="text-muted">{t.hours}</span>
            </span>
            <span className="block">
              <span className="block text-sm text-muted">{t.resultYear}</span>
              <span className="font-display text-4xl font-extrabold" data-testid="hours-year">
                {number.format(result.hoursPerYear)}
              </span>{" "}
              <span className="text-muted">{t.hours}</span>
            </span>
          </output>
        </div>
        <p className="text-sm text-muted">{t.disclaimer}</p>
      </div>
    </div>
  );
}
