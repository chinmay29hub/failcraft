# testpg - throwaway Postgres for CLI integration tests

`Start(t)` runs the pinned postgres image (from `images.json`) with a random superuser password and returns the superuser DSN once ready. Port 5432 is published on 127.0.0.1 (on Linux, the docker bridge gateway so containers can reach it). The container is removed when the test ends; the test skips if Docker is unavailable. Test-only.

```sh
cd cli && go test -race -tags integration ./...    # or make go-integration
```
