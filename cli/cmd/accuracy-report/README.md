# cmd/accuracy-report

Summarises model accuracy (predicted vs measured) from the nightly real-mode runs. Flags: `-in` (accuracy JSONL), `-history` (history JSONL), `-summary` (Markdown output), `-date`, `-commit` (defaults to `$GITHUB_SHA`).

Used by `make nightly-real` (writes `tmp/nightly/summary.md`) and the `real-mode` job in `real-infra.yml`, which publishes the summary.

```sh
cd cli && go test ./cmd/accuracy-report    # main_test.go
cd cli && go run ./cmd/accuracy-report -in tmp/nightly/accuracy.jsonl -summary /tmp/summary.md
```

Accuracy is tracked, not gated: correctness checks decide whether the nightly job passes.
