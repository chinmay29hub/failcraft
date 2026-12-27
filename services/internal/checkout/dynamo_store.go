package checkout

import (
	"context"
	"errors"
	"fmt"
	"math/rand/v2"
	"net"
	"net/url"
	"strconv"
	"strings"
	"sync/atomic"

	"github.com/aws/aws-sdk-go-v2/aws"
	"github.com/aws/aws-sdk-go-v2/service/dynamodb"
	"github.com/aws/aws-sdk-go-v2/service/dynamodb/types"
)

const dynamoTable = "failcraft_stock"

// DynamoStock keeps SKU stock in DynamoDB Local: UpdateItem SET stock = stock - :q under the condition
// stock >= :q, so it never oversells. With buckets > 1 a SKU is N items "sku#b" and a reserve tries them from a
// random start. DynamoDB Local ignores provisioned throughput, so the per-item write limit is model-only.
type DynamoStock struct {
	cli      *dynamodb.Client
	buckets  int
	inflight atomic.Int64
}

// NewDynamoStock refuses any endpoint that is not a private http URL: the SDK would otherwise sign requests
// for a public AWS host with the stack's static test credentials.
func NewDynamoStock(endpoint string, buckets uint32) (*DynamoStock, error) {
	if err := privateEndpoint(endpoint); err != nil {
		return nil, err
	}
	cli := dynamodb.New(dynamodb.Options{
		BaseEndpoint: aws.String(endpoint), Region: "local",
		Credentials: aws.CredentialsProviderFunc(func(context.Context) (aws.Credentials, error) {
			return aws.Credentials{AccessKeyID: "failcraft", SecretAccessKey: "failcraft"}, nil
		}),
	})
	return &DynamoStock{cli: cli, buckets: max(1, int(buckets))}, nil
}

// privateEndpoint admits http://<loopback or private IP or single-label name>[:port]: the Compose service name
// of the DynamoDB Local container, or a published loopback port in tests.
func privateEndpoint(raw string) error {
	u, err := url.Parse(raw)
	if err != nil || u.Scheme != "http" || u.Hostname() == "" {
		return fmt.Errorf("DynamoDB endpoint %q must be an http URL", raw)
	}
	host := u.Hostname()
	if ip := net.ParseIP(host); ip != nil {
		if ip.IsLoopback() || ip.IsPrivate() {
			return nil
		}
	} else if !strings.Contains(host, ".") {
		return nil
	}
	return fmt.Errorf("DynamoDB endpoint host %q is not private: DynamoDB Local runs inside the stack", host)
}

func (d *DynamoStock) item(sku string, b int) string {
	if d.buckets == 1 {
		return sku
	}
	return sku + "#" + strconv.Itoa(b)
}

func pkey(pk string) map[string]types.AttributeValue {
	return map[string]types.AttributeValue{"pk": &types.AttributeValueMemberS{Value: pk}}
}

func num(n int64) types.AttributeValue {
	return &types.AttributeValueMemberN{Value: strconv.FormatInt(n, 10)}
}

func (d *DynamoStock) Reserve(ctx context.Context, sku string, qty int64) (bool, error) {
	if qty <= 0 {
		return false, errors.New("reserve quantity must be positive")
	}
	d.inflight.Add(1)
	defer d.inflight.Add(-1)
	start := rand.IntN(d.buckets) //nolint:gosec // probe order, not a secret
	for i := range d.buckets {
		_, err := d.cli.UpdateItem(ctx, &dynamodb.UpdateItemInput{
			TableName: aws.String(dynamoTable), Key: pkey(d.item(sku, (start+i)%d.buckets)),
			UpdateExpression:          aws.String("SET stock = stock - :q"),
			ConditionExpression:       aws.String("stock >= :q"),
			ExpressionAttributeValues: map[string]types.AttributeValue{":q": num(qty)},
		})
		var cond *types.ConditionalCheckFailedException
		switch {
		case err == nil:
			return true, nil
		case !errors.As(err, &cond):
			return false, err
		}
	}
	return false, nil
}

