// Command accuracy-report summarizes model accuracy from the nightly real-mode runs.
package main

import (
	"bufio"
	"cmp"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"slices"
	"strings"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
)

type profileRef struct {
	ID     string `json:"id"`
	Source string `json:"source"`
}

type accuracyRecord struct {
	Key         string              `json:"key"`
	Profile     profileRef          `json:"profile"`
	Predictions []engine.Prediction `json:"predictions"`
}

type runAccuracy struct {
	Key     string             `json:"key"`
	Mean    float64            `json:"mean"`
	Metrics map[string]float64 `json:"metrics"`
}

type historyEntry struct {
	Date    string        `json:"date"`
	Commit  string        `json:"commit"`
	Profile profileRef    `json:"profile"`
	Runs    []runAccuracy `json:"runs"`
}

type metricRow struct {
	Key string
	engine.MetricAccuracy
}

func main() { os.Exit(run(os.Args[1:], os.Stdout, os.Stderr)) }

func run(args []string, stdout, stderr io.Writer) int {
	flags := flag.NewFlagSet("accuracy-report", flag.ContinueOnError)
	flags.SetOutput(stderr)
	input := flags.String("in", "", "nightly accuracy JSONL")
	history := flags.String("history", "", "accuracy history JSONL")
	summary := flags.String("summary", "", "Markdown summary output")
	date := flags.String("date", time.Now().UTC().Format(time.DateOnly), "report date (YYYY-MM-DD)")
	commit := flags.String("commit", os.Getenv("GITHUB_SHA"), "source commit")
	if err := flags.Parse(args); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return 0
		}
		return 1
	}
	if err := report(*input, *history, *summary, *date, *commit); err != nil {
		_, _ = fmt.Fprintln(stderr, err)
		return 1
	}
	_, _ = fmt.Fprintln(stdout, *summary)
	return 0
}

func report(input, history, summary, date, commit string) error {
	if input == "" || history == "" || summary == "" {
		return errors.New("-in, -history and -summary are required")
	}
	if _, err := time.Parse(time.DateOnly, date); err != nil {
		return fmt.Errorf("report date: %w", err)
	}
	records, err := readJSONL[accuracyRecord](input)
	if err != nil {
		return err
	}
	if len(records) == 0 {
		return fmt.Errorf("%s: no accuracy records", input)
	}
	today := historyEntry{Date: date, Commit: commit, Profile: records[0].Profile}
	var rows []metricRow
	for _, record := range records {
		i := slices.IndexFunc(record.Predictions, func(p engine.Prediction) bool { return p.Engine == "exact" })
		if i < 0 {
			return fmt.Errorf("record %s: no exact prediction", record.Key)
		}
		metrics := record.Predictions[i].Metrics
		accuracy := runAccuracy{Key: record.Key, Mean: 1, Metrics: make(map[string]float64, len(metrics))}
		var sum float64
		for _, metric := range metrics {
			accuracy.Metrics[metric.Metric] = metric.Accuracy
			sum += metric.Accuracy
			rows = append(rows, metricRow{Key: record.Key, MetricAccuracy: metric})
		}
		if len(metrics) > 0 {
			accuracy.Mean = sum / float64(len(metrics))
		}
		today.Runs = append(today.Runs, accuracy)
	}
	past, err := readJSONL[historyEntry](history)
	if err != nil && !errors.Is(err, os.ErrNotExist) {
		return err
	}
	previous := make(map[string]float64)
	if len(past) > 0 {
		for _, run := range past[len(past)-1].Runs {
			previous[run.Key] = run.Mean
		}
	}
	markdown := renderMarkdown(today, previous, rows)
	if err := os.WriteFile(summary, []byte(markdown), 0o600); err != nil {
		return err
	}
	f, err := os.OpenFile(history, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o600) //nolint:gosec // explicit report path from flags
	if err != nil {
		return err
	}
	err = json.NewEncoder(f).Encode(today)
	return errors.Join(err, f.Close())
}

func readJSONL[T any](path string) ([]T, error) {
	f, err := os.Open(path) //nolint:gosec // explicit report path from flags
	if err != nil {
		return nil, err
	}
	defer func() { _ = f.Close() }()

	var records []T
	s := bufio.NewScanner(f)
	s.Buffer(nil, 1<<20)
	for line := 1; s.Scan(); line++ {
		b := strings.TrimSpace(s.Text())
		if b == "" {
			continue
		}
		var record T
		if err := json.Unmarshal([]byte(b), &record); err != nil {
			return nil, fmt.Errorf("%s:%d: %w", path, line, err)
		}
		records = append(records, record)
	}
	if err := s.Err(); err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	return records, nil
}

func renderMarkdown(today historyEntry, previous map[string]float64, rows []metricRow) string {
	var summary strings.Builder
	escape := strings.NewReplacer("\\", "\\\\", "|", "\\|", "\n", " ", "\r", " ", "<", "&lt;", ">", "&gt;")
	fmt.Fprintf(&summary, "# Real vs model accuracy (%s)\n\n", today.Date)
	fmt.Fprintf(&summary, "Accuracy is tracked separately from the correctness gate (spec §8.9). Profile: %s (%s).\n\n",
		escape.Replace(today.Profile.ID), escape.Replace(today.Profile.Source))
	summary.WriteString("| run | mean accuracy | previous night | change |\n| --- | ---: | ---: | ---: |\n")
	for _, run := range today.Runs {
		before, change := "—", "—"
		if mean, ok := previous[run.Key]; ok {
			before = fmt.Sprintf("%.1f%%", mean*100)
			change = fmt.Sprintf("%+.1f pts", (run.Mean-mean)*100)
		}
		fmt.Fprintf(&summary, "| %s | %.1f%% | %s | %s |\n", escape.Replace(run.Key), run.Mean*100, before, change)
	}
	summary.WriteString("\n| run | metric | predicted | measured | accuracy |\n| --- | --- | ---: | ---: | ---: |\n")
	slices.SortStableFunc(rows, func(a, b metricRow) int { return cmp.Compare(a.Accuracy, b.Accuracy) })
	for _, row := range rows[:min(10, len(rows))] {
		fmt.Fprintf(&summary, "| %s | %s | %g | %g | %.1f%% |\n",
			escape.Replace(row.Key), escape.Replace(row.Metric), row.Predicted, row.Measured, row.Accuracy*100)
	}
	return summary.String()
}
