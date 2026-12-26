# vstock - atomic stock on Valkey

`Client` (`New(addr, password)`) with `Reserve`, `Release`, `ReleaseOnce` (marker so a retry cannot double-add), `Get` and `CompareAndSet`. `stock.lua` holds the atomic script; `vstock.go` loads and calls it. It satisfies checkout's `StockKV` interface.

```sh
cd services && go test -race -tags integration ./internal/vstock    # vstock_integration_test.go, needs Docker
```

Gotcha: keep the logic in the Lua script so it stays atomic.
