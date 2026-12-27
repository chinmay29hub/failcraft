import { notFound } from "next/navigation";
import { renderOgImage } from "@/lib/og";
import { allStories, getStory } from "@/lib/source";

export const dynamic = "force-static";

export const generateStaticParams = () => allStories.map((s) => ({ slug: s.slug }));

export async function GET(_req: Request, { params }: { params: Promise<{ slug: string }> }) {
  const s = getStory((await params).slug);
  if (!s) notFound();
  return renderOgImage({
    eyebrow: `Story · ${s.company}${s.year === null ? "" : ` · ${s.year}`}`,
    title: s.title,
  });
}
