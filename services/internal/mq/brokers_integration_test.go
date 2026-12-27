//go:build integration

package mq

import (
	"context"
	"encoding/json"
	"net/url"
	"sync/atomic"
	"testing"
	"time"

	"github.com/nats-io/nats.go"
	"github.com/nats-io/nats.go/jetstream"
	"github.com/twmb/franz-go/pkg/kadm"

	"github.com/chinmay29hub/failcraft/services/internal/testinfra"
)

func open(t *testing.T, rawURL, broker string) Bus {
	t.Helper()
	ctx, cancel := context.WithTimeout(t.Context(), 30*time.Second)
	defer cancel()
	b, err := Open(ctx, rawURL, json.RawMessage(broker))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = b.Close() })
	if err := b.Declare(testQueue); err != nil {
		t.Fatal(err)
	}
	return b
}

// consumeN consumes until n deliveries were acked OK, or fails after the timeout.
func consumeN(t *testing.T, b Bus, n int, h func(Delivery) Ack) {
	t.Helper()
	ctx, cancel := context.WithTimeout(t.Context(), 30*time.Second)
	defer cancel()
	var got atomic.Int64
	var pending atomic.Int64
	err := b.ConsumeTracked(ctx, testQueue, &pending, func(_ context.Context, d Delivery) Ack {
		a := h(d)
		if a == AckOK && int(got.Add(1)) == n {
			cancel()
		}
		return a
	})
	if err != nil || int(got.Load()) != n {
		t.Fatalf("consumed %d of %d: %v", got.Load(), n, err)
	}
}

func publish(t *testing.T, b Bus, n int, sku string) {
	t.Helper()
	for i := range n {
		m := testMessage
		m.Key, m.SKU = sku+"-"+string(rune('a'+i%26))+time.Now().Format("150405.000000000"), sku
		if err := b.Publish(t.Context(), testQueue, m); err != nil {
			t.Fatal(err)
		}
	}
}

func requireDepth(t *testing.T, b Bus, want int) {
	t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for {
		got, err := b.Ready(testQueue)
		if err == nil && got == want {
			return
		}
		if time.Now().After(deadline) {
			t.Fatalf("Ready = %d, %v; want %d", got, err, want)
		}
		time.Sleep(100 * time.Millisecond)
	}
}

const kafkaBroker = `{"kind":"kafka","partitions":6,"key":"sku","rebalance":"classic","rebalance_ms":0,"commit":"after_process","consumer":"group"}`

func TestKafkaProducesKeyedBySKU(t *testing.T) {
	addr := testinfra.Kafka(t)
	b := open(t, "kafka://"+addr, kafkaBroker)
	publish(t, b, 100, "shoe")
	cl, err := kafkaClient(addr)
	if err != nil {
		t.Fatal(err)
	}
	defer cl.Close()
	ends, err := kadm.NewClient(cl).ListEndOffsets(t.Context(), testQueue)
	if err != nil {
		t.Fatal(err)
	}
	used := 0
	ends.Each(func(o kadm.ListedOffset) {
		if o.Offset > 0 {
			used++
			if o.Offset != 100 {
				t.Errorf("partition %d holds %d records, want 100", o.Partition, o.Offset)
			}
		}
	})
	if used != 1 {
		t.Fatalf("%d partitions hold records, want 1", used)
	}
	requireDepth(t, b, 100)
	consumeN(t, b, 100, func(Delivery) Ack { return AckOK })
	requireDepth(t, b, 0)
}

