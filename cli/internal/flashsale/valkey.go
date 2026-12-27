package flashsale

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"math"
	"net"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/valkey-io/valkey-go"
)

type ValkeyProxies interface {
	SetUpstream(ctx context.Context, proxy, upstream string) error
	SetEnabled(ctx context.Context, proxy string, enabled bool) error
	AddLatency(ctx context.Context, proxy string, lagMS, jitterMS uint32) (string, error)
}

type ValkeyReplica struct {
	Address   string // published loopback data port
	Upstream  string // container endpoint used by the stock-store proxy
	Proxy     string // the replica's upstream proxy
	ProxyHost string // proxy host as seen inside the container
	ProxyPort int64
}

type Valkey struct {
	PrimaryAddress  string
	PrimaryUpstream string
	Password        string
	StockProxy      string
	Replicas        []ValkeyReplica
	Proxies         ValkeyProxies
	mu              sync.RWMutex
	active          string
}

func ManagedValkey(d Design, endpoints map[string]map[int]string, password string, proxies ValkeyProxies) (*Valkey, uint32, uint32, error) {
	ids := d.IDsOfKind("cache_kv")
	if len(ids) == 0 {
		return nil, 0, 0, nil
	}
	boxes := make(map[string]Box, len(d.Boxes))
	for _, box := range d.Boxes {
		boxes[box.ID] = box
	}
	primary := boxes[ids[0]]
	r := &renderer{d: d, boxes: boxes, port: map[string]int{}}
	r.proxies()
	v := &Valkey{
		PrimaryAddress:  endpoints[primary.ID][6379],
		PrimaryUpstream: net.JoinHostPort(primary.ID, "6379"),
		Password:        password, StockProxy: ProxyName(storeRole, primary.ID), Proxies: proxies,
	}
	if v.PrimaryAddress == "" || password == "" || proxies == nil {
		return nil, 0, 0, errors.New("managed Valkey requires a published primary and stack credentials")
	}
	for i := range ValkeyReplicas(primary) {
		name := primary.ID + "-r" + strconv.Itoa(i)
		proxy := replicationProxy(primary.ID, i)
		replica := ValkeyReplica{
			Address: endpoints[name][6379], Upstream: net.JoinHostPort(name, "6379"),
			Proxy: proxy, ProxyHost: toxiproxyName, ProxyPort: int64(r.port[proxy]),
		}
		if replica.Address == "" || replica.ProxyPort == 0 {
			return nil, 0, 0, fmt.Errorf("Valkey replica %s has no published endpoint or replication proxy", name)
		}
		v.Replicas = append(v.Replicas, replica)
	}
	lag, jitter, err := replicationDelay(primary.Raw)
	return v, lag, jitter, err
}

func replicationDelay(raw json.RawMessage) (lagMS, jitterMS uint32, err error) {
	var cfg struct {
		Replication struct {
			Lag struct {
				Kind   string  `json:"kind"`
				Ns     float64 `json:"ns"`
				Min    float64 `json:"min_ns"`
				Max    float64 `json:"max_ns"`
				Mean   float64 `json:"mean_ns"`
				Median float64 `json:"median_ns"`
				Sigma  float64 `json:"sigma"`
			} `json:"lag"`
		} `json:"replication"`
	}
	if err := json.Unmarshal(raw, &cfg); err != nil {
		return 0, 0, err
	}
	d := cfg.Replication.Lag
	var mean, deviation float64
	switch d.Kind {
	case "constant":
		mean = d.Ns
	case "uniform":
		mean, deviation = (d.Min+d.Max)/2, (d.Max-d.Min)/math.Sqrt(12)
	case "exponential":
		mean, deviation = d.Mean, d.Mean
	case "log_normal":
		variance := d.Sigma * d.Sigma
		mean = d.Median * math.Exp(variance/2)
		deviation = mean * math.Sqrt(math.Expm1(variance))
	}
	ms := func(ns float64) uint32 {
		if math.IsNaN(ns) {
			return 0
		}
		return uint32(min(max(ns/float64(time.Millisecond), 0), math.MaxUint32))
	}
	return ms(mean), ms(min(deviation, mean)), nil
}

