package flashsale

import (
	"encoding/json"
	"fmt"
	"math"
	"strings"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func init() {
	register(KindTech{"cdn", "varnish"}, (*renderer).varnish)
	register(KindTech{"cdn", "nginx_cache"}, (*renderer).nginxCache)
}

// viaHeader names the CDN box on every request it sends to the origin, so the checkout can count
// origin_requests_total{box=<via>}.
const viaHeader = "X-Failcraft-Via"

type cdnSpec struct {
	TTLMS      uint32 `json:"ttl_ms"`
	StaleMS    uint32 `json:"stale_ms"`
	SWR        string `json:"swr"`
	Collapsing bool   `json:"collapsing"`
	Cacheable  bool   `json:"cacheable"`
	HitForMiss bool   `json:"hit_for_miss"`
}

func (r *renderer) cdnSpec(b Box) (cdnSpec, string, error) {
	var c cdnSpec
	if r.k8s() {
		return c, "", errDockerOnly(b)
	}
	if err := json.Unmarshal(b.Raw, &c); err != nil {
		return c, "", fmt.Errorf("box %s: %w", b.ID, err)
	}
	up, err := r.httpUpstream(b)
	return c, up, err
}

// graceMS is the stale window: none when stale-while-revalidate is off.
func (c cdnSpec) graceMS() uint32 {
	if c.SWR == "none" {
		return 0
	}
	return c.StaleMS
}

func (r *renderer) varnish(b Box) ([]stack.Service, error) {
	c, up, err := r.cdnSpec(b)
	if err != nil {
		return nil, err
	}
	s, err := r.proxyService(b, "varnish", varnishVCL(b.ID, c, up), "/etc/varnish/default.vcl", []string{up})
	s.Command = []string{"varnishd", "-F", "-f", "/etc/varnish/default.vcl", "-a", ":8080", "-s", "malloc,64m"}
	s.MemEstimateMiB = 96
	return []stack.Service{s}, err
}

// varnishVCL: beresp.ttl is ttl_ms and beresp.grace the stale window (0 with swr none). Varnish refreshes a
// graced object in the background, so swr naive and async both map to grace. Request collapsing is Varnish's
// default (the waiting list); `req.hash_ignore_busy` turns it off, so every miss during a refresh reaches the
// origin. Only GET and HEAD are looked up: anything else, a POST included, is passed uncached. Varnish does not
// retry a backend request on another backend by itself (no .probe, one backend).
func varnishVCL(id string, c cdnSpec, upstream string) string {
	var b strings.Builder
	fmt.Fprintf(&b, "vcl 4.1;\nbackend default {\n  .host = %q;\n  .port = \"8080\";\n  .connect_timeout = 5s;\n  .first_byte_timeout = 120s;\n  .between_bytes_timeout = 120s;\n}\n", upstream)
	b.WriteString("sub vcl_recv {\n  if (req.url == \"/fc-health\") { return (synth(200)); }\n")
	b.WriteString("  if (req.method != \"GET\" && req.method != \"HEAD\") { return (pass); }\n")
	if !c.Cacheable {
		b.WriteString("  return (pass);\n")
	}
	if !c.Collapsing {
		b.WriteString("  set req.hash_ignore_busy = true;\n")
	}
	b.WriteString("}\nsub vcl_backend_fetch {\n  set bereq.http." + viaHeader + " = " + fmt.Sprintf("%q", id) + ";\n}\n")
	b.WriteString("sub vcl_backend_response {\n")
	fmt.Fprintf(&b, "  set beresp.ttl = %dms;\n  set beresp.grace = %dms;\n  set beresp.keep = 0s;\n", c.TTLMS, c.graceMS())
	if c.HitForMiss {
		// an uncacheable response becomes a hit-for-miss object: later requests skip the waiting list
		b.WriteString("  if (beresp.status >= 500 || beresp.http.Set-Cookie) {\n    set beresp.ttl = 120s;\n    set beresp.uncacheable = true;\n  }\n")
	}
	b.WriteString("}\nsub vcl_synth {\n  set resp.body = \"ok\";\n  return (deliver);\n}\n")
	return b.String()
}

func (r *renderer) nginxCache(b Box) ([]stack.Service, error) {
	c, up, err := r.cdnSpec(b)
	if err != nil {
		return nil, err
	}
	s, err := r.proxyService(b, "nginx", nginxCacheConf(b.ID, c, up), "/etc/nginx/nginx.conf", []string{up})
	s.Health = &stack.Health{Test: []string{"CMD-SHELL", "wget -q -O /dev/null http://127.0.0.1:8080/fc-health || exit 1"}, IntervalS: 1, TimeoutS: 3, Retries: 60}
	s.MemEstimateMiB = 64
	return []stack.Service{s}, err
}

// nginxCacheConf: proxy_cache_lock is request collapsing; `use_stale updating` serves stale to everyone but the
// one request that refreshes, and proxy_cache_background_update makes that refresh asynchronous (swr async only).
// proxy_cache_methods defaults to GET and HEAD, so a POST goes straight through, and proxy_next_upstream is off.
func nginxCacheConf(id string, c cdnSpec, upstream string) string {
	ttl := max(1, int(math.Ceil(float64(c.TTLMS)/1000))) // proxy_cache_valid has whole-second resolution
	inactive := ttl + int(math.Ceil(float64(c.StaleMS)/1000))
	lock := "off"
	if c.Collapsing {
		lock = "on"
	}
	var cache string
	if c.Cacheable {
		cache = fmt.Sprintf("      proxy_cache cdn;\n      proxy_cache_valid 200 %ds;\n      proxy_cache_lock %s;\n", ttl, lock)
		if c.SWR != "none" {
			cache += "      proxy_cache_use_stale updating;\n"
		}
		if c.SWR == "async" {
			cache += "      proxy_cache_background_update on;\n"
		}
	}
	return fmt.Sprintf(`pid /tmp/nginx.pid;
events { worker_connections 4096; }
http {
  access_log off;
  proxy_cache_path /tmp/cdn levels=1:2 keys_zone=cdn:10m max_size=64m inactive=%ds use_temp_path=off;
  server {
    listen 8080;
    location = /fc-health { return 200; }
    location / {
      proxy_pass http://%s:8080;
      proxy_http_version 1.1;
      proxy_set_header Connection "";
      proxy_set_header %s "%s";
      proxy_read_timeout 120s;
      proxy_next_upstream off;
      proxy_ignore_client_abort on;
%s    }
  }
}
`, inactive, upstream, viaHeader, id, cache)
}
