import type { Locale } from "@/i18n/config";
import type { Dictionary } from "@/i18n";
import { fmt } from "@/i18n";
import { EXTENSION_SHOT, extensionInstall } from "@/lib/extension";
import {
  CONNECT_COMMANDS,
  EXTENSION_PRIVACY_PATH,
  INSTALL_COMMAND,
  LEGAL_PATHS,
  LINKS,
  MACOS_COMMANDS,
  VERSION,
  withBase,
} from "@/lib/site";
import { CopyCommand } from "./CopyCommand";
import { ExternalLink } from "./ExternalLink";
import { GitHubMark, Icon, type IconName } from "./icons";
import { LangSwitch } from "./LangSwitch";
import { MobileMenu } from "./MobileMenu";
import { HeroShot } from "./Shot";
import { ThemeToggle } from "./ThemeToggle";

interface Props {
  locale: Locale;
  t: Dictionary;
}

export const other = (locale: Locale): Locale => (locale === "es" ? "en" : "es");

export function Logo({
  alt,
  size = 36,
  className = "",
  lazy = false,
}: {
  alt: string;
  size?: number;
  className?: string;
  lazy?: boolean;
}) {
  return (
    <img
      src={withBase("/img/icons/logo.svg")}
      alt={alt}
      width={size}
      height={size}
      className={`shrink-0 ${className}`}
      decoding="async"
      loading={lazy ? "lazy" : undefined}
    />
  );
}

export function Nav({ locale, t }: Props) {
  const links: [string, string][] = [
    ["#demo", t.nav.demo],
    ["#features", t.nav.features],
    ["#privacy", t.nav.privacy],
    ["#gallery", t.nav.gallery],
    ["#extension", t.nav.extension],
    ["#faq", t.nav.faq],
  ];
  return (
    <header className="fixed inset-x-0 top-3 z-40 px-3">
      <nav
        aria-label={t.a11y.mainNav}
        className="relative mx-auto flex max-w-6xl items-center gap-2 rounded-full border border-line bg-surface/85 py-1.5 pr-1.5 pl-3 shadow-lg shadow-greenblack/5 backdrop-blur-md"
      >
        <a href="#top" className="mr-auto flex items-center gap-2 rounded-full pr-1 font-display text-lg font-bold md:gap-2.5 md:pr-2 md:text-xl">
          <Logo alt="" size={44} className="size-10 md:size-11" />
          Scrivano
        </a>
        <ul className="hidden items-center gap-1 lg:flex">
          {links.map(([href, label]) => (
            <li key={href}>
              <a href={href} className="inline-flex min-h-11 items-center rounded-full px-3 text-sm font-medium hover:bg-surface-2">
                {label}
              </a>
            </li>
          ))}
        </ul>
        <LangSwitch
          target={other(locale)}
          label={t.a11y.langSwitch}
          className="hidden min-h-11 items-center gap-1 rounded-full px-3 text-sm font-medium hover:bg-surface-2 lg:inline-flex"
        />
        <ThemeToggle toLight={t.a11y.themeToLight} toDark={t.a11y.themeToDark} toSystem={t.a11y.themeToSystem} />
        <a href="#download" aria-label={t.nav.install} className="btn btn-primary min-h-11 min-w-11 px-3 text-sm min-[400px]:px-4">
          <Icon name="download" size={16} />
          <span className="hidden min-[400px]:inline">{t.nav.install}</span>
        </a>
        <MobileMenu
          links={links}
          openLabel={t.a11y.openMenu}
          closeLabel={t.a11y.closeMenu}
          langTarget={other(locale)}
          langLabel={t.a11y.langSwitch}
        />
      </nav>
    </header>
  );
}

