import type { BoxSpec, RunRequest } from "@failcraft/schema-ts";
import { BOX_HINTS, boxBranch, STRATEGY_LABEL } from "@failcraft/sim-flashsale-ui";
import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, test, vi } from "vitest";
import { Connections } from "@/components/workspace/inspector/connections";
import { Inspector } from "@/components/workspace/inspector/inspector";
import { SchemaField } from "@/components/workspace/inspector/schema-field";
import { NumberField } from "@/components/workspace/inspector/widgets";
import { canonical, toRunRequest } from "@/lib/workspace/doc";
import { params } from "@/lib/workspace/load";
import { createWorkspaceStore } from "@/lib/workspace/store";
import { boxId, presetDoc, withStore } from "./fixtures";

const matchMedia = window.matchMedia;
afterEach(() => {
  window.matchMedia = matchMedia;
});

const doc0 = presetDoc();
const PG = boxId(doc0, "postgres");
const CO = boxId(doc0, "checkout");

const boxOf = (req: RunRequest, id: string) =>
  (req.params as { design: { boxes: BoxSpec[] } }).design.boxes.find((b) => b.id === id) as Record<
    string,
    unknown
  >;
const pgBox = (req: RunRequest) => boxOf(req, PG);
const coBox = (store: ReturnType<typeof createWorkspaceStore>) =>
  boxOf(store.getState().doc.request, CO);
const withStrategy = (req: RunRequest, strategy: unknown): RunRequest => {
  const r = structuredClone(req);
  pgBox(r).strategy = strategy;
  return r;
};

function setup(select?: string) {
  const store = createWorkspaceStore(presetDoc());
  if (select) store.getState().select({ kind: "box", id: select });
  render(withStore(<Inspector />, store));
  return { store, user: userEvent.setup() };
}

test("postgres offers the supported strategies and a change writes only that field", async () => {
  const { store, user } = setup(PG);
  expect(screen.getByRole("heading", { level: 2, name: "Postgres" })).toBeVisible();
  expect(screen.getAllByRole("radio", { name: /Fast|Correct/ })).toHaveLength(4);
  const before = toRunRequest(store.getState().doc);
  await user.click(screen.getByRole("radio", { name: /Conditional UPDATE/ }));
  const after = toRunRequest(store.getState().doc);
  expect(pgBox(after).strategy).toEqual({ kind: "conditional_update" });
  expect(canonical(withStrategy(after, pgBox(before).strategy))).toBe(canonical(before));
});

test("optimistic reveals Max retries with its default", async () => {
  const { store, user } = setup(PG);
  expect(screen.queryByLabelText("Max retries")).not.toBeInTheDocument();
  await user.click(screen.getByRole("radio", { name: /Optimistic/ }));
  expect(pgBox(store.getState().doc.request).strategy).toEqual({
    kind: "optimistic",
    max_retries: 3,
  });
  expect(screen.getByLabelText("Max retries")).toHaveValue("3");
});

test("isolation is a labelled segmented radio group", async () => {
  const { store, user } = setup(PG);
  expect(screen.getByRole("radiogroup", { name: "Isolation level" })).toBeVisible();
  await user.click(screen.getByRole("radio", { name: "Serializable" }));
  expect(pgBox(store.getState().doc.request).isolation).toBe("serializable");
});

test("segmented options wrap instead of clipping", () => {
  setup(PG);
  for (const r of screen.getAllByRole("radio", {
    name: /Serializable|Read committed|Repeatable read/,
  })) {
    expect(r.parentElement).toHaveClass("flex-wrap");
  }
});

test("NumberField rejects bad input and commits nothing", async () => {
  const { store, user } = setup(CO);
  const original = coBox(store).replicas;
  const replicas = screen.getByLabelText("Replicas");
  expect(replicas).toHaveValue(String(original));
  const cases = [
    ["1.5", "Whole numbers only."],
    ["-1", "Minimum is 1."],
    ["0", "Minimum is 1."],
    ["4294967296", "Maximum is 4,294,967,295."],
    ["x", "Enter a number."],
  ];
  for (const [text, msg] of cases) {
    await user.clear(replicas);
    await user.paste(text);
    expect(screen.getByText(msg)).toBeVisible();
    expect(replicas).toHaveAttribute("aria-invalid", "true");
    expect(replicas).toHaveAccessibleDescription(msg);
    expect(coBox(store).replicas).toBe(original);
  }
  await user.clear(replicas);
  expect(screen.getByText("Enter a value.")).toBeVisible();
  await user.paste("4");
  expect(coBox(store).replicas).toBe(4);
  expect(replicas).not.toHaveAttribute("aria-invalid", "true");
});

