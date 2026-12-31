package flashsale

import (
	"encoding/json"
	"fmt"
	"slices"
	"strings"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// edgeDesign is preset 4 (buyers, lb, checkout) with lbBox replacing the load balancer and, when edge is not
// nil, edge between the buyers and the balancer.
func edgeDesign(t *testing.T, lbBox, edge map[string]any) Design {
	t.Helper()
	raw := edit(t, presetRaw(t, 4), func(boxes, links []any) ([]any, []any) {
		for i, b := range boxes {
			if b.(map[string]any)["id"] == "lb" {
				boxes[i] = lbBox
			}
		}
		if edge != nil {
			boxes = append(boxes, edge)
			for _, l := range links {
				if l := l.(map[string]any); l["from"] == "buyers" {
					l["to"] = edge["id"]
				}
			}
			links = append(links, map[string]any{"from": edge["id"], "to": "lb", "role": "http"})
		}
		return boxes, links
	})
	return mustDesign(t, raw)
}

func lbBox(tech, alg string, maxConn int) map[string]any {
	b := map[string]any{"id": "lb", "kind": "load_balancer", "algorithm": alg}
	if tech != "" {
		b["tech"] = tech
	}
	if maxConn > 0 {
		b["max_conn_per_backend"] = maxConn
	}
	return b
}

func cdnBox(tech string, mod func(map[string]any)) map[string]any {
	b := map[string]any{"id": "cdn", "kind": "cdn", "edge_time": map[string]any{"kind": "constant", "ns": 2000000}, "ttl_ms": 1000,
		"stale_ms": 5000, "swr": "async", "collapsing": true, "cacheable": true, "hit_for_miss": false,
		"origin_time": map[string]any{"kind": "constant", "ns": 1000000}, "origin_concurrency": 8}
	if tech != "" {
		b["tech"] = tech
	}
	if mod != nil {
		mod(b)
	}
	return b
}

func limiterBox(tech, alg string, scope map[string]any, mod func(map[string]any)) map[string]any {
	b := map[string]any{"id": "limiter", "kind": "rate_limiter", "algorithm": alg, "rate_per_s": 100, "burst": 10, "window_ms": 1000,
		"scope": scope, "on_backend_down": "fail_open", "backend_rtt": map[string]any{"kind": "constant", "ns": 0}, "retry_after_ms": 2000}
	if tech != "" {
		b["tech"] = tech
	}
	if mod != nil {
		mod(b)
	}
	return b
}

func filterBox(detect float64, action string) map[string]any {
	return map[string]any{"id": "filter", "kind": "bot_filter", "tech": "modsecurity", "inspect_time": map[string]any{"kind": "constant", "ns": 1000},
		"detect_prob": detect, "false_positive_prob": 0.02, "action": map[string]any{"kind": action}}
}

func renderEdge(t *testing.T, d Design) []stack.Service {
	t.Helper()
	svcs, err := Services(d, renderOpts(t))
	if err != nil {
		t.Fatal(err)
	}
	return svcs
}

// conf is the one config file of a service (or a named target's).
func conf(t *testing.T, s stack.Service, target string) string {
	t.Helper()
	for _, f := range s.Files {
		if target == "" || f.Target == target {
			return f.Content
		}
	}
	t.Fatalf("%s has no file %q", s.Name, target)
	return ""
}

func wantAll(t *testing.T, what, text string, want ...string) {
	t.Helper()
	for _, w := range want {
		if !strings.Contains(text, w) {
			t.Errorf("%s lacks %q:\n%s", what, w, text)
		}
	}
}

func wantNone(t *testing.T, what, text string, bad ...string) {
	t.Helper()
	for _, w := range bad {
		if strings.Contains(text, w) {
			t.Errorf("%s contains %q:\n%s", what, w, text)
		}
	}
}

func TestRenderLBAlgorithms(t *testing.T) {
	for _, tc := range []struct{ tech, alg, want string }{
		{"nginx", "ring_hash", "hash $http_x_failcraft_buyer consistent;"},
		{"haproxy", "round_robin", "balance roundrobin"},
		{"haproxy", "least_conn", "balance leastconn"},
		{"haproxy", "p2c", "balance random(2)"},
		{"haproxy", "ring_hash", "hash-type consistent"},
		{"envoy", "round_robin", "lb_policy: ROUND_ROBIN"},
		{"envoy", "p2c", "choice_count: 2"},
		{"envoy", "ring_hash", "lb_policy: RING_HASH"},
		{"traefik", "round_robin", "strategy: wrr"},
		{"traefik", "p2c", "strategy: p2c"},
		{"apisix", "round_robin", "type: roundrobin"},
		{"apisix", "least_conn", "type: least_conn"},
		{"apisix", "ewma", "type: ewma"},
		{"apisix", "ring_hash", "hash_on: header\n    key: X-Failcraft-Buyer"},
	} {
		t.Run(tc.tech+"/"+tc.alg, func(t *testing.T) {
			svcs := renderEdge(t, edgeDesign(t, lbBox(tc.tech, tc.alg, 0), nil))
			lb := byName(t, svcs, "lb")
			var all strings.Builder
			for _, f := range lb.Files {
				all.WriteString(f.Content)
			}
			wantAll(t, tc.tech, all.String(), tc.want)
			if !lb.Hardened || lb.Ports[0] != 8080 || lb.DependsOn["checkout-1"] != healthy {
				t.Fatalf("wiring: %+v", lb)
			}
		})
	}
	t.Run("unsupported", func(t *testing.T) {
		for _, tc := range []struct {
			tech, alg string
			maxConn   int
			want      string
		}{
			{"traefik", "ewma", 0, "box lb: algorithm ewma not supported by load_balancer tech traefik"},
			{"envoy", "least_conn", 0, "box lb: algorithm least_conn not supported by load_balancer tech envoy"},
			{"nginx", "ewma", 0, "box lb: algorithm ewma not supported by load_balancer tech nginx"},
			{"nginx", "round_robin", 4, "box lb: max_conn_per_backend not supported by load_balancer tech nginx"},
			{"apisix", "peak_ewma", 0, "box lb: algorithm peak_ewma runs in simulation only"},
		} {
			d := edgeDesign(t, lbBox(tc.tech, tc.alg, tc.maxConn), nil)
			if got := d.Unsupported(); len(got) != 1 || !strings.HasPrefix(got[0], tc.want) {
				t.Errorf("Unsupported() = %q, want %q", got, tc.want)
			}
			if _, err := Services(d, renderOpts(t)); err == nil || !strings.HasPrefix(err.Error(), tc.want) && tc.tech != "nginx" {
				t.Errorf("Services error = %v, want %q", err, tc.want)
			}
		}
	})
}

func TestHAProxyMaxConnPerServer(t *testing.T) {
	lb := byName(t, renderEdge(t, edgeDesign(t, lbBox("haproxy", "least_conn", 4), nil)), "lb")
	c := conf(t, lb, "")
	for _, s := range []string{"server s1 checkout-1:8080 maxconn 4"} {
		wantAll(t, "haproxy", c, s)
	}
	if strings.Count(c, "maxconn 4") != strings.Count(c, "  server ") {
		t.Fatalf("every server needs the cap:\n%s", c)
	}
}

func TestNoTechRetriesPOST(t *testing.T) {
	type tc struct {
		name   string
		design Design
		svc    string
		want   []string // the "no retry" form
		bad    []string // retry keywords
	}
	hap := []string{"retry-on", "option redispatch", "option abortonclose", "retries 1", "retries 2", "retries 3"}
	scope := map[string]any{"kind": "global"}
	var cases []tc
	for _, tech := range []string{"nginx", "haproxy", "envoy", "traefik", "apisix"} {
		want, bad := []string(nil), []string{"retry_policy", "retries: 1", "retries: 2", "retries: 3", "middlewares", "retry:", "retry-on"}
		switch tech {
		case "nginx":
			want, bad = []string{"proxy_next_upstream off;"}, []string{"proxy_next_upstream error", "proxy_next_upstream_tries"}
		case "haproxy":
			want, bad = []string{"retries 0"}, hap
		case "apisix":
			want = []string{"retries: 0"}
		}
		cases = append(cases, tc{"lb/" + tech, edgeDesign(t, lbBox(tech, "round_robin", 0), nil), "lb", want, bad})
	}
	cases = append(cases,
		tc{"cdn/varnish", edgeDesign(t, lbBox("", "round_robin", 0), cdnBox("varnish", nil)), "cdn", []string{"return (pass)"}, []string{"restart", "retries"}},
		tc{"cdn/nginx_cache", edgeDesign(t, lbBox("", "round_robin", 0), cdnBox("nginx_cache", nil)), "cdn", []string{"proxy_next_upstream off;"}, []string{"proxy_next_upstream error", "proxy_next_upstream_tries"}},
		tc{"limiter/nginx", edgeDesign(t, lbBox("", "round_robin", 0), limiterBox("", "token_bucket", scope, nil)), "limiter", []string{"proxy_next_upstream off;"}, []string{"proxy_next_upstream error"}},
		tc{"limiter/envoy", edgeDesign(t, lbBox("", "round_robin", 0), limiterBox("", "fixed_window", scope, nil)), "limiter", nil, []string{"retry_policy", "retry-on"}},
		tc{"limiter/apisix", edgeDesign(t, lbBox("", "round_robin", 0), limiterBox("apisix", "sliding_window", scope, nil)), "limiter", []string{"retries: 0"}, []string{"retries: 1", "retries: 2"}},
		tc{"limiter/haproxy", edgeDesign(t, lbBox("", "round_robin", 0), limiterBox("haproxy", "sliding_window", scope, nil)), "limiter", []string{"retries 0"}, hap},
	)
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			var all strings.Builder
			for _, f := range byName(t, renderEdge(t, c.design), c.svc).Files {
				all.WriteString(f.Content)
			}
			wantAll(t, c.name, all.String(), c.want...)
			wantNone(t, c.name, all.String(), c.bad...)
		})
	}
	// ModSecurity: the image's nginx proxies to one BACKEND with its default proxy_next_upstream, which never
	// moves a POST that was sent; there is nothing to configure and no way to add a second backend.
	m := byName(t, renderEdge(t, edgeDesign(t, lbBox("", "round_robin", 0), filterBox(0.9, "deny"))), "filter")
	if m.Env["BACKEND"] != "http://lb:8080" {
		t.Fatalf("BACKEND = %q", m.Env["BACKEND"])
	}
}

