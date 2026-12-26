# testmysql - throwaway MySQL for service tests

Starts a MySQL container for `integration`-tagged tests (MySQL store). Test-only; Docker required. Twin of `cli/internal/testmysql`.

```sh
cd services && go test -race -tags integration ./internal/checkout
```
