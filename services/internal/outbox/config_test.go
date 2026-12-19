package outbox

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestRelayRejectsCDC(t *testing.T) {
	_, err := New(t.Context(), Config{Relay: json.RawMessage(`{"mode":{"kind":"cdc"}}`)}, nil)
	if err == nil || !strings.Contains(err.Error(), "outbox_relay mode cdc runs for real in P9 (Debezium)") {
		t.Fatalf("New CDC relay returned %v", err)
	}
}
