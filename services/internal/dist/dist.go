// Package dist is the latency distribution shared by the real-mode services (same JSON as the model's).
package dist

import (
	"bytes"
	"encoding/json"
	"fmt"
	"math"
	"math/rand/v2"
	"slices"
	"time"
)

// Dist is one of constant, uniform, exponential or log_normal; only the fields of its Kind are set.
type Dist struct {
	Kind                               string
	Ns, MinNs, MaxNs, MeanNs, MedianNs uint64
	Sigma                              float64
}

var kindFields = map[string][]string{
	"constant":    {"ns"},
	"uniform":     {"min_ns", "max_ns"},
	"exponential": {"mean_ns"},
	"log_normal":  {"median_ns", "sigma"},
}

// UnmarshalJSON is strict: unknown kind, unknown field, or a field that does not belong to the kind is an error.
func (d *Dist) UnmarshalJSON(b []byte) error {
	var w struct {
		Kind     string   `json:"kind"`
		Ns       *uint64  `json:"ns"`
		MinNs    *uint64  `json:"min_ns"`
		MaxNs    *uint64  `json:"max_ns"`
		MeanNs   *uint64  `json:"mean_ns"`
		MedianNs *uint64  `json:"median_ns"`
		Sigma    *float64 `json:"sigma"`
	}
	dec := json.NewDecoder(bytes.NewReader(b))
	dec.DisallowUnknownFields()
	if err := dec.Decode(&w); err != nil {
		return fmt.Errorf("dist: %w", err)
	}
	want, ok := kindFields[w.Kind]
	if !ok {
		return fmt.Errorf("dist: unknown kind %q", w.Kind)
	}
	present := map[string]bool{"ns": w.Ns != nil, "min_ns": w.MinNs != nil, "max_ns": w.MaxNs != nil, "mean_ns": w.MeanNs != nil, "median_ns": w.MedianNs != nil, "sigma": w.Sigma != nil}
	for name, set := range present {
		if set != slices.Contains(want, name) {
			return fmt.Errorf("dist %s: field %q is missing or does not belong", w.Kind, name)
		}
	}
	out := Dist{Kind: w.Kind}
	switch w.Kind {
	case "constant":
		out.Ns = *w.Ns
	case "uniform":
		out.MinNs, out.MaxNs = *w.MinNs, *w.MaxNs
		if out.MinNs > out.MaxNs {
			return fmt.Errorf("dist uniform: min_ns %d > max_ns %d", out.MinNs, out.MaxNs)
		}
	case "exponential":
		out.MeanNs = *w.MeanNs
	case "log_normal":
		out.MedianNs, out.Sigma = *w.MedianNs, *w.Sigma
		if out.Sigma < 0 || math.IsNaN(out.Sigma) || math.IsInf(out.Sigma, 0) {
			return fmt.Errorf("dist log_normal: bad sigma %v", out.Sigma)
		}
	}
	*d = out
	return nil
}

// MarshalJSON writes the same JSON UnmarshalJSON reads: kind plus only that kind's fields.
func (d Dist) MarshalJSON() ([]byte, error) {
	m := map[string]any{"kind": d.Kind}
	switch d.Kind {
	case "constant":
		m["ns"] = d.Ns
	case "uniform":
		m["min_ns"], m["max_ns"] = d.MinNs, d.MaxNs
	case "exponential":
		m["mean_ns"] = d.MeanNs
	case "log_normal":
		m["median_ns"], m["sigma"] = d.MedianNs, d.Sigma
	}
	return json.Marshal(m)
}

// Sample draws one duration; constant consumes no randomness, the others one draw.
func (d Dist) Sample(r *rand.Rand) time.Duration {
	switch d.Kind {
	case "constant":
		return clamp(float64(d.Ns))
	case "uniform":
		return clamp(float64(d.MinNs) + r.Float64()*float64(d.MaxNs-d.MinNs))
	case "exponential":
		return clamp(float64(d.MeanNs) * r.ExpFloat64())
	case "log_normal":
		return clamp(float64(d.MedianNs) * math.Exp(d.Sigma*r.NormFloat64()))
	}
	return 0
}

func clamp(ns float64) time.Duration {
	if ns >= math.MaxInt64 {
		return math.MaxInt64
	}
	return time.Duration(ns)
}
