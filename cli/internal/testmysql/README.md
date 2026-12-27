# testmysql - throwaway MySQL for CLI integration tests

`Start(t, imagesJSON)` starts a MySQL container from the pinned images JSON passed in and returns a DSN; used by the MySQL, ProxySQL and `flashsale` integration tests. Test-only, needs Docker. A twin lives in `services/internal/testmysql`.

```sh
cd cli && go test -race -tags integration ./internal/flashsale/...
```
