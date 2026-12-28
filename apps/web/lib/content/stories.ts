import { PRESET_IDS, type PresetId } from "./presets";
import type { StoryFrontmatter } from "./schema";

/** Year descending (undated last), then title. */
export function compareStories(
  a: Pick<StoryFrontmatter, "year" | "title">,
  b: Pick<StoryFrontmatter, "year" | "title">,
): number {
  if (a.year !== b.year) {
    if (a.year === null) return 1;
    if (b.year === null) return -1;
    return b.year - a.year;
  }
  return a.title.localeCompare(b.title, "en");
}

/** Hand-written <title>s for stories whose full title would be cut mid-phrase by seoTitle. */
export const STORY_SEO_TITLES: Record<string, string> = {
  "bucketed-stock-false-sold-out": "Bucketed stock and the false sold-out",
  "nike-snkrs-draw": "Nike SNKRS: from FCFS to a random draw",
  "shopify-bfcm-overprovisioning": "Shopify BFCM 2023: over-provisioning",
  "uber-retry-storms-2026": "Uber 2026: how retries multiply",
};

export type StoryCard = Pick<
  StoryFrontmatter,
  "slug" | "title" | "company" | "year" | "summary" | "presets" | "tags" | "verified"
>;

/** Picks exactly the card fields, so client props never carry the MDX body. */
export const toStoryCard = (s: StoryFrontmatter): StoryCard => ({
  slug: s.slug,
  title: s.title,
  company: s.company,
  year: s.year,
  summary: s.summary,
  presets: s.presets,
  tags: s.tags,
  verified: s.verified,
});

export function tagCounts(stories: Pick<StoryCard, "tags">[]): { tag: string; count: number }[] {
  const m = new Map<string, number>();
  for (const s of stories) for (const t of s.tags) m.set(t, (m.get(t) ?? 0) + 1);
  return [...m]
    .map(([tag, count]) => ({ tag, count }))
    .sort((a, b) => b.count - a.count || a.tag.localeCompare(b.tag, "en"));
}

export const filterByTag = <T extends Pick<StoryCard, "tags">>(
  items: T[],
  tag: string | null,
): T[] => (tag === null ? items : items.filter((i) => i.tags.includes(tag)));

export function storiesByPreset<T extends Pick<StoryCard, "presets">>(
  stories: T[],
): Map<PresetId, T[]> {
  const m = new Map<PresetId, T[]>(PRESET_IDS.map((id) => [id, []]));
  for (const s of stories) for (const id of s.presets) m.get(id)?.push(s);
  return m;
}

/** Verified stories that have a preset, lowest preset first, then `compareStories`. */
export function featuredStories<
  T extends Pick<StoryCard, "presets" | "verified" | "year" | "title">,
>(stories: T[], n = 3): T[] {
  const rank = (s: T) => Math.min(...s.presets.map((id) => PRESET_IDS.indexOf(id)));
  return stories
    .filter((s) => s.verified && s.presets.length > 0)
    .sort((a, b) => rank(a) - rank(b) || compareStories(a, b))
    .slice(0, n);
}
