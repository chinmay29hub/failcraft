# Failcraft P6b: Own Postgres, Async fakepay and the Fault Timeline — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** P6b extends P6a's real mode in four ways:

- **Your own Postgres.** `failcraft up flashsale --postgres postgres://me@localhost:5432/dev` runs the design against the user's own local Postgres.
  - Only loopback or private addresses are accepted.
  - Failcraft works only inside its own schema, `failcraft_flashsale`. It shows what it will create and asks first.
  - `down --purge` drops that schema.
- **Async payments.** fakepay gains the async provider of spec §7.3, with the same semantics as P2b's model (P2b D14/D15):
  - stored 500s, 429 rate limits and unknown outcomes;
  - authorise-then-capture with auto-void;
  - pending payments with status checks;
  - webhooks that arrive late, twice or out of order;
  - late authorisation.

  Checkout gains the matching consumer: payment retries, the `pending` outcome, status checks, the webhook handler with its refund path, and delayed capture.
- **Fault timeline.** `failcraft run` reads faults from the scenario's fault timeline (`Scenario.faults`) instead of a side file.
- **Calibration hooks for P7.** Micro-benchmark functions, plus a function that captures the environment.

**Architecture:**

- **Own instance.**
  - **Connection string:** `cli/internal/flashsale/own.go` parses and checks it. It resolves the host once and pins the address, so the CLI and the containers connect to the address that was checked.
  - **Schema:** the CLI creates and migrates a marked schema, `failcraft_flashsale`. Every connection sets `search_path=failcraft_flashsale` as a startup parameter. P6a's unqualified SQL (`ResetForRun`, `Gauges`, `Snapshot` and checkout's queries) therefore cannot reach any other schema.
  - **Containers:** the renderer drops the Postgres container. It points the Toxiproxy `stock_store` proxy at the user's server. A loopback server is reached through `host.docker.internal`, using `extra_hosts: host-gateway`.
- **fakepay async.**
  - fakepay's config mirrors P2b's `payment` box JSON (`capture`, `pending`, `webhooks`, `error_prob`, `unknown_outcome_prob`, `rate_limit_per_s`), plus `webhook_url`. Rendering is therefore a copy.
  - Each payment has its own PCG stream (P6a D12). New draws are appended after P6a's four, so P6a's outcomes and conformance vectors are unchanged.
  - Webhooks are sent on timers to the load balancer, which forwards them to any checkout replica.
  - A reset stops every timer from the previous run.
- **Checkout** follows P2b D15:
  - It retries a payment with the same key after a 500, a 429 or no response, as `payment_retry` allows.
  - A pending payment leaves the order `pending` and answers `pending`. Status checks then learn the final status in the background.
  - The webhook handler runs on a checkout thread, with status-guarded updates. A capture on a cancelled order gets a refund.
  - With delayed capture, checkout authorises, confirms, then captures `after_ms` later.
- **Fault timeline.** `faults.FromScenario` maps P2b's `Fault { at_ms, target, kind: { kind, … } }` onto P6a's executor. `--faults` and the API's `faults` field go away once P2c's runnable kinds land.
- **Calibration hooks.**
  - The `cli/internal/calibrate` functions return `Measurement`s.
  - `run.CaptureEnvironment` describes the machine.
  - P7 owns the profile format and the `failcraft calibrate` command.

**Tech stack:** the same as P6a, plus nothing new:

- Go 1.26, Cobra, pgx v5 (and `pgxpool` from the same module) and hdrhistogram-go.
- `testing/synctest` (stdlib) for fakepay's virtual time.
- Rust toolchain 1.99.1 with `wasm32-wasip1`.

**Spec:** [`2026-11-29-failcraft-design.md`](../../../2026-11-29-failcraft-design.md):

