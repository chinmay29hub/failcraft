//go:build integration

package mq

import (
	"context"
	"errors"
	"slices"
	"sync/atomic"
	"testing"
	"time"

	amqp "github.com/rabbitmq/amqp091-go"

	"github.com/chinmay29hub/failcraft/services/internal/testinfra"
)

func TestConsumeCountsBlockedAndPrefetchedDeliveries(t *testing.T) {
	c, _ := mqFixture(t, Broker{Prefetch: 4, DeliveryLimit: 20, MemoryAlarmMsgs: 100})
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	defer cancel()
	for range 3 {
		if err := c.Publish(ctx, testQueue, testMessage); err != nil {
			t.Fatal(err)
		}
	}
	var pending atomic.Int64
	done := make(chan error, 1)
	go func() {
		done <- c.ConsumeTracked(ctx, testQueue, 4, &pending, func(ctx context.Context, _ Delivery) Ack {
			<-ctx.Done()
			return CloseUnacked
		})
	}()
	ticker := time.NewTicker(15 * time.Millisecond)
	defer ticker.Stop()
	for pending.Load() != 3 {
		select {
		case <-ctx.Done():
			t.Fatalf("tracked pending = %d, want 3", pending.Load())
		case <-ticker.C:
		}
	}
	cancel()
	if err := <-done; err != nil && !errors.Is(err, ErrConsumerRestart) {
		t.Fatal(err)
	}
	if got := pending.Load(); got != 0 {
		t.Fatalf("pending after channel close = %d, want 0", got)
	}
}

const testQueue = "orders"

var testMessage = Message{
	Type: "order_created", Order: 19, Key: "checkout-7", Buyer: 2, SKU: "shoe", Qty: 3, Req: 7, Attempt: 1,
}

func mqFixture(t *testing.T, broker Broker) (*Conn, string) {
	t.Helper()
	url, _ := testinfra.RabbitMQ(t)
	c, err := Dial(url)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = c.Close() })
	if err := c.Declare(testQueue, broker); err != nil {
		t.Fatal(err)
	}
	return c, url
}

func TestPublishConsumeAck(t *testing.T) {
	broker := Broker{Prefetch: 4, DeliveryLimit: 20, MemoryAlarmMsgs: 100}
	c, _ := mqFixture(t, broker)
	if err := c.Declare(testQueue, broker); err != nil {
		t.Fatalf("redeclare: %v", err)
	}
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	defer cancel()
	for i := range uint64(10) {
		msg := testMessage
		msg.Req += i
		if err := c.Publish(ctx, testQueue, msg); err != nil {
			t.Fatal(err)
		}
	}
	var received []uint64
	err := c.Consume(ctx, testQueue, 4, func(_ context.Context, delivery Delivery) Ack {
		want := testMessage
		want.Req = delivery.Req
		if delivery.Message != want || delivery.Count != 0 || delivery.Redelivered {
			t.Errorf("unexpected first delivery: %+v", delivery)
		}
		received = append(received, delivery.Req)
		if len(received) == 10 {
			cancel()
		}
		return AckOK
	})
	if err != nil {
		t.Fatal(err)
	}
	if want := []uint64{7, 8, 9, 10, 11, 12, 13, 14, 15, 16}; !slices.Equal(received, want) {
		t.Fatalf("received req IDs %v, want %v", received, want)
	}
	if purged, err := c.Purge(testQueue); err != nil || purged != 0 {
		t.Fatalf("Purge after acks = %d, %v, want 0", purged, err)
	}
}