export function Hero({ locale, t }: Props) {
  const h = t.hero;
  return (
    <section id="top" aria-labelledby="hero-title" className="relative overflow-hidden pt-32 pb-16 sm:pt-40 sm:pb-24">
      <div
        aria-hidden="true"
        className="pointer-events-none absolute inset-0 -z-10 bg-[radial-gradient(60%_50%_at_15%_10%,rgb(155_223_89/0.22),transparent_70%),radial-gradient(50%_45%_at_90%_20%,rgb(69_227_160/0.18),transparent_70%)]"
      />
      <div className="container-page">
        <div className="mx-auto max-w-4xl text-center">
          <p className="kicker">{h.eyebrow}</p>
          <h1 id="hero-title" className="mt-4 text-5xl leading-[1.04] font-extrabold sm:text-6xl lg:text-7xl">
            <span className="block">{h.titleA}</span>
            <span className="block text-accent">{h.titleB}</span>
          </h1>
          <p className="mx-auto mt-6 max-w-2xl text-lg text-muted sm:text-xl">{h.lead}</p>
          <div className="mt-8 flex flex-wrap justify-center gap-3">
            <ExternalLink href={LINKS.snap} className="btn btn-primary" newTabLabel={t.a11y.externalSuffix}>
              <Icon name="package" size={18} />
              {h.ctaPrimary}
            </ExternalLink>
            <ExternalLink href={LINKS.repo} className="btn btn-secondary" newTabLabel={t.a11y.externalSuffix}>
              <GitHubMark size={18} />
              {h.ctaSecondary}
            </ExternalLink>
          </div>
          <VersionLine t={t} className="mt-3 justify-center" />
          <ul className="mt-6 flex flex-wrap justify-center gap-x-5 gap-y-2 text-sm text-muted">
            {h.facts.map((fact) => (
              <li key={fact} className="flex items-center gap-2">
                <Icon name="check" size={16} className="text-accent" />
                {fact}
              </li>
            ))}
          </ul>
        </div>
        <div className="relative mx-auto mt-14 max-w-5xl">
          <div aria-hidden="true" className="absolute -inset-6 -z-10 rounded-[2.5rem] bg-gradient-to-br from-lime/35 via-mint/15 to-transparent blur-2xl" />
          <div className="shot-frame">
            <HeroShot
              locale={locale}
              id="01-library-summary"
              alt={h.shotAlt}
              sizes="(min-width: 1088px) 1024px, 94vw"
            />
          </div>
        </div>
      </div>
    </section>
  );
}

const FEATURE_LAYOUT: { key: keyof Dictionary["features"]["items"]; icon: IconName; span: string }[] = [
  { key: "whisper", icon: "wave", span: "lg:col-span-4 lg:row-span-2" },
  { key: "dual", icon: "mic", span: "lg:col-span-2" },
  { key: "models", icon: "shield", span: "lg:col-span-2" },
  { key: "evidence", icon: "list", span: "lg:col-span-2" },
  { key: "ai", icon: "cpu", span: "lg:col-span-2" },
  { key: "ask", icon: "chat", span: "lg:col-span-2" },
  { key: "search", icon: "search", span: "lg:col-span-3" },
  { key: "export", icon: "file", span: "lg:col-span-3" },
  { key: "comfort", icon: "keyboard", span: "lg:col-span-6" },
];

export function Features({ t }: { t: Dictionary["features"] }) {
  return (
    <ul className="grid gap-4 sm:grid-cols-2 lg:grid-cols-6">
      {FEATURE_LAYOUT.map(({ key, icon, span }) => {
        const item = t.items[key];
        const isWhisper = key === "whisper";
        return (
          <li key={key} className={`${span} ${isWhisper ? "sm:col-span-2" : ""}`}>
              <article
                className={`reveal card flex h-full flex-col gap-3 p-6 ${
                  isWhisper ? "justify-between bg-gradient-to-br from-surface to-surface-2 sm:p-8" : ""
                }`}
              >
                <div>
                  <span className="inline-flex size-11 items-center justify-center rounded-2xl bg-surface-2 text-accent">
                    <Icon name={icon} size={22} />
                  </span>
                  <h3 className={`mt-4 font-bold ${isWhisper ? "text-2xl sm:text-3xl" : "text-xl"}`}>{item.title}</h3>
                  <p className="mt-2 text-muted">{item.body}</p>
                </div>
                {"stat" in item && (
                  <figure className="mt-6 rounded-2xl border border-line bg-bg p-5">
                    <p className="font-display text-3xl font-extrabold text-accent sm:text-4xl">{item.stat}</p>
                    <figcaption className="mt-2 text-sm text-muted">{item.statNote}</figcaption>
                  </figure>
                )}
              </article>
          </li>
        );
      })}
    </ul>
  );
}

const PRIVACY_ICONS: IconName[] = ["lock", "download", "cpu", "eyeOff"];

export function Privacy({ t }: { t: Dictionary["privacy"] }) {
  return (
    <ul className="grid gap-4 md:grid-cols-2">
      {t.points.map((point, i) => (
        <li key={point.title}>
            <div className="reveal h-full rounded-3xl border border-line bg-surface p-6 sm:p-8">
              <span className="inline-flex size-11 items-center justify-center rounded-2xl bg-surface-2 text-accent">
                <Icon name={PRIVACY_ICONS[i]} size={22} />
              </span>
              <h3 className="mt-4 text-xl font-bold">{point.title}</h3>
              <p className="mt-2 text-muted">{point.body}</p>
            </div>
        </li>
      ))}
    </ul>
  );
}

const EXTENSION_ICONS: IconName[] = ["user", "chat", "mic", "eyeOff"];

