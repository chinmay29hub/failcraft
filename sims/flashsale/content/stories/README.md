# Failcraft stories

One MDX file per documented real-world incident: `<slug>.mdx`. Each story links to the design presets that reproduce its mechanism.

## Frontmatter contract

```yaml
---
slug: <slug> # equals the file name without .mdx
title: "<Company> <event>, <year>: <short hook>" # omit ", <year>" when year is null
company: <Company>
year: <number | null> # null when no source gives a year (e.g. amazon-lightning-deals, nike-snkrs-draw, liveness-probes-are-dangerous, zalando-black-friday-replicas)
summary: "<one sentence>"
presets: [<ids>] # from: 01-naive-rmw, 02-select-for-update, 03-optimistic-retry,
  # 04-conditional-update, 05-group-commit, 06-row-per-unit,
  # 07-bucketed, 08-redis-queue, 09-waiting-room, 10-lottery,
  # 11-k8s-hpa-spike, 12-k8s-rolling-headroom, 13-k8s-sidecar-limit,
  # 14-k8s-replica-connections, 15-k8s-deploy-smaller, 16-k8s-liveness-db,
  # 17-k8s-retry-amplification
  # [] when no preset fits (edge/lottery stories)
scenario: <scenario id | null> # e.g. alibaba-2012-mini; null otherwise
tags: [<lowercase tags>]
sources: # [] allowed only when no URL exists; say so in the body
  - title: "<title>"
    url: "<url>"
    kind: primary|secondary
verified: true|false # false when any claim rests on unverified or secondary-only material
---
```

## Body sections (H2, in this order)

1. What happened
2. Why it broke
3. How they fixed it
4. Reproduce it in Failcraft
5. Sources (bullet list mirroring the frontmatter)

End with: `> Failcraft is not affiliated with <Company>. This page summarises public sources; it is not a reproduction of <Company>'s systems.`

## Style

250 to 500 words, plain English, factual, no logos or images, no quote longer than one sentence. Facts come only from the research notes in `docs/research/`; unverified items are omitted or labelled **Unverified** with `verified: false`. Keep MDX safe: escape `<` and `{` in prose.
