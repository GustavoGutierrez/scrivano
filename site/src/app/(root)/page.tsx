import { withBase } from "@/lib/site";

/** Language chooser shown only for an instant (or without JavaScript). */
export default function RootPage() {
  return (
    <main className="container-page flex min-h-dvh flex-col items-center justify-center gap-6 text-center">
      <h1 className="text-3xl font-bold">Scrivano</h1>
      <ul className="flex gap-4">
        <li>
          <a className="btn btn-primary" href={withBase("/es/")} hrefLang="es">
            Español
          </a>
        </li>
        <li>
          <a className="btn btn-secondary" href={withBase("/en/")} hrefLang="en" lang="en">
            English
          </a>
        </li>
      </ul>
    </main>
  );
}