/** "Scrivano for Google Meet": what it does, how to install it, and the store button. */
export function Extension({ locale, t }: Props) {
  const e = t.extension;
  const install = extensionInstall();
  return (
    <div className="grid grid-cols-1 gap-8 lg:grid-cols-[minmax(0,6fr)_minmax(0,6fr)] lg:items-start">
      <div className="min-w-0">
        <ul className="grid gap-4 sm:grid-cols-2">
          {e.points.map((point, i) => (
            <li key={point.title} className="card p-5">
              <span className="inline-flex size-10 items-center justify-center rounded-2xl bg-surface-2 text-accent">
                <Icon name={EXTENSION_ICONS[i]} size={20} />
              </span>
              <h3 className="mt-3 text-lg font-bold">{point.title}</h3>
              <p className="mt-1 text-muted">{point.body}</p>
            </li>
          ))}
        </ul>
        <div className="card mt-6 p-6 sm:p-8">
          <h3 className="text-xl font-bold">{e.stepsTitle}</h3>
          <ol className="mt-4 grid list-decimal gap-3 pl-6 text-muted marker:font-bold marker:text-accent">
            {e.steps.map((step) => (
              <li key={step}>{step}</li>
            ))}
          </ol>
          <p className="mt-4 text-sm text-muted">{e.platform}</p>
          <div className="mt-6 flex flex-wrap items-center gap-3">
            {install.kind === "link" ? (
              <ExternalLink href={install.href} className="btn btn-primary" newTabLabel={t.a11y.externalSuffix}>
                <Icon name="globe" size={18} />
                {e.store}
              </ExternalLink>
            ) : (
              <button type="button" disabled className="btn btn-secondary cursor-not-allowed opacity-70" data-extension-soon="">
                <Icon name="globe" size={18} />
                {e.soon}
              </button>
            )}
            <a
              href={withBase(`/${locale}${EXTENSION_PRIVACY_PATH}`)}
              className="inline-flex min-h-11 items-center font-medium text-accent underline underline-offset-4"
            >
              {e.privacyLink}
            </a>
          </div>
          <p className="mt-6 flex gap-2 text-sm text-muted">
            <Icon name="shield" size={18} className="mt-0.5 shrink-0 text-accent" />
            <span>{e.consent}</span>
          </p>
        </div>
      </div>
      <figure className="overflow-hidden rounded-3xl border border-line bg-surface shadow-lg shadow-greenblack/5 lg:sticky lg:top-24">
        <img
          src={withBase(EXTENSION_SHOT.src1280)}
          srcSet={`${withBase(EXTENSION_SHOT.src640)} 640w, ${withBase(EXTENSION_SHOT.src1280)} 1280w`}
          sizes="(min-width: 1024px) 560px, 100vw"
          alt={e.shotAlt}
          width={EXTENSION_SHOT.width}
          height={EXTENSION_SHOT.height}
          loading="lazy"
          decoding="async"
          className="block h-auto w-full"
        />
      </figure>
    </div>
  );
}

/** "Versión 2.1.0 · Novedades" under a download button; the link opens the release notes. */
function VersionLine({ t, className }: { t: Props["t"]; className?: string }) {
  const d = t.download;
  return (
    <p className={`flex flex-wrap items-center gap-x-2 text-sm text-muted ${className ?? ""}`}>
      <span>{fmt(d.version, { version: VERSION })}</span>
      <span aria-hidden="true">·</span>
      <ExternalLink href={LINKS.releaseNotes} className="underline underline-offset-4 hover:text-accent" newTabLabel={t.a11y.externalSuffix}>
        {d.releaseNotes}
      </ExternalLink>
    </p>
  );
}

