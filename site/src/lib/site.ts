/** Site-wide constants. Every external URL the page may link to lives here. */
export const BASE_PATH = "/scrivano";
export const ORIGIN = "https://gustavogutierrez.github.io";
export const SITE_URL = `${ORIGIN}${BASE_PATH}`;

/** Current release. The release bump updates it; the page shows it by the download buttons. */
export const VERSION = "2.1.0";

export const LINKS = {
  repo: "https://github.com/GustavoGutierrez/scrivano",
  releases: "https://github.com/GustavoGutierrez/scrivano/releases",
  macos: "https://github.com/GustavoGutierrez/scrivano/releases/latest/download/scrivano-macos-arm64",
  snap: "https://snapcraft.io/scrivano",
  releaseNotes: `https://github.com/GustavoGutierrez/scrivano/releases/tag/v${VERSION}`,
  kofi: "https://ko-fi.com/gustavogutierrezmercado",
} as const;

/** External URLs used only by secondary pages (the extension privacy policy). */
export const SUPPORT_LINKS = {
  issues: "https://github.com/GustavoGutierrez/scrivano/issues",
} as const;

/** The only external URLs allowed anywhere on the site (checked by the e2e tests). */
export const ALLOWED_EXTERNAL_URLS: readonly string[] = [
  ...Object.values(LINKS),
  ...Object.values(SUPPORT_LINKS),
];

/** Path (inside a locale) of the privacy policy of the "Scrivano for Google Meet" extension. */
export const EXTENSION_PRIVACY_PATH = "/extension/privacy/";

export const INSTALL_COMMAND = "sudo snap install scrivano";
export const CONNECT_COMMANDS = [
  "sudo snap connect scrivano:audio-record",
  "sudo snap connect scrivano:pulseaudio",
] as const;

/** Commands to run the macOS binary once downloaded (it is not signed or notarized). */
export const MACOS_COMMANDS = [
  "brew install pulseaudio && brew services start pulseaudio",
  "xattr -d com.apple.quarantine scrivano-macos-arm64 && chmod +x scrivano-macos-arm64",
  "./scrivano-macos-arm64",
] as const;

/** Prefixes a site path with the GitHub Pages base path. */
export function withBase(path: string): string {
  return `${BASE_PATH}${path.startsWith("/") ? path : `/${path}`}`;
}
