//go:build integration

package checkout

import (
	"context"
	"sync"
	"sync/atomic"
	"testing"

	"github.com/chinmay29hub/failcraft/services/internal/testinfra"
)

func reserveAll(t *testing.T, s StockKV, attempts int) (ok int64) {
	t.Helper()
	var wg sync.WaitGroup
	for range attempts {
		wg.Go(func() {
			got, err := s.Reserve(context.Background(), "s1", 1)
			if err != nil {
				t.Error(err)
			}
			if got {
				atomic.AddInt64(&ok, 1)
			}
		})
	}
	wg.Wait()
	return ok
}

func TestMemcachedDecrClampAmbiguity(t *testing.T) {
	addr := testinfra.Memcached(t)
	for onZero, want := range map[string]int{"success": 2, "sold_out": 0} {
		m := NewMemcachedStock(addr, onZero)
		if err := m.Reset(t.Context(), map[string]int64{"s1": 1}); err != nil {
			t.Fatal(err)
		}
		got := 0
		for range 2 {
			ok, err := m.Reserve(t.Context(), "s1", 1)
			if err != nil {
				t.Fatal(err)
			}
			if ok {
				got++
			}
		}
		if got != want {
			t.Errorf("onZero %s: %d reservations of 1 unit, want %d", onZero, got, want)
		}
		m.Close()
	}
}

func TestMemcachedReleaseOnceAndReset(t *testing.T) {
	m := NewMemcachedStock(testinfra.Memcached(t), "sold_out")
	defer m.Close()
	ctx := t.Context()
	_ = m.Reset(ctx, map[string]int64{"s1": 5})
	_, _ = m.Reserve(ctx, "s1", 2)
	for range 2 { // the second call is a retry of the same compensation
		if err := m.ReleaseOnce(ctx, "s1", 2, "op-1"); err != nil {
			t.Fatal(err)
		}
	}
	if n, _ := m.Get(ctx, "s1"); n != 5 {
		t.Errorf("stock %d, want 5", n)
	}
	_ = m.Reset(ctx, map[string]int64{"s1": 3})
	if n, _ := m.Get(ctx, "s1"); n != 3 {
		t.Errorf("after Reset stock %d, want 3", n)
	}
}

func TestDynamoConditionalNeverOversells(t *testing.T) {
	for _, buckets := range []uint32{1, 4} {
		d, err := NewDynamoStock(testinfra.DynamoDB(t), buckets)
		if err != nil {
			t.Fatal(err)
		}
		if err := d.Reset(t.Context(), map[string]int64{"s1": 10}); err != nil {
			t.Fatal(err)
		}
		if ok := reserveAll(t, d, 50); ok != 10 {
			t.Errorf("buckets %d: %d of 50 attempts reserved with stock 10, want 10", buckets, ok)
		}
		if n, _ := d.Get(t.Context(), "s1"); n != 0 {
			t.Errorf("buckets %d: stock %d left", buckets, n)
		}
	}
}

func TestDynamoReleaseOnceAndSecondRunStartsClean(t *testing.T) {
	d, err := NewDynamoStock(testinfra.DynamoDB(t), 1)
	if err != nil {
		t.Fatal(err)
	}
	ctx := t.Context()
	_ = d.Reset(ctx, map[string]int64{"s1": 5})
	_, _ = d.Reserve(ctx, "s1", 2)
	for range 2 {
		if err := d.ReleaseOnce(ctx, "s1", 2, "op-1"); err != nil {
			t.Fatal(err)
		}
	}
	if n, _ := d.Get(ctx, "s1"); n != 5 {
		t.Errorf("stock %d, want 5 (one restore only)", n)
	}
	if err := d.Reset(ctx, map[string]int64{"s1": 7}); err != nil { // the next run
		t.Fatal(err)
	}
	if n, _ := d.Get(ctx, "s1"); n != 7 {
		t.Errorf("after Reset stock %d, want 7", n)
	}
	if err := d.ReleaseOnce(ctx, "s1", 2, "op-1"); err != nil { // marker of the previous run is gone with the table
		t.Fatal(err)
	}
	if n, _ := d.Get(ctx, "s1"); n != 9 {
		t.Errorf("stock %d, want 9: the old marker survived the reset", n)
	}
}
