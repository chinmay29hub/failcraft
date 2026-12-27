package mq

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"net/url"
	"strconv"
	"sync"
	"sync/atomic"
	"time"

	"github.com/twmb/franz-go/pkg/kadm"
	"github.com/twmb/franz-go/pkg/kerr"
	"github.com/twmb/franz-go/pkg/kgo"
)

type kafkaConfig struct {
	Partitions uint32 `json:"partitions"`
	Key        string `json:"key"`
	Rebalance  string `json:"rebalance"`
	Commit     string `json:"commit"`
	Consumer   string `json:"consumer"`
}

func parseKafka(raw json.RawMessage) (opener, error) {
	var c kafkaConfig
	if err := json.Unmarshal(raw, &c); err != nil {
		return nil, fmt.Errorf("decode kafka broker: %w", err)
	}
	switch {
	case c.Partitions == 0 || c.Partitions > 1024:
		return nil, errors.New("kafka partitions must be between 1 and 1024")
	case c.Key != "sku" && c.Key != "order":
		return nil, fmt.Errorf("kafka key %q must be sku or order", c.Key)
	case c.Commit != "after_process" && c.Commit != "before_process":
		return nil, fmt.Errorf("kafka commit %q must be after_process or before_process", c.Commit)
	case c.Consumer == "share":
		return nil, errors.New("kafka share groups run in simulation only")
	}
	return func(ctx context.Context, rawURL string) (Bus, error) { return openKafka(ctx, rawURL, c) }, nil
}

// kafkaBus keys records by SKU (or order) and consumes as one group per queue. Redpanda speaks the same protocol.
type kafkaBus struct {
	cfg  kafkaConfig
	addr string

	mu   sync.Mutex
	prod *kgo.Client
}

func kafkaClient(addr string, opts ...kgo.Opt) (*kgo.Client, error) {
	// The broker advertises its compose-network name, which a toxiproxy hop or the host cannot resolve: always dial the seed.
	dial := func(ctx context.Context, network, _ string) (net.Conn, error) {
		return (&net.Dialer{Timeout: 5 * time.Second}).DialContext(ctx, network, addr)
	}
	return kgo.NewClient(append([]kgo.Opt{kgo.SeedBrokers(addr), kgo.Dialer(dial), kgo.RequiredAcks(kgo.AllISRAcks())}, opts...)...)
}

func openKafka(ctx context.Context, rawURL string, c kafkaConfig) (Bus, error) {
	u, err := url.Parse(rawURL)
	if err != nil || u.Scheme != "kafka" || u.Host == "" {
		return nil, errBadURL
	}
	b := &kafkaBus{cfg: c, addr: u.Host}
	if b.prod, err = kafkaClient(b.addr); err != nil {
		return nil, err
	}
	if err := b.prod.Ping(ctx); err != nil {
		b.prod.Close()
		return nil, err
	}
	return b, nil
}

func (b *kafkaBus) producer() *kgo.Client {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.prod
}

func (b *kafkaBus) Declare(queue string) error {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	res, err := kadm.NewClient(b.producer()).CreateTopic(ctx, int32(b.cfg.Partitions), 1, nil, queue) //nolint:gosec // validated <= 1024
	if err == nil && res.Err != nil {
		err = res.Err
	}
	if errors.Is(err, kerr.TopicAlreadyExists) { // replicas declare the same topic at the same time
		return nil
	}
	return err
}

func (b *kafkaBus) Publish(ctx context.Context, queue string, m Message) error {
	body, err := json.Marshal(m)
	if err != nil {
		return err
	}
	key := m.SKU
	if b.cfg.Key == "order" {
		key = strconv.FormatUint(m.Order, 10)
	}
	return b.producer().ProduceSync(ctx, &kgo.Record{Topic: queue, Key: []byte(key), Value: body}).FirstErr()
}

// group is the consumer group of a queue.
func group(queue string) string { return queue + "-workers" }

