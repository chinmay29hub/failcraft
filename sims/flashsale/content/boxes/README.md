# Box reference pages

One MDX file per smart-box kind (file name = `kind`). They feed the docs site and the inspector help text. Content is drawn only from the design spec (section 7.3 to 7.7), the P2a architecture brief and `docs/research/`.

## Frontmatter contract

```yaml
---
kind: <kind>                  # equals the file name and the BoxConfig kind tag
title: "<Human title>"
category: traffic|edge|kubernetes|services|data
summary: "<one sentence>"
real_default: "<default real technology, 'Failcraft service' or 'model only'>"
real_alternatives: [<list of strings>]
model_only: true|false        # true when the box cannot run on a laptop
available_from: "P2a"|"P2b"|"P2c"|"P2d"
sources:
  - title: "<title>"
    url: "<url or repo-relative path>"
---
```

`available_from`: P2a buyers, load_balancer, checkout, postgres, payment. P2b stores and async boxes (mysql, distributed_sql, connection_pooler, cache_kv, nosql, queue_stream, worker, outbox_relay, reconciler, reservation_expiry, order_saga). P2c edge, bots, dns (cdn, bot_filter, rate_limiter, waiting_room, lottery, bots, dns). P2d Kubernetes (cluster, deployment, autoscaler, health_probes, gateway, service_mesh, chaos).

## Body sections (H2, in this order)

1. What it models
2. Settings (exact field names for P2a boxes; for later boxes, a line starting "Planned — arrives in P2x:" followed by prose, with no invented field names)
3. Failure modes
4. Real mode
5. Sources

Rules: only facts from the sources above; anything the research marks as unverified is labelled unverified or omitted; keep prose MDX-safe (no bare `<` or curly braces outside code spans). Locks are a strategy, not a box, and are covered in the `postgres` and `cache_kv` pages.
