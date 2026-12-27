# model/src/edge

Edge request pipeline in front of the load balancer.

- `mod.rs` - pipeline order. `cdn.rs`, `filter.rs` (bot filter), `limiter.rs` (rate limiter), `room.rs` (waiting room), `lottery.rs`.

Per-identity traits (clock skew, screening) come from `../traffic.rs`. Flow-engine counterparts are in `../flow/edge/`. Tests: `tests/edge_*.rs`, `tests/bots.rs`.
