package kind

import (
	"net"
	"reflect"
	"strconv"
	"testing"

	"sigs.k8s.io/yaml"
)

func parseConfig(t *testing.T, s Spec) map[string]any {
	t.Helper()
	b, err := Config(s)
	if err != nil {
		t.Fatal(err)
	}
	var m map[string]any
	if err := yaml.Unmarshal(b, &m); err != nil {
		t.Fatalf("%v\n%s", err, b)
	}
	return m
}

var entryMapping = []any{map[string]any{
	"containerPort": float64(30080), "hostPort": float64(41234), "listenAddress": "127.0.0.1", "protocol": "TCP",
}}

func nodesOf(t *testing.T, m map[string]any) []map[string]any {
	t.Helper()
	raw, _ := m["nodes"].([]any)
	out := make([]map[string]any, len(raw))
	for i, n := range raw {
		out[i], _ = n.(map[string]any)
	}
	return out
}

func TestConfigLean(t *testing.T) {
	m := parseConfig(t, Spec{Cluster: "failcraft-flashsale", Profile: "lean", EntryHostPort: 41234})
	if m["apiVersion"] != "kind.x-k8s.io/v1alpha4" || m["kind"] != "Cluster" {
		t.Fatalf("header %v %v", m["apiVersion"], m["kind"])
	}
	if net, _ := m["networking"].(map[string]any); net["apiServerAddress"] != "127.0.0.1" {
		t.Fatalf("networking %v", m["networking"])
	}
	nodes := nodesOf(t, m)
	if len(nodes) != 1 || nodes[0]["role"] != "control-plane" {
		t.Fatalf("nodes %v", nodes)
	}
	if !reflect.DeepEqual(nodes[0]["extraPortMappings"], entryMapping) {
		t.Fatalf("extraPortMappings %v", nodes[0]["extraPortMappings"])
	}
}

func TestConfigFull(t *testing.T) {
	nodes := nodesOf(t, parseConfig(t, Spec{Cluster: "failcraft-flashsale", Profile: "full", EntryHostPort: 41234}))
	var roles []any
	for _, n := range nodes {
		roles = append(roles, n["role"])
	}
	if !reflect.DeepEqual(roles, []any{"control-plane", "worker", "worker"}) {
		t.Fatalf("roles %v", roles)
	}
	if !reflect.DeepEqual(nodes[0]["extraPortMappings"], entryMapping) {
		t.Fatalf("node 0 mappings %v", nodes[0]["extraPortMappings"])
	}
	for i, n := range nodes[1:] {
		if _, ok := n["extraPortMappings"]; ok {
			t.Fatalf("worker %d has port mappings: %v", i+1, n)
		}
	}
}

func TestConfigRejectsBadSpec(t *testing.T) {
	for _, s := range []Spec{
		{Cluster: "failcraft-x", Profile: "huge", EntryHostPort: 41234},
		{Cluster: "failcraft-x", Profile: "lean", EntryHostPort: 0},
		{Cluster: "failcraft-x", Profile: "lean", EntryHostPort: 70000},
	} {
		if _, err := Config(s); err == nil {
			t.Errorf("Config(%+v) = nil error", s)
		}
	}
}

func TestFreePortIsLoopback(t *testing.T) {
	p, err := FreePort()
	if err != nil {
		t.Fatal(err)
	}
	if p <= 1024 || p >= 65536 {
		t.Fatalf("port %d", p)
	}
	l, err := (&net.ListenConfig{}).Listen(t.Context(), "tcp", "127.0.0.1:"+strconv.Itoa(p))
	if err != nil {
		t.Fatal(err)
	}
	_ = l.Close()
}
