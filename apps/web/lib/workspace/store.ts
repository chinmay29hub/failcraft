import { decodeFrames } from "@failcraft/engine-client";
import type {
  BoxSpec,
  BucketSnapshot,
  CheckId,
  Design,
  FlashSaleSummary,
  Profile,
  Role,
  RunMode,
  RunRequest,
  RunSummary,
} from "@failcraft/schema-ts";
import {
  applyProfile,
  type BoxKind,
  CHECK_ORDER,
  type ConnectResult,
  canConnect,
  humanError,
  type Issue,
  autoLayout as layoutOf,
  linkKey,
  newBox,
  parseSummary,
  validateDesign,
  validateParams,
  witnessGroups,
} from "@failcraft/sim-flashsale-ui";
import { createStore, type StoreApi } from "zustand/vanilla";
import { ENGINE_VERSION } from "../engine-version.generated";
import { type Layout, sameInputs, toRunRequest, type WorkspaceDoc } from "./doc";
import { params } from "./load";
import { advance, frontierNs, type Speed } from "./playback";
import { TokenTrack } from "./tokens";

export type Selection = { kind: "box"; id: string } | { kind: "link"; key: string } | null;
export type Focus = { check: CheckId; group: number } | null;
export type Notice = { tone: "info" | "error"; text: string; action?: "rerun-current" } | null;
export type RunState = {
  status: "idle" | "running" | "done" | "error" | "cancelled";
  request?: RunRequest;
  runId?: string;
  buckets: BucketSnapshot[];
  summary?: RunSummary;
  parsed: FlashSaleSummary | null;
  error?: string;
  /** Sampled request tokens of a live exact run, appended in place (never on a flow or loaded run). */
  tokens?: TokenTrack;
  /** Requests per dot, once the first frames chunk arrived. */
  tokenWeight?: number;
  /** A loaded run's origin; readers use `mode ?? request.engine` (P10-8). */
  mode?: RunMode;
};
export type Playback = { t_ns: number; playing: boolean; speed: Speed };
type Path = (string | number)[];

export interface WorkspaceState {
  doc: WorkspaceDoc;
  designId?: string;
  dirty: boolean;
  selection: Selection;
  focus: Focus;
  notice: Notice;
  engineVersion: string;
  run: RunState;
  playback: Playback;
  /** Doc snapshots before/after the current one, for undo and redo (design edits only). */
  past: WorkspaceDoc[];
  future: WorkspaceDoc[];

  undo(): void;
  redo(): void;
  addBox(kind: BoxKind, at: { x: number; y: number }): string;
  removeBox(id: string): void;
  connect(from: string, to: string, role?: Role): ConnectResult;
  setLinkRole(key: string, role: Role): ConnectResult;
  removeLink(key: string): void;
  setRequestField(path: Path, value: unknown): void;
  /** The only way the UI changes the engine; an edit like any other. */
  setEngine(engine: "exact" | "flow"): void;
  applyProfile(profile: Profile): void;
  /** `dragging` true: all moves until `endDrag` are one undo step, however slow. */
  moveBox(id: string, pos: { x: number; y: number }, dragging?: boolean): void;
  /** The drop: ends the drag's undo step so the next drag is a new one. */
  endDrag(): void;
  autoLayout(): void;
  /** An edit, so autosave writes it. Callers pass a name `checkName` accepted. */
  rename(name: string): void;

  loadDoc(doc: WorkspaceDoc, opts?: { designId?: string }): void;
  /** Like `loadDoc`, but an unsaved edit: autosave saves it as a new design. */
  importDoc(doc: WorkspaceDoc): void;
  setDesignId(id: string | undefined): void;
  /** After deleting the open design: it stays open, unsaved, and a pending autosave saves nothing. */
  forgetDesign(): void;
  select(s: Selection): void;
  setFocus(f: Focus): void;
  setNotice(n: Notice): void;
  setEngineVersion(version: string): void;

  // A call that names a `runId` other than the current one is ignored (a superseded run).
  runStarted(req: RunRequest, runId: string): void;
  runBuckets(bs: BucketSnapshot[], runId?: string): void;
  /** Appends a frames chunk to `run.tokens` in place; `set` only when the dot weight changes. */
  runFrames(buf: ArrayBuffer, runId?: string): void;
  runDone(summary: RunSummary, opts: { jumpToEnd: boolean }, runId?: string): void;
  runFailed(message: string, runId?: string): void;
  runCancelled(runId?: string): void;
  loadRun(
    doc: WorkspaceDoc,
    summary: RunSummary,
    buckets: BucketSnapshot[],
    runId: string,
    mode?: RunMode,
  ): void;

