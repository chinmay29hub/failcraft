# run - orchestrates one real-mode run

`Execute(ctx, Deps, Options, Publisher)` resets the stack, sends the engine's buyer schedule through `loadgen`, collects metrics into the engine's bucket format and has the engine judge it; it returns an `engine.RunFile` plus the ledger.

| File | What |
| --- | --- |
| `run.go` | `Endpoints`, `Deps`, `Options`, `Publisher`, `Execute` |
| `async.go` | `AsyncStores`, `JobEndpoint`, stack/gate reset and start (`resetStack`, `resetGates`, `startGates`); the k8s target fills them in `cmd/failcraft/kube.go` (`kubeAsyncEndpoints`, `kubeJobPods`); store forwards go through a re-forwarding relay (`cmd/failcraft/kube_forward.go`) (`watchReplaced` bounces the store's Toxiproxy proxies, `bounceStore`, whenever the ready store pod changes); job resets retry on 503 (`postRetry`); `Deps.SettleMax` lengthens the settle, the reset budget and the job-reset retry window on k8s (a killed store pod stalls Toxiproxy for about two minutes) |
| `collector.go` | `Collector` (HDR histograms into buckets), `Summary`; `kube_metrics.go` adds Kubernetes metrics, one fetch at a time |
| `metrics.go` | `RealMetricIDs`, `BuildRequest`, and the `Progress`/`Metrics`/`Done`/`PredictionUpdate` update messages |
| `predict.go` | Model prediction vs measured: `Extract`, `Compare`, `Accuracy`, `Predict` |
| `env.go` | `CaptureEnvironment` for the run file |
| `runfile.go` | Run files under `$FAILCRAFT_HOME`: `ID`, `Save`, `List`, `Open` (used by `list`/`export`) |

## Test

```sh
cd cli && go test -race ./internal/run    # no build tag
```

Gotchas: checks, not accuracy, decide pass/fail; own-Postgres runs touch only their `failcraft_` schema.
