import { Analytics } from "@vercel/analytics/next";
import { GeistMono } from "geist/font/mono";
import { GeistSans } from "geist/font/sans";
import type { Metadata, Viewport } from "next";
import type { ReactNode } from "react";
import { SiteFooter } from "@/components/site-footer";
import { TopBar } from "@/components/top-bar";
import { SITE_URL } from "@/lib/site";
import "./globals.css";

export const metadata: Metadata = {
  metadataBase: new URL(SITE_URL),
  title: { default: "Failcraft: break systems on purpose", template: "%s · Failcraft" },
  description:
    "Rebuild real engineering incidents in your browser. Run deterministic simulations to see where stock, payment, and fairness guarantees break.",
  openGraph: {
    siteName: "Failcraft",
    type: "website",
    url: "/",
    images: [{ url: "/og.png", width: 1200, height: 630 }],
  },
};

export const viewport: Viewport = { themeColor: "#000000" };

export default function RootLayout({ children }: { children: ReactNode }) {
  return (
    <html lang="en" className={`dark ${GeistSans.variable} ${GeistMono.variable}`}>
      <body>
        <a
          href="#main"
          data-site-chrome
          className="sr-only focus:not-sr-only focus:absolute focus:left-4 focus:top-4 focus:z-50 focus:rounded-md focus:bg-accent focus:px-3 focus:py-2 focus:text-accent-fg"
        >
          Skip to content
        </a>
        <TopBar />
        <main id="main">{children}</main>
        <SiteFooter />
        {process.env.NEXT_PUBLIC_FAILCRAFT_ANALYTICS === "1" && <Analytics />}
      </body>
    </html>
  );
}
