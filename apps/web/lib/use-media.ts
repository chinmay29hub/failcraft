import { useSyncExternalStore } from "react";

/** Subscribes to a media query. False during prerender (no `window`). */
export function useMediaQuery(q: string): boolean {
  return useSyncExternalStore(
    (notify) => {
      const m = window.matchMedia(q);
      m.addEventListener("change", notify);
      return () => m.removeEventListener("change", notify);
    },
    () => window.matchMedia(q).matches,
    () => false,
  );
}

export const prefersReducedMotion = (): boolean =>
  typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
