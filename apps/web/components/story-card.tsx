import Link from "next/link";
import { Badge } from "@/components/ui/badge";
import { Card } from "@/components/ui/card";
import type { StoryCard } from "@/lib/content/stories";

/** No hooks: usable from server and client components. The title link is stretched over the card. */
export function StoryCardView({ story }: { story: StoryCard }) {
  return (
    <Card className="relative hover:bg-gray-100">
      <article data-testid="story-card" className="flex h-full flex-col gap-2 p-5">
        <p className="font-mono text-[13px] text-gray-900">
          {story.year === null ? story.company : `${story.company} · ${story.year}`}
        </p>
        <h3 className="text-base font-semibold leading-6">
          <Link href={`/stories/${story.slug}/`} className="after:absolute after:inset-0">
            {story.title}
          </Link>
        </h3>
        <p className="line-clamp-3 text-[13px] leading-5 text-gray-900">{story.summary}</p>
        {(story.presets.length > 0 || !story.verified) && (
          <div className="mt-auto flex flex-wrap gap-2 pt-2">
            {story.presets.map((id) => (
              <span key={id} className="font-mono text-[12px] text-gray-900">
                {id}
              </span>
            ))}
            {!story.verified && <Badge variant="amber">Some claims unverified</Badge>}
          </div>
        )}
      </article>
    </Card>
  );
}
