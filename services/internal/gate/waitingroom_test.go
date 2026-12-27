package gate

import (
	"slices"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

func TestWaitingModesUseCumulativeBudget(t *testing.T) {
	for _, tc := range []struct {
		mode string
		pass bool
	}{{"fifo", false}, {"fair_timestamp", false}, {"random", true}} {
		t.Run(tc.mode, func(t *testing.T) {
			room := newTestRoom(t, tc.mode, 1)
			first, second := room.Decide(Visit{Buyer: 1}), room.Decide(Visit{Buyer: 2})
			at := int64(100 * time.Millisecond)
			if room.Decide(Visit{Buyer: 2, Ticket: second.Ticket, NowNS: at - 1}).Pass {
				t.Fatal("admission before the first slot")
			}
			if got := room.Decide(Visit{Buyer: 2, Ticket: second.Ticket, NowNS: at}); got.Pass != tc.pass {
				t.Fatalf("second buyer pass = %v, want %v", got.Pass, tc.pass)
			}
			if got := room.Decide(Visit{Buyer: 1, Ticket: first.Ticket, NowNS: at}); got.Pass == tc.pass {
				t.Fatalf("first buyer pass = %v, want %v", got.Pass, !tc.pass)
			}
		})
	}
}

func TestWaitingRoomSessionExpiryAndTerminalRelease(t *testing.T) {
	room := newTestRoom(t, "fifo", 1)
	first, second, third := room.Decide(Visit{Buyer: 1}), room.Decide(Visit{Buyer: 2}), room.Decide(Visit{Buyer: 3})
	at := int64(400 * time.Millisecond)
	first = room.Decide(Visit{Buyer: 1, Ticket: first.Ticket, NowNS: at})
	if !first.Pass || room.Decide(Visit{Buyer: 2, Ticket: second.Ticket, NowNS: at}).Pass {
		t.Fatal("room ignored max_active")
	}
	if room.Decide(Visit{Buyer: 1, NowNS: at}).Pass {
		t.Fatal("session replayed without a ticket")
	}
	room.Done(1, first.Ticket, "error")
	if room.Decide(Visit{Buyer: 2, Ticket: second.Ticket, NowNS: at}).Pass {
		t.Fatal("retryable error prematurely freed the slot")
	}
	at += int64(100 * time.Millisecond)
	room.Advance(at)
	second = room.Decide(Visit{Buyer: 2, Ticket: second.Ticket, NowNS: at})
	if !second.Pass {
		t.Fatal("expired session did not free the slot")
	}
	room.Done(2, second.Ticket, "sold_out")
	if !room.Decide(Visit{Buyer: 3, Ticket: third.Ticket, NowNS: at}).Pass {
		t.Fatal("terminal checkout did not free the slot")
	}
	if got := room.m.Drain().Counters[room.metrics.expired]; got != 1 {
		t.Fatalf("expired sessions = %d, want 1", got)
	}
}

func TestWaitingRoomPrequeueUsesSeedAndLeavesLaterArrivalsLast(t *testing.T) {
	order := func(seed uint64) []uint32 {
		room := newTestRoom(t, "shuffled_prequeue", 1)
		room.Reset(RunConfig{Seed: seed, OpenMS: 1000})
		for buyer := range uint32(8) {
			room.Decide(Visit{Buyer: buyer})
		}
		room.Advance(int64(time.Second))
		room.Decide(Visit{Buyer: 8, NowNS: int64(time.Second)})
		buyers := make([]uint32, 0, 9)
		for p := room.queue.Front(); p != nil; p = p.Next() {
			buyers = append(buyers, p.Value.(*seat).ticket.Buyer)
		}
		return buyers
	}
	first := order(7)
	if !slices.Equal(first, order(7)) || slices.Equal(first, order(9)) || first[8] != 8 {
		t.Fatalf("unexpected prequeue order: %v", first)
	}
}

func newTestRoom(t *testing.T, mode string, maxActive uint32) *WaitingRoom {
	t.Helper()
	room, err := NewWaitingRoom(WaitingConfig{
		Mode: mode, OutflowPerSecond: 10, MaxActive: &maxActive, SessionMS: 100, PollMS: 1000, Datacenters: 1,
	}, "room", svc.NewMetrics())
	if err != nil {
		t.Fatal(err)
	}
	return room
}
