import type { Metadata } from "next";

export function pageMetadata({
  title,
  description,
  path,
  image = "/og.png",
}: {
  title: string;
  description: string;
  path: string;
  image?: string;
}): Metadata {
  return {
    title,
    description,
    alternates: { canonical: path },
    openGraph: {
      title,
      description,
      url: path,
      siteName: "Failcraft",
      type: "website",
      images: [{ url: image, width: 1200, height: 630, alt: title }],
    },
    twitter: { card: "summary_large_image", title, description, images: [image] },
  };
}

export function sitemapPaths({
  stories,
  boxes,
  docs,
}: {
  stories: { slug: string }[];
  boxes: { kind: string }[];
  docs: string[];
}): string[] {
  return [
    ...new Set([
      "/",
      "/scenarios/",
      "/docs/boxes/",
      "/sim/flashsale/",
      ...docs.map((d) => (d.endsWith("/") ? d : `${d}/`)), // fumadocs page.url may omit the trailing slash
      ...boxes.map((b) => `/docs/boxes/${b.kind}/`),
      ...stories.map((s) => `/stories/${s.slug}/`),
    ]),
  ].sort();
}