func (v *Valkey) client(addr string) (valkey.Client, error) {
	if addr == "" {
		return nil, errors.New("Valkey endpoint is unavailable")
	}
	client, err := valkey.NewClient(valkey.ClientOption{
		InitAddress: []string{addr}, Password: v.Password, ForceSingleClient: true, DisableCache: true,
		Dialer: net.Dialer{Timeout: time.Second},
	})
	if err != nil {
		return nil, fmt.Errorf("connect to managed Valkey at %s", addr)
	}
	return client, nil
}

// readyClient waits for the address addr() names to answer. addr is re-read on every try, so a failover that moves the
// active endpoint while a snapshot is waiting on the killed primary is followed instead of timing out on it.
func (v *Valkey) readyClient(ctx context.Context, addr func() string) (valkey.Client, error) {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	ticker := time.NewTicker(100 * time.Millisecond)
	defer ticker.Stop()
	for {
		a := addr()
		if err := ctx.Err(); err != nil {
			return nil, fmt.Errorf("wait for managed Valkey at %s: %w", a, err)
		}
		client, err := v.client(a)
		if err == nil {
			return client, nil
		}
		select {
		case <-ctx.Done():
			return nil, fmt.Errorf("wait for managed Valkey at %s: %w", a, ctx.Err())
		case <-ticker.C:
		}
	}
}

// Reset restores the original primary and replica routes, clears the managed stock
// instance, and waits for every replica to receive the new stock.
func (v *Valkey) Reset(ctx context.Context, skus map[string]int64, lagMS, jitterMS uint32) error {
	if v.Proxies == nil || v.StockProxy == "" || v.PrimaryUpstream == "" {
		return errors.New("managed Valkey reset requires its stock proxy")
	}
	client, err := v.readyClient(ctx, func() string { return v.PrimaryAddress })
	if err != nil {
		return err
	}
	defer client.Close()
	if err := client.Do(ctx, client.B().Replicaof().No().One().Build()).Error(); err != nil {
		return fmt.Errorf("reset Valkey primary role: %w", err)
	}
	if err := v.Proxies.SetUpstream(ctx, v.StockProxy, v.PrimaryUpstream); err != nil {
		return err
	}
	v.useAddress(v.PrimaryAddress)
	if err := client.Do(ctx, client.B().Flushall().Sync().Build()).Error(); err != nil {
		return fmt.Errorf("reset managed Valkey data: %w", err)
	}
	if len(skus) != 0 {
		command := client.B().Mset().KeyValue()
		for _, sku := range slices.Sorted(maps.Keys(skus)) {
			command = command.KeyValue("stock:"+sku, strconv.FormatInt(skus[sku], 10))
		}
		if err := client.Do(ctx, command.Build()).Error(); err != nil {
			return fmt.Errorf("seed Valkey stock: %w", err)
		}
	}
	if len(v.Replicas) == 0 {
		return nil
	}
	for _, replica := range v.Replicas {
		if err := v.restoreReplica(ctx, replica, lagMS, jitterMS); err != nil {
			return err
		}
	}
	offset, err := replicationOffset(ctx, client, "master_repl_offset", "")
	if err != nil {
		return err
	}
	replicationCtx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	for _, replica := range v.Replicas {
		if err := v.awaitReplica(replicationCtx, replica.Address, offset); err != nil {
			return err
		}
	}
	return nil
}

func (v *Valkey) restoreReplica(ctx context.Context, replica ValkeyReplica, lagMS, jitterMS uint32) error {
	if replica.Proxy == "" || replica.ProxyHost == "" || replica.ProxyPort <= 0 {
		return errors.New("Valkey replica lacks its replication route")
	}
	if err := v.Proxies.SetEnabled(ctx, replica.Proxy, true); err != nil { // Fence disabled it
		return err
	}
	if err := v.Proxies.SetUpstream(ctx, replica.Proxy, v.PrimaryUpstream); err != nil {
		return err
	}
	client, err := v.readyClient(ctx, func() string { return replica.Address })
	if err != nil {
		return err
	}
	defer client.Close()
	if err := client.Do(ctx, client.B().Replicaof().Host(replica.ProxyHost).Port(replica.ProxyPort).Build()).Error(); err != nil {
		return fmt.Errorf("restore Valkey replica: %w", err)
	}
	if lagMS != 0 || jitterMS != 0 {
		_, err := v.Proxies.AddLatency(ctx, replica.Proxy, lagMS, jitterMS)
		return err
	}
	return nil
}

