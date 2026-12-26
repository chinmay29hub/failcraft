package render

import (
	"fmt"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
)

const (
	istioNet     = "networking.istio.io/v1"
	waypointName = "waypoint"
	meshRetryOn  = "5xx,reset,connect-failure"
	waypointPort = int64(15008)
	meshHTTPPort = int64(8080)
)

// MeshNamespaceLabels put the release namespace in the ambient mesh behind the waypoint.
var MeshNamespaceLabels = map[string]string{"istio.io/dataplane-mode": "ambient", "istio.io/use-waypoint": waypointName}

// MeshNotes lists what Istio cannot express: the design's retry budget and backoff are left out of the rendering.
func MeshNotes(m flashsale.MeshSpec) []string {
	var out []string
	if m.RetryBudgetPct != 0 {
		out = append(out, "service mesh: retry_budget_pct has no Istio equivalent and is not applied (simulation only)")
	}
	if k := m.Retry.Backoff.Kind; k != "" && k != "none" {
		out = append(out, fmt.Sprintf("service mesh: retry backoff %s has no Istio equivalent and is not applied (simulation only)", k))
	}
	return out
}

// Mesh renders an Istio ambient waypoint and per-host traffic policy for the HTTP services (checkout, payment).
func Mesh(ns string, m flashsale.MeshSpec, hosts []string) ([]Manifest, error) {
	if m.Retry.Retries < 0 || m.Retry.PerTryTimeoutMS < 0 || m.Outlier.Consecutive5xx < 0 || m.Outlier.BaseEjectionMS < 0 ||
		m.Outlier.MaxEjectionPct < 0 || m.Outlier.MaxEjectionPct > 100 || m.Sidecar.MaxConcurrency < 0 || m.Sidecar.MaxPending < 0 {
		return nil, fmt.Errorf("service mesh: negative or out-of-range value")
	}
	out := []Manifest{gatewayManifest("gateway.networking.k8s.io/v1", "Gateway", ns, waypointName, map[string]any{
		"gatewayClassName": "istio-waypoint",
		"listeners":        []any{map[string]any{"name": "mesh", "port": waypointPort, "protocol": "HBONE"}},
	})}
	for _, h := range hosts {
		policy := map[string]any{}
		pool := map[string]any{}
		if n := m.Sidecar.MaxConcurrency; n > 0 {
			pool["tcp"] = map[string]any{"maxConnections": int64(n)}
		}
		if n := m.Sidecar.MaxPending; n > 0 {
			pool["http"] = map[string]any{"http1MaxPendingRequests": int64(n)}
		}
		if len(pool) > 0 {
			policy["connectionPool"] = pool
		}
		if o := m.Outlier; o.Enabled {
			policy["outlierDetection"] = map[string]any{
				"consecutive5xxErrors": int64(o.Consecutive5xx),
				"interval":             "1s",
				"baseEjectionTime":     fmt.Sprintf("%dms", o.BaseEjectionMS),
				"maxEjectionPercent":   int64(o.MaxEjectionPct),
			}
		}
		fqdn := fmt.Sprintf("%s.%s.svc.cluster.local", h, ns)
		out = append(out, gatewayManifest(istioNet, "DestinationRule", ns, h, map[string]any{"host": fqdn, "trafficPolicy": policy}))
		if r := m.Retry; r.Retries > 0 {
			retries := map[string]any{"attempts": int64(r.Retries), "retryOn": meshRetryOn}
			if r.PerTryTimeoutMS > 0 {
				retries["perTryTimeout"] = fmt.Sprintf("%dms", r.PerTryTimeoutMS)
			}
			out = append(out, gatewayManifest(istioNet, "VirtualService", ns, h, map[string]any{
				"hosts": []any{fqdn},
				"http": []any{map[string]any{
					"route":   []any{map[string]any{"destination": map[string]any{"host": fqdn, "port": map[string]any{"number": meshHTTPPort}}}},
					"retries": retries,
				}},
			}))
		}
	}
	return out, nil
}
