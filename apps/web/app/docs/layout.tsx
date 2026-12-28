import { DocsLayout } from "fumadocs-ui/layouts/docs";
import { RootProvider } from "fumadocs-ui/provider/next";
import type { ReactNode } from "react";
import DocsSearchDialog from "@/components/docs-search";
import { docsTree } from "@/lib/source";

// The provider lives here, not in the root layout: its Cmd+K hotkey must not reach the workspace.
export default function Layout({ children }: { children: ReactNode }) {
  return (
    <RootProvider theme={{ enabled: false }} search={{ SearchDialog: DocsSearchDialog }}>
      <DocsLayout
        tree={docsTree()}
        nav={{ title: "Docs", url: "/docs/" }}
        themeSwitch={{ enabled: false }}
      >
        {children}
      </DocsLayout>
    </RootProvider>
  );
}