export function Download({ t }: Props) {
  const d = t.download;
  return (
    <div className="grid grid-cols-1 gap-8 lg:grid-cols-[minmax(0,7fr)_minmax(0,5fr)]">
      <div className="card min-w-0 p-6 sm:p-8">
        <div className="flex flex-wrap gap-3">
          <ExternalLink href={LINKS.snap} className="btn btn-primary" newTabLabel={t.a11y.externalSuffix}>
            <Icon name="package" size={18} />
            {d.snap}
          </ExternalLink>
          <ExternalLink href={LINKS.releases} className="btn btn-secondary" newTabLabel={t.a11y.externalSuffix}>
            <GitHubMark size={18} />
            {d.releases}
          </ExternalLink>
        </div>
        <VersionLine t={t} className="mt-3" />
        <h3 className="mt-8 flex items-center gap-2 font-semibold">
          <Icon name="terminal" size={18} className="text-accent" />
          {d.commandLabel}
        </h3>
        <div className="mt-3">
          <CopyCommand
            command={INSTALL_COMMAND}
            copy={d.copy}
            copied={d.copied}
            failed={d.copyFailed}
            label={fmt(d.copyLabel, { command: INSTALL_COMMAND })}
          />
        </div>
        <p className="mt-6 text-sm text-muted">{d.connectNote}</p>
        <div className="mt-3 grid grid-cols-1 gap-2">
          {CONNECT_COMMANDS.map((command) => (
            <CopyCommand
              key={command}
              command={command}
              copy={d.copy}
              copied={d.copied}
              failed={d.copyFailed}
              label={fmt(d.copyLabel, { command })}
            />
          ))}
        </div>
        <h3 className="mt-8 font-semibold">{d.macTitle}</h3>
        <p className="mt-2 text-sm text-muted">{d.macNote}</p>
        <div className="mt-3">
          <ExternalLink href={LINKS.macos} className="btn btn-secondary" newTabLabel={t.a11y.externalSuffix}>
            <Icon name="download" size={18} />
            {d.macButton}
          </ExternalLink>
        </div>
        <div className="mt-3 grid grid-cols-1 gap-2">
          {MACOS_COMMANDS.map((command) => (
            <CopyCommand
              key={command}
              command={command}
              copy={d.copy}
              copied={d.copied}
              failed={d.copyFailed}
              label={fmt(d.copyLabel, { command })}
            />
          ))}
        </div>
      </div>
      <div className="rounded-3xl border border-line bg-surface-2 p-6 sm:p-8">
        <h3 className="text-xl font-bold">{d.requirementsTitle}</h3>
        <ul className="mt-4 grid gap-3">
          {d.requirements.map((req) => (
            <li key={req} className="flex gap-3 text-muted">
              <Icon name="check" size={18} className="mt-0.5 shrink-0 text-accent" />
              <span>{req}</span>
            </li>
          ))}
        </ul>
      </div>
    </div>
  );
}

/** Site footer. `langPath` is the current page inside the locale, for the language switch. */
export function Footer({ locale, t, langPath = "/" }: Props & { langPath?: string }) {
  const f = t.footer;
  const links: [string, string, IconName | "github"][] = [
    [LINKS.repo, f.github, "github"],
    [LINKS.snap, f.snap, "package"],
    [LINKS.releases, f.releases, "download"],
    [LINKS.kofi, f.kofi, "coffee"],
  ];
  const legalLinks: [string, string][] = [
    [LEGAL_PATHS.privacy, t.legal.links.privacy],
    [LEGAL_PATHS.dataProcessing, t.legal.links.dataProcessing],
    [LEGAL_PATHS.cookies, t.legal.links.cookies],
    [LEGAL_PATHS.terms, t.legal.links.terms],
    [EXTENSION_PRIVACY_PATH, f.extensionPrivacy],
  ];
  return (
    <footer className="border-t border-line py-12">
      <div className="container-page grid gap-8 md:grid-cols-[minmax(0,1fr)_auto] md:items-start">
        <div>
          <p className="flex items-center gap-2 font-display text-lg font-bold">
            <Logo alt="" size={32} lazy />
            Scrivano
          </p>
          <p className="mt-3 max-w-md text-muted">{f.tagline}</p>
          <p className="mt-4 text-sm text-muted">
            {f.license} · {f.copyright} · {f.data}
          </p>
          <nav aria-label={t.legal.nav} className="mt-3">
            <ul className="flex flex-wrap gap-x-4 gap-y-1 text-sm text-muted">
              {legalLinks.map(([path, label]) => (
                <li key={path}>
                  <a
                    href={withBase(`/${locale}${path}`)}
                    className="inline-flex min-h-6 items-center underline underline-offset-4 hover:text-accent"
                  >
                    {label}
                  </a>
                </li>
              ))}
            </ul>
          </nav>
        </div>
        <nav aria-label={t.a11y.footerNav}>
          <ul className="grid gap-1 sm:grid-cols-2">
            {links.map(([href, label, icon]) => (
              <li key={href}>
                <ExternalLink
                  href={href}
                  newTabLabel={t.a11y.externalSuffix}
                  className="inline-flex min-h-11 items-center gap-2 rounded-full px-3 font-medium hover:bg-surface-2"
                >
                  {icon === "github" ? <GitHubMark size={18} /> : <Icon name={icon} size={18} />}
                  {label}
                </ExternalLink>
              </li>
            ))}
            <li>
              <LangSwitch
                target={other(locale)}
                label={t.a11y.langSwitch}
                path={langPath}
                className="inline-flex min-h-11 items-center gap-2 rounded-full px-3 font-medium hover:bg-surface-2"
              />
            </li>
          </ul>
        </nav>
      </div>
    </footer>
  );
}
