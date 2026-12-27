package gate

import (
	"crypto/hmac"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"strings"
)

const cookieName = "fc_gate"

// AdmissionHeader carries signed, run-scoped admission from a gate to checkout.
const AdmissionHeader = "Failcraft-Admission"

type Ticket struct {
	Box      string
	Buyer    uint32
	Seq      uint64
	FirstNs  int64
	Admitted bool
	ExpNs    int64
	Run      string
}

func Sign(key []byte, ticket Ticket) string {
	payload, _ := json.Marshal(ticket) // Ticket consists only of primitive values.
	encoding := base64.RawURLEncoding
	return encoding.EncodeToString(payload) + "." + encoding.EncodeToString(ticketMAC(key, payload))
}

func Verify(key []byte, value string, box string, buyer uint32, nowNs int64) (Ticket, error) {
	encoded, signature, ok := strings.Cut(value, ".")
	if !ok || len(value) > 1024 {
		return Ticket{}, errors.New("invalid gate ticket")
	}
	encoding := base64.RawURLEncoding.Strict()
	mac, err := encoding.DecodeString(signature)
	if err != nil {
		return Ticket{}, errors.New("invalid gate ticket")
	}
	payload, err := encoding.DecodeString(encoded)
	if err != nil || !hmac.Equal(mac, ticketMAC(key, payload)) {
		return Ticket{}, errors.New("invalid gate ticket")
	}
	var ticket Ticket
	if err := json.Unmarshal(payload, &ticket); err != nil {
		return Ticket{}, errors.New("invalid gate ticket")
	}
	if ticket.Box != box || ticket.Buyer != buyer || ticket.ExpNs <= nowNs {
		return Ticket{}, errors.New("expired or mismatched gate ticket")
	}
	return ticket, nil
}

func ticketMAC(key, payload []byte) []byte {
	mac := hmac.New(sha256.New, key)
	_, _ = mac.Write(payload)
	return mac.Sum(nil)
}
