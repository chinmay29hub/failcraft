import type { Metadata } from "next";
import Link from "next/link";
import { StoryCardView } from "@/components/story-card";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { featuredStories, toStoryCard } from "@/lib/content/stories";
import { allStories } from "@/lib/source";

export const metadata: Metadata = { alternates: { canonical: "/" } };

const wrap = "mx-auto max-w-[1440px] px-4 sm:px-8";
const h2 = "text-xl font-semibold tracking-[-0.4px]";

const FEATURES = [
  [
    "Runs in your browser",
    "A deterministic Rust engine compiled to WebAssembly. Nothing to install, no accounts.",
  ],
  [
    "Checks correctness",
    "Every run counts oversold units, duplicate orders, payment mismatches and fairness, not just latency.",
  ],
  [
    "Grounded in real incidents",
    "Each preset ties to a documented incident, retold from public sources.",
  ],
  [
    "Same seed, same result",
    "The same design, scenario and seed give identical results in every browser.",
  ],
];

const STEPS = [
  [
    "Simulate",
    "Start from a design preset or build your own from smart boxes: components that understand the domain, like a stock store that knows it holds stock.",
  ],
  [
    "Break",
    "Add buyers, inject faults and swap strategies. See where it oversells, double-charges or stalls, and why.",
  ],
  [
    "Prove",
    "Run the same design on real Postgres, Valkey and Kafka on your machine with the failcraft CLI, then compare it with the model.",
  ],
];

export default function Page() {
  const featured = featuredStories(allStories.map(toStoryCard));
  return (
    <div className="pb-8">
      <section className={`${wrap} pb-12 pt-12 md:pt-20`}>
        <Badge>Open source · Apache-2.0</Badge>
        <h1 className="mt-4 max-w-[900px] text-balance text-[32px] font-semibold leading-10 tracking-[-1.28px] md:text-[48px] md:leading-[56px] md:tracking-[-2.88px]">
          Break systems on purpose.
        </h1>
        <p className="mt-4 max-w-[720px] text-pretty text-base leading-6 text-gray-900">
          Failcraft is a set of interactive simulations for experienced engineers. Rebuild a real
          incident from smart boxes, run it in your browser, and see exactly where correctness
          breaks.
        </p>
        <div className="mt-8 flex flex-wrap gap-3">
          <Button asChild>
            <Link href="/scenarios/">Browse scenarios</Link>
          </Button>
          <Button asChild variant="outline">
            <Link href="/docs/">Read the docs</Link>
          </Button>
        </div>
      </section>

      <section className={`${wrap} py-8`}>
        <h2 className={h2}>What Failcraft is</h2>
        <p className="mt-2 max-w-[720px] text-base leading-6 text-gray-900">
          Each simulation recreates a real situation where systems break under pressure. The first,
          FlashSale Lab, puts 2,000 buyers against 500 headphones in the same second.
        </p>
        <dl className="mt-6 grid gap-6 sm:grid-cols-2">
          {FEATURES.map(([term, desc]) => (
            <div key={term}>
              <dt className="text-base font-semibold leading-6">{term}</dt>
              <dd className="mt-1 text-sm leading-5 text-gray-900">{desc}</dd>
            </div>
          ))}
        </dl>
      </section>

      <section className={`${wrap} py-8`}>
        <h2 className={h2}>How it works</h2>
        <ul className="mt-6 grid gap-4 md:grid-cols-3">
          {STEPS.map(([title, desc], i) => (
            <li key={title} className="flex">
              <Card className="flex flex-1 flex-col gap-2 p-5">
                <p className="font-mono text-[13px] text-gray-900">{`0${i + 1}`}</p>
                <h3 className="text-base font-semibold leading-6">{title}</h3>
                {title === "Prove" && <Badge className="my-1">In development</Badge>}
                <p className="text-sm leading-5 text-gray-900">{desc}</p>
              </Card>
            </li>
          ))}
        </ul>
      </section>

      <section className={`${wrap} py-8`}>
        <h2 className={h2}>Real incidents, reproducible</h2>
        <ul className="mt-6 grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
          {featured.map((s) => (
            <li key={s.slug} className="flex">
              <div className="flex-1">
                <StoryCardView story={s} />
              </div>
            </li>
          ))}
        </ul>
        <p className="mt-4 text-sm">
          <Link href="/scenarios/" className="text-accent underline">
            Browse all {allStories.length} stories
          </Link>
        </p>
      </section>

      <section className={`${wrap} py-8`}>
        <Card className="flex flex-col items-start gap-3 p-6">
          <h2 className={h2}>Run it on your machine</h2>
          <p className="max-w-[720px] text-base leading-6 text-gray-900">
            Real mode runs a design on Docker, your own local databases or a local Kubernetes
            cluster. It never touches remote systems.
          </p>
          <Button asChild variant="outline">
            <Link href="/docs/run-locally/">Run locally</Link>
          </Button>
        </Card>
      </section>
    </div>
  );
}
