"use client";

import { type ReactNode, useCallback, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";

/** An in-app replacement for `window.confirm`: `await ask("Delete X?")`, and render `dialog`. */
export function useConfirm(): { ask(message: string): Promise<boolean>; dialog: ReactNode } {
  const [message, setMessage] = useState<string | null>(null);
  const resolve = useRef<(ok: boolean) => void>(null);
  const ask = useCallback(
    (m: string) =>
      new Promise<boolean>((res) => {
        resolve.current?.(false);
        resolve.current = res;
        setMessage(m);
      }),
    [],
  );
  const settle = (ok: boolean) => {
    resolve.current?.(ok);
    resolve.current = null;
    setMessage(null);
  };
  const dialog = (
    <Dialog open={message !== null} onOpenChange={(o) => !o && settle(false)}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>Delete?</DialogTitle>
          <DialogDescription className="wrap-anywhere">{message}</DialogDescription>
        </DialogHeader>
        <div className="flex justify-end gap-2">
          <Button variant="outline" onClick={() => settle(false)}>
            Cancel
          </Button>
          <Button
            variant="outline"
            className="text-red hover:bg-red-bg"
            onClick={() => settle(true)}
          >
            Delete
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
  return { ask, dialog };
}
