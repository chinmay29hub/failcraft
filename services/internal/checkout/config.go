package checkout

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"hash/fnv"
	"math"
	"math/rand/v2"
	"net/url"
	"slices"
	"strconv"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/dist"
	"github.com/chinmay29hub/failcraft/services/internal/mq"
)

// Config is FAILCRAFT_CONFIG: one checkout replica's view of the design.
type Config struct {
	BoxID     string       `json:"box_id"`
	Replica   uint32       `json:"replica"`
	Checkout  CheckoutBox  `json:"checkout"` // the P2a checkout box without id/kind
	Store     StoreLink    `json:"store"`
	Payment   *PaymentLink `json:"payment"`        // null when the design has no payment_provider link
	Saga      *SagaLink    `json:"saga,omitempty"` // pay through the order saga: needs Payment too (status checks, captures, refunds)
	Orders    *OrderLink   `json:"orders,omitempty"`
	Queue     *QueueLink   `json:"queue,omitempty"`
	Admission []string     `json:"admission,omitempty"`
	// StoreDialect picks the SQL store: "" or "pg" (pgx) | "mysql" (database/sql; MySQL, TiDB, Vitess behind ProxySQL) | "memcached" | "dynamodb" (KV stock, orders in Postgres).
	StoreDialect string `json:"store_dialect,omitempty"`
	// PinnedShare is the share of new MySQL connections that run SET @failcraft_pin = 1 after connecting: a user
	// variable pins the session to one backend connection in ProxySQL, defeating its multiplexing.
	PinnedShare float64 `json:"pinned_share,omitempty"`

	// LB is the load balancer box in front of this replica ("" for the default nginx): the drain reports backend_inflight for it.
	LB string `json:"lb,omitempty"`

	Release *Release `json:"-"` // FAILCRAFT_RELEASE_BOX and FAILCRAFT_BAD_RELEASE; nil on a stable build

	PodName string `json:"-"` // FAILCRAFT_POD_NAME; seeds the RNG when replica is 0 (Kubernetes)
	GateKey string `json:"-"` // FAILCRAFT_GATE_KEY; signs admission proofs
}

// Release marks a replica as the new build of an Argo rollout: it counts the requests it serves on the
// deployment box (canary_requests_total) and fails FailRate of them with code bad_release.
type Release struct {
	Box      string
	FailRate float64
}

// ParseRelease reads the two release variables; an empty rate means a stable build (nil).
func ParseRelease(box, rate string) (*Release, error) {
	if rate == "" {
		return nil, nil
	}
	r, err := strconv.ParseFloat(rate, 64)
	if err != nil || math.IsNaN(r) || r < 0 || r > 1 {
		return nil, fmt.Errorf("FAILCRAFT_BAD_RELEASE %q must be a share in 0..1", rate)
	}
	if box == "" {
		return nil, errors.New("FAILCRAFT_BAD_RELEASE needs FAILCRAFT_RELEASE_BOX")
	}
	return &Release{Box: box, FailRate: r}, nil
}

// ReplicaSeed is the RNG's second PCG word: the replica number, or for replica 0 (a Kubernetes
// pod, where replicas are not numbered) the FNV-1a-64 of the pod name.
func ReplicaSeed(c Config) (uint64, error) {
	if c.Replica > 0 {
		return uint64(c.Replica), nil
	}
	if c.PodName == "" {
		return 0, errors.New("replica 0 needs FAILCRAFT_POD_NAME")
	}
	h := fnv.New64a()
	_, _ = h.Write([]byte(c.PodName))
	return h.Sum64(), nil
}

type CheckoutBox struct {
	Replicas          uint32       `json:"replicas"`
	ThreadsPerReplica uint32       `json:"threads_per_replica"`
	PoolSize          uint32       `json:"pool_size"`
	AppTime           dist.Dist    `json:"app_time"`
	Idempotency       bool         `json:"idempotency"`
	PerUserLimitCheck string       `json:"per_user_limit_check"`
	DBTimeoutMS       uint32       `json:"db_timeout_ms"`
	Retry             RetryPolicy  `json:"retry"`
	PaymentRetry      *RetryPolicy `json:"payment_retry,omitempty"` // nil = one attempt (P2b's no_retry default)
}

type RetryPolicy struct {
	MaxAttempts uint32  `json:"max_attempts"`
	Backoff     Backoff `json:"backoff"`
}

type Backoff struct {
	Kind   string `json:"kind"` // none | fixed | exponential | full_jitter
	MS     uint32 `json:"ms,omitempty"`
	BaseMS uint32 `json:"base_ms,omitempty"`
	CapMS  uint32 `json:"cap_ms,omitempty"`
}

