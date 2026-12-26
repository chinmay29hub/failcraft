package flashsale

import (
	"context"
	"errors"
	"net"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/aws/aws-sdk-go-v2/aws"
	"github.com/aws/aws-sdk-go-v2/service/sqs"
	"github.com/aws/aws-sdk-go-v2/service/sqs/types"
	"github.com/nats-io/nats.go"
	"github.com/nats-io/nats.go/jetstream"
	"github.com/twmb/franz-go/pkg/kadm"
	"github.com/twmb/franz-go/pkg/kgo"
	"github.com/valkey-io/valkey-go"
)

// QueueGauges reads one queue's undelivered ("ready") and delivered-but-unacknowledged counts. RabbitAdmin is one;
// the others read Kafka/Redpanda, NATS JetStream, Redis Streams and ElasticMQ. The group, durable and stream names
// match the ones services/internal/mq creates.
type QueueGauges interface {
	Queue(ctx context.Context, name string) (ready, unacked int, err error)
}

const (
	gaugeTimeout = 2 * time.Second
	deadSuffix   = ".dlq"
)

// KafkaAdmin reads consumer lag. Addr is the published broker port: the broker advertises its compose name,
// which the host cannot resolve, so every connection dials Addr.
type KafkaAdmin struct {
	Addr string
	once sync.Once
	cl   *kgo.Client
	err  error
}

func (k *KafkaAdmin) Queue(ctx context.Context, name string) (int, int, error) {
	k.once.Do(func() {
		k.cl, k.err = kgo.NewClient(kgo.SeedBrokers(k.Addr), kgo.Dialer(func(ctx context.Context, network, _ string) (net.Conn, error) {
			return (&net.Dialer{Timeout: gaugeTimeout}).DialContext(ctx, network, k.Addr)
		}))
	})
	if k.err != nil {
		return 0, 0, k.err
	}
	ctx, cancel := context.WithTimeout(ctx, gaugeTimeout)
	defer cancel()
	adm := kadm.NewClient(k.cl)
	ends, err := adm.ListEndOffsets(ctx, name)
	if err == nil {
		err = ends.Error()
	}
	if err != nil {
		return 0, 0, err
	}
	done, err := adm.FetchOffsets(ctx, name+"-workers")
	if err != nil {
		return 0, 0, err
	}
	var lag int64
	ends.Each(func(o kadm.ListedOffset) {
		c, _ := done.Lookup(o.Topic, o.Partition)
		lag += o.Offset - max(c.At, 0)
	})
	return int(lag), 0, nil
}

// NATSAdmin reads the durable consumer's pending and ack-pending counts.
type NATSAdmin struct {
	URL  string // nats://user:password@host:port
	once sync.Once
	js   jetstream.JetStream
	err  error
}

func (n *NATSAdmin) Queue(ctx context.Context, name string) (int, int, error) {
	n.once.Do(func() {
		nc, err := nats.Connect(n.URL, nats.Timeout(gaugeTimeout), nats.MaxReconnects(-1))
		if err == nil {
			n.js, err = jetstream.New(nc)
		}
		n.err = err
	})
	if n.err != nil {
		return 0, 0, n.err
	}
	ctx, cancel := context.WithTimeout(ctx, gaugeTimeout)
	defer cancel()
	cons, err := n.js.Consumer(ctx, name, "workers")
	if err != nil {
		return 0, 0, err
	}
	info, err := cons.Info(ctx)
	if err != nil {
		return 0, 0, err
	}
	return int(info.NumPending), info.NumAckPending, nil //nolint:gosec // bounded by the stream
}

// StreamsAdmin reads the consumer group's lag and pending-list length.
type StreamsAdmin struct {
	Addr, Password string
	once           sync.Once
	cl             valkey.Client
	err            error
}

func (s *StreamsAdmin) Queue(ctx context.Context, name string) (int, int, error) {
	s.once.Do(func() {
		s.cl, s.err = valkey.NewClient(valkey.ClientOption{
			InitAddress: []string{s.Addr}, Password: s.Password, ForceSingleClient: true, DisableCache: true,
		})
	})
	if s.err != nil {
		return 0, 0, s.err
	}
	ctx, cancel := context.WithTimeout(ctx, gaugeTimeout)
	defer cancel()
	groups, err := s.cl.Do(ctx, s.cl.B().Arbitrary("XINFO").Args("GROUPS", name).Build()).ToArray()
	if err != nil {
		return 0, 0, err
	}
	for _, g := range groups {
		fields, err := g.AsMap()
		if err != nil {
			return 0, 0, err
		}
		nf, pf, lf := fields["name"], fields["pending"], fields["lag"]
		if got, _ := nf.ToString(); got != "workers" {
			continue
		}
		pending, err := pf.AsInt64()
		if err != nil {
			return 0, 0, err
		}
		lag, err := lf.AsInt64()
		if err != nil && !valkey.IsValkeyNil(err) {
			return 0, 0, err
		}
		return int(lag), int(pending), nil
	}
	return 0, 0, errors.New("consumer group workers not found")
}

// SQSAdmin reads ElasticMQ's visible and in-flight message counts. A "<queue>.dlq" name reads "<queue>-dlq".
type SQSAdmin struct {
	Endpoint string // http://host:port, the stack's published port
	once     sync.Once
	cli      *sqs.Client
}

func (s *SQSAdmin) Queue(ctx context.Context, name string) (int, int, error) {
	s.once.Do(func() {
		s.cli = sqs.New(sqs.Options{
			BaseEndpoint: aws.String(s.Endpoint), Region: "local", RetryMaxAttempts: 1,
			Credentials: aws.CredentialsProviderFunc(func(context.Context) (aws.Credentials, error) {
				return aws.Credentials{AccessKeyID: "failcraft", SecretAccessKey: "failcraft"}, nil
			}),
		})
	})
	ctx, cancel := context.WithTimeout(ctx, gaugeTimeout)
	defer cancel()
	if base, dead := strings.CutSuffix(name, deadSuffix); dead {
		name = base + "-dlq"
	}
	out, err := s.cli.GetQueueAttributes(ctx, &sqs.GetQueueAttributesInput{
		QueueUrl: aws.String(strings.TrimRight(s.Endpoint, "/") + "/000000000000/" + name),
		AttributeNames: []types.QueueAttributeName{
			types.QueueAttributeNameApproximateNumberOfMessages, types.QueueAttributeNameApproximateNumberOfMessagesNotVisible,
		},
	})
	if err != nil {
		return 0, 0, err
	}
	ready, _ := strconv.Atoi(out.Attributes[string(types.QueueAttributeNameApproximateNumberOfMessages)])
	unacked, _ := strconv.Atoi(out.Attributes[string(types.QueueAttributeNameApproximateNumberOfMessagesNotVisible)])
	return ready, unacked, nil
}
