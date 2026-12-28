"use client";

import { ArrowUp } from "lucide-react";
import { useEffect, useState } from "react";

/** Docs page extras: a "Back to top" button on long pages and copy feedback on heading anchors. */
export function DocsExtras() {
  const [showTop, setShowTop] = useState(false);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    const onScroll = () => setShowTop(window.scrollY > window.innerHeight * 1.5);
    onScroll();
    window.addEventListener("scroll", onScroll, { passive: true });
    return () => window.removeEventListener("scroll", onScroll);
  }, []);

  // Closing the Cmd+K search leaves focus on <body>: put it back on the search trigger.
  useEffect(() => {
    const obs = new MutationObserver(() => {
      if (document.activeElement === document.body && !document.querySelector("[role=dialog]"))
        document.querySelector<HTMLElement>("[data-search-full], [data-search]")?.focus();
    });
    obs.observe(document.body, { childList: true });
    return () => obs.disconnect();
  }, []);

  useEffect(() => {
    let timer: number | undefined;
    const onClick = (e: MouseEvent) => {
      const a = (e.target as Element).closest<HTMLAnchorElement>(
        "#nd-page :is(h2,h3,h4) a[href^='#']",
      );
      if (!a || !navigator.clipboard) return;
      navigator.clipboard
        .writeText(new URL(a.getAttribute("href") as string, location.href).href)
        .then(
          () => {
            setCopied(true);
            window.clearTimeout(timer);
            timer = window.setTimeout(() => setCopied(false), 1800);
          },
          () => {},
        );
    };
    document.addEventListener("click", onClick);
    return () => {
      document.removeEventListener("click", onClick);
      window.clearTimeout(timer);
    };
  }, []);

  return (
    <>
      <p
        role="status"
        className={
          copied
            ? "fixed bottom-6 left-1/2 z-50 -translate-x-1/2 rounded-md bg-gray-100 px-3 py-2 text-[13px] shadow-[var(--line)]"
            : "sr-only"
        }
      >
        {copied ? "Link copied" : ""}
      </p>
      {showTop && (
        <button
          type="button"
          onClick={() =>
            window.scrollTo({
              top: 0,
              behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth",
            })
          }
          className="fixed bottom-6 right-4 z-40 inline-flex h-11 items-center gap-1.5 rounded-full bg-bg-100 px-4 text-[13px] text-gray-900 shadow-[var(--line)] transition-colors hover:bg-gray-100 hover:text-gray-1000 sm:right-8"
        >
          <ArrowUp aria-hidden="true" className="size-4" />
          Back to top
        </button>
      )}
    </>
  );
}
