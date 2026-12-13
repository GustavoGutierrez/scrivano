import type { Locale } from "@/i18n/config";
import { SHOT_HEIGHT, SHOT_WIDTH, shotSources, type ShotId, type Theme } from "@/lib/shots";

interface ShotProps {
  locale: Locale;
  theme: Theme;
  id: ShotId;
  alt: string;
  sizes: string;
  className?: string;
  imgClassName?: string;
  eager?: boolean;
}

/** A real app screenshot as AVIF/WebP with a PNG fallback and explicit dimensions. */
export function Shot({ locale, theme, id, alt, sizes, className, imgClassName, eager }: ShotProps) {
  const src = shotSources(locale, theme, id);
  return (
    <picture className={className}>
      <source type="image/avif" srcSet={src.avif} sizes={sizes} />
      <source type="image/webp" srcSet={src.webp} sizes={sizes} />
      <img
        src={src.png}
        alt={alt}
        width={SHOT_WIDTH}
        height={SHOT_HEIGHT}
        loading={eager ? "eager" : "lazy"}
        decoding={eager ? "sync" : "async"}
        fetchPriority={eager ? "high" : "auto"}
        className={imgClassName ?? "block h-auto w-full"}
      />
    </picture>
  );
}

/**
 * Shows the screenshot that matches the active site theme. Both images are lazy, and
 * the hidden one is `display: none`, so browsers only download the visible one.
 */
export function ThemedShot(props: Omit<ShotProps, "theme" | "eager">) {
  return (
    <>
      <Shot {...props} theme="light" className={`only-light ${props.className ?? ""}`} />
      <Shot {...props} theme="dark" className={`only-dark ${props.className ?? ""}`} />
    </>
  );
}

/**
 * Above-the-fold screenshot: a single eager <picture> whose dark variant is picked by
 * the operating system's color scheme (one request, good for LCP).
 */
export function HeroShot({ locale, id, alt, sizes }: Pick<ShotProps, "locale" | "id" | "alt" | "sizes">) {
  const light = shotSources(locale, "light", id);
  const dark = shotSources(locale, "dark", id);
  const darkMq = "(prefers-color-scheme: dark)";
  return (
    <picture>
      <source media={darkMq} type="image/avif" srcSet={dark.avif} sizes={sizes} />
      <source media={darkMq} type="image/webp" srcSet={dark.webp} sizes={sizes} />
      <source type="image/avif" srcSet={light.avif} sizes={sizes} />
      <source type="image/webp" srcSet={light.webp} sizes={sizes} />
      <img
        src={light.png}
        alt={alt}
        width={SHOT_WIDTH}
        height={SHOT_HEIGHT}
        loading="eager"
        fetchPriority="high"
        className="block h-auto w-full"
      />
    </picture>
  );
}
