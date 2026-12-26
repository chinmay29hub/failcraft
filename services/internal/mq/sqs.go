package mq

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"net/url"
	"strconv"
	"strings"
	"sync/atomic"
	"time"

	"github.com/aws/aws-sdk-go-v2/aws"
	"github.com/aws/aws-sdk-go-v2/service/sqs"
	"github.com/aws/aws-sdk-go-v2/service/sqs/types"
)

type sqsConfig struct {
	VisibilityTimeoutMS uint32 `json:"visibility_timeout_ms"`
	MaxReceiveCount     uint32 `json:"max_receive_count"`
	DeadLetter          bool   `json:"dead_letter"`
}

// elasticMQAccount is ElasticMQ's fixed account ID in queue URLs.
const elasticMQAccount = "000000000000"

func parseSQS(raw json.RawMessage) (opener, error) {
	var c sqsConfig
	if err := json.Unmarshal(raw, &c); err != nil {
		return nil, fmt.Errorf("decode sqs broker: %w", err)
	}
	if c.VisibilityTimeoutMS == 0 || c.MaxReceiveCount == 0 {
		return nil, errors.New("sqs visibility_timeout_ms and max_receive_count must be positive")
	}
	return func(ctx context.Context, rawURL string) (Bus, error) { return openSQS(ctx, rawURL, c) }, nil
}

// sqsBus talks to ElasticMQ. Unacked messages reappear after the visibility timeout; past max_receive_count they
// move to <queue>-dlq. ElasticMQ's own queue URLs name its configured address, so URLs are built from the endpoint.
type sqsBus struct {
	cfg      sqsConfig
	endpoint string
	cli      *sqs.Client
}

// privateSQSEndpoint admits http://<loopback or private IP or single-label name>[:port]: the SDK would otherwise
// sign requests for a public AWS host with the stack's static test credentials.
func privateSQSEndpoint(raw string) error {
	u, err := url.Parse(raw)
	if err != nil || u.Scheme != "http" || u.Hostname() == "" {
		return fmt.Errorf("SQS endpoint %q must be an http URL", raw)
	}
	host := u.Hostname()
	if ip := net.ParseIP(host); ip != nil {
		if ip.IsLoopback() || ip.IsPrivate() {
			return nil
		}
	} else if !strings.Contains(host, ".") {
		return nil
	}
	return fmt.Errorf("SQS endpoint host %q is not private: ElasticMQ runs inside the stack", host)
}

func openSQS(ctx context.Context, endpoint string, c sqsConfig) (Bus, error) {
	if err := privateSQSEndpoint(endpoint); err != nil {
		return nil, err
	}
	endpoint = strings.TrimRight(endpoint, "/")
	b := &sqsBus{cfg: c, endpoint: endpoint, cli: sqs.New(sqs.Options{
		BaseEndpoint: aws.String(endpoint), Region: "local", RetryMaxAttempts: 1,
		Credentials: aws.CredentialsProviderFunc(func(context.Context) (aws.Credentials, error) {
			return aws.Credentials{AccessKeyID: "failcraft", SecretAccessKey: "failcraft"}, nil
		}),
	})}
	if _, err := b.cli.ListQueues(ctx, &sqs.ListQueuesInput{MaxResults: aws.Int32(1)}); err != nil {
		return nil, err
	}
	return b, nil
}

func (b *sqsBus) url(queue string) *string {
	return aws.String(b.endpoint + "/" + elasticMQAccount + "/" + queue)
}

func (b *sqsBus) Declare(queue string) error {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	attrs := map[string]string{"VisibilityTimeout": strconv.FormatUint(uint64(max(1, (b.cfg.VisibilityTimeoutMS+999)/1000)), 10)}
	if b.cfg.DeadLetter {
		dlq := queue + "-dlq"
		if _, err := b.cli.CreateQueue(ctx, &sqs.CreateQueueInput{QueueName: aws.String(dlq)}); err != nil {
			return err
		}
		out, err := b.cli.GetQueueAttributes(ctx, &sqs.GetQueueAttributesInput{
			QueueUrl: b.url(dlq), AttributeNames: []types.QueueAttributeName{types.QueueAttributeNameQueueArn},
		})
		if err != nil {
			return err
		}
		policy, _ := json.Marshal(map[string]any{"deadLetterTargetArn": out.Attributes[string(types.QueueAttributeNameQueueArn)], "maxReceiveCount": b.cfg.MaxReceiveCount})
		attrs["RedrivePolicy"] = string(policy)
	}
	_, err := b.cli.CreateQueue(ctx, &sqs.CreateQueueInput{QueueName: aws.String(queue), Attributes: attrs})
	return err
}