func TestRenderVarnishTogglesCollapsingAndGrace(t *testing.T) {
	vcl := func(mod func(map[string]any)) string {
		svcs := renderEdge(t, edgeDesign(t, lbBox("", "round_robin", 0), cdnBox("", mod)))
		return conf(t, byName(t, svcs, "cdn"), "/etc/varnish/default.vcl")
	}
	on := vcl(nil)
	wantAll(t, "default", on, `.host = "lb"`, "set beresp.ttl = 1000ms;", "set beresp.grace = 5000ms;",
		`set bereq.http.X-Failcraft-Via = "cdn";`, `req.method != "GET" && req.method != "HEAD") { return (pass); }`)
	wantNone(t, "collapsing on", on, "hash_ignore_busy")
	wantAll(t, "collapsing off", vcl(func(b map[string]any) { b["collapsing"] = false }), "set req.hash_ignore_busy = true;")
	wantAll(t, "swr none", vcl(func(b map[string]any) { b["swr"] = "none" }), "set beresp.grace = 0ms;")
	wantAll(t, "hit for miss", vcl(func(b map[string]any) { b["hit_for_miss"] = true }), "set beresp.uncacheable = true;")
	wantNone(t, "no hit for miss", on, "uncacheable")
	wantAll(t, "not cacheable", vcl(func(b map[string]any) { b["cacheable"] = false }), "  return (pass);\n}")
}

