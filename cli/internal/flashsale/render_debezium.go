package flashsale

import (
	"encoding/json"
	"fmt"
	"net"
	"strings"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// SlotName is the replication slot Debezium owns; `down` and Reset drop it so WAL does not pile up.
const SlotName = "failcraft_flashsale"

// hasCDCRelay reports whether the design has an outbox_relay in cdc mode, which needs logical WAL on Postgres.
func (r *renderer) hasCDCRelay() bool {
	for _, b := range r.d.Boxes {
		if b.Kind == "outbox_relay" && relayIsCDC(b) {
			return true
		}
	}
	return false
}

// IsCDCRelay reports an outbox_relay box that runs as Debezium Server.
func IsCDCRelay(b Box) bool { return b.Kind == "outbox_relay" && relayIsCDC(b) }

func relayIsCDC(b Box) bool {
	var c struct {
		Mode designKind `json:"mode"`
	}
	return json.Unmarshal(b.Raw, &c) == nil && c.Mode.Kind == "cdc"
}

// debezium renders Debezium Server instead of the polling relay. The outbox router SMT turns each outbox row
// into one message on the queue box's queue; the sink follows the queue box's broker.
func (r *renderer) debezium(b Box) ([]stack.Service, error) {
	src, ok := r.link(b.ID, outboxRole)
	if !ok {
		return nil, fmt.Errorf("box %s: missing %s link", b.ID, outboxRole)
	}
	pg, err := r.upstreamPostgres(src)
	if err != nil || pg.Kind != "postgres" {
		return nil, fmt.Errorf("box %s: cdc reads a Postgres outbox", b.ID)
	}
	q, ok := r.link(b.ID, producerRole)
	if !ok {
		return nil, fmt.Errorf("box %s: outbox relay needs a queue_producer link", b.ID)
	}
	var qc struct {
		Broker designKind `json:"broker"`
	}
	if json.Unmarshal(q.Raw, &qc) != nil {
		return nil, fmt.Errorf("box %s: needs a broker", q.ID)
	}
	sink, err := r.debeziumSink(qc.Broker.Kind, r.proxyAddr(producerRole, q.ID), q.ID)
	topic := q.ID
	if qc.Broker.Kind == "nats" {
		topic += ".orders" // services/internal/mq natsSubject: the stream the consumers declare holds this subject
	}
	if err != nil {
		return nil, fmt.Errorf("box %s: %w", b.ID, err)
	}
	s, err := r.base(b, b.ID, b.Kind, "debezium-server")
	if err != nil {
		return nil, err
	}
	props := strings.Join(append([]string{
		"debezium.source.connector.class=io.debezium.connector.postgresql.PostgresConnector",
		"debezium.source.plugin.name=pgoutput",
		"debezium.source.database.hostname=" + pg.ID,
		"debezium.source.database.port=5432",
		"debezium.source.database.user=failcraft",
		"debezium.source.database.password=" + r.o.Secrets.PGSuper,
		"debezium.source.database.dbname=failcraft",
		"debezium.source.topic.prefix=failcraft",
		"debezium.source.slot.name=" + SlotName,
		"debezium.source.publication.name=" + SlotName,
		"debezium.source.publication.autocreate.mode=filtered",
		"debezium.source.table.include.list=public.outbox",
		"debezium.source.snapshot.mode=no_data",
		"debezium.source.offset.storage.file.filename=/tmp/offsets.dat",
		"debezium.source.offset.flush.interval.ms=1000", // a kill between a publish and the next flush replays the batch: at-least-once, as in production
		"debezium.source.poll.interval.ms=50",
		"debezium.transforms=outbox",
		"debezium.transforms.outbox.type=io.debezium.transforms.outbox.EventRouter",
		"debezium.transforms.outbox.table.field.event.id=id",
		"debezium.transforms.outbox.table.field.event.key=order_id",
		"debezium.transforms.outbox.table.field.event.payload=payload",
		"debezium.transforms.outbox.table.expand.json.payload=true",
		// The router wants a STRING field to route on; the outbox has none but the jsonb payload, whose text every row routes to the one queue.
		"debezium.transforms.outbox.route.by.field=payload",
		"debezium.transforms.outbox.route.topic.regex=(?s).*",
		"debezium.transforms.outbox.route.topic.replacement=" + topic,
		"debezium.format.value=json",
		"debezium.format.key=json",
		"debezium.format.value.schemas.enable=false",
		"debezium.format.key.schemas.enable=false",
		"quarkus.http.port=8080",
	}, sink...), "\n") + "\n"
	s.Files = []stack.File{{Target: "/debezium/config/application.properties", Content: props}}
	s.DependsOn = map[string]string{pg.ID: healthy, q.ID: queueUp(qc.Broker.Kind)}
	s.Ports = []int{8080}
	s.Health = &stack.Health{Test: []string{"CMD", "curl", "-sf", "http://127.0.0.1:8080/q/health"}, IntervalS: 3, TimeoutS: 5, Retries: 40}
	s.MemEstimateMiB = 400
	return []stack.Service{s}, nil
}

// debeziumSink returns the sink properties for a broker kind. addr is host:port.
func (r *renderer) debeziumSink(kind, addr, queue string) ([]string, error) {
	switch kind {
	case "rabbitmq":
		host, port, _ := net.SplitHostPort(addr)
		return []string{"debezium.sink.type=rabbitmq", "debezium.sink.rabbitmq.connection.host=" + host, "debezium.sink.rabbitmq.connection.port=" + port,
			"debezium.sink.rabbitmq.connection.username=failcraft", "debezium.sink.rabbitmq.connection.password=" + r.o.Secrets.RabbitMQ,
			// The sink cannot publish to the default exchange; Declare binds the queue to amq.direct, and the queue is not the sink's to declare.
			"debezium.sink.rabbitmq.exchange=amq.direct", "debezium.sink.rabbitmq.routingKey=" + queue, "debezium.sink.rabbitmq.autoCreateRoutingKey=false"}, nil
	case "kafka", "redpanda":
		return []string{"debezium.sink.type=kafka", "debezium.sink.kafka.producer.bootstrap.servers=" + addr,
			"debezium.sink.kafka.producer.key.serializer=org.apache.kafka.common.serialization.StringSerializer",
			"debezium.sink.kafka.producer.value.serializer=org.apache.kafka.common.serialization.StringSerializer"}, nil
	case "nats":
		// The consumers' Declare owns the stream (a second one over the same subject is refused), so the sink only publishes.
		return []string{"debezium.sink.type=nats-jetstream", "debezium.sink.nats-jetstream.url=nats://" + addr,
			"debezium.sink.nats-jetstream.auth.user=failcraft", "debezium.sink.nats-jetstream.auth.password=" + r.o.Secrets.RabbitMQ,
			"debezium.sink.nats-jetstream.create-stream=false"}, nil
	case "redis_streams":
		// extended puts the key and the value in the entry's fields "key" and "value"; the compact default makes the key a field name.
		return []string{"debezium.sink.type=redis", "debezium.sink.redis.address=" + addr, "debezium.sink.redis.password=" + r.o.Secrets.Valkey,
			"debezium.sink.redis.message.format=extended"}, nil
	}
	return nil, fmt.Errorf("broker %q has no Debezium sink", kind)
}