// StoreLink describes the stock box and the SQL isolation used for its orders.
type StoreLink struct {
	BoxID     string          `json:"box_id"`
	Kind      string          `json:"kind,omitempty"`
	Strategy  json.RawMessage `json:"strategy"`
	Isolation string          `json:"isolation"`
}

// SagaLink says where the Temporal server is and how the saga worker reaches this replica back.
type SagaLink struct {
	BoxID     string `json:"box_id"`
	Address   string `json:"address"`
	Namespace string `json:"namespace"`
	Callback  string `json:"callback"` // this replica's base URL: the saga's Confirm and Cancel activities call it
}

// QueueLink identifies the queue used by direct checkout.
type QueueLink struct {
	BoxID  string          `json:"box_id"`
	Name   string          `json:"name"`
	Broker json.RawMessage `json:"broker"`
}

// OrderLink describes the consumers of this checkout's orders.
type OrderLink struct {
	BoxID  string `json:"box_id"`
	Outbox bool   `json:"outbox"`
	Expiry bool   `json:"expiry"`
}

func (c Config) expiryEnabled() bool { return c.Orders != nil && c.Orders.Expiry }

func (c Config) outboxEnabled() bool { return c.Orders != nil && c.Orders.Outbox }

func (c Config) orderIsolation() string {
	if (c.Store.Kind == "cache_kv" || c.Store.Kind == "nosql") && c.Store.Isolation == "" {
		return "read_committed"
	}
	return c.Store.Isolation
}

// PaymentLink's timeout_ms, capture and status_check come from the payment box.
type PaymentLink struct {
	BoxID          string       `json:"box_id"`
	URL            string       `json:"url"`
	TimeoutMS      uint32       `json:"timeout_ms"`
	Capture        string       `json:"capture,omitempty"`          // "" | immediate | delayed; "" means immediate
	CaptureAfterMS uint32       `json:"capture_after_ms,omitempty"` // capture.after_ms
	StatusCheck    *StatusCheck `json:"status_check,omitempty"`     // pending.status_check; nil = never check
}

// StatusCheck polls a pending payment at first_after_ms, then every interval_ms, at most max_checks times.
type StatusCheck struct {
	FirstAfterMS uint32 `json:"first_after_ms"`
	IntervalMS   uint32 `json:"interval_ms"`
	MaxChecks    uint32 `json:"max_checks"`
}

// LoadConfig decodes a Config strictly (unknown fields are errors) and validates it.
func LoadConfig(raw []byte) (Config, error) {
	var c Config
	dec := json.NewDecoder(bytes.NewReader(raw))
	dec.DisallowUnknownFields()
	if err := dec.Decode(&c); err != nil {
		return Config{}, fmt.Errorf("checkout config: %w", err)
	}
	if err := c.validate(); err != nil {
		return Config{}, fmt.Errorf("checkout config: %w", err)
	}
	return c, nil
}

