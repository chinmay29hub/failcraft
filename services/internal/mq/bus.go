package mq

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"sync/atomic"
	"time"
)

// Bus is one broker connection as the checkout, relay and worker use it. Every broker maps the Ack results
// onto its own delivery model (see each adapter).
type Bus interface {
	Declare(queue string) error
	Publish(ctx context.Context, queue string, m Message) error
	ConsumeTracked(ctx context.Context, queue string, pending *atomic.Int64, h func(context.Context, Delivery) Ack) error
	// Ready counts messages not yet delivered to a consumer.
	Ready(queue string) (int, error)
	// Purge drops every message (and the consumer state) so the next run starts clean.
	Purge(queue string) (int, error)
	Close() error
	CloseDeadline(time.Time) error
}

// Kind names the broker of a queue_stream's `broker` object.
func Kind(raw json.RawMessage) (string, error) {
	var k struct {
		Kind string `json:"kind"`
	}
	if err := json.Unmarshal(raw, &k); err != nil {
		return "", fmt.Errorf("decode broker: %w", err)
	}
	return k.Kind, nil
}

// Validate checks a broker object without connecting.
func Validate(raw json.RawMessage) error {
	_, err := parse(raw)
	return err
}

type opener func(ctx context.Context, url string) (Bus, error)

func parse(raw json.RawMessage) (opener, error) {
	kind, err := Kind(raw)
	if err != nil {
		return nil, err
	}
	switch kind {
	case "rabbitmq":
		b, err := ParseBroker(raw)
		return func(ctx context.Context, url string) (Bus, error) {
			c, err := DialContext(ctx, url)
			if err != nil {
				return nil, err
			}
			return &rabbitBus{c, b}, nil
		}, err
	case "kafka":
		return parseKafka(raw)
	case "nats":
		return parseNATS(raw)
	case "redis_streams":
		return parseRedisStreams(raw)
	case "sqs":
		return parseSQS(raw)
	}
	return nil, fmt.Errorf("unknown broker %q", kind)
}

// Open connects to the broker the object names. The URL scheme is the broker's own: amqp, kafka, nats, redis, http (SQS).
func Open(ctx context.Context, url string, raw json.RawMessage) (Bus, error) {
	open, err := parse(raw)
	if err != nil {
		return nil, err
	}
	return open(ctx, url)
}

type rabbitBus struct {
	*Conn
	b Broker
}

func (r *rabbitBus) Declare(queue string) error { return r.Conn.Declare(queue, r.b) }

func (r *rabbitBus) ConsumeTracked(ctx context.Context, queue string, pending *atomic.Int64, h func(context.Context, Delivery) Ack) error {
	return r.Conn.ConsumeTracked(ctx, queue, int(r.b.Prefetch), pending, h)
}

var errBadURL = errors.New("invalid broker URL")

// settleCtx lets an acknowledgment finish for a delivery whose handler already succeeded, even if the consumer's
// context was cancelled meanwhile.
func settleCtx(ctx context.Context) (context.Context, context.CancelFunc) {
	return context.WithTimeout(context.WithoutCancel(ctx), 3*time.Second)
}
