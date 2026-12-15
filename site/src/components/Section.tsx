import type { ReactNode } from "react";

/**
 * A landmark section with a kicker, a heading (h2) and an optional lead paragraph.
 * `deferred` sections (well below the fold) skip rendering until they near the viewport.
 */
export function Section({
  id,
  kicker,
  title,
  lead,
  children,
  className = "",
  deferred = false,
}: {
  id: string;
  kicker: string;
  title: string;
  lead?: string;
  children: ReactNode;
  className?: string;
  deferred?: boolean;
}) {
  return (
    <section id={id} aria-labelledby={`${id}-title`} className={`py-20 sm:py-28 ${deferred ? "defer-render" : ""} ${className}`}>
      <div className="container-page">
        <div className="mb-12 max-w-3xl">
          <p className="kicker">{kicker}</p>
          <h2 id={`${id}-title`} className="mt-3 text-3xl font-extrabold sm:text-5xl">
            {title}
          </h2>
          {lead && <p className="mt-4 text-lg text-muted">{lead}</p>}
        </div>
        {children}
      </div>
    </section>
  );
}