func (c Config) validate() error {
	strategy, err := ParseStrategy(c.Store.Strategy)
	if err != nil {
		return err
	}
	if _, err := ParseIsolation(c.orderIsolation()); err != nil {
		return err
	}
	if c.PinnedShare < 0 || c.PinnedShare > 1 || (c.PinnedShare > 0 && c.StoreDialect != "mysql") {
		return errors.New("pinned_share is a share in 0..1 and needs the mysql store dialect")
	}
	switch c.StoreDialect {
	case "", "pg":
	case "mysql":
		if c.Store.Kind != "" || c.Queue != nil || c.outboxEnabled() {
			return errors.New("the mysql store dialect supports SQL stock without a queue or an outbox")
		}
		if !slices.Contains([]string{"naive_rmw", "select_for_update", "conditional_update", "optimistic"}, strategy.Kind) {
			return fmt.Errorf("strategy %s runs for real on MySQL only as naive_rmw, select_for_update, conditional_update or optimistic", strategy.Kind)
		}
	case "memcached":
		if c.Store.Kind != "cache_kv" || strategy.Kind != "kv_decr" {
			return errors.New("the memcached store dialect needs a cache_kv store with strategy kv_decr")
		}
	case "dynamodb":
		if c.Store.Kind != "nosql" || (strategy.Kind != "conditional_update" && strategy.Kind != "bucketed") {
			return errors.New("the dynamodb store dialect needs a nosql store with strategy conditional_update or bucketed")
		}
	default:
		return fmt.Errorf("unknown store_dialect %q", c.StoreDialect)
	}
	if strategy.Kind == "kv_decr" && c.StoreDialect != "memcached" {
		return errors.New("strategy kv_decr runs for real on Memcached only")
	}
	switch c.Store.Kind {
	case "", "postgres":
		if strategy.Kind == "lua_reservation" || c.Queue != nil || c.outboxEnabled() {
			return errors.New("cache_kv stock is required for Lua reservation, direct queue and outbox checkout")
		}
	case "cache_kv":
		if strategy.Kind != "lua_reservation" && c.StoreDialect != "memcached" {
			return errors.New("cache_kv checkout requires lua_reservation")
		}
	case "nosql":
		if c.StoreDialect != "dynamodb" {
			return errors.New("nosql stock runs for real on DynamoDB Local only")
		}
	default:
		return fmt.Errorf("unknown stock store kind %q", c.Store.Kind)
	}
	if c.Queue != nil {
		if c.Queue.Name == "" || c.outboxEnabled() {
			return errors.New("direct queue checkout requires a queue name and cannot also use the outbox")
		}
		if err := mq.Validate(c.Queue.Broker); err != nil {
			return err
		}
	}
	k := c.Checkout
	for _, f := range []struct {
		bad bool
		msg string
	}{
		{c.BoxID == "", "box_id is required"},
		{k.ThreadsPerReplica == 0, "threads_per_replica must be > 0"},
		{k.PoolSize == 0 || k.PoolSize > math.MaxInt32, "pool_size must be in 1..2^31-1"},
		{k.AppTime.Kind == "", "app_time is required"},
		{k.DBTimeoutMS == 0, "db_timeout_ms must be > 0"},
		{!slices.Contains([]string{"none", "naive", "unique_constraint"}, k.PerUserLimitCheck), "unknown per_user_limit_check " + k.PerUserLimitCheck},
		{!slices.Contains(backoffKinds, k.Retry.Backoff.Kind), "unknown backoff kind " + k.Retry.Backoff.Kind},
	} {
		if f.bad {
			return errors.New(f.msg)
		}
	}
	if r := k.PaymentRetry; r != nil && !slices.Contains(backoffKinds, r.Backoff.Kind) {
		return errors.New("unknown payment_retry backoff kind " + r.Backoff.Kind)
	}
	if sg := c.Saga; sg != nil {
		cb, err := url.Parse(sg.Callback)
		switch {
		case c.Payment == nil:
			return errors.New("a saga link needs the saga's payment link")
		case c.Queue != nil || c.outboxEnabled():
			return errors.New("saga checkout cannot also use a queue or an outbox")
		case sg.BoxID == "" || sg.Address == "" || sg.Namespace == "":
			return errors.New("saga box_id, address and namespace are required")
		case err != nil || (cb.Scheme != "http" && cb.Scheme != "https") || cb.Host == "":
			return fmt.Errorf("saga callback %q must be an http(s) URL", sg.Callback)
		}
	}
	if p := c.Payment; p != nil {
		u, err := url.Parse(p.URL)
		if err != nil || (u.Scheme != "http" && u.Scheme != "https") || u.Host == "" {
			return fmt.Errorf("payment url %q must be an http(s) URL", p.URL)
		}
		if p.TimeoutMS == 0 {
			return fmt.Errorf("payment timeout_ms must be > 0")
		}
		if !slices.Contains([]string{"", "immediate", "delayed"}, p.Capture) {
			return fmt.Errorf("unknown capture %s", p.Capture)
		}
		if p.Capture == "delayed" && p.CaptureAfterMS == 0 {
			return fmt.Errorf("payment capture_after_ms must be > 0 when capture is delayed")
		}
		// P2b's model rule: both delays positive whenever pending is on (max_checks may be 0).
		if sc := p.StatusCheck; sc != nil && (sc.FirstAfterMS == 0 || sc.IntervalMS == 0) {
			return fmt.Errorf("payment status_check first_after_ms and interval_ms must be > 0")
		}
	}
	return nil
}

var backoffKinds = []string{"none", "fixed", "exponential", "full_jitter"}

// delay is the backoff before retry n (1-based): none 0; fixed ms; exponential min(cap, base·2^(n−1));
// full_jitter one rng draw in 0..that, inclusive. Only full_jitter touches rng.
func (b Backoff) delay(n int, rng *rand.Rand) time.Duration {
	var ms int64
	switch b.Kind {
	case "fixed":
		ms = int64(b.MS)
	case "exponential", "full_jitter":
		ms = int64(b.CapMS)
		if n-1 < 32 { // base·2^31 still fits in int64
			ms = min(ms, int64(b.BaseMS)<<(n-1))
		}
		if b.Kind == "full_jitter" {
			ms = rng.Int64N(ms + 1)
		}
	}
	return time.Duration(ms) * time.Millisecond
}
