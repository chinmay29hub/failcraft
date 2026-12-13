import { readFileSync } from "node:fs";
import { expect, test } from "vitest";
import params from "../../../schema/generated/flashsale-params.schema.json";

const BOXES = [
  "cache_kv",
  "connection_pooler",
  "distributed_sql",
  "mysql",
  "nosql",
  "outbox_relay",
  "queue_stream",
  "reconciler",
  "reservation_expiry",
  "worker",
  "checkout",
  "payment",
  "postgres",
  "cluster",
  "deployment",
  "autoscaler",
  "health_probes",
  "gateway",
  "service_mesh",
  "chaos",
] as const;

test.each(BOXES)("%s settings document every schema field", (kind) => {
  const branch = (
    params.$defs.BoxSpec.oneOf as unknown as {
      properties: Record<string, { const?: string }>;
    }[]
  ).find((b) => b.properties.kind.const === kind);
  expect(branch, `BoxSpec branch for ${kind}`).toBeDefined();
  if (!branch) throw new Error(`Missing BoxSpec branch for ${kind}`);
  const page = readFileSync(`../../sims/flashsale/content/boxes/${kind}.mdx`, "utf8");
  const settings = page.split(/^## Settings$/m)[1]?.split(/^## /m)[0] ?? "";
  expect(settings).not.toMatch(/^Planned/m);
  for (const f of Object.keys(branch.properties).filter((k) => k !== "kind")) {
    expect(settings, `${kind}.${f}`).toContain(`\`${f}\``);
  }
});

test("order_saga is not promised for P2b", () => {
  const page = readFileSync("../../sims/flashsale/content/boxes/order_saga.mdx", "utf8");
  expect(page).not.toMatch(/available_from/);
  const settings = page.split(/^## Settings$/m)[1]?.split(/^## /m)[0] ?? "";
  expect(settings).toMatch(/^Planned \(arrives in P9\):/m);
});
