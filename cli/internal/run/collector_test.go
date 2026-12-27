package run

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"reflect"
	"sync"
	"testing"
	"time"

	"github.com/HdrHistogram/hdrhistogram-go"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
)

const bucketNs = 100_000_000

// drainServer is a fake checkout replica: every POST /admin/metrics/drain answers the next queued body.
type drainServer struct {
	*httptest.Server
	mu    sync.Mutex
	queue []string
	delay time.Duration // before each reply; the server has already taken the counters by then
}

func newDrainServer(t *testing.T) *drainServer {
	t.Helper()
	d := &drainServer{}
	d.Server = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodPost || r.URL.Path != "/admin/metrics/drain" {
			http.NotFound(w, r)
			return
		}
		d.mu.Lock()
		body := `{"counters":{},"gauges":{},"histograms":{}}`
		if len(d.queue) > 0 {
			body, d.queue = d.queue[0], d.queue[1:]
		}
		delay := d.delay
		d.mu.Unlock()
		time.Sleep(delay)
		_, _ = w.Write([]byte(body))
	}))
	t.Cleanup(d.Close)
	return d
}

func (d *drainServer) push(body string) {
	d.mu.Lock()
	d.queue = append(d.queue, body)
	d.mu.Unlock()
}

func encodeHist(t *testing.T, vals ...int64) string {
	t.Helper()
	h := hdrhistogram.New(1, 60_000_000_000, 3)
	for _, v := range vals {
		_ = h.RecordValue(v)
	}
	b, err := h.Encode(hdrhistogram.V2CompressedEncodingCookieBase)
	if err != nil {
		t.Fatal(err)
	}
	return base64.StdEncoding.EncodeToString(b)
}

func newTestCollector(urls []string, db func(context.Context) (map[string]float64, error)) *Collector {
	return NewCollector(CollectorConfig{BuyersBox: "buyers", Checkouts: urls, BucketNs: bucketNs, HTTP: http.DefaultClient, DBGauges: db})
}

func TestBucketsTileTheRun(t *testing.T) {
	d := newDrainServer(t)
	c := newTestCollector([]string{d.URL}, nil)
	for k := uint64(1); k <= 4; k++ {
		c.Tick(t.Context(), k*bucketNs)
	}
	c.Tick(t.Context(), 4*bucketNs+30_000_000) // the final, partial bucket ends at the run end
	b := c.Buckets()
	if len(b) != 5 {
		t.Fatalf("%d buckets", len(b))
	}
	for k, bk := range b {
		if bk.StartNs != uint64(k)*bucketNs {
			t.Errorf("bucket %d starts at %d", k, bk.StartNs)
		}
		if k > 0 && bk.StartNs != b[k-1].EndNs {
			t.Errorf("bucket %d is not contiguous with %d", k, k-1)
		}
	}
	if b[4].EndNs != 4*bucketNs+30_000_000 {
		t.Errorf("last bucket ends at %d", b[4].EndNs)
	}
	if _, ok := c.Tick(t.Context(), 4*bucketNs+30_000_000); ok {
		t.Error("an empty tick closed a bucket")
	}
}

