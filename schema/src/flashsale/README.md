# schema/src/flashsale

FlashSale types.

- `mod.rs` - module exports and shared items.
- `design.rs` - `Design`: boxes (tagged by `kind`) and links.
- `scenario.rs` - traffic, buyers, SKUs, fault timeline.
- `edge.rs` - CDN, bot filter, rate limiter, waiting room, lottery settings.
- `k8s.rs` - cluster, deployment, autoscaler, probes, mesh, chaos settings.
- `output.rs` - `FlashSaleSummary`, checks, buckets.
- `real.rs` - buyer schedule for real mode (CLI to WASI contract); not exported to JSON Schema.

Fixtures that must deserialize: `testdata/flashsale/`.
