import { DocsBody, DocsDescription, DocsPage, DocsTitle } from "fumadocs-ui/layouts/docs/page";
import defaultMdxComponents from "fumadocs-ui/mdx";
import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { XvalTable } from "@/components/docs/xval-table";
import { DocsContainer } from "@/components/docs-container";
import { pageMetadata } from "@/lib/seo";
import { docsSource } from "@/lib/source";

export const generateStaticParams = () => docsSource.generateParams();

export async function generateMetadata({
  params,
}: {
  params: Promise<{ slug?: string[] }>;
}): Promise<Metadata> {
  const page = docsSource.getPage((await params).slug);
  if (!page) notFound();
  return pageMetadata({
    title: page.data.title,
    description: page.data.description ?? "",
    path: page.url,
  });
}

export default async function Page({ params }: { params: Promise<{ slug?: string[] }> }) {
  const page = docsSource.getPage((await params).slug);
  if (!page) notFound();
  const MDX = page.data.body;
  return (
    <DocsPage toc={page.data.toc} slots={{ container: DocsContainer }}>
      <DocsTitle>{page.data.title}</DocsTitle>
      <DocsDescription>{page.data.description}</DocsDescription>
      <DocsBody>
        <MDX components={{ ...defaultMdxComponents, XvalTable }} />
      </DocsBody>
    </DocsPage>
  );
}
