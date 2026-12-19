import type { Metadata } from "next";

function metaDescription(text: string): string {
  const chars = Array.from(text.trim());
  if (chars.length <= 160) return chars.join("");
  const prefix = chars.slice(0, 159).join("");
  const boundary = prefix.lastIndexOf(" ");
  return `${(chars[159] !== " " && boundary >= 50 ? prefix.slice(0, boundary) : prefix).trimEnd()}…`;
}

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
  const summary = metaDescription(description);
  return {
    title,
    description: summary,
    alternates: { canonical: path },
    openGraph: {
      title,
      description: summary,
      url: path,
      siteName: "Failcraft",
      type: "website",
      images: [{ url: image, width: 1200, height: 630, alt: title }],
    },
    twitter: { card: "summary_large_image", title, description: summary, images: [image] },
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