test("Dist editor converts ms exactly", async () => {
  const { store, user } = setup(PG);
  const group = within(screen.getByRole("group", { name: "Statement time" }));
  await user.selectOptions(group.getByRole("combobox"), "constant");
  expect(pgBox(store.getState().doc.request).stmt_time).toEqual({
    kind: "constant",
    ns: 300_000, // the old exponential mean is the representative
  });
  const value = group.getByLabelText("Value");
  expect(value).toHaveValue("0.3");
  await user.clear(value);
  await user.paste("1.234567");
  expect(pgBox(store.getState().doc.request).stmt_time).toEqual({
    kind: "constant",
    ns: 1_234_567,
  });
  await user.clear(value);
  await user.paste("1.2345678");
  expect(group.getByText(/up to 6 decimals/)).toBeVisible();
  expect((pgBox(store.getState().doc.request).stmt_time as { ns: number }).ns).toBe(1_234_567);
});

test("Dist kinds keep their parameters, and min may pass max until it is fixed", async () => {
  const { store, user } = setup(PG);
  const group = within(screen.getByRole("group", { name: "Statement time" }));
  const stmt = () => pgBox(store.getState().doc.request).stmt_time;
  const kind = group.getByRole("combobox", { name: "Statement time kind" });
  await user.selectOptions(kind, "uniform");
  expect(stmt()).toEqual({ kind: "uniform", min_ns: 300_000, max_ns: 300_000 });
  await user.clear(group.getByLabelText("Max"));
  await user.paste("5");
  await user.clear(group.getByLabelText("Min"));
  await user.paste("0.5");
  expect(stmt()).toEqual({ kind: "uniform", min_ns: 500_000, max_ns: 5_000_000 });
  await user.clear(group.getByLabelText("Max"));
  await user.paste("0.1");
  expect(group.getByText("Min must not exceed max.")).toBeVisible();
  await user.clear(group.getByLabelText("Max"));
  await user.paste("5");
  await user.selectOptions(kind, "log_normal");
  expect(stmt()).toEqual({ kind: "log_normal", median_ns: 2_750_000, sigma: 0.5 });
  await user.selectOptions(kind, "uniform");
  expect(stmt()).toEqual({ kind: "uniform", min_ns: 500_000, max_ns: 5_000_000 });
  await user.clear(group.getByLabelText("Min"));
  await user.paste("-1");
  expect(group.getByText("Must be >= 0.")).toBeVisible();
});

test("probabilities are bounded to 0..1 and optional payment fields get No limit", async () => {
  const doc = presetDoc();
  const store = createWorkspaceStore(doc);
  store.getState().addBox("payment", { x: 0, y: 0 });
  const id = params(store.getState().doc).design.boxes.at(-1)?.id as string;
  store.getState().select({ kind: "box", id });
  render(withStore(<Inspector />, store));
  const user = userEvent.setup();
  const box = () => boxOf(store.getState().doc.request, id);
  const err = screen.getByLabelText("HTTP 500 error probability");
  expect(err).toBeDisabled();
  await user.click(screen.getAllByLabelText("No limit")[0]); // error_prob comes first
  expect(err).toBeEnabled();
  await user.clear(err);
  await user.paste("1.5");
  expect(screen.getByText("Maximum is 1.")).toBeVisible();
  expect(box().error_prob).toBe(0);
  await user.clear(err);
  await user.paste("0.25");
  expect(box().error_prob).toBe(0.25);
});

test("opening any inspector writes nothing", async () => {
  const store = createWorkspaceStore(presetDoc());
  render(withStore(<Inspector />, store));
  const before = canonical(store.getState().doc);
  const doc = store.getState().doc;
  const design = params(doc).design;
  const selections = [
    ...design.boxes.map((b) => ({ kind: "box" as const, id: b.id })),
    { kind: "link" as const, key: `${design.links[0].from}->${design.links[0].to}` },
    null,
  ];
  for (const s of selections) {
    store.getState().select(s);
    await screen.findByRole("heading", { level: 2 });
    expect(store.getState().doc).toBe(doc);
  }
  expect(canonical(store.getState().doc)).toBe(before);
  expect(store.getState().dirty).toBe(false);
});