// ReleaseOnce puts the stock back and writes its marker in one transaction, so a retry cannot add it twice.
func (d *DynamoStock) ReleaseOnce(ctx context.Context, sku string, qty int64, operation string) error {
	if qty <= 0 || operation == "" {
		return errors.New("release requires a positive quantity and operation ID")
	}
	_, err := d.cli.TransactWriteItems(ctx, &dynamodb.TransactWriteItemsInput{TransactItems: []types.TransactWriteItem{
		{Put: &types.Put{TableName: aws.String(dynamoTable), Item: pkey("restored#" + operation),
			ConditionExpression: aws.String("attribute_not_exists(pk)")}},
		{Update: &types.Update{TableName: aws.String(dynamoTable), Key: pkey(d.item(sku, 0)),
			UpdateExpression:          aws.String("SET stock = stock + :q"),
			ExpressionAttributeValues: map[string]types.AttributeValue{":q": num(qty)}}},
	}})
	var cancelled *types.TransactionCanceledException
	if errors.As(err, &cancelled) {
		for _, r := range cancelled.CancellationReasons {
			if aws.ToString(r.Code) == "ConditionalCheckFailed" {
				return nil // the marker exists: already restored
			}
		}
	}
	return err
}

// Get sums the SKU's buckets; a missing SKU has zero stock.
func (d *DynamoStock) Get(ctx context.Context, sku string) (int64, error) {
	if sku == "" { // the readiness probe
		_, err := d.cli.ListTables(ctx, &dynamodb.ListTablesInput{Limit: aws.Int32(1)})
		return 0, err
	}
	var total int64
	for b := range d.buckets {
		out, err := d.cli.GetItem(ctx, &dynamodb.GetItemInput{TableName: aws.String(dynamoTable), Key: pkey(d.item(sku, b)), ConsistentRead: aws.Bool(true)})
		if err != nil {
			var nf *types.ResourceNotFoundException
			if errors.As(err, &nf) {
				return 0, nil // not seeded yet
			}
			return 0, err
		}
		if v, ok := out.Item["stock"].(*types.AttributeValueMemberN); ok {
			n, _ := strconv.ParseInt(v.Value, 10, 64)
			total += n
		}
	}
	return total, nil
}

// Reset drops and recreates the table, so nothing of the previous run survives, then seeds each SKU (the stock
// is split over the buckets, the first ones taking the remainder).
func (d *DynamoStock) Reset(ctx context.Context, skus map[string]int64) error {
	if _, err := d.cli.DeleteTable(ctx, &dynamodb.DeleteTableInput{TableName: aws.String(dynamoTable)}); err != nil {
		var nf *types.ResourceNotFoundException
		if !errors.As(err, &nf) {
			return err
		}
	}
	if _, err := d.cli.CreateTable(ctx, &dynamodb.CreateTableInput{
		TableName:            aws.String(dynamoTable),
		KeySchema:            []types.KeySchemaElement{{AttributeName: aws.String("pk"), KeyType: types.KeyTypeHash}},
		AttributeDefinitions: []types.AttributeDefinition{{AttributeName: aws.String("pk"), AttributeType: types.ScalarAttributeTypeS}},
		BillingMode:          types.BillingModePayPerRequest,
	}); err != nil {
		return err
	}
	for sku, n := range skus {
		for b := range d.buckets {
			share := n / int64(d.buckets)
			if int64(b) < n%int64(d.buckets) {
				share++
			}
			item := pkey(d.item(sku, b))
			item["stock"] = num(share)
			if _, err := d.cli.PutItem(ctx, &dynamodb.PutItemInput{TableName: aws.String(dynamoTable), Item: item}); err != nil {
				return err
			}
		}
	}
	return nil
}

func (d *DynamoStock) Inflight() int64 { return d.inflight.Load() }
func (d *DynamoStock) Close()          {}
