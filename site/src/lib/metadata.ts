import type { Metadata } from "next";
import { ogLocale, type Locale } from "@/i18n/config";
import { getDictionary } from "@/i18n";
import {
  EXTENSION_PRIVACY_PATH,
  LEGAL_PATHS,
  ORIGIN,
  SITE_URL,
  withBase,
  type LegalPageKey,
} from "./site";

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

/** Absolute URL of a secondary page (`path` inside the locale, e.g. "/terms/"). */
export const pageUrl = (locale: Locale, path: string) => `${SITE_URL}/${locale}${path}`;

/** hreflang alternates of a secondary page (x-default: the default locale). */
export function pageAlternates(path: string) {
  return { es: pageUrl("es", path), en: pageUrl("en", path), "x-default": pageUrl("es", path) };
}

/** Metadata of a secondary (legal) page: canonical, hreflang, indexable, article. */
export function legalPageMetadata(
  locale: Locale,
  path: string,
  meta: { title: string; description: string },
): Metadata {
  const other: Locale = locale === "es" ? "en" : "es";
  return {
    title: meta.title,
    description: meta.description,
    alternates: { canonical: pageUrl(locale, path), languages: pageAlternates(path) },
    robots: { index: true, follow: true },
    openGraph: {
      type: "article",
      url: pageUrl(locale, path),
      siteName: "Scrivano",
      title: meta.title,
      description: meta.description,
      locale: ogLocale[locale],
      alternateLocale: [ogLocale[other]],
    },
    twitter: { card: "summary", title: meta.title, description: meta.description },
  };
}

export const extensionPrivacyUrl = (locale: Locale) => pageUrl(locale, EXTENSION_PRIVACY_PATH);

/** hreflang alternates of the extension privacy policy (x-default: the default locale). */
export const extensionPrivacyAlternates = pageAlternates(EXTENSION_PRIVACY_PATH);

/** Metadata of the "Scrivano for Google Meet" privacy policy page (linked from the Chrome Web Store). */
export function extensionPrivacyMetadata(locale: Locale): Metadata {
  return legalPageMetadata(locale, EXTENSION_PRIVACY_PATH, getDictionary(locale).extensionPrivacy.meta);
}

/** Metadata of one of the site's legal pages. */
export function legalMetadata(locale: Locale, key: LegalPageKey): Metadata {
  return legalPageMetadata(locale, LEGAL_PATHS[key], getDictionary(locale).legal.pages[key].meta);
}
