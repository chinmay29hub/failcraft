import { ImageResponse } from "next/og";

/** The Failcraft mark (see app/icon.svg) as a square PNG. */
export const renderIcon = (size: number) =>
  new ImageResponse(
    <div
      style={{
        width: "100%",
        height: "100%",
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        background: "#22d3ee",
        borderRadius: size * 0.29,
      }}
    >
      <div
        style={{
          width: size * 0.42,
          height: size * 0.42,
          borderRadius: size * 0.125,
          background: "#0a0a0a",
        }}
      />
    </div>,
    { width: size, height: size },
  );
