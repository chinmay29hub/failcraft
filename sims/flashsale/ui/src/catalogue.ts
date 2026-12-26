import type { BoxSpec } from "@failcraft/schema-ts";

export type BoxKind = BoxSpec["kind"];
export type BoxOf<K extends BoxKind> = Extract<BoxSpec, { kind: K }>;

export interface KindMeta {
  label: string;
  icon: string;
  category: "Traffic" | "Edge" | "Services" | "Data" | "Kubernetes";
  single: boolean;
}

export const CATALOGUE: Record<BoxKind, KindMeta> = {
  buyers: { label: "Buyers", icon: "B", category: "Traffic", single: true },
  load_balancer: { label: "Load balancer", icon: "L", category: "Traffic", single: false },
  checkout: { label: "Checkout", icon: "C", category: "Services", single: false },
  postgres: { label: "Postgres", icon: "P", category: "Data", single: false },
  payment: { label: "Payment", icon: "$", category: "Services", single: false },
  mysql: { label: "MySQL", icon: "M", category: "Data", single: false },
  distributed_sql: { label: "Distributed SQL", icon: "D", category: "Data", single: false },
  nosql: { label: "NoSQL", icon: "N", category: "Data", single: false },
  connection_pooler: { label: "Connection pooler", icon: "≡", category: "Data", single: false },
  cache_kv: { label: "Cache / KV", icon: "K", category: "Data", single: false },
  queue_stream: { label: "Stream / queue", icon: "Q", category: "Data", single: false },
  worker: { label: "Worker", icon: "W", category: "Services", single: false },
  outbox_relay: { label: "Outbox relay", icon: "O", category: "Services", single: false },
  reconciler: { label: "Reconciler", icon: "R", category: "Services", single: false },
  order_saga: { label: "Order saga", icon: "S", category: "Services", single: false },
  reservation_expiry: {
    label: "Reservation expiry",
    icon: "T",
    category: "Services",
    single: true,
  },
  cluster: { label: "Cluster", icon: "N", category: "Kubernetes", single: true },
  deployment: { label: "Deployment", icon: "D", category: "Kubernetes", single: false },
  autoscaler: { label: "Autoscaler", icon: "A", category: "Kubernetes", single: false },
  health_probes: { label: "Health probes", icon: "H", category: "Kubernetes", single: false },
  gateway: { label: "Gateway", icon: "G", category: "Kubernetes", single: false },
  service_mesh: { label: "Service mesh", icon: "M", category: "Kubernetes", single: false },
  chaos: { label: "Chaos", icon: "!", category: "Kubernetes", single: false },
  bots: { label: "Bots", icon: "X", category: "Traffic", single: true },
  cdn: { label: "CDN", icon: "E", category: "Edge", single: true },
  bot_filter: { label: "Bot filter", icon: "F", category: "Edge", single: true },
  rate_limiter: { label: "Rate limiter", icon: "R", category: "Edge", single: true },
  waiting_room: { label: "Waiting room", icon: "W", category: "Edge", single: true },
  lottery: { label: "Lottery", icon: "T", category: "Edge", single: true },
};
