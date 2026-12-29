package flashsale

import (
	"encoding/json"
	"fmt"
	"net"
	"strconv"
	"strings"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

// patroniReplication is "sync" when the design asks for synchronous replication (the Patroni switch
// synchronous_mode), otherwise "async".
func patroniReplication(b Box) string {
	var c struct {
		Replication designKind `json:"replication"`
	}
	_ = json.Unmarshal(b.Raw, &c)
	if c.Replication.Kind == "sync" {
		return "sync"
	}
	return "async"
}

// PatroniReplProxy is the Toxiproxy proxy in front of a Patroni node's Postgres port: the other nodes reach it as its
// connect_address, so latency here is replication lag and disabling it cuts the node's WAL stream.
func PatroniReplProxy(node string) string { return ProxyName("replication", node) }

// ReplicationDelay is the design's replication lag as a Toxiproxy latency and jitter in milliseconds.
func ReplicationDelay(b Box) (lagMS, jitterMS uint32, err error) { return replicationDelay(b.Raw) }

// PatroniNodes names the Patroni nodes of a replicated postgres box: <box>-0, <box>-1, ...
func PatroniNodes(b Box) []string {
	var out []string
	for i := 0; i <= PostgresReplicas(b); i++ {
		out = append(out, b.ID+"-"+strconv.Itoa(i))
	}
	return out
}

// patroni renders a Postgres box with replicas on Docker: three etcd members, 1+replicas Patroni nodes and an
// HAProxy named after the box that sends :5000 to whichever node answers 200 on GET :8008/primary.
func (r *renderer) patroni(b Box, maxConn int, cpu float64) ([]stack.Service, error) {
	pw, token := r.o.Secrets.PGSuper, r.o.Secrets.Etcd
	if pw == "" || token == "" {
		return nil, fmt.Errorf("box %s: Patroni needs the stack's Postgres and etcd credentials", b.ID)
	}
	var out []stack.Service
	var etcdHosts, cluster []string
	for i := range 3 {
		n := b.ID + "-etcd-" + strconv.Itoa(i)
		etcdHosts = append(etcdHosts, n+":2379")
		cluster = append(cluster, n+"=http://"+n+":2380")
	}
	for i := range 3 {
		n := b.ID + "-etcd-" + strconv.Itoa(i)
		s, err := r.base(b, n, "postgres", "etcd")
		if err != nil {
			return nil, err
		}
		s.Command = []string{"etcd", "--name", n, "--data-dir", "/etcd-data",
			"--listen-client-urls", "http://0.0.0.0:2379", "--advertise-client-urls", "http://" + n + ":2379",
			"--listen-peer-urls", "http://0.0.0.0:2380", "--initial-advertise-peer-urls", "http://" + n + ":2380",
			"--initial-cluster", strings.Join(cluster, ","), "--initial-cluster-token", token, "--initial-cluster-state", "new"}
		s.Health = &stack.Health{Test: []string{"CMD", "etcdctl", "endpoint", "health"}, IntervalS: 2, TimeoutS: 3, Retries: 60}
		s.MemEstimateMiB = 32
		out = append(out, s)
	}
	nodes := PatroniNodes(b)
	deps := map[string]string{toxiproxyName: started}
	for i := range 3 {
		deps[b.ID+"-etcd-"+strconv.Itoa(i)] = healthy
	}
	for _, n := range nodes {
		conf, err := patroniConfig(b, n, etcdHosts, pw, maxConn, net.JoinHostPort(toxiproxyName, strconv.Itoa(r.port[PatroniReplProxy(n)])))
		if err != nil {
			return nil, err
		}
		s, err := r.base(b, n, "postgres", "patroni")
		if err != nil {
			return nil, err
		}
		s.Command = []string{"/etc/patroni.yml"}
		s.Files = []stack.File{{Target: "/etc/patroni.yml", Content: conf}}
		s.Ports = []int{8008}
		s.Health = &stack.Health{Test: []string{"CMD", "pg_isready", "-h", "127.0.0.1", "-U", "failcraft"}, IntervalS: 2, TimeoutS: 3, Retries: 120}
		s.CPUs = cpu
		s.MemEstimateMiB = 160
		s.DependsOn = deps
		s.Volumes = []stack.Volume{{Name: n + "-data", Target: "/var/lib/postgresql"}}
		s.SlowStop = true // a fast shutdown checkpoints
		out = append(out, s)
	}
	h, err := r.base(b, b.ID, "postgres", "haproxy")
	if err != nil {
		return nil, err
	}
	h.Files = []stack.File{{Target: "/usr/local/etc/haproxy/haproxy.cfg", Content: haproxyConfig(nodes)}}
	h.Ports = []int{5000}
	// the official image ships bash, not nc
	h.Health = &stack.Health{Test: []string{"CMD", "bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/5000"}, IntervalS: 2, TimeoutS: 3, Retries: 60}
	h.DependsOn = map[string]string{}
	for _, n := range nodes {
		h.DependsOn[n] = healthy
	}
	h.MemEstimateMiB = 16
	return append(out, h), nil
}

// patroniConfig is JSON, which is valid YAML, so no value needs quoting by hand. The nodes talk to each other
// on the Compose network.
func patroniConfig(b Box, node string, etcdHosts []string, pw string, maxConn int, connectAddr string) (string, error) {
	user := map[string]string{"username": "failcraft", "password": pw}
	conf := map[string]any{
		"scope": b.ID, "namespace": "/failcraft/", "name": node,
		"restapi": map[string]any{"listen": "0.0.0.0:8008", "connect_address": node + ":8008"},
		"etcd3":   map[string]any{"hosts": strings.Join(etcdHosts, ",")},
		"bootstrap": map[string]any{
			"dcs": map[string]any{
				"ttl": 10, "loop_wait": 2, "retry_timeout": 3, "maximum_lag_on_failover": 1048576,
				"synchronous_mode": patroniReplication(b) == "sync",
				"postgresql": map[string]any{"use_pg_rewind": true, "parameters": map[string]any{
					"max_connections": maxConn + 3, "superuser_reserved_connections": 3, "wal_level": "replica",
					"max_wal_senders": 10, "max_replication_slots": 10, "hot_standby": "on"}},
			},
			"initdb":         []string{"encoding=UTF8", "data-checksums"},
			"pg_hba":         []string{"local all all trust", "host replication replicator 0.0.0.0/0 scram-sha-256", "host all all 0.0.0.0/0 scram-sha-256"},
			"post_bootstrap": `sh -c 'psql "$1" -c "CREATE DATABASE failcraft"' sh`,
		},
		"postgresql": map[string]any{ //nolint:gosec // G101 false positive: patroni config keys, no credentials
			"listen": "0.0.0.0:5432", "connect_address": connectAddr,
			"data_dir": "/var/lib/postgresql/patroni", "bin_dir": "/usr/lib/postgresql/18/bin", "pgpass": "/tmp/pgpass",
			"authentication": map[string]any{"superuser": user, "rewind": user,
				"replication": map[string]string{"username": "replicator", "password": pw}},
		},
	}
	raw, err := json.Marshal(conf)
	return string(raw), err
}

func haproxyConfig(nodes []string) string {
	var sb strings.Builder
	sb.WriteString("global\n  maxconn 1000\n\ndefaults\n  mode tcp\n  timeout connect 2s\n  timeout client 30m\n  timeout server 30m\n\n")
	sb.WriteString("resolvers docker\n  nameserver dns 127.0.0.11:53\n  hold valid 1s\n\n")
	sb.WriteString("listen primary\n  bind *:5000\n  option httpchk GET /primary\n  http-check expect status 200\n")
	sb.WriteString("  default-server inter 1s fall 2 rise 1 on-marked-down shutdown-sessions resolvers docker init-addr none\n")
	for _, n := range nodes {
		fmt.Fprintf(&sb, "  server %s %s:5432 check port 8008\n", n, n)
	}
	return sb.String()
}
