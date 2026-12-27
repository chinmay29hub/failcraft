# tests/common

Helpers shared by the integration tests; not tests themselves. `mod.rs` has `testdata(path)` (loads JSON from the repo `testdata/`), request/design builders and run helpers; the other files add per-area helpers (mysql, nosql, queue, payment, pooler, replicas, validate, xval, ...). Add a helper here when two test files need it.
