package server

import (
	"context"
	"encoding/json"
	"slices"
	"strconv"
	"sync"

	"github.com/chinmay29hub/failcraft/cli/internal/run"
)

const keptRuns = 10 // finished runs whose updates stay in memory, besides the active one

// runLog is the update history of one run.
type runLog struct {
	id      string
	batches [][]json.RawMessage
	final   []json.RawMessage // the batch with done or error, held until the run function returns
	ended   bool
	wake    chan struct{} // closed and replaced whenever a batch is added
	cancel  context.CancelFunc
}

// hub runs one run at a time and keeps the update histories of the recent ones.
type hub struct {
	mu     sync.Mutex
	logs   []*runLog // oldest first; only the newest can be active
	active bool
	next   int
}

// start runs fn in the background unless a run is active.
func (h *hub) start(fn func(context.Context, run.Publisher) error) (id string, ok bool) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if h.active {
		return "", false
	}
	h.next++
	ctx, cancel := context.WithCancel(context.Background())
	l := &runLog{id: "r" + strconv.Itoa(h.next), wake: make(chan struct{}), cancel: cancel}
	h.active = true
	h.logs = append(h.logs, l)
	if len(h.logs) > keptRuns+1 {
		h.logs = slices.Delete(h.logs, 0, 1)
	}
	go h.run(ctx, l, fn)
	return l.id, true
}

func (h *hub) run(ctx context.Context, l *runLog, fn func(context.Context, run.Publisher) error) {
	defer l.cancel()
	err := fn(ctx, func(batch []json.RawMessage) { h.publish(l, batch) })
	h.mu.Lock()
	defer h.mu.Unlock()
	final := l.final
	if final == nil { // the run failed before it could publish, or never said how it ended
		msg := "the run ended without a result"
		if err != nil {
			msg = err.Error()
		}
		final = []json.RawMessage{run.Error(msg)}
	}
	h.add(l, final)
	l.ended = true
	h.active = false
}

// publish adds a batch. The batch with done or error waits until the run function has returned (run file
// saved, stack lock released), so a client that sees it can start the next run at once.
func (h *hub) publish(l *runLog, batch []json.RawMessage) {
	h.mu.Lock()
	defer h.mu.Unlock()
	switch {
	case l.final != nil: // nothing follows done or error
	case terminal(batch):
		l.final = batch
	default:
		h.add(l, batch)
	}
}

func (h *hub) add(l *runLog, batch []json.RawMessage) {
	l.batches = append(l.batches, batch)
	close(l.wake)
	l.wake = make(chan struct{})
}

func terminal(batch []json.RawMessage) bool {
	for _, u := range batch {
		var m struct {
			Type string `json:"type"`
		}
		if json.Unmarshal(u, &m) == nil && (m.Type == "done" || m.Type == "error") {
			return true
		}
	}
	return false
}

func (h *hub) get(id string) *runLog {
	h.mu.Lock()
	defer h.mu.Unlock()
	for _, l := range h.logs {
		if l.id == id {
			return l
		}
	}
	return nil
}

// since returns the batches from index i on, whether the run has ended, and a channel closed by the next batch.
func (h *hub) since(l *runLog, i int) ([][]json.RawMessage, bool, <-chan struct{}) {
	h.mu.Lock()
	defer h.mu.Unlock()
	return l.batches[i:], l.ended, l.wake
}
