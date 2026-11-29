package fakepay

import "fmt"

// payReq is the idempotency fingerprint: the same key must always carry the same request.
type payReq struct {
	Order  uint64 `json:"order"`
	Buyer  uint32 `json:"buyer"`
	Amount uint64 `json:"amount"`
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
	status  string // captured | declined | failed
}

func (e *entry) payID() string { return fmt.Sprintf("pay_%d", e.id) }

// store keeps the entries by key and in creation order. The Server's mutex guards it.
type store struct {
	byKey map[string]*entry
	list  []*entry
}

func newStore() *store { return &store{byKey: map[string]*entry{}} }

func (s *store) add(key string, req payReq, now int64) *entry {
	e := &entry{id: len(s.list) + 1, key: key, req: req, created: now}
	s.byKey[key] = e
	s.list = append(s.list, e)
	return e
}

func (s *store) inflight() (n int) {
	for _, e := range s.list {
		if !e.done {
			n++
		}
	}
	return n
}
