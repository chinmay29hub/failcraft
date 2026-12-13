"use client";

import type { Role } from "@failcraft/schema-ts";
import { canConnect, linkKey, ROLE_LABEL, rolesFor } from "@failcraft/sim-flashsale-ui";
import { useId, useState } from "react";
import type { StoreApi } from "zustand";
import { Button } from "@/components/ui/button";
import { useWorkspace, useWorkspaceStore } from "@/components/workspace/workspace-provider";
import { params } from "@/lib/workspace/load";
import type { WorkspaceState } from "@/lib/workspace/store";
import { NativeSelect } from "./widgets";

/** Runs a removal and calls `onRemoved` only if the document changed, so a no-op never arms a refocus. */
export function removing(
  store: StoreApi<WorkspaceState>,
  remove: () => void,
  onRemoved?: () => void,
) {
  const before = store.getState().doc;
  remove();
  if (store.getState().doc !== before) onRemoved?.();
}

/** A box's links, with the keyboard path to add or remove one. */
export function Connections({
  boxId,
  disabled,
  onRemoved,
}: {
  boxId: string;
  disabled?: boolean;
  /** Called after Remove, whose button then unmounts. */
  onRemoved?: () => void;
}) {
  const store = useWorkspaceStore();
  const design = useWorkspace((s) => params(s.doc).design);
  const selectId = useId();
  const roleSelectId = useId();
  const [picked, setPicked] = useState("");
  const [pickedRole, setPickedRole] = useState<string>("");

  const outgoing = design.links.filter((l) => l.from === boxId);
  const incoming = design.links.filter((l) => l.to === boxId);
  const targets = design.boxes.flatMap((b) => {
    const r = canConnect(design, boxId, b.id);
    return r.ok ? [{ value: b.id, label: `${b.id} (${ROLE_LABEL[r.role]})` }] : [];
  });
  const target = targets.some((t) => t.value === picked) ? picked : targets[0]?.value;
  const fromBox = design.boxes.find((b) => b.id === boxId);
  const toBox = target ? design.boxes.find((b) => b.id === target) : undefined;
  const roleOptions =
    fromBox && toBox
      ? rolesFor(fromBox.kind, toBox.kind).flatMap((role) =>
          canConnect(design, boxId, toBox.id, role).ok
            ? [{ value: role, label: ROLE_LABEL[role] }]
            : [],
        )
      : [];
  const activeRole = roleOptions.some((o) => o.value === pickedRole)
    ? pickedRole
    : roleOptions[0]?.value;

  const rows = [
    ...outgoing.map((l) => ({ l, text: `→ ${l.to} · ${ROLE_LABEL[l.role]}` })),
    ...incoming.map((l) => ({ l, text: `← ${l.from} · ${ROLE_LABEL[l.role]}` })),
  ];

  return (
    <div>
      <h3 className="text-sm font-medium">Connections</h3>
      {rows.length > 0 && (
        <ul className="mt-2">
          {rows.map(({ l, text }) => (
            <li key={text} className="flex min-h-9 items-center justify-between gap-3 text-sm">
              <span className="font-mono text-[13px]">{text}</span>
              <Button
                variant="ghost"
                size="sm"
                disabled={disabled}
                aria-label={`Remove link ${l.from} to ${l.to}`}
                onClick={() => {
                  removing(store, () => store.getState().removeLink(linkKey(l)), onRemoved);
                }}
              >
                Remove
              </Button>
            </li>
          ))}
        </ul>
      )}
      <div className="mt-3">
        {target === undefined ? (
          <p className="text-[13px] text-gray-900">No valid targets.</p>
        ) : (
          <>
            <label htmlFor={selectId} className="text-sm">
              Connect to
            </label>
            <div className="mt-1 flex gap-2">
              <NativeSelect
                id={selectId}
                value={target}
                options={targets}
                disabled={disabled}
                onChange={setPicked}
              />
              {roleOptions.length > 1 && activeRole && (
                <NativeSelect
                  id={roleSelectId}
                  aria-label="Role"
                  value={activeRole}
                  options={roleOptions}
                  disabled={disabled}
                  onChange={setPickedRole}
                />
              )}
              <Button
                variant="outline"
                disabled={disabled}
                onClick={() =>
                  store.getState().connect(boxId, target, activeRole as Role | undefined)
                }
              >
                Add link
              </Button>
            </div>
          </>
        )}
      </div>
    </div>
  );
}
