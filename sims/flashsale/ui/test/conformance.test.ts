import type { RunRequest } from "@failcraft/schema-ts";
import { expect, test } from "vitest";
import { DEFAULT_SCENARIO, presetRequest } from "../src";
import vectors from "./validation-vectors.json";
import { loadEngine } from "./wasm";

// The Rust validator agrees with the TS mirror: same verdicts and, for rejections, the same message.
test("engine accepts exactly the vectors marked ok", () => {
  const { Runner } = loadEngine();
  const base = presetRequest("01-naive-rmw") as RunRequest;
  for (const c of vectors.cases) {
    const build = () =>
      new Runner(
        JSON.stringify({ ...base, params: { design: c.design, scenario: DEFAULT_SCENARIO } }),
      ).free();
    if (c.ok) expect(build, c.name).not.toThrow();
    else expect(build, c.name).toThrow(c.message);
  }
});
