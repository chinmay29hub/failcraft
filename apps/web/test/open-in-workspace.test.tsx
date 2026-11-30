import { render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";

afterEach(() => vi.resetModules());

test.each([
  [null, "Workspace coming soon"],
  ["/sim/flashsale/", "Preset coming soon"],
])("with no link and workspace path %s it says %s", async (path, label) => {
  vi.doMock("@/lib/site", () => ({ WORKSPACE_PATH: path }));
  const { OpenInWorkspace } = await import("@/components/open-in-workspace");
  render(<OpenInWorkspace href={null} />);
  expect(screen.getByText(label)).toBeTruthy();
});