  play(): void;
  pause(): void;
  seek(t_ns: number): void;
  setSpeed(s: Speed): void;
  tick(dtMs: number): void;
}

const idleRun = (): RunState => ({ status: "idle", buckets: [], parsed: null });
export const MAX_HISTORY = 50;
/** Edits of one kind within this window merge into one undo step (drags, typing). */
const COALESCE_MS = 1000;
const stopped = (): Playback => ({ t_ns: 0, playing: false, speed: 1 });

/** Immutable set: only the nodes along `path` are copied. */
function setIn(node: unknown, path: Path, value: unknown): unknown {
  if (path.length === 0) return value;
  const [key, ...rest] = path;
  const copy = (Array.isArray(node) ? [...node] : { ...(node as object) }) as Record<
    string | number,
    unknown
  >;
  copy[key] = setIn(copy[key], rest, value);
  return copy;
}

const withDesign = (doc: WorkspaceDoc, design: Design): WorkspaceDoc => ({
  ...doc,
  request: setIn(doc.request, ["params", "design"], design) as RunRequest,
});

/** A stored or odd summary may lack `sim_summary`; the validator throws on `undefined`. */
const parse = (s: RunSummary): FlashSaleSummary | null =>
  s.sim_summary == null ? null : parseSummary(s.sim_summary);

/** The first failing check (in `CHECK_ORDER`) that has a witness group. */
function firstFailing(parsed: FlashSaleSummary | null): Focus {
  if (!parsed) return null;
  for (const id of CHECK_ORDER) {
    const failing = parsed.checks.some((c) => c.id === id && c.status === "fail");
    if (failing && witnessGroups(parsed, id).length > 0) return { check: id, group: 0 };
  }
  return null;
}

/** What opening another doc resets: selection, focus, run and playback. */
const opened = (doc: WorkspaceDoc) => ({
  doc,
  engineVersion: ENGINE_VERSION,
  selection: null,
  focus: null,
  run: idleRun(),
  playback: stopped(),
  past: [] as WorkspaceDoc[],
  future: [] as WorkspaceDoc[],
});

