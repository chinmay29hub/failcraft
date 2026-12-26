import { ArrowLeft } from "lucide-react";
import type { Metadata } from "next";
import Link from "next/link";
import { notFound } from "next/navigation";
import { JsonLd } from "@/components/json-ld";
import { OpenInWorkspace } from "@/components/open-in-workspace";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { presetById, workspaceHref } from "@/lib/content/presets";
import { articleLd, breadcrumbLd, pageMetadata } from "@/lib/seo";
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
  const runnable = s.presets.filter((id) => workspaceHref(id, null) !== null);
  const first = runnable[0];
  const href = first ? workspaceHref(first, s.scenario) : null;
  return (
    <div className="mx-auto w-full max-w-[720px] px-4 py-8 sm:px-8">
      <JsonLd
        data={[
          articleLd("Article", {
            headline: s.title,
            description: s.summary,
            path: `/stories/${s.slug}/`,
            image: `/stories/${s.slug}/og.png`,
            about: [s.company, ...s.tags],
          }),
          breadcrumbLd([
            { name: "Failcraft", path: "/" },
            { name: "Scenario library", path: "/scenarios/" },
            { name: s.title, path: `/stories/${s.slug}/` },
          ]),
        ]}
      />
      <Link
        href="/scenarios/"
        className="mb-4 inline-flex min-h-11 items-center gap-1.5 text-sm text-gray-900 hover:text-gray-1000"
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
            <Badge key={id} className="font-mono">
              {id}
            </Badge>
          ))}
          {!s.verified && <Badge variant="amber">Some claims unverified</Badge>}
        </div>
      </header>
      {s.presets.length > 0 && (
        <div className="mb-8 flex flex-wrap gap-2">
          {runnable.map((id, i) => (
            <Button
              key={id}
              asChild
              variant={i === 0 ? "default" : "outline"}
              className="h-auto min-h-10 max-w-full shrink whitespace-normal py-2 text-left"
            >
              <Link href={workspaceHref(id, s.scenario, undefined, true) as string}>
                Run: {presetById(id).title}
              </Link>
            </Button>
          ))}
          <OpenInWorkspace variant="outline" href={href} />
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
