import { cva, type VariantProps } from "class-variance-authority";
import type * as React from "react";
import { cn } from "@/lib/utils";

// Status variants always carry text; never rely on colour alone (see DESIGN.md).
const badgeVariants = cva(
  "inline-flex h-7 w-fit shrink-0 items-center gap-1.5 whitespace-nowrap rounded-full px-2.5 text-[13px]",
  {
    variants: {
      variant: {
        default: "text-gray-900 shadow-[var(--line)]",
        accent: "bg-accent-bg text-accent shadow-[0_0_0_1px_var(--accent-line)]",
        red: "bg-red-bg text-red shadow-[0_0_0_1px_var(--red-line)]",
        green: "bg-green-bg text-green shadow-[0_0_0_1px_var(--green-bg)]",
        amber: "bg-amber-bg text-amber shadow-[0_0_0_1px_var(--amber-bg)]",
      },
    },
    defaultVariants: { variant: "default" },
  },
);

function Badge({
  className,
  variant,
  ...props
}: React.ComponentProps<"span"> & VariantProps<typeof badgeVariants>) {
  return (
    <span data-slot="badge" className={cn(badgeVariants({ variant }), className)} {...props} />
  );
}

export { Badge, badgeVariants };