func TestRenderNginxCacheSWRModes(t *testing.T) {
	conf1 := func(mod func(map[string]any)) string {
		svcs := renderEdge(t, edgeDesign(t, lbBox("", "round_robin", 0), cdnBox("nginx_cache", mod)))
		return conf(t, byName(t, svcs, "cdn"), "/etc/nginx/nginx.conf")
	}
	naive := conf1(func(b map[string]any) { b["swr"] = "naive" })
	wantAll(t, "naive", naive, "proxy_cache_use_stale updating;", "proxy_cache_lock on;", "proxy_cache_valid 200 1s;", `proxy_set_header X-Failcraft-Via "cdn";`)
	wantNone(t, "naive", naive, "proxy_cache_background_update")
	wantAll(t, "async", conf1(nil), "proxy_cache_use_stale updating;", "proxy_cache_background_update on;")
	none := conf1(func(b map[string]any) { b["swr"] = "none"; b["collapsing"] = false })
	wantAll(t, "none", none, "proxy_cache_lock off;")
	wantNone(t, "none", none, "use_stale", "background_update")
	wantNone(t, "uncacheable", conf1(func(b map[string]any) { b["cacheable"] = false }), "proxy_cache ")
}

func TestRenderModSecurityThresholdMapping(t *testing.T) {
	for _, tc := range []struct {
		detect                      float64
		paranoia, inbound, wantAnom string
	}{
		{0.3, "1", "10", ""}, {0.5, "1", "10", ""}, {0.7, "1", "5", ""}, {0.9, "2", "5", ""}, {0.95, "3", "5", ""}, {0.99, "4", "3", ""},
	} {
		t.Run(fmt.Sprint(tc.detect), func(t *testing.T) {
			m := byName(t, renderEdge(t, edgeDesign(t, lbBox("", "round_robin", 0), filterBox(tc.detect, "deny"))), "filter")
			if m.Env["BLOCKING_PARANOIA"] != tc.paranoia || m.Env["ANOMALY_INBOUND"] != tc.inbound || m.Env["BACKEND"] != "http://lb:8080" {
				t.Fatalf("env = %v", m.Env)
			}
		})
	}
	if _, err := Services(edgeDesign(t, lbBox("", "round_robin", 0), filterBox(0.9, "tarpit")), renderOpts(t)); err == nil {
		t.Fatal("a tarpit action must not render for ModSecurity")
	}
}

