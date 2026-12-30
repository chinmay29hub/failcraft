import { GeistMono } from "geist/font/mono";
import { GeistSans } from "geist/font/sans";
import type { Metadata, Viewport } from "next";
import type { ReactNode } from "react";
import { SiteFooter } from "@/components/site-footer";
import { TopBar } from "@/components/top-bar";
import { SITE_URL } from "@/lib/site";
import "./globals.css";

// A conditional require keeps the analytics SDK out of the default bundle (budget.spec).
const Analytics: typeof import("@vercel/analytics/next").Analytics | null =
  process.env.NEXT_PUBLIC_FAILCRAFT_ANALYTICS === "1"
    ? require("@vercel/analytics/next").Analytics
    : null;

// Google Tag Manager loads only when NEXT_PUBLIC_GTM_ID is set (Vercel production), never in forks or CI.
const GTM_ID = /^GTM-[A-Z0-9]{4,}$/.test(process.env.NEXT_PUBLIC_GTM_ID ?? "")
  ? process.env.NEXT_PUBLIC_GTM_ID
  : undefined;
// shortcut: no consent banner, so this tag must not set cookies before consent is added where required.
const GTM_LOADER = `if(window.top===window){window.dataLayer=window.dataLayer||[];window.gtag=function(){dataLayer.push(arguments)};gtag("js",new Date());var s=document.createElement("script");s.async=true;s.src="https://www.googletagmanager.com/gtm.js?id=${GTM_ID}";document.head.appendChild(s)}`;

export const metadata: Metadata = {
  metadataBase: new URL(SITE_URL),
  title: { default: "Failcraft: break systems on purpose", template: "%s · Failcraft" },
  description:
    "Rebuild real engineering incidents in your browser. Run deterministic simulations to see where stock, payment, and fairness guarantees break.",
  applicationName: "Failcraft",
  icons: {
    icon: [
      { url: "/icon.svg", type: "image/svg+xml" },
      { url: "/icon-192.png", sizes: "192x192" },
    ],
    apple: "/apple-touch-icon.png",
  },
  openGraph: {
    siteName: "Failcraft",
    type: "website",
    url: "/",
    images: [{ url: "/og.png", width: 1200, height: 630 }],
  },
};

export const viewport: Viewport = { themeColor: "#000000", width: "device-width", initialScale: 1 };

export default function RootLayout({ children }: { children: ReactNode }) {
  return (
    <html lang="en" className={`dark ${GeistSans.variable} ${GeistMono.variable}`}>
      <head>
        {/* Marks a dismissed guide before first paint so it never shifts the layout (see guide.tsx). */}
        <script
          // biome-ignore lint/security/noDangerouslySetInnerHtml: static string, hashed into the CSP by scripts/csp.mjs
          dangerouslySetInnerHTML={{
            __html:
              'try{localStorage.getItem("failcraft:guide-dismissed")==="1"&&(document.documentElement.dataset.guide="off")}catch(e){}',
          }}
        />
        {GTM_ID && (
          // Skipped inside iframes, so embeds on other sites are not tracked.
          // biome-ignore lint/security/noDangerouslySetInnerHtml: static string with a validated id, hashed into the CSP by scripts/csp.mjs
          <script dangerouslySetInnerHTML={{ __html: GTM_LOADER }} />
        )}
      </head>
      <body className="flex min-h-screen flex-col">
        <a
          href="#main"
          data-site-chrome
          className="sr-only focus:not-sr-only focus:fixed focus:left-4 focus:top-4 focus:z-50 focus:rounded-md focus:bg-accent focus:px-3 focus:py-2 focus:text-accent-fg"
        >
          Skip to content
        </a>
        <TopBar />
        <main id="main" className="flex-1">
          {children}
        </main>
        <SiteFooter />
        {Analytics && <Analytics />}
      </body>
    </html>
  );
}