- §6.3 (targets);
- §7.3 (the payment gateway row);
- §7.4 and §7.7 (the fault timeline; faults target roles);
- §8.5 (the run file's environment);
- §8.7 (own local instances, faults);
- §8.8 (fakepay conformance);
- §8.9 (calibration);
- §10 (local-only DSNs, a dedicated schema, confirmations, `--purge`).

**Related plans:**

- The [P6a plan](2026-11-29-failcraft-p6a-real-mode-core.md). Its "Scope: P6a, P6b, P6c" table defines this plan's scope (row P6b). Its D1–D12 and rulings P6a-1…32 still hold.
- The [P2b plan](2026-11-30-failcraft-p2b-flashsale-stores-async.md), whose D14, D15, D21 and D23 are the reference for fakepay and checkout semantics.
- The [roadmap](2026-11-29-failcraft-roadmap.md).

## Global Constraints

Everything in P6a's Global Constraints still holds. In addition:

- **Git:** agents never stage, commit, stash, branch, reset or push. Every task ends with: "Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report."
- **Kubernetes and cloud are off-limits.** Never run `gcloud`, `kubectl`, `helm` or `kind` against the owner's contexts, and never read or write `~/.kube` or `~/.config/gcloud`. Any Kubernetes work must use an isolated kind cluster with a dedicated `KUBECONFIG` file under the repo's `tmp/`. P6b has no Kubernetes work. If a step seems to need any, stop and report BLOCKED.
- **Own instances** (§8.7, verbatim):
  - "Only localhost or private addresses are allowed by default."
  - "Failcraft creates its **own schema/database** (e.g. `failcraft_flashsale`) and never touches other data."
  - "It shows what it will create and asks to confirm."
  - "`--purge` drops it."
- **Safety** (§10): "local-only DSNs by default; a dedicated schema for own instances; confirmations before creating anything; `--purge` cleanup."
- **fakepay** (§7.3): "Stripe-style idempotency (first response stored incl. 500s); webhooks duplicated, out of order, delayed by days; authorise vs capture; Adyen pending; Razorpay late authorisation and auto-refund; UPI pending + status checks". Also §8.8: "fakepay behaviour is specified once. Conformance test vectors run against both the Rust model and the Go service." Where this plan and P2b D14/D15 disagree, P2b wins: the model is the reference.
- **Faults** (§7.7): "Faults target roles, not box instances." (§8.7): "The scenario's fault timeline drives all of these."
- **Determinism:**
  - No P6b task changes a model golden or the engine version (ruling P6a-27). Rust changes touch only the real-run path. Each one is proven with `cargo test --locked -p failcraft-registry --test golden`. If that test fails, stop and report.
  - fakepay's new draws are appended to each payment's stream, so `testdata/conformance/fakepay.json` passes unchanged.
  - The only Go golden that changes is `cli/internal/flashsale/testdata/compose-preset1.golden.json`. It changes in Task 5, for the reason documented there, and nowhere else.
- **Commands:**
  - Prefix every JS command, and every `make` target that runs pnpm (`schema`, `schema-check`, `ci`, `cli`, `e2e-real`), with `PATH=/opt/homebrew/bin:$PATH` (Node 26).
  - Go code is written test-first and tested with `-race`.
  - CLI tasks run `make go-test go-lint`, which builds the WASI engine from Rust.
  - Services-only tasks run `cd services && go test -race ./... && golangci-lint run ./...`, which never builds the CLI or the engine.
- **Secrets:**
  - The own-instance password is never printed: output shows `user@host:port/db`.
  - It is stored only in `stack.json` and `compose.json`, both mode 0600, as P6a stores its database passwords.
  - Errors never echo the DSN.
- **Exit codes:** P6a D11. Every own-instance refusal (address, version, privilege, foreign schema) exits 2.
- **Shared root files** (`CONTRIBUTING.md`, `Makefile`): re-read right before editing, make minimal targeted edits, and never rewrite the whole file.

## Review Focus

These are the inputs most likely to hurt a real user that no feature test would naturally cover. Each has a pinned test in the owning task.

1. **The user's own data next to ours.** The database may already hold `public.orders`, `public.skus` or `public.idempotency_keys`, or a `failcraft_flashsale` schema that Failcraft did not make. `up`, `run` and `down --purge` must never read, write or drop any of them, and a foreign schema must be refused. Tests in Tasks 4 and 6.
2. **A DSN that looks local but is not.** Each of these must be refused before any connection is made:
   - a hostname that resolves to a public address, or to a mix of public and private ones;
   - `169.254.169.254` (cloud metadata), `0.0.0.0`, `::ffff:8.8.8.8`, or CGNAT `100.64.0.0/10`;
   - a unix socket, or several hosts;
   - `sslmode=verify-full`;
   - a DSN that sets its own `search_path` or `options`.

   Test in Task 3.
3. **Containers that cannot reach a server the CLI can reach.** This happens on Linux when Postgres listens on 127.0.0.1 only, or when `pg_hba` rejects the Docker bridge. `up` must fail with one hint that names the fix. It keeps the state file, so `down` can clean up, and leaves the schema in place for a retry. Test in Task 6.
4. **Webhooks that arrive twice, late, out of order, or after the next run has started.** They must never confirm an order twice, confirm a cancelled order, or refund twice. A capture on a cancelled order gets exactly one refund. A reset must stop run 1's deliveries. Tests in Tasks 2 and 9.
5. **A fault timeline that real mode cannot honour.** Examples: `failover`, which is model-only until P6c; a role with no real target; `pause` of a stock store that is the user's own server. The run must be refused before any traffic or fault, and the refusal names each fault. Tests in Tasks 7 and 11.

---

## Scope

This plan covers exactly row **P6b** of P6a's "Scope: P6a, P6b, P6c" table.

| Row item | Where |
| --- | --- |
| Own-instance target: `--postgres DSN`, localhost or private addresses only, `failcraft_flashsale` schema, confirmation, `--purge` drops it | Tasks 3–7 |
| Calibration hooks for P7: micro-benchmark entry points and environment capture into a profile | Task 10. P7 maps `Measurement` and `Environment` into its profile (P7-1). |
| fakepay async: webhooks (duplicated, out of order, delayed), authorise vs capture, pending and late authorisation, status queries | Task 2 (provider), Tasks 8–9 (checkout), Task 12 (real runs) |
| Fault timeline read from `Scenario.faults` | Task 11 |
| Publishing `failcraft-services` to GHCR, pinned by digest | **Deferred to P11** (D12) |

**Note for the controller.** P2b's plan says "P6c … Until then … P6a's payment renderer ignores the new payment knobs." P6a's scope table gives fakepay async to P6b, and this plan does it. P6c keeps the expiry service, the reconciler and failover.

Left out of P6b on purpose:

| Item | Why, or where it goes |
| --- | --- |
| `--valkey DSN` | P6c |
| An override for public database hosts | YAGNI. Add `--allow-remote-postgres` with typed confirmation when someone asks. |
| Real failover faults | P6c (replicas) |
| Reservation expiry and the reconciler | P6c |
| Webhook signatures | Not needed: webhooks travel on the stack's private network |
| `--design` reading a P3b `DesignFile` | A P3b proposal; a one-function follow-up |
| Real-mode "repeat N" | Belongs with P7's predicted-vs-measured work |
| Kubernetes | P8 |

## Planner decisions

- **D1. Containers reach the user's server through Toxiproxy, with the address pinned.**
  - The `stock_store` proxy's upstream becomes `ContainerHost():port`.
  - A loopback server is reached as `host.docker.internal`, and the Toxiproxy service gets `extra_hosts: ["host.docker.internal:host-gateway"]`. This works on Docker Desktop, OrbStack and Linux.
  - A private address is used as is.
  - Checkout still goes through `fc-toxiproxy:15432`, so `latency` and `down` faults keep working.
  - On Linux, a server that listens on 127.0.0.1 only cannot be reached from containers. `up` then prints the Linux hint (Task 6).
- **D2. Schema isolation without new roles.**
  - Every Failcraft connection to an own instance sets the startup parameter `search_path=failcraft_flashsale`: no `public`, no `$user`.
  - The schema is marked with `COMMENT ON SCHEMA failcraft_flashsale IS 'failcraft:flashsale'`. An existing schema without that marker is refused.
  - `ConnectOwn` checks `current_schema()` and the marker before any write.
  - Checkout uses the user's own credentials. A new role would be a cluster-wide change, and the spec says "never touches other data".
  - The migration's grants to `failcraft_app` move into a `DO` block that runs only if that role exists. The Docker path is unchanged.
- **D3. Address policy.**
  - pgx parses the DSN with `pgconn.ParseConfig`, which also fills the password from `PGPASSWORD` or `~/.pgpass`.
  - Exactly one TCP host is allowed. An IP literal is checked directly. A name is resolved, and every address it resolves to must pass.
  - An address passes when, after `netip.Addr.Unmap()`, it is `IsLoopback()` or `IsPrivate()` (10/8, 172.16/12, 192.168/16, fc00::/7).
  - Everything else is refused: unspecified, link-local (169.254/16, fe80::/10), multicast, CGNAT and public addresses.
  - `sslmode` `verify-ca` and `verify-full` are refused, because the containers do not have the certificate files.
  - A DSN that sets `search_path` or `options` is refused.
  - Every refusal wraps `flashsale.ErrOwnRefused`, which `up` maps to exit 2.
- **D4. Own instances ignore the postgres box's `max_connections` and `cpu_cores`.**
  - `up` prints both, next to the server's real `max_connections` and current connection count.
  - It warns, and does not refuse, when Σ(`pool_size` × `replicas`) + 2 exceeds the free slots.
  - The design's `isolation` and `strategy` still apply, because checkout sets them per transaction.
- **D5. `db_connections` counts sessions by `application_name = 'failcraft-checkout'`, on both targets.**
  - On a shared server, counting by `usename` would include the user's own sessions and the CLI's.
  - So checkout's DSN gains `application_name=failcraft-checkout`. This is the Task 5 golden change.
- **D6. Own-instance state.**
  - `stack.State.OwnPostgres` holds the DSN as given. It is stored 0600, and every command parses and checks it again.
  - While a stack is up on one target, `up` refuses another target, or a different own instance, until `down`.
  - `down` keeps the schema.
  - `down --purge` drops the marked schema. If the server cannot be reached, it keeps the state file and prints the SQL to run by hand.
- **D7. Faults come from `scenario.faults`.**
  - The shape is P2b D21's `{at_ms, target: Role, kind: {kind, …params}}`.
  - Real mode runs the kinds `latency`, `down`, `pause`, `kill` and `restart` (P6a's set), once P2c defines them as kinds (C1).
  - `failover` and every other kind are refused as "simulation only".
  - With an own stock store, `pause`, `kill` and `restart` on `stock_store` are refused: Failcraft never stops the user's server.
  - Task 11 removes `run --faults`, `faults.Load` and the API body's `faults` field. The API's strict decoder then answers a body that carries `faults` with 400 "unknown field".
- **D8. fakepay follows P2b D14/D15 on the provider side.**
  - **Replies:**
    - `500 failed`: stored and replayed.
    - `402 declined`.
    - `429 rate_limited`: from a `rate_limit_per_s` token bucket. Never stored.
    - `202 pending`: `pending.kind = on` and `u_pending < prob`.
    - `200 captured`, or `200 authorized` when the request asks for `capture_method: "manual"`.
    - No response: the unknown outcome (P6a).
  - **Later state changes:**
    - A pending payment settles after a `settle` sample. It is declined if `u_settle_fail < settle_fail_prob`, and captured otherwise.
    - With webhooks on, a declined payment becomes captured after a `late_auth_delay` sample, if `u_late < late_auth_prob` (late authorisation).
    - An authorisation that is never captured becomes `voided` after `capture.auto_void_ms`. It sends no event, because no money moved.
    - A captured payment can be refunded.
  - **Webhooks:** each status change to captured, declined or refunded sends `payment.<status>` after a `delay` sample. With probability `duplicate_prob`, a second copy is sent with its own delay, so arrivals can come out of order. Each copy is delivered once (5 s timeout), as in the model.
  - **Draw order, per payment:**
    1. P6a's four: latency, `u1` (error), `u2` (decline), `u3` (unknown).
    2. Appended: `u_pending` (always drawn).
    3. If pending: `settle`, then `u_settle_fail`.
    4. On a decline with webhooks on: `u_late`, then `late_auth_delay`.
    5. One latency per capture or refund call.
    6. Per event: `delay`, `u_dup`, and a second `delay` if the event is duplicated.

    Draws happen under the server mutex, in the order the payment's state changes and calls happen.
  - **Time:** the service uses the wall clock. Tests use `testing/synctest` with an in-process webhook transport, so no clock interface is needed.
  - **Reset:** `POST /admin/reset` bumps a generation counter and stops every timer. A timer or delivery from an older generation does nothing and records nothing.
- **D9. Checkout follows P2b D15 on the caller side.**
  - **Payment retries:**
    - `payment_retry` (default: one attempt) retries with the same key after a 500, a 429 or no response.
    - When the retries run out, checkout restores the order. After an unknown outcome, the replay returns the stored capture, and checkout confirms.
  - **Pending:**
    - The order stays `pending`, and the buyer gets `pending` (HTTP 202).
    - Status checks call `GET /v1/payments/{id}` at `first_after_ms`, then every `interval_ms`, at most `max_checks` times, in the background, without holding a thread.
    - Captured → confirm. Declined → restore. Never learned → the order stays pending (P6c's expiry or reconciler handles it).
  - **Webhook handler:**
    - It takes a checkout thread (P2b: "a system attempt on the caller's thread and DB connection"), skips idempotency, and makes one attempt.
    - `captured` on a pending order → confirm.
    - `captured` on a cancelled order → refund. A `400 payment_unexpected_state` reply means it was already refunded.
    - `declined` on a pending order → restore.
    - Duplicates are no-ops, because the updates are guarded by order status.
  - **Delayed capture:** authorise (`capture_method: "manual"`), confirm, then call `POST /v1/payments/{id}/capture` `after_ms` later, in the background.
  - **`GET /admin/background`** returns `{"outstanding": n}`: status checks plus delayed captures not yet finished.
- **D10. Settling a run with async payments.**
  - `run` waits until fakepay reports `inflight == 0 && scheduled == 0` and every checkout reports `outstanding == 0`, for at most P6a's 30 s.
  - `scheduled` counts settles, late authorisations and webhook copies. It does not count auto-voids, which change no check.
  - If only scheduled or outstanding work remains (slow settles, long delays: the spec's "delayed by days"), the run proceeds and records the count in `ledger_summary.unsettled_payments`.
  - A request still in flight after 30 s fails the run, as in P6a.
- **D11. Calibration hooks are functions, not a command.**
  - Each benchmark takes the run lock (advisory lock `727274`), so it never overlaps a run.
  - It uses the reserved SKU `__calibrate__` and deletes it at the end. This SKU cannot collide with a scenario's, because SKU ids match `^[a-z]…`.
  - `FakepayOverhead` saves `GET /admin/config` first and restores it at the end.
- **D12. GHCR publishing is deferred to P11.** It needs the owner's registry credentials and a release tag, and P11 owns the release pipeline (GoReleaser, cosign). Until then, P6a D7 holds: `failcraft-services:dev` is built locally.

## Assumed contracts

"Landed" rows were checked against the code on 2026-11-30. "Planned" rows come from the P2b plan written the same day (not yet executed). "Assumed" rows have no plan yet.

| # | Assumption | Status | If different | Used by |
| --- | --- | --- | --- | --- |
| L1 | P6a names: `flashsale.{Migrate, ResetForRun, Gauges, Snapshot, ClockOffset, Services, RenderOptions, ProxyName, ToxiproxyService}`, `stack.{State, Service, RenderCompose, Endpoints}`, `faults.{Fault, Validate, TargetsFor, Executor}`, `realrun.{Execute, Options, Deps, ErrBusy}`, `server.RunFunc`, `fakepay.{Config, New}`, `checkout.{CheckoutBox, PaymentLink, Store.Confirm, Store.Cancel}`, the Rust `PaymentStatus {Captured, Declined, Failed}`, and the real-run `Outcome`, which is append-only | **Landed** (P6a Tasks 1–14) | — | all |
| L2 | P6a Tasks 15–17 are complete before P6b starts. Task 16 may have edited `up.go`, `render.go` and `services/internal/svc`. Task 17 set the measured `MemEstimateMiB`, `make ci` and `ci.yml` | **Not landed** when this plan was written | Re-read those files when each task starts. This plan's edits are additive. | 5, 6, 12, 13 |
| B1 | P2b `PaymentConfig` gains, all defaulted: `error_prob`, `unknown_outcome_prob`, `rate_limit_per_s: u32`, `capture: Immediate {} \| Delayed { after_ms, auto_void_ms }`, `pending: Off {} \| On { prob, settle: Dist, settle_fail_prob, status_check: { first_after_ms, interval_ms, max_checks } }`, `webhooks: Off {} \| On { delay: Dist, duplicate_prob, late_auth_prob, late_auth_delay: Dist }`. All are tagged `kind`, snake_case | **Planned** (P2b Task 1) | Step 0 of Task 12: copy P2b's landed JSON. fakepay's decoder (Task 2) mirrors it, so a rename changes Task 2's struct tags only. | 2, 8, 9, 12 |
| B2 | P2b `CheckoutConfig` gains `payment_retry: RetryPolicy` (default `{max_attempts 1, backoff none}`), `gc_pause` and `stock_check` | **Planned** (P2b Task 1, D22) | Same as B1 | 8, 12 |
| B3 | P2b D15 caller semantics, as summarised in D9 | **Planned** (P2b D15, Task 16) | Step 0 of Task 8: follow P2b (the model is the reference). Stop and report if this changes Task 8's or Task 9's interfaces. | 8, 9 |
| B4 | Buyer outcome `pending`, as `requests_total{box=<buyers>,outcome="pending"}`. Payment outcomes `error \| rate_limited \| unknown \| pending \| refunded \| replay`, plus `webhooks_total{box=<pay>}` (P2b D23) | **Planned** | Use P2b's labels | 1, 2, 12 |
| B5 | `Scenario.faults: Vec<Fault>` with `Fault { at_ms: u32, target: Role, kind: FaultKind }`. `FaultKind` is tagged `kind`; in P2b it is only `failover {}`. Omitted when empty, so goldens are unchanged | **Planned** (P2b D21) | Step 0 of Task 11: map the landed shape in `FromScenario` only | 11 |
| B6 | P2b's Rust `fakepay.rs` passes `testdata/conformance/fakepay.json` (sync) with a Go-compatible PCG. P2b writes no async vectors. | **Planned** (P2b Task 15) | Proposal PB1: P2b (or P6c) adopts `fakepay-async.json` with D8's draw order. A disagreement means stop and report; neither side edits the other's runner. | 2 |
| C1 | P2c adds the `FaultKind` variants `latency { latency_ms, jitter_ms, duration_ms }`, `down { duration_ms }`, `pause { duration_ms }`, `kill { duration_ms }` (0 = start again at cleanup) and `restart {}`, with the P2a role names | **Assumed** (no P2c plan yet; proposal PC1) | Step 0 of Task 11: map P2c's names onto `faults.Fault`. If P2c defines no kind that real mode can run, Task 11 waits and `--faults` stays. | 11 |
| P7-1 | P7 owns `CalibrationProfile` in `schema/`, `failcraft calibrate` and predicted-vs-measured, and calls `calibrate.*` and `run.CaptureEnvironment` | **Assumed** (the P7 plan is being written in parallel) | Task 10's functions are the whole contract. P7 adapts names. | 10 |

Cross-lane proposals (for the controller to send on):

- **PB1 → P2b or P6c:** the model's fakepay runs `testdata/conformance/fakepay-async.json` with D8's draw order.
- **PB2 → P2b:** P2b's own `real.rs` edit (`refunds: 0`) is enough, because Task 1 counts only `Captured` payments as captures. That is equivalent to P2b D15's rule when captures include refunded payments (see Task 1).
- **PC1 → P2c:** C1's runnable fault kinds and parameters.

## Parallel groups

There is one shared working tree. "Parallel" means: disjoint files, no interface dependency, and neither task's commands compile or read anything the other is editing.

| Wave | Tasks | Starts when |
| --- | --- | --- |
| 0 | — | **P6a is complete** (Tasks 15–17 approved). Task 16 edits `up.go`, `render.go` and `services/internal/svc`. Task 17 runs every suite. |
| 1 | **1** (Rust) ∥ **2** (services) | After wave 0. Task 1 must not overlap any other lane's task that edits `schema/` or `sims/flashsale/model/`, or that runs `make schema` (P2b, especially Task 16, which edits `real.rs`; P2c; P3b Task 1). |
| 2 | CLI lane **3 → 4 → 5 → 6 → 7 → 10** ∥ services lane **8 → 9** | Task 1 is done, because the CLI lane's `make go-test` builds the WASI engine from Rust. Task 8 also needs Task 2. |
| 3 | **11** and **12**, in the CLI lane, one after the other, in the order their dependencies land | Task 11: Task 7 is done, P2b's `Scenario.faults` has landed (B5), and P2c's kinds have landed (C1). Task 12: Tasks 9 and 10 are done and P2b Task 1 has landed (B1, B2). Both edit `run.go`. |
| 4 | **13** alone | Every other task is done. |

Not parallel, although the files are disjoint:

- **Task 1 beside any CLI-lane task.** `make go-test` builds the WASI engine from the Rust that Task 1 is editing.
- **Any two tasks in the same Go module.** `go test ./...` and `golangci-lint` cover whole modules, and every task has a RED phase.
- **A services task's `make services-image` beside a CLI integration step.** The image would change in the middle of the test. Tasks 8 and 9 build the image only after their own suites are GREEN, and never while a CLI integration test runs.
- **Anything beside Task 13.**

**Start now (once wave 0 is done):** Tasks 1 and 2. Tasks 3–10 need only P6a, plus P2b's plan text for Tasks 8–9. Tasks 11 and 12 wait for landed P2b and P2c code.

## File map

```
schema/src/flashsale/real.rs  schema/src/run_file.rs                 # Task 1 (+ generated run-file.schema.json, packages/schema-ts generated.ts)
sims/flashsale/model/src/real.rs  sims/flashsale/model/tests/real.rs   # Task 1
services/internal/fakepay/  fakepay.go store.go webhook.go fakepay_test.go async_test.go   # Task 2
testdata/conformance/fakepay-async.json                               # Task 2 (new)
cli/internal/flashsale/own.go own_test.go own_integration_test.go     # Tasks 3–4 (new)
cli/internal/flashsale/migrations/001_init.sql                        # Task 4 (conditional grants)
cli/internal/testpg/testpg.go                                         # Task 4 (new: Docker-run Postgres for CLI integration tests)
cli/internal/stack/ service.go compose.go compose_test.go state.go state_test.go   # Tasks 5–6
cli/internal/flashsale/ render.go render_test.go design.go design_test.go db.go testdata/compose-preset1.golden.json   # Tasks 5, 12
cli/cmd/failcraft/ up.go down.go run.go ui.go lifecycle_test.go own_integration_test.go run_integration_test.go   # Tasks 6, 7, 11, 12
cli/internal/faults/faults.go faults_test.go                          # Tasks 7, 11
cli/internal/engine/types.go                                          # Tasks 7, 12 (Go mirrors)
cli/internal/run/ run.go env.go env_test.go collector.go metrics.go metrics_test.go   # Tasks 10, 11, 12
cli/internal/server/server.go server_test.go                          # Task 11
cli/internal/loadgen/classify.go loadgen_test.go                      # Task 12
cli/internal/calibrate/ calibrate.go calibrate_test.go calibrate_integration_test.go   # Task 10 (new)
services/internal/checkout/ config.go payment.go server.go background.go webhook.go config_test.go server_integration_test.go   # Tasks 8–9
testdata/real/{fakepay-config.json,checkout-config.json}              # Task 12
CONTRIBUTING.md                                                       # Task 13
```

Integration tests are tagged `//go:build integration` and need Docker (OrbStack works). Every `_test.go` file sits next to the code it tests.

---

### Task 1: Real-run wire additions (Rust)

**Wave 1**, beside Task 2. This task touches only the real-run path. Model goldens stay unchanged.

**Files:**
- Modify: `schema/src/flashsale/real.rs`, `schema/src/run_file.rs`, `sims/flashsale/model/src/real.rs`, `sims/flashsale/model/tests/real.rs`
- Generated by `make schema`: `schema/generated/run-file.schema.json`, `packages/schema-ts/src/generated.ts`

**Interfaces:**
- Produces the types below. The Go mirrors are added by the Go tasks that use them (Tasks 7 and 12).

```rust
// schema/src/flashsale/real.rs. Both enums are append-only (declaration order is hashed). Names follow P2b's PayStatus.
pub enum PaymentStatus { Captured, Declined, Failed, Pending, Authorized, Voided, Refunded }
pub enum Outcome { Ok, SoldOut, LimitExceeded, PaymentFailed, Error, Timeout, Pending }   // "pending" (B4)
// schema/src/run_file.rs
pub struct Environment { /* P6a fields */ #[serde(default, skip_serializing_if = "Option::is_none")] pub own_postgres: Option<String> } // e.g. "17.2"
pub struct LedgerSummary { /* P6a fields */ #[serde(default)] pub unsettled_payments: u64 }
```

`real_summary` follows these rules:

- **Captures:** only `PaymentStatus::Captured` counts as a capture (`captures`, `first_capture` and orphan captures).
  - This equals P2b D15's mismatch rule, where captures = captured + refunded and refunds = refunded. Cancelled with c + r > r ⇔ c > 0; confirmed with c + r − r = 0 ⇔ c = 0; c + r − r > 1 ⇔ c > 1.
  - So the real path needs no `refunds` field. When P2b adds `OrderFacts.refunds`, its own `refunds: 0` in `real.rs` stays correct.
- **`Outcome::Pending`** is not a sold-out rejection, so it never feeds the undersold estimate.
- Every exhaustive `match` gains an arm for the new variants.
- **Step 0:** if P2b already appended any of these variants, keep P2b's and add only the missing ones.

- [ ] **Step 1: Write the failing tests.** Append them to `sims/flashsale/model/tests/real.rs`, which has the `fixture()` and `judge()` helpers:

```rust
#[test] fn real_summary_counts_only_captured_payments()
// fixture: order 1 confirmed; its payments are [refunded, authorized, pending, voided], none captured
// → payment_order_match fail, value 1 (a confirmed order without a live capture).
// Same fixture with order 1 cancelled → pass (a refunded capture on a cancelled order is settled).
// Order 1 confirmed with [captured, refunded] → pass (not a double capture).
#[test] fn pending_is_not_a_sold_out_rejection()
// ledger: 3 pending and 0 sold_out outcomes; 2 units unsold → undersold value 0, estimate true, status pass
#[test] fn run_file_new_fields_round_trip()   // in run_file.rs's #[cfg(test)] module
// a P6a-shaped Environment/LedgerSummary JSON (no own_postgres, no unsettled_payments) decodes, with None and 0;
// the re-serialised Environment has no "own_postgres" key; LedgerSummary serialises "unsettled_payments":0
```

- [ ] **Step 2:** Run `cargo test --locked -p failcraft-sim-flashsale --test real`. Expected: FAIL (`unknown variant refunded`, `no variant Pending`).
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run these checks:

  | Command | Expected |
  | --- | --- |
  | `cargo test --locked -p failcraft-sim-flashsale --test real && cargo test --locked -p failcraft-schema` | PASS |
  | `cargo test --locked -p failcraft-registry --test golden` | PASS, no golden changed. If it fails, stop and report. |
  | `cargo fmt -p failcraft-schema -p failcraft-sim-flashsale && cargo clippy --locked --workspace --all-targets -- -D warnings` | exit 0 |
  | `PATH=/opt/homebrew/bin:$PATH make schema && PATH=/opt/homebrew/bin:$PATH make schema-check && PATH=/opt/homebrew/bin:$PATH pnpm typecheck` | exit 0. `generated.ts` gains `own_postgres?: string` and `unsettled_payments?: number`. |
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 2: fakepay async provider

**Wave 1**, beside Task 1. Services module only.

**Files:**
- Modify: `services/internal/fakepay/fakepay.go`, `services/internal/fakepay/store.go`, `services/internal/fakepay/fakepay_test.go` (only if a shared helper moves)
- Create: `services/internal/fakepay/webhook.go`, `services/internal/fakepay/async_test.go`, `testdata/conformance/fakepay-async.json`

**Interfaces:**
- Consumes: P6a's `Config`, `Server`, `store`, `entry`, the PCG draw (D12) and `svc.*`. The P2b JSON shapes come from B1.
- Produces:

```go
type Config struct { // P6a fields (box_id, latency, fail_prob, error_prob, unknown_outcome_prob), plus, all optional (zero = P6a behaviour):
    RateLimitPerS uint32   `json:"rate_limit_per_s"`
    Capture       Capture  `json:"capture"`             // {"kind":"immediate"} | {"kind":"delayed","after_ms","auto_void_ms"}; fakepay uses auto_void_ms
    Pending       Pending  `json:"pending"`             // {"kind":"off"} | {"kind":"on","prob","settle","settle_fail_prob","status_check":{…}}; status_check is checkout's, accepted and ignored
    Webhooks      Webhooks `json:"webhooks"`            // {"kind":"off"} | {"kind":"on","delay","duplicate_prob","late_auth_prob","late_auth_delay"}
    WebhookURL    string   `json:"webhook_url,omitempty"` // required exactly when webhooks.kind = "on"; http(s)
}
// Capture, Pending and Webhooks: one struct each, with Kind plus the union's fields; the zero value means off/immediate.
```

The HTTP API (error bodies use P6a's `{"error":{"type","code"}}` shape):

| Request | Result |
| --- | --- |
| `POST /v1/payments` `{order, buyer, amount, capture_method?: "automatic"\|"manual"}` | 200 `{id, status: "captured"\|"authorized", order, amount}`, 202 `{…, status: "pending"}`, 402 `card_declined`, 429 `rate_limited` (never stored), 500 `api_error` (stored), or a dropped connection (P6a). The idempotency fingerprint now includes `capture_method`; `""` means automatic. |
| `POST /v1/payments/{id}/capture` (optional `Idempotency-Key`, stored and replayed) | `authorized` → 200 `captured`. Any other state → 400 `payment_unexpected_state`. |
| `POST /v1/payments/{id}/refund` (optional `Idempotency-Key`) | `captured` → 200 `refunded`. Any other state → 400 `payment_unexpected_state`. |
| `GET /v1/payments/{id}` | 200 with the payment object (the status check), or 404 `resource_missing` |
| `GET /admin/config` | 200 with the current `Config` without `box_id`. This is exactly the body `POST /admin/config` accepts; `POST` now also takes `rate_limit_per_s`, `capture`, `pending` and `webhooks`. |
| `GET /admin/snapshot` | P6a's shape, plus `"scheduled"` (settles, late authorisations and webhook copies outstanding; not auto-voids) and `"webhooks": [{event, type, payment, copies, delivered}]`. `payments` lists every non-in-flight payment with its current status: captured, declined, failed, pending, authorized, voided or refunded. |

Metrics (B4):

- `requests_total{box,outcome}` gains `rate_limited`, `unknown`, `pending` and `refunded`.
- New counter `webhooks_total{box}`, counting copies sent.

Semantics and draw order: D8. The event body is `{"id":"evt_<n>","type":"payment.captured"|"payment.declined"|"payment.refunded","payment":{id, order, buyer, amount, status}}`.

The async conformance file, `testdata/conformance/fakepay-async.json`:

```
{"version":1,"cases":[{"name","seed","config":{…, "webhook_url":"http://receiver/hooks"},"steps":[…]}]}
```

| Step op | Fields |
| --- | --- |
| `pay` | `key, order, buyer, amount, capture_method?, expect{status, payment_status?, code?}` |
| `capture` / `refund` | `payment, key?, expect{status, payment_status?, code?, same_body_as?}` |
| `get` | `payment, expect{status, payment_status?}` |
| `wait` | `ms` (virtual time) |
| `receiver` | `fail_next: n` (the receiver answers 500 to the next n deliveries) |
| `webhooks` | `expect:[{type, payment}]`: the deliveries answered 2xx, in arrival order, one entry per copy |
| `reset` | `seed` |
| `snapshot` | `expect{payments:[{key,status}], inflight, scheduled}` |

- [ ] **Step 1: Write the vectors and the failing tests.**

  Unless a case says otherwise, each case uses `latency {"kind":"constant","ns":0}` and `webhooks {"kind":"on","delay":{"kind":"constant","ns":0},"duplicate_prob":0,"late_auth_prob":0,"late_auth_delay":{"kind":"constant","ns":0}}`.

  1. **`pending-settles-captured`:** `pending` on with prob 1, `settle` constant 200 ms.
     - `pay` → 202 pending. `get` → pending.
     - `wait` 250, then `get` → captured.
     - webhooks `[payment.captured pay_1]`.
  2. **`pending-settles-declined`:** as case 1, with `settle_fail_prob` 1.
     - The payment ends declined.
     - webhooks `[payment.declined pay_1]`.
  3. **`manual-capture-and-replay`:**
     - `pay` (manual) → 200 authorized.
     - `capture` with key `cap-1` → 200 captured.
     - `capture` again with key `cap-1` → 200, `same_body_as` the first capture.
     - `capture` with no key → 400 `payment_unexpected_state`.
     - webhooks `[payment.captured]`.
  4. **`auto-void`:** `capture` delayed with `auto_void_ms` 100; `pay` (manual) → authorized.
     - `wait` 150, then `get` → voided.
     - webhooks `[]`; snapshot `scheduled` 0.
  5. **`late-authorisation`:** `fail_prob` 1, `late_auth_prob` 1, `late_auth_delay` constant 50 ms.
     - `pay` → 402.
     - `wait` 100, then `get` → captured.
     - webhooks `[payment.declined, payment.captured]`.
  6. **`late-authorisation-out-of-order`:** as case 5, but webhook `delay` is uniform 0–200 ms and `late_auth_delay` is constant 1 ms.
     - webhooks `[payment.captured, payment.declined]`.
     - Authoring: use the first seed from `0000000000000001` upward whose draws give this order, and record it in the case. The vector then pins the draw order.
  7. **`refund-once`:** automatic payment.
     - `refund` → 200 refunded. `refund` again → 400.
     - webhooks `[payment.captured, payment.refunded]`.
  8. **`duplicated-webhooks`:** `duplicate_prob` 1, delay constant 10 ms.
     - `wait` 50, then webhooks `[payment.captured pay_1, payment.captured pay_1]`.
     - The snapshot event has `copies` 2.
  9. **`failed-delivery-is-not-retried`:** receiver `fail_next` 1.
     - `wait` 50, then webhooks `[]`.
     - The snapshot event has `delivered` false; `scheduled` 0.
  10. **`rate-limited-is-not-stored`:** `rate_limit_per_s` 1.
      - Two pays with keys k1 and k2 at the same instant → 200, then 429 `rate_limited`.
      - `wait` 1000, then `pay` k2 → 200 captured. The 429 was not stored.
  11. **`reset-cancels-scheduled`:** `pending` on with prob 1, `settle` 1000 ms.
      - `pay`, then `reset`, then `wait` 1500.
      - webhooks `[]`; snapshot payments `[]`, `scheduled` 0.
  12. **`status-check-unknown-id`:** `get pay_9` → 404 `resource_missing`.

  The Go tests:

```go
// async_test.go. Each case runs inside synctest.Test. Handlers are called with httptest.NewRecorder (no network);
// the receiver is an in-process http.RoundTripper set on the server's unexported webhook client;
// `wait` is time.Sleep followed by synctest.Wait.
func TestAsyncConformanceVectors(t *testing.T)    // every case of fakepay-async.json; strict decoding of the file
func TestP6aVectorsUnchanged(t *testing.T)        // testdata/conformance/fakepay.json through P6a's runner, unchanged (draws appended, D8)
func TestConfigValidatesAsync(t *testing.T)       // pending on without settle → error; webhooks on without webhook_url → error; webhook_url "ftp://x" → error;
    // a P2b-shaped payment box JSON (B1 example: capture delayed, pending on, webhooks on) decodes strictly; testdata/real/fakepay-config.json still decodes strictly
func TestAdminConfigGetRoundTrips(t *testing.T)   // GET /admin/config → POST that body → GET returns the same body
func TestSnapshotListsAsyncStatuses(t *testing.T) // one pending and one authorized payment → both listed with those statuses; inflight 0; scheduled 1 (the settle only, not the auto-void)
```

  Then run `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write testdata/conformance/fakepay-async.json`.
- [ ] **Step 2:** Run `cd services && go test -race ./internal/fakepay/`. Expected: FAIL (unknown field `pending`; unknown op).
- [ ] **Step 3:** Implement:
  - the state machine;
  - the endpoints;
  - the token bucket;
  - the dispatcher in `webhook.go`: one timer per scheduled item, a generation counter, and stop-all on reset;
  - the snapshot fields.

  Keep P6a's handler order and draw order.
- [ ] **Step 4:** Run `cd services && go test -race ./... && golangci-lint run ./...`. Expected: PASS, exit 0.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 3: Own-instance DSN policy

**Wave 2.** The first task of the CLI lane.

**Files:**
- Create: `cli/internal/flashsale/own.go`, `cli/internal/flashsale/own_test.go`

**Interfaces:**
- Produces:

```go
const OwnSchema = "failcraft_flashsale"                 // "failcraft_" + SimID
var ErrOwnRefused = errors.New("refused")               // every policy refusal wraps it; up maps it to exit 2
type Lookup func(ctx context.Context, host string) ([]netip.Addr, error)
func SystemLookup(ctx context.Context, host string) ([]netip.Addr, error) // net.DefaultResolver.LookupNetIP(ctx, "ip", host)
type OwnPostgres struct {
    DSN                               string     // as given; saved in state
    Host                              string     // as typed, for display
    Addr                              netip.Addr // the checked address; the CLI and the containers both connect here
    Port                              uint16
    User, Password, Database, SSLMode string     // Password may come from PGPASSWORD or ~/.pgpass (pgx)
    Loopback                          bool
}
func ParseOwnPostgres(ctx context.Context, dsn string, lookup Lookup) (OwnPostgres, error)
func (o OwnPostgres) ContainerHost() string  // "host.docker.internal" when Loopback, else Addr.String()
func (o OwnPostgres) Display() string        // "user@host:port/db": never the password
func (o OwnPostgres) ConnConfig(app string) (*pgx.ConnConfig, error)
    // ParseConfig(DSN); Host = Addr; RuntimeParams search_path = OwnSchema and application_name = app
```

The refusal messages. Use them exactly. Each wraps `ErrOwnRefused`, and none contains the password:

| Case | Message |
| --- | --- |
| parse error | `--postgres: cannot parse the connection string: <pgconn error, password redacted>` |
| unix socket | `--postgres: unix sockets cannot be reached from containers; use host=localhost` |
| several hosts | `--postgres: give exactly one host` |
| non-local | `--postgres: host <host> resolves to <addr>, which is not a loopback or private address (only local databases are allowed)` |
| bad sslmode | `--postgres: sslmode <m> needs certificate files the containers do not have; use disable, allow, prefer or require` |
| own search_path/options | `--postgres: remove <param> from the connection string; Failcraft sets the search_path itself` |

- [ ] **Step 1: Write the failing tests.** `own_test.go` uses a fake `Lookup` map, with no network:

```go
func TestParseOwnAcceptsLocal(t *testing.T)
// "postgres://u:pw@127.0.0.1:5432/dev" → Loopback, ContainerHost "host.docker.internal", Database "dev";
// "postgres://u@localhost/dev" (lookup localhost → 127.0.0.1, ::1) → Loopback, Port 5432;
// "host=10.1.2.3 user=u dbname=d" → ContainerHost "10.1.2.3"; "postgres://u@[fd00::5]/d" → private;
// "postgres://u@db.lan/d" with lookup db.lan → 192.168.1.9 → Addr 192.168.1.9, Host "db.lan"
func TestParseOwnRefusesNonLocal(t *testing.T)
// table; each → errors.Is(err, ErrOwnRefused) and the message above:
// 8.8.8.8; 169.254.169.254; 0.0.0.0; ::ffff:8.8.8.8; 100.64.0.1; 224.0.0.1; fe80::1%lo0;
// a name resolving to [192.168.1.9, 8.8.8.8] (mixed); "host=/var/run/postgresql"; "host=a,b"; sslmode=verify-full;
// "?search_path=x"; "?options=-c%20search_path%3Dx"
func TestParseOwnNeverEchoesPassword(t *testing.T) // for every refused DSN with password "s3cretpw": err.Error() and Display() never contain "s3cretpw"
func TestConnConfigPinsAndScopes(t *testing.T)     // ConnConfig("failcraft-cli") for "localhost": Host "127.0.0.1", RuntimeParams search_path "failcraft_flashsale", application_name "failcraft-cli"
```

- [ ] **Step 2:** Run `cd cli && go test ./internal/flashsale/ -run 'Own|ConnConfig'`. Expected: FAIL (`undefined: ParseOwnPostgres`).
- [ ] **Step 3:** Implement with `pgconn.ParseConfig` and `netip` (D3). Reject a config with `Fallbacks` (several hosts) and any host that starts with `/`.
- [ ] **Step 4:** Run `make go-test go-lint`. Expected: PASS, exit 0.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 4: Own schema: inspect, migrate, connect, purge

**Wave 2**, after Task 3.

**Files:**
- Modify: `cli/internal/flashsale/own.go`, `cli/internal/flashsale/migrations/001_init.sql`
- Create: `cli/internal/testpg/testpg.go`, `cli/internal/flashsale/own_integration_test.go`

**Interfaces:**
- Consumes: Task 3 and P6a's embedded `initSQL`.
- Produces:

```go
type SchemaState string
const (SchemaAbsent SchemaState = "absent"; SchemaOurs SchemaState = "ours"; SchemaForeign SchemaState = "foreign")
type OwnFacts struct {
    User, Database, ServerVersion          string // ServerVersion = current_setting('server_version')
    VersionNum, MaxConnections, Connections int
    CanCreate                              bool   // has_database_privilege(current_database(), 'CREATE')
    Schema                                 SchemaState // marker: obj_description(oid,'pg_namespace') = 'failcraft:flashsale'
}
func InspectOwn(ctx context.Context, o OwnPostgres) (OwnFacts, error)
func (f OwnFacts) Refusal() error // nil, or wraps ErrOwnRefused:
//   VersionNum < 140000 → "PostgreSQL <v> is too old: real mode needs 14 or newer"
//   SchemaForeign → "schema failcraft_flashsale already exists in <db> and was not created by Failcraft; drop or rename it, or use another database"
//   SchemaAbsent && !CanCreate → "role <u> cannot create schemas in database <db>: run GRANT CREATE ON DATABASE <db> TO <u>"
func MigrateOwn(ctx context.Context, o OwnPostgres) error   // one simple-protocol Exec: CREATE SCHEMA IF NOT EXISTS; COMMENT ON SCHEMA … 'failcraft:flashsale'; initSQL
func ConnectOwn(ctx context.Context, o OwnPostgres) (*pgx.Conn, error) // application_name "failcraft-cli"; refuses unless current_schema() = OwnSchema and the marker is present:
//   "schema failcraft_flashsale is missing in <db>: run `failcraft up flashsale --postgres …` again"
func PurgeOwn(ctx context.Context, o OwnPostgres) error     // DROP SCHEMA failcraft_flashsale CASCADE only when SchemaOurs; absent → nil; foreign → the refusal
// cli/internal/testpg
func Start(t *testing.T) (superDSN string) // `docker run -d` of the pinned postgres image (images.json) with a random password,
//   published on 127.0.0.1::5432 (macOS/Windows) or on <docker bridge gateway>::5432 (Linux, so containers can reach it, D1);
//   waits until ready; `docker rm -f` at cleanup; t.Skip when Docker is unavailable
```

- **Migration change:** the two `GRANT … TO failcraft_app` lines become one block: `DO $$ BEGIN IF EXISTS (SELECT FROM pg_roles WHERE rolname = 'failcraft_app') THEN … END IF; END $$;` (D2).
  - Nothing else in the file changes.
  - P6a's `Migrate` and `services/internal/testpg` keep working unchanged.

- [ ] **Step 1: Write the failing tests** in `own_integration_test.go`.

  Each test sets up, in a fresh database `dev`:
  - a non-superuser role `owner_t` with `CREATE` on `dev`;
  - the user's own tables, each holding 3 rows: `public.orders(id int)`, `public.skus(id text)` and `public.idempotency_keys(k text)`.

```go
func TestMigrateOwnCreatesMarkedSchemaOnly(t *testing.T) // InspectOwn: absent → MigrateOwn → ours; skus, orders, idempotency_keys exist in failcraft_flashsale;
    // the role list is unchanged (no failcraft_app); public.* still holds exactly 3 rows each; a second MigrateOwn → nil (idempotent)
func TestForeignSchemaIsRefused(t *testing.T)     // CREATE SCHEMA failcraft_flashsale (no comment) → Schema foreign, Refusal() wraps ErrOwnRefused; PurgeOwn refuses and the schema remains
func TestNoCreatePrivilegeIsRefused(t *testing.T) // REVOKE CREATE → the Refusal() message names the GRANT to run
func TestConnectOwnGuards(t *testing.T)           // before MigrateOwn → error "schema failcraft_flashsale is missing"; after it → current_schema() = failcraft_flashsale
func TestResetAndSnapshotStayInOurSchema(t *testing.T) // ConnectOwn + ResetForRun(alibaba-2012-mini) + Snapshot → the scenario's SKUs; public.* unchanged (3 rows each)
func TestPurgeOwnDropsOnlyOurs(t *testing.T)      // PurgeOwn → schema gone; public.* unchanged; a second PurgeOwn → nil
```

- [ ] **Step 2:** Run `cd cli && go test -race -tags integration ./internal/flashsale/ -run 'Own|Foreign|Privilege|Schema|Purge'`. Expected: FAIL (`undefined: InspectOwn`).
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run these, in order:
  1. `make go-test go-lint`. Expected: PASS.
  2. The Step 2 command. Expected: PASS.
  3. `cd services && go test -race -tags integration ./internal/checkout/ -run TestSellsAndConfirms`. Expected: PASS. This proves the conditional grants still serve the Docker path.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 5: Render an own-instance stack

**Wave 2**, after Task 4.

**Files:**
- Modify: `cli/internal/stack/service.go`, `cli/internal/stack/compose.go`, `cli/internal/stack/compose_test.go`, `cli/internal/flashsale/render.go`, `cli/internal/flashsale/render_test.go`, `cli/internal/flashsale/db.go`, `cli/internal/flashsale/testdata/compose-preset1.golden.json`

**Interfaces:**
- Consumes: `OwnPostgres` (Task 3).
- Produces:

```go
// stack.Service gains
ExtraHosts []string // rendered as Compose "extra_hosts", e.g. "host.docker.internal:host-gateway"
// flashsale.RenderOptions gains
Own *OwnPostgres    // nil = the Docker postgres container (P6a)
const CheckoutApp = "failcraft-checkout" // application_name of every checkout connection, on both targets (D5)
```

- **With `Own` set:**
  - No postgres service is rendered.
  - The proxy `stock_store-<pg>` gets the upstream `ContainerHost():Port`.
  - Toxiproxy gets `ExtraHosts ["host.docker.internal:host-gateway"]` when `Own.Loopback`.
  - Checkout's `depends_on` drops the store.
  - `FAILCRAFT_DSN` is `postgres://<user>:<password>@fc-toxiproxy:<port>/<db>?sslmode=<own or "prefer">&search_path=failcraft_flashsale&application_name=failcraft-checkout`. It is built with `url.URL`, so every part is escaped.
- **Without `Own`:** P6a's checkout DSN gains `&application_name=failcraft-checkout`.
- **`Gauges`** counts `db_connections` with `SELECT count(*) FROM pg_stat_activity WHERE application_name = 'failcraft-checkout' AND datname = current_database()`.
- **Golden change (documented reason):** in `compose-preset1.golden.json`, only the checkout replicas' `FAILCRAFT_DSN` changes: it gains `application_name` (D5). The test diff must show nothing else.

- [ ] **Step 1: Write the failing tests:**

```go
// stack/compose_test.go
func TestExtraHostsRendered(t *testing.T)          // Service{ExtraHosts: ["host.docker.internal:host-gateway"]} → "extra_hosts": [that]; absent when empty
// flashsale/render_test.go
func TestOwnInstanceRendersNoPostgres(t *testing.T) // preset 01 + Own{127.0.0.1:5432, Loopback} → no service of Kind "postgres"; no volume;
    // the toxiproxy config's upstream is "host.docker.internal:5432" and ExtraHosts is set; checkout DependsOn has no "pg"
func TestOwnInstancePrivateAddrUsedAsIs(t *testing.T) // Own{10.0.0.7:6543} → upstream "10.0.0.7:6543", no ExtraHosts
func TestOwnInstanceCheckoutDSN(t *testing.T)     // pgconn.ParseConfig(FAILCRAFT_DSN): host fc-toxiproxy, port 15432, user/db from Own,
    // RuntimeParams search_path "failcraft_flashsale" and application_name "failcraft-checkout"; a password with "@:/?" survives the round trip
func TestDockerCheckoutDSNHasApplicationName(t *testing.T) // the P6a path: RuntimeParams application_name "failcraft-checkout"
```

  Regenerate `TestRenderPreset1Golden` with the repo's existing update path for that golden, and show the one-line diff in the report.
- [ ] **Step 2:** Run `cd cli && go test ./internal/stack/ ./internal/flashsale/`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run these, in order:
  1. `make go-test go-lint`. Expected: PASS.
  2. `cd cli && go test -race -tags integration ./cmd/failcraft/ -run 'Lifecycle|RunTwice'`. Expected: PASS: the Docker path still works, and the run file's `db_connections` is > 0.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 6: `up --postgres` and `down --purge` on an own instance

**Wave 2**, after Task 5.

**Files:**
- Modify: `cli/internal/stack/state.go`, `cli/internal/stack/state_test.go`, `cli/cmd/failcraft/up.go`, `cli/cmd/failcraft/down.go`, `cli/cmd/failcraft/lifecycle_test.go`
- Create: `cli/cmd/failcraft/own_integration_test.go`

**Interfaces:**
- Consumes: Tasks 3–5.
- Produces:

```go
// stack.State gains
OwnPostgres string // the DSN as given; "" = the Docker postgres container (D6)
// app gains these fields (tests replace them, like app.migrate)
lookup     flashsale.Lookup                                              // default flashsale.SystemLookup
migrateOwn func(ctx context.Context, o flashsale.OwnPostgres) error     // default flashsale.MigrateOwn
inspectOwn func(ctx context.Context, o flashsale.OwnPostgres) (flashsale.OwnFacts, error)
purgeOwn   func(ctx context.Context, o flashsale.OwnPostgres) error
```

**`up flashsale --postgres DSN`** adds these steps to P6a's flow:

1. **Check the server.** After the engine validation, run `ParseOwnPostgres`, then `inspectOwn`, then `Refusal()`. Any refusal → `exitError{2}`. No file is written and Docker is never called.
2. **Refuse a second target.** If a state exists with a different `OwnPostgres` (Docker vs own counts as different), fail with exit 1: `a stack is already up (<Display() or "docker postgres">): run failcraft down first`.
3. **Show the plan.** Render with `Own`, gather and print the preflight report, then print this block:

   ```
   own postgres  <Display()> (PostgreSQL <ServerVersion>)
     creates     schema failcraft_flashsale (tables skus, orders, idempotency_keys); nothing else is touched
     saved       the connection string, in <home>/stacks/flashsale/stack.json (mode 0600)
     note        the design's max_connections (<n>) and cpu_cores (<c>) are not applied to your server (max_connections <m>, <k> in use)
   ```

   Add D4's warning line when the checkout pools exceed the free slots.
4. **Confirm.** Ask `Create schema failcraft_flashsale in <db> on <host>:<port> and start <N> containers? [y/N] `, unless `--yes` is given.
5. **Start.** Write the Compose file and the state (with `OwnPostgres`), then run `migrateOwn`, then one `ComposeUp` of all services. There is no Postgres-first step.
6. **Hint on failure.** If `ComposeUp` fails in own mode, keep the state and append this hint to the error:

   `if a checkout container is unhealthy, it could not reach <ContainerHost()>:<port>; on Linux, Postgres must listen on the Docker bridge (listen_addresses) and pg_hba.conf must allow 172.16.0.0/12`

**`down --purge`** with an own-instance state:

1. Confirm: `delete all flashsale data, including schema failcraft_flashsale in <db> on <host>:<port>? [y/N] `.
2. Run `ComposeDown`, then `purgeOwn`. If `purgeOwn` fails, keep the state and return `<err>; drop it by hand: DROP SCHEMA failcraft_flashsale CASCADE;`.
3. Run `RemoveState`.

**`down`** without `--purge` never connects to the user's server.

The `--postgres` flag's help text: `use your own local Postgres (loopback or private address) instead of a container; Failcraft works only in schema failcraft_flashsale`.

- [ ] **Step 1: Write the failing tests:**

```go
// lifecycle_test.go: fake docker Exec; fake lookup, inspect, migrate and purge
func TestUpOwnRefusesPublicHostWithExit2(t *testing.T)   // --postgres postgres://u:pw@8.8.8.8/d → exit 2; no state file; no docker call; stderr has no "pw"
func TestUpOwnRefusesForeignSchema(t *testing.T)         // inspect → SchemaForeign → exit 2; migrate never called
func TestUpOwnShowsPlanAndAsks(t *testing.T)             // interactive, answer "n" → "cancelled"; stdout has the "own postgres" block and "schema failcraft_flashsale";
    // nothing written; neither stdout nor stderr contains the password
func TestUpOwnStartsNoPostgresContainer(t *testing.T)    // --yes → one "compose up" with no service argument; migrateOwn called once; state.OwnPostgres = the DSN; compose.json has no postgres service
func TestUpOwnComposeFailureHintsAndKeepsState(t *testing.T) // compose up fails → the error contains "listen_addresses" and "172.16.0.0/12"; state kept
func TestUpRefusesOtherTarget(t *testing.T)              // with a Docker state, up --postgres … → "a stack is already up (docker postgres)"; the reverse also refuses
func TestDownPurgeOwnDropsSchema(t *testing.T)           // purgeOwn called once, after compose down; state removed
func TestDownPurgeOwnFailureKeepsState(t *testing.T)     // purgeOwn error → the message has "DROP SCHEMA failcraft_flashsale CASCADE"; state kept
func TestDownWithoutPurgeNeverTouchesOwn(t *testing.T)   // purgeOwn and inspectOwn are never called
// own_integration_test.go (integration; testpg.Start; role owner_t with CREATE on dev; public.orders/skus/idempotency_keys with 3 rows each)
func TestOwnInstanceUpDown(t *testing.T)
// up flashsale --design 4 --postgres <owner_t DSN> --yes --no-ui → exit 0; ComposePs: every service running/healthy, none of kind postgres;
// down → the schema is still there; up again → exit 0; down --purge --yes → schema gone; public.* unchanged (3 rows each); no output line contains the password
```

- [ ] **Step 2:** Run `cd cli && go test ./cmd/failcraft/ ./internal/stack/`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run these, in order:
  1. `make go-test go-lint`. Expected: PASS.
  2. `cd cli && go test -race -tags integration ./cmd/failcraft/ -run 'OwnInstanceUpDown|Lifecycle'`. Expected: PASS.

  If `docker image inspect failcraft-services:dev` fails, run `make services-image` first, but not while Task 8 or 9 is RED.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 7: `run` and `ui` on an own instance

**Wave 2**, after Task 6.

**Files:**
- Modify: `cli/cmd/failcraft/run.go` (`stackDeps`, `environment`), `cli/internal/faults/faults.go`, `cli/internal/faults/faults_test.go`, `cli/internal/engine/types.go`, `cli/cmd/failcraft/own_integration_test.go`

**Interfaces:**
- Consumes: Task 1 (`own_postgres`) and Tasks 3, 4 and 6.
- Produces:

```go
// faults
func TargetsFor(d flashsale.Design, ownStore bool) map[string]Target // ownStore: stock_store keeps its Proxies; Services = nil
// validate gains a rule: pause, kill and restart need Services; otherwise
//   "kind <k> needs a container; the stock_store is your own Postgres (use latency or down)"
// engine.Environment gains
OwnPostgres string `json:"own_postgres,omitempty"` // ServerVersion of the own instance
```

- **`stackDeps`, when `st.OwnPostgres != ""`:**
  - It parses the DSN again, which re-runs the address check, and uses `ConnectOwn` for `Deps.DB`.
  - `Reconnect` is nil, because the store is never killed.
  - Faults use `TargetsFor(d, true)`.
  - The environment's `OwnPostgres` comes from `SHOW server_version`, and the images map has no postgres entry.
  - Everything else (the lock, reset, snapshot and gauges) runs unchanged through the scoped connection.
- **`ui`** uses `stackDeps`, so it needs no change.

- [ ] **Step 1: Write the failing tests:**

```go
// faults_test.go
func TestTargetsForOwnStore(t *testing.T)      // preset 01, ownStore → stock_store {Proxies ["stock_store-pg"], Services nil}; payment_provider unchanged
func TestValidateRefusesContainerFaultsOnOwnStore(t *testing.T) // pause/kill/restart on stock_store → "fault 0: kind pause needs a container; …"; latency and down pass
// own_integration_test.go (integration)
func TestOwnInstanceRunJudges(t *testing.T)
// up --design 1 --postgres … --yes --no-ui; run --duration-ms 3000 --seed 2a --max-lag 500ms --json →
// oversold fails with ≥1 witness (preset 1's key effect, on the user's server); environment.own_postgres is non-empty; environment.images has no "postgres" key;
// failcraft_flashsale.orders has > 0 rows; public.* unchanged; a second run starts clean (order ids restart at 1)
```

- [ ] **Step 2:** Run `cd cli && go test ./internal/faults/`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run these, in order:
  1. `make go-test go-lint`. Expected: PASS.
  2. `cd cli && go test -race -tags integration ./cmd/failcraft/ -run 'OwnInstance|Pause'`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 8: Checkout: payment retries, pending, status checks

**Wave 2**, services lane, after Task 2. It runs beside the CLI lane.

**Files:**
- Modify: `services/internal/checkout/config.go`, `services/internal/checkout/payment.go`, `services/internal/checkout/server.go`, `services/internal/checkout/config_test.go`, `services/internal/checkout/server_integration_test.go`
- Create: `services/internal/checkout/background.go`

**Interfaces:**
- Consumes: Task 2's API, and P6a's `Store.Confirm`, `Store.Cancel`, `land` and `Backoff.delay`.
- Produces:

```go
// CheckoutBox gains (B2)
PaymentRetry *RetryPolicy `json:"payment_retry,omitempty"` // nil = one attempt (P2b's no_retry default)
// PaymentLink gains (rendered from the payment box, Task 12)
Capture     string       `json:"capture,omitempty"`      // "" | "immediate" | "delayed"; "" means immediate (P6a fixtures stay valid)
CaptureAfterMS uint32    `json:"capture_after_ms,omitempty"` // capture.after_ms (used by Task 9)
StatusCheck *StatusCheck `json:"status_check,omitempty"`  // from pending.status_check; nil = never check
type StatusCheck struct{ FirstAfterMS, IntervalMS, MaxChecks uint32 } // json: first_after_ms, interval_ms, max_checks
// statusOf gains "pending": http.StatusAccepted (202); idempotency stores and replays it like any business outcome
type payment struct{ ID, Status string } // Status: captured | authorized | pending
func (s *Server) charge(ctx context.Context, a Attempt, order uint64) (payment, error)
    // retries with the same key "order-<id>" after 500, 429 or a transport error/timeout, per PaymentRetry, with backoff;
    // 402 and exhausted retries → error
func (s *Server) checkStatus(order uint64, payID string) // background: GET {url}/v1/payments/{id} at FirstAfterMS, then every IntervalMS, ≤ MaxChecks;
    // captured → land(Confirm); declined → land(Cancel); still pending after the last check → stop (the order stays pending)
// GET /admin/background → {"outstanding": n} (status checks running; Task 9 adds delayed captures)
// metrics: requests_total{box=C,outcome="pending"} through respond()
```

The order of work after a successful reserve:

| Payment result | Checkout does |
| --- | --- |
| `captured` | `Confirm`, then `ok` (P6a) |
| `pending` | start `checkStatus` when `StatusCheck` is set, then answer `pending` |
| an error (402, or retries exhausted) | `Cancel`, then `payment_failed` (P6a) |

- **Step 0 (B3):** compare with P2b D15 as landed, or as written if it has not landed. Follow P2b, and report any difference.
- The background work runs under `s.life`, so it stops at shutdown.
- `/admin/reset` (P6a) also cancels the background work of the previous run, and resets `outstanding` to 0.

- [ ] **Step 1: Write the failing tests.** In `server_integration_test.go`, each test uses testpg plus an in-process `fakepay.New(cfg)` on httptest:

```go
func TestStored500IsRetriedThenRestored(t *testing.T)  // error_prob 1, payment_retry {3, fixed 10 ms} → payment_failed; fakepay counted 2 replays; stock back to initial
func TestRateLimitIsRetried(t *testing.T)              // rate_limit_per_s 1, payment_retry {5, fixed 1100 ms}, two concurrent buyers → both ok
func TestUnknownOutcomeReplayConfirms(t *testing.T)    // unknown_outcome_prob 1 via /admin/config, then 0 after the first call, payment_retry {2, none} → ok; order confirmed with the replayed id
func TestPendingAnswers202(t *testing.T)               // pending on, prob 1, settle 1 h → 202 {"outcome":"pending"}; order pending; stock decremented once
func TestStatusCheckConfirms(t *testing.T)             // settle 100 ms, status_check {first_after_ms 150, interval_ms 100, max_checks 3} → within 1 s the order is confirmed; outstanding back to 0
func TestStatusCheckRestoresDeclined(t *testing.T)     // settle_fail_prob 1 → order cancelled; stock back to initial
func TestStatusCheckGivesUp(t *testing.T)              // settle 1 h, max_checks 2 → after both checks: order still pending; outstanding 0
func TestResetStopsBackgroundWork(t *testing.T)        // pending order with checks in progress; POST /admin/reset → outstanding 0 at once; no later Confirm (the order stays pending)
func TestPendingReplayIsIdempotent(t *testing.T)       // idempotency on, same key twice → both 202 pending; one order
// config_test.go
func TestPaymentLinkValues(t *testing.T)               // capture "", "immediate", "delayed" valid; "later" → "unknown capture later";
    // status_check with interval_ms 0 and max_checks > 1 → error; testdata/real/checkout-config.json still decodes strictly
```

- [ ] **Step 2:** Run `cd services && go test -race -tags integration ./internal/checkout/ -run 'Retried|RateLimit|Unknown|Pending|StatusCheck|Background'`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cd services && go test -race ./... && go test -race -tags integration ./internal/checkout/ && golangci-lint run ./...`. Expected: PASS, exit 0.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 9: Checkout: webhooks and delayed capture

**Wave 2**, services lane, after Task 8.

**Files:**
- Modify: `services/internal/checkout/payment.go`, `services/internal/checkout/server.go`, `services/internal/checkout/background.go`, `services/internal/checkout/server_integration_test.go`
- Create: `services/internal/checkout/webhook.go`

**Interfaces:**
- Consumes: Task 8, and Task 2's capture, refund and webhook body.
- Produces:

```go
// POST /webhooks/payments → s.webhook: takes a checkout thread (takeThread), skips idempotency, makes one attempt under db_timeout_ms
func (s *Server) refund(ctx context.Context, payID string, order uint64) error  // POST …/refund, Idempotency-Key "refund-order-<order>"; 400 payment_unexpected_state counts as done
func (s *Server) captureLater(order uint64, payID string)                       // background: sleep CaptureAfterMS, then POST …/capture (Idempotency-Key "capture-order-<order>"), retried per PaymentRetry; counted in outstanding
```

- The webhook body is `{"id","type","payment":{"id","order","status"}}`. Each event is handled on the order's current status:

  | Event | Order status | Action |
  | --- | --- | --- |
  | `payment.captured` | pending | `Confirm(order, id)` |
  | `payment.captured` | cancelled | `refund` |
  | `payment.captured` | confirmed | nothing |
  | `payment.declined` | pending | `Cancel(order)` (restore) |
  | `payment.declined` | otherwise | nothing |
  | `payment.refunded`, or an unknown type | any | nothing |

  - The handler reads the status with one `SELECT status FROM orders WHERE id = $1`. `Confirm` and `Cancel` stay guarded by status, so a race with `checkStatus` is harmless.
  - Answers: 200 when done; 500 on a DB or provider error (fakepay does not retry: D8); 400 for a bad body.
- With `Capture == "delayed"`, checkout charges with `capture_method: "manual"`. On `authorized`, it runs `Confirm`, answers `ok`, and starts `captureLater`. A capture that ends in `payment_unexpected_state` (auto-voided) is left alone: that is the lesson the checks show.

- [ ] **Step 1: Write the failing tests.** Each test uses in-process fakepay, with its `webhook_url` pointing at the checkout httptest server's `/webhooks/payments`:

```go
func TestPendingConfirmsOnWebhook(t *testing.T)          // pending prob 1, settle 50 ms, webhooks on (delay 0), no status_check → 202; within 1 s the order is confirmed with the payment id
func TestDeclinedWebhookRestores(t *testing.T)           // settle_fail_prob 1 → order cancelled; stock back to initial
func TestDuplicateAndLateWebhooksAreNoOps(t *testing.T)  // post payment.captured twice, then payment.declined for the confirmed order → all 200; confirmed once; stock unchanged
func TestCaptureOnCancelledOrderRefundsOnce(t *testing.T) // order cancelled (402), late_auth_prob 1, duplicate_prob 1 → exactly one refund call reaches fakepay with 200; the second copy's refund gets 400 and still answers 200; fakepay payment refunded
func TestWebhookUsesAThread(t *testing.T)                // threads_per_replica 1, a slow checkout holds the thread → a webhook POST waits until it is free (queue_depth 1 while waiting)
func TestDelayedCaptureConfirmsThenCaptures(t *testing.T) // capture delayed, after_ms 100 → reply ok, order confirmed at once; after 300 ms fakepay shows the payment captured; outstanding 0
func TestDelayedCaptureAutoVoided(t *testing.T)          // after_ms 500, auto_void_ms 100 → fakepay shows voided; order stays confirmed (a confirmed order with no capture: the payment_order_match lesson)
func TestWebhookBadBodyIs400(t *testing.T)
```

- [ ] **Step 2:** Run `cd services && go test -race -tags integration ./internal/checkout/ -run 'Webhook|Declined|Duplicate|Cancelled|Delayed'`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cd services && go test -race ./... && go test -race -tags integration ./internal/checkout/ && golangci-lint run ./...`. Expected: PASS, exit 0. Only then run `make services-image`, and never while a CLI integration test runs.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 10: Calibration hooks for P7

**Wave 2**, CLI lane, after Task 7. It also needs Task 2's `GET /admin/config`, but only over HTTP.

**Files:**
- Create: `cli/internal/run/env.go`, `cli/internal/run/env_test.go`, `cli/internal/calibrate/calibrate.go`, `cli/internal/calibrate/calibrate_test.go`, `cli/internal/calibrate/calibrate_integration_test.go`
- Modify:
  - `cli/cmd/failcraft/run.go`: `environment` becomes a call to `realrun.CaptureEnvironment`.
  - `cli/internal/run/run.go`: export the lock id.
  - `cli/internal/run/collector.go`: export `Summary`.

**Interfaces:**
- Produces:

```go
// cli/internal/run
const AdvisoryLockID = 727274                              // renamed from advisoryLockID; same value
func Summary(h *hdrhistogram.Histogram) engine.HistSummary // count, p50, p95, p99, max (ledgerSummary uses it too)
func CaptureEnvironment(ctx context.Context, dc docker.Client, svcs []stack.Service, cliVersion, ownPostgres string) (engine.Environment, error)
    // exactly what P6a's app.environment returned, with OwnPostgres = ownPostgres; P7 records it in a profile
// cli/internal/calibrate
type Measurement struct {
    Component   string             `json:"component"`   // "postgres" | "fakepay"
    Metric      string             `json:"metric"`      // "conditional_update_ns" | "lock_hold_ns" | "overhead_ns"
    Concurrency int                `json:"concurrency"`
    Latency     engine.HistSummary `json:"latency"`
    OpsPerSec   float64            `json:"ops_per_sec"`
}
func ConditionalUpdate(ctx context.Context, pool *pgxpool.Pool, concurrency, ops int) (Measurement, error)
    // each op: UPDATE skus SET stock = stock - 1 WHERE id = '__calibrate__' AND stock > 0; timed end to end
func LockHold(ctx context.Context, pool *pgxpool.Pool, concurrency, ops int) (Measurement, error)
    // each op: BEGIN; SELECT … FOR UPDATE; UPDATE; COMMIT; latency = from the SELECT returning to the COMMIT returning
func FakepayOverhead(ctx context.Context, c *http.Client, base string, ops int) (Measurement, error)
    // GET /admin/config; POST /admin/config {latency constant 0, fail 0, error 0, unknown 0, rate_limit_per_s 0, pending off, webhooks off};
    // ops sequential POST /v1/payments (keys "calib-<n>"); then POST the saved body back (also on error); concurrency 1
```

- **The Postgres benchmarks** do this:
  1. Take `pg_try_advisory_lock(AdvisoryLockID)` on a dedicated pool connection. If it is held → `realrun.ErrBusy`.
  2. Upsert the SKU `__calibrate__` with stock 2^53 − 1.
  3. Run `concurrency` workers that share `ops`.
  4. In a `defer`: delete the SKU and unlock.
- `concurrency < 1` or `ops < concurrency` → `calibrate: need 1 ≤ concurrency ≤ ops`.
- P7 opens the pool from the stack's DSN: P6a's `SuperDSN` on Docker, or `OwnPostgres.ConnConfig("failcraft-calibrate")` on an own instance.

- [ ] **Step 1: Write the failing tests:**

```go
// run/env_test.go: a fake docker Exec (P6a's pattern)
func TestCaptureEnvironment(t *testing.T)            // the images map holds only the services' images; OwnPostgres passes through; Target "docker"
// calibrate_test.go
func TestFakepayOverheadRestoresConfig(t *testing.T) // httptest fake records the config POSTs → 2 POSTs, the second equal to the GET body; 50 payments sent; Latency.Count 50
func TestFakepayOverheadRestoresOnError(t *testing.T) // a payment POST answers 500 → the error is returned and the config is still restored
func TestBadConcurrency(t *testing.T)                // (0, 10) and (5, 2) → the error above
// calibrate_integration_test.go: testpg + MigrateOwn into a scratch database
func TestConditionalUpdateMeasures(t *testing.T)     // concurrency 4, ops 200 → Count 200, P50 ≤ P99 ≤ Max, OpsPerSec > 0; no __calibrate__ row afterwards; the other skus rows unchanged
func TestLockHoldMeasures(t *testing.T)              // the same assertions, with Metric "lock_hold_ns"
func TestBenchRefusesDuringRun(t *testing.T)         // another connection holds pg_advisory_lock(727274) → errors.Is(err, realrun.ErrBusy)
```

- [ ] **Step 2:** Run `cd cli && go test ./internal/run/ ./internal/calibrate/`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run these, in order:
  1. `make go-test go-lint`. Expected: PASS.
  2. `cd cli && go test -race -tags integration ./internal/calibrate/`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 11: Fault timeline from `Scenario.faults`

**Wave 3.** Starts after Task 7, once P2b's `Scenario.faults` (B5) and P2c's runnable kinds (C1) have landed.

**Files:**
- Modify: `cli/internal/faults/faults.go`, `cli/internal/faults/faults_test.go`, `cli/internal/run/run.go`, `cli/cmd/failcraft/run.go`, `cli/cmd/failcraft/ui.go`, `cli/internal/server/server.go`, `cli/internal/server/server_test.go`, `cli/cmd/failcraft/run_integration_test.go`

**Interfaces:**
- Consumes: Task 7's `TargetsFor(d, ownStore)`, and the scenario JSON that P2b and P2c define.
- Produces:

```go
func FromScenario(scenario json.RawMessage) ([]Fault, error)
    // reads only the "faults" key; each {at_ms, target, kind:{kind, …}} → Fault{AtMS: at_ms, Role: target, Kind: kind.kind,
    // DurationMS/LatencyMS/JitterMS from kind's params}; unknown params → "fault <i>: <err>";
    // kind ∉ {latency, down, pause, kill, restart} → "fault <i>: kind <k> is simulation only (real mode runs latency, down, pause, kill, restart)"
// removed: faults.Load, run --faults, realrun.Options.Faults, the API body's "faults" field
type RunFunc func(ctx context.Context, request []byte, pub run.Publisher) error // server; was (…, fs []faults.Fault, …)
```

- `realrun.execute` reads the faults from the request's `params.scenario` with `FromScenario`. It validates them against `Deps.Faults.Targets` **before the reset**, so a refused fault touches nothing.
- `cmd run` no longer validates faults itself: `Execute` is the one place that does.
- **Step 0 (B5, C1):** map the landed shapes in `FromScenario` only, and report the mapping. If P2c defines no runnable kind, stop and report. In that case `--faults` stays.

- [ ] **Step 1: Write the failing tests:**

```go
// faults_test.go
func TestFromScenario(t *testing.T)   // no "faults" key → nil, nil; two faults (pause, latency) → equal to the literal []Fault;
    // {"kind":"failover"} → the simulation-only message naming fault 1; an unknown param "loss_pct" → "fault 0: …"; replaces TestLoad (deleted with Load)
// server_test.go
func TestRunBodyRejectsFaultsField(t *testing.T) // POST /api/runs {"request":…,"faults":[]} → 400 (unknown field); RunFunc never called
// run_integration_test.go: TestPauseStockStoreDuringRun and TestKillAndRestartStockStoreDuringRun move their faults into the scenario file's "faults"
func TestRefusedFaultTouchesNothing(t *testing.T)
// scenario.faults [{at_ms 100, target "stock_store", kind {"kind":"failover"}}] → run exits 1 with the simulation-only message;
// no runs/* directory; the orders table untouched since the previous run (same row count)
```

- [ ] **Step 2:** Run `cd cli && go test ./internal/faults/ ./internal/server/`. Expected: FAIL.
- [ ] **Step 3:** Implement, and delete the removed paths (D7).
- [ ] **Step 4:** Run these, in order:
  1. `make go-test go-lint`. Expected: PASS.
  2. `cd cli && go test -race -tags integration ./cmd/failcraft/ -run 'Pause|Kill|RefusedFault|OwnInstanceRun'`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 12: Async payments in real runs

**Wave 3.** Starts after Tasks 9 and 10, once P2b Task 1 has landed (B1, B2, B4).

**Files:**
- Modify: `cli/internal/flashsale/render.go`, `cli/internal/flashsale/render_test.go`, `cli/internal/flashsale/design.go`, `cli/internal/flashsale/design_test.go`, `cli/internal/loadgen/classify.go`, `cli/internal/loadgen/loadgen_test.go`, `cli/internal/run/run.go`, `cli/internal/run/metrics.go`, `cli/internal/run/metrics_test.go`, `cli/internal/engine/types.go`, `cli/cmd/failcraft/run_integration_test.go`, `testdata/real/fakepay-config.json`, `testdata/real/checkout-config.json`

**Interfaces:**
- Consumes: Task 1 (statuses, `Pending`, `unsettled_payments`), Task 2 (config, snapshot `scheduled`), Tasks 8–9 (`PaymentLink` fields, 202, `/admin/background`).
- Produces:

```go
const OutcomePending = "pending"     // engine; Classify: 202 + {"outcome":"pending"} → ("pending", "")
// engine.LedgerSummary gains
UnsettledPayments uint64 `json:"unsettled_payments"`
```

- **Rendering:**
  - **fakepay's config** gets the payment box's B1 fields copied verbatim: `error_prob`, `unknown_outcome_prob`, `rate_limit_per_s`, `capture`, `pending` and `webhooks`.
  - **`webhook_url`:** when `webhooks.kind = "on"`, it is `http://<load_balancer box id>:8080/webhooks/payments`. It gets no `depends_on`, which would create a cycle; it is resolved at send time.
  - **Checkout's `payment` link** gets three fields from the payment box: `capture` (its `kind`), `capture_after_ms` and `status_check` (from `pending.status_check` when pending is on).
  - **Checkout's `checkout`** keeps `payment_retry` and drops `gc_pause` and `stock_check` (see `Unsupported()` below).
  - **Fixtures:** update both. `TestCheckoutConfigMatchesFixture` and `TestFakepayConfigMatchesFixture` keep guarding them.
- **`Unsupported()`** gains two lines, so P6a's strict checkout config is never fed a field it cannot honour:
  - `box <id>: gc_pause runs in simulation only` (when `gc_pause.kind ≠ none`);
  - `box <id>: stock_check <v> runs in simulation only` (when `stock_check ≠ none`).
- **`RealMetricIDs`** adds `pending` to the buyer and checkout outcome lists (B4).
- **Settle** follows D10. It reads fakepay's `scheduled` and every replica's `GET /admin/background`.
- **Payments** pass fakepay's status strings through. Task 1's enum accepts them.
- **Step 0:** read P2b's landed payment box and checkout fields. Align the names and report.

- [ ] **Step 1: Write the failing tests:**

```go
func TestRenderAsyncPayment(t *testing.T)        // the B1 example payment box → fakepay FAILCRAFT_CONFIG carries those values and webhook_url "http://lb:8080/webhooks/payments";
    // checkout payment link: capture "delayed", capture_after_ms 1000, status_check {60000, 30000, 3}; webhooks off → no webhook_url
func TestUnsupportedGcPauseAndStockCheck(t *testing.T) // checkout gc_pause pauses → the line above; stock_check replica → the line above; defaults → nothing
func TestClassifyPending(t *testing.T)           // (202, {"outcome":"pending"}, nil) → ("pending", ""); the buyer's plan ends (no retry)
func TestSettleProceedsWithScheduledOnly(t *testing.T) // fake fakepay: inflight 0, scheduled 2; fake checkout: outstanding 1; held for settleMax → the run continues; unsettled_payments 3
func TestSettleFailsWithInflight(t *testing.T)   // inflight 1 for settleMax → P6a's error (settleMax shortened through an unexported test hook)
// run_integration_test.go
func TestAsyncPaymentsSettleConsistently(t *testing.T)
// preset 4 + payment {pending on prob 0.5, settle constant 200 ms, settle_fail_prob 0.2, status_check {300, 200, 3};
// webhooks on, delay uniform 0–300 ms, duplicate_prob 0.5, late_auth 0} → run --duration-ms 3000: the ledger has pending outcomes;
// unsettled_payments 0; no order left pending; duplicate_orders, payment_order_match and oversold pass; fakepay's snapshot has ≥ 1 event with copies 2
func TestDelayedCaptureRun(t *testing.T)         // preset 4 + capture delayed {after_ms 100, auto_void_ms 600000} → every confirmed order has a captured payment; payment_order_match pass
func TestLateAuthorisationIsRefunded(t *testing.T) // fail_prob 0.5, webhooks on with late_auth_prob 1 and late_auth_delay 100 ms → fakepay shows refunded payments; payment_order_match pass
```

- [ ] **Step 2:** Run `cd cli && go test ./internal/flashsale/ ./internal/loadgen/ ./internal/run/`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run these, in order:
  1. `make go-test go-lint`. Expected: PASS.
  2. `make services-image && cd cli && go test -race -tags integration ./cmd/failcraft/ -run 'Async|DelayedCapture|LateAuth|RunTwice'`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 13: Docs, full verification and manual check

**Wave 4.** Nothing runs beside it.

**Files:**
- Modify: `CONTRIBUTING.md` (re-read it first; make minimal edits)

**Interfaces:**
- Consumes: everything above.

- [ ] **Step 1: Docs.** Add a "Real mode: own Postgres, async payments, faults" section to `CONTRIBUTING.md`. It covers:
  - `--postgres` accepts only loopback and private addresses. Failcraft uses only schema `failcraft_flashsale`, and `down --purge` drops it.
  - Keep the password out of the DSN with `PGPASSWORD` or `~/.pgpass`. pgx reads them, and the CLI stores the resolved password with mode 0600.
  - The Linux note from Task 6's hint.
  - Faults live in `scenario.faults`. List the kinds real mode runs.
  - The fakepay async knobs, which mirror P2b's `payment` box.
  - The conformance rule: a behaviour change updates `testdata/conformance/fakepay-async.json` first.
  - GHCR publishing arrives with P11.
- [ ] **Step 2: Full suites.**

  | Command | Expected |
  | --- | --- |
  | `PATH=/opt/homebrew/bin:$PATH make ci` | exit 0 (it includes `go-lint` and `go-test` since P6a Task 17) |
  | `make go-integration` | PASS |
  | `PATH=/opt/homebrew/bin:$PATH make e2e-real` | PASS: P6a's definition of done still holds on Docker |
  | `cargo test --locked -p failcraft-registry --test golden` | PASS, no golden changed |
- [ ] **Step 3: Manual own-instance check.** Use a throwaway server, never one of the owner's databases.
  1. Run `docker run -d --name fc-own-pg -e POSTGRES_PASSWORD=ownpw -p 127.0.0.1:55432:5432 <the postgres ref from cli/internal/images/images.json>`.
  2. Run `PGPASSWORD=ownpw ./bin/failcraft up flashsale --design 1 --postgres postgres://postgres@localhost:55432/postgres`. Expected: the "own postgres" block, then the prompt. Answer `y`.
  3. In the UI, click **Run**. Expected: oversold FAIL with a witness.
  4. Run `./bin/failcraft down --purge --yes`. Expected: `docker exec fc-own-pg psql -U postgres -c '\dn'` no longer lists `failcraft_flashsale`.
  5. Run `docker rm -f fc-own-pg`.
- [ ] **Step 4:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

## Self-review

**Spec coverage:**

| Spec requirement | Task |
| --- | --- |
| §6.3 / §8.7: own local instances via connection strings | 3–7 |
| §8.7: "Only localhost or private addresses are allowed by default" | 3 (D3) |
| §8.7: own schema, never touches other data | 4 (D2), Review Focus 1 |
| §8.7: "shows what it will create and asks to confirm" | 6 |
| §8.7: "`--purge` drops it" | 4, 6 |
| §10: safety list | 3, 4, 6 |
| §7.3: stored 500s | 2, 8 |
| §7.3: webhooks duplicated, out of order, delayed | 2, 9 |
| §7.3: authorise vs capture | 2, 9 |
| §7.3: Adyen pending, UPI pending and status checks | 2, 8 |
| §7.3: Razorpay late authorisation and auto-refund | 2, 9, 12 |
| §7.3: unknown outcome | 2, 8 |
| §7.3: latency, decline, 5xx and 429 knobs | 2, 8 |
| §7.3: "Delayed by days" | the `delay` and `settle` distributions; anything still due after the settle window is recorded in `unsettled_payments` (D10) |
| §8.8: fakepay conformance against the model and the service | 2 (vectors), B6, PB1 |
| §7.4 / §7.7 / §8.7: the fault timeline drives the faults; faults target roles | 11 (D7) |
| §8.5: run file environment (target, versions, host info) | 1, 7, 10 |
| §8.9: calibration micro-benchmarks and profile | 10 (hooks). The profile and the command are P7's (P7-1). |
| §8.7 / §10: images pinned by digest (GHCR for our image) | deferred to P11 (D12) |

**Type consistency:** each of these names is defined once and used with the same signature everywhere: `OwnPostgres`, `ConnConfig`, `ErrOwnRefused`, `OwnSchema`, `CheckoutApp`, `TargetsFor(d, ownStore)`, `FromScenario`, `RunFunc` (without faults), `CaptureEnvironment`, `AdvisoryLockID`, `Summary`, `OutcomePending`, `UnsettledPayments`, `PaymentLink.{Capture, CaptureAfterMS, StatusCheck}`, `CheckoutBox.PaymentRetry` and `/admin/background`.

Two vocabularies also line up across tasks:

- The payment statuses `captured, declined, failed, pending, authorized, voided, refunded` are the same in fakepay (Task 2), the Rust `PaymentStatus` (Task 1) and P2b's `PayStatus`.
- The buyer outcome `pending` is the same in checkout, `Classify`, the Rust `Outcome`, `RealMetricIDs` and P2b D23.

**Review Focus:** each of the five items has named tests:

| Item | Tasks |
| --- | --- |
| 1 | 4, 6 |
| 2 | 3 |
| 3 | 6 |
| 4 | 2, 9 |
| 5 | 7, 11 |

**Proportion:** 13 tasks for one scope row plus four spec paragraphs. Code blocks hold only signatures, exact messages, and test names with their assertions. No task body is an implementation.
