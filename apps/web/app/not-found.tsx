import Link from "next/link";
import { Button } from "@/components/ui/button";

export const metadata = { title: "Page not found", robots: { index: false } };

export default function NotFound() {
  return (
    <div className="mx-auto flex min-h-[60vh] max-w-[1440px] flex-col justify-center px-4 py-16 sm:px-8">
      <p className="font-mono text-[13px] tabular-nums text-accent">404</p>
      <h1 className="mt-2 text-balance text-[32px] font-semibold leading-10 tracking-[-1.28px] md:text-[40px] md:leading-[48px]">
        Page not found
      </h1>
      <p className="mt-3 max-w-[560px] text-pretty text-base leading-6 text-gray-900">
        This page doesn’t exist, or it has moved. Check the address for typos, or pick one of these.
      </p>
      <div className="mt-8 flex flex-wrap gap-3">
        <Button asChild>
          <Link href="/scenarios/">Browse scenarios</Link>
        </Button>
        <Button asChild variant="outline">
          <Link href="/docs/">Read the docs</Link>
        </Button>
        <Button asChild variant="outline">
          <Link href="/">Back to home</Link>
        </Button>
      </div>
      <p className="mt-6 max-w-[560px] text-[13px] leading-5 text-gray-900">
        Looking for something specific? Search the docs from{" "}
        <Link href="/docs/" className="text-accent underline underline-offset-2">
          the docs home
        </Link>{" "}
        with{" "}
        <kbd className="rounded bg-gray-100 px-1.5 py-0.5 font-mono text-[12px] text-gray-1000">
          ⌘K
        </kbd>{" "}
        or{" "}
        <kbd className="rounded bg-gray-100 px-1.5 py-0.5 font-mono text-[12px] text-gray-1000">
          Ctrl K
        </kbd>
        .
      </p>
    </div>
  );
}
