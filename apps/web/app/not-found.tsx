import Link from "next/link";
import { Button } from "@/components/ui/button";

export const metadata = { title: "Page not found", robots: { index: false } };

export default function NotFound() {
  return (
    <div className="mx-auto max-w-[1440px] px-4 py-16 sm:px-8">
      <h1 className="text-balance text-[32px] font-semibold leading-10 tracking-[-1.28px]">
        Page not found
      </h1>
      <p className="mt-2 max-w-[720px] text-base leading-6 text-gray-900">
        This page doesn’t exist, or it has moved.
      </p>
      <div className="mt-6 flex flex-wrap gap-3">
        <Button asChild>
          <Link href="/scenarios/">Browse scenarios</Link>
        </Button>
        <Button asChild variant="outline">
          <Link href="/docs/">Read the docs</Link>
        </Button>
      </div>
    </div>
  );
}
