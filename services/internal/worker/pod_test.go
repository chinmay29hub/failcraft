package worker

import "testing"

func TestPodReplicaDiffersPerPod(t *testing.T) {
	first, again := podReplica("worker-abc"), podReplica("worker-abc")
	if first == podReplica("worker-abd") || first != again {
		t.Fatal("pod replica must be stable and distinct per pod name")
	}
}