// ConsumeTracked maps acks onto offsets: AckOK commits, NackRequeue retries the record in place (a partition cannot
// skip ahead), NackDrop commits and moves on, CloseUnacked leaves the group without committing so another member re-reads it.
func (b *kafkaBus) ConsumeTracked(ctx context.Context, queue string, pending *atomic.Int64, h func(context.Context, Delivery) Ack) error {
	opts := []kgo.Opt{kgo.SessionTimeout(10 * time.Second)}
	if b.cfg.Rebalance == "consumer" {
		opts = append(opts, kgo.Balancers(kgo.StickyBalancer()), kgo.ServerSideBalancer())
	}
	cl, err := kafkaClient(b.addr, append(opts, kgo.ConsumerGroup(group(queue)), kgo.ConsumeTopics(queue), kgo.DisableAutoCommit(),
		kgo.FetchMaxWait(250*time.Millisecond), kgo.ConsumeResetOffset(kgo.NewOffset().AtStart()))...)
	if err != nil {
		return err
	}
	defer cl.Close()
	for ctx.Err() == nil {
		fetches := cl.PollRecords(ctx, 50)
		if ctx.Err() != nil {
			return nil
		}
		if fetches.IsClientClosed() {
			return errors.New("kafka client closed")
		}
		if errs := fetches.Errors(); len(errs) > 0 {
			return errs[0].Err
		}
		recs := fetches.Records()
		pending.Add(int64(len(recs)))
		for i, r := range recs {
			if ctx.Err() != nil {
				pending.Add(-int64(len(recs) - i))
				return nil
			}
			err := b.handle(ctx, cl, r, h)
			pending.Add(-1)
			if err != nil {
				pending.Add(-int64(len(recs) - i - 1))
				return err
			}
		}
	}
	return nil
}

func (b *kafkaBus) handle(ctx context.Context, cl *kgo.Client, r *kgo.Record, h func(context.Context, Delivery) Ack) error {
	commit := func() error {
		c, cancel := settleCtx(ctx)
		defer cancel()
		return cl.CommitRecords(c, r)
	}
	var msg Message
	if err := json.Unmarshal(r.Value, &msg); err != nil {
		return commit()
	}
	if b.cfg.Commit == "before_process" {
		if err := commit(); err != nil {
			return err
		}
	}
	for count := int64(0); ; count++ {
		switch ack := h(ctx, Delivery{Message: msg, Count: count, Redelivered: count > 0}); ack {
		case AckOK, NackDrop:
			if b.cfg.Commit == "before_process" {
				return nil
			}
			return commit()
		case NackRequeue:
			select {
			case <-ctx.Done():
				return nil
			case <-time.After(50 * time.Millisecond):
			}
		case CloseUnacked:
			return ErrConsumerRestart
		default:
			return fmt.Errorf("invalid delivery acknowledgment %d", ack)
		}
	}
}

// Ready is the consumer lag: end offsets minus the group's committed offsets.
func (b *kafkaBus) Ready(queue string) (int, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	adm := kadm.NewClient(b.producer())
	ends, err := adm.ListEndOffsets(ctx, queue)
	if err != nil {
		return 0, err
	}
	if err := ends.Error(); err != nil {
		return 0, err
	}
	done, err := adm.FetchOffsets(ctx, group(queue))
	if err != nil {
		return 0, err
	}
	var lag int64
	ends.Each(func(o kadm.ListedOffset) {
		c, _ := done.Lookup(o.Topic, o.Partition)
		lag += o.Offset - max(c.At, 0)
	})
	return int(lag), nil
}

// Purge deletes the topic and the group, recreates the topic, and replaces the producer (its idempotent sequence
// numbers belong to the deleted partitions).
func (b *kafkaBus) Purge(queue string) (int, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	adm := kadm.NewClient(b.producer())
	if _, err := adm.DeleteTopics(ctx, queue); err != nil {
		return 0, err
	}
	_, _ = adm.DeleteGroups(ctx, group(queue)) // absent, or still joined by a consumer that will stop
	fresh, err := kafkaClient(b.addr)
	if err != nil {
		return 0, err
	}
	b.mu.Lock()
	old := b.prod
	b.prod = fresh
	b.mu.Unlock()
	old.Close()
	for { // topic deletion is asynchronous: creation fails until it finishes
		err := b.Declare(queue)
		if err == nil {
			return 0, nil
		}
		select {
		case <-ctx.Done():
			return 0, err
		case <-time.After(200 * time.Millisecond):
		}
	}
}

func (b *kafkaBus) Close() error {
	b.producer().Close()
	return nil
}

func (b *kafkaBus) CloseDeadline(time.Time) error { return b.Close() }
