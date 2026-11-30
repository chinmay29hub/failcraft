"use client";

import { useWorkspace, useWorkspaceStore } from "@/components/workspace/workspace-provider";

type Engine = "exact" | "flow";
const OPTIONS: { value: Engine; label: string }[] = [
  { value: "exact", label: "Exact" },
  { value: "flow", label: "Flow (estimated)" },
];

/** The only control that changes `request.engine`. Native radios in a 40px segmented control. */
export function EngineSwitch({ disabled }: { disabled: boolean }) {
  const store = useWorkspaceStore();
  const engine = useWorkspace((s) => s.doc.request.engine);
  return (
    <fieldset
      disabled={disabled}
      className="inline-flex h-10 overflow-hidden rounded-md shadow-[var(--line)] disabled:opacity-50"
    >
      <legend className="sr-only">Engine</legend>
      {OPTIONS.map((o) => (
        <label
          key={o.value}
          className="flex cursor-pointer items-center border-l border-gray-400 px-3 text-sm text-gray-900 first:border-l-0 hover:bg-gray-100 has-[:checked]:bg-gray-200 has-[:checked]:text-gray-1000 has-[:focus-visible]:outline-2 has-[:focus-visible]:-outline-offset-2 has-[:disabled]:cursor-not-allowed"
        >
          <input
            type="radio"
            name="engine"
            value={o.value}
            checked={engine === o.value}
            onChange={() => store.getState().setEngine(o.value)}
            className="sr-only"
          />
          {o.label}
        </label>
      ))}
    </fieldset>
  );
}
