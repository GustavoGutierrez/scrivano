/** Site-wide constants. Every external URL the page may link to lives here. */
export const BASE_PATH = "/scrivano";
export const ORIGIN = "https://gustavogutierrez.github.io";
export const SITE_URL = `${ORIGIN}${BASE_PATH}`;

export const LINKS = {
  repo: "https://github.com/GustavoGutierrez/scrivano",
  releases: "https://github.com/GustavoGutierrez/scrivano/releases",
  snap: "https://snapcraft.io/scrivano",
  kofi: "https://ko-fi.com/gustavogutierrezmercado",
} as const;

/** The only external URLs allowed anywhere on the site (checked by the e2e tests). */
export const ALLOWED_EXTERNAL_URLS: readonly string[] = Object.values(LINKS);

export const INSTALL_COMMAND = "sudo snap install scrivano";
export const CONNECT_COMMANDS = [
  "sudo snap connect scrivano:audio-record",
  "sudo snap connect scrivano:pulseaudio",
] as const;

export const VERSION = "2.0.1";

/** Prefixes a site path with the GitHub Pages base path. */
export function withBase(path: string): string {
  return `${BASE_PATH}${path.startsWith("/") ? path : `/${path}`}`;
}
