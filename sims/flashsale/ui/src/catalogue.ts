import type { BoxSpec } from "@failcraft/schema-ts";

export type BoxKind = BoxSpec["kind"];
export type BoxOf<K extends BoxKind> = Extract<BoxSpec, { kind: K }>;

export interface KindMeta {
  label: string;
  icon: string;
  category: "Traffic" | "Services" | "Data";
  single: boolean;
}

export const CATALOGUE: Record<BoxKind, KindMeta> = {
  buyers: { label: "Buyers", icon: "B", category: "Traffic", single: true },
  load_balancer: { label: "Load balancer", icon: "L", category: "Traffic", single: false },
  checkout: { label: "Checkout", icon: "C", category: "Services", single: false },
  // P2a models one shared stock table, so one postgres box (validate.rs).
  postgres: { label: "Postgres", icon: "P", category: "Data", single: true },
  payment: { label: "Payment", icon: "$", category: "Services", single: false },
};
