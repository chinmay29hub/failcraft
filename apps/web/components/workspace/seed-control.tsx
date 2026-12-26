"use client";

import { useId, useState } from "react";
import { badgeVariants } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { useWorkspace, useWorkspaceStore } from "@/components/workspace/workspace-provider";
import { cn } from "@/lib/utils";

const SEED = /^[0-9a-f]{16}$/;

const randomSeed = (): string =>
  Array.from(crypto.getRandomValues(new Uint8Array(8)), (b) =>
    b.toString(16).padStart(2, "0"),
  ).join("");

export function SeedControl() {
  const store = useWorkspaceStore();
  const seed = useWorkspace((s) => s.doc.request.seed);
  const [open, setOpen] = useState(false);
  const [value, setValue] = useState(seed);
  const [error, setError] = useState<string>();
  const inputId = useId();

  const apply = () => {
    const v = value.trim().toLowerCase();
    if (!SEED.test(v)) {
      setError("Seed must be 16 hex characters (0-9, a-f).");
      return;
    }
    store.getState().setRequestField(["seed"], v);
    setOpen(false);
  };

  return (
    <Popover
      open={open}
      onOpenChange={(o) => {
        setOpen(o);
        if (o) {
          setValue(seed);
          setError(undefined);
        }
      }}
    >
      <PopoverTrigger
        className={cn(
          badgeVariants(),
          "relative h-8 cursor-pointer font-mono tabular-nums hover:bg-gray-100 max-sm:before:absolute max-sm:before:inset-x-0 max-sm:before:-inset-y-1.5", // 44px tap area
        )}
      >
        seed {seed}
      </PopoverTrigger>
      <PopoverContent align="start" className="flex w-80 flex-col gap-3">
        <label htmlFor={inputId} className="text-sm font-medium">
          Seed
        </label>
        <input
          id={inputId}
          value={value}
          onChange={(e) => {
            setValue(e.target.value);
            setError(undefined);
          }}
          onKeyDown={(e) => e.key === "Enter" && !e.metaKey && !e.ctrlKey && apply()}
          spellCheck={false}
          autoComplete="off"
          aria-invalid={error ? true : undefined}
          aria-describedby={error ? `${inputId}-error` : undefined}
          className="h-10 rounded-md bg-gray-100 px-3 font-mono text-sm tabular-nums shadow-[var(--line)]"
        />
        {error && (
          <p id={`${inputId}-error`} role="alert" className="text-sm text-red">
            {error}
          </p>
        )}
        <p className="text-[13px] text-gray-900">
          The same design, scenario and seed always give the same result.
        </p>
        <div className="flex gap-2">
          <Button variant="outline" size="sm" onClick={() => setValue(randomSeed())}>
            Randomize
          </Button>
          <Button size="sm" onClick={apply}>
            Apply
          </Button>
        </div>
      </PopoverContent>
    </Popover>
  );
}
