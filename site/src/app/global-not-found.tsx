import type { Metadata, Viewport } from "next";
import { withBase } from "@/lib/site";
import { inter, manrope } from "./fonts";
import "./globals.css";

export const viewport: Viewport = { colorScheme: "light dark" };

export const metadata: Metadata = {
  title: "404 · Scrivano",
  robots: { index: false },
};

/** Served by GitHub Pages as 404.html for any unknown path. Bilingual on purpose. */
export default function GlobalNotFound() {
  return (
    <html lang="es" className={`${manrope.variable} ${inter.variable}`}>
      <body className="min-h-dvh antialiased">
        <main className="container-page flex min-h-dvh flex-col items-center justify-center gap-4 text-center">
          <p className="kicker">404</p>
          <h1 className="text-3xl font-bold">Página no encontrada</h1>
          <p lang="en" className="text-muted">
            Page not found
          </p>
          <ul className="mt-2 flex gap-4">
            <li>
              <a className="btn btn-primary" href={withBase("/es/")} hrefLang="es">
                Ir al inicio
              </a>
            </li>
            <li>
              <a className="btn btn-secondary" href={withBase("/en/")} hrefLang="en" lang="en">
                Go to the home page
              </a>
            </li>
          </ul>
        </main>
      </body>
    </html>
  );
}
