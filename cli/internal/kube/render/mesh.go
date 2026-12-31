package render

import (
	"fmt"

	corev1 "k8s.io/api/core/v1"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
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

// OffWaypoint keeps every Service but the mesh hosts' off the namespace's waypoint, as the simulation meshes only
// their HTTP hop: without it the database and Toxiproxy TCP traffic queues behind the same waypoint Envoy.
func OffWaypoint(ms []Manifest, hosts []stack.Service) {
	meshed := map[string]bool{}
	for _, h := range hosts {
		for _, n := range []string{h.Name, h.Name + "-pods", h.Name + previewSuffix} {
			meshed[n] = true
		}
	}
	for _, m := range ms {
		if svc, ok := m.Obj.(*corev1.Service); ok && !meshed[svc.Name] {
			if svc.Labels == nil {
				svc.Labels = map[string]string{}
			}
			svc.Labels["istio.io/use-waypoint"] = "none"
		}
	}
}

// MeshNotes lists the design's mesh settings that Istio ambient cannot express or that it runs differently from the
// simulation. svcs are the design's services; the one the mesh's sidecar is linked to carries the sidecar limits.
func MeshNotes(m flashsale.MeshSpec, svcs []stack.Service) []string {
	var out []string
	if m.RetryBudgetPct != 0 {
		out = append(out, "service mesh: retry_budget_pct has no Istio equivalent and is not applied (simulation only)")
	}
	if k := m.Retry.Backoff.Kind; k != "" && k != "none" {
		out = append(out, fmt.Sprintf("service mesh: retry backoff %s has no Istio equivalent and is not applied (simulation only)", k))
	}
	if m.Sidecar.MaxConcurrency > 0 && m.Sidecar.MaxPending == 0 {
		out = append(out, "service mesh: sidecar max_pending 0 renders as a pending queue of 1 (Istio reads 0 as unlimited)")
	}
	if m.Sidecar.CPURequestMilli > 0 || m.Sidecar.CPULimitMilli > 0 {
		out = append(out, "service mesh: ambient mode has no sidecars; sidecar cpu_request_millis, cpu_limit_millis and cpu_per_request are not applied (simulation only)")
	}
	if m.Sidecar.MaxConcurrency > 0 {
		for _, s := range svcs {
			if sidecarHost(m, s) && s.Kube.Autoscale != nil {
				out = append(out, fmt.Sprintf("service mesh: the waypoint enforces the sidecar limits once for %s, sized for its %d starting pods; unlike the simulation they do not grow with the autoscaler", s.Name, s.StartReplicas()))
			}
		}
	}
	return out
}

// sidecarHost reports whether the service runs on the deployment the mesh's sidecar is linked to.
func sidecarHost(m flashsale.MeshSpec, s stack.Service) bool {
	return m.DeploymentID != "" && s.Kube != nil && s.Kube.DeploymentID == m.DeploymentID
}

// Mesh renders an Istio ambient waypoint and per-host traffic policy for the HTTP services (checkout, payment).
// The design's sidecar limits are per pod, but the one waypoint Envoy enforces connectionPool limits across the
// whole host, so they are multiplied by the host's starting pods.
// shortcut: the limits are sized for StartReplicas and do not follow an autoscaler; render per scale event if needed.
func Mesh(ns string, m flashsale.MeshSpec, hosts []stack.Service) ([]Manifest, error) {
	if m.Retry.Retries < 0 || m.Retry.PerTryTimeoutMS < 0 || m.Outlier.Consecutive5xx < 0 || m.Outlier.BaseEjectionMS < 0 ||
		m.Outlier.MaxEjectionPct < 0 || m.Outlier.MaxEjectionPct > 100 || m.Sidecar.MaxConcurrency < 0 || m.Sidecar.MaxPending < 0 {
		return nil, fmt.Errorf("service mesh: negative or out-of-range value")
	}
	out := []Manifest{gatewayManifest("gateway.networking.k8s.io/v1", "Gateway", ns, waypointName, map[string]any{
		"gatewayClassName": "istio-waypoint",
		"listeners":        []any{map[string]any{"name": "mesh", "port": waypointPort, "protocol": "HBONE"}},
	})}
	for _, s := range hosts {
		h, pods := s.Name, int64(s.StartReplicas())
		policy := map[string]any{}
		pool := map[string]any{}
		if n := m.Sidecar.MaxConcurrency; n > 0 && sidecarHost(m, s) { // the simulation limits only the linked deployment
			pool["tcp"] = map[string]any{"maxConnections": int64(n) * pods}
			// Istio leaves 0 at its unlimited default; 1 is the closest bounded queue.
			pool["http"] = map[string]any{"http1MaxPendingRequests": max(1, int64(m.Sidecar.MaxPending)*pods)}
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
