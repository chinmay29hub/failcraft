import type { EngineInfo, RunRequest, RunUpdate } from "@failcraft/schema-ts";
import { afterEach, describe, expect, test, vi } from "vitest";
import { PROTOCOL_VERSION } from "../src/protocol";
import {
  createRealClient,
  type EventSourceLike,
  NO_SESSION,
  NOT_CLI,
  type Session,
} from "../src/real-client";

const engine: EngineInfo = {
  engine_version: "t",
  protocol_version: PROTOCOL_VERSION,
  schema_version: 1,
  sims: ["flashsale"],
};
const session: Session = { csrf: "secret", cli_version: "0.0.0", engine, stack: null };
const req = { sim: "flashsale", params: {} } as unknown as RunRequest;
const summary = { output_hash: "h" } as never;

type Call = { url: string; init?: RequestInit };

/** A route value for a non-2xx reply with a text body. */
const reply = (status: number, body: string) => ({ __reply: { status, body } });
type Reply = ReturnType<typeof reply>;

/** Routes by "METHOD path"; a number is an empty response with that status. */
function fakeFetch(routes: Record<string, unknown>) {
  const calls: Call[] = [];
  const f = (async (url: string, init?: RequestInit) => {
    calls.push({ url, init });
    let r = routes[`${init?.method ?? "GET"} ${url}`] ?? 404;
    if (Array.isArray(r)) r = r.length > 1 ? r.shift() : r[0]; // a sequence: the last repeats
    const rep = (r as Reply).__reply;
    const status = rep?.status ?? (typeof r === "number" ? r : 200);
    return {
      ok: status >= 200 && status < 300,
      status,
      json: async () => r,
      text: async () => rep?.body ?? "",
    };
  }) as unknown as typeof fetch;
  return { f, calls };
}

class FakeES implements EventSourceLike {
  static all: FakeES[] = [];
  closed = false;
  private h: Record<string, ((e: never) => void)[]> = {};
  constructor(public url: string) {
    FakeES.all.push(this);
  }
  addEventListener(t: string, f: (e: never) => void) {
    this.h[t] = [...(this.h[t] ?? []), f];
  }
  close() {
    this.closed = true;
  }
  emit(t: string, e: unknown) {
    for (const f of this.h[t] ?? []) f(e as never);
  }
  send(updates: RunUpdate[]) {
    this.emit("updates", { data: JSON.stringify(updates) });
  }
}

const setup = (routes: Record<string, unknown> = {}) => {
  FakeES.all = [];
  const net = fakeFetch({
    "GET /api/session": session,
    "POST /api/runs": { id: "r1" },
    "POST /api/runs/r1/cancel": 202,
    ...routes,
  });
  const client = createRealClient({ fetch: net.f, EventSource: FakeES });
  return { client, ...net };
};
const opened = async () => {
  await expect.poll(() => FakeES.all.length).toBe(1);
  return FakeES.all[0];
};
const csrfOf = (c?: Call) =>
  (c?.init?.headers as Record<string, string> | undefined)?.["X-Failcraft-CSRF"];
const done: RunUpdate = { type: "done", summary };

