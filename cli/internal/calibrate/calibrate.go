// Package calibrate measures the real costs a calibration profile (P7) records: how long Postgres takes for the
// checkout's conditional update and for a row lock held through a transaction, what fakepay adds to a call, and what
// one HTTP hop through the stack costs.
package calibrate

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"net/http"
	"sync"
	"sync/atomic"
	"time"

	"github.com/HdrHistogram/hdrhistogram-go"
	"github.com/jackc/pgx/v5/pgxpool"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
)

const (
	sku         = "__calibrate__"
	bigStock    = 1<<53 - 1
	histMaxNs   = 60_000_000_000
	cleanupMax  = 10 * time.Second
	fakepayBody = `{"latency":{"kind":"constant","ns":0},"fail_prob":0,"error_prob":0,"unknown_outcome_prob":0,"rate_limit_per_s":0,"capture":{"kind":"immediate"},"pending":{"kind":"off"},"webhooks":{"kind":"off"},"webhook_url":""}`
)

// Measurement is one benchmark's result.
type Measurement = engine.Measurement

func checkArgs(concurrency, ops int) error {
	if concurrency < 1 || ops < concurrency {
		return errors.New("calibrate: need 1 ≤ concurrency ≤ ops")
	}
	return nil
}

func newHist() *hdrhistogram.Histogram { return hdrhistogram.New(1, histMaxNs, 3) }

func record(h *hdrhistogram.Histogram, d time.Duration) {
	_ = h.RecordValue(min(max(d.Nanoseconds(), 1), histMaxNs)) // clamped: cannot fail
}

func measurement(metric string, concurrency int, h *hdrhistogram.Histogram, wall time.Duration) Measurement {
	return Measurement{Component: "postgres", Metric: metric, Concurrency: concurrency, Latency: realrun.Summary(h),
		OpsPerSec: float64(h.TotalCount()) / max(wall.Seconds(), 1e-9)}
}

// ConditionalUpdate times the checkout's stock decrement, `ops` times over `concurrency` workers.
func ConditionalUpdate(ctx context.Context, pool *pgxpool.Pool, concurrency, ops int) (Measurement, error) {
	return bench(ctx, pool, "conditional_update_ns", concurrency, ops, func(ctx context.Context, c *pgxpool.Conn, h *hdrhistogram.Histogram) error {
		t0 := time.Now()
		tag, err := c.Exec(ctx, "UPDATE skus SET stock = stock - 1 WHERE id = $1 AND stock > 0", sku)
		if err != nil {
			return err
		}
		if tag.RowsAffected() != 1 {
			return errors.New("calibrate: the benchmark sku is gone")
		}
		record(h, time.Since(t0))
		return nil
	})
}

// LockHold times how long a row lock is held: from the SELECT … FOR UPDATE returning to the COMMIT returning.
func LockHold(ctx context.Context, pool *pgxpool.Pool, concurrency, ops int) (Measurement, error) {
	return bench(ctx, pool, "lock_hold_ns", concurrency, ops, func(ctx context.Context, c *pgxpool.Conn, h *hdrhistogram.Histogram) error {
		tx, err := c.Begin(ctx)
		if err != nil {
			return err
		}
		defer func() { _ = tx.Rollback(context.WithoutCancel(ctx)) }() // a no-op after Commit
		var stock int64
		if err := tx.QueryRow(ctx, "SELECT stock FROM skus WHERE id = $1 FOR UPDATE", sku).Scan(&stock); err != nil {
			return err
		}
		t0 := time.Now()
		if _, err := tx.Exec(ctx, "UPDATE skus SET stock = stock - 1 WHERE id = $1", sku); err != nil {
			return err
		}
		if err := tx.Commit(ctx); err != nil {
			return err
		}
		record(h, time.Since(t0))
		return nil
	})
}

// WithStackLock protects work on the stack, including any cleanup done by the callback.
func WithStackLock(ctx context.Context, pool *pgxpool.Pool, fn func(context.Context) error) error {
	return withStackLock(ctx, pool, func(ctx context.Context, _ *pgxpool.Conn) error {
		return fn(ctx)
	})
}

