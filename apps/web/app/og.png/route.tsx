import { renderOgImage } from "@/lib/og";

export const dynamic = "force-static";

export const GET = () =>
  renderOgImage({ eyebrow: "Interactive system simulations", title: "Break systems on purpose." });
