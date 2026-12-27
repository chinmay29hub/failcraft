import { JsonLd } from "@/components/json-ld";
import { Workspace } from "@/components/workspace/workspace";
import { toReportSources } from "@/lib/report/sources";
import { breadcrumbLd, pageMetadata } from "@/lib/seo";
import { allBoxes, allStories } from "@/lib/source";

export const metadata = pageMetadata({
  title: "FlashSale workspace",
  description:
    "Edit a flash-sale checkout design, run it in your browser and see exactly where it oversells.",
  path: "/sim/flashsale/",
});

export default function Page() {
  // Only the titles and links the report cites reach the client (D9).
  return (
    <>
      <JsonLd
        data={breadcrumbLd([
          { name: "Failcraft", path: "/" },
          { name: "FlashSale workspace", path: "/sim/flashsale/" },
        ])}
      />
      <Workspace sources={toReportSources(allStories, allBoxes)} />
    </>
  );
}
