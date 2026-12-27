package calibrate

import (
	"encoding/json"
	"errors"
	"math"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
)

// FitLogNormal fits the median and p99 of a measured latency distribution.
func FitLogNormal(h engine.HistSummary) (json.RawMessage, error) {
	if h.Count == 0 {
		return nil, errors.New("no samples")
	}
	if h.P99Ns <= h.P50Ns {
		return json.Marshal(struct {
			Kind string `json:"kind"`
			NS   uint64 `json:"ns"`
		}{"constant", h.P50Ns})
	}
	const p99ZScore = 2.3263478740408408
	sigma := math.Log(float64(h.P99Ns)/float64(h.P50Ns)) / p99ZScore
	sigma = math.Round(min(max(sigma, 0.01), 3)*10_000) / 10_000
	return json.Marshal(struct {
		Kind     string  `json:"kind"`
		MedianNS uint64  `json:"median_ns"`
		Sigma    float64 `json:"sigma"`
	}{"log_normal", h.P50Ns, sigma})
}
