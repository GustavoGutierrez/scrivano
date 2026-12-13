export const locales = ["es", "en"] as const;
export type Locale = (typeof locales)[number];
export const defaultLocale: Locale = "es";

export function isLocale(value: string): value is Locale {
  return (locales as readonly string[]).includes(value);
}

/** Open Graph locale codes. */
export const ogLocale: Record<Locale, string> = { es: "es_ES", en: "en_US" };
