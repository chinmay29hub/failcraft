// Package engine runs the Rust engine, compiled to WASI, under wazero: the CLI gets the same
// results as the browser (spec §5). Each call is a fresh instance with no files, clock or randomness.
package engine

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"strings"

	"github.com/tetratelabs/wazero"
	"github.com/tetratelabs/wazero/imports/wasi_snapshot_preview1"
	"github.com/tetratelabs/wazero/sys"
)

// memoryLimitPages caps one call's memory at 1 GiB (64 KiB pages).
const memoryLimitPages = 16384

// Engine is a compiled engine module. It is safe for concurrent use.
type Engine struct {
	rt  wazero.Runtime
	mod wazero.CompiledModule
}

// New compiles wasm (the WASI engine, assets.EngineWasm).
func New(ctx context.Context, wasm []byte) (*Engine, error) {
	rt := wazero.NewRuntimeWithConfig(ctx, wazero.NewRuntimeConfig().
		WithCloseOnContextDone(true).
		WithMemoryLimitPages(memoryLimitPages))
	wasi_snapshot_preview1.MustInstantiate(ctx, rt)
	mod, err := rt.CompileModule(ctx, wasm)
	if err != nil {
		_ = rt.Close(ctx)
		return nil, fmt.Errorf("compile engine: %w", err)
	}
	return &Engine{rt: rt, mod: mod}, nil
}

func (e *Engine) Close(ctx context.Context) error { return e.rt.Close(ctx) }

// call runs one command and returns its stdout.
func (e *Engine) call(ctx context.Context, cmd string, stdin []byte) ([]byte, error) {
	var stdout, stderr bytes.Buffer
	m, err := e.rt.InstantiateModule(ctx, e.mod, wazero.NewModuleConfig().
		WithName("").
		WithArgs("failcraft-engine", cmd).
		WithStdin(bytes.NewReader(stdin)).
		WithStdout(&stdout).
		WithStderr(&stderr))
	if m != nil {
		_ = m.Close(ctx)
	}
	// A cancelled context surfaces as an exit with a reserved code, so check it first.
	if cerr := ctx.Err(); cerr != nil {
		return nil, fmt.Errorf("engine %s: %w", cmd, cerr)
	}
	var exit *sys.ExitError
	switch {
	case errors.As(err, &exit):
		return nil, fmt.Errorf("engine %s: %s", cmd, strings.TrimSpace(stderr.String()))
	case err != nil: // a trap: a Rust panic prints its message to stderr first
		if msg := strings.TrimSpace(stderr.String()); msg != "" {
			return nil, fmt.Errorf("engine %s: %w: %s", cmd, err, msg)
		}
		return nil, fmt.Errorf("engine %s: %w", cmd, err)
	}
	return stdout.Bytes(), nil
}

// decode parses the engine's JSON strictly, so a drifted Go mirror fails loudly.
func decode[T any](cmd string, b []byte) (v T, err error) {
	dec := json.NewDecoder(bytes.NewReader(b))
	dec.DisallowUnknownFields()
	if err := dec.Decode(&v); err != nil {
		return v, fmt.Errorf("engine %s: decode output: %w", cmd, err)
	}
	return v, nil
}

func (e *Engine) Info(ctx context.Context) (EngineInfo, error) {
	out, err := e.call(ctx, "info", nil)
	if err != nil {
		return EngineInfo{}, err
	}
	return decode[EngineInfo]("info", out)
}

// Validate returns the engine's message when the request would not run.
func (e *Engine) Validate(ctx context.Context, request []byte) error {
	_, err := e.call(ctx, "validate", request)
	return err
}

// Run runs the request to the end. It returns the summary and the intermediate updates
// (progress and metrics, as the engine wrote them, without the final done update).
func (e *Engine) Run(ctx context.Context, request []byte) (RunSummary, []json.RawMessage, error) {
	out, err := e.call(ctx, "run", request)
	if err != nil {
		return RunSummary{}, nil, err
	}
	var (
		summary *RunSummary
		updates []json.RawMessage
	)
	for line := range bytes.SplitSeq(out, []byte{'\n'}) {
		if len(bytes.TrimSpace(line)) == 0 {
			continue
		}
		var u struct {
			Type    string `json:"type"`
			Message string `json:"message"`
		}
		if err := json.Unmarshal(line, &u); err != nil {
			return RunSummary{}, nil, fmt.Errorf("engine run: decode update: %w", err)
		}
		switch u.Type {
		case "done":
			d, err := decode[struct {
				Type    string      `json:"type"`
				Summary *RunSummary `json:"summary"`
			}]("run", line)
			if err != nil {
				return RunSummary{}, nil, err
			}
			summary = d.Summary
		case "error":
			return RunSummary{}, nil, fmt.Errorf("engine run: %s", u.Message)
		default:
			updates = append(updates, json.RawMessage(bytes.Clone(line)))
		}
	}
	if summary == nil {
		return RunSummary{}, nil, errors.New("engine run: no done update")
	}
	return *summary, updates, nil
}

// Schedule returns the buyers a request sends, from the engine's own draws.
func (e *Engine) Schedule(ctx context.Context, request []byte) (BuyerSchedule, error) {
	out, err := e.call(ctx, "schedule", request)
	if err != nil {
		return BuyerSchedule{}, err
	}
	return decode[BuyerSchedule]("schedule", out)
}

// RealSummary judges a real run with the same checks as the model.
func (e *Engine) RealSummary(ctx context.Context, in RealRunInput) (RunSummary, error) {
	b, err := json.Marshal(in.nonNil())
	if err != nil {
		return RunSummary{}, fmt.Errorf("engine real-summary: encode input: %w", err)
	}
	out, err := e.call(ctx, "real-summary", b)
	if err != nil {
		return RunSummary{}, err
	}
	return decode[RunSummary]("real-summary", out)
}

// nonNil turns nil slices and maps into empty ones: Go encodes them as null, which Rust rejects.
func (in RealRunInput) nonNil() RealRunInput {
	in.Buckets = orEmpty(in.Buckets)
	for i, b := range in.Buckets {
		b.Counters = orEmptyMap(b.Counters)
		b.Gauges = orEmptyMap(b.Gauges)
		b.Histograms = orEmptyMap(b.Histograms)
		in.Buckets[i] = b
	}
	in.Ledger = orEmpty(in.Ledger)
	in.DB.SKUs = orEmpty(in.DB.SKUs)
	in.DB.Orders = orEmpty(in.DB.Orders)
	in.Payments = orEmpty(in.Payments)
	return in
}

func orEmpty[T any](s []T) []T {
	if s == nil {
		return []T{}
	}
	return s
}

func orEmptyMap[K comparable, V any](m map[K]V) map[K]V {
	if m == nil {
		return map[K]V{}
	}
	return m
}
