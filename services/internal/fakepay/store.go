package fakepay

import (
	"fmt"
	"math/rand/v2"
	"strconv"
	"strings"
)

// payReq is the idempotency fingerprint: the same key must always carry the same request.
type payReq struct {
	Order         uint64 `json:"order"`
	Buyer         uint32 `json:"buyer"`
	Amount        uint64 `json:"amount"`
	CaptureMethod string `json:"capture_method,omitempty"` // "" (automatic) or "manual"
}

// entry is one idempotency key: created in flight, completed once with the stored response.
type entry struct {
	id      int
	key     string
	req     payReq
	created int64
	done    bool
	code    int
	body    []byte
	status  string     // captured | declined | failed | pending | authorized | voided | refunded
	rng     *rand.Rand // the payment's PCG stream; later draws (D8) continue it
}

func (e *entry) payID() string { return fmt.Sprintf("pay_%d", e.id) }

// payment is the payment object of GET, capture, refund and webhook bodies.
type payment struct {
	ID     string `json:"id"`
	Order  uint64 `json:"order"`
	Buyer  uint32 `json:"buyer"`
	Amount uint64 `json:"amount"`
	Status string `json:"status"`
}

func (e *entry) payment() payment {
	return payment{e.payID(), e.req.Order, e.req.Buyer, e.req.Amount, e.status}
}

// opReply is a stored capture or refund reply, keyed by its Idempotency-Key.
type opReply struct {
	fingerprint string // "<op> <payment id>"
	code        int
	body        []byte
}

// event is one webhook event; copies is 1 or 2 (duplicated), delivered is true once any copy got a 2xx.
type event struct {
	id        string
	typ       string
	payID     string
	body      []byte
	copies    int
	delivered bool
}

// store keeps the entries by key and in creation order. The Server's mutex guards it.
type store struct {
	byKey  map[string]*entry
	list   []*entry
	ops    map[string]*opReply
	events []*event
}

func newStore() *store { return &store{byKey: map[string]*entry{}, ops: map[string]*opReply{}} }

func (s *store) add(key string, req payReq, now int64) *entry {
	e := &entry{id: len(s.list) + 1, key: key, req: req, created: now}
	s.byKey[key] = e
	s.list = append(s.list, e)
	return e
}

// byID returns the completed payment "pay_<n>", or nil.
func (s *store) byID(id string) *entry {
	n, err := strconv.Atoi(strings.TrimPrefix(id, "pay_"))
	if !strings.HasPrefix(id, "pay_") || err != nil || n < 1 || n > len(s.list) || !s.list[n-1].done || s.list[n-1].payID() != id {
		return nil
	}
	return s.list[n-1]
}

func (s *store) inflight() (n int) {
	for _, e := range s.list {
		if !e.done {
			n++
		}
	}
	return n
}
