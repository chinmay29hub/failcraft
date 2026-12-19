package checkout

import (
	"encoding/hex"
	"errors"
	"net/http"
	"sync/atomic"
	"time"

	"github.com/chinmay29hub/failcraft/services/internal/gate"
)

type admission struct {
	boxes []string
	key   []byte
	epoch atomic.Pointer[string]
}

func newAdmission(cfg Config) (*admission, error) {
	if len(cfg.Admission) == 0 {
		return nil, nil
	}
	key, err := hex.DecodeString(cfg.GateKey)
	if err != nil || len(key) != 32 {
		return nil, errors.New("checkout admission requires FAILCRAFT_GATE_KEY with 32 hex-encoded bytes")
	}
	return &admission{boxes: cfg.Admission, key: key}, nil
}

func (a *admission) permits(r *http.Request, buyer uint32) bool {
	if a == nil {
		return true
	}
	epoch := a.epoch.Load()
	if epoch == nil || *epoch == "" {
		return false
	}
	proofs := r.Header.Values(gate.AdmissionHeader)
	now := time.Now().UnixNano()
	for _, box := range a.boxes {
		if !a.permitsBox(proofs, box, buyer, *epoch, now) {
			return false
		}
	}
	return true
}

func (a *admission) permitsBox(proofs []string, box string, buyer uint32, epoch string, now int64) bool {
	for _, proof := range proofs {
		ticket, err := gate.Verify(a.key, proof, box, buyer, now)
		if err == nil && ticket.Admitted && ticket.Run == epoch {
			return true
		}
	}
	return false
}
