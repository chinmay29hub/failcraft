import type { Design } from "@failcraft/schema-ts";
import { rolesFor } from "./roles";

/** The deployment box id managing `workloadId` (`manages` link source), or null. */
export function deploymentOf(d: Design, workloadId: string): string | null {
  const link = d.links.find((l) => l.role === "manages" && l.to === workloadId);
  return link ? link.from : null;
}

/** Map of `deployment -> checkout` (or worker) managed by it. */
export function groupedCheckouts(d: Design): Map<string, string> {
  const out = new Map<string, string>();
  for (const l of d.links) {
    if (l.role === "manages") out.set(l.from, l.to);
  }
  return out;
}

/** Redirects links meant for the deployment group (autoscaler/probes/mesh) from checkout to its deployment. */
export function resolveConnectTarget(d: Design, from: string, to: string): string {
  const dep = deploymentOf(d, to);
  if (!dep) return to;
  const a = d.boxes.find((b) => b.id === from);
  const b = d.boxes.find((x) => x.id === to);
  if (!a || !b) return to;
  if (rolesFor(a.kind, b.kind).length > 0) return to;
  const depBox = d.boxes.find((x) => x.id === dep);
  if (depBox && rolesFor(a.kind, depBox.kind).length > 0) return dep;
  return to;
}
