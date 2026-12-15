"use client";

import type { MouseEvent } from "react";
import type { Locale } from "@/i18n/config";
import { withBase } from "@/lib/site";

/**
 * Link to the same page in the other language; remembers the choice and the section.
 * `path` is the page inside the locale (defaults to the landing page).
 */
export function LangSwitch({
  target,
  label,
  className,
  path = "/",
}: {
  target: Locale;
  label: string;
  className?: string;
  path?: string;
}) {
  const href = withBase(`/${target}${path}`);
  function onClick(event: MouseEvent<HTMLAnchorElement>) {
    try {
      localStorage.setItem("locale", target);
    } catch {
      /* ignore */
    }
    if (window.location.hash) {
      event.preventDefault();
      window.location.assign(href + window.location.hash);
    }
  }
  return (
    <a href={href} hrefLang={target} lang={target} onClick={onClick} className={className}>
      {label}
    </a>
  );
}
