package flashsale

import (
	"encoding/json"
	"fmt"
	"math"
	"strings"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func init() {
	register(KindTech{"rate_limiter", "nginx_envoy"}, (*renderer).nginxEnvoyLimiter)
	register(KindTech{"rate_limiter", "apisix"}, (*renderer).apisixLimiter)
	register(KindTech{"rate_limiter", "haproxy"}, (*renderer).haproxyLimiter)
}

type limiterSpec struct {
	Algorithm string `json:"algorithm"`
	RatePerS  uint32 `json:"rate_per_s"`
	Burst     uint32 `json:"burst"`
	WindowMS  uint32 `json:"window_ms"`
	Scope     struct {
		Kind      string `json:"kind"`
		Instances uint32 `json:"instances"`
	} `json:"scope"`
	OnBackendDown string  `json:"on_backend_down"`
	RetryAfterMS  *uint32 `json:"retry_after_ms"`
}

// retryAfter is the Retry-After in whole seconds, 0 (no header) without a retry_after_ms hint: the
// model's 429 then carries none either, and buyers keep their own backoff.
// shortcut: a sub-second hint is sent rounded up to 1 s where the model waits the exact ms; fine
// while hints are whole seconds.
func (l limiterSpec) retryAfter() int {
	if l.RetryAfterMS == nil {
		return 0
	}
	return max(1, int(math.Ceil(float64(*l.RetryAfterMS)/1000)))
}

// windowS is the window in whole seconds; the counters of Envoy's ratelimit and APISIX's limit-count count
// per second, minute and so on.
func (l limiterSpec) windowS() int { return max(1, int(math.Ceil(float64(l.WindowMS)/1000))) }

// sharedStore reports a limiter whose counters live in Valkey: Envoy + ratelimit (fixed window).
func (l limiterSpec) sharedStore(tech string) bool {
	return tech == "nginx_envoy" && l.Algorithm == "fixed_window"
}

// limiterCheck says which (tech, algorithm, scope) the real software cannot run. Every message starts with the box
// and names what to change. D2 rows record the same: nginx limit_req has token and leaky buckets only,
// envoyproxy/ratelimit is a fixed window, APISIX limit-count has window_type fixed|sliding, HAProxy's
// http_req_rate is a sliding window.
func limiterCheck(b Box) (limiterSpec, error) {
	var c limiterSpec
	if err := json.Unmarshal(b.Raw, &c); err != nil {
		return c, fmt.Errorf("box %s: %w", b.ID, err)
	}
	tech := techOf(b)
	bad := func(format string, args ...any) (limiterSpec, error) {
		return c, fmt.Errorf("box %s: rate_limiter tech %s: %s", b.ID, tech, fmt.Sprintf(format, args...))
	}
	if c.RatePerS == 0 {
		return bad("rate_per_s must be > 0")
	}
	switch tech {
	case "nginx_envoy":
		switch c.Algorithm {
		case "sliding_window":
			return bad("algorithm sliding_window is not supported (use apisix or haproxy)")
		case "fixed_window":
			if c.Scope.Kind == "per_instance" {
				return bad("scope per_instance has no shared counter to fix a window on")
			}
			if c.WindowMS != 1000 && c.WindowMS != 60000 {
				return bad("fixed_window needs window_ms 1000 or 60000 (ratelimit counts per second or minute)")
			}
		}
	case "apisix":
		if c.Scope.Kind == "per_instance" {
			return bad("scope per_instance runs on nginx_envoy only")
		}
	case "haproxy":
		if c.Algorithm != "sliding_window" {
			return bad("algorithm %s is not supported (a stick table is a sliding window)", c.Algorithm)
		}
		if c.Scope.Kind == "per_instance" {
			return bad("scope per_instance runs on nginx_envoy only")
		}
	}
	return c, nil
}

func (r *renderer) limiter(b Box) (limiterSpec, string, error) {
	if r.k8s() {
		return limiterSpec{}, "", errDockerOnly(b)
	}
	c, err := limiterCheck(b)
	if err != nil {
		return c, "", err
	}
	up, err := r.httpUpstream(b)
	return c, up, err
}

// buyerKey is the per-client counting key; global limits count one constant key.
func (l limiterSpec) perClient() bool { return l.Scope.Kind == "per_client" }

func (r *renderer) nginxEnvoyLimiter(b Box) ([]stack.Service, error) {
	c, up, err := r.limiter(b)
	if err != nil {
		return nil, err
	}
	if !c.sharedStore("nginx_envoy") {
		s, err := r.proxyService(b, "nginx", nginxLimitConf(c, up), "/etc/nginx/nginx.conf", []string{up})
		s.Health = &stack.Health{Test: []string{"CMD-SHELL", "wget -q -O /dev/null http://127.0.0.1:8080/fc-health || exit 1"}, IntervalS: 1, TimeoutS: 3, Retries: 60}
		return []stack.Service{s}, err
	}
	store, err := r.respServer(Box{ID: b.ID + "-store", Kind: "cache_kv", Raw: json.RawMessage("{}")}, "valkey", "valkey-server", "valkey-cli")
	if err != nil {
		return nil, err
	}
	s, err := r.envoyService(b, envoyLimitConf(b.ID, c, up), []string{up})
	if err != nil {
		return nil, err
	}
	rl, err := r.base(b, b.ID+"-ratelimit", b.Kind, "ratelimit")
	if err != nil {
		return nil, err
	}
	rl.Env = map[string]string{
		"LOG_LEVEL": "warn", "USE_STATSD": "false", "REDIS_SOCKET_TYPE": "tcp", "REDIS_URL": store[0].Name + ":6379",
		"REDIS_AUTH": r.o.Secrets.Valkey, "RUNTIME_ROOT": "/data", "RUNTIME_SUBDIRECTORY": "ratelimit", "RUNTIME_WATCH_ROOT": "false",
		"CACHE_KEY_PREFIX": "fc:" + b.ID + ":", // prefix-scoped, so a reset can flush only this limiter's keys
	}
	rl.Files = []stack.File{{Target: "/data/ratelimit/config/config.yaml", Content: ratelimitConf(c)}}
	rl.Ports = []int{8080}
	rl.DependsOn = map[string]string{store[0].Name: healthy}
	rl.MemEstimateMiB, rl.Hardened = 48, true
	s.DependsOn[rl.Name] = started
	return append(store, rl, s), nil
}

// nginxLimitConf is limit_req: token_bucket serves a burst at once (nodelay), leaky_bucket queues it. A
// per_instance limit models N limiter replicas: split_clients assigns each request to one of N counters, each its own
// bucket. shortcut: random assignment stands in for N containers behind a balancer; one container per replica later.
func nginxLimitConf(c limiterSpec, upstream string) string {
	var pre, key string
	switch c.Scope.Kind {
	case "per_instance":
		n := max(1, c.Scope.Instances)
		var parts []string
		for i := range n - 1 {
			parts = append(parts, fmt.Sprintf("    %.4g%% i%d;", 100/float64(n), i))
		}
		parts = append(parts, fmt.Sprintf("    * i%d;", n-1))
		pre = "  split_clients \"${request_id}\" $rl_key {\n" + strings.Join(parts, "\n") + "\n  }\n"
		key = "$rl_key"
	case "per_client":
		pre = "  map $http_x_failcraft_buyer $rl_key { \"\" $binary_remote_addr; default $http_x_failcraft_buyer; }\n"
		key = "$rl_key"
	default:
		key = "\"all\""
	}
	delay := ""
	if c.Algorithm == "token_bucket" {
		delay = " nodelay"
	}
	hdr := ""
	if s := c.retryAfter(); s > 0 {
		hdr = fmt.Sprintf("add_header Retry-After %d always;\n      ", s)
	}
	return fmt.Sprintf(`pid /tmp/nginx.pid;
events { worker_connections 4096; }
http {
  access_log off;
%s  limit_req_zone %s zone=rl:10m rate=%dr/s;
  limit_req_status 429;
  server {
    listen 8080;
    location = /fc-health { return 200; }
    error_page 429 @limited;
    location @limited {
      %sreturn 429;
    }
    location / {
      limit_req zone=rl burst=%d%s;
      proxy_pass http://%s:8080;
      proxy_http_version 1.1;
      proxy_set_header Connection "";
      proxy_read_timeout 120s;
      proxy_next_upstream off;
      proxy_ignore_client_abort on;
    }
  }
}
`, pre, key, c.RatePerS, hdr, c.Burst, delay, upstream)
}

// envoyLimitConf wires Envoy's ratelimit filter to the ratelimit service. failure_mode_deny true rejects every
// request while the store is unreachable (fail_closed); false lets them through (fail_open).
func envoyLimitConf(id string, c limiterSpec, upstream string) string {
	action := "                    - generic_key: { descriptor_value: all }\n"
	if c.perClient() {
		action = "                    - request_headers: { header_name: " + buyerHeader + ", descriptor_key: buyer }\n"
	}
	route := "                  rate_limits:\n                  - actions:\n" + action
	filter := fmt.Sprintf(`          - name: envoy.filters.http.ratelimit
            typed_config:
              "@type": type.googleapis.com/envoy.extensions.filters.http.ratelimit.v3.RateLimit
              domain: failcraft
              failure_mode_deny: %t
              timeout: 0.25s
              rate_limit_service:
                transport_api_version: V3
                grpc_service: { envoy_grpc: { cluster_name: ratelimit } }
`, c.OnBackendDown == "fail_closed")
	local := ""
	if s := c.retryAfter(); s > 0 {
		local = fmt.Sprintf(`          local_reply_config:
            mappers:
            - filter: { status_code_filter: { comparison: { op: EQ, value: { default_value: 429, runtime_key: fc.limited } } } }
              headers_to_add:
              - header: { key: Retry-After, value: "%d" }
`, s)
	}
	more := fmt.Sprintf(`  - name: ratelimit
    type: STRICT_DNS
    connect_timeout: 1s
    typed_extension_protocol_options:
      envoy.extensions.upstreams.http.v3.HttpProtocolOptions:
        "@type": type.googleapis.com/envoy.extensions.upstreams.http.v3.HttpProtocolOptions
        explicit_http_config: { http2_protocol_options: {} }
    load_assignment:
      cluster_name: ratelimit
      endpoints:
      - lb_endpoints:
        - endpoint: { address: { socket_address: { address: %s-ratelimit, port_value: 8081 } } }
`, id)
	return envoyBootstrap(route, filter, local, "ROUND_ROBIN", "", more, []string{upstream})
}

// ratelimitConf is envoyproxy/ratelimit's fixed-window descriptor: second or minute units only.
func ratelimitConf(c limiterSpec) string {
	unit, n := "second", c.RatePerS
	if c.WindowMS == 60000 {
		unit, n = "minute", c.RatePerS*60
	}
	key := "generic_key\n    value: all"
	if c.perClient() {
		key = "buyer"
	}
	return fmt.Sprintf("domain: failcraft\ndescriptors:\n  - key: %s\n    rate_limit:\n      unit: %s\n      requests_per_unit: %d\n", key, unit, n)
}

func (r *renderer) apisixLimiter(b Box) ([]stack.Service, error) {
	c, up, err := r.limiter(b)
	if err != nil {
		return nil, err
	}
	s, err := r.apisixService(b, apisixRoutes(lbSpec{Algorithm: "round_robin"}, []string{up}, apisixLimitPlugins(c)), []string{up})
	return []stack.Service{s}, err
}

// apisixLimitPlugins: limit-req for the buckets, limit-count for the windows (window_type fixed or sliding).
// shortcut: counters are local to the one APISIX container (a Redis policy only matters for several instances),
// so on_backend_down does not apply.
func apisixLimitPlugins(c limiterSpec) string {
	key := "server_addr"
	if c.perClient() {
		key = "http_x_failcraft_buyer"
	}
	var b strings.Builder
	b.WriteString("    plugins:\n")
	switch c.Algorithm {
	case "token_bucket", "leaky_bucket":
		// rate is requests per second above which a request waits (leaky) or, with nodelay, is served inside burst
		fmt.Fprintf(&b, "      limit-req:\n        rate: %d\n        burst: %d\n        key_type: var\n        key: %s\n        rejected_code: 429\n        nodelay: %t\n", c.RatePerS, c.Burst, key, c.Algorithm == "token_bucket")
	default:
		window := "fixed"
		if c.Algorithm == "sliding_window" {
			window = "sliding"
		}
		fmt.Fprintf(&b, "      limit-count:\n        count: %d\n        time_window: %d\n        window_type: %s\n        key_type: var\n        key: %s\n        rejected_code: 429\n", c.RatePerS*uint32(c.windowS()), c.windowS(), window, key) //nolint:gosec // windowS is clamped to >= 1 and bounded by the design validator
	}
	// limit-req and limit-count send no Retry-After
	if s := c.retryAfter(); s > 0 {
		fmt.Fprintf(&b, "      response-rewrite:\n        vars: [[\"status\", \"==\", 429]]\n        headers:\n          set:\n            Retry-After: \"%d\"\n", s)
	}
	return b.String()
}

func (r *renderer) haproxyLimiter(b Box) ([]stack.Service, error) {
	c, up, err := r.limiter(b)
	if err != nil {
		return nil, err
	}
	s, err := r.proxyService(b, "haproxy", haproxyLimitConf(c, up), "/usr/local/etc/haproxy/haproxy.cfg", []string{up})
	return []stack.Service{s}, err
}

// haproxyLimitConf counts requests per key in a stick table over window_ms and answers 429 above
// rate_per_s * window.
func haproxyLimitConf(c limiterSpec, upstream string) string {
	key := "str(all)"
	if c.perClient() {
		key = "req.hdr(" + buyerHeader + ")"
	}
	limit := uint64(c.RatePerS) * uint64(c.WindowMS) / 1000
	hdr := ""
	if s := c.retryAfter(); s > 0 {
		hdr = fmt.Sprintf(" hdr Retry-After %d", s)
	}
	return haproxyDefaults + fmt.Sprintf(`frontend fe
  bind :8080
  monitor-uri /fc-health
  stick-table type string len 64 size 100k expire 10s store http_req_rate(%d)
  http-request track-sc0 %s
  http-request return status 429%s content-type text/plain string "rate limited" if { sc_http_req_rate(0) gt %d }
  default_backend up
backend up
  server up %s:8080
`, c.WindowMS, key, hdr, limit, upstream)
}
