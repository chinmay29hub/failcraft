import { readFileSync } from "node:fs";
import { join } from "node:path";
import { bodyOf } from "./content/schema";
import { SITE_URL } from "./site";
import { allBoxes, allStories, docsSource } from "./source";

const link = (title: string, path: string, note: string) =>
  `- [${title}](${SITE_URL}${path}): ${note}`;

/** llms.txt: a markdown index of the site for language-model crawlers (llmstxt.org). */
export function llmsTxt(): string {
  return [
    "# Failcraft",
    "",
    "> Interactive simulations that rebuild real engineering incidents (flash-sale overselling, retry storms, probe failures) and run deterministically in the browser. Same design, scenario and seed give identical results.",
    "",
    "## Start here",
    link("Home", "/", "What Failcraft is and a live preview"),
    link(
      "Scenario library",
      "/scenarios/",
      "Incident stories and the design presets that reproduce them",
    ),
    link("FlashSale workspace", "/sim/flashsale/", "Edit a design and run it in your browser"),
    "",
    "## Incident stories",
    ...allStories.map((s) => link(s.title, `/stories/${s.slug}/`, s.summary)),
    "",
    "## Documentation",
    ...docsSource
      .getPages()
      .map((p) =>
        link(p.data.title, p.url.replace(/\/?$/, "/"), p.data.description ?? p.data.title),
      ),
    "",
    "## Smart box reference",
    ...allBoxes.map((b) => link(b.title, `/docs/boxes/${b.kind}/`, b.summary)),
    "",
  ].join("\n");
}

const read = (dir: string, file: string) =>
  readFileSync(join(process.cwd(), dir, file), "utf8").trimEnd();

/** llms-full.txt: the raw MDX of every story, box and docs page, concatenated. */
export function llmsFullTxt(): string {
  const parts: string[] = [`# Failcraft (full content)\n\n${SITE_URL}/`];
  const add = (title: string, path: string, dir: string, file: string) =>
    parts.push(`# ${title}\n\nURL: ${SITE_URL}${path}\n\n${bodyOf(read(dir, file))}`);
  for (const s of allStories)
    add(s.title, `/stories/${s.slug}/`, "../../sims/flashsale/content/stories", `${s.slug}.mdx`);
  for (const b of allBoxes)
    add(b.title, `/docs/boxes/${b.kind}/`, "../../sims/flashsale/content/boxes", `${b.kind}.mdx`);
  for (const p of docsSource.getPages())
    add(p.data.title, p.url.replace(/\/?$/, "/"), "content/docs", `${p.path}`);
  return `${parts.join("\n\n---\n\n")}\n`;
}
