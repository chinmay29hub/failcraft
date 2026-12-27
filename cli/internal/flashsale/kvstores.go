package flashsale

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"strconv"

	"github.com/aws/aws-sdk-go-v2/aws"
	"github.com/aws/aws-sdk-go-v2/service/dynamodb"
	"github.com/aws/aws-sdk-go-v2/service/dynamodb/types"
	"github.com/bradfitz/gomemcache/memcache"
)

// StockKV is what a run needs of a key-value stock store: reset it to the scenario's stock between runs and
// read the stock back.
type StockKV interface {
	Reset(ctx context.Context, skus map[string]int64, lagMS, jitterMS uint32) error
	SnapshotValues(ctx context.Context, skus []string) (map[string]int64, error)
	Values(ctx context.Context, skus []string) (map[string]int64, error)
}

// ManagedKV returns the run driver of the design's cache_kv or nosql store: Valkey or Redis (ManagedValkey),
// Memcached or DynamoDB Local. It is nil when the design has none.
func ManagedKV(d Design, endpoints map[string]map[int]string, password string, proxies ValkeyProxies) (StockKV, uint32, uint32, error) {
	for _, b := range d.Boxes {
		kt := KindTech{b.Kind, techOf(b)}
		switch kt {
		case KindTech{"cache_kv", "memcached"}:
			addr := endpoints[b.ID][11211]
			if addr == "" {
				return nil, 0, 0, fmt.Errorf("Memcached %s has no published port", b.ID)
			}
			return &memcachedKV{mc: memcache.New(addr)}, 0, 0, nil
		case KindTech{"nosql", "dynamodb"}:
			addr := endpoints[b.ID][dynamoPort]
			if addr == "" {
				return nil, 0, 0, fmt.Errorf("DynamoDB Local %s has no published port", b.ID)
			}
			return newDynamoKV("http://"+addr, dynamoBuckets(b)), 0, 0, nil
		}
	}
	v, lag, jitter, err := ManagedValkey(d, endpoints, password, proxies)
	if v == nil {
		return nil, lag, jitter, err // not a typed nil in the interface
	}
	return v, lag, jitter, err
}

const (
	mcStockKey = "failcraft:stock:"
	dynamoPort = 8000
	dynTable   = "failcraft_stock"
)

type memcachedKV struct{ mc *memcache.Client }

func (m *memcachedKV) Reset(_ context.Context, skus map[string]int64, _, _ uint32) error {
	for sku, n := range skus {
		if err := m.mc.Set(&memcache.Item{Key: mcStockKey + sku, Value: []byte(strconv.FormatInt(n, 10))}); err != nil {
			return fmt.Errorf("seed Memcached stock: %w", err)
		}
	}
	return nil
}

func (m *memcachedKV) SnapshotValues(ctx context.Context, skus []string) (map[string]int64, error) {
	return m.Values(ctx, skus)
}

func (m *memcachedKV) Values(_ context.Context, skus []string) (map[string]int64, error) {
	out := make(map[string]int64, len(skus))
	for _, sku := range skus {
		it, err := m.mc.Get(mcStockKey + sku)
		if errors.Is(err, memcache.ErrCacheMiss) {
			continue
		}
		if err != nil {
			return nil, err
		}
		if out[sku], err = strconv.ParseInt(string(it.Value), 10, 64); err != nil {
			return nil, err
		}
	}
	return out, nil
}

func dynamoBuckets(b Box) int {
	var c struct {
		Strategy struct {
			Buckets int `json:"buckets"`
		} `json:"strategy"`
	}
	_ = json.Unmarshal(b.Raw, &c)
	return max(1, c.Strategy.Buckets)
}

type dynamoKV struct {
	cli     *dynamodb.Client
	buckets int
}

// newDynamoKV talks to the stack's own DynamoDB Local on its published loopback port.
func newDynamoKV(endpoint string, buckets int) *dynamoKV {
	return &dynamoKV{buckets: buckets, cli: dynamodb.New(dynamodb.Options{
		BaseEndpoint: aws.String(endpoint), Region: "local",
		Credentials: aws.CredentialsProviderFunc(func(context.Context) (aws.Credentials, error) {
			return aws.Credentials{AccessKeyID: "failcraft", SecretAccessKey: "failcraft"}, nil
		}),
	})}
}

func (d *dynamoKV) item(sku string, b int) string {
	if d.buckets == 1 {
		return sku
	}
	return sku + "#" + strconv.Itoa(b)
}

func dynKey(pk string) map[string]types.AttributeValue {
	return map[string]types.AttributeValue{"pk": &types.AttributeValueMemberS{Value: pk}}
}

// Reset recreates the table, so nothing of the previous run survives, and splits each SKU's stock over its buckets.
func (d *dynamoKV) Reset(ctx context.Context, skus map[string]int64, _, _ uint32) error {
	if _, err := d.cli.DeleteTable(ctx, &dynamodb.DeleteTableInput{TableName: aws.String(dynTable)}); err != nil {
		var nf *types.ResourceNotFoundException
		if !errors.As(err, &nf) {
			return fmt.Errorf("reset DynamoDB table: %w", err)
		}
	}
	if _, err := d.cli.CreateTable(ctx, &dynamodb.CreateTableInput{
		TableName:            aws.String(dynTable),
		KeySchema:            []types.KeySchemaElement{{AttributeName: aws.String("pk"), KeyType: types.KeyTypeHash}},
		AttributeDefinitions: []types.AttributeDefinition{{AttributeName: aws.String("pk"), AttributeType: types.ScalarAttributeTypeS}},
		BillingMode:          types.BillingModePayPerRequest,
	}); err != nil {
		return fmt.Errorf("create DynamoDB table: %w", err)
	}
	for sku, n := range skus {
		for b := range d.buckets {
			share := n / int64(d.buckets)
			if int64(b) < n%int64(d.buckets) {
				share++
			}
			item := dynKey(d.item(sku, b))
			item["stock"] = &types.AttributeValueMemberN{Value: strconv.FormatInt(share, 10)}
			if _, err := d.cli.PutItem(ctx, &dynamodb.PutItemInput{TableName: aws.String(dynTable), Item: item}); err != nil {
				return fmt.Errorf("seed DynamoDB stock: %w", err)
			}
		}
	}
	return nil
}

func (d *dynamoKV) SnapshotValues(ctx context.Context, skus []string) (map[string]int64, error) {
	return d.Values(ctx, skus)
}

func (d *dynamoKV) Values(ctx context.Context, skus []string) (map[string]int64, error) {
	out := make(map[string]int64, len(skus))
	for _, sku := range skus {
		for b := range d.buckets {
			r, err := d.cli.GetItem(ctx, &dynamodb.GetItemInput{TableName: aws.String(dynTable), Key: dynKey(d.item(sku, b)), ConsistentRead: aws.Bool(true)})
			if err != nil {
				return nil, err
			}
			if v, ok := r.Item["stock"].(*types.AttributeValueMemberN); ok {
				n, _ := strconv.ParseInt(v.Value, 10, 64)
				out[sku] += n
			}
		}
	}
	return out, nil
}
