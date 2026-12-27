# components/docs

Components used inside MDX docs pages. Currently `xval-table.tsx`, which renders the cross-validation table (flow engine vs exact engine) from `testdata/xval/flashsale.json`.

The file is imported straight from `testdata/`, so regenerating that file (the `make xval` target reruns the measurement; see `sims/flashsale/model/tests/xval.rs`) changes the docs table on the next build.
