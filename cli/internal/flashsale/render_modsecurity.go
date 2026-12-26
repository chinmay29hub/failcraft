package flashsale

import (
	"encoding/json"
	"fmt"
	"strconv"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func init() {
	register(KindTech{"bot_filter", "modsecurity"}, (*renderer).modsecurity)
}

// crsThresholds maps the bot filter's detect_prob (the strictness knob) to the CRS settings that block more:
// a higher paranoia level enables more rules, a lower inbound anomaly threshold blocks on fewer matches. A row
// applies when detect_prob <= Max. The mapping is the failcraft's own; the knobs are documented at
// https://coreruleset.org/docs/2-how-crs-works/2-2-paranoia_levels/ and
// https://coreruleset.org/docs/2-how-crs-works/2-1-anomaly_scoring/ , and the image variables
// (BLOCKING_PARANOIA, ANOMALY_INBOUND, BACKEND) at https://github.com/coreruleset/modsecurity-crs-docker.
var crsThresholds = []struct {
	Max               float64
	Paranoia, Inbound int
}{
	{0.5, 1, 10}, {0.75, 1, 5}, {0.9, 2, 5}, {0.97, 3, 5}, {1, 4, 3},
}

// crsFor is the row for a detect_prob.
func crsFor(detectProb float64) (paranoia, inbound int) {
	for _, row := range crsThresholds {
		if detectProb <= row.Max {
			return row.Paranoia, row.Inbound
		}
	}
	last := crsThresholds[len(crsThresholds)-1]
	return last.Paranoia, last.Inbound
}

func (r *renderer) modsecurity(b Box) ([]stack.Service, error) {
	if r.k8s() {
		return nil, errDockerOnly(b)
	}
	var c struct {
		DetectProb float64 `json:"detect_prob"`
		Action     struct {
			Kind string `json:"kind"`
		} `json:"action"`
	}
	if err := json.Unmarshal(b.Raw, &c); err != nil {
		return nil, fmt.Errorf("box %s: %w", b.ID, err)
	}
	if c.Action.Kind != "deny" {
		return nil, fmt.Errorf("box %s: bot_filter modsecurity only denies (action %s runs in simulation only)", b.ID, c.Action.Kind)
	}
	up, err := r.httpUpstream(b)
	if err != nil {
		return nil, err
	}
	paranoia, inbound := crsFor(c.DetectProb)
	s, err := r.base(b, b.ID, b.Kind, "modsecurity-crs")
	if err != nil {
		return nil, err
	}
	s.Env = map[string]string{
		"BACKEND": "http://" + up + ":8080", "PORT": "8080",
		"BLOCKING_PARANOIA": strconv.Itoa(paranoia), "DETECTION_PARANOIA": strconv.Itoa(paranoia),
		"ANOMALY_INBOUND": strconv.Itoa(inbound), "MODSEC_RULE_ENGINE": "On",
	}
	s.Ports = []int{8080}
	s.Health = tcpHealth()
	s.DependsOn = map[string]string{up: healthy}
	s.MemEstimateMiB, s.Hardened = 128, true
	return []stack.Service{s}, nil
}
