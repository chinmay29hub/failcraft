import type { Metadata } from "next";
import { EmbedPlayer } from "@/components/embed/embed-player";
import { pageMetadata } from "@/lib/seo";
import { WORKSPACE_PATH } from "@/lib/site";

// Unlinked and noindex: it stays out of the sitemap and the crawl.
export const metadata: Metadata = {
  ...pageMetadata({
    title: "FlashSale player",
    description:
      "A minimal Failcraft player for a flash-sale design, for embedding in a post or README.",
    path: "/embed/",
  }),
  robots: { index: false, follow: false },
};

export default function Page() {
  return (
    <div id="embed-root">
      <EmbedPlayer />
      <noscript>
        <p className="p-4 text-sm">
          The Failcraft player needs JavaScript.{" "}
          <a
            href={WORKSPACE_PATH ?? "/sim/flashsale/"}
            target="_blank"
            rel="noopener"
            className="text-accent underline"
          >
            Open in Failcraft
          </a>
        </p>
      </noscript>
    </div>
  );
}
