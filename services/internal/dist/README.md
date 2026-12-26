# dist - latency distributions

`Dist` (JSON-compatible with the Rust model's distribution; `UnmarshalJSON`/`MarshalJSON`) with `Sample(rand)` returning a `time.Duration`, so real services emulate service time like the model. Single file `dist.go`.

```sh
cd services && go test -race ./internal/dist    # dist_test.go
```

Gotcha: the JSON shape is shared with `schema/`; change it there first.