func withStackLock(ctx context.Context, pool *pgxpool.Pool, fn func(context.Context, *pgxpool.Conn) error) (err error) {
	guard, err := pool.Acquire(ctx)
	if err != nil {
		return err
	}
	defer guard.Release()
	var locked bool
	if err := guard.QueryRow(ctx, "SELECT pg_try_advisory_lock($1)", realrun.AdvisoryLockID).Scan(&locked); err != nil {
		// An interrupted query may have acquired the lock before its response arrived.
		cctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), cleanupMax)
		defer cancel()
		_ = guard.Hijack().Close(cctx)
		return fmt.Errorf("lock the stack: %w", err)
	}
	if !locked {
		return realrun.ErrBusy
	}
	defer func() {
		cctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), cleanupMax)
		defer cancel()
		var unlocked bool
		uerr := guard.QueryRow(cctx, "SELECT pg_advisory_unlock($1)", realrun.AdvisoryLockID).Scan(&unlocked)
		if uerr != nil || !unlocked {
			_ = guard.Hijack().Close(cctx) // closing the session releases the lock; the pool must not reuse it
		}
		err = errors.Join(err, uerr)
	}()
	return fn(ctx, guard)
}

// bench runs ops across the pooled workers while the stack lock protects the benchmark SKU.
func bench(ctx context.Context, pool *pgxpool.Pool, metric string, concurrency, ops int, op func(context.Context, *pgxpool.Conn, *hdrhistogram.Histogram) error) (m Measurement, err error) {
	if err := checkArgs(concurrency, ops); err != nil {
		return Measurement{}, err
	}
	if int(pool.Config().MaxConns) < concurrency+1 {
		return Measurement{}, fmt.Errorf("calibrate: the pool needs at least %d connections (workers + the lock)", concurrency+1)
	}
	err = withStackLock(ctx, pool, func(ctx context.Context, guard *pgxpool.Conn) error {
		var workerErr error
		m, workerErr = benchSKU(ctx, pool, guard, metric, concurrency, ops, op)
		return workerErr
	})
	return m, err
}

func benchSKU(ctx context.Context, pool *pgxpool.Pool, guard *pgxpool.Conn, metric string, concurrency, ops int, op func(context.Context, *pgxpool.Conn, *hdrhistogram.Histogram) error) (m Measurement, err error) {
	defer func() {
		cctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), cleanupMax)
		defer cancel()
		_, derr := guard.Exec(cctx, "DELETE FROM skus WHERE id = $1", sku)
		err = errors.Join(err, derr)
	}()
	if _, err := guard.Exec(ctx, "INSERT INTO skus (id, stock, stock_initial) VALUES ($1, $2, $2) ON CONFLICT (id) DO UPDATE SET stock = EXCLUDED.stock, stock_initial = EXCLUDED.stock", sku, int64(bigStock)); err != nil {
		return Measurement{}, err
	}

	var (
		next     atomic.Int64
		mu       sync.Mutex
		wg       sync.WaitGroup
		firstErr error
		all      = newHist()
	)
	wctx, cancel := context.WithCancel(ctx)
	defer cancel()
	start := time.Now()
	for range concurrency {
		wg.Go(func() {
			h := newHist()
			defer func() { mu.Lock(); all.Merge(h); mu.Unlock() }()
			c, err := pool.Acquire(wctx)
			if err == nil {
				defer c.Release()
				for next.Add(1) <= int64(ops) && err == nil {
					err = op(wctx, c, h)
				}
			}
			if err != nil {
				mu.Lock()
				if firstErr == nil {
					firstErr = err
					cancel()
				}
				mu.Unlock()
			}
		})
	}
	wg.Wait()
	wall := time.Since(start)
	if firstErr != nil {
		return Measurement{}, firstErr
	}
	return measurement(metric, concurrency, all, wall), nil
}