test("scenario panel edits buyers and clears the per-user limit", async () => {
  const { store, user } = setup();
  expect(screen.getByRole("heading", { level: 2, name: "Scenario" })).toBeVisible();
  const scenario = () => params(store.getState().doc).scenario;
  const count = screen.getByLabelText("Buyers");
  await user.clear(count);
  await user.paste("5000");
  expect(scenario().buyers.count).toBe(5000);
  const limit = screen.getByLabelText("Per-user limit");
  const limitField = limit.closest(".min-h-9")?.parentElement;
  if (!limitField) throw new Error("missing Per-user limit container");
  const limitCheckbox = within(limitField).getByRole("checkbox", {
    name: "No limit",
  });
  expect(limit).toHaveValue("1");
  await user.click(limitCheckbox);
  expect(scenario().skus[0].per_user_limit).toBeNull();
  expect(limit).toBeDisabled();
  await user.click(limitCheckbox);
  expect(scenario().skus[0].per_user_limit).toBe(1);
  await user.click(screen.getByRole("radio", { name: "Waves" }));
  expect(scenario().buyers.arrival).toEqual({
    kind: "waves",
    count: 3,
    window_ms: 1000,
    gap_ms: 2000,
  });
  expect(screen.getByLabelText("Waves")).toHaveValue("3");
  const run = screen.getByLabelText("Run length");
  await user.clear(run);
  await user.paste("20000");
  expect(store.getState().doc.request.duration_ms).toBe(20_000);
});

test("selecting buyers shows the scenario", () => {
  setup("buyers");
  expect(screen.getByRole("heading", { level: 2, name: "Scenario" })).toBeVisible();
  expect(screen.queryByRole("button", { name: "Delete box" })).not.toBeInTheDocument();
});

test("selecting buyers offers its HTTP link, made with the keyboard alone", async () => {
  const { store, user } = setup("buyers");
  const buyers = boxId(doc0, "buyers");
  const lb = boxId(doc0, "load_balancer");
  await user.click(screen.getByRole("button", { name: `Remove link ${buyers} to ${lb}` }));
  expect(params(store.getState().doc).design.links.some((l) => l.from === buyers)).toBe(false);
  const select = screen.getByLabelText("Connect to");
  select.focus();
  await user.tab();
  expect(screen.getByRole("button", { name: "Add link" })).toHaveFocus();
  await user.keyboard("{Enter}");
  expect(params(store.getState().doc).design.links).toContainEqual({
    from: buyers,
    to: lb,
    role: "http",
  });
});

test("Run length is capped at 10,000 buckets", async () => {
  const { store, user } = setup();
  const field = screen.getByLabelText(/Run length/);
  await user.clear(field);
  await user.paste("1000001");
  expect(screen.getByText("Maximum is 1,000,000.")).toBeVisible();
  expect(store.getState().doc.request.duration_ms).toBe(doc0.request.duration_ms);
});

test("focus moves to the inspector heading when Delete box or Remove link unmounts it", async () => {
  const { store, user } = setup("pay");
  await user.click(screen.getByRole("button", { name: "Remove link checkout to pay" }));
  expect(screen.getByRole("heading", { level: 2, name: "Payment" })).toHaveFocus();
  await user.click(screen.getByRole("button", { name: "Delete box" }));
  expect(screen.getByRole("heading", { level: 2, name: "Scenario" })).toHaveFocus();
  act(() => store.getState().select({ kind: "link", key: "checkout->pg:stock_store" }));
  await user.click(await screen.findByRole("button", { name: "Remove link" }));
  expect(screen.getByRole("heading", { level: 2, name: "Scenario" })).toHaveFocus();
});

test("a Delete box that removes nothing does not steal focus on a later render", async () => {
  const { store, user } = setup("pay");
  vi.spyOn(store.getState(), "removeBox").mockImplementation(() => {});
  const del = screen.getByRole("button", { name: "Delete box" });
  await user.click(del);
  act(() => store.getState().moveBox("pay", { x: 1, y: 2 }));
  expect(screen.getByRole("heading", { level: 2, name: "Payment" })).not.toHaveFocus();
  expect(del).toHaveFocus();
});

