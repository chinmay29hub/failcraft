import type { EngineClient, RunHandle } from "@failcraft/engine-client";
import type { RunRequest, RunSummary, RunUpdate } from "@failcraft/schema-ts";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { renderToString } from "react-dom/server";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { EmbedPlayer } from "@/components/embed/embed-player";
import { ENGINE_VERSION } from "@/lib/engine-version.generated";
import { fixtureRun, presetDoc } from "./fixtures";

/** A hand-built engine client (run-controller.test.ts's pattern): the test drives the run. */
function fakeClient(info = { engine_version: ENGINE_VERSION, sims: ["flashsale"] }) {
  const f = {
    started: false,
    onUpdates: (_u: RunUpdate[]) => {},
    resolve: (_s: RunSummary) => {},
    client: {
      crashed: false,
      info: vi.fn(async () => ({ ...info, protocol_version: 1, schema_version: 1 })),
      dispose() {},
      run(_req: RunRequest, onUpdates: (u: RunUpdate[]) => void): RunHandle {
        f.started = true;
        f.onUpdates = onUpdates;
        return {
          done: new Promise<RunSummary>((res) => {
            f.resolve = res;
          }),
          cancel() {},
        };
      },
    } satisfies EngineClient,
  };
  return f;
}

const matchMedia = window.matchMedia;
beforeEach(() => history.replaceState(null, "", "#preset=01-naive-rmw"));
afterEach(() => {
  window.matchMedia = matchMedia;
  history.replaceState(null, "", location.pathname);
});

/** Renders the player, presses Run, then streams and finishes the fixture run. */
async function play(fake = fakeClient()) {
  render(<EmbedPlayer client={() => fake.client} />);
  await userEvent.click(await screen.findByRole("button", { name: "Run simulation" }));
  await waitFor(() => expect(fake.started).toBe(true));
  const { buckets, summary } = fixtureRun(presetDoc());
  fake.onUpdates([{ type: "metrics", buckets }]);
  fake.resolve(summary);
  return fake;
}

test("the player shows a loading status until the controls are ready", async () => {
  const container = document.body.appendChild(document.createElement("div"));
  container.innerHTML = renderToString(<EmbedPlayer />);
  expect(screen.getByText("Loading player…")).toBeVisible();
  const status = screen.getByRole("status");
  expect(status).toBeEmptyDOMElement();

  render(<EmbedPlayer />, { container, hydrate: true });
  expect(screen.getByRole("status")).toBe(status);
  expect(status).toBeVisible();
  expect(screen.getByText("Loading player…")).toBe(status);
  expect(container.querySelector('[aria-busy="true"]')).toBeInTheDocument();
  expect(status.closest('[aria-busy="true"]')).toBeNull();

  expect(await screen.findByRole("button", { name: "Run simulation" })).toBeVisible();
  expect(screen.queryByText(/Loading player/)).not.toBeInTheDocument();
  expect(container.querySelector('[aria-busy="true"]')).toBeNull();
});

test("the player shows four key metrics", async () => {
  await play();
  for (const id of ["orders", "oversold", "stock_left", "p99"])
    expect(await screen.findByTestId(`stat-${id}`)).toBeVisible();
  expect(screen.queryByTestId("stat-pool_wait")).toBeNull();
  expect(screen.getByRole("heading", { level: 1, name: "naive-checkout" })).toBeVisible();
  expect(screen.getByText("Exact (modelled)")).toBeVisible();
});

test("the player autoplays and pauses", async () => {
  const user = userEvent.setup();
  await play();
  expect(await screen.findByText("1 of 3 checks failing")).toBeVisible();
  await user.click(screen.getByRole("button", { name: "Pause" }));
  expect(screen.getByRole("button", { name: "Play" })).toBeVisible();
});

test("the player lands on the final state under reduced motion", async () => {
  window.matchMedia = (q) => ({ ...matchMedia(q), matches: /reduce/.test(q) }) as MediaQueryList;
  await play();
  expect(await screen.findByText("10.000s / 10.000s")).toBeVisible();
  expect(screen.getByRole("button", { name: "Play" })).toBeVisible();
});

test("the player shows the engine error", async () => {
  const fake = fakeClient({ engine_version: ENGINE_VERSION, sims: ["toy.single-queue"] });
  render(<EmbedPlayer client={() => fake.client} />);
  await userEvent.click(await screen.findByRole("button", { name: "Run simulation" }));
  expect(await screen.findByRole("alert")).toHaveTextContent(
    `This engine build (v${ENGINE_VERSION}) has no FlashSale simulation.`,
  );
  expect(fake.started).toBe(false);
});

test("the player opens the workspace in a new tab", async () => {
  await play();
  const link = await screen.findByRole("link", { name: /Open in Failcraft/ });
  expect(link).toHaveAttribute("href", "/sim/flashsale/#preset=01-naive-rmw");
  expect(link).toHaveAttribute("target", "_blank");
  expect(link).toHaveAttribute("rel", "noopener");
  // jsdom's name computation drops the space a browser keeps between inline spans.
  expect(link).toHaveAccessibleName(/^Open in Failcraft ?\(opens in a new tab\)$/);
  expect(link).toHaveTextContent("Open in Failcraft (opens in a new tab)");
});

test("the player shows the refusal for a saved run and does not run", async () => {
  history.replaceState(null, "", "#run=abc");
  const fake = fakeClient();
  render(<EmbedPlayer client={() => fake.client} />);
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "Embeds open presets and share links only.",
  );
  expect(screen.getByRole("heading", { level: 1, name: "naive-checkout" })).toBeVisible();
  expect(fake.client.info).not.toHaveBeenCalled();
  expect(fake.started).toBe(false);
});

test("the player runs without crypto.randomUUID (a frame in an http page)", async () => {
  const uuid = crypto.randomUUID;
  Object.defineProperty(crypto, "randomUUID", { value: undefined, configurable: true });
  try {
    await play();
    expect(await screen.findByText("1 of 3 checks failing")).toBeVisible();
  } finally {
    Object.defineProperty(crypto, "randomUUID", { value: uuid, configurable: true });
  }
});

test("the player waits for Run: opening it starts nothing", async () => {
  const fake = fakeClient();
  render(<EmbedPlayer client={() => fake.client} />);
  expect(await screen.findByRole("button", { name: "Run simulation" })).toBeVisible();
  expect(screen.getByText(/Nothing has run yet/)).toBeVisible();
  expect(fake.started).toBe(false);
});
