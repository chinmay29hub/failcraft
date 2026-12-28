import { DocsBody, DocsDescription, DocsPage, DocsTitle } from "fumadocs-ui/layouts/docs/page";
import defaultMdxComponents from "fumadocs-ui/mdx";
import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { DocsContainer } from "@/components/docs-container";
import { JsonLd } from "@/components/json-ld";
import { Badge } from "@/components/ui/badge";
import { CATEGORY_LABELS } from "@/lib/content/boxes";
import { isRepoPath } from "@/lib/content/schema";
import { articleLd, breadcrumbLd, pageMetadata } from "@/lib/seo";
import { repoFileUrl } from "@/lib/site";
import { allBoxes, getBox } from "@/lib/source";

export const generateStaticParams = () => allBoxes.map((b) => ({ kind: b.kind }));

export async function generateMetadata({
  params,
}: {
  params: Promise<{ kind: string }>;
}): Promise<Metadata> {
  const box = getBox((await params).kind);
  if (!box) notFound();
  return pageMetadata({
    title: box.title,
    description: box.summary,
    path: `/docs/boxes/${box.kind}/`,
    image: `/og/boxes/${box.kind}/og.png`,
  });
}

export default async function Page({ params }: { params: Promise<{ kind: string }> }) {
  const box = getBox((await params).kind);
  if (!box) notFound();
  const MDX = box.body;
  return (
    <DocsPage toc={box.toc} slots={{ container: DocsContainer }}>
      <JsonLd
        data={[
          articleLd("TechArticle", {
            headline: `${box.title} box`,
            description: box.summary,
            path: `/docs/boxes/${box.kind}/`,
            about: [box.title, CATEGORY_LABELS[box.category]],
          }),
          breadcrumbLd([
            { name: "Failcraft", path: "/" },
            { name: "Docs", path: "/docs/" },
            { name: "Box reference", path: "/docs/boxes/" },
            { name: box.title, path: `/docs/boxes/${box.kind}/` },
          ]),
        ]}
      />
      <DocsTitle>{box.title}</DocsTitle>
      <DocsDescription>{box.summary}</DocsDescription>
      <div className="mb-4 flex flex-wrap items-center gap-x-3 gap-y-2 text-[13px] leading-5 text-gray-900">
        <Badge>{CATEGORY_LABELS[box.category]}</Badge>
        {box.model_only && <Badge>Model only</Badge>}
        <span className="font-mono">Real mode: {box.real_default}</span>
        {box.real_alternatives.length > 0 && (
          <span className="font-mono">Alternatives: {box.real_alternatives.join(", ")}</span>
        )}
      </div>
      <DocsBody>
        <MDX components={defaultMdxComponents} />
        <ul>
          {box.sources.map((s) => (
            <li key={s.url}>
              <a href={isRepoPath(s.url) ? repoFileUrl(s.url) : s.url}>{s.title}</a>
              {s.kind && ` (${s.kind})`}
            </li>
          ))}
        </ul>
      </DocsBody>
    </DocsPage>
  );
}
