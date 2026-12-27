import { DocsBody, DocsDescription, DocsPage, DocsTitle } from "fumadocs-ui/layouts/docs/page";
import defaultMdxComponents from "fumadocs-ui/mdx";
import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { XvalTable } from "@/components/docs/xval-table";
import { DocsContainer } from "@/components/docs-container";
import { JsonLd } from "@/components/json-ld";
import { articleLd, breadcrumbLd, pageMetadata } from "@/lib/seo";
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
    image: page.slugs.length === 0 ? "/og/docs/og.png" : `/og/docs/${page.slugs.join("--")}/og.png`,
  });
}

export default async function Page({ params }: { params: Promise<{ slug?: string[] }> }) {
  const page = docsSource.getPage((await params).slug);
  if (!page) notFound();
  const MDX = page.data.body;
  const url = page.url.replace(/\/?$/, "/"); // fumadocs may omit the trailing slash
  return (
    <DocsPage toc={page.data.toc} slots={{ container: DocsContainer }}>
      <JsonLd
        data={[
          articleLd("TechArticle", {
            headline: page.data.title,
            description: page.data.description ?? page.data.title,
            path: url,
          }),
          breadcrumbLd([
            { name: "Failcraft", path: "/" },
            { name: "Docs", path: "/docs/" },
            ...(url === "/docs/" ? [] : [{ name: page.data.title, path: url }]),
          ]),
        ]}
      />
      <DocsTitle>{page.data.title}</DocsTitle>
      <DocsDescription>{page.data.description}</DocsDescription>
      <DocsBody>
        <MDX components={{ ...defaultMdxComponents, XvalTable }} />
      </DocsBody>
    </DocsPage>
  );
}
