import type { MetadataRoute } from "next";
import { locales } from "@/i18n/config";
import { languageAlternates, localeUrl, pageAlternates, pageUrl } from "@/lib/metadata";
import { EXTENSION_PRIVACY_PATH, LEGAL_PATHS } from "@/lib/site";

export const dynamic = "force-static";

/** Secondary pages (inside each locale): the legal pages and the extension privacy policy. */
const SECONDARY_PATHS = [...Object.values(LEGAL_PATHS), EXTENSION_PRIVACY_PATH];

export default function sitemap(): MetadataRoute.Sitemap {
  const landing = locales.map((locale) => ({
    url: localeUrl(locale),
    changeFrequency: "monthly" as const,
    priority: locale === "es" ? 1 : 0.9,
    alternates: { languages: { es: languageAlternates.es, en: languageAlternates.en } },
  }));
  const secondary = SECONDARY_PATHS.flatMap((path) => {
    const alternates = pageAlternates(path);
    return locales.map((locale) => ({
      url: pageUrl(locale, path),
      changeFrequency: "yearly" as const,
      priority: 0.3,
      alternates: { languages: { es: alternates.es, en: alternates.en } },
    }));
  });
  return [...landing, ...secondary];
}