func TestDeliveryLimitDeadLetters(t *testing.T) {
	c, _ := mqFixture(t, Broker{Prefetch: 1, DeliveryLimit: 2, DeadLetter: true, MemoryAlarmMsgs: 100})
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	defer cancel()
	if err := c.Publish(ctx, testQueue, testMessage); err != nil {
		t.Fatal(err)
	}
	var counts []int64
	done := make(chan error, 1)
	go func() {
		done <- c.Consume(ctx, testQueue, 1, func(_ context.Context, d Delivery) Ack {
			counts = append(counts, d.Count)
			return NackRequeue
		})
	}()

	var dead []Delivery
	err := c.Consume(ctx, testQueue+".dlq", 1, func(_ context.Context, d Delivery) Ack {
		dead = append(dead, d)
		cancel()
		return AckOK
	})
	if err != nil {
		t.Error(err)
	}
	cancel()
	if err := <-done; err != nil {
		t.Fatal(err)
	}
	if len(dead) != 1 || dead[0].Message != testMessage {
		t.Fatalf("dead-letter deliveries = %+v, want %v", dead, testMessage)
	}
	// RabbitMQ counts failed attempts from zero. The initial attempt and two retries each ran.
	if want := []int64{0, 1, 2}; !slices.Equal(counts, want) {
		t.Fatalf("delivery counts = %v, want %v", counts, want)
	}

	purgeCtx, stop := context.WithTimeout(t.Context(), 10*time.Second)
	defer stop()
	for _, queue := range []string{testQueue, testQueue + ".dlq"} {
		if err := c.Publish(purgeCtx, queue, testMessage); err != nil {
			t.Fatal(err)
		}
	}
	if purged, err := c.Purge(testQueue); err != nil || purged != 2 {
		t.Fatalf("Purge both queues = %d, %v, want 2", purged, err)
	}
}

func TestMaxLengthRejectsPublish(t *testing.T) {
	c, _ := mqFixture(t, Broker{Prefetch: 4, DeliveryLimit: 20, MemoryAlarmMsgs: 3})
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	defer cancel()
	if err := c.Publish(ctx, "missing", testMessage); err == nil || errors.Is(err, ErrRejected) {
		t.Fatalf("publish to missing queue error = %v, want unroutable error", err)
	}
	// Quorum overflow notifications are asynchronous, allowing some overshoot.
	for accepted := range 10 {
		err := c.Publish(ctx, testQueue, testMessage)
		if errors.Is(err, ErrRejected) {
			if accepted < 3 {
				t.Fatalf("only %d accepted at queue limit 3", accepted)
			}
			t.Logf("broker accepted %d messages at queue limit 3 before rejecting", accepted)
			if purged, err := c.Purge(testQueue); err != nil || purged != accepted {
				t.Fatalf("Purge = %d, %v, want %d", purged, err, accepted)
			}
			return
		}
		if err != nil {
			t.Fatalf("publish %d: %v", accepted+1, err)
		}
	}
	t.Fatal("broker accepted all 10 messages at queue limit 3")
}

func TestCloseRequeuesUnacked(t *testing.T) {
	c, url := mqFixture(t, Broker{Prefetch: 1, DeliveryLimit: 20, MemoryAlarmMsgs: 100})
	consumer, err := Dial(url)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = consumer.Close() })
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	defer cancel()
	if err := c.Publish(ctx, testQueue, testMessage); err != nil {
		t.Fatal(err)
	}
	entered := make(chan struct{})
	done := make(chan error, 1)
	go func() {
		done <- consumer.Consume(ctx, testQueue, 1, func(ctx context.Context, _ Delivery) Ack {
			close(entered)
			<-ctx.Done()
			return AckOK
		})
	}()
	select {
	case <-entered:
	case err := <-done:
		t.Fatalf("consumer ended before delivery: %v", err)
	case <-ctx.Done():
		t.Fatal("consumer never received delivery")
	}
	if err := consumer.Close(); err != nil {
		t.Fatal(err)
	}
	select {
	case err := <-done:
		if err != nil && !errors.Is(err, amqp.ErrClosed) {
			t.Fatal(err)
		}
	case <-ctx.Done():
		t.Fatal("consumer did not stop after close")
	}
	var received Delivery
	err = c.Consume(ctx, testQueue, 1, func(_ context.Context, d Delivery) Ack {
		received = d
		cancel()
		return AckOK
	})
	if err != nil {
		t.Fatal(err)
	}
	if received.Message != testMessage || !received.Redelivered || received.Count != 1 {
		t.Fatalf("redelivery = %+v, want message %v and count 1", received, testMessage)
	}
}
