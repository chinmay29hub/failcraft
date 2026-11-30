import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { ImageResponse } from "next/og";
import { SITE_URL } from "./site";

const font = (file: string) => readFile(join(process.cwd(), "node_modules/geist/dist/fonts", file));

/** 1200x630 text-only card: no logos, only the original Failcraft mark. */
export async function renderOgImage({
  eyebrow,
  title,
}: {
  eyebrow: string;
  title: string;
}): Promise<ImageResponse> {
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
        flexDirection: "column",
        justifyContent: "space-between",
        background: "#000",
        padding: 72,
        fontFamily: "Geist",
      }}
    >
      <div style={{ display: "flex", flexDirection: "column", gap: 40 }}>
        <div style={{ display: "flex", alignItems: "center", gap: 24 }}>
          <div
            style={{
              display: "flex",
              width: 48,
              height: 48,
              borderRadius: 14,
              background: "#22d3ee",
              padding: 14,
            }}
          >
            <div style={{ width: 20, height: 20, borderRadius: 6, background: "#0a0a0a" }} />
          </div>
          <div style={{ display: "flex", fontSize: 32, color: "#ededed" }}>Failcraft</div>
        </div>
        <div style={{ display: "flex", fontFamily: "Geist Mono", fontSize: 28, color: "#a1a1a1" }}>
          {eyebrow}
        </div>
        <div
          style={{
            display: "-webkit-box",
            fontSize: 64,
            lineHeight: "72px",
            letterSpacing: "-2px",
            color: "#ededed",
            lineClamp: 3,
          }}
        >
          {title}
        </div>
      </div>
      <div style={{ display: "flex", fontFamily: "Geist Mono", fontSize: 24, color: "#8f8f8f" }}>
        {new URL(SITE_URL).host}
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
