import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { Breadcrumb } from "@/components/workspace/breadcrumb";
import { saveDesign } from "@/lib/workspace/storage";
import { createWorkspaceStore } from "@/lib/workspace/store";
import { presetDoc, wipeStorage, withStore } from "./fixtures";

let slot: HTMLElement;
beforeEach(async () => {
  await wipeStorage();
  slot = document.body.appendChild(document.createElement("div"));
  slot.id = "topbar-slot";
});
afterEach(() => slot.remove());

const doc = presetDoc();

test("breadcrumb renders into the top bar slot and lists presets and recent designs", async () => {
  const user = userEvent.setup();
  const onOpen = vi.fn();
  await saveDesign({
    id: "mine",
    sim: "flashsale",
    name: "my checkout",
    doc,
    createdAt: 1,
    updatedAt: Date.now() - 2 * 3_600_000,
  });
  render(withStore(<Breadcrumb onOpen={onOpen} onManage={vi.fn()} />, createWorkspaceStore(doc)));

  const nav = await within(slot).findByRole("navigation", { name: "Breadcrumb" });
  expect(nav).toHaveTextContent("Flash sale");
  const trigger = within(nav).getByRole("button", { name: /naive-checkout/ });
  await user.click(trigger);

  const menu = await screen.findByRole("menu");
  expect(within(menu).getByText("Presets")).toBeInTheDocument();
  expect(within(menu).getByText("Your designs")).toBeInTheDocument();
  const presets = within(menu).getAllByRole("menuitemradio");
  expect(presets).toHaveLength(17);
  expect(within(menu).getByRole("menuitemradio", { name: "naive-checkout" })).toBeChecked();
  expect(within(menu).getByRole("menuitemradio", { name: "select-for-update" })).not.toBeChecked();

  const mine = await within(menu).findByRole("menuitem", { name: /my checkout/ });
  expect(mine).toHaveTextContent("2 hours ago");

  await user.click(mine);
  expect(onOpen).toHaveBeenCalledExactlyOnceWith({ kind: "design", id: "mine" });
});

test("choosing a preset opens it, and an empty list says so", async () => {
  const user = userEvent.setup();
  const onOpen = vi.fn();
  render(withStore(<Breadcrumb onOpen={onOpen} onManage={vi.fn()} />, createWorkspaceStore(doc)));
  await user.click(await screen.findByRole("button", { name: /naive-checkout/ }));
  expect(await screen.findByRole("menuitem", { name: "No saved designs yet" })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
  await user.click(screen.getByRole("menuitemradio", { name: "select-for-update" }));
  expect(onOpen).toHaveBeenCalledExactlyOnceWith({ kind: "preset", id: "02-select-for-update" });
});

test("it renders nothing without a slot", () => {
  slot.remove();
  const { container } = render(
    withStore(<Breadcrumb onOpen={vi.fn()} onManage={vi.fn()} />, createWorkspaceStore(doc)),
  );
  expect(container).toBeEmptyDOMElement();
  expect(screen.queryByRole("navigation")).not.toBeInTheDocument();
});

test("Manage designs opens the dialog", async () => {
  const user = userEvent.setup();
  const onManage = vi.fn();
  render(withStore(<Breadcrumb onOpen={vi.fn()} onManage={onManage} />, createWorkspaceStore(doc)));
  await user.click(await screen.findByRole("button", { name: /naive-checkout/ }));
  await user.click(await screen.findByRole("menuitem", { name: "Manage designs…" }));
  expect(onManage).toHaveBeenCalledOnce();
});
