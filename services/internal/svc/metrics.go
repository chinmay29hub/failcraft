package svc

import (
	"encoding/base64"
	"sync"

	"github.com/HdrHistogram/hdrhistogram-go"
)

const (
	histMaxNs   = 60_000_000_000 // 60 s
	histSigFigs = 3
)

// Metrics holds counters, gauges and HDR histograms behind one mutex.
type Metrics struct {
	mu       sync.Mutex
	counters map[string]uint64
	gauges   map[string]float64
	hists    map[string]*hdrhistogram.Histogram
}

// Drained is what Drain returns: histograms are hdrhistogram-go V2 compressed, base64.
type Drained struct {
	Counters   map[string]uint64  `json:"counters"`
	Gauges     map[string]float64 `json:"gauges"`
	Histograms map[string]string  `json:"histograms"`
}

func NewMetrics() *Metrics {
	m := &Metrics{}
	m.Reset()
	return m
}

func (m *Metrics) Inc(id string, n uint64) {
	m.mu.Lock()
	m.counters[id] += n
	m.mu.Unlock()
}

func (m *Metrics) SetGauge(id string, v float64) {
	m.mu.Lock()
	m.gauges[id] = v
	m.mu.Unlock()
}

// Observe records a duration in nanoseconds, clamped to 1 ns..60 s.
func (m *Metrics) Observe(id string, ns int64) {
	m.mu.Lock()
	defer m.mu.Unlock()
	h := m.hists[id]
	if h == nil {
		h = hdrhistogram.New(1, histMaxNs, histSigFigs)
		m.hists[id] = h
	}
	_ = h.RecordValue(min(max(ns, 1), histMaxNs)) // cannot fail inside the clamped range
}

// Drain returns counters and histograms since the last drain (then zeroes them) and the current gauges.
func (m *Metrics) Drain() Drained {
	m.mu.Lock()
	defer m.mu.Unlock()
	d := Drained{Counters: m.counters, Gauges: make(map[string]float64, len(m.gauges)), Histograms: make(map[string]string, len(m.hists))}
	for id, v := range m.gauges {
		d.Gauges[id] = v
	}
	for id, h := range m.hists {
		if b, err := h.Encode(hdrhistogram.V2CompressedEncodingCookieBase); err == nil {
			d.Histograms[id] = base64.StdEncoding.EncodeToString(b)
		}
	}
	m.counters = map[string]uint64{}
	m.hists = map[string]*hdrhistogram.Histogram{}
	return d
}

func (m *Metrics) Reset() {
	m.mu.Lock()
	m.counters = map[string]uint64{}
	m.gauges = map[string]float64{}
	m.hists = map[string]*hdrhistogram.Histogram{}
	m.mu.Unlock()
}
