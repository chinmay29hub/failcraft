package checkout

import (
	"context"
	"errors"
	"strconv"
	"sync/atomic"

	"github.com/bradfitz/gomemcache/memcache"
)

// MemcachedStock keeps SKU stock in Memcached with decr. Memcached clamps a decrement at 0 and answers 0 for
// both "took the last unit" and "was already empty", so a reply of 0 is ambiguous. onZero picks the reading:
// "success" treats 0 as a reservation (the last buyer wins, and so does every buyer after: oversold),
// "sold_out" treats it as refused (the buyer of the last unit is turned away: undersold).
type MemcachedStock struct {
	mc       *memcache.Client
	onZero   string
	inflight atomic.Int64
}

const (
	mcStockKey    = "failcraft:stock:"
	mcRestoredKey = "failcraft:restored:"
	mcMarkerTTL   = 3600 // seconds
)

func NewMemcachedStock(addr, onZero string) *MemcachedStock {
	return &MemcachedStock{mc: memcache.New(addr), onZero: onZero}
}

func (m *MemcachedStock) Reserve(_ context.Context, sku string, qty int64) (bool, error) {
	if qty <= 0 {
		return false, errors.New("reserve quantity must be positive")
	}
	m.inflight.Add(1)
	defer m.inflight.Add(-1)
	left, err := m.mc.Decrement(mcStockKey+sku, uint64(qty))
	if err != nil {
		return false, err // a missing key is a stack that was never seeded: an error, not a sale
	}
	return left > 0 || m.onZero == "success", nil
}

// ReleaseOnce adds the quantity back once per operation: the marker is claimed first, so a retry is a no-op.
// A crash between the marker and the increment loses one release; Memcached has no transaction to close that.
func (m *MemcachedStock) ReleaseOnce(_ context.Context, sku string, qty int64, operation string) error {
	if qty <= 0 || operation == "" {
		return errors.New("release requires a positive quantity and operation ID")
	}
	switch err := m.mc.Add(&memcache.Item{Key: mcRestoredKey + operation, Value: []byte("1"), Expiration: mcMarkerTTL}); {
	case errors.Is(err, memcache.ErrNotStored):
		return nil
	case err != nil:
		return err
	}
	_, err := m.mc.Increment(mcStockKey+sku, uint64(qty))
	return err
}

// Get treats a missing SKU as having zero stock.
func (m *MemcachedStock) Get(_ context.Context, sku string) (int64, error) {
	it, err := m.mc.Get(mcStockKey + sku)
	if errors.Is(err, memcache.ErrCacheMiss) {
		return 0, nil
	}
	if err != nil {
		return 0, err
	}
	return strconv.ParseInt(string(it.Value), 10, 64)
}

// Reset writes each SKU's starting stock over the previous run's. Memcached cannot flush by prefix, so the
// stock keys are overwritten and the restore markers (which expire) carry unique operation IDs.
func (m *MemcachedStock) Reset(_ context.Context, skus map[string]int64) error {
	for sku, n := range skus {
		if err := m.mc.Set(&memcache.Item{Key: mcStockKey + sku, Value: []byte(strconv.FormatInt(n, 10))}); err != nil {
			return err
		}
	}
	return nil
}

func (m *MemcachedStock) Inflight() int64 { return m.inflight.Load() }
func (m *MemcachedStock) Close()          { _ = m.mc.Close() }
