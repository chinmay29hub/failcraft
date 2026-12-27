package run

import (
	"context"
	"crypto/rand"
	"encoding/json"
	"fmt"
	"strconv"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
)

type JobEndpoint struct {
	Name string
	URL  string
}

type AsyncStores struct {
	Layout         flashsale.Layout
	Buckets        int
	Valkey         *flashsale.Valkey // Valkey or Redis
	KV             flashsale.StockKV // Memcached or DynamoDB Local
	ValkeyLagMS    uint32
	ValkeyJitterMS uint32
	Rabbit         *flashsale.RabbitAdmin
	Broker         flashsale.QueueGauges // Kafka, NATS, Redis Streams or SQS; nil with RabbitMQ
	Queue          string
	QueueBox       string
	DeadLetter     bool
	RelayBox       string
	Pooler         *flashsale.PgBouncerAdmin
	PoolerBox      string
	CDC            *CDC // a Debezium relay instead of the polling one
}

// kv is the stock store a run resets and reads, nil without one.
func (s *AsyncStores) kv() flashsale.StockKV {
	if s.Valkey != nil {
		return s.Valkey
	}
	return s.KV
}

type asyncScenario struct {
	PaymentWindowMS uint32 `json:"payment_window_ms"`
	SKUs            []struct {
		ID    string `json:"id"`
		Stock int64  `json:"stock"`
	} `json:"skus"`
}

func (d *Deps) resetStack(ctx context.Context, scenario json.RawMessage, seed string) error {
	legacyReset, _ := json.Marshal(map[string]string{"seed": seed})
	checkoutReset := legacyReset
	var values asyncScenario
	var admissionEpoch string
	if len(d.Endpoints.Gates) != 0 {
		admissionEpoch = rand.Text()
	}
	if d.Async != nil || admissionEpoch != "" {
		if err := json.Unmarshal(scenario, &values); err != nil {
			return fmt.Errorf("reset: scenario: %w", err)
		}
	}
	if d.Async != nil {
		if err := d.Async.stopCDC(ctx); err != nil {
			return fmt.Errorf("reset: stop the cdc relay: %w", err)
		}
		numericSeed, err := strconv.ParseUint(seed, 16, 64)
		if err != nil {
			return fmt.Errorf("reset: seed: %w", err)
		}
		jobReset, _ := json.Marshal(struct {
			Seed            uint64 `json:"seed"`
			PaymentWindowMS uint32 `json:"payment_window_ms"`
		}{numericSeed, values.PaymentWindowMS})
		for _, job := range d.Endpoints.Jobs {
			if err := d.postRetry(ctx, job.URL+"/admin/reset", jobReset); err != nil {
				return fmt.Errorf("reset job %s: %w", job.Name, err)
			}
		}
		if err := flashsale.ResetForLayout(ctx, d.DB, scenario, d.Async.Layout, d.Async.Buckets); err != nil {
			return err
		}
		if kv := d.Async.kv(); kv != nil {
			skus := make(map[string]int64, len(values.SKUs))
			for _, sku := range values.SKUs {
				skus[sku.ID] = sku.Stock
			}
			if err := kv.Reset(ctx, skus, d.Async.ValkeyLagMS, d.Async.ValkeyJitterMS); err != nil {
				return err
			}
		}
		if err := d.Async.restartCDC(ctx, d.DB); err != nil {
			return fmt.Errorf("reset: restart the cdc relay: %w", err)
		}
	} else if d.MySQL != nil {
		if err := d.MySQL.Reset(ctx, scenario); err != nil {
			return err
		}
	} else if err := flashsale.ResetForRun(ctx, d.DB, scenario); err != nil {
		return err
	}
	if d.Async != nil || admissionEpoch != "" {
		checkoutReset, _ = json.Marshal(struct {
			Seed            string `json:"seed"`
			PaymentWindowMS uint32 `json:"payment_window_ms"`
			AdmissionEpoch  string `json:"admission_epoch,omitempty"`
		}{seed, values.PaymentWindowMS, admissionEpoch})
	}

	checkouts, err := d.checkouts(ctx)
	if err != nil {
		return err
	}
	d.Endpoints.Checkouts = checkouts
	for _, endpoint := range checkouts {
		if err := d.post(ctx, endpoint+"/admin/reset", checkoutReset); err != nil {
			return err
		}
	}
	if err := d.resetGates(ctx, scenario, seed, admissionEpoch); err != nil {
		return err
	}
	if pay := d.Endpoints.Fakepay; pay != "" {
		return d.post(ctx, pay+"/admin/reset", legacyReset)
	}
	return nil
}

