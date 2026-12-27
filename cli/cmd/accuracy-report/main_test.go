package main

import (
	"bytes"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func reportPaths(t *testing.T) (input, history, summary string) {
	t.Helper()
	dir := t.TempDir()
	return filepath.Join(dir, "accuracy.jsonl"), filepath.Join(dir, "history.jsonl"), filepath.Join(dir, "summary.md")
}

func write(t *testing.T, path, content string) {
	t.Helper()
	if err := os.WriteFile(path, []byte(content), 0o600); err != nil {
		t.Fatal(err)
	}
}

func read(t *testing.T, path string) string {
	t.Helper()
	contents, err := os.ReadFile(path) //nolint:gosec // the report path is in the test's temporary directory
	if err != nil {
		t.Fatal(err)
	}
	return string(contents)
}

func invokeReport(input, history, summary string) (int, string) {
	var out, errs bytes.Buffer
	code := run([]string{
		"-in", input, "-history", history, "-summary", summary,
		"-date", "2026-12-01", "-commit", "abc",
	}, &out, &errs)
	return code, errs.String()
}

const records = `{"key":"TestReal#1","profile":{"id":"local","source":"calibrated"},"predictions":[{"engine":"exact","metrics":[{"metric":"ok","predicted":8,"measured":10,"accuracy":0.8},{"metric":"latency_p99_ms","predicted":3,"measured":3,"accuracy":1}]}]}
{"key":"TestReal#2","profile":{"id":"local","source":"calibrated"},"predictions":[{"engine":"exact","metrics":[]}]}
`

func TestReportAppendsHistory(t *testing.T) {
	input, history, summary := reportPaths(t)
	write(t, input, records)
	if code, stderr := invokeReport(input, history, summary); code != 0 {
		t.Fatalf("report = %d: %s", code, stderr)
	}
	var head struct {
		Date    string `json:"date"`
		Commit  string `json:"commit"`
		Profile struct {
			ID, Source string
		}
		Runs []struct {
			Key     string
			Mean    float64
			Metrics map[string]float64
		}
	}
	if err := json.Unmarshal([]byte(read(t, history)), &head); err != nil {
		t.Fatal(err)
	}
	if head.Date != "2026-12-01" || head.Commit != "abc" || head.Profile.ID != "local" ||
		head.Profile.Source != "calibrated" || len(head.Runs) != 2 || head.Runs[0].Key != "TestReal#1" ||
		head.Runs[0].Mean != 0.9 || head.Runs[0].Metrics["ok"] != 0.8 || head.Runs[1].Mean != 1 {
		t.Fatalf("unexpected history: %+v", head)
	}
	for _, want := range []string{"# Real vs model accuracy (2026-12-01)", "local (calibrated)", "TestReal#1", "TestReal#2"} {
		if !strings.Contains(read(t, summary), want) {
			t.Errorf("summary missing %q", want)
		}
	}
}

func TestReportComparesWithPreviousNight(t *testing.T) {
	input, history, summary := reportPaths(t)
	write(t, input, strings.Replace(records, `,{"metric":"latency_p99_ms","predicted":3,"measured":3,"accuracy":1}`, "", 1))
	previous := `{"runs":[{"key":"TestReal#1","mean":0.5}]}` + "\n"
	write(t, history, previous)
	if code, stderr := invokeReport(input, history, summary); code != 0 {
		t.Fatalf("report = %d: %s", code, stderr)
	}
	if s := read(t, summary); !strings.Contains(s, "| TestReal#1 | 80.0% | 50.0% | +30.0 pts |") {
		t.Errorf("summary has no previous-night comparison: %s", s)
	}
	if h := read(t, history); !strings.HasPrefix(h, previous) || strings.Count(h, "\n") != 2 {
		t.Errorf("history did not append one line: %s", h)
	}
}

func TestReportNeverGatesOnAccuracy(t *testing.T) {
	input, history, summary := reportPaths(t)
	write(t, input, `{"key":"K","predictions":[{"engine":"exact","metrics":[{"metric":"ok","measured":10,"accuracy":0}]}]}`)
	if code, stderr := invokeReport(input, history, summary); code != 0 {
		t.Fatalf("report = %d: %s", code, stderr)
	}
	if s := read(t, summary); !strings.Contains(s, "| K | ok | 0 | 10 | 0.0% |") {
		t.Errorf("zero-accuracy metric missing from summary: %s", s)
	}
}

func TestReportFailsWithoutExactPrediction(t *testing.T) {
	input, history, summary := reportPaths(t)
	write(t, input, `{"key":"K","predictions":[{"engine":"flow","metrics":[]}]}`)
	if code, stderr := invokeReport(input, history, summary); code != 1 || !strings.Contains(stderr, "record K: no exact prediction") {
		t.Fatalf("report = %d: %s", code, stderr)
	}
}

func TestReportFailsOnEmptyOrInvalidInput(t *testing.T) {
	input, history, summary := reportPaths(t)
	if code, _ := invokeReport(input, history, summary); code != 1 {
		t.Errorf("report with missing input = %d", code)
	}
	for _, content := range []string{"", "\n  \n", records + "{not JSON}"} {
		write(t, input, content)
		if code, _ := invokeReport(input, history, summary); code != 1 {
			t.Errorf("report with input %q = %d", content, code)
		}
		if _, err := os.Stat(history); !os.IsNotExist(err) {
			t.Fatalf("invalid input created history: %v", err)
		}
	}
}
