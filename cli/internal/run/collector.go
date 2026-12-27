package run

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"maps"
	"net/http"
	"slices"
	"sync"
	"sync/atomic"
	"time"

	"github.com/HdrHistogram/hdrhistogram-go"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
)

const (
	histMaxNs   = 60_000_000_000
	histSigFigs = 3
	callTimeout = 50 * time.Millisecond // database gauges: a slow query keeps the last values
	// drainTimeout bounds /admin/metrics/drain. The replica zeroes its counters before it replies, so a reply
	// that arrives after the deadline loses those counts for good: this must be generous, unlike callTimeout.
	// A replica that hangs costs a tick this long (the tick loop catches up) and keeps its last gauges.
	drainTimeout = time.Second
	maxDrainBody = 4 << 20
)

type CollectorConfig struct {
	BuyersBox string
	BotsBox   string
	BotBuyers map[uint32]bool
	Checkouts []string // base URLs of the checkout replicas
	Drains    []string // job and gate metrics endpoints
	// ListCheckouts, when set, lists the replicas again at every tick (Kubernetes); an error keeps the last list.
	ListCheckouts func(ctx context.Context) ([]string, error)
	BucketNs      uint64
	HTTP          *http.Client
	// DBGauges reads the database gauges; nil means none. A slow call never blocks a tick.
	DBGauges func(ctx context.Context) (map[string]float64, error)
	// KubeMetrics reads a workload snapshot and restart deltas from the Kubernetes target.
	KubeMetrics func(ctx context.Context) (KubeMetrics, error)
}

type KubeMetrics struct {
	Gauges   map[string]float64
	Counters map[string]uint64
}

// Collector turns the traffic generator's observations and the services' drained metrics into the
// engine's buckets. Counters and histograms appear in a bucket only if touched in it; gauges carry forward.
type Collector struct {
	cfg          CollectorConfig
	gaugeTimeout time.Duration

	mu         sync.Mutex // guards everything below
	counters   map[string]uint64
	latency    *hdrhistogram.Histogram
	completed  uint64
	last       uint64 // end of the last closed bucket
	buckets    []engine.BucketSnapshot
	checkouts  []string                      // the replicas drained at the last tick
	replica    map[string]map[string]float64 // last gauges per checkout replica URL
	dbGauges   map[string]float64
	kubeGauges map[string]float64

	dbBusy   atomic.Bool
	dbWG     sync.WaitGroup
	kubeBusy atomic.Bool
	kubeWG   sync.WaitGroup
}

func NewCollector(cfg CollectorConfig) *Collector {
	return &Collector{
		cfg: cfg, gaugeTimeout: callTimeout, counters: map[string]uint64{},
		latency: newHist(), checkouts: cfg.Checkouts, replica: map[string]map[string]float64{}, dbGauges: map[string]float64{},
	}
}

func newHist() *hdrhistogram.Histogram { return hdrhistogram.New(1, histMaxNs, histSigFigs) }

func record(h *hdrhistogram.Histogram, ns int64) { _ = h.RecordValue(min(max(ns, 1), histMaxNs)) } // clamped: cannot fail

// Observe records one completed request, in the bucket that is open when it completes.
func (c *Collector) Observe(e engine.LedgerEntry) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.completed++
	if e.Outcome == engine.OutcomeQueued {
		return // the buyer is waiting for an outcome; the gate reports queue depth
	}
	box, outcome := c.cfg.BuyersBox, e.Outcome
	if c.cfg.BotBuyers[e.Buyer] {
		box = c.cfg.BotsBox
	} else {
		record(c.latency, int64(e.DoneNs)-int64(e.IntendedNs)) //nolint:gosec // schedule nanoseconds are at most 2^53-1
	}
	if outcome == engine.OutcomeNotDrawn {
		outcome = "not_selected"
	}
	c.counters[flashsale.MetricID("requests_total", "box", box, "outcome", outcome)]++
}

// Completed is the number of requests observed so far.
func (c *Collector) Completed() uint64 {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.completed
}

// Add records a counter sourced from a stack component outside the service drains.
func (c *Collector) Add(id string, n uint64) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.counters[id] += n
}

// Buckets returns the buckets closed so far.
func (c *Collector) Buckets() []engine.BucketSnapshot {
	c.mu.Lock()
	defer c.mu.Unlock()
	return append([]engine.BucketSnapshot(nil), c.buckets...)
}

// Wait joins metric queries that outlived their ticks.
func (c *Collector) Wait() {
	c.dbWG.Wait()
	c.kubeWG.Wait()
}

type drained struct {
	Counters   map[string]uint64  `json:"counters"`
	Gauges     map[string]float64 `json:"gauges"`
	Histograms map[string]string  `json:"histograms"`
}

func (c *Collector) drain(ctx context.Context, base string) (drained, error) {
	ctx, cancel := context.WithTimeout(ctx, drainTimeout)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, base+"/admin/metrics/drain", nil)
	if err != nil {
		return drained{}, err
	}
	resp, err := c.cfg.HTTP.Do(req)
	if err != nil {
		return drained{}, err
	}
	defer func() { _ = resp.Body.Close() }()
	if resp.StatusCode != http.StatusOK {
		return drained{}, fmt.Errorf("drain %s: status %d", base, resp.StatusCode)
	}
	var d drained
	if err := json.NewDecoder(io.LimitReader(resp.Body, maxDrainBody)).Decode(&d); err != nil {
		return drained{}, fmt.Errorf("drain %s: %w", base, err)
	}
	return d, nil
}