func TestRenderRateLimiterFailMode(t *testing.T) {
	for _, tc := range []struct{ down, want string }{{"fail_closed", "failure_mode_deny: true"}, {"fail_open", "failure_mode_deny: false"}} {
		d := edgeDesign(t, lbBox("", "round_robin", 0), limiterBox("", "fixed_window", map[string]any{"kind": "global"}, func(b map[string]any) { b["on_backend_down"] = tc.down }))
		svcs := renderEdge(t, d)
		wantAll(t, tc.down, conf(t, byName(t, svcs, "limiter"), ""), tc.want, `value: "2"`, "generic_key")
		rl := byName(t, svcs, "limiter-ratelimit")
		wantAll(t, "ratelimit", conf(t, rl, ""), "unit: second", "requests_per_unit: 100")
		if rl.Env["REDIS_URL"] != "limiter-store:6379" || rl.Env["CACHE_KEY_PREFIX"] != "fc:limiter:" || byName(t, svcs, "limiter-store").Image == "" {
			t.Fatalf("ratelimit wiring: %v", rl.Env)
		}
	}
}

// Without a retry_after_ms hint the model's 429 carries no Retry-After, so no real limiter sends one:
// the loadgen honours the header in place of the buyer's backoff.
func TestRenderRateLimiterRetryAfterOnlyWithHint(t *testing.T) {
	noHint := func(b map[string]any) { delete(b, "retry_after_ms") }
	for _, tc := range []struct{ tech, alg string }{{"", "token_bucket"}, {"", "fixed_window"}, {"apisix", "token_bucket"}, {"haproxy", "sliding_window"}} {
		d := edgeDesign(t, lbBox("", "round_robin", 0), limiterBox(tc.tech, tc.alg, map[string]any{"kind": "global"}, noHint))
		path := ""
		if tc.tech == "apisix" {
			path = "/usr/local/apisix/conf/apisix.yaml"
		}
		wantNone(t, tc.tech+" "+tc.alg, conf(t, byName(t, renderEdge(t, d), "limiter"), path), "Retry-After")
	}
}

