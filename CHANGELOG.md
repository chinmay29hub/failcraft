# Changelog

All notable changes are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The engine version in `Cargo.toml` names the versioned engine assets, and it changes whenever simulation results change.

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
