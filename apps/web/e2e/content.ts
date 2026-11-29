import { readContent } from "../lib/content/read";
import type { BoxFrontmatter, StoryFrontmatter } from "../lib/content/schema";

export const stories = (): StoryFrontmatter[] =>
  readContent("stories").map((e) => e.frontmatter as StoryFrontmatter);
export const boxes = (): BoxFrontmatter[] =>
  readContent("boxes").map((e) => e.frontmatter as BoxFrontmatter);