func TestCountersWhenTouchedGaugesCarry(t *testing.T) {
	d := newDrainServer(t)
	d.push(`{"counters":{"requests_total{box=\"checkout\",outcome=\"ok\"}":3},"gauges":{"queue_depth{box=\"checkout\"}":4},"histograms":{}}`)
	db := func(context.Context) (map[string]float64, error) {
		return map[string]float64{`stock_remaining{sku="s"}`: 7}, nil
	}
	c := newTestCollector([]string{d.URL}, db)
	c.Observe(engine.LedgerEntry{Outcome: "ok", IntendedNs: 1000, DoneNs: 5000})
	c.Observe(engine.LedgerEntry{Outcome: "sold_out", IntendedNs: 1000, DoneNs: 3000})
	b1, _ := c.Tick(t.Context(), bucketNs)
	b2, _ := c.Tick(t.Context(), 2*bucketNs)
	if b1.Counters[`requests_total{box="checkout",outcome="ok"}`] != 3 ||
		b1.Counters[`requests_total{box="buyers",outcome="ok"}`] != 1 || b1.Counters[`requests_total{box="buyers",outcome="sold_out"}`] != 1 {
		t.Errorf("bucket 1 counters: %v", b1.Counters)
	}
	if h := b1.Histograms[`latency_ns{box="buyers"}`]; h.Count != 2 || h.MaxNs < 4000 || h.MaxNs > 4010 {
		t.Errorf("latency: %+v", h)
	}
	if len(b2.Counters) != 0 || len(b2.Histograms) != 0 {
		t.Errorf("untouched metrics appeared: %v %v", b2.Counters, b2.Histograms)
	}
	for i, b := range []engine.BucketSnapshot{b1, b2} {
		if b.Gauges[`queue_depth{box="checkout"}`] != 4 || b.Gauges[`stock_remaining{sku="s"}`] != 7 {
			t.Errorf("bucket %d gauges: %v", i+1, b.Gauges)
		}
	}
	if c.Completed() != 2 {
		t.Errorf("completed = %d", c.Completed())
	}
}

func TestDBGaugesTimeoutKeepsLastValues(t *testing.T) {
	var calls int
	release := make(chan struct{})
	db := func(ctx context.Context) (map[string]float64, error) {
		calls++
		if calls == 1 {
			return map[string]float64{"g": 1}, nil
		}
		select {
		case <-release:
		case <-ctx.Done():
		}
		return map[string]float64{"g": 99}, nil
	}
	c := newTestCollector(nil, db)
	c.gaugeTimeout = 20 * time.Millisecond
	c.Tick(t.Context(), bucketNs)
	b, _ := c.Tick(t.Context(), 2*bucketNs) // the query hangs: the last values stay
	if b.Gauges["g"] != 1 {
		t.Errorf("gauge = %v, want the carried 1", b.Gauges["g"])
	}
	close(release)
	c.Wait()
}

func TestHistogramsMergeAcrossReplicas(t *testing.T) {
	a, b := newDrainServer(t), newDrainServer(t)
	va, vb := []int64{1000, 2000, 3000, 4000}, []int64{5000, 9_000_000, 12_000_000}
	key := `pool_wait_ns{box="checkout"}`
	mk := func(vals []int64) string {
		j, _ := json.Marshal(map[string]any{"counters": map[string]uint64{}, "gauges": map[string]float64{}, "histograms": map[string]string{key: encodeHist(t, vals...)}})
		return string(j)
	}
	a.push(mk(va))
	b.push(mk(vb))
	c := newTestCollector([]string{a.URL, b.URL}, nil)
	bk, _ := c.Tick(t.Context(), bucketNs)
	union := hdrhistogram.New(1, 60_000_000_000, 3)
	for _, v := range append(va, vb...) {
		_ = union.RecordValue(v)
	}
	want := engine.HistSummary{Count: uint64(union.TotalCount()), P50Ns: pct(union, 50), P95Ns: pct(union, 95), P99Ns: pct(union, 99), MaxNs: uint64(union.Max())} //nolint:gosec // not negative
	if got := bk.Histograms[key]; got != want {
		t.Errorf("merged %+v, want %+v", got, want)
	}
}

// The replica zeroes its counters before it replies, so a slow reply (a loaded machine, a GC pause) must still
// be waited for: the 50 ms gauge timeout would lose the counts.
func TestSlowDrainReplyKeepsItsCounters(t *testing.T) {
	d := newDrainServer(t)
	d.delay = 200 * time.Millisecond
	d.push(`{"counters":{"orders_confirmed_total{box=\"checkout\"}":7},"gauges":{},"histograms":{}}`)
	c := newTestCollector([]string{d.URL}, nil)
	b, _ := c.Tick(t.Context(), bucketNs)
	if got := b.Counters[`orders_confirmed_total{box="checkout"}`]; got != 7 {
		t.Fatalf("counters %v: a reply after 200 ms was dropped", b.Counters)
	}
}

