package calibrate

import (
	"reflect"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
)

func TestFitLogNormal(t *testing.T) {
	for _, tt := range []struct {
		name   string
		sample engine.HistSummary
		want   string
	}{
		{"fit", engine.HistSummary{Count: 1, P50Ns: 1_000_000, P99Ns: 10_000_000}, `{"kind":"log_normal","median_ns":1000000,"sigma":0.9898}`},
		{"constant", engine.HistSummary{Count: 3, P50Ns: 100, P99Ns: 100}, `{"kind":"constant","ns":100}`},
		{"upper clamp", engine.HistSummary{Count: 2, P50Ns: 100, P99Ns: 1_000_000_000_000}, `{"kind":"log_normal","median_ns":100,"sigma":3}`},
		{"lower clamp", engine.HistSummary{Count: 2, P50Ns: 1_000_000, P99Ns: 1_000_001}, `{"kind":"log_normal","median_ns":1000000,"sigma":0.01}`},
	} {
		t.Run(tt.name, func(t *testing.T) {
			got, err := FitLogNormal(tt.sample)
			if err != nil || !reflect.DeepEqual(fixtureJSON(t, got), fixtureJSON(t, []byte(tt.want))) {
				t.Fatalf("fit = %s, %v, want %s", got, err, tt.want)
			}
		})
	}
	if _, err := FitLogNormal(engine.HistSummary{}); err == nil || err.Error() != "no samples" {
		t.Fatalf("empty fit error = %v", err)
	}
}
