"use client";

import { useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { embedSnippet } from "@/lib/workspace/embed";
import { copyShortcut } from "@/lib/workspace/platform";

/** The share dialog's iframe code, for a post or README. Same copy pattern as the link. */
export function EmbedSnippet({ encoded, name }: { encoded: string; name: string }) {
  const [copy, setCopy] = useState<"idle" | "copied" | "failed">("idle");
  const area = useRef<HTMLTextAreaElement>(null);
  const code = embedSnippet(encoded, name);
  const copyCode = async () => {
    try {
      await navigator.clipboard.writeText(code);
      setCopy("copied");
    } catch {
      setCopy("failed");
      area.current?.focus();
      area.current?.select();
    }
  };
  return (
    <div className="grid gap-2">
      <label htmlFor="embed-code" className="text-sm font-medium">
        Embed
      </label>
      <textarea
        id="embed-code"
        ref={area}
        readOnly
        rows={3}
        name="embed-code"
        spellCheck={false}
        value={code}
        onFocus={(e) => e.currentTarget.select()}
        className="resize-none rounded-md bg-gray-100 px-3 py-2 font-mono text-[13px] shadow-[var(--line)]"
      />
      <div>
        <Button variant="outline" onClick={copyCode}>
          <span aria-live="polite">{copy === "copied" ? "Copied" : "Copy embed code"}</span>
        </Button>
      </div>
      {copy === "failed" && (
        <p role="status" className="text-[13px] text-gray-900">
          Press {copyShortcut()} to copy
        </p>
      )}
      <p className="text-[13px] text-gray-900">
        Embeds load from failcraft.vercel.app and replay with its engine.
      </p>
    </div>
  );
}
