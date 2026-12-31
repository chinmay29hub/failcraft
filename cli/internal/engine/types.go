package engine

import "encoding/json"

// Go mirrors of the Rust wire types in schema/. JSON names are identical. A Rust Option<T> is a
// *T (or string) with omitempty, so Go never sends a field the Rust deny_unknown_fields side
// does not expect. Times are integer nanoseconds.

// RunRequest is the request every engine command takes.
type RunRequest struct {
	SchemaVersion int             `json:"schema_version"`
	Sim           string          `json:"sim"`
	Engine        string          `json:"engine"`
	Seed          string          `json:"seed"`
	DurationMS    uint64          `json:"duration_ms"`
	Params        json.RawMessage `json:"params"`
	// Zero fields are left out, so the engine's defaults apply.
	Options RunOptions `json:"options,omitzero"`
}

type RunOptions struct {
	BucketMS  uint32 `json:"bucket_ms,omitempty"`
	MaxEvents uint64 `json:"max_events,omitempty"`
	DrainMS   uint64 `json:"drain_ms,omitempty"` // exact engine only: model in-flight work past duration_ms
}

type HistSummary struct {
	Count uint64 `json:"count"`
	P50Ns uint64 `json:"p50_ns"`
	P95Ns uint64 `json:"p95_ns"`
	P99Ns uint64 `json:"p99_ns"`
	MaxNs uint64 `json:"max_ns"`
}

type BucketSnapshot struct {
	StartNs    uint64                 `json:"start_ns"`
	EndNs      uint64                 `json:"end_ns"`
	Counters   map[string]uint64      `json:"counters"`
	Gauges     map[string]float64     `json:"gauges"`
	Histograms map[string]HistSummary `json:"histograms"`
}

type RunSummary struct {
	EngineVersion   string          `json:"engine_version"`
	Sim             string          `json:"sim"`
	Seed            string          `json:"seed"`
	EndTimeNs       uint64          `json:"end_time_ns"`
	EventsProcessed uint64          `json:"events_processed"`
	Truncated       bool            `json:"truncated"`
	ResultHash      string          `json:"result_hash"`
	OutputHash      string          `json:"output_hash"`
	SimSummary      json.RawMessage `json:"sim_summary"`
}

type EngineInfo struct {
	EngineVersion   string   `json:"engine_version"`
	SchemaVersion   uint32   `json:"schema_version"`
	ProtocolVersion uint32   `json:"protocol_version"`
	Sims            []string `json:"sims"`
}

// BuyerPlan is one buyer's first request and behaviour.
type BuyerPlan struct {
	Buyer    uint32 `json:"buyer"`
	Rank     uint32 `json:"rank"`
	SKU      string `json:"sku"`
	ArriveNs uint64 `json:"arrive_ns"`
	// SendNs is when the first request is due.
	SendNs uint64 `json:"send_ns"`
	// Key is the idempotency key, b{buyer}-i0.
	Key           string  `json:"key"`
	DoubleClickNs *uint64 `json:"double_click_ns,omitempty"`
	// RetryBackoffNs holds the waits before client retries.
	RetryBackoffNs []uint64 `json:"retry_backoff_ns"`
	Bot            bool     `json:"bot,omitempty"`
	BotScore       uint8    `json:"bot_score,omitempty"`
	Direct         bool     `json:"direct,omitempty"`
	PatienceNs     *uint64  `json:"patience_ns,omitempty"`
}

// BuyerSchedule is every buyer the run sends, sorted by (send_ns, buyer).
type BuyerSchedule struct {
	// TimeoutNs is the client request timeout (buyers.timeout_ms).
	TimeoutNs uint64      `json:"timeout_ns"`
	Plans     []BuyerPlan `json:"plans"`
}

