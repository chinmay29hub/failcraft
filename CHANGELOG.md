# Changelog

All notable changes are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The engine version in `Cargo.toml` names the versioned engine assets, and it changes whenever simulation results change.

## [Unreleased]

## [0.2.0] - 2027-01-01

Simulation results change in this release, so the engine version is now 0.2.0. Runs and share links saved on 0.1.0 still open on the 0.1.0 engine.

### Added

- **Network hop latency:** a new `http_hop_ns` field (default 1 ms, at most 1 s) adds the cost of each HTTP hop, and rejected requests now take time to come back instead of failing instantly.
- **Calibration** measures the HTTP hop and the load-balancer hops, and skips the hop count when a design has a gateway or service mesh in front.
- **Old engines are kept:** the site build restores every engine listed in `engine-archive.json`, checked by sha256.
- Google Analytics and Search Console on the website.

### Changed

- **Retries:** a 403 is final. After a 429, buyers wait `Retry-After` only when the rate limiter sets `retry_after_ms`, and their patience no longer cuts retries short. Real mode sends whole seconds, rounded up.
- **Bots** send on a real fixed schedule, whatever the replies.
- **Idempotency keys** are claimed and finished as pooled autocommit transactions, and the Flow engine charges their database CPU.
- **Service mesh:** a mesh overflow is neither retried by the mesh nor ejected.
- Key-value stores charge app time before the reservation. The rolling-update reconcile loop is capped at 4 steps. Preset 08 uses an 8-core Postgres.

### Fixed

- Faults: a pause now holds work correctly, and a drain counts its clients.
- The CLI renders the mesh waypoint opt-out correctly, and `predict` sums confirmed orders across SKUs.
- The Homebrew cask's postflight path.
- CLI tests build on Windows.

### Known gaps

- On 15 large (100k-buyer) cross-checks the Flow engine still disagrees with the Exact engine. They are listed with reasons in `testdata/xval/flashsale.json`; use the Exact engine when the numbers matter.

## [0.1.0] - 2026-12-30

The first release. It is live as a website at <https://failcraft.vercel.app>, and the `failcraft` CLI is published for macOS, Linux and Windows (see [Install the CLI](README.md#-install-the-cli)).

### Added

- **Flash Sale lab** in the browser: a design canvas, an inspector for every box, Exact and Flow engines, checks that judge correctness, a timeline with a "show where it broke" jump, saved designs, run history, compare, experiments and a printable report.
- **17 presets**, from the broken naive checkout to its fixes, a waiting room, a lottery and seven Kubernetes incidents.
- **Embed player** at `/embed/?preset=<id>` for iframes.
- **Workspace editing:** undo and redo, multi-select with a marquee, a faults editor, and clearer errors that name the field and the kept value.
- **Cluster chart** for the Kubernetes presets (ready pods, queue depth, p99, restarts, rejections), and a `kv_ops_total` metric for cache and key-value stores.
- **Latency check:** a warn-only "Latency p99" row, so a design can be correct but slow without failing the run.
- **Docs search**, a docs layout with a full-height sidebar, and a "Run locally" guide.
- **CLI (`failcraft`)** for real mode on Docker and on its own local kind cluster, plus calibration.

### Changed

- Nothing runs automatically any more. Loading a preset only loads it, and the first Run downloads the engine.
- On screens under 768 px the canvas is read-only, with a notice, and the box list sits below it.
- Presets 08 (Redis queue) and 12 (rolling-update headroom) were retuned so they show the same result on every seed. The engine version stays 0.1.0, so the frozen 0.1.0 goldens were regenerated.

### Fixed

- The Flow engine rescales an autoscaled service's queue when replicas change (incident presets 11, 12, 15 and 17).
- The canvas no longer collapses to zero height on desktop (it did for a short time after a layout change).
- The CLI stops its relay and watcher goroutines, and waits for them, before tearing a stack down.
- Several inspector bugs: a number field silently reverting, stale errors after an edit, and a Getting-started strip that lost its progress when you left the Workspace tab.


[Unreleased]: https://github.com/chinmay29hub/failcraft/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/chinmay29hub/failcraft/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/chinmay29hub/failcraft/releases/tag/v0.1.0
