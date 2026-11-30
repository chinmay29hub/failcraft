package dist

import (
	"encoding/json"
	"math"
	"math/rand/v2"
	"slices"
	"testing"
	"time"
)

func parse(t *testing.T, s string) Dist {
	t.Helper()
	var d Dist
	if err := json.Unmarshal([]byte(s), &d); err != nil {
		t.Fatal(err)
	}
	return d
}

func TestSampleMeans(t *testing.T) {
	r := rand.New(rand.NewPCG(1, 2)) //nolint:gosec // deterministic test draws
	const n = 100_000
	draw := func(d Dist) []float64 {
		out := make([]float64, n)
		for i := range out {
			out[i] = float64(d.Sample(r))
		}
		return out
	}
	mean := func(xs []float64) float64 {
		s := 0.0
		for _, x := range xs {
			s += x
		}
		return s / float64(len(xs))
	}
	ms := float64(time.Millisecond)

	if m := mean(draw(parse(t, `{"kind":"exponential","mean_ns":1000000}`))); math.Abs(m-ms)/ms > 0.02 {
		t.Errorf("exponential mean %v", m)
	}
	for _, x := range draw(parse(t, `{"kind":"uniform","min_ns":1000,"max_ns":2000}`)) {
		if x < 1000 || x > 2000 {
			t.Fatalf("uniform out of range: %v", x)
		}
	}
	for _, x := range draw(parse(t, `{"kind":"constant","ns":777}`))[:10] {
		if x != 777 {
			t.Fatalf("constant: %v", x)
		}
	}
	xs := draw(parse(t, `{"kind":"log_normal","median_ns":1000000,"sigma":0.5}`))
	slices.Sort(xs)
	if med := xs[n/2]; math.Abs(med-ms)/ms > 0.03 {
		t.Errorf("log_normal median %v", med)
	}
}

func TestUnknownKindAndFieldsRejected(t *testing.T) {
	for _, s := range []string{
		`{"kind":"weibull"}`,
		`{"kind":"constant","ns":1,"extra":2}`,
		`{"kind":"constant","mean_ns":1}`,
		`{"kind":"uniform","min_ns":5,"max_ns":1}`,
		`{"kind":"log_normal","median_ns":1}`,
		`{"ns":1}`,
		`{"kind":"constant"}`,
	} {
		var d Dist
		if json.Unmarshal([]byte(s), &d) == nil {
			t.Errorf("accepted %s", s)
		}
	}
}

func TestMarshalRoundTrips(t *testing.T) {
	for _, s := range []string{`{"kind":"constant","ns":7}`, `{"kind":"uniform","max_ns":9,"min_ns":1}`, `{"kind":"exponential","mean_ns":5}`, `{"kind":"log_normal","median_ns":3,"sigma":0.5}`} {
		b, err := json.Marshal(parse(t, s))
		if err != nil || string(b) != s {
			t.Errorf("%s -> %s %v", s, b, err)
		}
	}
}