func (b *sqsBus) Publish(ctx context.Context, queue string, m Message) error {
	body, err := json.Marshal(m)
	if err != nil {
		return err
	}
	_, err = b.cli.SendMessage(ctx, &sqs.SendMessageInput{QueueUrl: b.url(queue), MessageBody: aws.String(string(body))})
	return err
}

// ConsumeTracked: AckOK and NackDrop delete the message, NackRequeue makes it visible at once, CloseUnacked leaves
// it invisible until the visibility timeout.
func (b *sqsBus) ConsumeTracked(ctx context.Context, queue string, pending *atomic.Int64, h func(context.Context, Delivery) Ack) error {
	for ctx.Err() == nil {
		out, err := b.cli.ReceiveMessage(ctx, &sqs.ReceiveMessageInput{
			QueueUrl: b.url(queue), MaxNumberOfMessages: 5, WaitTimeSeconds: 1,
			MessageSystemAttributeNames: []types.MessageSystemAttributeName{types.MessageSystemAttributeNameApproximateReceiveCount},
		})
		if ctx.Err() != nil {
			return nil
		}
		if err != nil {
			return err
		}
		pending.Add(int64(len(out.Messages)))
		for i, m := range out.Messages {
			if ctx.Err() != nil {
				pending.Add(-int64(len(out.Messages) - i))
				return nil
			}
			err := b.handle(ctx, queue, m, h)
			pending.Add(-1)
			if err != nil {
				pending.Add(-int64(len(out.Messages) - i - 1))
				return err
			}
		}
	}
	return nil
}

func (b *sqsBus) handle(ctx context.Context, queue string, m types.Message, h func(context.Context, Delivery) Ack) error {
	del := func() error {
		c, cancel := settleCtx(ctx)
		defer cancel()
		_, err := b.cli.DeleteMessage(c, &sqs.DeleteMessageInput{QueueUrl: b.url(queue), ReceiptHandle: m.ReceiptHandle})
		return err
	}
	var msg Message
	if json.Unmarshal([]byte(aws.ToString(m.Body)), &msg) != nil {
		return del()
	}
	d := Delivery{Message: msg}
	if n, err := strconv.ParseInt(m.Attributes[string(types.MessageSystemAttributeNameApproximateReceiveCount)], 10, 64); err == nil && n > 1 {
		d.Count, d.Redelivered = n-1, true
	}
	switch ack := h(ctx, d); ack {
	case AckOK, NackDrop:
		return del()
	case NackRequeue:
		_, err := b.cli.ChangeMessageVisibility(ctx, &sqs.ChangeMessageVisibilityInput{
			QueueUrl: b.url(queue), ReceiptHandle: m.ReceiptHandle, VisibilityTimeout: 0,
		})
		return err
	case CloseUnacked:
		return ErrConsumerRestart
	default:
		return fmt.Errorf("invalid delivery acknowledgment %d", ack)
	}
}

func (b *sqsBus) count(ctx context.Context, queue string, name types.QueueAttributeName) (int, error) {
	out, err := b.cli.GetQueueAttributes(ctx, &sqs.GetQueueAttributesInput{QueueUrl: b.url(queue), AttributeNames: []types.QueueAttributeName{name}})
	if err != nil {
		return 0, err
	}
	return strconv.Atoi(out.Attributes[string(name)])
}

func (b *sqsBus) Ready(queue string) (int, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	return b.count(ctx, queue, types.QueueAttributeNameApproximateNumberOfMessages)
}

// Purge empties the queue and its dead-letter queue.
func (b *sqsBus) Purge(queue string) (int, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	for _, q := range []string{queue, queue + "-dlq"} {
		_, err := b.cli.PurgeQueue(ctx, &sqs.PurgeQueueInput{QueueUrl: b.url(q)})
		var missing *types.QueueDoesNotExist
		if err != nil && !(q != queue && errors.As(err, &missing)) {
			return 0, err
		}
	}
	return 0, nil
}

func (b *sqsBus) Close() error                  { return nil }
func (b *sqsBus) CloseDeadline(time.Time) error { return nil }
