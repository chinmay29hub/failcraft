package run

import (
	"context"
	"time"
)

// fetchKubeMetrics lets a slow API call continue into the next tick. At most one fetch is active.
func (c *Collector) fetchKubeMetrics(ctx context.Context) {
	if !c.kubeBusy.CompareAndSwap(false, true) {
		return
	}
	done := make(chan struct{})
	c.kubeWG.Go(func() {
		defer close(done)
		defer c.kubeBusy.Store(false)
		ctx, cancel := context.WithTimeout(ctx, drainTimeout)
		defer cancel()
		s, err := c.cfg.KubeMetrics(ctx)
		if err != nil {
			return
		}
		c.mu.Lock()
		defer c.mu.Unlock()
		c.kubeGauges = s.Gauges
		for id, n := range s.Counters {
			c.counters[id] += n
		}
	})
	select {
	case <-done:
	case <-time.After(c.gaugeTimeout):
	case <-ctx.Done():
	}
}
