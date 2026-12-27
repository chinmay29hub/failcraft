package flashsale

import (
	"strings"
	"testing"
)

func cdcDesign(t *testing.T, broker map[string]any) Design {
	t.Helper()
	raw := setBox(t, presetRaw(t, 8), "relay", func(b map[string]any) {
		b["mode"] = map[string]any{"kind": "cdc", "lag": map[string]any{"kind": "constant", "ns": 50000000}}
	})
	if broker != nil {
		raw = setBox(t, raw, "orders", func(b map[string]any) { b["broker"] = broker })
	}
	return mustDesign(t, raw)
}

func TestRenderDebeziumSinkFollowsQueueTech(t *testing.T) {
	for _, c := range []struct {
		broker map[string]any
		sink   string
	}{
		{nil, "rabbitmq"}, {kafkaBroker, "kafka"}, {natsBroker, "nats-jetstream"}, {rsBroker, "redis"},
	} {
		svcs, err := Services(cdcDesign(t, c.broker), renderOpts(t))
		if err != nil {
			t.Fatal(err)
		}
		s := byName(t, svcs, "relay")
		props := s.Files[0].Content
		if s.Kind != "outbox_relay" || !strings.Contains(props, "debezium.sink.type="+c.sink+"\n") ||
			!strings.Contains(props, "slot.name=failcraft_flashsale") || !strings.Contains(props, "plugin.name=pgoutput") ||
			!strings.Contains(props, "table.include.list=public.outbox") {
			t.Errorf("%s: %s", c.sink, props)
		}
		wantQueue := healthy
		if c.sink == "nats-jetstream" {
			wantQueue = started // the nats image has no shell, hence no health check
		}
		if s.DependsOn["pg"] != healthy || s.DependsOn["orders"] != wantQueue {
			t.Errorf("%s: depends_on %v", c.sink, s.DependsOn)
		}
		for _, want := range map[string][]string{
			"rabbitmq":       {"rabbitmq.exchange=amq.direct", "rabbitmq.routingKey=orders", "autoCreateRoutingKey=false"},
			"nats-jetstream": {"route.topic.replacement=orders.orders", "create-stream=false"},
			"redis":          {"redis.message.format=extended"},
			"kafka":          {"route.topic.replacement=orders"},
		}[c.sink] {
			if !strings.Contains(props, want) {
				t.Errorf("%s: properties lack %q", c.sink, want)
			}
		}
		for _, want := range []string{"route.by.field=payload", "format.value.schemas.enable=false", "expand.json.payload=true"} {
			if !strings.Contains(props, want) {
				t.Errorf("%s: properties lack %q", c.sink, want)
			}
		}
	}
}

func TestPostgresGetsLogicalWALOnlyWithCDC(t *testing.T) {
	cmd := func(d Design) string {
		svcs, err := Services(d, renderOpts(t))
		if err != nil {
			t.Fatal(err)
		}
		return strings.Join(byName(t, svcs, "pg").Command, " ")
	}
	if got := cmd(cdcDesign(t, nil)); !strings.Contains(got, "wal_level=logical") || !strings.Contains(got, "max_replication_slots=4") {
		t.Errorf("cdc command %q", got)
	}
	if got := cmd(mustDesign(t, presetRaw(t, 8))); strings.Contains(got, "wal_level") {
		t.Errorf("polling command %q", got)
	}
}

// Debezium runs on Kubernetes as the relay's Deployment, and Postgres starts with logical WAL there too.
func TestRenderDebeziumOnK8s(t *testing.T) {
	o := renderOpts(t)
	o.Target, o.Namespace = "k8s", "failcraft-flashsale"
	svcs, err := Services(cdcDesign(t, nil), o)
	if err != nil {
		t.Fatal(err)
	}
	relay := byName(t, svcs, "relay")
	if relay.Kind != "outbox_relay" || !strings.Contains(relay.Files[0].Content, "slot.name=failcraft_flashsale") {
		t.Errorf("relay %+v", relay)
	}
	if !strings.Contains(strings.Join(byName(t, svcs, "pg").Command, " "), "wal_level=logical") {
		t.Error("postgres lacks wal_level=logical")
	}
}
