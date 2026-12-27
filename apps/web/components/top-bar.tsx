import Link from "next/link";
import type { ReactNode } from "react";
import { DesktopNav, MobileNav } from "@/components/site-nav";
import { Button } from "@/components/ui/button";

/** Original mark: rounded square with an inner cut. */
export function Mark() {
  return (
    <span aria-hidden="true" className="relative size-6 flex-none rounded-[7px] bg-accent">
      <span className="absolute inset-[7px] rounded-[3px] bg-bg-100" />
    </span>
  );
}

export function TopBar({ breadcrumb }: { breadcrumb?: ReactNode }) {
  return (
    <header
      data-site-chrome
      className="sticky top-0 z-40 flex h-16 items-center gap-3 bg-bg-100 px-4 sm:px-6"
    >
      <Link href="/" className="flex items-center gap-3 rounded-md max-sm:min-h-11">
        <Mark />
        <span translate="no" className="text-base font-semibold tracking-[-0.32px]">
          Failcraft
        </span>
      </Link>
      <div id="topbar-slot" className="flex min-w-0 items-center gap-1">
        {breadcrumb}
      </div>
      <div className="flex-1" />
      <DesktopNav />
      <Button asChild variant="outline" size="sm" className="hidden min-[900px]:inline-flex">
        <Link href="/docs/run-locally/">Run locally</Link>
      </Button>
      <MobileNav />
    </header>
  );
}