export function createWorkspaceStore(doc: WorkspaceDoc): StoreApi<WorkspaceState> {
  return createStore<WorkspaceState>()((set, get) => {
    let last: { key: string; at: number; open?: boolean } | undefined;
    const apply = (next: WorkspaceDoc, rest: Partial<WorkspaceState> = {}) => {
      const { notice, run, playback } = get();
      // An edit answers the error shown for the old design, and stops replaying a run it no longer matches.
      const diverged = run.request !== undefined && !sameInputs(run.request, toRunRequest(next));
      set({
        doc: next,
        dirty: true,
        ...(notice?.tone === "error" && !notice.action && { notice: null }),
        ...(diverged && run.status !== "running" && playback.playing
          ? { playback: { ...playback, playing: false } }
          : {}),
        ...rest,
      });
    };
    /** `key` marks edits that merge into the previous undo step when made in quick succession. */
    const edit = (
      next: WorkspaceDoc,
      rest: Partial<WorkspaceState> = {},
      key?: string,
      open?: boolean,
    ) => {
      const now = Date.now();
      // Drag moves (open defined) merge into the drag in progress, with no time window.
      const merge =
        key !== undefined &&
        last?.key === key &&
        (open === undefined ? !last.open && now - last.at < COALESCE_MS : last.open === true);
      last = key === undefined ? undefined : { key, at: now, open };
      const { past, doc } = get();
      apply(next, {
        ...(!merge && { past: [...past, doc].slice(-MAX_HISTORY) }),
        future: [],
        ...rest,
      });
    };
    const design = () => params(get().doc).design;
    const current = (runId?: string) => runId === undefined || runId === get().run.runId;
    /** The track a decode error was last reported for: one warning per run. */
    let warnedFor: TokenTrack | undefined;

    return {
      doc,
      dirty: false,
      selection: null,
      focus: null,
      notice: null,
      engineVersion: ENGINE_VERSION,
      run: idleRun(),
      playback: stopped(),
      past: [],
      future: [],

      undo() {
        const { past, future, doc } = get();
        if (past.length === 0) return;
        last = undefined;
        apply(past[past.length - 1], {
          past: past.slice(0, -1),
          future: [doc, ...future],
          selection: null,
        });
      },
      redo() {
        const { past, future, doc } = get();
        if (future.length === 0) return;
        last = undefined;
        apply(future[0], { past: [...past, doc], future: future.slice(1), selection: null });
      },

      applyProfile(profile) {
        const { design: next, changed } = applyProfile(design(), profile);
        if (changed === 0) {
          set({
            notice: { tone: "info", text: `"${profile.name}" changes nothing in this design.` },
          });
          return;
        }
        const doc = withDesign(get().doc, next);
        const error = validateParams(doc.request.params);
        if (error) {
          set({
            notice: {
              tone: "error",
              text: `Could not apply "${profile.name}": ${humanError(error, doc.request.params)}`,
            },
          });
          return;
        }
        edit(doc, {
          notice: {
            tone: "info",
            text: `Applied "${profile.name}": ${changed} ${changed === 1 ? "setting" : "settings"} changed.`,
          },
        });
      },

      addBox(kind, at) {
        const d = design();
        const box: BoxSpec = newBox(kind, new Set(d.boxes.map((b) => b.id)));
        const { doc } = get();
        edit(
          {
            ...withDesign(doc, { ...d, boxes: [...d.boxes, box] }),
            layout: { ...doc.layout, [box.id]: at },
          },
          { selection: { kind: "box", id: box.id } },
        );
        return box.id;
      },
      removeBox(id) {
        const d = design();
        const links = d.links.filter((l) => l.from !== id && l.to !== id);
        const { doc, selection } = get();
        const { [id]: _gone, ...layout }: Layout = doc.layout;
        const dropped =
          selection?.kind === "link" && !links.some((l) => linkKey(l) === selection.key);
        const lost = (selection?.kind === "box" && selection.id === id) || dropped;
        edit(
          { ...withDesign(doc, { boxes: d.boxes.filter((b) => b.id !== id), links }), layout },
          lost ? { selection: null } : {},
          "delete", // deleting a multi-selection is several calls: one undo step
        );
      },
      connect(from, to, role) {
        const d = design();
        const r = canConnect(d, from, to, role);
        if (!r.ok) {
          set({ notice: { tone: "error", text: r.reason } });
          return r;
        }
        edit(withDesign(get().doc, { ...d, links: [...d.links, { from, to, role: r.role }] }));
        return r;
      },
      setLinkRole(key, role) {
        const d = design();
        const link = d.links.find((l) => linkKey(l) === key);
        if (!link) {
          const r: ConnectResult = { ok: false, reason: "Unknown link." };
          set({ notice: { tone: "error", text: r.reason } });
          return r;
        }
        const rest = d.links.filter((l) => linkKey(l) !== key);
        const r = canConnect({ ...d, links: rest }, link.from, link.to, role);
        if (!r.ok) {
          set({ notice: { tone: "error", text: r.reason } });
          return r;
        }
        const links = d.links.map((l) => (linkKey(l) === key ? { ...l, role: r.role } : l));
        // The role is in the key, so a selected link follows it to its new key.
        const sel = get().selection;
        edit(
          withDesign(get().doc, { ...d, links }),
          sel?.kind === "link" && sel.key === key
            ? { selection: { kind: "link", key: linkKey({ ...link, role: r.role }) } }
            : {},
        );
        return r;
      },
      removeLink(key) {
        const d = design();
        const { selection } = get();
        edit(
          withDesign(get().doc, { ...d, links: d.links.filter((l) => linkKey(l) !== key) }),
          selection?.kind === "link" && selection.key === key ? { selection: null } : {},
          "delete",
        );
      },
      setRequestField(path, value) {
        const { doc } = get();
        edit(
          { ...doc, request: setIn(doc.request, path, value) as RunRequest },
          {},
          `field:${path.join(".")}`,
        );
      },
      setEngine(engine) {
        const { doc } = get();
        edit({ ...doc, request: { ...doc.request, engine } });
      },
      moveBox(id, pos, dragging) {
        const { doc } = get();
        edit({ ...doc, layout: { ...doc.layout, [id]: pos } }, {}, `move:${id}`, dragging);
      },
      endDrag() {
        last = undefined;
      },
      autoLayout() {
        edit({ ...get().doc, layout: layoutOf(design()) });
      },
      rename(name) {
        edit({ ...get().doc, name }, {}, "rename");
      },

      loadDoc(next, opts) {
        set({ ...opened(next), designId: opts?.designId, dirty: false, notice: null });
      },
      importDoc(next) {
        set({
          ...opened(next),
          designId: undefined,
          dirty: true,
          notice: { tone: "info", text: `Imported "${next.name}".` },
        });
      },
      setDesignId: (designId) => set({ designId }),
      forgetDesign: () => set({ designId: undefined, dirty: false }),
      select: (selection) => set({ selection }),
      setFocus: (focus) => set({ focus }),
      setNotice: (notice) => set({ notice }),
      setEngineVersion: (engineVersion) => set({ engineVersion }),

      runStarted(request, runId) {
        set({
          run: {
            status: "running",
            request,
            runId,
            buckets: [],
            parsed: null,
            // The flow engine tracks rates, not individual requests.
            ...(request.engine !== "flow" && { tokens: new TokenTrack() }),
          },
          playback: { ...get().playback, t_ns: 0 },
        });
      },
      runBuckets(bs, runId) {
        if (!current(runId)) return;
        const { run } = get();
        set({ run: { ...run, buckets: [...run.buckets, ...bs] } });
      },
      runFrames(buf, runId) {
        if (!current(runId)) return;
        const { run } = get();
        const track = run.tokens;
        if (!track) return;
        try {
          track.append(decodeFrames(buf));
        } catch (e) {
          if (warnedFor !== track) {
            warnedFor = track;
            console.warn("workspace: dropped an unreadable frames chunk", e);
          }
          return;
        }
        if (run.tokenWeight !== track.weight) set({ run: { ...run, tokenWeight: track.weight } });
      },
      runDone(summary, opts, runId) {
        if (!current(runId)) return;
        const { run, playback } = get();
        const parsed = parse(summary);
        set({
          run: { ...run, status: "done", summary, parsed },
          focus: firstFailing(parsed),
          playback: opts.jumpToEnd
            ? { ...playback, t_ns: frontierNs(run.buckets), playing: false }
            : playback,
        });
      },
      runFailed(message, runId) {
        if (!current(runId)) return;
        // A rejected run has nothing to play: stop the playback runStarted's caller began.
        set({
          run: { ...get().run, status: "error", error: message },
          playback: { ...get().playback, playing: false },
        });
      },
      runCancelled(runId) {
        if (!current(runId)) return;
        set({
          run: { ...get().run, status: "cancelled" },
          playback: { ...get().playback, playing: false },
        });
      },
      loadRun(next, summary, buckets, runId, mode) {
        const parsed = parse(summary);
        set({
          doc: next,
          designId: undefined,
          dirty: false,
          selection: null,
          focus: firstFailing(parsed),
          notice: null,
          engineVersion: ENGINE_VERSION,
          past: [],
          future: [],
          run: { status: "done", request: next.request, runId, buckets, summary, parsed, mode },
          playback: { t_ns: frontierNs(buckets), playing: false, speed: 1 },
        });
      },

      play: () => set({ playback: { ...get().playback, playing: true } }),
      pause: () => set({ playback: { ...get().playback, playing: false } }),
      seek(t_ns) {
        const t = Math.min(Math.max(0, t_ns), frontierNs(get().run.buckets));
        set({ playback: { ...get().playback, t_ns: t } });
      },
      setSpeed: (speed) => set({ playback: { ...get().playback, speed } }),
      tick(dtMs) {
        const { playback, run } = get();
        if (!playback.playing) return;
        const frontier = frontierNs(run.buckets);
        const t_ns = advance(playback.t_ns, dtMs, playback.speed, frontier);
        // At the frontier a run that is still computing keeps playing: more buckets are coming.
        const atEnd = t_ns >= frontier && run.status !== "running";
        set({ playback: { ...playback, t_ns, playing: !atEnd } });
      },
    };
  });
}

export const isStale = (s: WorkspaceState): boolean =>
  s.run.request !== undefined && !sameInputs(s.run.request, toRunRequest(s.doc));

const issueCache = new WeakMap<WorkspaceDoc, Issue[]>();
/** The design's graph issues, computed once per doc object. */
export function designIssues(s: WorkspaceState): Issue[] {
  let issues = issueCache.get(s.doc);
  if (!issues) {
    issues = validateDesign(params(s.doc).design);
    issueCache.set(s.doc, issues);
  }
  return issues;
}
