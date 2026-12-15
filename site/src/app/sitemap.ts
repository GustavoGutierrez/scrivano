import type { MetadataRoute } from "next";
import { locales } from "@/i18n/config";
import {
  extensionPrivacyAlternates,
  extensionPrivacyUrl,
  languageAlternates,
  localeUrl,
} from "@/lib/metadata";

export const dynamic = "force-static";

export default function sitemap(): MetadataRoute.Sitemap {
  const landing = locales.map((locale) => ({
    url: localeUrl(locale),
    changeFrequency: "monthly" as const,
    priority: locale === "es" ? 1 : 0.9,
    alternates: { languages: { es: languageAlternates.es, en: languageAlternates.en } },
  }));
  const extensionPrivacy = locales.map((locale) => ({
    url: extensionPrivacyUrl(locale),
    changeFrequency: "yearly" as const,
    priority: 0.3,
    alternates: {
      languages: { es: extensionPrivacyAlternates.es, en: extensionPrivacyAlternates.en },
    },
  }));
  return [...landing, ...extensionPrivacy];
}
