import { notFound } from "next/navigation";
import { renderOgImage } from "@/lib/og";
import { docsSource } from "@/lib/source";

export const dynamic = "force-static";

// A catch-all cannot be followed by `og.png`, so nested docs slugs are joined with "--".
const key = (slug: string[]) => slug.join("--");

export const generateStaticParams = () =>
  docsSource
    .generateParams()
    .filter((p) => p.slug && p.slug.length > 0)
    .map((p) => ({ page: key(p.slug) }));

export async function GET(_req: Request, { params }: { params: Promise<{ page: string }> }) {
  const { page: id } = await params;
  const page = docsSource.getPages().find((p) => key(p.slugs) === id);
  if (!page) notFound();
  return renderOgImage({ eyebrow: "Docs", title: page.data.title });
}