// Request kinds and outcomes of a LedgerEntry.
const (
	KindFirst       = "first"
	KindDoubleClick = "double_click"
	KindRetry       = "retry"
	KindPoll        = "poll"

	OutcomeOK            = "ok"
	OutcomeSoldOut       = "sold_out"
	OutcomeLimitExceeded = "limit_exceeded"
	OutcomePaymentFailed = "payment_failed"
	OutcomeError         = "error"
	OutcomeTimeout       = "timeout"
	OutcomePending       = "pending"
	OutcomeQueued        = "queued"
	OutcomeEntered       = "entered"
	OutcomeNotDrawn      = "not_drawn"
	OutcomeBlocked       = "blocked"
)

// LedgerEntry is one request the traffic generator sent.
type LedgerEntry struct {
	Req        uint64  `json:"req"`
	Buyer      uint32  `json:"buyer"`
	Attempt    uint32  `json:"attempt"`
	Kind       string  `json:"kind"`
	Key        string  `json:"key"`
	IntendedNs uint64  `json:"intended_ns"`
	SentNs     uint64  `json:"sent_ns"`
	DoneNs     uint64  `json:"done_ns"`
	Outcome    string  `json:"outcome"`
	Status     uint16  `json:"status"`
	Order      *uint64 `json:"order,omitempty"`
	Code       string  `json:"code,omitempty"`
}

// RealRunInput is what the CLI hands the engine after a real run.
type RealRunInput struct {
	Request    RunRequest       `json:"request"`
	DurationNs uint64           `json:"duration_ns"`
	Buckets    []BucketSnapshot `json:"buckets"`
	Ledger     []LedgerEntry    `json:"ledger"`
	DB         DbSnapshot       `json:"db"`
	Payments   []PaymentRecord  `json:"payments"`
}

type DbSnapshot struct {
	SKUs   []SkuRow   `json:"skus"`
	Orders []OrderRow `json:"orders"`
}

type SkuRow struct {
	ID           string `json:"id"`
	StockInitial uint64 `json:"stock_initial"`
	Stock        int64  `json:"stock"`
	Cache        *int64 `json:"cache,omitempty"`
}

// OrderRow Status is pending, confirmed or cancelled.
type OrderRow struct {
	ID          uint64  `json:"id"`
	Req         uint64  `json:"req"`
	Attempt     uint32  `json:"attempt"`
	Buyer       uint32  `json:"buyer"`
	SKU         string  `json:"sku"`
	Qty         uint32  `json:"qty"`
	Key         string  `json:"key"`
	Status      string  `json:"status"`
	ReadStock   *int64  `json:"read_stock,omitempty"`
	WroteStock  *int64  `json:"wrote_stock,omitempty"`
	ReadNs      *uint64 `json:"read_ns,omitempty"`
	WroteNs     *uint64 `json:"wrote_ns,omitempty"`
	CreatedNs   uint64  `json:"created_ns"`
	ConfirmedNs *uint64 `json:"confirmed_ns,omitempty"`
	// Payment is the payment id.
	Payment string `json:"payment,omitempty"`
}

// PaymentRecord Status is captured, declined or failed.
type PaymentRecord struct {
	ID        string `json:"id"`
	Order     uint64 `json:"order"`
	Buyer     uint32 `json:"buyer"`
	Key       string `json:"key"`
	Status    string `json:"status"`
	CreatedNs uint64 `json:"created_ns"`
}

// RunFile is one finished run on disk (spec §8.5).
type RunFile struct {
	SchemaVersion int              `json:"schema_version"`
	Mode          string           `json:"mode"`
	Request       RunRequest       `json:"request"`
	Summary       RunSummary       `json:"summary"`
	Buckets       []BucketSnapshot `json:"buckets"`
	Environment   *Environment     `json:"environment,omitempty"`
	LedgerSummary *LedgerSummary   `json:"ledger_summary,omitempty"`
	Profile       *ProfileRef      `json:"profile,omitempty"`
	Predictions   []Prediction     `json:"predictions,omitempty"`
}

