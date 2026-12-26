package flashsale

import (
	"encoding/json"
	"fmt"
	"strings"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// PostgresReplicas is the postgres box's asynchronous read replica count (the same replication field as Valkey's).
func PostgresReplicas(b Box) int {
	if b.Kind != "postgres" {
		return 0
	}
	var raw struct {
		Replication struct {
			Kind     string `json:"kind"`
			Replicas int    `json:"replicas"`
		} `json:"replication"`
	}
	if err := json.Unmarshal(b.Raw, &raw); err == nil && (raw.Replication.Kind == "async" || raw.Replication.Kind == "sync") {
		return raw.Replication.Replicas // "sync" is Patroni's synchronous_mode; the schema has no such kind yet
	}
	return 0
}

// cnpg renders the postgres box as a CloudNativePG Cluster of 1+replicas instances.
func (r *renderer) cnpg(b Box, replicas, maxConn int, cpu float64) ([]stack.Service, error) {
	pw := r.o.Secrets.PGSuper
	if pw == "" || strings.Trim(pw, "0123456789abcdef") != "" { // spliced into SQL below
		return nil, fmt.Errorf("box %s: the superuser password must be hex", b.ID)
	}
	s, err := r.base(b, b.ID, "postgres", "cnpg-postgres")
	if err != nil {
		return nil, err
	}
	s.CPUs = cpu
	s.Ports = []int{5432}
	s.MemEstimateMiB = 144
	s.CNPG = &stack.CNPG{
		Instances: 1 + replicas, MaxConnections: maxConn + 3,
		InitSQL: "CREATE ROLE failcraft LOGIN SUPERUSER PASSWORD '" + pw + "'; CREATE DATABASE failcraft OWNER failcraft;",
	}
	return []stack.Service{s}, nil
}
