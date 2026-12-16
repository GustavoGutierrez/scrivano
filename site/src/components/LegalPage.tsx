import type { ReactNode } from "react";
import { ExternalLink } from "@/components/ExternalLink";
import { LangSwitch } from "@/components/LangSwitch";
import { Footer, Logo, other } from "@/components/sections";
import { ThemeToggle } from "@/components/ThemeToggle";
import type { Dictionary } from "@/i18n";
import type { Locale } from "@/i18n/config";
import type { PolicySection } from "@/i18n/es";
import { LEGAL_CONTROLLER, LEGAL_EFFECTIVE_DATE, SUPPORT_LINKS, withBase } from "@/lib/site";

/** The copy of one legal page (the extension privacy policy and the site's legal pages). */
export interface LegalDoc {
  kicker: string;
  title: string;
  product: string;
  effective: string;
  effectiveDate: string;
  /** ISO date of `effectiveDate`; defaults to LEGAL_EFFECTIVE_DATE. */
  effectiveDateIso?: string;
  summaryTitle: string;
  summary: string;
  sections: readonly PolicySection[];
  contactTitle: string;
  contact: string;
  backHome: string;
}

const LINK = "font-medium text-accent underline underline-offset-4";

/** A link from a policy section: internal paths are inside the current locale. */
function SectionLink({ href, label, locale, t }: { href: string; label: string; locale: Locale; t: Dictionary }) {
  if (href.startsWith("/")) {
    return (
      <a href={withBase(`/${locale}${href}`)} className={LINK}>
        {label}
      </a>
    );
  }
  return (
    <ExternalLink href={href} newTabLabel={t.a11y.externalSuffix} className={LINK}>
      {label}
    </ExternalLink>
  );
}

/** Who the Responsable del Tratamiento is and how to reach them (from `LEGAL_CONTROLLER`). */
function Controller({ t }: { t: Dictionary }) {
  const c = t.legal.controller;
  const rows: [string, ReactNode][] = [
    [c.name, `${LEGAL_CONTROLLER.name} (${c.nature})`],
    [c.city, LEGAL_CONTROLLER.city],
    [
      c.issues,
      <ExternalLink key="issues" href={LEGAL_CONTROLLER.issues} newTabLabel={t.a11y.externalSuffix} className={LINK}>
        github.com/GustavoGutierrez/scrivano/issues
      </ExternalLink>,
    ],
    [
      c.linkedin,
      <ExternalLink key="linkedin" href={LEGAL_CONTROLLER.linkedin} newTabLabel={t.a11y.externalSuffix} className={LINK}>
        linkedin.com/in/gustavo-gutierrez-mercado
      </ExternalLink>,
    ],
  ];
  return (
    <dl className="mt-4 grid gap-x-6 gap-y-2 rounded-2xl border border-line bg-surface p-5 sm:grid-cols-[auto_minmax(0,1fr)]">
      {rows.map(([label, value]) => (
        <div key={label} className="contents">
          <dt className="font-semibold">{label}</dt>
          <dd className="text-muted">{value}</dd>
        </div>
      ))}
    </dl>
  );
}

/**
 * A legal page: header with the language switch and theme toggle, the policy (summary,
 * sections, contact) and the footer. `path` is the page inside the locale. With
 * `controller`, the contact block identifies the Responsable del Tratamiento.
 */
