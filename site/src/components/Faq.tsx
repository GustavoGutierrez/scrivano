"use client";

import * as Accordion from "@radix-ui/react-accordion";
import type { Dictionary } from "@/i18n";
import { Icon } from "./icons";

export function Faq({ items }: { items: Dictionary["faq"]["items"] }) {
  return (
    <Accordion.Root type="single" collapsible className="divide-y divide-line rounded-3xl border border-line bg-surface">
      {items.map((item, i) => (
        <Accordion.Item key={item.q} value={`q${i}`}>
          <Accordion.Header asChild>
            <h3>
              <Accordion.Trigger className="group flex min-h-16 w-full items-center justify-between gap-4 px-6 py-4 text-left font-display text-lg font-semibold">
                {item.q}
                <Icon
                  name="down"
                  className="shrink-0 text-accent transition-transform duration-200 group-data-[state=open]:rotate-180"
                />
              </Accordion.Trigger>
            </h3>
          </Accordion.Header>
          <Accordion.Content className="px-6 pb-6 text-muted">
            <p className="max-w-prose">{item.a}</p>
          </Accordion.Content>
        </Accordion.Item>
      ))}
    </Accordion.Root>
  );
}