// Measurement is one component benchmark result.
type Measurement struct {
	Component   string      `json:"component"`
	Metric      string      `json:"metric"`
	Concurrency int         `json:"concurrency"`
	Latency     HistSummary `json:"latency"`
	OpsPerSec   float64     `json:"ops_per_sec"`
}

type ProfileRef struct {
	ID      string `json:"id"`
	Name    string `json:"name"`
	Source  string `json:"source"`
	Created string `json:"created"`
}

type MetricAccuracy struct {
	Metric    string  `json:"metric"`
	Predicted float64 `json:"predicted"`
	Measured  float64 `json:"measured"`
	Accuracy  float64 `json:"accuracy"`
}

type Prediction struct {
	Engine        string           `json:"engine"`
	EngineVersion string           `json:"engine_version"`
	ResultHash    string           `json:"result_hash"`
	Metrics       []MetricAccuracy `json:"metrics"`
}

type Profile struct {
	SchemaVersion int                `json:"schema_version"`
	Sim           string             `json:"sim"`
	ID            string             `json:"id"`
	Name          string             `json:"name"`
	Source        string             `json:"source"`
	Created       string             `json:"created"`
	Machine       *Environment       `json:"machine,omitempty"`
	Components    []ComponentProfile `json:"components"`
	HTTPHopNS     *uint64            `json:"http_hop_ns,omitempty"` // nil: a profile saved before it, 1 ms
	Measurements  []Measurement      `json:"measurements,omitempty"`
}

type ComponentProfile struct {
	Kind        string          `json:"kind"`
	StmtTime    json.RawMessage `json:"stmt_time,omitempty"`
	CommitTime  json.RawMessage `json:"commit_time,omitempty"`
	CPUCoresCap *uint32         `json:"cpu_cores_cap,omitempty"`
	Method      string          `json:"method"`
	Sources     []Source        `json:"sources,omitempty"`
}

type Source struct {
	Title string `json:"title"`
	URL   string `json:"url"`
}

type Environment struct {
	Target         string            `json:"target"`
	CLIVersion     string            `json:"cli_version"`
	DockerVersion  string            `json:"docker_version"`
	ComposeVersion string            `json:"compose_version"`
	DockerOS       string            `json:"docker_os"`
	DockerArch     string            `json:"docker_arch"`
	DockerCPUs     uint32            `json:"docker_cpus"`
	DockerMemBytes uint64            `json:"docker_mem_bytes"`
	HostOS         string            `json:"host_os"`
	HostArch       string            `json:"host_arch"`
	Images         map[string]string `json:"images"`
	OwnPostgres    string            `json:"own_postgres,omitempty"` // ServerVersion of the own instance
	Kubernetes     *KubeEnvironment  `json:"kubernetes,omitempty"`
}

// KubeEnvironment records the kind cluster a Kubernetes-target run used.
type KubeEnvironment struct {
	KindVersion   string            `json:"kind_version"`
	NodeImage     string            `json:"node_image"`
	ServerVersion string            `json:"server_version"`
	Nodes         uint32            `json:"nodes"`
	Profile       string            `json:"profile"`
	Addons        map[string]string `json:"addons"` // add-on name to chart version
}

type LedgerSummary struct {
	Planned         uint64            `json:"planned"`
	Sent            uint64            `json:"sent"`
	SkippedAfterEnd uint64            `json:"skipped_after_end"`
	Outcomes        map[string]uint64 `json:"outcomes"`
	// MaxLagNs is the worst gap between a request's intended and actual send time.
	MaxLagNs          uint64         `json:"max_lag_ns"`
	Latency           HistSummary    `json:"latency"`
	Faults            []AppliedFault `json:"faults"`
	UnsettledPayments uint64         `json:"unsettled_payments"`
}

type AppliedFault struct {
	AtNs  uint64 `json:"at_ns"`
	Role  string `json:"role"`
	Kind  string `json:"kind"`
	Error string `json:"error,omitempty"`
}