export function LegalPage({
  locale,
  t,
  doc,
  path,
  controller = false,
}: {
  locale: Locale;
  t: Dictionary;
  doc: LegalDoc;
  path: string;
  controller?: boolean;
}) {
  return (
    <>
      <a
        href="#main"
        className="sr-only z-50 rounded-full bg-accent-bg px-5 py-3 font-semibold text-accent-fg focus:not-sr-only focus:fixed focus:top-4 focus:left-4"
      >
        {t.a11y.skip}
      </a>
      <header className="px-3 pt-3">
        <nav
          aria-label={t.a11y.mainNav}
          className="mx-auto flex max-w-6xl items-center gap-2 rounded-full border border-line bg-surface py-1.5 pr-1.5 pl-3"
        >
          <a
            href={withBase(`/${locale}/`)}
            className="mr-auto flex items-center gap-2 rounded-full pr-2 font-display text-lg font-bold md:text-xl"
          >
            <Logo alt="" size={44} className="size-10 md:size-11" />
            Scrivano
          </a>
          <LangSwitch
            target={other(locale)}
            label={t.a11y.langSwitch}
            path={path}
            className="inline-flex min-h-11 items-center gap-1 rounded-full px-3 text-sm font-medium hover:bg-surface-2"
          />
          <ThemeToggle toLight={t.a11y.themeToLight} toDark={t.a11y.themeToDark} toSystem={t.a11y.themeToSystem} />
        </nav>
      </header>

      <main id="main" tabIndex={-1} className="outline-none">
        <article aria-labelledby="policy-title" className="container-page max-w-3xl py-16 sm:py-20">
          <p className="kicker">{doc.kicker}</p>
          <h1 id="policy-title" className="mt-3 text-4xl font-extrabold sm:text-5xl">
            {doc.title}
          </h1>
          <p className="mt-4 text-lg text-muted">{doc.product}</p>
          <p className="mt-2 text-muted">
            {doc.effective} <time dateTime={doc.effectiveDateIso ?? LEGAL_EFFECTIVE_DATE}>{doc.effectiveDate}</time>
          </p>

          <div className="mt-10 rounded-3xl border border-line bg-surface-2 p-6 sm:p-8">
            <p className="text-xl font-bold">{doc.summaryTitle}</p>
            <p className="mt-2">{doc.summary}</p>
          </div>

          {doc.sections.map((section) => (
            <section key={section.id} id={section.id} aria-labelledby={`${section.id}-title`} className="mt-12">
              <h2 id={`${section.id}-title`} className="border-b border-line pb-2 text-2xl font-bold">
                {section.title}
              </h2>
              {section.body.map((text) => (
                <p key={text} className="mt-4 text-muted">
                  {text}
                </p>
              ))}
              {section.controller && <Controller t={t} />}
              {section.items && (
                <ul className="mt-4 list-disc space-y-2 pl-6 text-muted marker:text-accent">
                  {section.items.map((item) => (
                    <li key={item.code ?? item.text}>
                      {item.code && (
                        <>
                          <code className="rounded bg-surface-2 px-1.5 py-0.5 font-mono text-sm text-fg">
                            {item.code}
                          </code>
                          {": "}
                        </>
                      )}
                      {item.text}
                    </li>
                  ))}
                </ul>
              )}
              {section.after?.map((text) => (
                <p key={text} className="mt-4 text-muted">
                  {text}
                </p>
              ))}
              {section.links && (
                <ul className="mt-4 space-y-2">
                  {section.links.map((link) => (
                    <li key={link.href}>
                      <SectionLink href={link.href} label={link.label} locale={locale} t={t} />
                    </li>
                  ))}
                </ul>
              )}
            </section>
          ))}

          <section id="contact" aria-labelledby="contact-title" className="mt-12">
            <h2 id="contact-title" className="border-b border-line pb-2 text-2xl font-bold">
              {doc.contactTitle}
            </h2>
            {controller ? (
              <>
                <p className="mt-4 text-muted">{doc.contact}</p>
                <Controller t={t} />
              </>
            ) : (
              <p className="mt-4 text-muted">
                {doc.contact}{" "}
                <ExternalLink href={SUPPORT_LINKS.issues} newTabLabel={t.a11y.externalSuffix} className={LINK}>
                  github.com/GustavoGutierrez/scrivano/issues
                </ExternalLink>
              </p>
            )}
          </section>

          <p className="mt-14">
            <a href={withBase(`/${locale}/`)} className="btn btn-secondary">
              {doc.backHome}
            </a>
          </p>
        </article>
      </main>
      <Footer locale={locale} t={t} langPath={path} />
    </>
  );
}
