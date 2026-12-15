import type { Metadata, Viewport } from "next";
import type { ReactNode } from "react";
import { icons, languageAlternates } from "@/lib/metadata";
import { LOCALE_REDIRECT_SCRIPT } from "@/lib/locale-redirect";
import { SITE_URL, withBase } from "@/lib/site";
import { inter, manrope } from "../fonts";
import "../globals.css";

export const viewport: Viewport = { colorScheme: "light dark" };

export const metadata: Metadata = {
  title: "Scrivano",
  description:
    "Scrivano: graba, transcribe y escribe las notas de tus reuniones en Linux. Records, transcribes and writes your meeting notes on Linux.",
  alternates: { canonical: `${SITE_URL}/`, languages: languageAlternates },
  icons,
};

export default function RootRedirectLayout({ children }: { children: ReactNode }) {
  return (
    <html lang="es" className={`${manrope.variable} ${inter.variable}`}>
      <head>
        <script dangerouslySetInnerHTML={{ __html: LOCALE_REDIRECT_SCRIPT }} />
        <noscript>
          <meta httpEquiv="refresh" content={`0; url=${withBase("/es/")}`} />
        </noscript>
      </head>
      <body className="min-h-dvh antialiased">{children}</body>
    </html>
  );
}
