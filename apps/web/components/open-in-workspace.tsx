import Link from "next/link";
import { Button } from "@/components/ui/button";

/** A link into the workspace, or plain text while the workspace is not built (never a dead button). */
export function OpenInWorkspace({
  href,
  variant = "default",
}: {
  href: string | null;
  variant?: "default" | "outline";
}) {
  if (href === null)
    return (
      <span className="inline-flex h-7 w-fit items-center rounded-full px-2.5 text-[13px] text-gray-900 shadow-[var(--line)]">
        Workspace coming soon
      </span>
    );
  return (
    <Button asChild variant={variant}>
      <Link href={href}>Open in workspace</Link>
    </Button>
  );
}
