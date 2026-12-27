import Link from "next/link";
import { Button } from "@/components/ui/button";
import { WORKSPACE_PATH } from "@/lib/site";

/** A link into the workspace, or plain text when there is nowhere to link (never a dead button). */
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
        {WORKSPACE_PATH === null ? "Workspace coming soon" : "Preset coming soon"}
      </span>
    );
  return (
    <Button asChild variant={variant}>
      <Link href={href}>Open in workspace</Link>
    </Button>
  );
}
