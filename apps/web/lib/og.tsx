import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { ImageResponse } from "next/og";
import { SITE_URL } from "./site";

const font = (file: string) => readFile(join(process.cwd(), "node_modules/geist/dist/fonts", file));

const CYAN = "#22d3ee";
const RED = "#ff6166";

/** Accent per section so shared links are easy to tell apart. */
function accentFor(eyebrow: string): string {
  if (eyebrow.startsWith("Story")) return "#f2a40d";
  if (eyebrow.startsWith("Scenarios")) return "#a78bfa";
  if (eyebrow.includes("Box")) return "#60a5fa";
  return CYAN;
}

/** Stable 0..1 hash so each page gets its own curve, with no randomness at build. */
function seeded(text: string): () => number {
  let h = 2166136261;
  for (const c of text) h = Math.imul(h ^ c.charCodeAt(0), 16777619);
  return () => {
    h = Math.imul(h ^ (h >>> 15), 2246822507);
    h = Math.imul(h ^ (h >>> 13), 3266489909);
    h ^= h >>> 16;
    return (h >>> 0) / 4294967296;
  };
}

/** A tiny "incident" chart: healthy load line, then the failing metric breaks away. */
function Chart({ seed, accent }: { seed: string; accent: string }) {
  const rnd = seeded(seed);
  const W = 460;
  const H = 300;
  const n = 24;
  const breakAt = 12 + Math.floor(rnd() * 5);
  const load: string[] = [];
  const bad: string[] = [];
  let breakY = 0;
  for (let i = 0; i < n; i++) {
    const x = (i / (n - 1)) * W;
    const t = i / (n - 1);
    const y = (0.82 - 0.62 * t ** 0.8 + (rnd() - 0.5) * 0.07) * H;
    load.push(`${i === 0 ? "M" : "L"}${x.toFixed(1)} ${y.toFixed(1)}`);
    if (i === breakAt) breakY = y;
    if (i >= breakAt) {
      const u = (i - breakAt) / (n - 1 - breakAt);
      const yb = breakY + (H * 0.95 - breakY) * u ** 1.6 + (rnd() - 0.5) * 0.02 * H;
      bad.push(`${bad.length === 0 ? "M" : "L"}${x.toFixed(1)} ${yb.toFixed(1)}`);
    }
  }
  const bx = (breakAt / (n - 1)) * W;
  return (
    <svg width={W} height={H} viewBox={`0 0 ${W} ${H}`} role="img" aria-label="Failure chart">
      {[0.2, 0.4, 0.6, 0.8].map((g) => (
        <line key={g} x1="0" x2={W} y1={g * H} y2={g * H} stroke="#1f1f1f" strokeWidth="1" />
      ))}
      <line x1={bx} x2={bx} y1="0" y2={H} stroke={RED} strokeWidth="1.5" strokeDasharray="5 6" />
      <path d={load.join(" ")} fill="none" stroke={accent} strokeWidth="4" strokeLinecap="round" />
      <path d={bad.join(" ")} fill="none" stroke={RED} strokeWidth="4" strokeLinecap="round" />
      <circle cx={bx} cy={breakY} r="9" fill={RED} stroke="#050505" strokeWidth="3" />
    </svg>
  );
}

const CHIPS = ["Deterministic", "Runs in your browser"];

/** 1200x630 card: dark grid, accent glow, an incident chart, text only. No third-party logos; only the original Failcraft mark. */
export async function renderOgImage({
  eyebrow,
  title,
}: {
  eyebrow: string;
  title: string;
}): Promise<ImageResponse> {
  const accent = accentFor(eyebrow);
  const [sans, mono] = await Promise.all([
    font("geist-sans/Geist-SemiBold.ttf"),
    font("geist-mono/GeistMono-Regular.ttf"),
  ]);
  return new ImageResponse(
    <div
      style={{
        width: "100%",
        height: "100%",
        display: "flex",
        position: "relative",
        background: "#050505",
        fontFamily: "Geist",
      }}
    >
      <div
        style={{
          position: "absolute",
          inset: 0,
          display: "flex",
          backgroundImage: "radial-gradient(#262626 1.5px, transparent 1.5px)",
          backgroundSize: "36px 36px",
        }}
      />
      <div
        style={{
          position: "absolute",
          inset: 0,
          display: "flex",
          backgroundImage: `radial-gradient(circle at 88% 12%, ${accent}55 0%, transparent 52%), radial-gradient(circle at 5% 105%, ${RED}33 0%, transparent 45%)`,
        }}
      />
      <div
        style={{
          position: "absolute",
          top: 0,
          left: 0,
          right: 0,
          height: 6,
          background: accent,
          display: "flex",
        }}
      />
      <div
        style={{
          display: "flex",
          flexDirection: "column",
          justifyContent: "space-between",
          width: "100%",
          height: "100%",
          padding: "64px 72px",
        }}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <div style={{ display: "flex", alignItems: "center", gap: 20 }}>
            <div
              style={{
                display: "flex",
                width: 52,
                height: 52,
                borderRadius: 15,
                background: CYAN,
                padding: 15,
                boxShadow: `0 0 40px ${CYAN}66`,
              }}
            >
              <div style={{ width: 22, height: 22, borderRadius: 7, background: "#0a0a0a" }} />
            </div>
            <div style={{ display: "flex", fontSize: 34, color: "#ededed" }}>Failcraft</div>
          </div>
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 12,
              fontFamily: "Geist Mono",
              fontSize: 24,
              color: accent,
              border: `2px solid ${accent}88`,
              background: `${accent}14`,
              borderRadius: 999,
              padding: "8px 22px",
            }}
          >
            <div
              style={{
                display: "flex",
                width: 12,
                height: 12,
                borderRadius: 6,
                background: accent,
              }}
            />
            {eyebrow}
          </div>
        </div>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <div
            style={{
              display: "-webkit-box",
              width: 640,
              fontSize: 66,
              lineHeight: "74px",
              letterSpacing: "-2.5px",
              color: "#f5f5f5",
              lineClamp: 4,
            }}
          >
            {title}
          </div>
          <div
            style={{
              display: "flex",
              padding: 22,
              borderRadius: 24,
              border: "2px solid #262626",
              background: "#0a0a0acc",
            }}
          >
            <Chart seed={title} accent={accent} />
          </div>
        </div>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <div style={{ display: "flex", gap: 14 }}>
            {CHIPS.map((c) => (
              <div
                key={c}
                style={{
                  display: "flex",
                  fontFamily: "Geist Mono",
                  fontSize: 21,
                  color: "#a1a1a1",
                  border: "2px solid #2e2e2e",
                  borderRadius: 999,
                  padding: "7px 18px",
                }}
              >
                {c}
              </div>
            ))}
          </div>
          <div
            style={{ display: "flex", fontFamily: "Geist Mono", fontSize: 24, color: "#cfcfcf" }}
          >
            {new URL(SITE_URL).host}
          </div>
        </div>
      </div>
    </div>,
    {
      width: 1200,
      height: 630,
      fonts: [
        { name: "Geist", data: sans, weight: 600, style: "normal" },
        { name: "Geist Mono", data: mono, weight: 400, style: "normal" },
      ],
    },
  );
}
