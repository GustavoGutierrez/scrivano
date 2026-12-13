import type { ReactNode } from "react";

/** External link that opens in a new tab and says so to screen readers. */
export function ExternalLink({
  href,
  children,
  className,
  newTabLabel,
}: {
  href: string;
  children: ReactNode;
  className?: string;
  newTabLabel: string;
}) {
  return (
    <a href={href} className={className} target="_blank" rel="noopener noreferrer">
      {children}
      <span className="sr-only"> {newTabLabel}</span>
    </a>
  );
}
