package flashsale

import (
	"encoding/json"
	"fmt"
	"math"
	"slices"
	"strings"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func init() {
	register(KindTech{"load_balancer", "haproxy"}, (*renderer).haproxyLB)
	register(KindTech{"load_balancer", "envoy"}, (*renderer).envoyLB)
	register(KindTech{"load_balancer", "traefik"}, (*renderer).traefikLB)
	register(KindTech{"load_balancer", "apisix"}, (*renderer).apisixLB)
}

// buyerHeader carries the buyer id so consistent hashing pins a buyer to one replica.
const buyerHeader = "X-Failcraft-Buyer"

// lbAlgorithms mirrors LB_CAPABILITIES in sims/flashsale/model/src/capabilities.rs (D2): the algorithms each
// software offers, from the vendor pages cited there. peak_ewma has no real software.
var lbAlgorithms = map[string][]string{
	"nginx":   {"round_robin", "least_conn", "p2c", "ring_hash"},
	"haproxy": {"round_robin", "least_conn", "p2c", "ring_hash"},
	"envoy":   {"round_robin", "p2c", "ring_hash"},
	"traefik": {"round_robin", "p2c"},
	"apisix":  {"round_robin", "least_conn", "ring_hash", "ewma"},
}

type lbSpec struct {
	Algorithm string `json:"algorithm"`
	MaxConn   uint32 `json:"max_conn_per_backend"`
}

// lbCheck rejects what the technology cannot do, with the model's validation wording.
func lbCheck(b Box) (lbSpec, error) {
	var c lbSpec
	if err := json.Unmarshal(b.Raw, &c); err != nil {
		return c, fmt.Errorf("box %s: %w", b.ID, err)
	}
	tech := techOf(b)
	switch {
	case c.Algorithm == "peak_ewma":
		return c, fmt.Errorf("box %s: algorithm peak_ewma runs in simulation only (no real load balancer implements it)", b.ID)
	case !slices.Contains(lbAlgorithms[tech], c.Algorithm):
		return c, fmt.Errorf("box %s: algorithm %s not supported by load_balancer tech %s", b.ID, c.Algorithm, tech)
	case c.MaxConn > 0 && tech != "haproxy":
		return c, fmt.Errorf("box %s: max_conn_per_backend not supported by load_balancer tech %s", b.ID, tech)
	}
	return c, nil
}

func errDockerOnly(b Box) error {
	return fmt.Errorf("box %s: %s %s runs on Docker only for now (use --target docker)", b.ID, b.Kind, techOf(b))
}

// kubeP9 is the P9 technology that also runs on Kubernetes: single-pod servers that need no host features.
// The rest of the registry (proxies with mounted config, SQL engines, emulators) stays Docker only.
var kubeP9 = []KindTech{{"cache_kv", "redis"}, {"cache_kv", "memcached"}, {"queue_stream", "kafka"}, {"queue_stream", "nats"}, {"queue_stream", "redis_streams"}}

// kubeDockerOnly reports a box whose technology is registered but not in kubeP9 (or a CDC relay).
func kubeDockerOnly(b Box) bool {
	_, ok := renderers[KindTech{b.Kind, techOf(b)}]
	return (ok && !slices.Contains(kubeP9, KindTech{b.Kind, techOf(b)})) || (b.Kind == "outbox_relay" && relayIsCDC(b))
}

// tcpHealth is a shell-only probe: these images carry no curl or wget (distroless ones carry no shell at all).
func tcpHealth() *stack.Health {
	return &stack.Health{Test: []string{"CMD", "bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/8080"}, IntervalS: 1, TimeoutS: 3, Retries: 60}
}

// httpUpstream is the host a proxy box forwards to: the next box on its http link (a checkout is named by replica).
func (r *renderer) httpUpstream(b Box) (string, error) {
	up, ok := r.link(b.ID, "http")
	if !ok {
		return "", fmt.Errorf("box %s: %s needs an HTTP upstream", b.ID, b.Kind)
	}
	if up.Kind == "checkout" {
		return up.ID + "-1", nil
	}
	return up.ID, nil
}

// proxyService is a one-container proxy on port 8080 with its config file mounted and a shell health probe.
func (r *renderer) proxyService(b Box, image string, conf, target string, deps []string) (stack.Service, error) {
	s, err := r.base(b, b.ID, b.Kind, image)
	if err != nil {
		return s, err
	}
	s.Ports = []int{8080}
	s.Files = []stack.File{{Target: target, Content: conf}}
	s.Health = tcpHealth()
	s.DependsOn = map[string]string{}
	for _, d := range deps {
		s.DependsOn[d] = healthy
	}
	s.MemEstimateMiB, s.Hardened = 64, true
	return s, nil
}

// lbProxy resolves what every alternative balancer needs: its checked spec and the replica hosts.
func (r *renderer) lbProxy(b Box) (lbSpec, []string, error) {
	if r.k8s() {
		return lbSpec{}, nil, errDockerOnly(b)
	}
	c, err := lbCheck(b)
	if err != nil {
		return c, nil, err
	}
	servers, err := r.lbBackends(b)
	return c, servers, err
}

func (r *renderer) haproxyLB(b Box) ([]stack.Service, error) {
	c, servers, err := r.lbProxy(b)
	if err != nil {
		return nil, err
	}
	s, err := r.proxyService(b, "haproxy", haproxyLBConf(c, servers), "/usr/local/etc/haproxy/haproxy.cfg", servers)
	return []stack.Service{s}, err
}

// haproxyLBConf: retries 0 and no retry-on, so a failed POST is never sent to another replica; neither
// `option redispatch` nor `option abortonclose` is set, so a buyer that gives up leaves the server work running.
func haproxyLBConf(c lbSpec, servers []string) string {
	var b strings.Builder
	b.WriteString(haproxyDefaults)
	b.WriteString("frontend fe\n  bind :8080\n  monitor-uri /fc-health\n  default_backend checkout\nbackend checkout\n")
	switch c.Algorithm {
	case "round_robin":
		b.WriteString("  balance roundrobin\n")
	case "least_conn":
		b.WriteString("  balance leastconn\n")
	case "p2c":
		b.WriteString("  balance random(2)\n")
	case "ring_hash":
		b.WriteString("  balance hash req.hdr(" + buyerHeader + ")\n  hash-type consistent\n")
	}
	for i, s := range servers {
		fmt.Fprintf(&b, "  server s%d %s:8080", i+1, s)
		if c.MaxConn > 0 {
			fmt.Fprintf(&b, " maxconn %d", c.MaxConn)
		}
		b.WriteString("\n")
	}
	return b.String()
}

const haproxyDefaults = `global
  maxconn 20000
defaults
  mode http
  timeout connect 5s
  timeout client 120s
  timeout server 120s
  timeout queue 120s
  retries 0
`

// retryAfterS is the Retry-After value: the explicit hint, else the window, rounded up to whole seconds.
func retryAfterS(retryAfterMS *uint32, windowMS uint32) int {
	ms := windowMS
	if retryAfterMS != nil {
		ms = *retryAfterMS
	}
	return max(1, int(math.Ceil(float64(ms)/1000)))
}
