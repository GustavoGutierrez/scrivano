import { notFound } from "next/navigation";
import { BackToTop } from "@/components/BackToTop";
import { Calculator } from "@/components/Calculator";
import { Demo } from "@/components/Demo";
import { Faq } from "@/components/Faq";
import { Flow } from "@/components/Flow";
import { Gallery } from "@/components/Gallery";
import { Section } from "@/components/Section";
import { Download, Extension, Features, Footer, Hero, Nav, Privacy } from "@/components/sections";
import { getDictionary } from "@/i18n";
import { isLocale } from "@/i18n/config";

export default async function LandingPage({ params }: { params: Promise<{ locale: string }> }) {
  const { locale } = await params;
  if (!isLocale(locale)) notFound();
  const t = getDictionary(locale);

  return (
    <>
      <a
        href="#main"
        className="sr-only z-50 rounded-full bg-accent-bg px-5 py-3 font-semibold text-accent-fg focus:not-sr-only focus:fixed focus:top-4 focus:left-4"
      >
        {t.a11y.skip}
      </a>
      <Nav locale={locale} t={t} />
      <main id="main" tabIndex={-1} className="outline-none">
        <Hero locale={locale} t={t} />

        <Section id="demo" kicker={t.demo.kicker} title={t.demo.title} lead={t.demo.lead} className="bg-surface-2/60">
          <Demo locale={locale} t={t.demo} shots={t.shots} />
        </Section>

        <Section id="features" kicker={t.features.kicker} title={t.features.title} lead={t.features.lead}>
          <Features t={t.features} />
        </Section>

        <Section id="how" kicker={t.flow.kicker} title={t.flow.title} className="bg-surface-2/60">
          <Flow locale={locale} t={t.flow} shots={t.shots} />
        </Section>

        <Section id="productivity" kicker={t.calculator.kicker} title={t.calculator.title} lead={t.calculator.lead}>
          <Calculator locale={locale} t={t.calculator} />
        </Section>

        <div data-theme="dark" className="bg-charcoal text-fg">
          <Section id="privacy" kicker={t.privacy.kicker} title={t.privacy.title} lead={t.privacy.lead}>
            <Privacy t={t.privacy} />
          </Section>
        </div>

        <Section id="gallery" kicker={t.gallery.kicker} title={t.gallery.title} lead={t.gallery.lead}>
          <Gallery locale={locale} t={t.gallery} shots={t.shots} />
        </Section>

        <Section id="download" kicker={t.download.kicker} title={t.download.title} lead={t.download.lead} className="bg-surface-2/60">
          <Download locale={locale} t={t} />
        </Section>

        <Section id="extension" kicker={t.extension.kicker} title={t.extension.title} lead={t.extension.lead}>
          <Extension locale={locale} t={t} />
        </Section>

        <Section id="faq" kicker={t.faq.kicker} title={t.faq.title}>
          <Faq items={t.faq.items} />
        </Section>
      </main>
      <Footer locale={locale} t={t} />
      <BackToTop label={t.a11y.backToTop} />
    </>
  );
}
