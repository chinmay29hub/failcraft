package flashsale

import (
	"encoding/json"
	"fmt"
	"strconv"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func init() { register(KindTech{"order_saga", ""}, (*renderer).orderSaga) }

const (
	sagaRole      = "saga"
	temporalPort  = 7233
	sagaNamespace = "failcraft" // services/internal/saga.Namespace
)

// SagaSlots is the order_saga box's `slots` (Temporal's MaxConcurrentActivityExecutionSize); 0 when absent (unlimited).
func SagaSlots(b Box) uint32 {
	var raw struct {
		Slots uint32 `json:"slots"`
	}
	_ = json.Unmarshal(b.Raw, &raw) // the engine validates field types
	return raw.Slots
}

// temporalName is the dev server's service: the saga box's id plus "-temporal".
func temporalName(saga string) string { return saga + "-temporal" }

// checkoutPayment is the payment box a checkout pays: its own payment_provider link, or its saga's.
func (r *renderer) checkoutPayment(checkout string) (pay, saga Box, ok bool) {
	if pay, ok = r.link(checkout, paymentRole); ok {
		return pay, Box{}, true
	}
	if saga, ok = r.link(checkout, sagaRole); ok {
		pay, ok = r.link(saga.ID, paymentRole)
	}
	return pay, saga, ok
}

// orderSaga renders the Temporal dev server and the saga worker that runs the workflow's activities.
// Checkouts start workflows against the server and wait; the worker calls the payment provider (through the
// fault proxy) and calls the checkout back to confirm or cancel the order.
func (r *renderer) orderSaga(b Box) ([]stack.Service, error) {
	var raw struct {
		Retry json.RawMessage `json:"retry"`
	}
	if err := json.Unmarshal(b.Raw, &raw); err != nil || len(raw.Retry) == 0 {
		return nil, fmt.Errorf("box %s: order_saga needs retry", b.ID)
	}
	pay, ok := r.link(b.ID, paymentRole)
	if !ok {
		return nil, fmt.Errorf("box %s: order_saga needs a payment_provider link", b.ID)
	}
	var pc struct {
		TimeoutMS uint32 `json:"timeout_ms"`
		Capture   struct {
			Kind string `json:"kind"`
		} `json:"capture"`
	}
	if err := json.Unmarshal(pay.Raw, &pc); err != nil || pc.TimeoutMS == 0 {
		return nil, fmt.Errorf("box %s: payment needs timeout_ms > 0", pay.ID)
	}
	// Without `slots`, one activity slot per checkout thread: a checkout waits for its workflow, so no more can be
	// in flight and the SDK limit never binds. With `slots` the design's cap rules, and the worker reports its gauges.
	slots := 0
	for _, l := range r.d.Links {
		if l.To != b.ID || l.Role != sagaRole {
			continue
		}
		var c struct {
			Replicas          int `json:"replicas"`
			ThreadsPerReplica int `json:"threads_per_replica"`
		}
		_ = json.Unmarshal(r.boxes[l.From].Raw, &c) // the engine validates field types
		slots += max(c.Replicas, 1) * c.ThreadsPerReplica
	}
	limited := SagaSlots(b) > 0
	if limited {
		slots = int(SagaSlots(b))
	}
	cfg, err := json.Marshal(map[string]any{
		"box_id":   b.ID,
		"limited":  limited,
		"temporal": map[string]string{"address": temporalName(b.ID) + ":" + strconv.Itoa(temporalPort), "namespace": sagaNamespace},
		"slots":    max(slots, 1),
		"retry":    raw.Retry,
		"payment": map[string]any{
			"url": "http://" + r.proxyAddr(paymentRole, pay.ID), "timeout_ms": pc.TimeoutMS, "capture": pc.Capture.Kind,
		},
	})
	if err != nil {
		return nil, err
	}

	// The dev server keeps its state in memory: a stack's runs share it, and workflow IDs are scoped by run.
	tref, tdev, err := r.image("temporal")
	if err != nil {
		return nil, err
	}
	temporal := stack.Service{
		Name: temporalName(b.ID), Box: b.ID, Kind: "temporal", Image: tref, DevImage: tdev,
		Command: []string{"server", "start-dev", "--ip", "0.0.0.0", "--port", strconv.Itoa(temporalPort), "--headless", "--namespace", sagaNamespace},
		Ports:   []int{temporalPort},
		Health: &stack.Health{Test: []string{"CMD", "temporal", "operator", "cluster", "health", "--address", "127.0.0.1:" + strconv.Itoa(temporalPort)},
			IntervalS: 2, TimeoutS: 5, Retries: 60},
		MemEstimateMiB: 300, // the catalogue's estimate (0.2 to 0.3 GB); not measured
		Hardened:       true,
	}

	s, err := r.base(b, b.ID, b.Kind, "failcraft-services")
	if err != nil {
		return nil, err
	}
	s.Command = []string{"/saga"}
	s.Env = map[string]string{"FAILCRAFT_CONFIG": string(cfg)}
	s.Ports = []int{8080}
	s.Health = &stack.Health{Test: []string{"CMD", "/saga", "health"}, IntervalS: 1, TimeoutS: 3, Retries: 60}
	s.DependsOn = map[string]string{temporal.Name: healthy, pay.ID: healthy, toxiproxyName: started}
	s.MemEstimateMiB = 48
	s.Hardened = true
	return []stack.Service{temporal, s}, nil
}
