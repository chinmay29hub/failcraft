import { ArrowLeft } from "lucide-react";
import type { Metadata } from "next";
import Link from "next/link";
import { notFound } from "next/navigation";
import { OpenInWorkspace } from "@/components/open-in-workspace";
import { Badge } from "@/components/ui/badge";
import { presetById, workspaceHref } from "@/lib/content/presets";
import { pageMetadata } from "@/lib/seo";
import { allStories, getStory } from "@/lib/source";

export const generateStaticParams = () => allStories.map((s) => ({ slug: s.slug }));

export async function generateMetadata({
  params,
}: {
  params: Promise<{ slug: string }>;
}): Promise<Metadata> {
  const s = getStory((await params).slug);
  if (!s) notFound();
  return pageMetadata({
    title: s.title,
    description: s.summary,
    path: `/stories/${s.slug}/`,
    image: `/stories/${s.slug}/og.png`,
  });
}

export default async function Page({ params }: { params: Promise<{ slug: string }> }) {
  const s = getStory((await params).slug);
  if (!s) notFound();
  const MDX = s.body;
  const first = s.presets.find((id) => presetById(id).available);
  const href = first ? workspaceHref(first, s.scenario) : null;
  return (
    <div className="mx-auto w-full max-w-[720px] px-4 py-8 sm:px-8">
      <Link
        href="/scenarios/"
        className="mb-6 inline-flex items-center gap-1.5 text-sm text-gray-900 hover:text-gray-1000"
      >
        <ArrowLeft aria-hidden="true" className="size-4" />
        Scenario library
      </Link>
      <header data-testid="story-header" className="mb-8 flex flex-col gap-3">
        <p className="font-mono text-[13px] text-gray-900">
          {s.year === null ? s.company : `${s.company} · ${s.year}`}
        </p>
        <h1 className="text-[32px] font-semibold leading-10 tracking-[-0.64px]">{s.title}</h1>
        <p className="text-base leading-6 text-gray-900">{s.summary}</p>
        <div className="flex flex-wrap gap-2">
          {s.presets.map((id) => (
            <Link key={id} href={`/scenarios/#preset-${id}`} className="rounded-full">
              <Badge className="font-mono">{id}</Badge>
            </Link>
          ))}
          {!s.verified && <Badge variant="amber">Some claims unverified</Badge>}
        </div>
      </header>
      {s.presets.length > 0 && (
        <div className="mb-8">
          <OpenInWorkspace href={href} />
        </div>
      )}
      <div className="prose">
        <MDX />
      </div>
      {s.tags.length > 0 && (
        <section aria-labelledby="story-tags" className="mt-10">
          <h2 id="story-tags" className="mb-3 text-sm font-medium text-gray-900">
            Tags
          </h2>
          <ul className="flex flex-wrap gap-2">
            {s.tags.map((t) => (
              <li key={t}>
                <Link href={`/scenarios/?tag=${t}`} className="rounded-full">
                  <Badge>{t}</Badge>
                </Link>
              </li>
            ))}
          </ul>
        </section>
      )}
    </div>
  );
}
