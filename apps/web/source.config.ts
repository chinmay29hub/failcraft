import { defineCollections, defineDocs } from "fumadocs-mdx/config";
import { boxSchema, storySchema } from "./lib/content/schema";

export const docs = defineDocs({ dir: "content/docs" });

// `files` keeps each folder's README.md out.
export const stories = defineCollections({
  type: "doc",
  dir: "../../sims/flashsale/content/stories",
  files: ["*.mdx"],
  schema: (ctx) => storySchema(ctx),
});

export const boxes = defineCollections({
  type: "doc",
  dir: "../../sims/flashsale/content/boxes",
  files: ["*.mdx"],
  schema: (ctx) => boxSchema(ctx),
});
