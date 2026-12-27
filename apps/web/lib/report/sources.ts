import { repoFileUrl } from "@/lib/site";

interface Link {
  title: string;
  url: string;
}
export interface StoryLike {
  slug: string;
  title: string;
  presets: string[];
  sources: Link[];
}
export interface BoxLike {
  kind: string;
  title: string;
  sources: Link[];
}
export interface ReportSources {
  stories: { slug: string; title: string; presets: string[]; sources: Link[] }[];
  boxes: { kind: string; title: string; sources: Link[] }[];
}
export interface SourceLink extends Link {
  via: string;
}

const absolute = (url: string) => (/^https?:\/\//i.test(url) ? url : repoFileUrl(url));
const links = (sources: Link[]): Link[] =>
  sources.map((s) => ({ title: s.title, url: absolute(s.url) }));

export function toReportSources(stories: StoryLike[], boxes: BoxLike[]): ReportSources {
  return {
    stories: stories.map((s) => ({
      slug: s.slug,
      title: s.title,
      presets: s.presets,
      sources: links(s.sources),
    })),
    boxes: boxes.map((b) => ({ kind: b.kind, title: b.title, sources: links(b.sources) })),
  };
}

/** The preset's stories, then the design's box kinds; the first occurrence of each URL wins. */
export function reportSources(
  all: ReportSources,
  preset: string | undefined,
  kinds: string[],
): SourceLink[] {
  const seen = new Set<string>();
  const out: SourceLink[] = [];
  const add = (sources: Link[], via: string) => {
    for (const s of sources) {
      if (seen.has(s.url)) continue;
      seen.add(s.url);
      out.push({ ...s, via });
    }
  };
  for (const s of all.stories)
    if (preset && s.presets.includes(preset)) add(s.sources, `story: ${s.title}`);
  for (const b of all.boxes)
    if (kinds.includes(b.kind)) add(b.sources, `box reference: ${b.title}`);
  return out;
}
