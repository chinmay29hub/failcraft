package worker

import (
	"encoding/json"
	"strings"
	"testing"
)

func TestConfigRejectsUnknownFields(t *testing.T) {
	_, err := parsePolicy(Config{Worker: json.RawMessage(`{"bogus":true}`)})
	if err == nil || !strings.Contains(err.Error(), "unknown field \"bogus\"") {
		t.Fatalf("parse worker policy = %v", err)
	}
}
