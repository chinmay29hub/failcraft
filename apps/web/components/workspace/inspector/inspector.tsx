"use client";

import type { BoxSpec, FlashSaleParams, Role } from "@failcraft/schema-ts";
import {
  BOX_HINTS,
  type BoxKind,
  boxBranch,
  CATALOGUE,
  hotBoxes,
  type JsonSchema,
  linkKey,
  PARAMS_SCHEMA,
  ROLE_LABEL,
  RUN_HINTS,
  RUN_OPTIONS,
  resolve,
  rolesFor,
  SCENARIO_HINTS,
  supportedAlgorithms,
  supportedIsolationsFor,
  supportedStrategiesFor,
} from "@failcraft/sim-flashsale-ui";
import { type ReactNode, useEffect, useId, useMemo, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { useWorkspace, useWorkspaceStore } from "@/components/workspace/workspace-provider";
import { useMediaQuery } from "@/lib/use-media";
import { maxDurationMs } from "@/lib/workspace/doc";
import { params } from "@/lib/workspace/load";
import { syncBots } from "../canvas/flow-model";
import { Connections, removing } from "./connections";
import { FaultsSection } from "./faults-section";
import { flavorConflicts } from "./flavor-conflicts";
import {
  isSectionField,
  type Path,
  SchemaField,
  type SchemaFieldProps,
  unwrapNullable,
} from "./schema-field";
import { NativeSelect } from "./widgets";

const at = (o: object, k: string): unknown => (o as Record<string, unknown>)[k];

const defs = () => PARAMS_SCHEMA.$defs as Record<string, JsonSchema>;
const propsOf = (s: JsonSchema) =>
  Object.entries((s.properties ?? {}) as Record<string, JsonSchema>);

function Section({ title, children }: { title?: string; children: ReactNode }) {
  return (
    <section className="border-b border-gray-400 px-6 py-5 last:border-b-0">
      {title && <h3 className="mb-3 text-sm font-medium">{title}</h3>}
      <div className="flex flex-col gap-3">{children}</div>
    </section>
  );
}

// Focusable from script only: focus lands here when the control that had it unmounts.
const HEADING = "text-xl leading-[26px] font-semibold tracking-[-0.4px] outline-none";

function Head({ title, children }: { title: string; children: ReactNode }) {
  return (
    <header className="border-b border-gray-400 px-6 py-5">
      <h2 tabIndex={-1} className={HEADING}>
        {title}
      </h2>
      <p className="mt-1 text-[13px] text-gray-900">{children}</p>
    </header>
  );
}

/** The editor beside the canvas: the selected box or link, else the scenario. */
export function Inspector() {
  const selection = useWorkspace((s) => s.selection);
  const doc = useWorkspace((s) => s.doc);
  const editable = useMediaQuery("(min-width: 768px)");
  const p = params(doc);
  const root = useRef<HTMLDivElement>(null);
  const refocus = useRef(false);
  // Delete box and Remove link unmount the focused button; hand focus to the panel heading.
  const focusHeading = () => {
    refocus.current = true;
  };
  useEffect(() => {
    if (!refocus.current) return;
    refocus.current = false;
    root.current?.querySelector<HTMLElement>("h2")?.focus();
  });

  const box = selection?.kind === "box" ? p.design.boxes.find((b) => b.id === selection.id) : null;
  const link =
    selection?.kind === "link" ? p.design.links.find((l) => linkKey(l) === selection.key) : null;

  // The key remounts the fields when the selection changes, so no typed text carries over.
  const key =
    box && box.kind !== "buyers"
      ? `box:${box.id}`
      : link
        ? `link:${selection?.kind === "link" ? selection.key : ""}`
        : "scenario";
  return (
    <div key={key} ref={root} data-testid="inspector" className="min-w-0">
      {!editable && (
        <p className="border-b border-gray-400 bg-bg-100 px-6 py-3 text-[13px] text-gray-900">
          Read-only on this screen size: editing the design needs a wider screen (768px or more).
          You can still switch strategy, run and inspect.
        </p>
      )}
      {box && box.kind !== "buyers" ? (
        <BoxPanel
          box={box}
          index={p.design.boxes.indexOf(box)}
          disabled={!editable}
          onRemoved={focusHeading}
        />
      ) : link ? (
        <LinkPanel
          from={link.from}
          to={link.to}
          role={link.role}
          fromKind={p.design.boxes.find((b) => b.id === link.from)?.kind}
          toKind={p.design.boxes.find((b) => b.id === link.to)?.kind}
          disabled={!editable}
          onRemoved={focusHeading}
        />
      ) : (
        <ScenarioPanel p={p} buyersId={box?.id} disabled={!editable} onRemoved={focusHeading} />
      )}
    </div>
  );
}

function useFieldProps(disabled: boolean) {
  const store = useWorkspaceStore();
  return {
    disabled,
    onChange: (path: Path, value: unknown) => store.getState().setRequestField(path, value),
  };
}

function BoxPanel({
  box,
  index,
  disabled,
  onRemoved,
}: {
  box: BoxSpec;
  index: number;
  disabled: boolean;
  onRemoved(): void;
}) {
  const store = useWorkspaceStore();
  const base = useFieldProps(disabled);
  const parsed = useWorkspace((s) => s.run.parsed);
  const links = useWorkspace((s) => params(s.doc).design.links);
  const hot = useMemo(() => (parsed ? hotBoxes(parsed).has(box.id) : false), [parsed, box.id]);
  const kind: BoxKind = box.kind;
  const meta = CATALOGUE[kind];

  const incoming = links.find((l) => l.to === box.id && l.role !== "http");
  const subtitle = incoming
    ? ROLE_LABEL[incoming.role].replace(/^./, (c) => c.toUpperCase())
    : meta.category;

  const flavorKey = "flavor" in box ? box.flavor : undefined;
  const flavor = typeof flavorKey === "string" ? flavorKey : flavorKey?.kind;
  const flavorLabel = flavor && BOX_HINTS[kind].flavor?.options?.[flavor]?.label;
  const required = (boxBranch(kind).required ?? []) as string[];
  const hasSale = useWorkspace((s) => params(s.doc).scenario.sale != null);

  const [notes, setNotes] = useState<string[]>([]);
  const fieldProps = (name: string, schema: JsonSchema): SchemaFieldProps => ({
    ...base,
    // The engine refuses shuffled_prequeue without scenario.sale, so picking it seeds one.
    onChange: (path, value) => {
      base.onChange(path, value);
      if (name === "flavor" && value != null) {
        const { fixes, notes: n } = flavorConflicts(box, value as string | { kind: string });
        for (const [f, v] of fixes) base.onChange(["params", "design", "boxes", index, f], v);
        setNotes(n);
      }
      if (kind === "waiting_room" && value === "shuffled_prequeue" && !hasSale) {
        base.onChange(["params", "scenario", "sale"], { start_ms: 2000, clock_skew_max_ms: 0 });
      }
    },
    schema,
    value: at(box, name),
    path: ["params", "design", "boxes", index, name],
    hintKey: name,
    hints: BOX_HINTS[kind],
    optional: !required.includes(name),
    ownerLabel: flavorLabel || meta.label,
    filterOptions: (k, options) => {
      if (k === "strategy.on_zero" && flavor !== "memcached") {
        return options.filter((o) => o !== "sold_out");
      }
      if (
        k === "tech" &&
        kind === "queue_stream" &&
        at(at(box, "broker") as object, "kind") !== "kafka"
      ) {
        return options.filter((o) => o !== "redpanda");
      }
      const only =
        k === "strategy"
          ? supportedStrategiesFor(box)
          : k === "isolation"
            ? supportedIsolationsFor(box)
            : k === "algorithm" && box.kind === "load_balancer"
              ? supportedAlgorithms(box.tech ?? "nginx")
              : null;
      return only ? options.filter((o) => only.includes(o)) : options;
    },
  });

  const fields = propsOf(boxBranch(kind)).filter(
    ([name]) =>
      name !== "kind" &&
      !BOX_HINTS[kind][name]?.hidden &&
      // validate.rs: PgBouncer has no session pinning, so the probability must stay 0.
      !(name === "pin_prob" && flavor === "pgbouncer"),
  );
  const sections = fields.filter(([, s]) => isSectionField(s));
  const settings = fields.filter(([, s]) => !isSectionField(s));

  return (
    <>
      <header className="border-b border-gray-400 px-6 py-5">
        <div className="flex items-center gap-2.5">
          <h2 tabIndex={-1} className={HEADING}>
            {meta.label}
          </h2>
          {hot && (
            <span className="rounded-sm bg-red-bg px-1.5 font-mono text-xs leading-[18px] text-red">
              HOT
            </span>
          )}
        </div>
        <p className="mt-1 text-[13px] text-gray-900">
          {subtitle} · smart box · <span className="font-mono">{box.id}</span>
        </p>
      </header>
      {notes.length > 0 && (
        <p role="status" className="border-b border-gray-400 px-6 py-3 text-[13px] text-gray-900">
          {notes.join(" ")}
        </p>
      )}
      {sections.map(([name, schema]) => (
        <Section key={name}>
          <SchemaField {...fieldProps(name, schema)} />
        </Section>
      ))}
      {settings.length > 0 && (
        <Section title="Settings">
          {settings.map(([name, schema]) => (
            <SchemaField key={name} {...fieldProps(name, schema)} />
          ))}
        </Section>
      )}
      <Section>
        <Connections boxId={box.id} disabled={disabled} onRemoved={onRemoved} />
      </Section>
      <Section>
        <Button
          variant="outline"
          disabled={disabled}
          onClick={() => {
            removing(
              store,
              () => {
                store.getState().removeBox(box.id);
                syncBots(store);
              },
              onRemoved,
            );
          }}
        >
          Delete box
        </Button>
      </Section>
    </>
  );
}

function LinkPanel(p: {
  from: string;
  to: string;
  role: Role;
  fromKind?: BoxKind;
  toKind?: BoxKind;
  disabled: boolean;
  onRemoved(): void;
}) {
  const store = useWorkspaceStore();
  const roleSelectId = useId();
  const candidates = p.fromKind && p.toKind ? rolesFor(p.fromKind, p.toKind) : [];
  return (
    <>
      <Head title="Link">
        <span className="font-mono">
          {p.from} → {p.to}
        </span>
      </Head>
      <Section>
        {candidates.length > 1 ? (
          <div>
            <label htmlFor={roleSelectId} className="text-sm font-medium">
              Role
            </label>
            <div className="mt-1">
              <NativeSelect
                id={roleSelectId}
                value={p.role}
                options={candidates.map((r) => ({ value: r, label: ROLE_LABEL[r] }))}
                disabled={p.disabled}
                onChange={(r) => store.getState().setLinkRole(linkKey(p), r as Role)}
              />
            </div>
          </div>
        ) : (
          <p className="text-sm">{ROLE_LABEL[p.role]}</p>
        )}
        <Button
          variant="outline"
          disabled={p.disabled}
          onClick={() => {
            removing(store, () => store.getState().removeLink(linkKey(p)), p.onRemoved);
          }}
        >
          Remove link
        </Button>
      </Section>
    </>
  );
}

/** `buyersId` is set when the buyers box is selected: its links are edited here too. */
function ScenarioPanel({
  p,
  buyersId,
  disabled,
  onRemoved,
}: {
  p: FlashSaleParams;
  buyersId?: string;
  disabled: boolean;
  onRemoved(): void;
}) {
  const base = useFieldProps(disabled);
  const scenario = defs().Scenario;
  const scenarioProps = Object.fromEntries(propsOf(scenario));
  const buyers = propsOf(resolve(scenarioProps.buyers));
  const sku = propsOf(resolve((resolve(scenarioProps.skus).items ?? {}) as JsonSchema));
  const field = (
    schema: JsonSchema,
    value: unknown,
    path: Path,
    hintKey: string,
    hints: SchemaFieldProps["hints"] = SCENARIO_HINTS,
  ) => (
    <SchemaField
      key={hintKey}
      {...base}
      schema={schema}
      value={value}
      path={path}
      hintKey={hintKey}
      hints={hints}
    />
  );

  const sc = ["params", "scenario"];
  return (
    <>
      <Head title="Scenario">Demand and stock. Applies to every design.</Head>
      <Section title="Buyers">
        {buyers.map(([name, s]) =>
          field(s, at(p.scenario.buyers, name), [...sc, "buyers", name], `buyers.${name}`),
        )}
      </Section>
      {buyersId && (
        <Section>
          <Connections boxId={buyersId} disabled={disabled} onRemoved={onRemoved} />
        </Section>
      )}
      {p.scenario.skus[0] && (
        <Section title="Stock">
          {sku.map(([name, s]) =>
            field(s, at(p.scenario.skus[0], name), [...sc, "skus", 0, name], `skus.0.${name}`),
          )}
        </Section>
      )}
      {p.scenario.bots && (
        <Section title="Bots">
          {propsOf(unwrapNullable(resolve(scenarioProps.bots)).s).map(([name, s]) =>
            field(s, at(p.scenario.bots as object, name), [...sc, "bots", name], `bots.${name}`),
          )}
        </Section>
      )}
      <Section title="Payment">
        {field(
          scenarioProps.payment_window_ms,
          p.scenario.payment_window_ms,
          [...sc, "payment_window_ms"],
          "payment_window_ms",
        )}
      </Section>
      <Section title="Faults">
        <FaultsSection faults={p.scenario.faults ?? []} schema={scenarioProps.faults} base={base} />
      </Section>
      <RunSection base={base} />
    </>
  );
}

function RunSection({ base }: { base: ReturnType<typeof useFieldProps> }) {
  const duration = useWorkspace((s) => s.doc.request.duration_ms);
  const bucketMs = useWorkspace((s) => s.doc.request.options?.bucket_ms ?? RUN_OPTIONS.bucket_ms);
  // The same bound `parseDoc` enforces, so a typed run length always reloads.
  const schema = useMemo<JsonSchema>(
    () => ({ type: "integer", minimum: 1, maximum: maxDurationMs(bucketMs) }),
    [bucketMs],
  );
  return (
    <Section title="Run">
      <SchemaField
        {...base}
        schema={schema}
        value={duration}
        path={["duration_ms"]}
        hintKey="duration_ms"
        hints={RUN_HINTS}
      />
    </Section>
  );
}
