package render

import (
	"encoding/json"
	"fmt"
	"strconv"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
)

const chaosAPI = "chaos-mesh.org/v1alpha1"

// Chaos renders one design fault as a Chaos Mesh object in ns, labelled with sim so cleanup can find it.
// pods and peer are the app.kubernetes.io/name of the target workload and, for partition, of the other side.
// shortcut: "reset" has no Chaos Mesh action and non-constant latency is not mapped; both are refused.
func Chaos(ns, sim, name, pods, peer string, f flashsale.ChaosSpec) (Manifest, error) {
	sel := func(app string) map[string]any {
		return map[string]any{"namespaces": []any{ns}, "labelSelectors": map[string]any{"app.kubernetes.io/name": app}}
	}
	spec := map[string]any{"mode": "all", "selector": sel(pods)}
	kind := "NetworkChaos"
	dur := func() { spec["duration"] = strconv.Itoa(f.Fault.DurationMS) + "ms" }
	switch f.Fault.Kind {
	case "pod_kill":
		if f.Fault.Count < 1 {
			return Manifest{}, fmt.Errorf("chaos %s: pod_kill needs count >= 1", f.ID)
		}
		kind = "PodChaos"
		spec["action"], spec["mode"], spec["value"], spec["gracePeriod"] = "pod-kill", "fixed", strconv.Itoa(f.Fault.Count), int64(0)
	case "latency":
		var d struct {
			Kind string `json:"kind"`
			NS   uint64 `json:"ns"`
		}
		if err := json.Unmarshal(f.Fault.Add, &d); err != nil || d.Kind != "constant" {
			return Manifest{}, fmt.Errorf("chaos %s: only constant latency maps to Chaos Mesh", f.ID)
		}
		spec["action"], spec["delay"] = "delay", map[string]any{"latency": strconv.FormatUint(d.NS, 10) + "ns"}
		dur()
	case "loss":
		if f.Fault.Prob <= 0 || f.Fault.Prob > 1 {
			return Manifest{}, fmt.Errorf("chaos %s: loss prob must be in (0, 1]", f.ID)
		}
		spec["action"], spec["loss"] = "loss", map[string]any{"loss": strconv.FormatFloat(f.Fault.Prob*100, 'f', -1, 64)}
		dur()
	case "partition":
		if peer == "" {
			return Manifest{}, fmt.Errorf("chaos %s: partition needs a peer workload", f.ID)
		}
		spec["action"], spec["direction"], spec["target"] = "partition", "both", map[string]any{"mode": "all", "selector": sel(peer)}
		dur()
	default:
		return Manifest{}, fmt.Errorf("chaos %s: fault %s runs in simulation only on Kubernetes", f.ID, f.Fault.Kind)
	}
	m := gatewayManifest(chaosAPI, kind, ns, name, spec)
	m.Obj.(map[string]any)["metadata"].(map[string]any)["labels"] = map[string]any{"dev.failcraft.sim": sim}
	return m, nil
}
