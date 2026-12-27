"use client";

import { PRESETS, SIM_ID } from "@failcraft/sim-flashsale-ui";
import { ChevronDown } from "lucide-react";
import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { useWorkspace } from "@/components/workspace/workspace-provider";
import type { FragmentState } from "@/lib/workspace/fragment";
import { type DesignRecord, recentDesigns } from "@/lib/workspace/storage";
import { relativeTime } from "@/lib/workspace/time";

const Slash = () => (
  <span aria-hidden="true" className="mx-0.5 text-[22px] font-light text-gray-500">
    /
  </span>
);

/** Portals into the top bar's slot, which the layout renders, so it appears once the page has mounted. */
export function Breadcrumb({
  onOpen,
  onManage,
}: {
  onOpen(state: FragmentState): void;
  onManage(): void;
}) {
  const [slot, setSlot] = useState<HTMLElement | null>(null);
  useEffect(() => setSlot(document.getElementById("topbar-slot")), []);
  const { name, preset } = useWorkspace((s) => ({ name: s.doc.name, preset: s.doc.preset }));
  const [designs, setDesigns] = useState<DesignRecord[]>([]);

  if (!slot) return null;
  return createPortal(
    <nav aria-label="Breadcrumb" className="flex min-w-0 items-center print:hidden">
      <Slash />
      <span className="text-sm font-medium whitespace-nowrap">Flash sale</span>
      <Slash />
      <DropdownMenu
        onOpenChange={(open) => {
          if (open) recentDesigns(SIM_ID).then(setDesigns, () => setDesigns([]));
        }}
      >
        <DropdownMenuTrigger className="flex min-w-0 items-center gap-2 rounded-lg px-2 py-1.5 text-sm font-medium hover:bg-gray-100 max-sm:min-h-11">
          <span className="truncate">{name}</span>
          <ChevronDown aria-hidden="true" className="size-3 shrink-0 text-gray-900" />
        </DropdownMenuTrigger>
        <DropdownMenuContent align="start">
          <DropdownMenuGroup>
            <DropdownMenuLabel>Presets</DropdownMenuLabel>
            <DropdownMenuRadioGroup
              value={preset ?? ""}
              onValueChange={(id) => onOpen({ kind: "preset", id })}
            >
              {PRESETS.map((p) => (
                <DropdownMenuRadioItem key={p.id} value={p.id}>
                  {p.name}
                </DropdownMenuRadioItem>
              ))}
            </DropdownMenuRadioGroup>
          </DropdownMenuGroup>
          <DropdownMenuSeparator />
          <DropdownMenuGroup>
            <DropdownMenuLabel>Your designs</DropdownMenuLabel>
            {designs.length === 0 ? (
              <DropdownMenuItem disabled>No saved designs yet</DropdownMenuItem>
            ) : (
              designs.map((d) => (
                <DropdownMenuItem key={d.id} onSelect={() => onOpen({ kind: "design", id: d.id })}>
                  <span className="truncate">{d.name}</span>
                  <span className="ml-auto pl-4 text-xs whitespace-nowrap text-gray-900">
                    {relativeTime(d.updatedAt)}
                  </span>
                </DropdownMenuItem>
              ))
            )}
            <DropdownMenuItem onSelect={onManage}>Manage designs…</DropdownMenuItem>
          </DropdownMenuGroup>
        </DropdownMenuContent>
      </DropdownMenu>
    </nav>,
    slot,
  );
}
