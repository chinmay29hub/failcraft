# cli/internal - packages behind the CLI

Nothing here is importable outside `cli/`. Dependency direction: `cmd/failcraft` -> `run`/`server`/`stack`/`flashsale` -> `kube`/`docker`/`faults`/`engine`.

| Package | What |
| --- | --- |
| [`addons/`](addons/README.md) | Pinned Helm add-on catalogue (`addons.json`) and chart fetch |
| [`assets/`](assets/README.md) | go:embed of WASI engine, static UI, presets |
| [`calibrate/`](calibrate/README.md) | Measures real Postgres/fakepay costs into a calibration profile |
| [`docker/`](docker/README.md) | Asks the Docker CLI for facts used by preflight |
| [`engine/`](engine/README.md) | Runs the Rust engine (WASI) under wazero |
| [`faults/`](faults/README.md) | Fault injection: Toxiproxy, Compose, Patroni, Kubernetes chaos |
| [`flashsale/`](flashsale/README.md) | Maps a FlashSale design onto containers |
| [`images/`](images/README.md) | Pinned container images (`images.json`) |
| [`kube/`](kube/README.md) | The only Kubernetes client, plus `kind/`, `helm/`, `render/`, `k8sit/` |
| [`loadgen/`](loadgen/README.md) | Open-model traffic generator |
| [`preflight/`](preflight/README.md) | Can this machine run the design? |
| [`profile/`](profile/README.md) | Validate and apply calibration profiles |
| [`run/`](run/README.md) | Orchestrates one real run and collects metrics |
| [`server/`](server/README.md) | Hardened loopback API and UI host |
| [`stack/`](stack/README.md) | Target-neutral container description, Compose rendering, state |
| [`testmysql/`](testmysql/README.md), [`testpg/`](testpg/README.md) | Throwaway databases for integration tests |

Run all unit tests: `make go-test`. Tags: `integration` (Docker, real DBs), `e2e` (in `cli/e2e`), `k8s` (live kind, owner only).
