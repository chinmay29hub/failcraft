package run

import (
	"context"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
)

type fakeGauges map[string][2]int

func (f fakeGauges) Queue(_ context.Context, name string) (int, int, error) {
	v := f[name]
	return v[0], v[1], nil
}

func TestGaugesReadNonRabbitBroker(t *testing.T) {
	s := &AsyncStores{Layout: flashsale.LayoutRow, Queue: "orders", QueueBox: "orders", DeadLetter: true,
		Broker: fakeGauges{"orders": {7, 3}, "orders.dlq": {2, 0}}}
	values := map[string]float64{}
	added := map[string]uint64{}
	last := 0
	err := s.gauges(t.Context(), nil, values, nil, &last, func(id string, n uint64) { added[id] += n })
	if err != nil {
		t.Fatal(err)
	}
	if values[flashsale.MetricID("queue_depth", "box", "orders")] != 7 || values[flashsale.MetricID("inflight", "box", "orders")] != 3 {
		t.Errorf("values = %v", values)
	}
	if added[flashsale.MetricID("dead_letters_total", "box", "orders")] != 2 || last != 2 {
		t.Errorf("dead letters = %v, last %d", added, last)
	}
}
