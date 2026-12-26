package mq

import (
	"context"
	"encoding/json"
	"strings"
	"testing"
)

func TestValidateBrokers(t *testing.T) {
	for _, c := range []struct{ name, raw, wantErr string }{
		{"rabbit", `{"kind":"rabbitmq","prefetch":10,"delivery_limit":20,"dead_letter":true,"memory_alarm_msgs":100}`, ""},
		{"kafka", `{"kind":"kafka","partitions":6,"key":"sku","rebalance":"classic","rebalance_ms":3000,"commit":"after_process","consumer":"group"}`, ""},
		{"kafka no partitions", `{"kind":"kafka","partitions":0,"key":"sku","commit":"after_process"}`, "partitions"},
		{"kafka bad key", `{"kind":"kafka","partitions":3,"key":"buyer","commit":"after_process"}`, "key"},
		{"kafka share", `{"kind":"kafka","partitions":3,"key":"sku","commit":"after_process","consumer":"share"}`, "share"},
		{"nats", `{"kind":"nats","ack_wait_ms":2000,"max_deliver":3,"max_ack_pending":10}`, ""},
		{"nats zero", `{"kind":"nats","ack_wait_ms":0,"max_deliver":3,"max_ack_pending":10}`, "positive"},
		{"streams", `{"kind":"redis_streams","autoclaim_idle_ms":500,"autoclaim_interval_ms":100}`, ""},
		{"streams no autoclaim", `{"kind":"redis_streams","autoclaim_idle_ms":0,"autoclaim_interval_ms":0}`, ""},
		{"streams no interval", `{"kind":"redis_streams","autoclaim_idle_ms":500,"autoclaim_interval_ms":0}`, "interval"},
		{"sqs", `{"kind":"sqs","visibility_timeout_ms":1000,"max_receive_count":3,"dead_letter":true}`, ""},
		{"sqs zero", `{"kind":"sqs","visibility_timeout_ms":0,"max_receive_count":3}`, "positive"},
		{"unknown", `{"kind":"pulsar"}`, "unknown broker"},
	} {
		err := Validate(json.RawMessage(c.raw))
		if (c.wantErr == "") != (err == nil) || (err != nil && !strings.Contains(err.Error(), c.wantErr)) {
			t.Errorf("%s: Validate = %v, want error containing %q", c.name, err, c.wantErr)
		}
	}
}

func TestOpenRejectsWrongScheme(t *testing.T) {
	for kind, raw := range map[string]string{
		"kafka":         `{"kind":"kafka","partitions":1,"key":"sku","commit":"after_process"}`,
		"nats":          `{"kind":"nats","ack_wait_ms":1,"max_deliver":1,"max_ack_pending":1}`,
		"redis_streams": `{"kind":"redis_streams"}`,
	} {
		if _, err := Open(context.Background(), "amqp://h:1", json.RawMessage(raw)); err == nil {
			t.Errorf("%s accepted an amqp URL", kind)
		}
	}
}

func TestSQSEndpointMustBePrivate(t *testing.T) {
	for url, ok := range map[string]bool{
		"http://127.0.0.1:9324": true, "http://toxiproxy:9324": true, "http://10.0.0.4:9324": true,
		"http://sqs.us-east-1.amazonaws.com": false, "https://toxiproxy:9324": false, "http://8.8.8.8:9324": false,
	} {
		if err := privateSQSEndpoint(url); (err == nil) != ok {
			t.Errorf("privateSQSEndpoint(%q) = %v, want ok=%v", url, err, ok)
		}
	}
}
