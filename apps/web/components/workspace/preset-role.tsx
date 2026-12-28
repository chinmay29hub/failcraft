import { Badge } from "@/components/ui/badge";
import { CONTENT_PRESETS_BY_ID, ROLE_GROUP, ROLE_LABEL, ROLE_ORDER } from "@/lib/content/presets";
import type { Opt } from "./inspector/widgets";

/** Strategy dropdown options grouped by what each preset is for. */
export function strategyOptions(ids: string[], label: (id: string) => string): Opt[] {
  return ROLE_ORDER.flatMap((role) =>
    ids
      .filter((id) => CONTENT_PRESETS_BY_ID.get(id)?.role === role)
      .map((id) => ({ value: id, label: label(id), group: ROLE_GROUP[role] })),
  );
}

/** Badge and one-line expectation shown under the preset title. */
export function PresetRoleNote({ id }: { id: string | undefined }) {
  const p = id ? CONTENT_PRESETS_BY_ID.get(id) : undefined;
  if (!p) return null;
  return (
    <p className="mt-2 flex max-w-[720px] flex-wrap items-center gap-2 text-sm leading-5 text-gray-900">
      <Badge variant={p.role === "breaks" ? "red" : undefined}>{ROLE_LABEL[p.role]}</Badge>
      <span>{p.expect}</span>
    </p>
  );
}
