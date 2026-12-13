"use client";

import { useEffect, useRef, useState } from "react";
import { Icon } from "./icons";

type Status = "idle" | "copied" | "failed";

/** A shell command with a copy button; the result is announced to screen readers. */
export function CopyCommand({
  command,
  copy,
  copied,
  failed,
  label,
}: {
  command: string;
  copy: string;
  copied: string;
  failed: string;
  label: string;
}) {
  const [status, setStatus] = useState<Status>("idle");
  const timer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(timer.current), []);

  async function onCopy() {
    try {
      await navigator.clipboard.writeText(command);
      setStatus("copied");
    } catch {
      setStatus("failed");
    }
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setStatus("idle"), 2500);
  }

  return (
    <div className="flex items-center gap-2 rounded-2xl border border-line bg-greenblack py-2 pr-2 pl-4 text-warm">
      <code className="min-w-0 flex-1 font-mono text-sm break-words sm:text-base">
        <span aria-hidden="true" className="mr-2 select-none text-lime">
          $
        </span>
        {command}
      </code>
      <button
        type="button"
        onClick={onCopy}
        aria-label={label}
        className="inline-flex min-h-11 shrink-0 items-center gap-2 rounded-xl bg-charcoal px-3 text-sm font-semibold text-warm hover:bg-forest"
      >
        <Icon name={status === "copied" ? "check" : "copy"} size={18} />
        <span aria-hidden="true">{status === "copied" ? copied : status === "failed" ? failed : copy}</span>
      </button>
      <span role="status" className="sr-only">
        {status === "copied" ? copied : status === "failed" ? failed : ""}
      </span>
    </div>
  );
}