test("Connections lists only valid targets and adds a typed link", async () => {
  const store = createWorkspaceStore(presetDoc());
  const id = store.getState().addBox("checkout", { x: 0, y: 0 });
  render(withStore(<Connections boxId={id} />, store));
  const user = userEvent.setup();
  const select = screen.getByLabelText("Connect to");
  const options = within(select).getAllByRole("option");
  expect(options.map((o) => o.textContent)).toEqual([
    `${PG} (stock store)`,
    "pay (payment provider)",
  ]);
  await user.selectOptions(select, PG);
  await user.click(screen.getByRole("button", { name: "Add link" }));
  expect(params(store.getState().doc).design.links).toContainEqual({
    from: id,
    to: PG,
    role: "stock_store",
  });
  expect(screen.getByText(`→ ${PG} · stock store`)).toBeVisible();
  await user.click(screen.getByRole("button", { name: `Remove link ${id} to ${PG}` }));
  expect(params(store.getState().doc).design.links.some((l) => l.from === id)).toBe(false);
});

test("Connections shows incoming links and says when no target is valid", async () => {
  const store = createWorkspaceStore(presetDoc());
  render(withStore(<Connections boxId="pay" />, store));
  expect(screen.getByText("← checkout · payment provider")).toBeVisible();
  expect(screen.getByText("No valid targets.")).toBeVisible();
  expect(screen.queryByRole("button", { name: "Add link" })).not.toBeInTheDocument();
});

test("link mode names the link and removes it", async () => {
  const store = createWorkspaceStore(presetDoc());
  store.getState().select({ kind: "link", key: "checkout->pg:stock_store" });
  render(withStore(<Inspector />, store));
  const user = userEvent.setup();
  expect(screen.getByRole("heading", { level: 2, name: "Link" })).toBeVisible();
  expect(screen.getByText("checkout → pg")).toBeVisible();
  expect(screen.getByText("stock store")).toBeVisible();
  await user.click(screen.getByRole("button", { name: "Remove link" }));
  expect(store.getState().selection).toBeNull();
  expect(params(store.getState().doc).design.links.some((l) => l.to === "pg")).toBe(false);
});

test("Delete box removes the box", async () => {
  const { store, user } = setup("pay");
  await user.click(screen.getByRole("button", { name: "Delete box" }));
  expect(params(store.getState().doc).design.boxes.some((b) => b.id === "pay")).toBe(false);
  expect(screen.getByRole("heading", { level: 2, name: "Scenario" })).toBeVisible();
});

test("HOT shows next to a box that a failing check blames", () => {
  const store = createWorkspaceStore(presetDoc());
  store.getState().select({ kind: "box", id: PG });
  const parsed = {
    checks: [{ id: "oversold", status: "fail", value: 1, witnesses: [[1]] }],
    witness_events: [{ id: 1, t_ns: 1, box: PG, buyer: 1, attempt: 0, kind: { type: "commit" } }],
    skus: [],
    latency: { count: 0, p50_ns: 0, p95_ns: 0, p99_ns: 0, max_ns: 0 },
  };
  store.setState({ run: { ...store.getState().run, parsed } as never });
  render(withStore(<Inspector />, store));
  expect(screen.getByText("HOT")).toBeVisible();
  expect(screen.getByText(/Stock store · smart box/)).toBeVisible();
});

test("every field is disabled when the canvas is read-only", () => {
  window.matchMedia = (q) => ({ ...matchMedia(q), matches: false }) as MediaQueryList;
  setup(CO);
  for (const el of [
    ...screen.getAllByRole("textbox"),
    ...screen.getAllByRole("combobox"),
    ...screen.getAllByRole("switch"),
    ...screen.getAllByRole("radio"),
  ]) {
    expect(el).toBeDisabled();
  }
  expect(screen.getByRole("button", { name: "Delete box" })).toBeDisabled();
});

test("an unsupported current option is shown with an error, not replaced", () => {
  const branch = boxBranch("postgres").properties as Record<string, never>;
  const onChange = vi.fn();
  render(
    <SchemaField
      schema={branch.strategy}
      value={{ kind: "optimistic", max_retries: 3 }}
      path={["strategy"]}
      hintKey="strategy"
      hints={BOX_HINTS.postgres}
      onChange={onChange}
      ownerLabel="Postgres"
      filterOptions={(_k, o) => o.filter((x) => x !== "optimistic")}
    />,
  );
  const current = screen.getByRole("radio", { name: /^Optimistic version/ });
  expect(current).toBeChecked();
  expect(
    screen.getByText(`${STRATEGY_LABEL.optimistic} is not supported by Postgres.`),
  ).toBeVisible();
  expect(screen.getAllByRole("radio")).toHaveLength(11);
  expect(onChange).not.toHaveBeenCalled();
});

