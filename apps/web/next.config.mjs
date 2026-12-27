import { fileURLToPath } from "node:url";
import { createMDX } from "fumadocs-mdx/next";

// The content lives in sims/, outside the app: Turbopack needs the monorepo root.
const root = fileURLToPath(new URL("../..", import.meta.url));

/** @type {import("next").NextConfig} */
const config = {
  output: "export",
  images: { unoptimized: true },
  trailingSlash: true,
  env: {
    NEXT_PUBLIC_FAILCRAFT_ANALYTICS:
      process.env.NEXT_PUBLIC_FAILCRAFT_ANALYTICS === "1" ? "1" : "0",
  },
  // Workspace packages ship TypeScript source.
  transpilePackages: ["@failcraft/engine-client", "@failcraft/sim-flashsale-ui"],
  turbopack: { root },
};

export default createMDX()(config);