describe("real client", () => {
  test("session 401 rejects with NO_SESSION; 404 with NOT_CLI", async () => {
    await expect(setup({ "GET /api/session": 401 }).client.session()).rejects.toThrow(NO_SESSION);
    await expect(setup({ "GET /api/session": 404 }).client.session()).rejects.toThrow(NOT_CLI);
  });

  test("session is cached and sent same-origin", async () => {
    const { client, calls } = setup();
    expect(await client.session()).toEqual(session);
    await client.session();
    expect(calls).toHaveLength(1);
    expect(calls[0].init?.credentials).toBe("same-origin");
    expect(await client.info()).toEqual(engine);
  });

  test("run posts {request} with the CSRF header and opens /api/runs/<id>/events", async () => {
    const { client, calls } = setup();
    const h = client.run(req, () => {});
    const es = await opened();
    const post = calls.find((c) => c.init?.method === "POST");
    expect(post?.url).toBe("/api/runs");
    expect(JSON.parse(post?.init?.body as string)).toEqual({ request: req });
    expect(csrfOf(post)).toBe("secret");
    expect(es.url).toBe("/api/runs/r1/events");
    es.send([done]);
    await h.done;
  });

  test("updates are forwarded; done resolves and closes", async () => {
    const { client } = setup();
    const got: RunUpdate[][] = [];
    const h = client.run(req, (u) => got.push(u));
    const es = await opened();
    const progress: RunUpdate = { type: "progress", events_processed: 1, now_ns: 2 };
    es.send([progress]);
    expect(es.closed).toBe(false);
    es.send([done]);
    await expect(h.done).resolves.toEqual(summary);
    expect(got).toEqual([[progress], [done]]);
    expect(es.closed).toBe(true);
  });

  test("an error update rejects and closes", async () => {
    const { client } = setup();
    const h = client.run(req, () => {});
    const es = await opened();
    es.send([{ type: "error", message: "boom" }]);
    await expect(h.done).rejects.toThrow("boom");
    expect(es.closed).toBe(true);
  });

  test("a connection error before done rejects with 'lost connection to failcraft'", async () => {
    const { client } = setup();
    const h = client.run(req, () => {});
    const es = await opened();
    es.emit("error", {});
    await expect(h.done).rejects.toThrow("lost connection to failcraft");
    expect(es.closed).toBe(true);
  });

  test("a connection error after done changes nothing", async () => {
    const { client } = setup();
    const h = client.run(req, () => {});
    const es = await opened();
    es.send([done]);
    es.emit("error", {});
    await expect(h.done).resolves.toEqual(summary);
  });

  test("cancel posts cancel with CSRF and closes", async () => {
    const { client, calls } = setup();
    const h = client.run(req, () => {});
    const es = await opened();
    h.cancel();
    await expect(h.done).rejects.toThrow("run cancelled");
    expect(es.closed).toBe(true);
    const c = calls.find((x) => x.url === "/api/runs/r1/cancel");
    expect(c?.init?.method).toBe("POST");
    expect(csrfOf(c)).toBe("secret");
  });

  test("cancel before the start request is sent never starts a run", async () => {
    const { client, calls } = setup();
    const h = client.run(req, () => {});
    h.cancel();
    await expect(h.done).rejects.toThrow("run cancelled");
    await client.session();
    await new Promise((r) => setTimeout(r, 10));
    expect(calls.some((c) => c.init?.method === "POST")).toBe(false);
    expect(FakeES.all).toHaveLength(0);
  });

  test("cancel while the start request is in flight cancels the started run", async () => {
    const { client, calls, f } = setup();
    let release: () => void = () => {};
    const gate = new Promise<void>((r) => {
      release = r;
    });
    let inFlight = false;
    const gated = createRealClient({
      EventSource: FakeES,
      fetch: (async (url: string, init?: RequestInit) => {
        if (init?.method === "POST" && url === "/api/runs") {
          inFlight = true;
          await gate;
        }
        return f(url, init);
      }) as typeof fetch,
    });
    const h = gated.run(req, () => {});
    await expect.poll(() => inFlight).toBe(true);
    h.cancel();
    release();
    await expect(h.done).rejects.toThrow("run cancelled");
    await expect.poll(() => calls.some((c) => c.url === "/api/runs/r1/cancel")).toBe(true);
    expect(FakeES.all).toHaveLength(0);
    client.dispose();
  });

  test("a rejected start (409) rejects the run", async () => {
    const { client } = setup({ "POST /api/runs": 409 });
    await expect(client.run(req, () => {}).done).rejects.toThrow("409");
    expect(FakeES.all).toHaveLength(0);
  });

  describe("409 while a cancelled run is stopping", () => {
    afterEach(() => vi.useRealTimers());
    const busy = reply(409, '{"error":"run_in_progress"}');
    const legacy = reply(409, "another run is in progress\n");
    const starts = (calls: Call[]) => calls.filter((c) => c.url === "/api/runs").length;

    test.each([
      ["coded", busy],
      ["legacy text", legacy],
    ])("retries the start every second until it is accepted (%s body)", async (_n, body) => {
      vi.useFakeTimers();
      const { client, calls } = setup({ "POST /api/runs": [body, body, { id: "r1" }] });
      const waiting: boolean[] = [];
      const h = client.run(
        req,
        () => {},
        undefined,
        (w) => waiting.push(w),
      );
      await vi.advanceTimersByTimeAsync(0);
      expect(starts(calls)).toBe(1);
      expect(waiting).toEqual([true]);
      await vi.advanceTimersByTimeAsync(999);
      expect(starts(calls)).toBe(1);
      await vi.advanceTimersByTimeAsync(1);
      expect(starts(calls)).toBe(2);
      await vi.advanceTimersByTimeAsync(1000);
      expect(starts(calls)).toBe(3);
      expect(waiting).toEqual([true, false]);
      expect(FakeES.all).toHaveLength(1);
      FakeES.all[0].send([done]);
      await h.done;
    });

    test("gives up after 30 s", async () => {
      vi.useFakeTimers();
      const { client, calls } = setup({ "POST /api/runs": busy });
      const waiting: boolean[] = [];
      const h = client.run(
        req,
        () => {},
        undefined,
        (w) => waiting.push(w),
      );
      const failed = expect(h.done).rejects.toThrow("still stopping");
      await vi.advanceTimersByTimeAsync(40_000);
      await failed;
      expect(starts(calls)).toBe(31);
      expect(waiting).toEqual([true, false]);
      expect(FakeES.all).toHaveLength(0);
    });

    test("cancel while waiting stops the retries and starts nothing", async () => {
      vi.useFakeTimers();
      const { client, calls } = setup({ "POST /api/runs": busy });
      const h = client.run(req, () => {});
      await vi.advanceTimersByTimeAsync(1500);
      expect(starts(calls)).toBe(2);
      h.cancel();
      await expect(h.done).rejects.toThrow("run cancelled");
      await vi.advanceTimersByTimeAsync(5000);
      expect(starts(calls)).toBe(2);
      expect(calls.some((c) => c.url.endsWith("/cancel"))).toBe(false);
    });

    test("other 409s (no stack, other design) are not retried", async () => {
      vi.useFakeTimers();
      const { client, calls } = setup({ "POST /api/runs": reply(409, "no stack is up\n") });
      const h = client.run(req, () => {});
      const failed = expect(h.done).rejects.toThrow("409");
      await vi.advanceTimersByTimeAsync(5000);
      await failed;
      expect(starts(calls)).toBe(1);
    });
  });

  test("protocol mismatch rejects", async () => {
    const bad = { ...session, engine: { ...engine, protocol_version: PROTOCOL_VERSION + 1 } };
    const { client, calls } = setup({ "GET /api/session": bad });
    await expect(client.info()).rejects.toThrow("protocol mismatch");
    await expect(client.run(req, () => {}).done).rejects.toThrow("protocol mismatch");
    expect(calls.some((c) => c.init?.method === "POST")).toBe(false);
  });

  test("malformed updates reject the run, close the stream and cancel the server run", async () => {
    const { client, calls } = setup();
    const h = client.run(req, () => {});
    const es = await opened();
    es.emit("updates", { data: "{not json" });
    await expect(h.done).rejects.toThrow("malformed");
    expect(es.closed).toBe(true);
    await expect.poll(() => calls.some((c) => c.url === "/api/runs/r1/cancel")).toBe(true);
  });

  test("dispose rejects every pending run with 'engine client disposed'", async () => {
    const { client } = setup();
    const started = client.run(req, () => {});
    await opened();
    const starting = client.run(req, () => {}); // still before its stream opens
    client.dispose();
    await expect(started.done).rejects.toThrow("engine client disposed");
    await expect(starting.done).rejects.toThrow("engine client disposed");
  });

  test("dispose closes every open stream; crashed is false", async () => {
    const { client } = setup();
    const h = client.run(req, () => {});
    h.done.catch(() => {});
    const es = await opened();
    client.dispose();
    expect(es.closed).toBe(true);
    expect(client.crashed).toBe(false);
  });
});
