package gate

import (
	"errors"
	"math"
	"net/http"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/dist"
	"github.com/chinmay29hub/failcraft/services/internal/svc"
)

type LotteryConfig struct {
	EntryWindowMS    uint32    `json:"entry_window_ms"`
	Tokens           uint32    `json:"tokens"`
	Dedupe           bool      `json:"dedupe"`
	TokenTTLMS       uint32    `json:"token_ttl_ms"`
	Notify           dist.Dist `json:"notify"`
	VerifyAtCheckout bool      `json:"verify_at_checkout"`
}

type Lottery struct {
	cfg                                            LotteryConfig
	box                                            string
	metrics                                        *svc.Metrics
	requests                                       map[string]string
	entryCount, loserCount, issuedBot, issuedHuman string

	seed    uint64
	drawAt  int64
	expires int64
	drawn   bool
	entries []*lotteryEntry
	buyers  map[uint32]*lotteryEntry
	winners map[uint32]int64
}

type lotteryEntry struct {
	ticket Ticket
	bot    bool
}

func NewLottery(cfg LotteryConfig, box string, metrics *svc.Metrics) (*Lottery, error) {
	if cfg.EntryWindowMS == 0 || cfg.Tokens == 0 || cfg.TokenTTLMS == 0 || cfg.Notify.Kind == "" {
		return nil, errors.New("lottery requires entry_window_ms, tokens, token_ttl_ms and notify")
	}
	l := &Lottery{
		cfg: cfg, box: box, metrics: metrics,
		requests:    requestIDs(box, "entered", "pass", "not_selected", "token_expired"),
		entryCount:  svc.MetricID("entries_total", "box", box),
		loserCount:  svc.MetricID("losers_total", "box", box),
		issuedBot:   svc.MetricID("tokens_issued_total", "box", box, "who", "bot"),
		issuedHuman: svc.MetricID("tokens_issued_total", "box", box, "who", "human"),
	}
	l.Reset(RunConfig{})
	return l, nil
}

func (l *Lottery) Reset(run RunConfig) {
	l.seed = run.Seed
	l.drawAt = int64(l.cfg.EntryWindowMS) * int64(time.Millisecond)
	l.expires = l.drawAt + int64(l.cfg.TokenTTLMS)*int64(time.Millisecond)
	l.drawn = false
	l.entries = nil
	l.buyers = make(map[uint32]*lotteryEntry)
	l.winners = make(map[uint32]int64)
	for _, key := range l.requests {
		l.metrics.Inc(key, 0)
	}
	for _, key := range []string{l.entryCount, l.loserCount, l.issuedBot, l.issuedHuman} {
		l.metrics.Inc(key, 0)
	}
}

func (l *Lottery) Advance(nowNs int64) {
	if l.drawn || nowNs < l.drawAt {
		return
	}
	l.drawn = true
	positions := min(uint64(l.cfg.Tokens), uint64(len(l.entries)))
	draw := simulationDraw(l.seed, streamID("box/"+l.box+"/lottery"))
	for i := range int(positions) { //nolint:gosec // positions is bounded by the slice length
		j := i + draw.IntN(len(l.entries)-i)
		l.entries[i], l.entries[j] = l.entries[j], l.entries[i]
		entry := l.entries[i]
		buyer := entry.ticket.Buyer
		if _, won := l.winners[buyer]; won {
			continue
		}
		delay := l.cfg.Notify.Sample(simulationDraw(l.seed, uint64(buyer)<<32|3))
		l.winners[buyer] = l.drawAt + min(int64(delay), math.MaxInt64-l.drawAt)
		if entry.bot {
			l.metrics.Inc(l.issuedBot, 1)
		} else {
			l.metrics.Inc(l.issuedHuman, 1)
		}
	}
	l.metrics.Inc(l.loserCount, uint64(len(l.entries))-positions)
	l.entries = nil
}

func (l *Lottery) Decide(v Visit) Decision {
	entry := l.buyers[v.Buyer]
	if !l.drawn {
		first := entry == nil
		if first {
			entry = &lotteryEntry{ticket: Ticket{
				Buyer: v.Buyer, Seq: uint64(len(l.buyers)), FirstNs: v.NowNS, ExpNs: l.expires,
			}, bot: v.Bot}
			l.buyers[v.Buyer] = entry
		}
		if first || !l.cfg.Dedupe {
			l.entries = append(l.entries, entry)
			l.metrics.Inc(l.entryCount, 1)
		}
		l.metrics.Inc(l.requests["entered"], 1)
		return lotteryPending(entry.ticket, l.drawAt)
	}
	notifyAt, won := l.winners[v.Buyer]
	if !won {
		l.metrics.Inc(l.requests["not_selected"], 1)
		return Decision{Status: http.StatusOK, Body: map[string]string{"outcome": "not_selected"}}
	}
	if v.NowNS >= l.expires {
		l.metrics.Inc(l.requests["token_expired"], 1)
		return blocked()
	}
	if v.Ticket == nil || v.Ticket.Buyer != v.Buyer || v.Ticket.Seq != entry.ticket.Seq {
		return blocked()
	}
	if v.NowNS < notifyAt {
		return lotteryPending(entry.ticket, notifyAt)
	}
	ticket := entry.ticket
	ticket.Admitted = true
	l.metrics.Inc(l.requests["pass"], 1)
	return Decision{Pass: true, Ticket: &ticket}
}

func (l *Lottery) Done(uint32, *Ticket, string) {}

func lotteryPending(ticket Ticket, at int64) Decision {
	return Decision{Status: http.StatusAccepted, Ticket: &ticket, Body: struct {
		Outcome   string `json:"outcome"`
		RetryAtMS int64  `json:"retry_at_ms"`
	}{"entered", 1 + (at-1)/int64(time.Millisecond)}}
}
