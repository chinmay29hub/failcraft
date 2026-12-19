package mq

import (
	"context"
	"encoding/json"
	"errors"
	"testing"

	amqp "github.com/rabbitmq/amqp091-go"
)

func TestParseBroker(t *testing.T) {
	got, err := ParseBroker(json.RawMessage(`{"kind":"rabbitmq","prefetch":10,"delivery_limit":20,"dead_letter":true,"memory_alarm_msgs":100000}`))
	want := Broker{Prefetch: 10, DeliveryLimit: 20, DeadLetter: true, MemoryAlarmMsgs: 100000}
	if err != nil || got != want {
		t.Fatalf("ParseBroker = %+v, %v, want %+v", got, err, want)
	}
	_, err = ParseBroker(json.RawMessage(`{"kind":"kafka","partitions":6}`))
	if err == nil || err.Error() != "broker kafka runs for real in P9" {
		t.Fatalf("ParseBroker kafka error = %v", err)
	}
}

func TestAwaitConfirmCancellationAndClose(t *testing.T) {
	confirms := make(chan amqp.Confirmation, 1)
	returns := make(chan amqp.Return, 1)
	c := &Conn{confirms: confirms, returns: returns, awaiting: true}

	cancelled, cancel := context.WithCancel(t.Context())
	cancel()
	if err := c.awaitConfirm(cancelled); !errors.Is(err, context.Canceled) || !c.awaiting {
		t.Fatalf("cancelled confirm = %v, still awaiting = %v", err, c.awaiting)
	}
	returns <- amqp.Return{RoutingKey: "missing", ReplyText: "NO_ROUTE"}
	confirms <- amqp.Confirmation{Ack: true}
	if err := c.awaitConfirm(t.Context()); err == nil || c.awaiting || len(returns) != 0 {
		t.Fatalf("late unroutable confirm = %v, still awaiting = %v, unread returns = %d", err, c.awaiting, len(returns))
	}

	c.awaiting = true
	close(confirms)
	if err := c.awaitConfirm(t.Context()); !errors.Is(err, amqp.ErrClosed) || c.awaiting {
		t.Fatalf("closed confirm stream = %v, still awaiting = %v", err, c.awaiting)
	}
}
