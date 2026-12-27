# svc - shared service plumbing

| File | What |
| --- | --- |
| `main.go` | `Main(name, build)` / `Run`: every service binary's entry (config from `FAILCRAFT_CONFIG`, `<name> health` subcommand, graceful shutdown); `Build` signature |
| `http.go` | `WriteJSON`, `DecodeJSON`, `Serve`, `Healthcheck`, `MountAdmin` (`/healthz`, `/readyz`, `POST /admin/metrics/drain`) |
| `metrics.go` | `Metrics`: counters, gauges, HDR histograms (`Inc`, `SetGauge`, `Observe`, `Drain`, `Reset`) |
| `metricid.go` | `MetricID(name, labels...)` building `name{label="value"}` IDs |
| `otel.go` | `SetupOTel`, `Traced` handler wrapper |

```sh
cd services && go test -race ./internal/svc    # main_test.go, otel_test.go, svc_test.go
```

Gotcha: metric IDs are a cross-language contract with the engine (labels sorted by key).
