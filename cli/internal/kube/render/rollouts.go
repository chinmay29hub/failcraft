package render

import (
	"encoding/json"
	"fmt"
	"strconv"

	corev1 "k8s.io/api/core/v1"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

const (
	rolloutAPI    = "argoproj.io/v1alpha1"
	previewSuffix = "-preview"
	badReleaseEnv = "FAILCRAFT_BAD_RELEASE" // the downward API reads stack.BadReleaseAnnotation into it
)

// rolloutKind is "canary" or "blue_green" when the service's deployment control asks for an Argo Rollout.
func rolloutKind(s stack.Service) string {
	if s.Kube == nil || s.Stateful {
		return ""
	}
	if k := s.Kube.Rollout.Kind; k == "canary" || k == "blue_green" {
		return k
	}
	return ""
}

// rollout renders the Rollout that replaces the service's Deployment: same selector and pod template.
// shortcut: no traffic router, so a canary weight is a replica ratio; add trafficRouting when a router exists.
// The new version is the template carrying the BadReleaseAnnotation (see faults), not a new image.
func rollout(om metav1.ObjectMeta, s stack.Service, replicas int32, sel *metav1.LabelSelector, tmpl corev1.PodTemplateSpec) (Manifest, error) {
	if s.Kube.CPUAutoscaling() {
		return Manifest{}, fmt.Errorf("a %s rollout with a CPU autoscaler is not supported yet", s.Kube.Rollout.Kind)
	}
	pod, err := toMap(tmpl)
	if err != nil {
		return Manifest{}, err
	}
	selector, err := toMap(sel)
	if err != nil {
		return Manifest{}, err
	}
	r := s.Kube.Rollout
	if r.ErrorRate < 0 || r.ErrorRate > 1 {
		return Manifest{}, fmt.Errorf("rollout error_rate %v out of range 0..1", r.ErrorRate)
	}
	spec := map[string]any{"replicas": int64(replicas), "selector": selector, "template": pod}
	if r.Kind == "blue_green" {
		bg := map[string]any{"activeService": s.Name, "previewService": s.Name + previewSuffix, "scaleDownDelaySeconds": int64(30)}
		switch {
		case r.AutoPromotionMS == nil:
			bg["autoPromotionEnabled"] = false
		case *r.AutoPromotionMS < 0:
			return Manifest{}, fmt.Errorf("blue_green auto_promotion_ms %d out of range", *r.AutoPromotionMS)
		default:
			bg["autoPromotionEnabled"], bg["autoPromotionSeconds"] = true, seconds(*r.AutoPromotionMS)
		}
		spec["strategy"] = map[string]any{"blueGreen": bg}
	} else {
		steps := []any{}
		for _, st := range r.Steps {
			switch {
			case st.Kind == "set_weight" && st.WeightPct >= 0 && st.WeightPct <= 100:
				steps = append(steps, map[string]any{"setWeight": int64(st.WeightPct)})
			case st.Kind == "pause" && st.PauseMS > 0:
				steps = append(steps, map[string]any{"pause": map[string]any{"duration": strconv.FormatInt(seconds(st.PauseMS), 10) + "s"}})
			case st.Kind == "pause" && st.PauseMS == 0:
				steps = append(steps, map[string]any{"pause": map[string]any{}}) // waits for a manual promotion
			default:
				return Manifest{}, fmt.Errorf("canary step %+v out of range", st)
			}
		}
		spec["strategy"] = map[string]any{"canary": map[string]any{
			"maxSurge": strconv.Itoa(r.MaxSurgePct) + "%", "maxUnavailable": strconv.Itoa(r.MaxUnavailablePct) + "%", "steps": steps,
		}}
	}
	m := gatewayManifest(rolloutAPI, "Rollout", om.Namespace, om.Name, spec)
	m.Obj.(map[string]any)["metadata"].(map[string]any)["labels"] = toAnyMap(om.Labels)
	return m, nil
}

func toMap(v any) (map[string]any, error) {
	b, err := json.Marshal(v)
	if err != nil {
		return nil, err
	}
	var m map[string]any
	return m, json.Unmarshal(b, &m)
}

func toAnyMap(in map[string]string) map[string]any {
	out := make(map[string]any, len(in))
	for k, v := range in {
		out[k] = v
	}
	return out
}
