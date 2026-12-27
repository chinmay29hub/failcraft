type Route =
  | {
      src: string;
      status?: number;
      dest?: string;
      headers?: Record<string, string>;
      continue?: boolean;
    }
  | { handle: "filesystem" };

export function vercelConfig(options: { preview: boolean }): { version: 3; routes: Route[] };
export function writeOutput(options: { outDir: string; destDir: string; preview: boolean }): void;