func (v *Valkey) awaitReplica(ctx context.Context, addr string, want int64) error {
	client, err := v.client(addr)
	if err != nil {
		return err
	}
	defer client.Close()
	ticker := time.NewTicker(50 * time.Millisecond)
	defer ticker.Stop()
	for {
		offset, err := replicationOffset(ctx, client, "slave_repl_offset", "up")
		if err == nil && offset >= want {
			return nil
		}
		select {
		case <-ctx.Done():
			return fmt.Errorf("Valkey replica did not catch up: %w", ctx.Err())
		case <-ticker.C:
		}
	}
}

func replicationOffset(ctx context.Context, client valkey.Client, key, link string) (int64, error) {
	info, err := client.Do(ctx, client.B().Info().Section("replication").Build()).ToString()
	if err != nil {
		return 0, err
	}
	fields := make(map[string]string)
	for _, line := range strings.Split(info, "\r\n") {
		if name, value, ok := strings.Cut(line, ":"); ok {
			fields[name] = value
		}
	}
	if link != "" && fields["master_link_status"] != link {
		return 0, errors.New("Valkey replication link is down")
	}
	return strconv.ParseInt(fields[key], 10, 64)
}

func (v *Valkey) useAddress(addr string) {
	v.mu.Lock()
	defer v.mu.Unlock()
	v.active = addr
}

// Fence is the instant the primary dies for its clients: it cuts the first replica's replication link, so writes still
// delayed by the lag are lost, then routes the stock proxy to the replica, which is read-only until PromoteFirst. This
// runs before the container is killed because Toxiproxy's proxy update blocks on its serial upstream dial, so
// repointing after the kill hangs 10 s to forever under load (measured).
func (v *Valkey) Fence(ctx context.Context) error {
	if len(v.Replicas) == 0 || v.Proxies == nil {
		return errors.New("Valkey failover requires a managed replica")
	}
	if err := v.Proxies.SetEnabled(ctx, v.Replicas[0].Proxy, false); err != nil {
		return err
	}
	return v.Proxies.SetUpstream(ctx, v.StockProxy, v.Replicas[0].Upstream)
}

// PromoteFirst promotes the first replica and reads its stock before the fenced route can write to it.
func (v *Valkey) PromoteFirst(ctx context.Context, skus []string) (map[string]int64, error) {
	if len(v.Replicas) == 0 || v.Proxies == nil {
		return nil, errors.New("Valkey failover requires a managed replica")
	}
	replica := v.Replicas[0]
	client, err := v.client(replica.Address)
	if err != nil {
		return nil, err
	}
	defer client.Close()
	if err := client.Do(ctx, client.B().Replicaof().No().One().Build()).Error(); err != nil {
		return nil, fmt.Errorf("promote Valkey replica: %w", err)
	}
	stock, readErr := readStockValues(ctx, client, skus)
	v.useAddress(replica.Address)
	return stock, readErr
}

func (v *Valkey) Values(ctx context.Context, skus []string) (map[string]int64, error) {
	return v.readValues(ctx, skus, v.client)
}

// SnapshotValues waits for the active endpoint to answer before reading settled stock.
func (v *Valkey) SnapshotValues(ctx context.Context, skus []string) (map[string]int64, error) {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	return v.readValues(ctx, skus, func(string) (valkey.Client, error) { return v.readyClient(ctx, v.activeAddress) })
}

func (v *Valkey) activeAddress() string {
	v.mu.RLock()
	defer v.mu.RUnlock()
	if v.active == "" {
		return v.PrimaryAddress
	}
	return v.active
}

func (v *Valkey) readValues(ctx context.Context, skus []string, connect func(string) (valkey.Client, error)) (map[string]int64, error) {
	client, err := connect(v.activeAddress())
	if err != nil {
		return nil, err
	}
	defer client.Close()
	return readStockValues(ctx, client, skus)
}

func readStockValues(ctx context.Context, client valkey.Client, skus []string) (map[string]int64, error) {
	out := make(map[string]int64, len(skus))
	if len(skus) == 0 {
		return out, nil
	}
	commands := make([]valkey.Completed, len(skus))
	for i, sku := range skus {
		commands[i] = client.B().Get().Key("stock:" + sku).Build()
	}
	for i, result := range client.DoMulti(ctx, commands...) {
		value, err := result.AsInt64()
		if err != nil && !valkey.IsValkeyNil(err) {
			return nil, err
		}
		out[skus[i]] = value
	}
	return out, nil
}
