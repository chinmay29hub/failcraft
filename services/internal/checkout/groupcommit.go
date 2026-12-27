package checkout

import (
	"context"
	"fmt"
	"slices"
	"sync"
	"time"

	"github.com/jackc/pgx/v5"

	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

// GroupCommit owns one active FIFO writer per SKU on this checkout replica.
type GroupCommit struct {
	*Store
	observe func(id string, value int64)
	metric  string

	mu      sync.Mutex
	writers map[string]*skuWriter
}

type skuWriter struct {
	wake    chan struct{}
	pending []*batchMember // protected by GroupCommit.mu
}

type batchMember struct {
	ctx    context.Context
	a      Attempt
	queued time.Time
	result chan Result
}

func newGroupCommit(store *Store, deps StockDeps) *GroupCommit {
	return &GroupCommit{Store: store, observe: deps.Observe,
		metric: svc.MetricID("batch_size", "box", deps.StoreBox), writers: make(map[string]*skuWriter)}
}

func (g *GroupCommit) Reserve(ctx context.Context, a Attempt) Result {
	if g.Limit == "naive" {
		var exceeded bool
		if err := g.inTx(ctx, func(tx pgx.Tx) (err error) {
			exceeded, err = g.limitExceeded(ctx, tx, a)
			return err
		}); err != nil {
			return batchError(err)
		}
		if exceeded {
			return Result{Outcome: "limit_exceeded"}
		}
	}
	if err := g.appTime(ctx); err != nil {
		return batchError(err)
	}
	if err := ctx.Err(); err != nil {
		return batchError(err)
	}

	m := &batchMember{ctx: ctx, a: a, result: make(chan Result, 1)}
	g.mu.Lock()
	w := g.writers[a.SKU]
	if w == nil {
		w = &skuWriter{wake: make(chan struct{}, 1)}
		g.writers[a.SKU] = w
		go g.runWriter(a.SKU, w)
	}
	m.queued = time.Now()
	w.pending = append(w.pending, m)
	w.signal()
	g.mu.Unlock()

	select {
	case result := <-m.result:
		return result
	case <-ctx.Done():
		g.mu.Lock()
		if i := slices.Index(w.pending, m); i >= 0 {
			w.pending = slices.Delete(w.pending, i, i+1)
			w.signal()
			g.mu.Unlock()
			return batchError(ctx.Err())
		}
		g.mu.Unlock()
		// The writer already owns this member. Wait for its transaction's outcome before
		// a retry can submit a second write. The member's context can cancel that transaction.
		return <-m.result
	}
}

func (g *GroupCommit) Cancel(ctx context.Context, order uint64, reason string) error {
	return g.cancelAndRestore(ctx, order, reason)
}

func (w *skuWriter) signal() {
	// One wake is enough. The writer checks the queue again under the replica lock.
	select {
	case w.wake <- struct{}{}:
	default:
	}
}

func (g *GroupCommit) runWriter(sku string, w *skuWriter) {
	maxBatch := int(g.Strategy.MaxBatch)
	window := time.Duration(g.Strategy.MaxWaitUS) * time.Microsecond
	timer := time.NewTimer(0)
	defer timer.Stop()
	for {
		g.mu.Lock()
		if len(w.pending) == 0 {
			delete(g.writers, sku)
			g.mu.Unlock()
			return
		}
		end := w.pending[0].queued.Add(window)
		n := 1
		for n < min(maxBatch, len(w.pending)) && w.pending[n].queued.Before(end) {
			n++
		}
		if wait := time.Until(end); n < maxBatch && wait > 0 {
			g.mu.Unlock()
			timer.Reset(wait)
			select {
			case <-timer.C:
			case <-w.wake:
			}
			continue
		}
		batch := slices.Clone(w.pending[:n])
		w.pending = slices.Delete(w.pending, 0, n)
		g.mu.Unlock()
		g.commit(sku, batch)
	}
}

func (g *GroupCommit) commit(sku string, batch []*batchMember) {
	ctx, cancel := context.WithCancel(context.WithoutCancel(batch[0].ctx))
	defer cancel()
	for _, member := range batch {
		stop := context.AfterFunc(member.ctx, cancel)
		defer stop()
		if member.ctx.Err() != nil {
			cancel()
		}
	}
	results := make([]Result, len(batch))
	err := g.inTx(ctx, func(tx pgx.Tx) error { return g.purchaseBatch(ctx, tx, sku, batch, results) })
	if err != nil {
		failure := batchError(err)
		if ctx.Err() != nil {
			// The whole transaction ended on a member's cancellation or deadline. Peers
			// still in their request lifetime can retry it through the DB timeout policy.
			failure.Code = "timeout"
		}
		for _, m := range batch {
			m.result <- failure
		}
		return
	}
	if g.observe != nil {
		g.observe(g.metric, int64(len(batch)))
	}
	for i, m := range batch {
		m.result <- results[i]
	}
}

func batchError(err error) Result { return Result{Outcome: "error", Code: codeOf(err)} }

func (g *GroupCommit) purchaseBatch(ctx context.Context, tx pgx.Tx, sku string, batch []*batchMember, results []Result) error {
	var available, version int64
	var readAt time.Time
	if err := tx.QueryRow(ctx, sqlReadLocked, sku).Scan(&available, &version, &readAt); err != nil {
		return err
	}
	var blocked map[uint32]struct{}
	if g.Limit == "unique_constraint" {
		var err error
		blocked, err = buyersWithOrders(ctx, tx, sku, batch)
		if err != nil {
			return err
		}
	}
	left := available
	winners := make([]int, 0, len(batch))
	for i, m := range batch {
		if blocked != nil {
			if _, exists := blocked[m.a.Buyer]; exists {
				results[i] = Result{Outcome: "limit_exceeded", Code: "unique_violation"}
				continue
			}
			blocked[m.a.Buyer] = struct{}{}
		}
		if qty := int64(m.a.Qty); left >= qty {
			left -= qty
			winners = append(winners, i)
		} else {
			results[i] = Result{Outcome: "sold_out"}
		}
	}
	if len(winners) == 0 {
		return nil
	}
	var wrote int64
	var wroteAt time.Time
	if err := tx.QueryRow(ctx, sqlTake, sku, available-left).Scan(&wrote, &wroteAt); err != nil {
		return err
	}
	return g.insertBatch(ctx, tx, sku, batch, winners, results, available, wrote, readAt, wroteAt)
}

func buyersWithOrders(ctx context.Context, tx pgx.Tx, sku string, batch []*batchMember) (map[uint32]struct{}, error) {
	buyers := make([]uint32, len(batch))
	for i, m := range batch {
		buyers[i] = m.a.Buyer
	}
	rows, err := tx.Query(ctx, `SELECT DISTINCT buyer FROM orders
		WHERE sku = $1 AND buyer = ANY($2) AND status <> 'cancelled'`, sku, buyers)
	if err != nil {
		return nil, err
	}
	holders, err := pgx.CollectRows(rows, pgx.RowTo[uint32])
	if err != nil {
		return nil, err
	}
	blocked := make(map[uint32]struct{}, len(batch))
	for _, buyer := range holders {
		blocked[buyer] = struct{}{}
	}
	return blocked, nil
}

// Allocate the new IDs with each input's position so RETURNING can be mapped back to members
// even when two attempts have identical attributes.
const sqlGroupInsert = `WITH input AS MATERIALIZED (
		SELECT nextval(pg_get_serial_sequence('orders', 'id')) AS id, entries.*
		FROM unnest($1::bigint[], $2::integer[], $3::integer[], $4::integer[], $5::text[])
		WITH ORDINALITY AS entries(req, attempt, buyer, qty, key, ord)
	), inserted AS (
		INSERT INTO orders (id, req, attempt, buyer, sku, qty, key, slot, read_stock, wrote_stock,
			read_at, wrote_at, status, confirmed_at)
		SELECT id, req, attempt, buyer, $6, qty, key, CASE WHEN $7::boolean THEN 1 END,
			$8, $9, $10, $11, CASE WHEN $12::boolean THEN 'confirmed' ELSE 'pending' END,
			CASE WHEN $12::boolean THEN clock_timestamp() END FROM input ORDER BY ord
		RETURNING id
	)
	SELECT inserted.id FROM inserted JOIN input USING (id) ORDER BY input.ord`

func (g *GroupCommit) insertBatch(ctx context.Context, tx pgx.Tx, sku string, batch []*batchMember,
	winners []int, results []Result, read, wrote int64, readAt, wroteAt time.Time,
) error {
	reqs := make([]uint64, len(winners))
	attempts := make([]uint32, len(winners))
	buyers := make([]uint32, len(winners))
	qtys := make([]uint32, len(winners))
	keys := make([]string, len(winners))
	for i, index := range winners {
		a := batch[index].a
		reqs[i], attempts[i], buyers[i], qtys[i], keys[i] = a.Req, a.Attempt, a.Buyer, a.Qty, a.Key
	}
	rows, err := tx.Query(ctx, sqlGroupInsert, reqs, attempts, buyers, qtys, keys, sku, g.Limit == "unique_constraint",
		read, wrote, readAt, wroteAt, g.Direct)
	if err != nil {
		return err
	}
	ids, err := pgx.CollectRows(rows, pgx.RowTo[uint64])
	if err != nil {
		return err
	}
	if len(ids) != len(winners) {
		return fmt.Errorf("group commit inserted %d of %d orders", len(ids), len(winners))
	}
	for i, index := range winners {
		results[index] = Result{Outcome: "ok", Order: ids[i]}
	}
	return g.stampExpiry(ctx, tx, ids...)
}
