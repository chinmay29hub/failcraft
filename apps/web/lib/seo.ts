import type { Metadata } from "next";
import { REPO_URL, SITE_URL } from "./site";

// Short whole-sentence padding naming the page, longest first: the first that keeps a short
// description within 160 wins.
const pads = (title: string) => [
  `${title} runs in your browser: a deterministic failure simulation, free, no install or account.`,
  `${title} runs in your browser, free.`,
  `Try ${title} free.`,
  "Runs free in your browser, no install or account.",
  "Run it in Failcraft, free.",
  "Free in Failcraft.",
];
const TITLE_MAX = 48; // the layout's " · Failcraft" template adds 12 characters, keeping <title> <= 60

/** Keeps the full title when it fits; else drops a ": subtitle" (unless that leaves a stub) and cuts at a word boundary. */
export function seoTitle(title: string): string {
  if (title.length <= TITLE_MAX) return title;
  const head = title.split(": ")[0] as string;
  const base = head.length >= 20 ? head : title;
  if (base.length <= TITLE_MAX) return base;
  const cut = base.slice(0, TITLE_MAX - 1);
  return `${cut.slice(0, cut.lastIndexOf(" ")).replace(/[,;:\s]+$/, "")}…`;
}

function metaDescription(raw: string, title: string): string {
  let text = raw.trim();
  if (Array.from(text).length < 120) {
    const base = `${text}${/[.!?]$/.test(text) ? "" : "."}`;
    const fits = pads(title).filter((p) => Array.from(base).length + 1 + p.length <= 160);
    const pad = fits.find((p) => Array.from(base).length + 1 + p.length >= 120) ?? fits[0] ?? "";
    text = `${base} ${pad}`.trim();
  }
  const chars = Array.from(text);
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
  title = seoTitle(title);
  const summary = metaDescription(description, title);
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

const abs = (path: string) => new URL(path, SITE_URL).href;

/** schema.org BreadcrumbList; `items` run from the home page down, the last is the current page. */
export function breadcrumbLd(items: { name: string; path: string }[]) {
  return {
    "@context": "https://schema.org",
    "@type": "BreadcrumbList",
    itemListElement: items.map((it, i) => ({
      "@type": "ListItem",
      position: i + 1,
      name: it.name,
      item: abs(it.path),
    })),
  };
}

export const ORGANIZATION_LD = {
  "@type": "Organization",
  "@id": `${SITE_URL}/#org`,
  name: "Failcraft",
  url: `${SITE_URL}/`,
  logo: abs("/icon-512.png"),
  sameAs: [REPO_URL],
};

export function homeLd() {
  return {
    "@context": "https://schema.org",
    "@graph": [
      ORGANIZATION_LD,
      {
        "@type": "WebSite",
        "@id": `${SITE_URL}/#website`,
        name: "Failcraft",
        url: `${SITE_URL}/`,
        description:
          "Rebuild real engineering incidents in your browser and see where stock, payment and fairness guarantees break.",
        publisher: { "@id": `${SITE_URL}/#org` },
        inLanguage: "en",
      },
      {
        "@type": "SoftwareApplication",
        name: "Failcraft",
        url: `${SITE_URL}/`,
        applicationCategory: "DeveloperApplication",
        operatingSystem: "Any (runs in a web browser)",
        offers: { "@type": "Offer", price: "0", priceCurrency: "USD" },
        publisher: { "@id": `${SITE_URL}/#org` },
      },
    ],
  };
}

export function articleLd(
  type: "Article" | "TechArticle",
  a: { headline: string; description: string; path: string; about?: string[]; image?: string },
) {
  return {
    "@context": "https://schema.org",
    "@type": type,
    headline: a.headline.slice(0, 110),
    description: a.description,
    url: abs(a.path),
    mainEntityOfPage: abs(a.path),
    image: abs(a.image ?? "/og.png"),
    inLanguage: "en",
    // No datePublished: the content records only the incident year, not a publication date.
    ...(a.about?.length && { about: a.about.map((name) => ({ "@type": "Thing", name })) }),
    author: { "@id": `${SITE_URL}/#org` },
    publisher: ORGANIZATION_LD,
  };
}
