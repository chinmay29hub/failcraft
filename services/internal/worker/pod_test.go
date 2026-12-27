package worker

import "testing"

func TestPodReplicaDiffersPerPod(t *testing.T) {
	if podReplica("worker-abc") == podReplica("worker-abd") || podReplica("worker-abc") != podReplica("worker-abc") {
		t.Fatal("pod replica must be stable and distinct per pod name")
	}
}
