# docker - the local Docker CLI

`SystemExec(ctx, progress, args...)` runs `docker` with a cleaned child environment. `Client` (`In(dir)`) provides `Info`, `ComposeVersion`, `ImagePresent`, `MemInUse` and compose argument building; `Platform(Info)` names the CPU platform. Preflight asks it whether the daemon is reachable, whether Compose is new enough (2.23.1 or newer) and how much memory is in use; `stack`, `flashsale` and `faults` run Compose through it.

```sh
cd cli && go test -race ./internal/docker    # docker_test.go (parser tests)
```

Gotchas: talks only to the local daemon the Docker CLI is configured for. Real mode recommends 8 GB for Docker.
