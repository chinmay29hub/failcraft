import type { LucideIcon } from "lucide-react";
import type { ReactNode } from "react";

/** A tab whose feature is not built yet: what it will be, what to do meanwhile. */
export function EmptyTab({
  icon: Icon,
  title,
  description,
  body,
  children,
}: {
  icon: LucideIcon;
  title: string;
  description: string;
  body: string;
  children: ReactNode;
}) {
  return (
    <div className="flex flex-col gap-2">
      <Icon aria-hidden="true" className="size-6 text-gray-900" />
      <h1 className="text-xl font-semibold tracking-[-0.4px]">{title}</h1>
      <p className="max-w-[720px] text-base leading-6 text-gray-900">{description}</p>
      <p className="text-sm text-gray-900">Not available yet.</p>
      <p className="max-w-[720px] text-base leading-6">{body}</p>
      <div className="mt-2 flex flex-wrap gap-2">{children}</div>
    </div>
  );
}
