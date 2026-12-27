"use client";

import { TOKEN_STATUS } from "@failcraft/engine-client";
import type { FlashSaleParams } from "@failcraft/schema-ts";
import { useReactFlow } from "@xyflow/react";
import type { Application, Particle, ParticleContainer } from "pixi.js";
import { useEffect, useRef, useState } from "react";
import { useWorkspaceStore } from "@/components/workspace/workspace-provider";
import { type Rect, type TokenScene, tokenPositions } from "@/lib/workspace/tokens";

const NODE_W = 200;
const NODE_H = 136;
const DOT_PX = 3;
const COUNT_EVERY_MS = 250;

let toldUnavailable = false;

/**
 * Request dots over the canvas, drawn by PixiJS in screen space (a dot stays 3px at every zoom).
 * Decorative: the checks and events carry the same facts in text.
 */
export type TokenLayerState = "starting" | "ready" | "unavailable";

export default function TokenLayer({ onState }: { onState?(s: TokenLayerState): void } = {}) {
  const store = useWorkspaceStore();
  const { getNodes, getViewport } = useReactFlow();
  const host = useRef<HTMLDivElement>(null);
  const [state, setState] = useState<TokenLayerState>("starting");
  const [count, setCount] = useState(0);
  useEffect(() => onState?.(state), [onState, state]);

  useEffect(() => {
    const el = host.current;
    if (!el) return;
    let dead = false;
    let app: Application | undefined;
    let inited = false;

    (async () => {
      try {
        // CSP: no eval / new Function in the renderer. pixi.js ships `init.d.ts` beside `init.mjs`,
        // which bundler resolution does not pair, so the import has no types.
        // @ts-expect-error untyped side-effect module
        await import("pixi.js/unsafe-eval");
        const pixi = await import("pixi.js");
        app = new pixi.Application();
        await app.init({ backgroundAlpha: 0, resizeTo: el, antialias: true });
        inited = true;
        if (dead) {
          app.destroy(true);
          return;
        }
        el.appendChild(app.canvas);

        const css = getComputedStyle(el);
        const colour = (v: string) => css.getPropertyValue(v).trim() || "#ffffff";
        const tints: Record<number, string> = {
          [TOKEN_STATUS.moving]: colour("--accent"),
          [TOKEN_STATUS.ok]: colour("--accent"),
          [TOKEN_STATUS.rejected]: colour("--gray-900"),
          [TOKEN_STATUS.failed]: colour("--red"),
        };
        const dot = new pixi.Graphics().circle(0, 0, DOT_PX / 2).fill(0xffffff);
        const texture = app.renderer.generateTexture({
          target: dot,
          resolution: window.devicePixelRatio || 1,
          antialias: true,
        });
        dot.destroy();
        const container: ParticleContainer = new pixi.ParticleContainer({
          texture,
          dynamicProperties: { position: true, color: true },
        });
        app.stage.addChild(container);

        const pool: Particle[] = [];
        let out: Float32Array = new Float32Array(3 * 1024);
        let shown = 0;
        let countedAt = Number.NEGATIVE_INFINITY;
        let lastCount = -1;

        app.ticker.add(() => {
          const { run, playback } = store.getState();
          let n = 0;
          if (run.tokens && run.request) {
            const { design } = run.request.params as FlashSaleParams;
            const nodes = new Map(getNodes().map((node) => [node.id, node]));
            const scene: TokenScene = {
              boxIds: design.boxes.map((b) => b.id),
              links: design.links,
              rect(id): Rect | undefined {
                const node = nodes.get(id);
                if (!node) return undefined;
                return {
                  x: node.position.x,
                  y: node.position.y,
                  w: node.measured?.width ?? NODE_W,
                  h: node.measured?.height ?? NODE_H,
                };
              },
            };
            const res = tokenPositions(run.tokens, playback.t_ns, scene, out);
            out = res.out;
            n = res.count;
          }
          const { x, y, zoom } = getViewport();
          while (pool.length < n)
            pool.push(new pixi.Particle({ texture, anchorX: 0.5, anchorY: 0.5 }));
          for (let i = 0; i < n; i++) {
            const p = pool[i];
            p.x = out[3 * i] * zoom + x;
            p.y = out[3 * i + 1] * zoom + y;
            p.tint = tints[out[3 * i + 2]] ?? tints[TOKEN_STATUS.moving];
          }
          if (n !== shown) {
            container.particleChildren.length = 0;
            for (let i = 0; i < n; i++) container.particleChildren.push(pool[i]);
            container.update();
            shown = n;
          }
          const now = performance.now();
          if (n !== lastCount && now - countedAt >= COUNT_EVERY_MS) {
            countedAt = now;
            lastCount = n;
            setCount(n);
          }
        });
        setState("ready");
      } catch (e) {
        if (dead) return;
        if (!toldUnavailable) {
          toldUnavailable = true;
          console.info("workspace: request tokens are unavailable (no WebGL)", e);
        }
        setState("unavailable");
      }
    })();

    return () => {
      dead = true;
      if (inited) app?.destroy(true);
    };
  }, [store, getNodes, getViewport]);

  return (
    <div
      ref={host}
      data-testid="token-layer"
      data-state={state}
      data-token-count={count}
      aria-hidden="true"
      className="pointer-events-none absolute inset-0 z-[5]"
    />
  );
}