func TestDrainFailureKeepsReplicaGauges(t *testing.T) {
	d := newDrainServer(t)
	d.push(`{"counters":{},"gauges":{"queue_depth{box=\"checkout\"}":5},"histograms":{}}`)
	c := newTestCollector([]string{d.URL}, nil)
	c.Tick(t.Context(), bucketNs)
	d.Close()
	b, _ := c.Tick(t.Context(), 2*bucketNs)
	if b.Gauges[`queue_depth{box="checkout"}`] != 5 {
		t.Errorf("gauges after a failed drain: %v", b.Gauges)
	}
}

// The expected values are the hand-written Go form of testdata/real/real-run-input.json.
func TestRealRunInputMatchesFixture(t *testing.T) {
	raw, err := os.ReadFile("../../../testdata/real/real-run-input.json")
	if err != nil {
		t.Fatal(err)
	}
	var fixture struct {
		Request engine.RunRequest `json:"request"`
	}
	if err := json.Unmarshal(raw, &fixture); err != nil {
		t.Fatal(err)
	}
	u := func(v uint64) *uint64 { return &v }
	i := func(v int64) *int64 { return &v }
	ok := func(req uint64, buyer uint32, kind string, intended, sent, done uint64, order uint64) engine.LedgerEntry {
		return engine.LedgerEntry{Req: req, Buyer: buyer, Kind: kind, Key: fmt.Sprintf("b%d-i0", buyer), IntendedNs: intended, SentNs: sent, DoneNs: done,
			Outcome: "ok", Status: 200, Order: u(order)}
	}
	sold := func(req uint64, buyer uint32, intended, sent, done uint64) engine.LedgerEntry {
		return engine.LedgerEntry{Req: req, Buyer: buyer, Kind: "first", Key: fmt.Sprintf("b%d-i0", buyer), IntendedNs: intended, SentNs: sent, DoneNs: done,
			Outcome: "sold_out", Status: 409, Code: "sold_out"}
	}
	order := func(id uint64, buyer uint32, readStock, wroteStock int64, readNs, wroteNs, created, confirmed uint64) engine.OrderRow {
		return engine.OrderRow{ID: id, Req: id, Buyer: buyer, SKU: "sku-0", Qty: 1, Key: fmt.Sprintf("b%d-i0", buyer), Status: "confirmed",
			ReadStock: i(readStock), WroteStock: i(wroteStock), ReadNs: u(readNs), WroteNs: u(wroteNs), CreatedNs: created, ConfirmedNs: u(confirmed),
			Payment: fmt.Sprintf("pay_%d", id)}
	}
	pay := func(id uint64, order uint64, buyer uint32, created uint64) engine.PaymentRecord {
		return engine.PaymentRecord{ID: fmt.Sprintf("pay_%d", id), Order: order, Buyer: buyer, Key: fmt.Sprintf("b%d-i0", buyer), Status: "captured", CreatedNs: created}
	}
	refunded := pay(5, 1, 0, 5_100_000)
	refunded.Status = "refunded"
	in := engine.RealRunInput{
		Request:    fixture.Request,
		DurationNs: 10_000_000_000,
		Buckets: []engine.BucketSnapshot{{StartNs: 0, EndNs: 10_000_000_000,
			Counters: map[string]uint64{`requests_total{box="checkout",outcome="ok"}`: 3, `requests_total{box="checkout",outcome="sold_out"}`: 2},
			Gauges:   map[string]float64{}, Histograms: map[string]engine.HistSummary{}}},
		Ledger: []engine.LedgerEntry{
			ok(1, 0, "first", 500_000, 501_000, 5_500_000, 1), ok(2, 1, "first", 600_000, 601_000, 5_600_000, 2),
			ok(3, 1, "double_click", 2_000_000, 2_001_000, 7_000_000, 3),
			{Req: 4, Buyer: 2, Kind: engine.KindPoll, Key: "b2-i0", IntendedNs: 3_000_000, SentNs: 3_001_000, DoneNs: 4_000_000,
				Outcome: engine.OutcomeQueued, Status: 202},
			sold(5, 2, 5_000_000, 5_001_000, 10_000_000), sold(6, 3, 6_000_000, 6_001_000, 11_000_000),
		},
		DB: engine.DbSnapshot{
			SKUs: []engine.SkuRow{{ID: "sku-0", StockInitial: 2, Stock: 0, Cache: i(1)}},
			Orders: []engine.OrderRow{
				order(1, 0, 2, 1, 1_000_000, 1_500_000, 900_000, 2_000_000),
				order(2, 1, 2, 1, 1_100_000, 1_600_000, 950_000, 2_100_000),
				order(3, 1, 1, 0, 3_000_000, 3_500_000, 2_900_000, 4_000_000),
			},
		},
		Payments: []engine.PaymentRecord{pay(1, 1, 0, 1_800_000), pay(2, 2, 1, 1_900_000), pay(3, 3, 1, 3_800_000), pay(4, 99, 2, 5_000_000), refunded},
	}
	in.DB.Orders[2].Req, in.Ledger[2].Req = 3, 3
	got, err := json.Marshal(in)
	if err != nil {
		t.Fatal(err)
	}
	var g, w any
	if json.Unmarshal(got, &g) != nil || json.Unmarshal(raw, &w) != nil {
		t.Fatal("bad JSON")
	}
	if !reflect.DeepEqual(g, w) {
		t.Errorf("Go values and the fixture differ:\n got %s\nwant %s", got, raw)
	}
}

