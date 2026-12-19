package gate

import (
	"container/heap"
	"container/list"
	"errors"
	"math/rand/v2"
	"net/http"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

type WaitingConfig struct {
	Mode             string  `json:"mode"`
	OutflowPerSecond uint32  `json:"outflow_per_s"`
	MaxActive        *uint32 `json:"max_active"`
	SessionMS        uint32  `json:"session_ms"`
	PollMS           uint32  `json:"poll_ms"`
	Datacenters      uint32  `json:"datacenters"`
	SyncMS           uint32  `json:"sync_ms"`
	VerifyAtCheckout bool    `json:"verify_at_checkout"`
}

type WaitingRoom struct {
	cfg     WaitingConfig
	m       *svc.Metrics
	metrics roomMetrics

	openNs   int64
	rng      *rand.Rand
	shuffled bool
	next     uint64
	admitted uint64
	active   uint32
	seats    map[uint32]*seat
	queue    list.List
	expiring expirations
}

type roomMetrics struct {
	queued, active, overshoot, admitted, expired, wait string
}

type seat struct {
	ticket Ticket
	queued *list.Element
	expiry int
}

type expirations []*seat

func (e expirations) Len() int           { return len(e) }
func (e expirations) Less(i, j int) bool { return e[i].ticket.ExpNs < e[j].ticket.ExpNs }
func (e expirations) Swap(i, j int) {
	e[i], e[j] = e[j], e[i]
	e[i].expiry, e[j].expiry = i, j
}
func (e *expirations) Push(x any) {
	entry := x.(*seat)
	entry.expiry = len(*e)
	*e = append(*e, entry)
}
func (e *expirations) Pop() any {
	last := len(*e) - 1
	entry := (*e)[last]
	(*e)[last] = nil
	*e = (*e)[:last]
	return entry
}

func NewWaitingRoom(cfg WaitingConfig, box string, metrics *svc.Metrics) (*WaitingRoom, error) {
	switch cfg.Mode {
	case "fifo", "random", "fair_timestamp", "shuffled_prequeue":
	default:
		return nil, errors.New("unknown waiting-room mode")
	}
	if cfg.Datacenters != 1 {
		return nil, errors.New("real waiting room requires one datacenter")
	}
	if cfg.OutflowPerSecond == 0 || cfg.PollMS == 0 || cfg.SessionMS == 0 ||
		(cfg.MaxActive != nil && *cfg.MaxActive == 0) {
		return nil, errors.New("waiting-room outflow, poll time, session time and any active limit must be positive")
	}
	label := []string{"box", box}
	room := &WaitingRoom{cfg: cfg, m: metrics, metrics: roomMetrics{
		queued: svc.MetricID("queue_depth", label...), active: svc.MetricID("active_sessions", label...),
		overshoot: svc.MetricID("overshoot", label...), admitted: svc.MetricID("admitted_total", label...),
		expired: svc.MetricID("sessions_expired_total", label...), wait: svc.MetricID("wait_ns", label...),
	}}
	room.Reset(RunConfig{})
	return room, nil
}

func (r *WaitingRoom) Reset(run RunConfig) {
	r.openNs = int64(run.OpenMS) * int64(time.Millisecond)
	r.rng = rand.New(rand.NewPCG(run.Seed, 0)) //nolint:gosec // simulation uses a reproducible draw
	r.shuffled = false
	r.next, r.admitted, r.active = 0, 0, 0
	r.seats = make(map[uint32]*seat)
	r.queue.Init()
	r.expiring = nil
	r.m.Inc(r.metrics.admitted, 0)
	r.m.Inc(r.metrics.expired, 0)
	r.m.SetGauge(r.metrics.overshoot, 0)
	r.updateGauges()
}

func (r *WaitingRoom) Advance(nowNs int64) {
	for r.expiring.Len() != 0 && r.expiring[0].ticket.ExpNs <= nowNs {
		entry := r.expiring[0]
		if entry.ticket.Admitted {
			r.m.Inc(r.metrics.expired, 1)
		}
		r.remove(entry)
	}
	if r.cfg.Mode == "shuffled_prequeue" && !r.shuffled && nowNs >= r.openNs {
		entries := make([]*seat, 0, r.queue.Len())
		for p := r.queue.Front(); p != nil; p = p.Next() {
			entries = append(entries, p.Value.(*seat))
		}
		r.rng.Shuffle(len(entries), func(i, j int) { entries[i], entries[j] = entries[j], entries[i] })
		r.queue.Init()
		for _, entry := range entries {
			entry.queued = r.queue.PushBack(entry)
		}
		r.shuffled = true
	}
	r.updateGauges()
}

func (r *WaitingRoom) Decide(visit Visit) Decision {
	buyer, ticket, nowNs := visit.Buyer, visit.Ticket, visit.NowNS
	entry := r.seats[buyer]
	if entry == nil {
		entry = &seat{ticket: Ticket{Buyer: buyer, Seq: r.next, FirstNs: nowNs}}
		r.next++
		r.seats[buyer] = entry
		entry.queued = r.queue.PushBack(entry)
		entry.ticket.ExpNs = r.waitDeadline(nowNs)
		heap.Push(&r.expiring, entry)
		r.updateGauges()
		return r.queued(entry)
	}

	matches := ticket != nil && entry.ticket.Seq == ticket.Seq
	if entry.ticket.Admitted {
		if matches {
			return Decision{Pass: true, Ticket: ticketCopy(entry)}
		}
		return Decision{Status: http.StatusForbidden, Body: map[string]string{"outcome": "blocked"}}
	}
	if matches && r.canAdmit(entry, nowNs) {
		r.queue.Remove(entry.queued)
		entry.queued = nil
		entry.ticket.Admitted = true
		entry.ticket.ExpNs = nowNs + int64(r.cfg.SessionMS)*int64(time.Millisecond)
		heap.Fix(&r.expiring, entry.expiry)
		r.admitted++
		r.active++
		r.m.Inc(r.metrics.admitted, 1)
		r.m.Observe(r.metrics.wait, nowNs-entry.ticket.FirstNs)
		r.updateGauges()
		return Decision{Pass: true, Ticket: ticketCopy(entry)}
	}

	entry.ticket.ExpNs = r.waitDeadline(nowNs)
	heap.Fix(&r.expiring, entry.expiry)
	return r.queued(entry)
}

func (r *WaitingRoom) canAdmit(entry *seat, nowNs int64) bool {
	if nowNs < r.openNs || (r.cfg.MaxActive != nil && r.active >= *r.cfg.MaxActive) {
		return false
	}
	elapsed := uint64(nowNs - r.openNs) //nolint:gosec // the opening check above guarantees a nonnegative elapsed time
	rate := uint64(r.cfg.OutflowPerSecond)
	sec := uint64(time.Second)
	budget := (elapsed/sec)*rate + (elapsed%sec)*rate/sec
	if r.admitted >= budget {
		return false
	}
	switch r.cfg.Mode {
	case "random":
		return true
	case "fair_timestamp":
		return entry.ticket.Seq < budget
	default:
		return entry.queued == r.queue.Front()
	}
}

func (r *WaitingRoom) Done(buyer uint32, ticket *Ticket, outcome string) {
	switch outcome {
	case "ok", "sold_out", "limit_exceeded", "payment_failed":
		if entry := r.seats[buyer]; entry != nil && entry.ticket.Admitted && ticket != nil && entry.ticket.Seq == ticket.Seq {
			r.remove(entry)
			r.updateGauges()
		}
	}
}

func (r *WaitingRoom) remove(entry *seat) {
	delete(r.seats, entry.ticket.Buyer)
	heap.Remove(&r.expiring, entry.expiry)
	if entry.ticket.Admitted {
		r.active--
	} else {
		r.queue.Remove(entry.queued)
	}
}

func (r *WaitingRoom) updateGauges() {
	r.m.SetGauge(r.metrics.queued, float64(r.queue.Len()))
	r.m.SetGauge(r.metrics.active, float64(r.active))
}

func (r *WaitingRoom) waitDeadline(nowNs int64) int64 {
	return nowNs + 2*int64(r.cfg.PollMS)*int64(time.Millisecond)
}

func (r *WaitingRoom) queued(entry *seat) Decision {
	return Decision{
		Status: http.StatusAccepted, Ticket: ticketCopy(entry),
		Body: struct {
			Outcome     string `json:"outcome"`
			PollAfterMS uint32 `json:"poll_after_ms"`
		}{"queued", r.cfg.PollMS},
	}
}

func ticketCopy(entry *seat) *Ticket {
	ticket := entry.ticket
	return &ticket
}
