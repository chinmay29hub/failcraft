# cmd/failcraft - the CLI

`main.go` calls `run(os.Args[1:], newApp())`; `app.go` builds the cobra tree (`newRootCmd`) and maps errors to exit codes (`exitCode`).

| File | Command / role |
| --- | --- |
| `up.go` | `up <sim>`: start a design's containers. Flags: `--design` (preset number, id or file), `--target docker\|k8s`, `--profile lean\|full` (k8s size), `--postgres`/`--mysql` (own local instance), `--opt-in`, `--emulate-amd64`, `--observability`, `--yes`, `--no-ui` |
| `run.go`, `run_scenario.go`, `run_async.go` | `run [sim]`: run the design on the stack that is up and judge it. Flags include `--scenario`, `--seed`, `--duration-ms`, `--max-lag`, `--profile`, `--json`; async stores/gates wiring and the default scenario |
| `ui.go`, `browser.go` | `ui [sim]`: serve the web UI (`internal/server`) and open a browser |
| `down.go` | `down [sim]`: stop containers; `--purge` also deletes data |
| `list.go` | `list`: sims, designs and the running stack |
| `export.go` | `export [run-id\|latest]`: write a saved run's `run.json.gz` |
| `prune.go` | `prune`: remove images failcraft pulled or built |
| `doctor.go` | `doctor [sim]`: preflight checks |
| `calibrate.go` | `calibrate [sim]`: measure the running stack, save a profile |
| `kube.go`, `kube_metrics.go` | k8s-target helpers (project/cluster naming, exit codes, metric reading) |

## Test

```sh
cd cli && go test -race ./cmd/failcraft                      # unit tests
cd cli && go test -race -tags integration ./cmd/failcraft    # admission, async, calibrate, failover, lifecycle, own, run; need Docker
```

Gotchas: embeds assets, so run `make cli-wasm cli-sims` (or `make cli`) first; exit code 2 means a refused policy (own-instance rules, invalid cluster name).
