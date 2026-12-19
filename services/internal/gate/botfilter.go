package gate

import (
	"errors"
	"hash/fnv"
	"math"
	"math/rand/v2"
	"net/http"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/dist"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

type BotFilterConfig struct {
	InspectTime       dist.Dist    `json:"inspect_time"`
	DetectProb        float64      `json:"detect_prob"`
	FalsePositiveProb float64      `json:"false_positive_prob"`
	Action            FilterAction `json:"action"`
}

type FilterAction struct {
	Kind        string    `json:"kind"`
	AbandonProb float64   `json:"abandon_prob"`
	SolveTime   dist.Dist `json:"solve_time"`
	DelayMS     uint32    `json:"delay_ms"`
}

type BotFilter struct {
	cfg           BotFilterConfig
	metrics       *svc.Metrics
	requests      map[string]string
	blockedHuman  string
	blockedBot    string
	abandoned     string
	inspectStream uint64

	run     RunConfig
	inspect *rand.Rand
	cleared map[uint32]bool
}

func NewBotFilter(cfg BotFilterConfig, box string, metrics *svc.Metrics) (*BotFilter, error) {
	if !validProbability(cfg.DetectProb) || !validProbability(cfg.FalsePositiveProb) || cfg.InspectTime.Kind == "" {
		return nil, errors.New("bot filter requires inspect_time and valid detection probabilities")
	}
	switch cfg.Action.Kind {
	case "deny", "tarpit":
	case "challenge":
		if !validProbability(cfg.Action.AbandonProb) || cfg.Action.SolveTime.Kind == "" {
			return nil, errors.New("bot filter challenge requires solve_time and a valid abandon_prob")
		}
	default:
		return nil, errors.New("unknown bot filter action")
	}
	f := &BotFilter{
		cfg: cfg, metrics: metrics,
		requests:      requestIDs(box, "pass", "deny", "challenge", "tarpit"),
		blockedHuman:  svc.MetricID("blocked_total", "box", box, "who", "human"),
		blockedBot:    svc.MetricID("blocked_total", "box", box, "who", "bot"),
		abandoned:     svc.MetricID("abandoned_total", "box", box),
		inspectStream: streamID("box/" + box + "/filter"),
	}
	f.Reset(RunConfig{})
	return f, nil
}

func (f *BotFilter) Reset(run RunConfig) {
	f.run = run
	f.inspect = simulationDraw(run.Seed, f.inspectStream)
	f.cleared = make(map[uint32]bool)
	for _, key := range f.requests {
		f.metrics.Inc(key, 0)
	}
	for _, key := range []string{f.blockedHuman, f.blockedBot, f.abandoned} {
		f.metrics.Inc(key, 0)
	}
}

func (f *BotFilter) Advance(int64) {}

func (f *BotFilter) Decide(v Visit) Decision {
	inspect := f.cfg.InspectTime.Sample(f.inspect)
	threshold := f.cfg.FalsePositiveProb
	if v.Bot {
		threshold = f.cfg.DetectProb
	}
	traits := simulationDraw(f.run.Seed, uint64(v.Buyer)<<32|2)
	if f.cleared[v.Buyer] || traits.Float64() >= threshold {
		f.metrics.Inc(f.requests["pass"], 1)
		return Decision{Pass: true, Delay: inspect}
	}

	action := f.cfg.Action
	f.metrics.Inc(f.requests[action.Kind], 1)
	switch action.Kind {
	case "tarpit":
		return Decision{Pass: true, Delay: addDelay(inspect, time.Duration(action.DelayMS)*time.Millisecond)}
	case "challenge":
		solved := traits.Float64()
		if v.Bot && solved < f.run.BotSolveProb || !v.Bot && solved >= action.AbandonProb {
			f.cleared[v.Buyer] = true
			if !v.Bot {
				inspect = addDelay(inspect, action.SolveTime.Sample(traits))
			}
			return Decision{Pass: true, Delay: inspect}
		}
		if !v.Bot {
			f.metrics.Inc(f.abandoned, 1)
		}
	}
	if v.Bot {
		f.metrics.Inc(f.blockedBot, 1)
	} else {
		f.metrics.Inc(f.blockedHuman, 1)
	}
	result := blocked()
	result.Delay = inspect
	return result
}

func (f *BotFilter) Done(uint32, *Ticket, string) {}

func blocked() Decision {
	return Decision{Status: http.StatusForbidden, Body: map[string]string{"outcome": "blocked"}}
}

func requestIDs(box string, outcomes ...string) map[string]string {
	ids := make(map[string]string, len(outcomes))
	for _, outcome := range outcomes {
		ids[outcome] = svc.MetricID("requests_total", "box", box, "outcome", outcome)
	}
	return ids
}

func validProbability(p float64) bool { return p >= 0 && p <= 1 }

func addDelay(a, b time.Duration) time.Duration { return a + min(b, math.MaxInt64-a) }

func streamID(name string) uint64 {
	h := fnv.New64a()
	_, _ = h.Write([]byte(name))
	return h.Sum64()
}

func simulationDraw(seed, stream uint64) *rand.Rand {
	return rand.New(rand.NewPCG(seed, stream)) //nolint:gosec // reproducible simulation draws
}
