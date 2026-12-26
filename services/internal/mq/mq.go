// Package mq wraps RabbitMQ quorum queues for real-mode order delivery.
package mq

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"net"
	"sync/atomic"
	"time"

	amqp "github.com/rabbitmq/amqp091-go"
)

type Broker struct {
	Prefetch        uint32 `json:"prefetch"`
	DeliveryLimit   uint32 `json:"delivery_limit"`
	MemoryAlarmMsgs uint32 `json:"memory_alarm_msgs"`
	DeadLetter      bool   `json:"dead_letter"`
}

func ParseBroker(raw json.RawMessage) (Broker, error) {
	var parsed struct {
		Kind string `json:"kind"`
		Broker
	}
	if err := json.Unmarshal(raw, &parsed); err != nil {
		return Broker{}, fmt.Errorf("decode broker: %w", err)
	}
	if parsed.Kind != "rabbitmq" {
		return Broker{}, fmt.Errorf("broker %s runs for real in P9", parsed.Kind)
	}
	if parsed.Prefetch == 0 || parsed.Prefetch > math.MaxUint16 {
		return Broker{}, fmt.Errorf("rabbitmq prefetch must be between 1 and %d", math.MaxUint16)
	}
	if parsed.DeliveryLimit == 0 {
		return Broker{}, errors.New("rabbitmq delivery_limit must be positive")
	}
	return parsed.Broker, nil
}

type Message struct {
	Type    string `json:"type"`
	Order   uint64 `json:"order,omitempty"`
	Key     string `json:"key"`
	Buyer   uint32 `json:"buyer"`
	SKU     string `json:"sku"`
	Qty     uint32 `json:"qty"`
	Req     uint64 `json:"req"`
	Attempt uint32 `json:"attempt"`
}

type Delivery struct {
	Message
	Count       int64
	Redelivered bool
}

type Ack int

const (
	AckOK Ack = iota
	NackRequeue
	NackDrop
	CloseUnacked
)

var ErrConsumerRestart = errors.New("consumer stopped with an unacked delivery")

// ErrRejected reports an explicit negative publisher confirmation.
var ErrRejected = errors.New("broker rejected the message")

type Conn struct {
	conn      *amqp.Connection
	publisher *amqp.Channel
	confirms  <-chan amqp.Confirmation
	returns   <-chan amqp.Return
	publish   chan struct{}
	awaiting  bool // guarded by publish
}

func Dial(url string) (*Conn, error) {
	conn, err := amqp.Dial(url)
	return setup(conn, err)
}

// DialContext stops a dial or AMQP handshake when the caller cancels setup.
func DialContext(ctx context.Context, url string) (*Conn, error) {
	var stop func() bool
	conn, err := amqp.DialConfig(url, amqp.Config{Locale: "en_US", Dial: func(network, addr string) (net.Conn, error) {
		dialer := net.Dialer{Timeout: 30 * time.Second}
		wire, err := dialer.DialContext(ctx, network, addr)
		if err != nil {
			return nil, err
		}
		if err := wire.SetDeadline(time.Now().Add(30 * time.Second)); err != nil {
			_ = wire.Close()
			return nil, err
		}
		stop = context.AfterFunc(ctx, func() { _ = wire.Close() })
		return wire, nil
	}})
	if stop != nil {
		defer stop()
	}
	return setup(conn, err)
}

func setup(conn *amqp.Connection, err error) (*Conn, error) {
	if err != nil {
		return nil, err
	}
	ch, err := conn.Channel()
	if err == nil {
		err = ch.Confirm(false)
	}
	if err != nil {
		_ = conn.Close()
		return nil, err
	}
	return &Conn{
		conn:      conn,
		publisher: ch,
		confirms:  ch.NotifyPublish(make(chan amqp.Confirmation, 1)),
		returns:   ch.NotifyReturn(make(chan amqp.Return, 1)),
		publish:   make(chan struct{}, 1),
	}, nil
}

