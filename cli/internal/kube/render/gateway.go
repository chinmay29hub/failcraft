package render

import (
	"fmt"
	"net/http"
	"strconv"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/kube/kind"
)

const (
	gatewayGroup          = "gateway.networking.k8s.io"
	envoyProxyGroup       = "gateway.envoyproxy.io"
	envoyGatewayClassName = "gateway.envoyproxy.io/gatewayclass-controller"
	envoyConfigName       = "failcraft"
	gatewayPort           = int64(8080)
)

// Gateway renders a Gateway API entry and the EnvoyProxy settings for kind's mapped NodePort.
func Gateway(ns string, g flashsale.GatewaySpec) ([]Manifest, error) {
	if g.Backend == "" {
		return nil, fmt.Errorf("gateway %s: missing Service backend", g.ID)
	}
	rule, err := gatewayRule(g)
	if err != nil {
		return nil, err
	}
	gwAPI := gatewayGroup + "/v1"
	return []Manifest{
		gatewayManifest(envoyProxyGroup+"/v1alpha1", "EnvoyProxy", ns, envoyConfigName, map[string]any{
			"provider": map[string]any{
				"type": "Kubernetes",
				"kubernetes": map[string]any{
					"envoyService": map[string]any{
						"type":                  "NodePort",
						"externalTrafficPolicy": "Cluster", // kind maps the port on the control-plane node
						"patch": map[string]any{
							"type": "StrategicMerge",
							"value": map[string]any{"spec": map[string]any{"ports": []any{
								map[string]any{"port": gatewayPort, "nodePort": int64(kind.EntryNodePort)},
							}}},
						},
					},
				},
			},
		}),
		gatewayManifest(gwAPI, "GatewayClass", "", ns, map[string]any{
			"controllerName": envoyGatewayClassName,
			"parametersRef": map[string]any{
				"group": envoyProxyGroup, "kind": "EnvoyProxy", "name": envoyConfigName, "namespace": ns,
			},
		}),
		gatewayManifest(gwAPI, "Gateway", ns, g.ID, map[string]any{
			"gatewayClassName": ns,
			"listeners":        []any{map[string]any{"name": "http", "protocol": "HTTP", "port": gatewayPort}},
		}),
		// Envoy replaces an incoming X-Request-Id by default; checkout reads the buyer's numeric id from it (400 otherwise).
		gatewayManifest(envoyProxyGroup+"/v1alpha1", "ClientTrafficPolicy", ns, g.ID, map[string]any{
			"targetRefs": []any{map[string]any{"group": gatewayGroup, "kind": "Gateway", "name": g.ID}},
			"headers":    map[string]any{"requestID": "PreserveOrGenerate"},
		}),
		gatewayManifest(gwAPI, "HTTPRoute", ns, g.ID, map[string]any{
			"parentRefs": []any{map[string]any{"name": g.ID}},
			"rules":      []any{rule},
		}),
	}, nil
}

// GatewayTraefik renders the Gateway and HTTPRoute for Traefik's own GatewayClass (gateway tech traefik). The
// traefik add-on's chart listens on the same kind NodePort and creates neither the Gateway nor the class.
func GatewayTraefik(ns string, g flashsale.GatewaySpec) ([]Manifest, error) {
	if g.Backend == "" {
		return nil, fmt.Errorf("gateway %s: missing Service backend", g.ID)
	}
	rule, err := gatewayRule(g)
	if err != nil {
		return nil, err
	}
	gwAPI, name := gatewayGroup+"/v1", g.ID
	return []Manifest{
		gatewayManifest(gwAPI, "GatewayClass", "", "traefik", map[string]any{"controllerName": "traefik.io/gateway-controller"}),
		gatewayManifest(gwAPI, "Gateway", ns, name, map[string]any{
			"gatewayClassName": "traefik",
			"listeners":        []any{map[string]any{"name": "http", "protocol": "HTTP", "port": gatewayPort}},
		}),
		gatewayManifest(gwAPI, "HTTPRoute", ns, g.ID, map[string]any{
			"parentRefs": []any{map[string]any{"name": name}},
			"rules":      []any{rule},
		}),
	}, nil
}

func gatewayManifest(api, kind, ns, name string, spec map[string]any) Manifest {
	meta := map[string]any{"name": name}
	if ns != "" {
		meta["namespace"] = ns
	}
	return Manifest{APIVersion: api, Kind: kind, Name: name, Obj: map[string]any{
		"apiVersion": api, "kind": kind, "metadata": meta, "spec": spec,
	}}
}

func gatewayRule(g flashsale.GatewaySpec) (map[string]any, error) {
	rule := map[string]any{"backendRefs": []any{map[string]any{"name": g.Backend, "port": gatewayPort}}}
	timeouts := map[string]any{}
	if g.TimeoutMS > 0 {
		timeouts["request"] = gatewayDuration(g.TimeoutMS)
	}
	if perTry := g.Retry.PerTryTimeoutMS; perTry > 0 {
		if g.TimeoutMS > 0 {
			perTry = min(perTry, g.TimeoutMS)
		}
		timeouts["backendRequest"] = gatewayDuration(perTry)
	}
	if len(timeouts) != 0 {
		rule["timeouts"] = timeouts
	}
	if g.Retry.Retries > 0 {
		retry := map[string]any{
			"attempts": int64(g.Retry.Retries),
			"codes":    []any{int64(http.StatusServiceUnavailable)}, // checkout's error outcome
		}
		switch g.Retry.Backoff.Kind {
		case "none":
		case "fixed":
			if g.Retry.Backoff.MS > 0 {
				retry["backoff"] = gatewayDuration(g.Retry.Backoff.MS)
			}
		default:
			return nil, fmt.Errorf("gateway %s: backoff %s runs in simulation only", g.ID, g.Retry.Backoff.Kind)
		}
		rule["retry"] = retry
	}
	return rule, nil
}

func gatewayDuration(ms int) string {
	if ms < 100000 {
		return strconv.Itoa(ms) + "ms"
	}
	// Gateway API accepts at most five digits in each duration term.
	return fmt.Sprintf("%dh%dm%ds%dms", ms/3600000, ms/60000%60, ms/1000%60, ms%1000)
}