func (d Deps) resetGates(ctx context.Context, scenario json.RawMessage, seed, epoch string) error {
	if len(d.Endpoints.Gates) == 0 {
		return nil
	}
	var values struct {
		SKUs []struct {
			Stock int64 `json:"stock"`
		} `json:"skus"`
		Sale struct {
			OpenMS uint32 `json:"start_ms"`
		} `json:"sale"`
		Bots struct {
			SolveProb float64 `json:"solve_prob"`
		} `json:"bots"`
	}
	if err := json.Unmarshal(scenario, &values); err != nil || len(values.SKUs) == 0 {
		return fmt.Errorf("reset admission services: invalid scenario stock and timing")
	}
	numericSeed, err := strconv.ParseUint(seed, 16, 64)
	if err != nil {
		return fmt.Errorf("reset admission services: seed: %w", err)
	}
	body, _ := json.Marshal(struct {
		Seed         uint64  `json:"seed"`
		Stock        int64   `json:"stock"`
		OpenMS       uint32  `json:"open_ms"`
		BotSolveProb float64 `json:"bot_solve_prob"`
		Epoch        string  `json:"epoch"`
	}{numericSeed, values.SKUs[0].Stock, values.Sale.OpenMS, values.Bots.SolveProb, epoch})
	for _, gate := range d.Endpoints.Gates {
		if err := d.post(ctx, gate.URL+"/admin/reset", body); err != nil {
			return fmt.Errorf("reset admission service %s: %w", gate.Name, err)
		}
	}
	return nil
}

func (d Deps) startGates(ctx context.Context, t0 time.Time) error {
	if len(d.Endpoints.Gates) == 0 {
		return nil
	}
	body, _ := json.Marshal(map[string]int64{"start_unix_ns": t0.UnixNano()})
	for _, gate := range d.Endpoints.Gates {
		if err := d.post(ctx, gate.URL+"/admin/start", body); err != nil {
			return fmt.Errorf("start admission service %s: %w", gate.Name, err)
		}
	}
	return nil
}

func (d Deps) startJobs(ctx context.Context) error {
	for _, job := range d.Endpoints.Jobs {
		if err := d.post(ctx, job.URL+"/admin/start", nil); err != nil {
			return fmt.Errorf("start job %s: %w", job.Name, err)
		}
	}
	return nil
}

func (d Deps) waitForJobs(ctx context.Context, limit time.Duration) error {
	cdc := d.Async != nil && d.Async.CDC != nil
	if len(d.Endpoints.Jobs) == 0 && !cdc {
		return nil
	}
	ctx, cancel := context.WithTimeout(ctx, limit)
	defer cancel()
	ticker := time.NewTicker(50 * time.Millisecond)
	defer ticker.Stop()
	quiet := false
	lastBusy := ""
	for {
		busy := ""
		for _, job := range d.Endpoints.Jobs {
			var state struct {
				Pending int64 `json:"pending"`
			}
			if err := d.readAdmin(ctx, job.URL, "state", &state); err != nil {
				if ctx.Err() != nil {
					return fmt.Errorf("async work did not settle in %s (%s): read job %s state: %w", limit, lastBusy, job.Name, err)
				}
				// A job pod that is restarting (its store was killed) answers 503 until it is back: wait for it.
				if busy == "" {
					busy = job.Name + " unreachable"
				}
				continue
			}
			if state.Pending != 0 && busy == "" {
				busy = fmt.Sprintf("%s=%d", job.Name, state.Pending)
			}
		}
		if cdc {
			n, err := cdcPending(ctx, d.DB)
			if err != nil {
				return fmt.Errorf("read cdc outbox: %w", err)
			}
			if n != 0 && busy == "" {
				busy = fmt.Sprintf("%s=%d", d.Async.CDC.Box, n)
			}
		}
		if quiet && busy == "" {
			return nil
		}
		quiet = busy == ""
		lastBusy = busy
		select {
		case <-ctx.Done():
			return fmt.Errorf("async work did not settle in %s (%s): %w", limit, busy, ctx.Err())
		case <-ticker.C:
		}
	}
}

