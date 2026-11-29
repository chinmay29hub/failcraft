"use client";

import { useDocsPage } from "fumadocs-ui/layouts/docs/page";
import type { ComponentProps } from "react";
import { cn } from "@/lib/utils";

/**
 * Copy of fumadocs-ui's docs page container with the outer <main> turned into a <div>: the root
 * layout already provides the page's one <main>. After a Fumadocs upgrade, diff it against
 * node_modules/fumadocs-ui/dist/layouts/docs/page/slots/container.js.
 */
export function DocsContainer(props: ComponentProps<"article">) {
  const { full } = useDocsPage();
  return (
    <div className="grid [grid-area:main] justify-items-center" data-layout-main="">
      <article
        data-layout-content=""
        data-full={full}
        {...props}
        id="nd-page"
        className={cn(
          "flex flex-col min-w-0 w-full max-w-[900px] px-4 py-6 gap-4 md:px-6 md:pt-8 xl:px-8 xl:pt-14",
          "md:in-data-[sidebar-collapsed=true]:pt-16 xl:in-data-[sidebar-collapsed=true]:pt-14",
          full && "max-w-[1168px]",
          props.className,
        )}
      >
        {props.children}
      </article>
    </div>
  );
}
