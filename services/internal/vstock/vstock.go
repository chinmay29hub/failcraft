// Package vstock manages atomic SKU stock operations on Valkey.
package vstock

import (
	"context"
	_ "embed"
	"errors"
	"strconv"
	"sync/atomic"

	"github.com/valkey-io/valkey-go"
)

//go:embed stock.lua
var stockScript string

var stock = valkey.NewLuaScript(stockScript)

// Client connects to one stock endpoint, which can be repointed by the failover proxy.
type Client struct {
	client   valkey.Client
	inflight atomic.Int64
}

func New(addr, password string) (*Client, error) {
	client, err := valkey.NewClient(valkey.ClientOption{
		InitAddress:       []string{addr},
		Password:          password,
		ForceSingleClient: true,
		DisableCache:      true,
	})
	if err != nil {
		return nil, err
	}
	return &Client{client: client}, nil
}

// Reserve decrements the stock if the entire quantity is available.
func (c *Client) Reserve(ctx context.Context, sku string, qty int64) (bool, error) {
	if qty <= 0 {
		return false, errors.New("reserve quantity must be positive")
	}
	return c.apply(ctx, sku, "reserve", strconv.FormatInt(qty, 10))
}

func (c *Client) Release(ctx context.Context, sku string, qty int64) error {
	if qty <= 0 {
		return errors.New("release quantity must be positive")
	}
	_, err := c.apply(ctx, sku, "release", strconv.FormatInt(qty, 10))
	return err
}

// ReleaseOnce makes a retry safe when the previous release may have succeeded without a reply.
// The operation ID must identify one compensation across retries and runs.
func (c *Client) ReleaseOnce(ctx context.Context, sku string, qty int64, operation string) error {
	if qty <= 0 || operation == "" {
		return errors.New("release requires a positive quantity and operation ID")
	}
	_, err := c.exec(ctx, []string{"stock:" + sku, "stock-restored:" + operation}, "release_once", strconv.FormatInt(qty, 10))
	return err
}

// Get treats a missing SKU as having zero stock.
func (c *Client) Get(ctx context.Context, sku string) (int64, error) {
	c.inflight.Add(1)
	defer c.inflight.Add(-1)
	value, err := c.client.Do(ctx, c.client.B().Get().Key("stock:"+sku).Build()).AsInt64()
	if valkey.IsValkeyNil(err) {
		return 0, nil
	}
	return value, err
}

func (c *Client) CompareAndSet(ctx context.Context, sku string, old, newValue int64) (bool, error) {
	return c.apply(ctx, sku, "cas", strconv.FormatInt(old, 10), strconv.FormatInt(newValue, 10))
}

func (c *Client) apply(ctx context.Context, sku string, args ...string) (bool, error) {
	return c.exec(ctx, []string{"stock:" + sku}, args...)
}

func (c *Client) exec(ctx context.Context, keys []string, args ...string) (bool, error) {
	c.inflight.Add(1)
	defer c.inflight.Add(-1)
	result, err := stock.Exec(ctx, c.client, keys, args).ToInt64()
	return result == 1, err
}

// Inflight counts stock operations awaiting a client result.
func (c *Client) Inflight() int64 { return c.inflight.Load() }

func (c *Client) Close() { c.client.Close() }