func (d Deps) queryStockSnapshot(ctx context.Context, raw json.RawMessage, t0 time.Time, offset time.Duration) (engine.DbSnapshot, error) {
	if d.MySQL != nil {
		return d.MySQL.Snapshot(ctx, t0, offset)
	}
	if d.Async == nil {
		return flashsale.Snapshot(ctx, d.DB, t0, offset)
	}
	var cache map[string]int64
	if kv := d.Async.kv(); kv != nil {
		skus, err := scenarioSKUs(raw)
		if err != nil {
			return engine.DbSnapshot{}, err
		}
		cache, err = kv.SnapshotValues(ctx, skus)
		if err != nil {
			return engine.DbSnapshot{}, fmt.Errorf("snapshot stock cache: %w", err)
		}
	}
	return flashsale.SnapshotForLayout(ctx, d.DB, t0, offset, d.Async.Layout, cache)
}

func scenarioSKUs(raw json.RawMessage) ([]string, error) {
	var sc asyncScenario
	if err := json.Unmarshal(raw, &sc); err != nil {
		return nil, err
	}
	out := make([]string, len(sc.SKUs))
	for i, sku := range sc.SKUs {
		out[i] = sku.ID
	}
	return out, nil
}

func (s *AsyncStores) gauges(ctx context.Context, conn *pgx.Conn, values map[string]float64, skus []string, lastDead *int, add func(string, uint64)) error {
	var levels map[string]int64
	var err error
	if kv := s.kv(); kv != nil {
		levels, err = kv.Values(ctx, skus)
	} else if s.Layout == flashsale.LayoutUnits || s.Layout == flashsale.LayoutBuckets {
		levels, err = flashsale.StockLevels(ctx, conn, s.Layout)
	}
	if err != nil {
		return err
	}
	for sku, available := range levels {
		value := float64(available)
		values[flashsale.MetricID("stock_remaining", "sku", sku)] = value
		if s.kv() != nil {
			truth := values[flashsale.MetricID("stock_true", "sku", sku)]
			values[flashsale.MetricID("stock_drift", "sku", sku)] = value - truth
		}
	}
	if s.CDC != nil {
		if err := s.walGauge(ctx, conn, values); err != nil {
			return err
		}
	}
	if s.RelayBox != "" {
		var pending int64
		if err := conn.QueryRow(ctx, "SELECT count(*) FROM outbox WHERE sent_at IS NULL").Scan(&pending); err != nil {
			return err
		}
		values[flashsale.MetricID("outbox_pending", "box", s.RelayBox)] = float64(pending)
	}
	gauges := s.Broker
	if gauges == nil && s.Rabbit != nil {
		gauges = s.Rabbit
	}
	if gauges != nil {
		ready, inflight, err := gauges.Queue(ctx, s.Queue)
		if err != nil {
			return err
		}
		values[flashsale.MetricID("queue_depth", "box", s.QueueBox)] = float64(ready)
		values[flashsale.MetricID("inflight", "box", s.QueueBox)] = float64(inflight)
		if s.DeadLetter {
			dead, _, err := gauges.Queue(ctx, s.Queue+".dlq")
			if err != nil {
				return err
			}
			if dead > *lastDead {
				add(flashsale.MetricID("dead_letters_total", "box", s.QueueBox), uint64(dead-*lastDead)) //nolint:gosec // checked positive
			}
			*lastDead = dead
		}
	}
	if s.Pooler != nil {
		server, client, err := s.Pooler.Pools(ctx)
		if err != nil {
			return err
		}
		values[flashsale.MetricID("server_connections", "box", s.PoolerBox)] = float64(server)
		values[flashsale.MetricID("client_connections", "box", s.PoolerBox)] = float64(client)
	}
	return nil
}
