import type { BoxSpec, Isolation } from "@failcraft/schema-ts";
import type { BoxKind } from "./catalogue";

export interface CapabilityRow {
  kind: BoxKind;
  flavor?: string;
  strategies: string[];
  isolations: Isolation[];
}

const ALL_ISOLATIONS: Isolation[] = ["read_committed", "repeatable_read", "serializable"];
const SQL_STRATEGIES = [
  "naive_rmw",
  "select_for_update",
  "optimistic",
  "conditional_update",
  "group_commit",
  "row_per_unit",
  "bucketed",
  "redis_lock",
];
const NOSQL_STRATEGIES = ["naive_rmw", "optimistic", "conditional_update", "bucketed"];
const SCRIPTED_KV_STRATEGIES = ["lua_reservation", "kv_decr"];

/** Mirrors `CAPABILITIES` in `capabilities.rs`, flavor rows before kind fallback. */
export const CAPABILITY_ROWS: CapabilityRow[] = [
  {
    kind: "postgres",
    strategies: [...SQL_STRATEGIES, "advisory_lock"],
    isolations: ALL_ISOLATIONS,
  },
  { kind: "mysql", strategies: SQL_STRATEGIES, isolations: ALL_ISOLATIONS },
  {
    kind: "distributed_sql",
    flavor: "yugabyte",
    strategies: SQL_STRATEGIES,
    isolations: ALL_ISOLATIONS,
  },
  {
    kind: "distributed_sql",
    flavor: "tidb",
    strategies: [
      "naive_rmw",
      "select_for_update",
      "optimistic",
      "conditional_update",
      "group_commit",
      "bucketed",
      "redis_lock",
    ],
    isolations: ["read_committed", "repeatable_read"],
  },
  {
    kind: "distributed_sql",
    flavor: "vitess",
    strategies: ["naive_rmw", "select_for_update", "optimistic", "conditional_update"],
    isolations: ["read_committed", "repeatable_read"],
  },
  {
    kind: "distributed_sql",
    flavor: "cockroachdb",
    strategies: ["naive_rmw", "select_for_update", "optimistic", "conditional_update"],
    isolations: ["serializable"],
  },
  {
    kind: "distributed_sql",
    flavor: "aurora",
    strategies: [...SQL_STRATEGIES, "advisory_lock"],
    isolations: ALL_ISOLATIONS,
  },
  {
    kind: "distributed_sql",
    flavor: "aurora_dsql",
    strategies: ["optimistic", "conditional_update", "select_for_update"],
    isolations: ["repeatable_read"],
  },
  {
    kind: "distributed_sql",
    flavor: "spanner",
    strategies: ["naive_rmw", "select_for_update", "optimistic", "conditional_update"],
    isolations: ["serializable"],
  },
  { kind: "nosql", flavor: "aerospike_ap", strategies: ["conditional_update"], isolations: [] },
  { kind: "nosql", flavor: "dynamodb", strategies: NOSQL_STRATEGIES, isolations: [] },
  { kind: "nosql", flavor: "cassandra_lwt", strategies: NOSQL_STRATEGIES, isolations: [] },
  { kind: "cache_kv", flavor: "valkey", strategies: SCRIPTED_KV_STRATEGIES, isolations: [] },
  { kind: "cache_kv", flavor: "redis", strategies: SCRIPTED_KV_STRATEGIES, isolations: [] },
  { kind: "cache_kv", flavor: "memcached", strategies: ["kv_decr"], isolations: [] },
];

/** Mirrors `LB_CAPABILITIES`: algorithms per load-balancer software, and `maxconn` support. */
export const LB_CAPABILITIES: Record<string, { algorithms: string[]; maxConn: boolean }> = {
  nginx: { algorithms: ["round_robin", "least_conn", "p2c", "ring_hash"], maxConn: false },
  haproxy: { algorithms: ["round_robin", "least_conn", "p2c", "ring_hash"], maxConn: true },
  envoy: { algorithms: ["round_robin", "p2c", "ring_hash"], maxConn: false },
  traefik: { algorithms: ["round_robin", "p2c"], maxConn: false },
  apisix: { algorithms: ["round_robin", "least_conn", "ring_hash", "ewma"], maxConn: false },
};

/** `peak_ewma` has no real software (model only), so every tech accepts it. */
export const supportedAlgorithms = (tech: string): string[] => [
  ...(LB_CAPABILITIES[tech]?.algorithms ?? []),
  "peak_ewma",
];

export const STORE_CAPABILITIES: Partial<
  Record<BoxKind, { strategies: string[]; isolations: string[] }>
> = Object.fromEntries(
  (["postgres", "mysql", "distributed_sql", "nosql", "cache_kv"] as BoxKind[]).map((kind) => {
    const rows = CAPABILITY_ROWS.filter((r) => r.kind === kind);
    return [
      kind,
      {
        strategies: [...new Set(rows.flatMap((r) => r.strategies))],
        isolations: [...new Set(rows.flatMap((r) => r.isolations))],
      },
    ];
  }),
);

function boxFlavor(box: BoxSpec): string | undefined {
  if ("flavor" in box) {
    return typeof box.flavor === "string" ? box.flavor : box.flavor.kind;
  }
  return undefined;
}

function rowFor(box: BoxSpec): CapabilityRow | undefined {
  const flavor = boxFlavor(box);
  return (
    CAPABILITY_ROWS.find((r) => r.kind === box.kind && r.flavor === flavor) ??
    CAPABILITY_ROWS.find((r) => r.kind === box.kind && r.flavor === undefined)
  );
}

export const supportedStrategies = (kind: BoxKind): string[] =>
  STORE_CAPABILITIES[kind]?.strategies ?? [];

export const supportedIsolations = (kind: BoxKind): string[] =>
  STORE_CAPABILITIES[kind]?.isolations ?? [];

export const supportedStrategiesFor = (box: BoxSpec): string[] =>
  rowFor(box)?.strategies ?? supportedStrategies(box.kind);

export const supportedIsolationsFor = (box: BoxSpec): string[] =>
  rowFor(box)?.isolations ?? supportedIsolations(box.kind);

export const STRATEGY_LABEL: Record<string, string> = {
  naive_rmw: "Naive read-modify-write",
  select_for_update: "SELECT … FOR UPDATE",
  optimistic: "Optimistic version + retries",
  conditional_update: "Conditional UPDATE",
  group_commit: "Group commit (coalescing writer)",
  row_per_unit: "Row per unit + SKIP LOCKED",
  bucketed: "Bucketed stock",
  lua_reservation: "Lua reservation",
  kv_decr: "DECR",
  redis_lock: "Redis lock (SET NX PX)",
  advisory_lock: "Advisory lock",
};
