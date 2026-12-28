import Link from "next/link";
import { Badge } from "@/components/ui/badge";
import { Card } from "@/components/ui/card";
import type { StoryCard } from "@/lib/content/stories";

/** No hooks: usable from server and client components. The title link is stretched over the card. */
export function StoryCardView({ story }: { story: StoryCard }) {
  return (
    <Card className="relative flex min-w-0 flex-1 flex-col transition-[background-color,transform] duration-150 hover:bg-gray-100 motion-safe:hover:-translate-y-0.5">
      <article data-testid="story-card" className="flex flex-1 flex-col gap-2 p-5">
        <p className="truncate font-mono text-[13px] tabular-nums text-gray-900">
          {story.year === null ? story.company : `${story.company} · ${story.year}`}
        </p>
        <h3
          className="line-clamp-2 text-balance text-base font-semibold leading-6"
          title={story.title}
        >
          <Link href={`/stories/${story.slug}/`} className="after:absolute after:inset-0">
            {story.title}
          </Link>
        </h3>
        <p
          className="line-clamp-3 text-pretty text-[13px] leading-5 text-gray-900"
          title={story.summary}
        >
          {story.summary}
        </p>
        <div className="mt-auto flex min-h-9 flex-wrap items-center gap-x-3 gap-y-1 pt-3">
          {story.presets.map((id) => (
            <span key={id} className="max-w-full truncate font-mono text-[12px] text-gray-900">
              {id}
            </span>
          ))}
          {!story.verified && <Badge variant="amber">Some claims unverified</Badge>}
        </div>
      </article>
    </Card>
  );
}
