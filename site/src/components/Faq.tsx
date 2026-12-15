import type { Dictionary } from "@/i18n";
import { Icon } from "./icons";

/**
 * Exclusive accordion built on native <details>: the shared `name` keeps one answer open
 * at a time, it works without JavaScript, and find-in-page opens the matching answer.
 */
export function Faq({ items }: { items: Dictionary["faq"]["items"] }) {
  return (
    <div className="divide-y divide-line rounded-3xl border border-line bg-surface">
      {items.map((item) => (
        <details key={item.q} name="faq" className="faq-item group">
          <summary className="flex min-h-16 w-full items-center justify-between gap-4 rounded-3xl px-6 py-4 text-left">
            <h3 className="font-display text-lg font-semibold">{item.q}</h3>
            <Icon
              name="down"
              className="shrink-0 text-accent transition-transform duration-200 group-open:rotate-180"
            />
          </summary>
          <div className="px-6 pb-6 text-muted">
            <p className="max-w-prose">{item.a}</p>
          </div>
        </details>
      ))}
    </div>
  );
}