// Tick closes the bucket [last, endNs) and returns it; ok is false when endNs does not advance the clock.
func (c *Collector) Tick(ctx context.Context, endNs uint64) (b engine.BucketSnapshot, ok bool) {
	c.mu.Lock()
	start, checkouts := c.last, c.checkouts
	c.mu.Unlock()
	if endNs <= start {
		return b, false
	}
	if c.cfg.ListCheckouts != nil {
		lctx, cancel := context.WithTimeout(ctx, drainTimeout)
		if l, err := c.cfg.ListCheckouts(lctx); err == nil {
			checkouts = l
		}
		cancel()
	}

	drains := append(slices.Clone(checkouts), c.cfg.Drains...)
	results := make([]drained, len(drains))
	failed := make([]bool, len(drains))
	var wg sync.WaitGroup
	for i, u := range drains {
		wg.Go(func() {
			var err error
			if results[i], err = c.drain(ctx, u); err != nil {
				failed[i] = true // a replica that does not answer keeps its last gauges
			}
		})
	}
	wg.Wait()
	var kubeTick sync.WaitGroup
	if c.cfg.KubeMetrics != nil {
		kubeTick.Go(func() { c.fetchKubeMetrics(ctx) })
	}
	db := c.fetchDBGauges(ctx)
	kubeTick.Wait()

	c.mu.Lock()
	defer c.mu.Unlock()
	b = engine.BucketSnapshot{StartNs: start, EndNs: endNs, Counters: map[string]uint64{}, Gauges: map[string]float64{}, Histograms: map[string]engine.HistSummary{}}
	for id, n := range c.counters {
		if n > 0 {
			b.Counters[id] = n
		}
	}
	c.counters = map[string]uint64{}
	hists := map[string]*hdrhistogram.Histogram{}
	if c.latency.TotalCount() > 0 {
		hists[flashsale.MetricID("latency_ns", "box", c.cfg.BuyersBox)] = c.latency
		c.latency = newHist()
	}
	for i, d := range results {
		if failed[i] {
			continue
		}
		for id, n := range d.Counters {
			if n > 0 {
				b.Counters[id] += n
			}
		}
		u := drains[i]
		if c.replica[u] == nil {
			c.replica[u] = map[string]float64{}
		}
		maps.Copy(c.replica[u], d.Gauges) // a gauge the replica did not report keeps its value
		for id, enc := range d.Histograms {
			raw, err := base64.StdEncoding.DecodeString(enc)
			if err != nil {
				continue
			}
			h, err := hdrhistogram.Decode(raw)
			if err != nil || h.TotalCount() == 0 {
				continue
			}
			if hists[id] == nil {
				hists[id] = newHist()
			}
			hists[id].Merge(h)
		}
	}
	for id, h := range hists {
		b.Histograms[id] = Summary(h)
	}
	// shortcut: metrics of a deleted pod since its last drain are lost; add a preStop drain push if it matters
	maps.DeleteFunc(c.replica, func(u string, _ map[string]float64) bool { return !slices.Contains(drains, u) })
	for _, g := range c.replica { // the replicas' gauges add up (queue_depth)
		for id, v := range g {
			b.Gauges[id] += v
		}
	}
	maps.Copy(b.Gauges, db)
	maps.Copy(b.Gauges, c.kubeGauges)
	c.last, c.checkouts = endNs, checkouts
	c.buckets = append(c.buckets, b)
	return b, true
}

func pct(h *hdrhistogram.Histogram, q float64) uint64 { return uint64(h.ValueAtQuantile(q)) } //nolint:gosec // values are not negative

// Summary is the count, p50, p95, p99 and max of h.
func Summary(h *hdrhistogram.Histogram) engine.HistSummary {
	return engine.HistSummary{Count: uint64(h.TotalCount()), P50Ns: pct(h, 50), P95Ns: pct(h, 95), P99Ns: pct(h, 99), MaxNs: uint64(h.Max())} //nolint:gosec // counts and values are not negative
}

// fetchDBGauges asks the database for its gauges, waiting at most gaugeTimeout. The collector never cancels the
// query: a slow one keeps running, the tick uses the last values, and no second query starts until it ends.
// (Execute bounds it at 5 s on a connection of its own, so a timeout never drops the run's advisory lock.)
func (c *Collector) fetchDBGauges(ctx context.Context) map[string]float64 {
	snapshot := func() map[string]float64 {
		c.mu.Lock()
		defer c.mu.Unlock()
		return maps.Clone(c.dbGauges)
	}
	if c.cfg.DBGauges == nil || !c.dbBusy.CompareAndSwap(false, true) {
		return snapshot()
	}
	done := make(chan struct{})
	c.dbWG.Go(func() {
		defer c.dbBusy.Store(false)
		defer close(done)
		g, err := c.cfg.DBGauges(context.WithoutCancel(ctx))
		if err != nil {
			return
		}
		c.mu.Lock()
		c.dbGauges = g
		c.mu.Unlock()
	})
	select {
	case <-done:
	case <-time.After(c.gaugeTimeout):
	case <-ctx.Done():
	}
	return snapshot()
}
