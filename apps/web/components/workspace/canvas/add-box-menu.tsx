"use client";

import type { BoxKind } from "@failcraft/sim-flashsale-ui";
import { boxKinds, CATALOGUE } from "@failcraft/sim-flashsale-ui";
import { useEffect } from "react";
import {
  CommandDialog,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command";
import { useWorkspace } from "@/components/workspace/workspace-provider";
import { params } from "@/lib/workspace/load";

const CATEGORIES = ["Traffic", "Edge", "Services", "Data", "Kubernetes"] as const;

/** Search-and-pick dialog for a new smart box. Ctrl+K / ⌘K opens it from anywhere but another dialog. */
export function AddBoxMenu({
  open,
  onOpenChange,
  onAdd,
}: {
  open: boolean;
  onOpenChange(open: boolean): void;
  onAdd(kind: BoxKind): void;
}) {
  const present = useWorkspace((s) => params(s.doc).design.boxes.map((b) => b.kind));
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key.toLowerCase() === "k" && (e.metaKey || e.ctrlKey)) {
        e.preventDefault();
        // Another dialog (share, designs) owns the keyboard while it is open.
        if (document.querySelector('[role="dialog"]')) return;
        onOpenChange(true);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onOpenChange]);

  const kinds = boxKinds();
  return (
    <CommandDialog
      open={open}
      onOpenChange={onOpenChange}
      title="Add smart box"
      description="Search for a smart box to add to the diagram."
    >
      <CommandInput placeholder="Search smart boxes…" />
      <CommandList>
        <CommandEmpty>No smart box matches.</CommandEmpty>
        {CATEGORIES.map((category) => {
          const inGroup = kinds.filter((k) => CATALOGUE[k].category === category);
          if (inGroup.length === 0) return null;
          return (
            <CommandGroup key={category} heading={category}>
              {inGroup.map((kind) => {
                const { label, icon } = CATALOGUE[kind];
                const disabled = CATALOGUE[kind].single && present.includes(kind);
                return (
                  <CommandItem
                    key={kind}
                    value={`${label} ${category}`}
                    disabled={disabled}
                    onSelect={() => {
                      onAdd(kind);
                      onOpenChange(false);
                    }}
                  >
                    <span
                      aria-hidden="true"
                      className="grid size-7 flex-none place-items-center rounded-[7px] bg-gray-100 font-mono text-[13px] text-gray-900 shadow-[var(--line)]"
                    >
                      {icon}
                    </span>
                    {label}
                    {disabled && (
                      <span className="ml-auto text-xs text-gray-700">
                        Only one {label.toLowerCase()} box per design
                      </span>
                    )}
                  </CommandItem>
                );
              })}
            </CommandGroup>
          );
        })}
      </CommandList>
    </CommandDialog>
  );
}
