import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { ExternalLink } from "@/components/ExternalLink";
import { LangSwitch } from "@/components/LangSwitch";
import { Footer, Logo, other } from "@/components/sections";
import { ThemeToggle } from "@/components/ThemeToggle";
import { getDictionary } from "@/i18n";
import { isLocale } from "@/i18n/config";
import { extensionPrivacyMetadata } from "@/lib/metadata";
import { EXTENSION_PRIVACY_PATH, SUPPORT_LINKS, withBase } from "@/lib/site";

/** ISO form of the effective date shown on the page (machine-readable `<time>`). */
const EFFECTIVE_DATE = "2026-12-15";

export async function generateMetadata({
  params,
}: {
  params: Promise<{ locale: string }>;
}): Promise<Metadata> {
  const { locale } = await params;
  if (!isLocale(locale)) return {};
  return extensionPrivacyMetadata(locale);
}

/** Privacy policy of the "Scrivano for Google Meet" Chrome extension (Chrome Web Store link). */
export default async function ExtensionPrivacyPage({
  params,
}: {
  params: Promise<{ locale: string }>;
}) {
  const { locale } = await params;
  if (!isLocale(locale)) notFound();
  const t = getDictionary(locale);
  const p = t.extensionPrivacy;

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
            path={EXTENSION_PRIVACY_PATH}
            className="inline-flex min-h-11 items-center gap-1 rounded-full px-3 text-sm font-medium hover:bg-surface-2"
          />
          <ThemeToggle toLight={t.a11y.themeToLight} toDark={t.a11y.themeToDark} toSystem={t.a11y.themeToSystem} />
        </nav>
      </header>

      <main id="main" tabIndex={-1} className="outline-none">
        <article aria-labelledby="policy-title" className="container-page max-w-3xl py-16 sm:py-20">
          <p className="kicker">{p.kicker}</p>
          <h1 id="policy-title" className="mt-3 text-4xl font-extrabold sm:text-5xl">
            {p.title}
          </h1>
          <p className="mt-4 text-lg text-muted">{p.product}</p>
          <p className="mt-2 text-muted">
            {p.effective} <time dateTime={EFFECTIVE_DATE}>{p.effectiveDate}</time>
          </p>

          <div className="mt-10 rounded-3xl border border-line bg-surface-2 p-6 sm:p-8">
            <p className="text-xl font-bold">{p.summaryTitle}</p>
            <p className="mt-2">{p.summary}</p>
          </div>

          {p.sections.map((section) => (
            <section key={section.id} id={section.id} aria-labelledby={`${section.id}-title`} className="mt-12">
              <h2 id={`${section.id}-title`} className="border-b border-line pb-2 text-2xl font-bold">
                {section.title}
              </h2>
              {section.body.map((text) => (
                <p key={text} className="mt-4 text-muted">
                  {text}
                </p>
              ))}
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
            </section>
          ))}

          <section id="contact" aria-labelledby="contact-title" className="mt-12">
            <h2 id="contact-title" className="border-b border-line pb-2 text-2xl font-bold">
              {p.contactTitle}
            </h2>
            <p className="mt-4 text-muted">
              {p.contact}{" "}
              <ExternalLink
                href={SUPPORT_LINKS.issues}
                newTabLabel={t.a11y.externalSuffix}
                className="font-medium text-accent underline underline-offset-4"
              >
                github.com/GustavoGutierrez/scrivano/issues
              </ExternalLink>
            </p>
          </section>

          <p className="mt-14">
            <a href={withBase(`/${locale}/`)} className="btn btn-secondary">
              {p.backHome}
            </a>
          </p>
        </article>
      </main>
      <Footer locale={locale} t={t} langPath={EXTENSION_PRIVACY_PATH} />
    </>
  );
}
