# sims/flashsale/model/src

Rust source of the FlashSale model; the file-by-file map is in `../README.md`.

Subfolders: `sql/` (SQL stock stores), `queue/` (message brokers), `edge/` (CDN, filters, limiter, lottery, waiting room), `k8s/` (modelled control plane), `flow/` (fluid flow-engine model). `lib.rs` declares modules and exposes `SIM_ID`/`build`. All randomness goes through named engine RNG streams; metric ids are formatted only in `metrics.rs`.
