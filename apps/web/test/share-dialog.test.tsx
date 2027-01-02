import { validateParams } from "@failcraft/sim-flashsale-ui";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, test, vi } from "vitest";
import { ShareDialog } from "@/components/workspace/share-dialog";
import { canonical } from "@/lib/workspace/doc";
import { decodeShare } from "@/lib/workspace/share";
import { createWorkspaceStore } from "@/lib/workspace/store";
import { presetDoc, withStore } from "./fixtures";

afterEach(() => vi.unstubAllGlobals());

test("the share dialog's link decodes to the current document", async () => {
  const store = createWorkspaceStore(presetDoc());
  render(withStore(<ShareDialog open onOpenChange={vi.fn()} />, store));
  const url = ((await screen.findByLabelText("Share link")) as HTMLInputElement).value;
  const p = await decodeShare(new URL(url).hash.slice(3), validateParams);
  expect(canonical(p.doc)).toBe(canonical(store.getState().doc));
  expect(p.engine_version).toMatch(/^\d+\.\d+\.\d+/);
  expect(
    screen.getByText(
      "The link holds the design, scenario, seed and engine version. Results are recomputed when it opens.",
    ),
  ).toBeVisible();
});

test("a design over the limit shows the limit message", async () => {
  render(withStore(<ShareDialog open onOpenChange={vi.fn()} maxLength={10} />));
  expect(await screen.findByText(/This design is too large for a link \(/)).toHaveTextContent(
    /\(\d[\d,]* characters; the limit is 10\)\. Download it as a file instead\./,
  );
  expect(screen.queryByLabelText("Share link")).toBeNull();
  expect(screen.queryByRole("button", { name: "Copy link" })).toBeNull();
});

test("Copy link copies the URL and confirms", async () => {
  const user = userEvent.setup();
  const writeText = vi.fn(async () => {});
  vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
  render(withStore(<ShareDialog open onOpenChange={vi.fn()} />));
  const url = ((await screen.findByLabelText("Share link")) as HTMLInputElement).value;
  await user.click(screen.getByRole("button", { name: "Copy link" }));
  expect(writeText).toHaveBeenCalledWith(url);
  expect(await screen.findByRole("button", { name: "Copied" })).toBeVisible();
});

test("a failed copy asks for Ctrl+C on non-Mac platforms with the link selected", async () => {
  const user = userEvent.setup();
  vi.stubGlobal("navigator", {
    ...navigator,
    platform: "Win32",
    clipboard: {
      writeText: async () => {
        throw new Error("denied");
      },
    },
  });
  render(withStore(<ShareDialog open onOpenChange={vi.fn()} />));
  const input = (await screen.findByLabelText("Share link")) as HTMLInputElement;
  await user.click(screen.getByRole("button", { name: "Copy link" }));
  expect(await screen.findByText("Press Ctrl+C to copy")).toBeVisible();
  expect(input.selectionEnd).toBe(input.value.length);
  expect(input.selectionStart).toBe(0);
  await user.click(screen.getByRole("button", { name: "Copy embed code" }));
  expect(await screen.findAllByText("Press Ctrl+C to copy")).toHaveLength(2);
});

test("a failed copy asks for Command+C on macOS in share dialog and embed snippet", async () => {
  const user = userEvent.setup();
  vi.stubGlobal("navigator", {
    ...navigator,
    platform: "MacIntel",
    clipboard: {
      writeText: async () => {
        throw new Error("denied");
      },
    },
  });
  render(withStore(<ShareDialog open onOpenChange={vi.fn()} />));
  const input = (await screen.findByLabelText("Share link")) as HTMLInputElement;
  await user.click(screen.getByRole("button", { name: "Copy link" }));
  expect(await screen.findByText("Press Command+C to copy")).toBeVisible();
  expect(input.selectionEnd).toBe(input.value.length);
  expect(input.selectionStart).toBe(0);
  await user.click(screen.getByRole("button", { name: "Copy embed code" }));
  expect(await screen.findAllByText("Press Command+C to copy")).toHaveLength(2);
});

test("a design too large for a link offers a design file", async () => {
  const user = userEvent.setup();
  const createObjectURL = vi.fn(() => "blob:x");
  vi.stubGlobal("URL", Object.assign(URL, { createObjectURL, revokeObjectURL: vi.fn() }));
  const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (
    this: HTMLAnchorElement,
  ) {
    names.push(this.download);
  });
  const names: string[] = [];
  const store = createWorkspaceStore(presetDoc());
  render(withStore(<ShareDialog open onOpenChange={vi.fn()} maxLength={10} />, store));
  expect(await screen.findByText(/Download it as a file instead\./)).toBeVisible();
  await user.click(screen.getByRole("button", { name: "Download design file" }));
  await waitFor(() => expect(click).toHaveBeenCalledOnce());
  expect(names[0]).toBe("naive-checkout.failcraft-design.json");
  expect(createObjectURL).toHaveBeenCalledOnce();
});

test("a normal link has the design file button as a secondary action", async () => {
  render(withStore(<ShareDialog open onOpenChange={vi.fn()} />));
  await screen.findByLabelText("Share link");
  expect(screen.getByRole("button", { name: "Download design file" })).toBeVisible();
});

test("the share dialog offers an embed snippet with the same payload", async () => {
  render(withStore(<ShareDialog open onOpenChange={vi.fn()} />));
  const url = ((await screen.findByLabelText("Share link")) as HTMLInputElement).value;
  const payload = new URL(url).hash.slice(3);
  const code = (screen.getByLabelText("Embed") as HTMLTextAreaElement).value;
  expect(code).toContain(`/embed/#d=${payload}"`);
  expect(code).toContain('title="Failcraft: naive-checkout"');
  expect(screen.getByRole("button", { name: "Copy embed code" })).toBeVisible();
  expect(
    screen.getByText("Embeds load from failcraft.vercel.app and replay with its engine."),
  ).toBeVisible();
});

test("a design too large for a link offers no embed snippet", async () => {
  render(withStore(<ShareDialog open onOpenChange={vi.fn()} maxLength={10} />));
  expect(await screen.findByText(/Download it as a file instead\./)).toBeVisible();
  expect(screen.queryByLabelText("Embed")).toBeNull();
});
