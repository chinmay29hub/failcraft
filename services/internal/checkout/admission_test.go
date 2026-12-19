package checkout

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/gate"
)

func TestAdmissionRequiresCurrentProofFromEveryGate(t *testing.T) {
	a, err := newAdmission(Config{Admission: []string{"room", "lottery"}, GateKey: strings.Repeat("ab", 32)})
	if err != nil {
		t.Fatal(err)
	}
	epoch := "second-run"
	a.epoch.Store(&epoch)
	now := time.Now()
	expires := now.Add(time.Minute).UnixNano()
	sign := func(box, run string, buyer uint32, admitted bool, expiry int64) string {
		return gate.Sign(a.key, gate.Ticket{Box: box, Run: run, Buyer: buyer, Admitted: admitted, ExpNs: expiry})
	}
	room := sign("room", epoch, 7, true, expires)
	for _, tc := range []struct {
		name, other string
		want        bool
	}{
		{"current", sign("lottery", epoch, 7, true, expires), true},
		{"wrong buyer", sign("lottery", epoch, 8, true, expires), false},
		{"wrong gate", sign("room", epoch, 7, true, expires), false},
		{"old run", sign("lottery", "first-run", 7, true, expires), false},
		{"expired", sign("lottery", epoch, 7, true, now.Add(-time.Minute).UnixNano()), false},
		{"queued", sign("lottery", epoch, 7, false, expires), false},
		{"missing", "", false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			r := httptest.NewRequestWithContext(t.Context(), http.MethodPost, "/checkout", nil)
			r.Header.Add(gate.AdmissionHeader, room)
			if tc.other != "" {
				r.Header.Add(gate.AdmissionHeader, tc.other)
			}
			if got := a.permits(r, 7); got != tc.want {
				t.Errorf("permits = %t, want %t", got, tc.want)
			}
		})
	}
}
