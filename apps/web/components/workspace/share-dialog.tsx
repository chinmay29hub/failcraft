"use client";

import { useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { EmbedSnippet } from "@/components/workspace/embed-snippet";
import { useWorkspace, useWorkspaceStore } from "@/components/workspace/workspace-provider";
import { download, encodeFile, exportName, toDesignFile } from "@/lib/workspace/files";
import { copyShortcut } from "@/lib/workspace/platform";
import { encodeShare, MAX_SHARE_URL, shareUrl } from "@/lib/workspace/share";

type Link = { url: string; encoded: string } | "error" | null;
type Copy = "idle" | "copied" | "failed";

const grouped = (n: number) => n.toLocaleString("en-US");

export function ShareDialog({
  open,
  onOpenChange,
  maxLength = MAX_SHARE_URL,
}: {
  open: boolean;
  onOpenChange(open: boolean): void;
  maxLength?: number;
}) {
  const store = useWorkspaceStore();
  const name = useWorkspace((s) => s.doc.name);
  const engineVersion = useWorkspace((s) => s.engineVersion);
  const [link, setLink] = useState<Link>(null);
  const [copy, setCopy] = useState<Copy>("idle");
  const input = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!open) return;
    let live = true;
    setLink(null);
    setCopy("idle");
    encodeShare({ v: 1, engine_version: engineVersion, doc: store.getState().doc }).then(
      (encoded) =>
        live && setLink({ url: shareUrl(location.origin + location.pathname, encoded), encoded }),
      () => live && setLink("error"),
    );
    return () => {
      live = false;
    };
  }, [open, store, engineVersion]);

  const copyLink = async () => {
    if (!link || link === "error") return;
    try {
      await navigator.clipboard.writeText(link.url);
      setCopy("copied");
    } catch {
      setCopy("failed");
      input.current?.select();
    }
  };

  const downloadDesign = async () => {
    const { doc } = store.getState();
    download(
      exportName(doc.name, "design"),
      await encodeFile(toDesignFile(doc), false),
      "application/json",
    );
  };
  const fileButton = (
    <Button variant="outline" onClick={downloadDesign}>
      Download design file
    </Button>
  );

  const tooLarge = link !== null && link !== "error" && link.url.length > maxLength;

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>Share this design</DialogTitle>
          <DialogDescription>
            The link holds the design, scenario, seed and engine version. Results are recomputed
            when it opens.
          </DialogDescription>
        </DialogHeader>
        {link === null ? (
          <p aria-busy="true" className="text-sm text-gray-900">
            Building the link…
          </p>
        ) : link === "error" ? (
          <p role="alert" className="text-sm text-red">
            This design couldn't be turned into a link.
          </p>
        ) : tooLarge ? (
          <div className="grid gap-3">
            <p role="alert" className="text-sm text-amber">
              This design is too large for a link ({grouped(link.url.length)} characters; the limit
              is {grouped(maxLength)}). Download it as a file instead.
            </p>
            <div>{fileButton}</div>
          </div>
        ) : (
          <div className="grid gap-2">
            <label htmlFor="share-link" className="text-sm font-medium">
              Share link
            </label>
            <div className="flex gap-2">
              <input
                id="share-link"
                ref={input}
                readOnly
                name="share-link"
                autoComplete="off"
                spellCheck={false}
                value={link.url}
                onFocus={(e) => e.currentTarget.select()}
                className="h-10 min-w-0 flex-1 rounded-md bg-gray-100 px-3 font-mono text-sm tabular-nums shadow-[var(--line)]"
              />
              <Button onClick={copyLink}>
                <span aria-live="polite">{copy === "copied" ? "Copied" : "Copy link"}</span>
              </Button>
            </div>
            {copy === "failed" && (
              <p role="status" className="text-[13px] text-gray-900">
                Press {copyShortcut()} to copy
              </p>
            )}
            <div>{fileButton}</div>
            <div className="mt-4">
              <EmbedSnippet encoded={link.encoded} name={name} />
            </div>
          </div>
        )}
      </DialogContent>
    </Dialog>
  );
}
