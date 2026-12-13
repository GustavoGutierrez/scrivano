import type { Locale } from "@/i18n/config";
import { withBase } from "./site";

export const SHOT_IDS = [
  "01-library-summary",
  "02-recording",
  "03-transcript-search",
  "04-tasks",
  "05-ask-this-meeting",
  "06-settings-transcription",
  "07-settings-ai",
  "08-onboarding-model",
] as const;

export type ShotId = (typeof SHOT_IDS)[number];
export type Theme = "light" | "dark";

/** Every screenshot is captured at 1440×900. */
export const SHOT_WIDTH = 1440;
export const SHOT_HEIGHT = 900;
export const SHOT_WIDTHS = [640, 960, 1440] as const;

export interface ShotSources {
  avif: string;
  webp: string;
  png: string;
}

export function shotSources(locale: Locale, theme: Theme, id: ShotId): ShotSources {
  const base = withBase(`/img/shots/${locale}/${theme}/${id}`);
  const set = (ext: string) => SHOT_WIDTHS.map((w) => `${base}-${w}.${ext} ${w}w`).join(", ");
  return { avif: set("avif"), webp: set("webp"), png: `${base}.png` };
}
