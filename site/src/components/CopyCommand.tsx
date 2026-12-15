"use client";

import { useEffect, useRef, useState } from "react";
import { Icon } from "./icons";

type Status = "idle" | "copied" | "failed";

/**
 * Copies with the async Clipboard API. Where it is missing or refused (insecure context,
 * permissions), the command text is selected and the legacy copy command is tried; if that
 * fails too the selection stays, so Ctrl+C still works.
 */
function copyFallback(node: HTMLElement | null, text: string): boolean {
  if (!node) return false;
  const range = document.createRange();
  range.selectNodeContents(node);
  const selection = window.getSelection();
  selection?.removeAllRanges();
  selection?.addRange(range);
  try {
    return document.execCommand("copy") && selection?.toString().includes(text) === true;
  } catch {
    return false;
  }
}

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
  const text = useRef<HTMLSpanElement>(null);
  useEffect(() => () => window.clearTimeout(timer.current), []);

  async function onCopy() {
    let ok = false;
    try {
      if (!navigator.clipboard) throw new Error("Clipboard API unavailable");
      await navigator.clipboard.writeText(command);
      ok = true;
    } catch {
      ok = copyFallback(text.current, command);
    }
    setStatus(ok ? "copied" : "failed");
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setStatus("idle"), 2500);
  }

  return (
    // The focus ring sits on green-black here, so it uses lime in both themes (≥ 3:1).
    <div className="flex items-center gap-2 rounded-2xl border border-line bg-greenblack py-2 pr-2 pl-4 text-warm [--ring:#9bdf59]">
      <code className="min-w-0 flex-1 font-mono text-sm break-words sm:text-base">
        <span aria-hidden="true" className="mr-2 select-none text-lime">
          $
        </span>
        <span ref={text}>{command}</span>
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
