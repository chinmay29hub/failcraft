import { createHash } from "node:crypto";
import { readdir, readFile, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { parse } from "parse5";

export const CSP_BASE =
  "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self'; connect-src 'self'; worker-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'";

function inspect(html) {
  const document = parse(html, { sourceCodeLocationInfo: true });
  const hashes = new Set();
  const oldPolicies = [];
  let headEnd;

  function visit(node) {
    const { tagName, attrs, childNodes, sourceCodeLocation } = node;
    if (tagName === "head") {
      headEnd = sourceCodeLocation?.startTag?.endOffset;
    } else if (
      tagName === "script" &&
      !attrs.some(
        (attr) =>
          attr.name === "src" || (attr.name === "type" && attr.value === "application/ld+json"),
      )
    ) {
      const source = childNodes.map((child) => child.value).join("");
      const hash = createHash("sha256").update(source).digest("base64");
      hashes.add(`'sha256-${hash}'`);
    } else if (
      tagName === "meta" &&
      attrs.some(
        (attr) =>
          attr.name === "http-equiv" && attr.value.toLowerCase() === "content-security-policy",
      )
    ) {
      oldPolicies.push(sourceCodeLocation);
    }
    for (const child of childNodes ?? []) {
      visit(child);
    }
  }

  visit(document);
  return { hashes: [...hashes], oldPolicies, headEnd };
}

export function inlineScriptHashes(html) {
  return inspect(html).hashes;
}

function policy(hashes) {
  return `${CSP_BASE}; script-src ${["'self'", ...hashes, "'wasm-unsafe-eval'"].join(" ")}`;
}

export function cspFor(html) {
  return policy(inlineScriptHashes(html));
}

export function injectCsp(html) {
  const { hashes, oldPolicies, headEnd } = inspect(html);
  if (headEnd === undefined) {
    throw new Error("exported HTML needs an explicit head for Content Security Policy");
  }
  const meta = `<meta http-equiv="Content-Security-Policy" content="${policy(hashes)}">`;
  const edits = [{ startOffset: headEnd, endOffset: headEnd, text: meta }];
  for (const { startOffset, endOffset } of oldPolicies) {
    edits.push({ startOffset, endOffset, text: "" });
  }
  // Apply offsets back to front. A policy already at headEnd must be removed before insertion.
  edits.sort((a, b) => b.startOffset - a.startOffset || b.endOffset - a.endOffset);
  for (const { startOffset, endOffset, text } of edits) {
    html = html.slice(0, startOffset) + text + html.slice(endOffset);
  }
  return html;
}

async function rewriteExport(directory) {
  const entries = await readdir(directory, { recursive: true, withFileTypes: true });
  for (const entry of entries) {
    if (entry.isFile() && entry.name.endsWith(".html")) {
      const path = join(entry.parentPath, entry.name);
      const html = await readFile(path, "utf8");
      const updated = injectCsp(html);
      if (updated !== html) {
        await writeFile(path, updated);
      }
    }
  }
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) {
  await rewriteExport(process.argv[2] ?? "out");
}
