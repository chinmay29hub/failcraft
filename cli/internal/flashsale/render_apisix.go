package flashsale

import (
	"fmt"
	"strings"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func (r *renderer) apisixLB(b Box) ([]stack.Service, error) {
	c, servers, err := r.lbProxy(b)
	if err != nil {
		return nil, err
	}
	s, err := r.apisixService(b, apisixRoutes(c, servers, ""), servers)
	return []stack.Service{s}, err
}

// apisixService runs APISIX in standalone (YAML) mode: no etcd, no admin API.
func (r *renderer) apisixService(b Box, routes string, deps []string) (stack.Service, error) {
	s, err := r.proxyService(b, "apisix", routes, "/usr/local/apisix/conf/apisix.yaml", deps)
	s.Files = append(s.Files, stack.File{Target: "/usr/local/apisix/conf/config.yaml", Content: apisixConfig})
	s.MemEstimateMiB = 160
	return s, err
}

// proxy_ignore_client_abort keeps the upstream request running when a buyer gives up (P2a D3).
const apisixConfig = `deployment:
  role: data_plane
  role_data_plane:
    config_provider: yaml
apisix:
  node_listen: 8080
  enable_ipv6: false
nginx_config:
  http_server_configuration_snippet: |
    proxy_ignore_client_abort on;
    location = /fc-health { return 200; }
`

// apisixRoutes renders the standalone apisix.yaml. retries is 0 because APISIX otherwise retries a failed
// request on every other node (its default is the node count), which would repeat a POST. plugins is the
// route's plugin block, already indented.
func apisixRoutes(c lbSpec, hosts []string, plugins string) string {
	var b strings.Builder
	b.WriteString("routes:\n  - id: all\n    uri: /*\n    upstream_id: up\n")
	b.WriteString(plugins)
	b.WriteString("upstreams:\n  - id: up\n")
	switch c.Algorithm {
	case "round_robin":
		b.WriteString("    type: roundrobin\n")
	case "least_conn":
		b.WriteString("    type: least_conn\n")
	case "ewma":
		b.WriteString("    type: ewma\n")
	case "ring_hash": // a vars key must be one of APISIX's built-in variables, so the header form is used
		b.WriteString("    type: chash\n    hash_on: header\n    key: " + buyerHeader + "\n")
	}
	b.WriteString("    retries: 0\n    timeout: { connect: 5, send: 120, read: 120 }\n    nodes:\n")
	for _, h := range hosts {
		fmt.Fprintf(&b, "      \"%s:8080\": 1\n", h)
	}
	b.WriteString("#END\n")
	return b.String()
}