test("Connections offers a role picker when multiple roles fit and LinkPanel switches roles", async () => {
  const store = createWorkspaceStore(presetDoc());
  const id = store.getState().addBox("checkout", { x: 0, y: 0 });
  const { unmount } = render(withStore(<Connections boxId={id} />, store));
  const user = userEvent.setup();
  const roleSelect = screen.getByLabelText("Role");
  expect(
    within(roleSelect)
      .getAllByRole("option")
      .map((o) => o.textContent),
  ).toEqual(["stock store", "order store"]);
  await user.selectOptions(roleSelect, "order_store");
  await user.click(screen.getByRole("button", { name: "Add link" }));
  expect(params(store.getState().doc).design.links).toContainEqual({
    from: id,
    to: PG,
    role: "order_store",
  });
  unmount();

  store.getState().select({ kind: "link", key: `${id}->${PG}:order_store` });
  render(withStore(<Inspector />, store));
  const linkRole = await screen.findByLabelText("Role");
  await user.selectOptions(linkRole, "stock_store");
  expect(params(store.getState().doc).design.links).toContainEqual({
    from: id,
    to: PG,
    role: "stock_store",
  });
});

test("distributed_sql filters isolation options by flavor", () => {
  const store = createWorkspaceStore(presetDoc());
  const tidbId = store.getState().addBox("distributed_sql", { x: 0, y: 0 });
  const d = params(store.getState().doc).design;
  const idx = d.boxes.findIndex((b) => b.id === tidbId);
  store.getState().setRequestField(["params", "design", "boxes", idx, "flavor"], {
    kind: "tidb",
    tso_time: { kind: "constant", ns: 100_000 },
  });
  store.getState().select({ kind: "box", id: tidbId });
  render(withStore(<Inspector />, store));
  expect(screen.queryByRole("radio", { name: "Serializable" })).not.toBeInTheDocument();
  expect(screen.getByRole("radio", { name: "Repeatable" })).toBeVisible();
});

const depDoc = presetDoc("12-k8s-rolling-headroom");
const DEP = boxId(depDoc, "deployment");
const rolloutOf = (store: ReturnType<typeof createWorkspaceStore>) =>
  boxOf(store.getState().doc.request, DEP).rollout as {
    kind: string;
    steps: Record<string, unknown>[];
  } & Record<string, unknown>;

function setupDeployment() {
  const store = createWorkspaceStore(depDoc);
  store.getState().select({ kind: "box", id: DEP });
  render(withStore(<Inspector />, store));
  return { store, user: userEvent.setup() };
}

test("the canary rollout edits its steps, error rate and abort time", async () => {
  const { store, user } = setupDeployment();
  await user.click(screen.getByRole("radio", { name: /Canary/ }));
  expect(rolloutOf(store)).toMatchObject({
    kind: "canary",
    at_ms: 30_000,
    error_rate: 0,
    abort_at_ms: null,
  });
  expect(rolloutOf(store).steps).toHaveLength(4);
  expect(screen.getByLabelText("Canary step 1 type")).toHaveValue("set_weight");
  expect(screen.getByLabelText("Canary step 2 type")).toHaveValue("pause");

  const share = screen.getAllByLabelText(/Traffic share/)[0];
  await user.clear(share);
  await user.paste("10");
  expect(rolloutOf(store).steps[0]).toEqual({ kind: "set_weight", weight_pct: 10 });

  await user.selectOptions(screen.getByLabelText("Canary step 2 type"), "set_weight");
  expect(rolloutOf(store).steps[1]).toEqual({ kind: "set_weight", weight_pct: 50 });

  await user.click(screen.getByRole("button", { name: "Remove canary step 1" }));
  expect(rolloutOf(store).steps).toHaveLength(3);
  await user.click(screen.getByRole("button", { name: "Add canary step" }));
  expect(rolloutOf(store).steps).toHaveLength(4);
  expect(rolloutOf(store).steps[3]).toEqual({ kind: "set_weight", weight_pct: 50 });

  const err = screen.getByLabelText("New version error rate");
  await user.clear(err);
  await user.paste("0.5");
  expect(rolloutOf(store).error_rate).toBe(0.5);
  expect(screen.getByLabelText("Abort time")).toBeDisabled();
  await user.click(
    within(
      screen.getByLabelText("Abort time").closest("div")?.parentElement as HTMLElement,
    ).getByRole("checkbox", { name: /No limit/ }),
  );
  expect(rolloutOf(store).abort_at_ms).toBe(1);
});

