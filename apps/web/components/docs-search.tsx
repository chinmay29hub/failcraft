"use client";

import { useDocsSearch } from "fumadocs-core/search/client";
import { staticClient } from "fumadocs-core/search/client/orama-static";
import {
  SearchDialog,
  SearchDialogClose,
  SearchDialogContent,
  SearchDialogHeader,
  SearchDialogIcon,
  SearchDialogInput,
  SearchDialogList,
  SearchDialogOverlay,
  type SharedProps,
} from "fumadocs-ui/components/dialog/search";
import { useMemo } from "react";
import { rankResults } from "@/lib/docs-search-rank";

/** Default static search dialog, with title/heading matches ranked above content-only ones. */
export default function DocsSearchDialog(props: SharedProps) {
  const client = useMemo(() => staticClient({ from: "/search.json" }), []);
  const search = useDocsSearch({
    client: {
      search: async (q) => rankResults(await client.search(q), q),
      deps: [client],
    },
  });
  return (
    <SearchDialog {...search} {...props}>
      <SearchDialogOverlay />
      <SearchDialogContent>
        <SearchDialogHeader>
          <SearchDialogIcon />
          <SearchDialogInput />
          <SearchDialogClose />
        </SearchDialogHeader>
        <SearchDialogList />
      </SearchDialogContent>
    </SearchDialog>
  );
}