// Declare creates a durable quorum queue and its optional quorum dead-letter queue.
func (c *Conn) Declare(queue string, b Broker) error {
	ch, err := c.conn.Channel()
	if err != nil {
		return err
	}
	defer func() { _ = ch.Close() }()

	args := amqp.Table{
		"x-queue-type":     "quorum",
		"x-delivery-limit": int64(b.DeliveryLimit),
		"x-max-length":     int64(b.MemoryAlarmMsgs),
		"x-overflow":       "reject-publish",
	}
	if b.DeadLetter {
		dlq := queue + ".dlq"
		if _, err := ch.QueueDeclare(dlq, true, false, false, false, amqp.Table{"x-queue-type": "quorum"}); err != nil {
			return err
		}
		args["x-dead-letter-exchange"] = ""
		args["x-dead-letter-routing-key"] = dlq
	}
	if _, err = ch.QueueDeclare(queue, true, false, false, false, args); err != nil {
		return err
	}
	// Debezium's RabbitMQ sink publishes to a named exchange and cannot use the default one.
	return ch.QueueBind(queue, queue, "amq.direct", false, nil)
}

// Publish sends a persistent message and waits for the routing and confirm result.
func (c *Conn) Publish(ctx context.Context, queue string, m Message) error {
	body, err := json.Marshal(m)
	if err != nil {
		return err
	}
	select {
	case c.publish <- struct{}{}:
		defer func() { <-c.publish }()
	case <-ctx.Done():
		return ctx.Err()
	}

	// Only one publish can await a confirm. Drain a cancelled publish before
	// sending the next so that a late return or confirm cannot be misattributed.
	if c.awaiting {
		_ = c.awaitConfirm(ctx)
		if err := ctx.Err(); err != nil {
			return err
		}
	}
	if err := c.publisher.PublishWithContext(ctx, "", queue, true, false, amqp.Publishing{
		ContentType: "application/json", DeliveryMode: amqp.Persistent, Body: body,
	}); err != nil {
		return err
	}
	c.awaiting = true
	return c.awaitConfirm(ctx)
}

func (c *Conn) awaitConfirm(ctx context.Context) error {
	select {
	case confirm, ok := <-c.confirms:
		c.awaiting = false
		if !ok {
			return amqp.ErrClosed
		}
		// RabbitMQ sends a mandatory return before confirming an unroutable publish.
		select {
		case ret, ok := <-c.returns:
			if ok {
				return fmt.Errorf("publish to %q: %s", ret.RoutingKey, ret.ReplyText)
			}
		default:
		}
		if !confirm.Ack {
			return ErrRejected
		}
		return nil
	case <-ctx.Done():
		return ctx.Err()
	}
}

// Consume processes deliveries on a dedicated channel so closing it requeues unacknowledged messages.
func (c *Conn) Consume(ctx context.Context, queue string, prefetch int, h func(context.Context, Delivery) Ack) error {
	return c.consume(ctx, queue, prefetch, nil, h)
}

// ConsumeTracked counts broker-prefetched deliveries until their acknowledgment or channel close.
func (c *Conn) ConsumeTracked(ctx context.Context, queue string, prefetch int, pending *atomic.Int64, h func(context.Context, Delivery) Ack) error {
	return c.consume(ctx, queue, prefetch, pending, h)
}

