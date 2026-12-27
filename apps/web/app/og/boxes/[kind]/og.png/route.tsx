import { notFound } from "next/navigation";
import { renderOgImage } from "@/lib/og";
import { allBoxes, getBox } from "@/lib/source";

export const dynamic = "force-static";

export const generateStaticParams = () => allBoxes.map((b) => ({ kind: b.kind }));

export async function GET(_req: Request, { params }: { params: Promise<{ kind: string }> }) {
  const box = getBox((await params).kind);
  if (!box) notFound();
  return renderOgImage({ eyebrow: "Docs · Box", title: box.title });
}