func TestKafkaSecondRunStartsClean(t *testing.T) {
	addr := testinfra.Kafka(t)
	b := open(t, "kafka://"+addr, kafkaBroker)
	publish(t, b, 20, "shoe")
	consumeN(t, b, 5, func(Delivery) Ack { return AckOK })
	if _, err := b.Purge(testQueue); err != nil {
		t.Fatal(err)
	}
	requireDepth(t, b, 0)
	cl, err := kafkaClient(addr)
	if err != nil {
		t.Fatal(err)
	}
	defer cl.Close()
	adm := kadm.NewClient(cl)
	ends, err := adm.ListEndOffsets(t.Context(), testQueue)
	if err != nil {
		t.Fatal(err)
	}
	ends.Each(func(o kadm.ListedOffset) {
		if o.Offset != 0 {
			t.Errorf("partition %d end offset %d after reset", o.Partition, o.Offset)
		}
	})
	done, err := adm.FetchOffsets(t.Context(), group(testQueue))
	if err != nil {
		t.Fatal(err)
	}
	if n := len(done.Offsets()); n != 0 {
		t.Fatalf("group keeps %d committed topics after reset", n)
	}
	publish(t, b, 3, "shoe") // the replaced producer writes to the recreated topic
	consumeN(t, b, 3, func(Delivery) Ack { return AckOK })
}

func TestKafkaCloseUnackedRedelivers(t *testing.T) {
	b := open(t, "kafka://"+testinfra.Kafka(t), kafkaBroker)
	publish(t, b, 1, "shoe")
	var pending atomic.Int64
	err := b.ConsumeTracked(t.Context(), testQueue, &pending, func(context.Context, Delivery) Ack { return CloseUnacked })
	if err != ErrConsumerRestart || pending.Load() != 0 {
		t.Fatalf("ConsumeTracked = %v, pending %d", err, pending.Load())
	}
	consumeN(t, b, 1, func(Delivery) Ack { return AckOK })
}

