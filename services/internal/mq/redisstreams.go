package mq

import (
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"fmt"
	"net/url"
	"strconv"
	"sync/atomic"
	"time"

	"github.com/valkey-io/valkey-go"
)

type redisStreamsConfig struct {
	AutoclaimIdleMS     uint32 `json:"autoclaim_idle_ms"`
	AutoclaimIntervalMS uint32 `json:"autoclaim_interval_ms"`
}

const (
	streamsGroup  = "workers"
	streamsMaxLen = "1000000"
)

func parseRedisStreams(raw json.RawMessage) (opener, error) {
	var c redisStreamsConfig
	if err := json.Unmarshal(raw, &c); err != nil {
		return nil, fmt.Errorf("decode redis_streams broker: %w", err)
	}
	if c.AutoclaimIdleMS > 0 && c.AutoclaimIntervalMS == 0 {
		return nil, errors.New("redis_streams autoclaim_interval_ms must be positive when autoclaim_idle_ms is set")
	}
	return func(ctx context.Context, rawURL string) (Bus, error) { return openRedisStreams(ctx, rawURL, c) }, nil
}

// streamsBus is one stream per queue read through a consumer group. A message a consumer read but never acked stays
// in the group's pending list until an autoclaim moves it (autoclaim_idle_ms 0 means nothing does).
type streamsBus struct {
	cfg    redisStreamsConfig
	client valkey.Client
}

func openRedisStreams(ctx context.Context, rawURL string, c redisStreamsConfig) (Bus, error) {
	u, err := url.Parse(rawURL)
	if err != nil || u.Scheme != "redis" || u.Host == "" {
		return nil, errBadURL
	}
	password, _ := u.User.Password()
	client, err := valkey.NewClient(valkey.ClientOption{
		InitAddress: []string{u.Host}, Password: password, ForceSingleClient: true, DisableCache: true,
	})
	if err != nil {
		return nil, err
	}
	if err := client.Do(ctx, client.B().Ping().Build()).Error(); err != nil {
		client.Close()
		return nil, err
	}
	return &streamsBus{cfg: c, client: client}, nil
}

// do runs one command: name, its keys, then the remaining arguments.
func (b *streamsBus) do(ctx context.Context, name string, keys []string, args ...string) valkey.ValkeyResult {
	return b.client.Do(ctx, b.client.B().Arbitrary(name).Keys(keys...).Args(args...).Build())
}

func (b *streamsBus) Declare(queue string) error {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	err := b.do(ctx, "XGROUP", nil, "CREATE", queue, streamsGroup, "0", "MKSTREAM").Error()
	if verr, ok := valkey.IsValkeyErr(err); ok && len(verr.Error()) >= 9 && verr.Error()[:9] == "BUSYGROUP" {
		return nil
	}
	return err
}

func (b *streamsBus) Publish(ctx context.Context, queue string, m Message) error {
	body, err := json.Marshal(m)
	if err != nil {
		return err
	}
	return b.do(ctx, "XADD", []string{queue}, "MAXLEN", "~", streamsMaxLen, "*", "d", string(body)).Error()
}

// ConsumeTracked: AckOK and NackDrop XACK; NackRequeue and CloseUnacked leave the entry pending (see streamsBus).
func (b *streamsBus) ConsumeTracked(ctx context.Context, queue string, pending *atomic.Int64, h func(context.Context, Delivery) Ack) error {
	name := rand.Text()
	interval := time.Duration(b.cfg.AutoclaimIntervalMS) * time.Millisecond
	last := time.Now()
	for ctx.Err() == nil {
		var entries []valkey.XRangeEntry
		var err error
		claimed := b.cfg.AutoclaimIdleMS > 0 && time.Since(last) >= interval
		if claimed {
			last = time.Now()
			entries, err = b.autoclaim(ctx, queue, name)
		}
		if !claimed || (err == nil && len(entries) == 0) {
			claimed = false
			entries, err = b.read(ctx, queue, name)
		}
		if ctx.Err() != nil {
			return nil
		}
		if err != nil {
			return err
		}
		pending.Add(int64(len(entries)))
		for i, e := range entries {
			if ctx.Err() != nil {
				pending.Add(-int64(len(entries) - i))
				return nil
			}
			err := b.handle(ctx, queue, e, claimed, h)
			pending.Add(-1)
			if err != nil {
				pending.Add(-int64(len(entries) - i - 1))
				return err
			}
		}
	}
	return nil
}

