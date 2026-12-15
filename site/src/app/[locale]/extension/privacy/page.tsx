import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { LegalPage } from "@/components/LegalPage";
import { getDictionary } from "@/i18n";
import { isLocale } from "@/i18n/config";
import { extensionPrivacyMetadata } from "@/lib/metadata";
import { EXTENSION_PRIVACY_PATH } from "@/lib/site";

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
  return <LegalPage locale={locale} t={t} doc={t.extensionPrivacy} path={EXTENSION_PRIVACY_PATH} />;
}