func TestNATSConsumerHonoursDeliveryParams(t *testing.T) {
	u := testinfra.NATS(t)
	b := open(t, u, `{"kind":"nats","ack_wait_ms":2000,"max_deliver":3,"max_ack_pending":10}`)
	nc, err := nats.Connect(u)
	if err != nil {
		t.Fatal(err)
	}
	defer nc.Close()
	js, _ := jetstream.New(nc)
	cons, err := js.Consumer(t.Context(), testQueue, natsDurable)
	if err != nil {
		t.Fatal(err)
	}
	info, err := cons.Info(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	if c := info.Config; c.AckWait != 2*time.Second || c.MaxDeliver != 3 || c.MaxAckPending != 10 {
		t.Fatalf("consumer config = %+v", c)
	}
	// Nats-Msg-Id is the idempotency key: a second publish of the same key adds nothing.
	for range 2 {
		if err := b.Publish(t.Context(), testQueue, testMessage); err != nil {
			t.Fatal(err)
		}
	}
	requireDepth(t, b, 1)
	// A nak redelivers with a higher count, then an ack finishes it.
	seen := 0
	consumeN(t, b, 1, func(d Delivery) Ack {
		if seen++; seen == 1 {
			return NackRequeue
		}
		if d.Count < 1 || !d.Redelivered {
			t.Errorf("redelivery count = %d", d.Count)
		}
		return AckOK
	})
}

func TestRedisStreamsAutoclaimRecoversPEL(t *testing.T) {
	addr, pass := testinfra.Valkey(t)
	u := (&url.URL{Scheme: "redis", User: url.UserPassword("", pass), Host: addr}).String()
	b := open(t, u, `{"kind":"redis_streams","autoclaim_idle_ms":500,"autoclaim_interval_ms":100}`)
	publish(t, b, 5, "shoe")
	var pending atomic.Int64
	_ = b.ConsumeTracked(t.Context(), testQueue, &pending, func(context.Context, Delivery) Ack { return CloseUnacked }) // consumer A reads and dies
	start := time.Now()
	consumeN(t, b, 5, func(d Delivery) Ack {
		if !d.Redelivered {
			t.Error("autoclaimed delivery not flagged redelivered")
		}
		return AckOK
	})
	if time.Since(start) > 2500*time.Millisecond {
		t.Errorf("recovery took %v", time.Since(start))
	}
	sb := b.(*streamsBus)
	if _, pend, err := sb.groupInfo(t.Context(), testQueue); err != nil || pend != 0 {
		t.Fatalf("pending after recovery = %d, %v", pend, err)
	}
}

func TestRedisStreamsPELStaysWithoutAutoclaim(t *testing.T) {
	addr, pass := testinfra.Valkey(t)
	u := (&url.URL{Scheme: "redis", User: url.UserPassword("", pass), Host: addr}).String()
	b := open(t, u, `{"kind":"redis_streams","autoclaim_idle_ms":0,"autoclaim_interval_ms":0}`)
	publish(t, b, 3, "shoe")
	var pending atomic.Int64
	_ = b.ConsumeTracked(t.Context(), testQueue, &pending, func(context.Context, Delivery) Ack { return CloseUnacked })
	_, pend, err := b.(*streamsBus).groupInfo(t.Context(), testQueue)
	if err != nil || pend != 3 {
		t.Fatalf("pending = %d, %v; want the whole read batch stuck", pend, err)
	}
	if _, err := b.Purge(testQueue); err != nil {
		t.Fatal(err)
	}
	requireDepth(t, b, 0)
	if _, pend, _ := b.(*streamsBus).groupInfo(t.Context(), testQueue); pend != 0 {
		t.Fatalf("pending after reset = %d", pend)
	}
}

func TestSQSVisibilityRedeliversAndRedrives(t *testing.T) {
	endpoint := testinfra.ElasticMQ(t)
	b := open(t, "http://"+endpoint[len("http://"):], `{"kind":"sqs","visibility_timeout_ms":1000,"max_receive_count":2,"dead_letter":true}`)
	if err := b.Publish(t.Context(), testQueue, testMessage); err != nil {
		t.Fatal(err)
	}
	var pending atomic.Int64
	_ = b.ConsumeTracked(t.Context(), testQueue, &pending, func(context.Context, Delivery) Ack { return CloseUnacked })
	requireDepth(t, b, 0) // invisible while the visibility timeout runs
	// The second receive happens after the timeout, flagged redelivered; the third would exceed max_receive_count 2,
	// so ElasticMQ moves the message to the dead-letter queue instead.
	for i := range 2 {
		time.Sleep(1200 * time.Millisecond)
		ctx, cancel := context.WithTimeout(t.Context(), 2*time.Second)
		got := false
		_ = b.ConsumeTracked(ctx, testQueue, &pending, func(_ context.Context, d Delivery) Ack {
			got = true
			if !d.Redelivered {
				t.Errorf("receive %d not flagged redelivered", i)
			}
			cancel()
			return CloseUnacked
		})
		cancel()
		if got != (i == 0) {
			t.Fatalf("receive after timeout %d: got=%v", i, got)
		}
	}
	sb := b.(*sqsBus)
	ctx := t.Context()
	dead, err := sb.count(ctx, testQueue+"-dlq", "ApproximateNumberOfMessages")
	if err != nil || dead != 1 {
		t.Fatalf("dead-letter depth = %d, %v; want 1", dead, err)
	}
	if _, err := b.Purge(testQueue); err != nil {
		t.Fatal(err)
	}
	if dead, _ := sb.count(ctx, testQueue+"-dlq", "ApproximateNumberOfMessages"); dead != 0 {
		t.Fatalf("dead-letter depth after reset = %d", dead)
	}
}

func TestSQSRoundTripAndReset(t *testing.T) {
	b := open(t, testinfra.ElasticMQ(t), `{"kind":"sqs","visibility_timeout_ms":1000,"max_receive_count":3,"dead_letter":false}`)
	publish(t, b, 3, "shoe")
	requireDepth(t, b, 3)
	consumeN(t, b, 3, func(Delivery) Ack { return AckOK })
	publish(t, b, 2, "shoe")
	if _, err := b.Purge(testQueue); err != nil {
		t.Fatal(err)
	}
	requireDepth(t, b, 0)
}

func TestNATSRoundTripAndReset(t *testing.T) {
	b := open(t, testinfra.NATS(t), `{"kind":"nats","ack_wait_ms":1000,"max_deliver":3,"max_ack_pending":10}`)
	publish(t, b, 3, "shoe")
	requireDepth(t, b, 3)
	consumeN(t, b, 3, func(Delivery) Ack { return AckOK })
	publish(t, b, 2, "shoe")
	if _, err := b.Purge(testQueue); err != nil {
		t.Fatal(err)
	}
	requireDepth(t, b, 0)
}
