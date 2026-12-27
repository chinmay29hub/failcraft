import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { pathToFileURL } from "node:url";

export function vercelConfig({ preview }) {
  return {
    version: 3,
    routes: [
      { src: "^/((?:[^/]+/)*[^/.]+)$", status: 308, headers: { Location: "/$1/" } },
      {
        src: "^/(.*)$",
        headers: {
          "X-Content-Type-Options": "nosniff",
          "Referrer-Policy": "strict-origin-when-cross-origin",
          "Permissions-Policy": "camera=(), microphone=(), geolocation=(), payment=(), usb=()",
          "Strict-Transport-Security": "max-age=63072000",
        },
        continue: true,
      },
      {
        src: "^/(?!embed/).*$",
        headers: { "Content-Security-Policy": "frame-ancestors 'none'", "X-Frame-Options": "DENY" },
        continue: true,
      },
      {
        src: "^/(?:_next/static|engine)/.*$",
        headers: { "Cache-Control": "public, max-age=31536000, immutable" },
        continue: true,
      },
      ...(preview
        ? [{ src: "^/(.*)$", headers: { "X-Robots-Tag": "noindex" }, continue: true }]
        : []),
      { handle: "filesystem" },
      { src: "^/.*$", dest: "/404.html", status: 404 },
    ],
  };
}

function isWithin(parent, path) {
  const local = relative(parent, path);
  return local !== ".." && !local.startsWith(`..${sep}`) && !isAbsolute(local);
}

export function writeOutput({ outDir, destDir, preview }) {
  const source = resolve(outDir);
  const dest = resolve(destDir);
  if (isWithin(source, dest) || isWithin(dest, source)) {
    throw new Error("static export and deployment output need separate directories");
  }
  if (!existsSync(join(source, "index.html")) || !existsSync(join(source, "404.html"))) {
    throw new Error("build the static export before creating deployment output");
  }
  mkdirSync(dirname(dest), { recursive: true });
  const stage = mkdtempSync(join(dirname(dest), ".export-"));
  try {
    cpSync(source, join(stage, "static"), { recursive: true });
    writeFileSync(
      join(stage, "config.json"),
      `${JSON.stringify(vercelConfig({ preview }), null, 2)}\n`,
    );
    rmSync(dest, { recursive: true, force: true });
    renameSync(stage, dest);
  } finally {
    rmSync(stage, { recursive: true, force: true });
  }
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) {
  writeOutput({
    outDir: "out",
    destDir: ".vercel/output",
    preview: process.argv.includes("--preview"),
  });
}
