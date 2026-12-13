import localFont from "next/font/local";

// Self-hosted (see src/fonts/LICENSES.md): no requests to Google Fonts at runtime.
export const manrope = localFont({
  src: "../fonts/manrope-latin-wght-normal.woff2",
  weight: "200 800",
  display: "swap",
  variable: "--font-manrope",
});

export const inter = localFont({
  src: "../fonts/inter-latin-wght-normal.woff2",
  weight: "100 900",
  display: "swap",
  variable: "--font-inter",
});

export const geistMono = localFont({
  src: "../fonts/GeistMono-Regular.woff2",
  weight: "400",
  display: "swap",
  variable: "--font-geist-mono",
  preload: false,
});
