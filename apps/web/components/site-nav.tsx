"use client";

import { Menu } from "lucide-react";
import Link from "next/link";
import { usePathname } from "next/navigation";
import { Popover } from "radix-ui";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import { NAV_LINKS } from "@/lib/site";
import { cn } from "@/lib/utils";

const SECTIONS: Record<string, string[]> = {
  "/scenarios/": ["/scenarios/", "/stories/"],
  "/docs/": ["/docs/"],
};

function useCurrent() {
  const path = usePathname();
  return (href: string) => SECTIONS[href]?.some((p) => path.startsWith(p)) ?? false;
}

function NavLink({
  link,
  current,
  className,
  onClick,
}: {
  link: (typeof NAV_LINKS)[number];
  current: boolean;
  className: string;
  onClick?: () => void;
}) {
  const props = {
    href: link.href,
    className,
    onClick,
    "aria-current": current ? ("page" as const) : undefined,
  };
  return link.external ? (
    <a {...props} target="_blank" rel="noopener noreferrer">
      {link.label}
      <span className="sr-only"> (opens in a new tab)</span>
    </a>
  ) : (
    <Link {...props}>{link.label}</Link>
  );
}

const item =
  "rounded-md text-sm text-gray-900 transition-colors hover:bg-gray-100 hover:text-gray-1000 aria-[current=page]:text-gray-1000";
const active = "aria-[current=page]:bg-gray-100";

export function DesktopNav() {
  const isCurrent = useCurrent();
  return (
    <nav
      aria-label="Primary"
      className="hidden items-center gap-1 whitespace-nowrap min-[900px]:flex"
    >
      {NAV_LINKS.map((l) => (
        <NavLink
          key={l.href}
          link={l}
          current={isCurrent(l.href)}
          className={cn(item, active, "px-2.5 py-1.5")}
        />
      ))}
    </nav>
  );
}

export function MobileNav() {
  const [open, setOpen] = useState(false);
  const isCurrent = useCurrent();
  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Popover.Trigger asChild>
        <Button variant="ghost" size="icon" aria-label="Menu" className="min-[900px]:hidden">
          <Menu />
        </Button>
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content
          aria-label="Menu"
          align="end"
          sideOffset={8}
          collisionPadding={16}
          className="z-50 w-56 rounded-xl bg-bg-100 p-2 shadow-[var(--line)] outline-none"
        >
          <ul className="flex flex-col">
            {[...NAV_LINKS, { href: "/docs/run-locally/", label: "Run locally" }].map((l) => (
              <li key={l.href}>
                <NavLink
                  link={l}
                  current={isCurrent(l.href)}
                  onClick={() => setOpen(false)}
                  className={cn(item, active, "flex min-h-11 items-center px-3")}
                />
              </li>
            ))}
          </ul>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}
