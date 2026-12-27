import { renderOgImage } from "@/lib/og";

export const dynamic = "force-static";

export const GET = () => renderOgImage({ eyebrow: "Docs", title: "Failcraft documentation" });