test("a canary pause can wait for a manual promotion (no duration)", async () => {
  const { store, user } = setupDeployment();
  await user.click(screen.getByRole("radio", { name: /Canary/ }));
  const step = screen.getByLabelText("Canary step 2 type").closest("li") as HTMLElement;
  await user.click(within(step).getByRole("checkbox", { name: /No limit/ }));
  expect(rolloutOf(store).steps[1]).toEqual({ kind: "pause", duration_ms: null });
});

test("the blue-green rollout edits its auto-promotion delay", async () => {
  const { store, user } = setupDeployment();
  await user.click(screen.getByRole("radio", { name: /Blue-green/ }));
  expect(rolloutOf(store)).toMatchObject({ kind: "blue_green", auto_promotion_ms: 30_000 });
  const f = screen.getByLabelText(/Auto-promotion delay/);
  await user.clear(f);
  await user.paste("5000");
  expect(rolloutOf(store).auto_promotion_ms).toBe(5000);
  expect(screen.queryByLabelText("Canary step 1 type")).not.toBeInTheDocument();
});

test("the order saga edits its optional activity slots", async () => {
  const store = createWorkspaceStore(presetDoc());
  const id = store.getState().addBox("order_saga", { x: 0, y: 0 });
  store.getState().select({ kind: "box", id });
  render(withStore(<Inspector />, store));
  const user = userEvent.setup();
  const slots = () => boxOf(store.getState().doc.request, id).slots;
  expect(screen.getByLabelText("Activity slots")).toBeDisabled(); // empty means unlimited
  await user.click(screen.getByRole("checkbox", { name: /No limit/ }));
  expect(slots()).toBe(1);
  const field = screen.getByLabelText("Activity slots");
  await user.clear(field);
  await user.paste("4");
  expect(slots()).toBe(4);
  await user.clear(field);
  await user.paste("0");
  expect(slots()).toBe(4); // 0 is rejected: slots must be above 0
  expect(screen.getByText(/Minimum is 1/)).toBeVisible();
  await user.click(screen.getByRole("checkbox", { name: /No limit/ }));
  expect(slots()).toBeNull();
});

test("on_zero (a oneOf of consts) is a control, and sold_out is offered for memcached only", async () => {
  const branch = (boxBranch("cache_kv").properties as Record<string, never>).strategy;
  const show = (flavor: string) => {
    const onChange = vi.fn();
    const { unmount } = render(
      <SchemaField
        schema={branch}
        value={{ kind: "kv_decr", on_zero: "success" }}
        path={["strategy"]}
        hintKey="strategy"
        hints={BOX_HINTS.cache_kv}
        onChange={onChange}
        filterOptions={(k, o) =>
          k === "strategy.on_zero" && flavor !== "memcached" ? o.filter((x) => x !== "sold_out") : o
        }
      />,
    );
    return { onChange, unmount };
  };
  const a = show("valkey");
  expect(screen.getByRole("radio", { name: /Sale/ })).toBeChecked();
  expect(screen.queryByRole("radio", { name: /Sold out/ })).toBeNull();
  a.unmount();
  const b = show("memcached");
  await userEvent.click(screen.getByRole("radio", { name: /Sold out/ }));
  expect(b.onChange).toHaveBeenCalledWith(["strategy", "on_zero"], "sold_out");
});

test("a rejected number is reverted on blur and says so", async () => {
  const user = userEvent.setup();
  const onCommit = vi.fn();
  render(
    <NumberField
      label="Failure probability"
      value={0.02}
      parse={(t) => (Number(t) > 1 ? { error: "Maximum is 1." } : { value: Number(t) })}
      onCommit={onCommit}
    />,
  );
  const input = screen.getByLabelText("Failure probability");
  await user.clear(input);
  await user.type(input, "1.5");
  await user.tab();
  expect(input).toHaveValue("0.02");
  expect(screen.getByText("Maximum is 1. Kept 0.02.")).toBeInTheDocument();
});