const (
	okID    = `requests_total{box="checkout",outcome="ok"}`
	depthID = `queue_depth{box="checkout"}`
)

// replicaServer answers every drain with one ok request and a queue depth of 2.
func replicaServer(t *testing.T) *httptest.Server {
	t.Helper()
	s := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		_, _ = fmt.Fprintf(w, `{"counters":{%q:1},"gauges":{%q:2},"histograms":{}}`, okID, depthID)
	}))
	t.Cleanup(s.Close)
	return s
}

// listCollector ticks n buckets; tick k (from 1) sees list(k) as the replica set. before runs ahead of each tick.
func listCollector(t *testing.T, initial []string, list func(k int) ([]string, error), n int, before func(k int)) (oks []uint64, depths []float64) {
	t.Helper()
	k := 0
	c := NewCollector(CollectorConfig{BuyersBox: "buyers", Checkouts: initial, BucketNs: bucketNs, HTTP: http.DefaultClient,
		ListCheckouts: func(context.Context) ([]string, error) { return list(k) }})
	for k = 1; k <= n; k++ {
		if before != nil {
			before(k)
		}
		b, ok := c.Tick(t.Context(), uint64(k)*bucketNs) //nolint:gosec // small
		if !ok {
			t.Fatalf("tick %d did not close a bucket", k)
		}
		oks, depths = append(oks, b.Counters[okID]), append(depths, b.Gauges[depthID])
	}
	return oks, depths
}

func TestCollectorFollowsReplicaChanges(t *testing.T) {
	a, b := replicaServer(t), replicaServer(t)
	sets := [][]string{{a.URL}, {a.URL}, {a.URL, b.URL}, {a.URL, b.URL}, {b.URL}}
	oks, depths := listCollector(t, []string{a.URL}, func(k int) ([]string, error) { return sets[k-1], nil }, 5, func(k int) {
		if k == 5 {
			a.Close() // the pod is gone: nothing drains it any more
		}
	})
	if want := []uint64{1, 1, 2, 2, 1}; !reflect.DeepEqual(oks, want) {
		t.Errorf("ok counts %v, want %v", oks, want)
	}
	if want := []float64{2, 2, 4, 4, 2}; !reflect.DeepEqual(depths, want) {
		t.Errorf("queue depths %v, want %v", depths, want)
	}
}

func TestCollectorListErrorKeepsLastSet(t *testing.T) {
	a, b := replicaServer(t), replicaServer(t)
	oks, _ := listCollector(t, []string{a.URL}, func(k int) ([]string, error) {
		switch k {
		case 1:
			return []string{a.URL}, nil
		case 3:
			return nil, fmt.Errorf("api server unreachable")
		case 4:
			return []string{b.URL}, nil
		}
		return []string{a.URL, b.URL}, nil
	}, 4, nil)
	if want := []uint64{1, 2, 2, 1}; !reflect.DeepEqual(oks, want) {
		t.Errorf("ok counts %v, want %v", oks, want)
	}
}
