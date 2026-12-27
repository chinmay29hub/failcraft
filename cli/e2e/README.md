# cli/e2e - real-mode definition-of-done suite

Drives the built `bin/failcraft` against real containers and checks that every preset's key effect reproduces (spec 8.9). `helpers_test.go` has `TestMain` and the shared driver.

| File | Tag | Tests |
| --- | --- | --- |
| `dod_test.go` | `e2e` | Presets 1-4 (oversell, repeatable-read errors, throughput collapse, retry storm, never oversells) and `TestConformanceVectorsHoldOnRealInfra` |
| `dod_async_test.go` | `e2e` | Presets 5-8 (batched decrements, no oversell, expiry, false sold-out, failover and reconciler repair), worker-crash duplicates, PgBouncer transaction mode, `TestAsyncConformanceVectorsHoldOnRealInfra` |
| `proxysql_test.go` | `e2e` | ProxySQL pinning defeats multiplexing |
| `dsql_test.go` | `e2e` | Heavy tier (`FAILCRAFT_E2E_HEAVY=1`): preset 4 on TiDB, Vitess (emulated on arm64), YugabyteDB and CockroachDB, and CockroachDB 40001 retries |
| `catalogue_conformance_test.go` | `e2e` | `TestCatalogueConformanceOnRealInfra`: replays `flashsale-catalogue.json` on every case whose design has a real implementation; known divergences are skipped with the reason |
| `k8s_test.go` | `k8s` | Kubernetes target: presets 1 and 4, gateway entry, clean second run, `down` vs `down --purge`, ambient config untouched |

## Run

```sh
make e2e-real                        # builds cli + services-image, then go test -tags e2e (about 10 min)
FAILCRAFT_MEASURE=1 make e2e-real    # also writes measured-ram.json (peak RAM per container kind)
make nightly-real                    # calibrate an isolated stack, run the suite, write tmp/nightly/
make go-vet-k8s                      # compile check of the k8s tag only
make k8s-it                          # OWNER ONLY: creates real kind clusters; refuses when run by automation
```

## Gotchas

- Needs Docker (8 GB recommended) and the pre-built `failcraft-services:dev` image.
- Correctness checks decide pass/fail; accuracy is recorded via `FAILCRAFT_ACCURACY_OUT`, not gated.
- The k8s suite skips unless `FAILCRAFT_K8S_IT=1` and the run is not automated. It never reads `~/.kube`.
- The heavy tier pulls several GB of images and needs about 4 GiB free for TiDB. Run it with `FAILCRAFT_E2E_HEAVY=1 FAILCRAFT_MEASURE=1`.
