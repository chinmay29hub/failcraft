# testpg - throwaway Postgres for service tests

Starts a Postgres container for `integration`-tagged tests and returns a DSN. Test-only; Docker required.

```sh
cd services && go test -race -tags integration ./internal/testpg
```
