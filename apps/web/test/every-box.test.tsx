import { type BoxKind, CATALOGUE, validateDesign } from "@failcraft/sim-flashsale-ui";
import { render, screen } from "@testing-library/react";
import { expect, test } from "vitest";
import { Inspector } from "@/components/workspace/inspector/inspector";
import { params } from "@/lib/workspace/load";
import { createWorkspaceStore, designIssues } from "@/lib/workspace/store";
import { presetDoc, withStore } from "./fixtures";

const KINDS = Object.keys(CATALOGUE) as BoxKind[];

test.each(KINDS)(
  "adding a %s box then removing it restores the design and never throws",
  (kind) => {
    const store = createWorkspaceStore(presetDoc());
    const before = structuredClone(params(store.getState().doc).design);
    const id = store.getState().addBox(kind, { x: 10, y: 10 });
    expect(params(store.getState().doc).design.boxes.some((b) => b.id === id)).toBe(true);
    expect(() => designIssues(store.getState())).not.toThrow();
    expect(() => validateDesign(params(store.getState().doc).design)).not.toThrow();
    store.getState().removeBox(id);
    const after = params(store.getState().doc).design;
    expect(after.boxes.map((b) => b.id).sort()).toEqual(before.boxes.map((b) => b.id).sort());
    expect(after.links).toEqual(before.links);
    expect(store.getState().doc.layout[id]).toBeUndefined();
    expect(store.getState().selection).toBeNull();
  },
);

test.each(KINDS)("the inspector renders a freshly added %s box", (kind) => {
  const store = createWorkspaceStore(presetDoc());
  const id = store.getState().addBox(kind, { x: 10, y: 10 });
  expect(store.getState().selection).toEqual({ kind: "box", id });
  const { unmount } = render(withStore(<Inspector />, store));
  expect(screen.getByRole("heading", { level: 2 })).toBeVisible();
  unmount();
});
