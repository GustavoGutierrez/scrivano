import type { Metadata, Viewport } from "next";
import { notFound } from "next/navigation";
import type { ReactNode } from "react";
import { isLocale, locales } from "@/i18n/config";
import { localeMetadata } from "@/lib/metadata";
import { BASE_PATH } from "@/lib/site";
import { THEME_SCRIPT } from "@/lib/theme-script";
import { geistMono, inter, manrope } from "../fonts";
import "../globals.css";

export const dynamicParams = false;

export function generateStaticParams() {
  return locales.map((locale) => ({ locale }));
}

export const viewport: Viewport = {
  themeColor: [
    { media: "(prefers-color-scheme: light)", color: "#fafcfa" },
    { media: "(prefers-color-scheme: dark)", color: "#0d1514" },
  ],
  colorScheme: "light dark",
};

export async function generateMetadata({
  params,
}: {
  params: Promise<{ locale: string }>;
}): Promise<Metadata> {
  const { locale } = await params;
  if (!isLocale(locale)) return {};
  return localeMetadata(locale);
}

/**
 * Speculation rules: prerender the other language when the visitor shows intent (hover or
 * pointer down on the switch), so the full-page locale switch is instant. Browsers without
 * support ignore the script.
 */
function speculationRules(locale: string): string {
  const other = locales.filter((l) => l !== locale);
  return JSON.stringify({
    prerender: [
      {
        source: "document",
        where: { or: other.map((l) => ({ href_matches: `${BASE_PATH}/${l}/*` })) },
        eagerness: "moderate",
      },
    ],
  });
}

export default async function LocaleLayout({
  children,
  params,
}: {
  children: ReactNode;
  params: Promise<{ locale: string }>;
}) {
  const { locale } = await params;
  if (!isLocale(locale)) notFound();
  return (
    <html
      lang={locale}
      className={`${manrope.variable} ${inter.variable} ${geistMono.variable}`}
      suppressHydrationWarning
    >
      <head>
        <script dangerouslySetInnerHTML={{ __html: THEME_SCRIPT }} />
        <script
          type="speculationrules"
          dangerouslySetInnerHTML={{ __html: speculationRules(locale) }}
        />
      </head>
      <body className="min-h-dvh antialiased">{children}</body>
    </html>
  );
}