// FakepayOverhead measures what a call to fakepay costs with every behaviour knob off (POST /admin/config merges,
// so the neutral body names every field, including capture and webhook_url). It reads the stored
// config, posts a neutral one, sends `ops` payments one after the other and posts the stored config back
// (also on error). Call through WithStackLock when measuring a live stack.
func FakepayOverhead(ctx context.Context, c *http.Client, base string, ops int) (m Measurement, err error) {
	if ops < 1 {
		return Measurement{}, errors.New("calibrate: need ops ≥ 1")
	}
	saved, err := do(ctx, c, http.MethodGet, base+"/admin/config", "", nil)
	if err != nil {
		return Measurement{}, err
	}
	defer func() { // the saved body is exactly what POST /admin/config accepts
		cctx, cancel := context.WithTimeout(context.WithoutCancel(ctx), cleanupMax)
		defer cancel()
		_, rerr := do(cctx, c, http.MethodPost, base+"/admin/config", "", saved)
		err = errors.Join(err, rerr)
	}()
	if _, err := do(ctx, c, http.MethodPost, base+"/admin/config", "", []byte(fakepayBody)); err != nil {
		return Measurement{}, err
	}
	h := newHist()
	start := time.Now()
	for n := range ops {
		body := fmt.Sprintf(`{"order":%d,"buyer":1,"amount":1}`, n+1)
		t0 := time.Now()
		if _, err := do(ctx, c, http.MethodPost, base+"/v1/payments", fmt.Sprintf("calib-%d-%d", start.UnixNano(), n), []byte(body)); err != nil {
			return Measurement{}, err
		}
		record(h, time.Since(t0))
	}
	m = measurement("overhead_ns", 1, h, time.Since(start))
	m.Component = "fakepay"
	return m, nil
}

// LBHops counts the HTTP hops a request to the stack's first load balancer crosses to reach a checkout: the client's
// entry plus each load balancer on the way, as the model counts them. 0: the path meets another kind of box first,
// or the design has a gateway or service mesh (on k8s the entry port is the gateway, and a mesh adds a proxy hop on
// the way to the checkout, so the measured round trip would cross hops this count misses).
func LBHops(d flashsale.Design) int {
	lbs := d.IDsOfKind("load_balancer")
	if len(lbs) == 0 || len(d.IDsOfKind("gateway")) > 0 || len(d.IDsOfKind("service_mesh")) > 0 {
		return 0
	}
	id, hops := lbs[0], 1
	for range d.Boxes { // bounds a looping design
		b, ok := d.Box(id)
		switch {
		case !ok:
			return 0
		case b.Kind == "checkout":
			return hops
		case b.Kind != "load_balancer":
			return 0
		}
		id, hops = d.HTTPNext(id), hops+1
	}
	return 0
}

// HTTPHop measures the network cost of one HTTP hop: `ops` sequential GET /healthz through `base` (the load balancer),
// which the checkout answers without database work, each round trip divided by the `hops` it crossed (LBHops).
// shortcut: one hop's cost is the path's average, so a host-to-container hop and a container-to-container hop
// count the same; upgrade if the model ever charges hop kinds differently.
func HTTPHop(ctx context.Context, c *http.Client, base string, hops, ops int) (Measurement, error) {
	if hops < 1 || ops < 1 {
		return Measurement{}, errors.New("calibrate: need hops ≥ 1 and ops ≥ 1")
	}
	h := newHist()
	start := time.Now()
	for range ops {
		t0 := time.Now()
		if _, err := do(ctx, c, http.MethodGet, base+"/healthz", "", nil); err != nil {
			return Measurement{}, err
		}
		record(h, time.Since(t0)/time.Duration(hops))
	}
	m := measurement("hop_ns", 1, h, time.Since(start))
	m.Component = "http"
	return m, nil
}

// do sends one request and returns the body of a 2xx answer.
func do(ctx context.Context, c *http.Client, method, url, key string, body []byte) ([]byte, error) {
	req, err := http.NewRequestWithContext(ctx, method, url, bytes.NewReader(body))
	if err != nil {
		return nil, err
	}
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	if key != "" {
		req.Header.Set("Idempotency-Key", key)
	}
	resp, err := c.Do(req)
	if err != nil {
		return nil, err
	}
	defer func() { _ = resp.Body.Close() }()
	out, err := io.ReadAll(io.LimitReader(resp.Body, 1<<20))
	if err != nil {
		return nil, err
	}
	if resp.StatusCode/100 != 2 {
		return nil, fmt.Errorf("%s %s: status %d", method, url, resp.StatusCode)
	}
	return out, nil
}
