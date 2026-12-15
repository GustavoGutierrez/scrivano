import { EXTENSION_PUBLISHED, EXTENSION_STORE_URL } from "./site";

/** What the extension's install button is: a store link once published, else "coming soon". */
export type ExtensionInstall = { kind: "link"; href: string } | { kind: "soon" };

export function extensionInstall(published: boolean = EXTENSION_PUBLISHED): ExtensionInstall {
  return published ? { kind: "link", href: EXTENSION_STORE_URL } : { kind: "soon" };
}

/** The screenshot of Ajustes → Sistema → Integración con el navegador (served from public/). */
export const EXTENSION_SHOT = {
  src640: "/extension/browser-integration-640.webp",
  src1280: "/extension/browser-integration-1280.webp",
  width: 1280,
  height: 800,
} as const;
