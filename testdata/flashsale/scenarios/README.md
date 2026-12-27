# testdata/flashsale/scenarios

Traffic and fault scenarios applied to a design: SKUs, buyer arrivals, bots, fault timeline.

- Historical minis: `alibaba-2012-mini`, `alibaba-2012-faults`, `flipkart-2014-mini`, `kylie-2016-mini`, `snkrs-draw-mini`, `double11-*`.
- Demos: `undersell-demo`, `reservation-ttl-demo`, `redis-failover`.
- Kubernetes: `k8s-flash-spike`, `k8s-steady`.
- Cross-validation workloads: `xval-100k`, `xval-1m` (see `testdata/xval/`).

Type: `schema/src/flashsale/scenario.rs`. Stories reference scenarios by id; the CLI embeds this folder (`make cli-sims`).
