import type { Metadata } from "next";
import { ogLocale, type Locale } from "@/i18n/config";
import { getDictionary } from "@/i18n";
import { ORIGIN, SITE_URL, withBase } from "./site";

export const localeUrl = (locale: Locale) => `${SITE_URL}/${locale}/`;

/** hreflang alternates shared by every page (x-default is the language redirector). */
export const languageAlternates = {
  es: localeUrl("es"),
  en: localeUrl("en"),
  "x-default": `${SITE_URL}/`,
};

export const icons: Metadata["icons"] = {
  icon: [
    { url: withBase("/img/icons/favicon.ico"), sizes: "any" },
    { url: withBase("/img/icons/favicon-32x32.png"), type: "image/png", sizes: "32x32" },
    { url: withBase("/img/icons/favicon-192x192.png"), type: "image/png", sizes: "192x192" },
  ],
  apple: [{ url: withBase("/img/icons/favicon-180x180.png"), sizes: "180x180" }],
};

export function localeMetadata(locale: Locale): Metadata {
  const t = getDictionary(locale);
  const other: Locale = locale === "es" ? "en" : "es";
  const ogImage = {
    url: `${SITE_URL}/og/og-${locale}.png`,
    width: 1200,
    height: 630,
    alt: t.meta.ogAlt,
    type: "image/png",
  };
  return {
    metadataBase: new URL(ORIGIN),
    title: t.meta.title,
    description: t.meta.description,
    applicationName: "Scrivano",
    authors: [{ name: "Gustavo Gutierrez" }],
    alternates: { canonical: localeUrl(locale), languages: languageAlternates },
    openGraph: {
      type: "website",
      url: localeUrl(locale),
      siteName: "Scrivano",
      title: t.meta.title,
      description: t.meta.description,
      locale: ogLocale[locale],
      alternateLocale: [ogLocale[other]],
      images: [ogImage],
    },
    twitter: {
      card: "summary_large_image",
      title: t.meta.title,
      description: t.meta.description,
      images: [ogImage],
    },
    icons,
    formatDetection: { telephone: false },
  };
}