func TestRenderRateLimiters(t *testing.T) {
	global, perClient := map[string]any{"kind": "global"}, map[string]any{"kind": "per_client"}
	nginxConf := func(alg string, scope map[string]any) string {
		d := edgeDesign(t, lbBox("", "round_robin", 0), limiterBox("", alg, scope, nil))
		return conf(t, byName(t, renderEdge(t, d), "limiter"), "")
	}
	wantAll(t, "token", nginxConf("token_bucket", global), "limit_req_zone \"all\" zone=rl:10m rate=100r/s;", "burst=10 nodelay;", "add_header Retry-After 2 always;", "limit_req_status 429;")
	leaky := nginxConf("leaky_bucket", perClient)
	wantAll(t, "leaky", leaky, "limit_req zone=rl burst=10;", "$http_x_failcraft_buyer")
	wantNone(t, "leaky", leaky, "nodelay")
	two := nginxConf("leaky_bucket", map[string]any{"kind": "per_instance", "instances": 2})
	wantAll(t, "per instance", two, "split_clients", "50% i0;", "* i1;", "limit_req_zone $rl_key")

	apisix := func(alg string, scope map[string]any) string {
		d := edgeDesign(t, lbBox("", "round_robin", 0), limiterBox("apisix", alg, scope, nil))
		return conf(t, byName(t, renderEdge(t, d), "limiter"), "/usr/local/apisix/conf/apisix.yaml")
	}
	wantAll(t, "apisix sliding", apisix("sliding_window", global), "limit-count:", "window_type: sliding", "count: 100", "Retry-After: \"2\"", "rejected_code: 429", "retries: 0")
	wantAll(t, "apisix fixed", apisix("fixed_window", perClient), "window_type: fixed", "key: http_x_failcraft_buyer")
	wantAll(t, "apisix bucket", apisix("token_bucket", global), "limit-req:", "nodelay: true")

	d := edgeDesign(t, lbBox("", "round_robin", 0), limiterBox("haproxy", "sliding_window", perClient, nil))
	wantAll(t, "haproxy", conf(t, byName(t, renderEdge(t, d), "limiter"), ""), "http_req_rate(1000)", "track-sc0 req.hdr(X-Failcraft-Buyer)", "status 429 hdr Retry-After 2", "gt 100 }", "server up lb:8080")

	for _, bad := range []struct {
		tech, alg string
		scope     map[string]any
		want      string
	}{
		{"", "sliding_window", global, "algorithm sliding_window is not supported"},
		{"", "fixed_window", map[string]any{"kind": "per_instance", "instances": 2}, "per_instance"},
		{"apisix", "token_bucket", map[string]any{"kind": "per_instance", "instances": 2}, "per_instance runs on nginx_envoy only"},
		{"haproxy", "token_bucket", global, "algorithm token_bucket is not supported"},
	} {
		d := edgeDesign(t, lbBox("", "round_robin", 0), limiterBox(bad.tech, bad.alg, bad.scope, nil))
		got := d.Unsupported()
		if len(got) != 1 || !strings.Contains(got[0], bad.want) || !strings.HasPrefix(got[0], "box limiter: rate_limiter tech ") {
			t.Errorf("%s/%s: Unsupported() = %q, want %q", bad.tech, bad.alg, got, bad.want)
		}
	}
}

func TestEdgeTechsAreRealSupport(t *testing.T) {
	var got []string
	for _, k := range RealSupport() {
		if slices.Contains([]string{"cdn", "rate_limiter", "load_balancer"}, k.Kind) || k.Kind == "bot_filter" {
			got = append(got, k.Kind+"/"+k.Tech)
		}
	}
	want := []string{"bot_filter/", "bot_filter/modsecurity", "cdn/", "cdn/nginx_cache", "load_balancer/apisix", "load_balancer/envoy", "load_balancer/haproxy",
		"load_balancer/nginx", "load_balancer/traefik", "rate_limiter/apisix", "rate_limiter/haproxy", "rate_limiter/nginx_envoy"}
	if !slices.Equal(got, want) {
		t.Fatalf("RealSupport edge = %q, want %q", got, want)
	}
}

var _ = json.Marshal

func TestCheckoutNamesAlternativeLB(t *testing.T) {
	for tech, want := range map[string]string{"haproxy": `"lb":"lb"`, "": ""} {
		svcs, err := Services(edgeDesign(t, lbBox(tech, "round_robin", 0), nil), renderOpts(t))
		if err != nil {
			t.Fatal(err)
		}
		if got := strings.Contains(byName(t, svcs, "checkout-1").Env["FAILCRAFT_CONFIG"], `"lb":"lb"`); got != (want != "") {
			t.Errorf("tech %q: lb in config = %v", tech, got)
		}
	}
}
