import { DocsDescription, DocsPage, DocsTitle } from "fumadocs-ui/layouts/docs/page";
import Link from "next/link";
import { DocsContainer } from "@/components/docs-container";
import { JsonLd } from "@/components/json-ld";
import { Badge } from "@/components/ui/badge";
import { Card } from "@/components/ui/card";
import { groupBoxes } from "@/lib/content/boxes";
import { breadcrumbLd, pageMetadata } from "@/lib/seo";
import { allBoxes } from "@/lib/source";

const DESCRIPTION =
  "Every smart box in FlashSale Lab: what it models, its settings, how it fails and what runs in real mode.";

export const generateMetadata = () =>
  pageMetadata({
    title: "Box reference",
    description: DESCRIPTION,
    path: "/docs/boxes/",
    image: "/og/boxes/og.png",
  });

export default function Page() {
  return (
    <DocsPage tableOfContent={{ enabled: false }} slots={{ container: DocsContainer }}>
      <JsonLd
        data={breadcrumbLd([
          { name: "Failcraft", path: "/" },
          { name: "Docs", path: "/docs/" },
          { name: "Box reference", path: "/docs/boxes/" },
        ])}
      />
      <DocsTitle>Box reference</DocsTitle>
      <DocsDescription>{DESCRIPTION}</DocsDescription>
      {groupBoxes(allBoxes).map((g) => (
        <section key={g.category} className="flex flex-col gap-4">
          <h2 className="text-xl font-semibold tracking-[-0.4px]">{g.label}</h2>
          <ul className="grid gap-4 sm:grid-cols-2">
            {g.boxes.map((b) => (
              <li key={b.kind} className="flex">
                <Card className="relative flex flex-1 flex-col gap-2 p-5 hover:bg-gray-100">
                  <h3 className="text-base font-semibold leading-6">
                    <Link href={`/docs/boxes/${b.kind}/`} className="after:absolute after:inset-0">
                      {b.title}
                    </Link>
                  </h3>
                  <p className="text-[13px] leading-5 text-gray-900">{b.summary}</p>
                  <div className="mt-auto flex flex-wrap items-center gap-2 pt-2">
                    <span className="font-mono text-[13px] text-gray-900">{b.real_default}</span>
                    {b.model_only && <Badge>Model only</Badge>}
                  </div>
                </Card>
              </li>
            ))}
          </ul>
        </section>
      ))}
    </DocsPage>
  );
}
