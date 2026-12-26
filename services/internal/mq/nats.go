package mq

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/url"
	"sync/atomic"
	"time"

	"github.com/nats-io/nats.go"
	"github.com/nats-io/nats.go/jetstream"
)

type natsConfig struct {
	AckWaitMS     uint32 `json:"ack_wait_ms"`
	MaxDeliver    uint32 `json:"max_deliver"`
	MaxAckPending uint32 `json:"max_ack_pending"`
}

const natsDurable = "workers"

func parseNATS(raw json.RawMessage) (opener, error) {
	var c natsConfig
	if err := json.Unmarshal(raw, &c); err != nil {
		return nil, fmt.Errorf("decode nats broker: %w", err)
	}
	if c.AckWaitMS == 0 || c.MaxDeliver == 0 || c.MaxAckPending == 0 || c.MaxAckPending > 10000 {
		return nil, errors.New("nats ack_wait_ms, max_deliver and max_ack_pending must be positive (max_ack_pending <= 10000)")
	}
	return func(ctx context.Context, rawURL string) (Bus, error) { return openNATS(ctx, rawURL, c) }, nil
}

// natsBus is one JetStream work-queue stream per queue with a durable pull consumer. Nats-Msg-Id is the message's
// idempotency key, so the stream's duplicate window drops a re-published message.
type natsBus struct {
	cfg natsConfig
	nc  *nats.Conn
	js  jetstream.JetStream
}

func openNATS(ctx context.Context, rawURL string, c natsConfig) (Bus, error) {
	if u, err := url.Parse(rawURL); err != nil || u.Scheme != "nats" || u.Host == "" {
		return nil, errBadURL
	}
	// The NATS image has no shell, hence no container health check: retry the first connection until the deadline.
	deadline := time.Now().Add(5 * time.Second)
	if d, ok := ctx.Deadline(); ok {
		deadline = d
	}
	var nc *nats.Conn
	var err error
	for {
		nc, err = nats.Connect(rawURL, nats.Timeout(max(time.Until(deadline), 100*time.Millisecond)), nats.MaxReconnects(-1), nats.ReconnectWait(200*time.Millisecond))
		if err == nil || time.Now().After(deadline) || ctx.Err() != nil {
			break
		}
		time.Sleep(200 * time.Millisecond)
	}
	if err != nil {
		return nil, err
	}
	js, err := jetstream.New(nc)
	if err != nil {
		nc.Close()
		return nil, err
	}
	return &natsBus{cfg: c, nc: nc, js: js}, nil
}

func natsSubject(queue string) string { return queue + ".orders" }

func (b *natsBus) Declare(queue string) error {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	if _, err := b.js.CreateOrUpdateStream(ctx, jetstream.StreamConfig{
		Name: queue, Subjects: []string{natsSubject(queue)}, Retention: jetstream.WorkQueuePolicy, Storage: jetstream.MemoryStorage,
	}); err != nil {
		return err
	}
	_, err := b.js.CreateOrUpdateConsumer(ctx, queue, jetstream.ConsumerConfig{
		Durable: natsDurable, AckPolicy: jetstream.AckExplicitPolicy,
		AckWait: time.Duration(b.cfg.AckWaitMS) * time.Millisecond, MaxDeliver: int(b.cfg.MaxDeliver), MaxAckPending: int(b.cfg.MaxAckPending),
	})
	return err
}

func (b *natsBus) Publish(ctx context.Context, queue string, m Message) error {
	body, err := json.Marshal(m)
	if err != nil {
		return err
	}
	_, err = b.js.PublishMsg(ctx, &nats.Msg{Subject: natsSubject(queue), Data: body}, jetstream.WithMsgID(m.Key))
	return err
}

// ConsumeTracked pulls up to max_ack_pending messages at a time and holds them unacked while it works, as a prefetch.
// AckOK acks, NackRequeue naks with a short delay, NackDrop terminates, CloseUnacked leaves the batch to ack_wait.
func (b *natsBus) ConsumeTracked(ctx context.Context, queue string, pending *atomic.Int64, h func(context.Context, Delivery) Ack) error {
	cons, err := b.js.Consumer(ctx, queue, natsDurable)
	if err != nil {
		return err
	}
	size := int(b.cfg.MaxAckPending)
	for ctx.Err() == nil {
		msgs, err := collect(cons.FetchNoWait(size))
		if err == nil && len(msgs) == 0 {
			msgs, err = collect(cons.Fetch(1, jetstream.FetchMaxWait(500*time.Millisecond)))
		}
		if ctx.Err() != nil {
			return nil
		}
		if err != nil {
			return err
		}
		pending.Add(int64(len(msgs)))
		for i, m := range msgs {
			if ctx.Err() != nil {
				pending.Add(-int64(len(msgs) - i))
				return nil
			}
			err := b.handle(ctx, m, h)
			pending.Add(-1)
			if err != nil {
				pending.Add(-int64(len(msgs) - i - 1))
				return err
			}
		}
	}
	return nil
}

func collect(batch jetstream.MessageBatch, err error) ([]jetstream.Msg, error) {
	if err != nil {
		return nil, err
	}
	var out []jetstream.Msg
	for m := range batch.Messages() {
		out = append(out, m)
	}
	if err := batch.Error(); err != nil && !errors.Is(err, nats.ErrTimeout) && !errors.Is(err, jetstream.ErrNoMessages) {
		return out, err
	}
	return out, nil
}

func (b *natsBus) handle(ctx context.Context, m jetstream.Msg, h func(context.Context, Delivery) Ack) error {
	var msg Message
	if err := json.Unmarshal(m.Data(), &msg); err != nil {
		return m.Term()
	}
	d := Delivery{Message: msg}
	if md, err := m.Metadata(); err == nil && md.NumDelivered > 1 {
		d.Count, d.Redelivered = int64(md.NumDelivered)-1, true //nolint:gosec // small counter
	}
	switch ack := h(ctx, d); ack {
	case AckOK:
		return m.Ack()
	case NackRequeue:
		return m.NakWithDelay(50 * time.Millisecond)
	case NackDrop:
		return m.Term()
	case CloseUnacked:
		return ErrConsumerRestart
	default:
		return fmt.Errorf("invalid delivery acknowledgment %d", ack)
	}
}

// Ready counts messages the consumer has not been handed yet.
func (b *natsBus) Ready(queue string) (int, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	cons, err := b.js.Consumer(ctx, queue, natsDurable)
	if err != nil {
		return 0, err
	}
	info, err := cons.Info(ctx)
	if err != nil {
		return 0, err
	}
	return int(info.NumPending), nil //nolint:gosec // bounded by the stream
}

// Purge recreates the stream and consumer, so counters, redeliveries and the duplicate window start at zero.
func (b *natsBus) Purge(queue string) (int, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	if err := b.js.DeleteStream(ctx, queue); err != nil && !errors.Is(err, jetstream.ErrStreamNotFound) {
		return 0, err
	}
	return 0, b.Declare(queue)
}

func (b *natsBus) Close() error {
	b.nc.Close()
	return nil
}

func (b *natsBus) CloseDeadline(time.Time) error { return b.Close() }
