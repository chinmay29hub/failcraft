import Link from "next/link";
import { Suspense } from "react";
import { OpenInWorkspace } from "@/components/open-in-workspace";
import { StoryLibrary, StoryLibraryView } from "@/components/story-library";
import { Badge } from "@/components/ui/badge";
import { Card } from "@/components/ui/card";
import { PRESETS, workspaceHref } from "@/lib/content/presets";
import { storiesByPreset, tagCounts, toStoryCard } from "@/lib/content/stories";
import { pageMetadata } from "@/lib/seo";
import { allStories } from "@/lib/source";

export const metadata = pageMetadata({
  title: "Scenario library",
  description:
    "Real incidents, retold from public sources, and the design presets that reproduce them.",
  path: "/scenarios/",
});

export default function Page() {
  const cards = allStories.map(toStoryCard);
  const tags = tagCounts(cards);
  const byPreset = storiesByPreset(cards);
  return (
    <div className="mx-auto w-full max-w-[1440px] px-4 py-8 sm:px-8">
      <h1 className="text-[32px] font-semibold leading-10 tracking-[-0.64px]">Scenario library</h1>
      <p className="mt-2 max-w-[720px] text-base leading-6 text-gray-900">
        Real incidents, retold from public sources, and the design presets that reproduce them.
      </p>
      <h2 className="mb-4 mt-10 text-xl font-semibold tracking-[-0.4px]">Stories</h2>
      <Suspense fallback={<StoryLibraryView cards={cards} tags={tags} activeTag={null} />}>
        <StoryLibrary cards={cards} tags={tags} />
      </Suspense>
      <h2 id="presets" className="mt-12 text-xl font-semibold tracking-[-0.4px]">
        Design presets
      </h2>
      <p className="mb-4 mt-2 max-w-[720px] text-base leading-6 text-gray-900">
        Starting designs, worst to best. Each one teaches a specific failure or fix.
      </p>
      <ul className="grid gap-4 sm:grid-cols-2">
        {PRESETS.map((p, i) => {
          const linked = byPreset.get(p.id) ?? [];
          return (
            <li key={p.id} className="flex">
              <Card id={`preset-${p.id}`} className="flex flex-1 scroll-mt-20 flex-col gap-2 p-5">
                <p className="font-mono text-[13px] text-gray-900">
                  {String(i + 1).padStart(2, "0")} · {p.id}
                </p>
                <h3 className="text-base font-semibold leading-6">{p.title}</h3>
                <p className="text-[13px] leading-5 text-gray-900">Teaches: {p.teaches}</p>
                {linked.length > 0 && (
                  <ul className="flex flex-col gap-1 text-[13px]">
                    {linked.map((s) => (
                      <li key={s.slug}>
                        <Link href={`/stories/${s.slug}/`} className="text-accent underline">
                          {s.title}
                        </Link>
                      </li>
                    ))}
                  </ul>
                )}
                <div className="mt-auto pt-2">
                  {p.available ? (
                    <OpenInWorkspace variant="outline" href={workspaceHref(p.id, null)} />
                  ) : (
                    <Badge>Coming soon</Badge>
                  )}
                </div>
              </Card>
            </li>
          );
        })}
      </ul>
    </div>
  );
}
