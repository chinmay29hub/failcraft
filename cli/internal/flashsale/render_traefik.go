package flashsale

import (
	"fmt"
	"strings"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func (r *renderer) traefikLB(b Box) ([]stack.Service, error) {
	c, servers, err := r.lbProxy(b)
	if err != nil {
		return nil, err
	}
	s, err := r.proxyService(b, "traefik", traefikConf(c, servers), "/etc/traefik/dynamic.yml", servers)
	s.Command = []string{
		"--entryPoints.web.address=:8080", "--providers.file.filename=/etc/traefik/dynamic.yml",
		"--ping=true", "--ping.entryPoint=web", "--log.level=ERROR",
	}
	s.Health = &stack.Health{Test: []string{"CMD-SHELL", "wget -q -O /dev/null http://127.0.0.1:8080/ping || exit 1"}, IntervalS: 1, TimeoutS: 3, Retries: 60}
	return []stack.Service{s}, err
}

// traefikConf is a file-provider service with no retry middleware: Traefik repeats nothing unless that
// middleware is attached. It has no client-abort setting: the proxy cancels the upstream call when the buyer
// disconnects (a checkout replica still finishes its own work).
func traefikConf(c lbSpec, servers []string) string {
	strategy := map[string]string{"round_robin": "wrr", "p2c": "p2c"}[c.Algorithm]
	var b strings.Builder
	b.WriteString("http:\n  routers:\n    all: { rule: \"PathPrefix(`/`)\", service: up, entryPoints: [web] }\n  services:\n    up:\n      loadBalancer:\n        strategy: " + strategy + "\n        servers:\n")
	for _, s := range servers {
		fmt.Fprintf(&b, "        - url: http://%s:8080\n", s)
	}
	return b.String()
}
