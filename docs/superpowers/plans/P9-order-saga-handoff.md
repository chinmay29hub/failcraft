# P9 order saga: handoff to the Go side

> Status: implemented (model and Docker). This note is kept as design history.

The design schema now has an `order_saga` box and a `saga` role. The Rust model (exact and flow) is done. This note is what the Go side (`services/internal/saga`, checkout, CLI renderers, poller) must match. The existing `services/internal/saga` package already has the workflow, activities, `Start` and `NewWorker`; none of it is wired.

## Schema (`schema/src/flashsale/design.rs`)

```json
{"id": "saga", "kind": "order_saga",
 "retry": {"max_attempts": 3, "backoff": {"kind": "fixed", "ms": 50}}}
```

Links: `checkout -> saga` with role `saga`, `saga -> payment` with role `payment_provider`. There is no `slots` field (see "Not modelled").

Validation (already enforced in Rust and in `sims/flashsale/ui/src/validate.ts`):

- a checkout has at most one `saga` link, and not a `saga` link together with a direct `payment_provider` link;
- a checkout that links a saga must leave its own `payment_retry` at the default (`max_attempts` 1, backoff `none`): the saga's `retry` is the payment retry policy;
- a saga needs exactly one `payment_provider` link and at least one checkout `saga` link;
- `retry.backoff` is `none`, `fixed` or `exponential` (jitter kinds are rejected: Temporal has none).

## Behaviour the Go side must match

1. **Checkout starts the workflow and waits.** With a `saga` link, checkout does not call the payment provider itself. After the stock reservation it starts workflow `OrderSaga` with workflow ID = the idempotency key (`saga.Start`, which already treats `WorkflowExecutionAlreadyStarted` as a replay) and blocks on the result, holding its thread exactly as a synchronous payment call does. The buyer's answer comes from the workflow result.
2. **Pay retries.** `Pay` is one activity attempt per provider call, with the same idempotency key on every attempt (the provider replays a stored reply). Retry policy from `retry`:
   - `max_attempts` = `MaximumAttempts`;
   - `none` = `InitialInterval` 1 ms, `BackoffCoefficient` 1;
   - `fixed {ms}` = `InitialInterval` ms, `BackoffCoefficient` 1;
   - `exponential {base_ms, cap_ms}` = `InitialInterval` base_ms, `BackoffCoefficient` 2, `MaximumInterval` cap_ms.
   `workflow.go`'s `Policy` has only `MaxAttempts` and `Initial` with coefficient 1: it needs the exponential case.
3. **Retried outcomes.** Retry on provider `500`, `429`, a timeout or a dropped reply (unknown outcome). A decline (`402`) and a captured reply are final (no retry). A `409` (same key still in flight) ends the retries with an unknown outcome.
4. **Activity timeout.** `StartToCloseTimeout` = the payment box's `timeout_ms`, capped by the scenario's `payment_window_ms` (the model's `deadline`). `workflow.go` hard-codes 10 s for Pay today.
5. **Compensation.** When Pay ends in a decline, or the retries run out, run `Cancel` (restore stock, cancel the order) and return `cancelled`. Otherwise run `Confirm` and return `confirmed`. `Confirm` and `Cancel` retry until they succeed (no attempt cap), as now.
6. **Pending, unknown and expiry** follow the existing checkout rules (pending answers the buyer `pending`; with `reservation_expiry` a final unknown outcome leaves the order pending). The saga only replaces the retry loop.

## Metrics (shared ids, labels sorted by key)

Both are counters on the saga box id; the model registers them only with an `order_saga` box.

- `retries_total{box=<saga>}`: Pay calls after the first one of an order. Exact counts every retry call; flow approximates it as provider replays plus outage retries.
- `compensations_total{box=<saga>}`: orders cancelled with stock restored by the checkout that pays through the saga.

`task_queue_backlog{box}` from the plan (D5) is **not** emitted by the model; the real poller may still export it.

## Not modelled (left for real mode, or a later model task)

- Worker slot saturation (`MaxConcurrentActivityExecutionSize`), schedule-to-start latency and `task_queue_backlog`. With checkout waiting for the workflow, in-flight payments are bounded by the checkout threads, so slots only matter when set below that. `NewWorker`'s `slots` stays a Go-side setting (default it to the checkout threads or higher) until a `slots` field and a flow queue station exist.
- The Temporal server's own persistence load.
- Workflow-level timeouts (`WorkflowExecutionTimeout`): none in the model.

## Where to look

- Model: `sims/flashsale/model/src/{validate,payment,model,metrics}.rs`, `flow/{payment,server}.rs`.
- Tests: `sims/flashsale/model/tests/saga.rs`; conformance case `p04-order-saga-retries-and-cancels` in `testdata/conformance/flashsale-catalogue.json`; goldens `order-saga-seed42` and `flow-order-saga-seed42`; cross-validation case `p4-saga` in `testdata/xval/flashsale.json`.
- Box page: `sims/flashsale/content/boxes/order_saga.mdx`.
- Go work still to do: `cli/internal/flashsale/design.go` (read the new box and role, render the Temporal dev server), `services/cmd/saga/main.go`, `services/internal/checkout/server.go` (start and wait), `cli/internal/run/poll_temporal.go`, the catalogue test's `order_saga` exemption (`cli/internal/flashsale/catalogue_test.go`).
