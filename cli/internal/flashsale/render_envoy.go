package flashsale

import (
	"fmt"
	"strings"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func (r *renderer) envoyLB(b Box) ([]stack.Service, error) {
	c, servers, err := r.lbProxy(b)
	if err != nil {
		return nil, err
	}
	s, err := r.envoyService(b, envoyLBConf(c, servers), servers)
	return []stack.Service{s}, err
}

func (r *renderer) envoyService(b Box, conf string, deps []string) (stack.Service, error) {
	s, err := r.proxyService(b, "envoy", conf, "/etc/envoy/envoy.yaml", deps)
	s.MemEstimateMiB = 96
	// the image's entrypoint chowns /dev/stdout as root, then drops to the envoy user
	s.CapAdd = []string{"CHOWN", "SETUID", "SETGID"}
	return s, err
}

// envoyLBConf is a static bootstrap. It has no retry_policy, so a POST is never repeated on another replica.
// Envoy's LEAST_REQUEST with choice_count 2 is power-of-two-choices. Envoy cancels the upstream request when the
// downstream aborts; the checkout replicas finish the work regardless (they run under context.WithoutCancel).
func envoyLBConf(c lbSpec, servers []string) string {
	policy, hash, extra := "ROUND_ROBIN", "", ""
	switch c.Algorithm {
	case "p2c":
		policy, extra = "LEAST_REQUEST", "    least_request_lb_config: { choice_count: 2 }\n"
	case "ring_hash":
		policy = "RING_HASH"
		hash = "                  hash_policy: [{ header: { header_name: " + buyerHeader + " } }]\n"
	}
	return envoyBootstrap(hash, "", "", policy, extra, "", servers)
}

// envoyBootstrap renders one listener on 8080 and one STRICT_DNS cluster named "up" over hosts.
// routeExtra and httpFilters are spliced into the route and filter chain (the rate limiter uses them).
func envoyBootstrap(routeExtra, httpFilters, hcmExtra, policy, clusterExtra, moreClusters string, hosts []string) string {
	var b strings.Builder
	b.WriteString(`static_resources:
  listeners:
  - name: ingress
    address: { socket_address: { address: 0.0.0.0, port_value: 8080 } }
    filter_chains:
    - filters:
      - name: envoy.filters.network.http_connection_manager
        typed_config:
          "@type": type.googleapis.com/envoy.extensions.filters.network.http_connection_manager.v3.HttpConnectionManager
          stat_prefix: ingress
          route_config:
            name: all
            virtual_hosts:
            - name: all
              domains: ["*"]
              routes:
              - match: { path: /fc-health }
                direct_response: { status: 200 }
              - match: { prefix: / }
                route:
                  cluster: up
                  timeout: 120s
`)
	b.WriteString(routeExtra)
	b.WriteString(hcmExtra)
	b.WriteString("          http_filters:\n")
	b.WriteString(httpFilters)
	b.WriteString(`          - name: envoy.filters.http.router
            typed_config:
              "@type": type.googleapis.com/envoy.extensions.filters.http.router.v3.Router
`)
	b.WriteString("  clusters:\n  - name: up\n    type: STRICT_DNS\n    connect_timeout: 5s\n    lb_policy: " + policy + "\n")
	b.WriteString(clusterExtra)
	b.WriteString("    load_assignment:\n      cluster_name: up\n      endpoints:\n      - lb_endpoints:\n")
	for _, h := range hosts {
		fmt.Fprintf(&b, "        - endpoint: { address: { socket_address: { address: %s, port_value: 8080 } } }\n", h)
	}
	b.WriteString(moreClusters)
	return b.String()
}
