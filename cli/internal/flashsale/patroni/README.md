# flashsale/patroni - HA Postgres image

`Dockerfile` for `failcraft-patroni:dev`: the pinned `postgres:18` image (digest) plus a Python venv at `/opt/patroni` with `patroni[etcd3]==4.1.1` and psycopg[binary]==3.3.11; entrypoint `patroni`.

```sh
make patroni-image     # docker build -t failcraft-patroni:dev cli/internal/flashsale/patroni
```

Used by `../render_patroni.go` (3 etcd members and the Patroni nodes); failover is `faults.KillPatroniLeader`.

Gotcha: keep the `FROM` ref equal to the `postgres` entry of `cli/internal/images/images.json`.
