//go:build integration

package vstock

import (
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/valkey-io/valkey-go"

	"github.com/chinmay29hub/failcraft/services/internal/testinfra"
)

func stockFixture(t *testing.T) (*Client, valkey.Client) {
	t.Helper()
	addr, password := testinfra.Valkey(t)
	c, err := New(addr, password)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(c.Close)
	raw, err := valkey.NewClient(valkey.ClientOption{
		InitAddress: []string{addr}, Password: password, ForceSingleClient: true, DisableCache: true,
	})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(raw.Close)
	return c, raw
}

func TestReserveIsAtomic(t *testing.T) {
	c, raw := stockFixture(t)
	ctx := t.Context()
	if err := raw.Do(ctx, raw.B().Set().Key("stock:s").Value("100").Build()).Error(); err != nil {
		t.Fatal(err)
	}

	var reserved atomic.Int64
	var wg sync.WaitGroup
	for range 500 {
		wg.Go(func() {
			ok, err := c.Reserve(ctx, "s", 1)
			if err != nil {
				t.Error(err)
			}
			if ok {
				reserved.Add(1)
			}
		})
	}
	wg.Wait()
	if got := reserved.Load(); got != 100 {
		t.Errorf("reserved %d, want 100", got)
	}
	if got, err := c.Get(ctx, "s"); err != nil || got != 0 {
		t.Fatalf("remaining stock = %d, %v, want 0", got, err)
	}
}

func TestReleaseAndCAS(t *testing.T) {
	c, _ := stockFixture(t)
	ctx := t.Context()
	if err := c.Release(ctx, "s", 3); err != nil {
		t.Fatal(err)
	}
	if got, err := c.Get(ctx, "s"); err != nil || got != 3 {
		t.Fatalf("released stock = %d, %v, want 3", got, err)
	}
	if ok, err := c.CompareAndSet(ctx, "s", 3, 7); err != nil || !ok {
		t.Fatalf("CAS 3 to 7 = %v, %v", ok, err)
	}
	if ok, err := c.CompareAndSet(ctx, "s", 3, 9); err != nil || ok {
		t.Fatalf("CAS 3 to 9 = %v, %v", ok, err)
	}
	if got, err := c.Get(ctx, "s"); err != nil || got != 7 {
		t.Fatalf("repaired stock = %d, %v, want 7", got, err)
	}
	const large = 1 << 53
	if ok, err := c.CompareAndSet(ctx, "s", 7, large); err != nil || !ok {
		t.Fatalf("CAS to exact large stock = %v, %v", ok, err)
	}
	if ok, err := c.Reserve(ctx, "s", large+1); err != nil || ok {
		t.Fatalf("Reserve over exact large stock = %v, %v, want false", ok, err)
	}
}

func TestInflightCounts(t *testing.T) {
	c, raw := stockFixture(t)
	ctx := t.Context()
	if err := c.Release(ctx, "s", 50); err != nil {
		t.Fatal(err)
	}
	if err := raw.Do(ctx, raw.B().ClientPause().Timeout(200).All().Build()).Error(); err != nil {
		t.Fatal(err)
	}
	var wg sync.WaitGroup
	for range 50 {
		wg.Go(func() {
			if ok, err := c.Reserve(ctx, "s", 1); err != nil || !ok {
				t.Errorf("Reserve = %v, %v", ok, err)
			}
		})
	}
	deadline := time.Now().Add(150 * time.Millisecond)
	for c.Inflight() == 0 && time.Now().Before(deadline) {
		time.Sleep(time.Millisecond)
	}
	if c.Inflight() < 1 {
		t.Error("no outstanding calls during server pause")
	}
	wg.Wait()
	if got := c.Inflight(); got != 0 {
		t.Fatalf("Inflight = %d after completion, want 0", got)
	}
}
