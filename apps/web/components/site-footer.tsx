import Link from "next/link";
import { Mark } from "@/components/top-bar";
import { NAV_LINKS } from "@/lib/site";

export function SiteFooter() {
  return (
    <footer data-site-chrome className="mt-16 shadow-[0_-1px_0_0_var(--gray-400)]">
      <div className="mx-auto flex max-w-[1440px] flex-col gap-6 px-4 py-8 sm:px-8">
        <div className="flex flex-wrap items-center justify-between gap-4">
          <div className="flex items-center gap-3">
            <Mark />
            <span translate="no" className="text-base font-semibold tracking-[-0.32px]">
              Failcraft
            </span>
            <span className="text-[13px] text-gray-900">Apache-2.0</span>
          </div>
          <nav aria-label="Footer">
            <ul className="flex flex-wrap gap-x-6 text-sm text-gray-900">
              {NAV_LINKS.map((l) => (
                <li key={l.href}>
                  {l.external ? (
                    <a
                      href={l.href}
                      target="_blank"
                      rel="noopener noreferrer"
                      className="inline-flex min-h-11 items-center rounded-md hover:text-gray-1000"
                    >
                      {l.label}
                      <span className="sr-only"> (opens in a new tab)</span>
                    </a>
                  ) : (
                    <Link
                      href={l.href}
                      className="inline-flex min-h-11 items-center hover:text-gray-1000"
                    >
                      {l.label}
                    </Link>
                  )}
                </li>
              ))}
            </ul>
          </nav>
        </div>
        <p className="max-w-[720px] text-[13px] leading-5 text-gray-900">
          Failcraft is not affiliated with the companies named in its stories. Stories summarise
          public sources.
        </p>
      </div>
    </footer>
  );
}
