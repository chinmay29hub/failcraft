package main

import (
	"encoding/json"
	"reflect"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
)

func TestOnlyK8sNeedsEveryReasonToBeTheK8sTarget(t *testing.T) {
	k8s := "box dep: kind deployment runs only on the Kubernetes target (--target k8s)"
	if !onlyK8s([]string{k8s, k8s}) {
		t.Error("all-k8s reasons were not recognised")
	}
	if onlyK8s([]string{k8s, "box x: kind foo has no real-mode implementation yet (simulation only)"}) {
		t.Error("a mixed list was reported as k8s-only")
	}
}

func TestFailedChecksListsOnlyFailures(t *testing.T) {
	s := engine.RunSummary{SimSummary: json.RawMessage(`{"checks":[{"id":"oversold","status":"fail"},{"id":"fairness","status":"warn"},{"id":"duplicate_orders","status":"pass"},{"id":"per_user_limit","status":"fail"}]}`)}
	if got, err := failedChecks(s); err != nil || !reflect.DeepEqual(got, []string{"oversold", "per_user_limit"}) {
		t.Fatalf("failedChecks = %v, %v", got, err)
	}
	// --fail-on-check must not pass a run whose checks it cannot read.
	if got, err := failedChecks(engine.RunSummary{SimSummary: json.RawMessage(`not json`)}); err == nil {
		t.Fatalf("unreadable summary = %v, want an error", got)
	}
}
