# testinfra - pinned throwaway containers for tests

Helpers that start pinned containers for integration tests: `Valkey`, `Memcached`, `DynamoDB`, `NATS`, `ElasticMQ`, `Kafka`, and `Ref` (image reference lookup). Test-only; needs Docker.

```sh
cd services && go test -race -tags integration ./internal/testinfra    # testinfra_integration_test.go
```
