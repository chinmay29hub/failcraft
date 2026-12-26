package flashsale

import (
	"fmt"
	"strings"
)

// nginxConf renders the load balancer's nginx.conf over the checkout replicas.
//
// Nothing is retried on another replica (a POST is not safe to repeat), and proxy_ignore_client_abort keeps the
// upstream request running when a buyer's client times out, so the server-side work the model also continues
// still happens (P2a D3). The pid file is under /tmp because the image runs as a non-root user.
func nginxConf(algorithm string, servers []string) (string, error) {
	return upstreamConf(algorithm, servers, "", "", "")
}

// nginxConfResolve is nginxConf over cluster DNS names (Kubernetes): nginx re-resolves each host through kube-dns
// every second, so the upstream follows the ready pods behind a headless Service (open-source nginx >= 1.27.3).
func nginxConfResolve(algorithm string, hosts ...string) (string, error) {
	return upstreamConf(algorithm, hosts, "  resolver kube-dns.kube-system.svc.cluster.local valid=1s ipv6=off;\n", "    zone checkout 64k;\n", " resolve")
}

func upstreamConf(algorithm string, servers []string, resolver, zone, serverParam string) (string, error) {
	var algo string
	switch algorithm {
	case "round_robin":
	case "least_conn":
		algo = "    least_conn;\n"
	case "p2c":
		algo = "    random two least_conn;\n"
	case "ring_hash":
		algo = "    hash $http_x_failcraft_buyer consistent;\n"
	default:
		return "", fmt.Errorf("unknown load balancer algorithm %q", algorithm)
	}
	var b strings.Builder
	b.WriteString("pid /tmp/nginx.pid;\nevents { worker_connections 4096; }\nhttp {\n  access_log off;\n")
	b.WriteString(resolver)
	b.WriteString("  upstream checkout {\n")
	b.WriteString(zone)
	b.WriteString(algo)
	for _, s := range servers {
		fmt.Fprintf(&b, "    server %s:8080%s;\n", s, serverParam)
	}
	b.WriteString(`    keepalive 128;
  }
  server {
    listen 8080;
    location = /fc-health { return 200; }
    location / {
      proxy_pass http://checkout;
      proxy_http_version 1.1;
      proxy_set_header Connection "";
      proxy_read_timeout 120s;
      proxy_next_upstream off;
      proxy_ignore_client_abort on;
    }
  }
}
`)
	return b.String(), nil
}
