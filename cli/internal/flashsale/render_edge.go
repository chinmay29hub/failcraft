package flashsale

import (
	"encoding/json"
	"errors"
	"fmt"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func (r *renderer) admissionService(b Box) ([]stack.Service, error) {
	if r.k8s() {
		return nil, fmt.Errorf("box %s: admission services require Docker Compose", b.ID)
	}
	if r.o.Secrets.GateKey == "" {
		return nil, errors.New("admission services require a stack gate key")
	}
	upstream, ok := r.link(b.ID, "http")
	if !ok {
		return nil, fmt.Errorf("box %s: admission service requires an HTTP upstream", b.ID)
	}
	upstreamService := upstream.ID
	if upstream.Kind == "checkout" {
		upstreamService += "-1"
	}
	var policy map[string]json.RawMessage
	if err := json.Unmarshal(b.Raw, &policy); err != nil {
		return nil, fmt.Errorf("box %s: admission policy: %w", b.ID, err)
	}
	delete(policy, "id")
	delete(policy, "kind")
	cfg, err := json.Marshal(struct {
		BoxID    string                     `json:"box_id"`
		Kind     string                     `json:"kind"`
		Policy   map[string]json.RawMessage `json:"policy"`
		Upstream string                     `json:"upstream"`
	}{b.ID, b.Kind, policy, "http://" + upstreamService + ":8080"})
	if err != nil {
		return nil, fmt.Errorf("box %s: admission config: %w", b.ID, err)
	}
	binary := map[string]string{"waiting_room": "/waitingroom", "lottery": "/lottery", "bot_filter": "/botfilter"}[b.Kind]
	s, err := r.base(b, b.ID, b.Kind, "failcraft-services")
	if err != nil {
		return nil, err
	}
	s.Command = []string{binary}
	s.Health = &stack.Health{Test: []string{"CMD", binary, "health"}, IntervalS: 1, TimeoutS: 3, Retries: 60}
	s.Env = map[string]string{"FAILCRAFT_CONFIG": string(cfg), "FAILCRAFT_GATE_KEY": r.o.Secrets.GateKey}
	s.Ports = []int{8080}
	s.DependsOn = map[string]string{upstreamService: healthy}
	s.Hardened = true
	s.MemEstimateMiB = 96
	return []stack.Service{s}, nil
}

func checkoutAdmission(d Design) []string {
	var ids []string
	for _, b := range d.Boxes {
		if b.Kind != "lottery" && b.Kind != "waiting_room" {
			continue
		}
		var cfg struct {
			Verify bool `json:"verify_at_checkout"`
		}
		if json.Unmarshal(b.Raw, &cfg) == nil && cfg.Verify {
			ids = append(ids, b.ID)
		}
	}
	return ids
}