func (b *streamsBus) read(ctx context.Context, queue, consumer string) ([]valkey.XRangeEntry, error) {
	cmd := b.client.B().Arbitrary("XREADGROUP").Args("GROUP", streamsGroup, consumer, "COUNT", "10", "BLOCK", "500", "STREAMS", queue, ">").Blocking()
	res, err := b.client.Do(ctx, cmd).AsXRead()
	if valkey.IsValkeyNil(err) {
		return nil, nil
	}
	return res[queue], err
}

func (b *streamsBus) autoclaim(ctx context.Context, queue, consumer string) ([]valkey.XRangeEntry, error) {
	idle := strconv.FormatUint(uint64(b.cfg.AutoclaimIdleMS), 10)
	reply, err := b.do(ctx, "XAUTOCLAIM", []string{queue}, streamsGroup, consumer, idle, "0-0", "COUNT", "10").ToArray()
	if err != nil || len(reply) < 2 {
		return nil, err
	}
	return reply[1].AsXRange()
}

func (b *streamsBus) handle(ctx context.Context, queue string, e valkey.XRangeEntry, claimed bool, h func(context.Context, Delivery) Ack) error {
	ack := func() error {
		c, cancel := settleCtx(ctx)
		defer cancel()
		return b.do(c, "XACK", []string{queue}, streamsGroup, e.ID).Error()
	}
	var msg Message
	body, ok := e.FieldValues["d"] // the publisher's field; Debezium's extended format puts the message in "value"
	if !ok {
		body = e.FieldValues["value"]
	}
	if json.Unmarshal([]byte(body), &msg) != nil {
		return ack()
	}
	d := Delivery{Message: msg, Redelivered: claimed}
	if claimed {
		d.Count = 1
	}
	switch a := h(ctx, d); a {
	case AckOK, NackDrop:
		return ack()
	case NackRequeue:
		return nil
	case CloseUnacked:
		return ErrConsumerRestart
	default:
		return fmt.Errorf("invalid delivery acknowledgment %d", a)
	}
}

// groupInfo reads the group's undelivered entries ("lag") and its pending-list length.
func (b *streamsBus) groupInfo(ctx context.Context, queue string) (lag, pending int64, err error) {
	groups, err := b.do(ctx, "XINFO", nil, "GROUPS", queue).ToArray()
	if err != nil {
		return 0, 0, err
	}
	for _, g := range groups {
		fields, err := g.AsMap()
		if err != nil {
			return 0, 0, err
		}
		nf := fields["name"]
		if name, _ := nf.ToString(); name != streamsGroup {
			continue
		}
		pf := fields["pending"]
		if pending, err = pf.AsInt64(); err != nil {
			return 0, 0, err
		}
		lf := fields["lag"]
		if lag, err = lf.AsInt64(); err != nil && !valkey.IsValkeyNil(err) {
			return 0, 0, err
		}
		return lag, pending, nil
	}
	return 0, 0, errors.New("consumer group missing")
}

func (b *streamsBus) Ready(queue string) (int, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	lag, _, err := b.groupInfo(ctx, queue)
	return int(lag), err
}

// Purge deletes the stream, which drops the group and its pending list, then recreates the group.
func (b *streamsBus) Purge(queue string) (int, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	n, err := b.do(ctx, "DEL", []string{queue}).AsInt64()
	if err != nil {
		return 0, err
	}
	return int(n), b.Declare(queue)
}

func (b *streamsBus) Close() error {
	b.client.Close()
	return nil
}

func (b *streamsBus) CloseDeadline(time.Time) error { return b.Close() }