func (c *Conn) consume(ctx context.Context, queue string, prefetch int, pending *atomic.Int64, h func(context.Context, Delivery) Ack) error {
	if ctx.Err() != nil {
		return nil
	}
	ch, err := c.conn.Channel()
	if err != nil {
		return err
	}
	defer func() { _ = ch.Close() }()
	if err := ch.Qos(prefetch, 0, false); err != nil {
		return err
	}

	consumerCtx, stop := context.WithCancelCause(ctx)
	defer stop(nil)
	closed := ch.NotifyClose(make(chan *amqp.Error, 1))
	go func() {
		select {
		case err := <-closed:
			if err == nil {
				stop(amqp.ErrClosed)
			} else {
				stop(err)
			}
		case <-consumerCtx.Done():
		}
	}()
	// Closing this dedicated channel ends consumption and requeues unacked
	// messages. An independent basic.cancel could race reuse of its channel ID.
	deliveries, err := ch.Consume(queue, "", false, false, false, false, nil)
	if err != nil {
		return err
	}
	if pending != nil {
		var cleanup func()
		deliveries, cleanup = trackDeliveries(consumerCtx, deliveries, prefetch, pending)
		defer cleanup()
	}

	for consumerCtx.Err() == nil {
		select {
		case <-consumerCtx.Done():
		case d, ok := <-deliveries:
			if !ok {
				if ctx.Err() != nil {
					return nil
				}
				return amqp.ErrClosed
			}
			err := handleDelivery(consumerCtx, d, h)
			if pending != nil {
				pending.Add(-1)
			}
			if err != nil {
				return err
			}
		}
	}
	if ctx.Err() != nil {
		return nil
	}
	return context.Cause(consumerCtx)
}

func trackDeliveries(ctx context.Context, source <-chan amqp.Delivery, prefetch int, pending *atomic.Int64) (<-chan amqp.Delivery, func()) {
	ctx, stop := context.WithCancel(ctx)
	out := make(chan amqp.Delivery, max(1, prefetch))
	go func() {
		defer close(out)
		for {
			select {
			case <-ctx.Done():
				return
			case delivery, ok := <-source:
				if !ok {
					return
				}
				pending.Add(1)
				select {
				case out <- delivery:
				case <-ctx.Done():
					pending.Add(-1)
					return
				}
			}
		}
	}()
	return out, func() {
		stop()
		for range out {
			pending.Add(-1)
		}
	}
}

func handleDelivery(ctx context.Context, d amqp.Delivery, h func(context.Context, Delivery) Ack) error {
	msg := Delivery{Redelivered: d.Redelivered}
	if err := json.Unmarshal(d.Body, &msg.Message); err != nil {
		return d.Reject(false)
	}
	switch count := d.Headers["x-delivery-count"].(type) {
	case int64:
		msg.Count = count
	case int32:
		msg.Count = int64(count)
	}
	switch ack := h(ctx, msg); ack {
	case AckOK:
		return d.Ack(false)
	case NackRequeue:
		// RabbitMQ 4.4 counts Reject requeues as failed deliveries for the quorum limit.
		return d.Reject(true)
	case NackDrop:
		return d.Reject(false)
	case CloseUnacked:
		return ErrConsumerRestart
	default:
		return fmt.Errorf("invalid delivery acknowledgment %d", ack)
	}
}

func (c *Conn) Ready(queue string) (int, error) {
	ch, err := c.conn.Channel()
	if err != nil {
		return 0, err
	}
	defer func() { _ = ch.Close() }()
	info, err := ch.QueueDeclarePassive(queue, true, false, false, false, nil)
	return info.Messages, err
}

// Purge removes ready messages from the queue and its optional dead-letter queue.
func (c *Conn) Purge(queue string) (int, error) {
	ch, err := c.conn.Channel()
	if err != nil {
		return 0, err
	}
	defer func() { _ = ch.Close() }()
	count, err := ch.QueuePurge(queue, false)
	if err != nil {
		return 0, err
	}
	dead, err := ch.QueuePurge(queue+".dlq", false)
	var protocol *amqp.Error
	if errors.As(err, &protocol) && protocol.Code == amqp.NotFound {
		return count, nil
	}
	return count + dead, err
}

func (c *Conn) Close() error { return c.conn.Close() }

func (c *Conn) CloseDeadline(deadline time.Time) error { return c.conn.CloseDeadline(deadline) }
