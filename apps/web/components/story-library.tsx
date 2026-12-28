"use client";

import Link from "next/link";
import { useSearchParams } from "next/navigation";
import { StoryCardView } from "@/components/story-card";
import { filterByTag, type StoryCard } from "@/lib/content/stories";
import { cn } from "@/lib/utils";

type Tag = { tag: string; count: number };

const TOP_TAGS = 8;

const pill =
  "inline-flex h-8 max-md:h-11 items-center gap-1.5 rounded-full px-3 text-[13px] text-gray-900 shadow-[var(--line)] hover:bg-gray-100 hover:text-gray-1000";
const on = "bg-accent-bg text-accent shadow-[0_0_0_1px_var(--accent-line)] hover:bg-accent-bg";

/** No hooks: also the static fallback, so every card is in the exported HTML. */
export function StoryLibraryView({
  cards,
  tags,
  activeTag,
}: {
  cards: StoryCard[];
  tags: Tag[];
  activeTag: string | null;
}) {
  const shown = filterByTag(cards, activeTag);
  const more = tags.slice(TOP_TAGS);
  const tagLink = ({ tag, count }: Tag) => (
    <li key={tag}>
      <Link
        href={`/scenarios/?tag=${tag}`}
        scroll={false}
        aria-current={activeTag === tag ? "page" : undefined}
        className={cn(pill, activeTag === tag && on)}
      >
        {tag} <span className="font-mono text-[12px]">{count}</span>
      </Link>
    </li>
  );
  return (
    <div className="flex flex-col gap-4">
      <nav aria-label="Story tags">
        <ul className="flex flex-wrap gap-2">
          <li>
            <Link
              href="/scenarios/"
              scroll={false}
              aria-current={activeTag === null ? "page" : undefined}
              className={cn(pill, activeTag === null && on)}
            >
              All
            </Link>
          </li>
          {tags.slice(0, TOP_TAGS).map(tagLink)}
        </ul>
        {more.length > 0 && (
          <details className="mt-2" open={more.some((t) => t.tag === activeTag)}>
            <summary className="inline-flex h-8 max-md:h-11 -ml-3 cursor-pointer list-none items-center rounded-full px-3 text-[13px] text-accent hover:bg-accent-bg [&::-webkit-details-marker]:hidden">
              + {more.length} more tags
            </summary>
            <ul className="mt-2 flex flex-wrap gap-2">{more.map(tagLink)}</ul>
          </details>
        )}
      </nav>
      <p aria-live="polite" className="text-[13px] text-gray-900">
        Showing {shown.length} of {cards.length} stories
      </p>
      {shown.length === 0 ? (
        <p className="text-sm text-gray-900">
          No stories tagged “{activeTag}”.{" "}
          <Link href="/scenarios/" scroll={false} className="text-accent underline">
            Show all stories
          </Link>
        </p>
      ) : (
        <ul className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
          {shown.map((c) => (
            <li key={c.slug} className="flex">
              <StoryCardView story={c} />
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

export function StoryLibrary({ cards, tags }: { cards: StoryCard[]; tags: Tag[] }) {
  return <StoryLibraryView cards={cards} tags={tags} activeTag={useSearchParams().get("tag")} />;
}
