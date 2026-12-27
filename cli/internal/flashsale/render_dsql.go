package flashsale

import (
	"encoding/json"
	"fmt"
	"strconv"
	"strings"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func init() {
	register(KindTech{"connection_pooler", "proxysql"}, (*renderer).proxysql)
	register(KindTech{"distributed_sql", "tidb"}, (*renderer).tidb)
	register(KindTech{"distributed_sql", "vitess"}, (*renderer).vitess)
	register(KindTech{"distributed_sql", "yugabyte"}, (*renderer).yugabyte)
	register(KindTech{"distributed_sql", "cockroachdb"}, (*renderer).cockroach)
}

// ProxySQLAdminPort is where the console listens (published; radmin signs in with the app password).
const ProxySQLAdminPort = 6032

// proxysql renders a ProxySQL in front of a MySQL-wire store. Its backend limit (mysql_servers.max_connections)
// is the design's pool_size; transaction mode keeps multiplexing on, session mode turns it off.
func (r *renderer) proxysql(b Box) ([]stack.Service, error) {
	up, ok := r.link(b.ID, upstreamRole)
	if !ok || !isMySQLFamily(up) {
		return nil, fmt.Errorf("box %s: proxysql needs a MySQL-wire upstream (mysql, tidb or vitess)", b.ID)
	}
	if r.k8s() {
		return nil, fmt.Errorf("box %s: proxysql runs on the Docker target only for now", b.ID)
	}
	var c struct {
		Mode          string `json:"mode"`
		PoolSize      int    `json:"pool_size"`
		MaxClientConn int    `json:"max_client_conn"`
	}
	if err := json.Unmarshal(b.Raw, &c); err != nil {
		return nil, fmt.Errorf("box %s: %w", b.ID, err)
	}
	if c.PoolSize <= 0 || c.MaxClientConn <= 0 {
		return nil, fmt.Errorf("box %s: proxysql needs pool_size > 0 and max_client_conn > 0", b.ID)
	}
	s, err := r.base(b, b.ID, b.Kind, "proxysql")
	if err != nil {
		return nil, err
	}
	app := r.o.Secrets.MySQLApp
	user := mysqlAppUser
	if o := r.o.OwnMySQL; o != nil && up.Kind == "mysql" {
		user, app = o.User, o.Password
	}
	conf := fmt.Sprintf(`datadir="/var/lib/proxysql"
admin_variables={
  admin_credentials="admin:admin;radmin:%[1]s"
  mysql_ifaces="0.0.0.0:%[2]d"
}
mysql_variables={
  threads=2
  max_connections=%[3]d
  interfaces="0.0.0.0:6033"
  server_version="8.4.0"
  multiplexing=%[4]t
  monitor_username="%[5]s"
  monitor_password="%[1]s"
}
mysql_servers=(
  { address="%[6]s" port=%[7]d hostgroup=0 max_connections=%[8]d }
)
mysql_users=(
  { username="%[5]s" password="%[1]s" default_hostgroup=0 transaction_persistent=0 }
)
`, app, ProxySQLAdminPort, c.MaxClientConn, c.Mode != "session", user,
		toxiproxyName, r.port[ProxyName(upstreamRole, up.ID)], c.PoolSize)
	s.Files = []stack.File{{Target: "/etc/proxysql.cnf", Content: conf}}
	s.Ports = []int{6033, ProxySQLAdminPort}
	// admin:admin works from localhost only, so the health check needs no secret.
	s.Health = &stack.Health{Test: []string{"CMD", "mysql", "-h127.0.0.1", "-P6032", "-uadmin", "-padmin", "-e", "SELECT 1"}, IntervalS: 2, TimeoutS: 3, Retries: 60}
	s.DependsOn = map[string]string{toxiproxyName: started}
	if r.o.OwnMySQL == nil || up.Kind != "mysql" {
		s.DependsOn[up.ID] = healthy
	}
	s.MemEstimateMiB = 128
	// verified: the image runs as root and writes its datadir; without DAC_OVERRIDE it cannot create its TLS keys under cap_drop ALL.
	s.Hardened, s.CapAdd = true, []string{"DAC_OVERRIDE"}
	return []stack.Service{s}, nil
}

type dsqlBox struct {
	MaxConnections int `json:"max_connections"`
	Nodes          int `json:"nodes"`
	CoresPerNode   int `json:"cores_per_node"`
}

func dsqlSettings(b Box) (dsqlBox, error) {
	var c dsqlBox
	if err := json.Unmarshal(b.Raw, &c); err != nil {
		return c, fmt.Errorf("box %s: %w", b.ID, err)
	}
	if c.MaxConnections <= 0 || c.CoresPerNode <= 0 {
		return c, fmt.Errorf("box %s: %s needs max_connections > 0 and cores_per_node > 0", b.ID, techOf(b))
	}
	return c, nil
}

// dsqlGuard: the real distributed SQL stacks run one node on Docker; the design's `nodes` is a model knob here.
func (r *renderer) dsqlGuard(b Box) error {
	if r.k8s() {
		return fmt.Errorf("box %s: %s runs on the Docker target only for now", b.ID, techOf(b))
	}
	return nil
}

// tikvConfig: the 2 GiB disk reservation (reserve-space) is dropped, and the block cache and memory limit are set below
// what TiKV would size from the host's RAM. Measured on TiKV v8.5.0 (arm64, 8 GiB host): about 2 GiB resident at idle
// whatever the memtable, raft-engine and thread-pool caps (those were tried and changed nothing), so the estimate is 2048.
const tikvConfig = `memory-usage-limit = "1GB"
[storage]
reserve-space = "0MB"
[storage.block-cache]
capacity = "256MB"
`

// tidb renders PD, TiKV and TiDB as three services (<id>-pd, <id>-tikv, <id>), one node each; the design's `nodes`
// is a model knob. The database listens on 4000 with an empty root password (TiDB's default), reachable only
// through the 127.0.0.1 publish and the Compose network.
func (r *renderer) tidb(b Box) ([]stack.Service, error) {
	if err := r.dsqlGuard(b); err != nil {
		return nil, err
	}
	c, err := dsqlSettings(b)
	if err != nil {
		return nil, err
	}
	pdName, kvName := b.ID+"-pd", b.ID+"-tikv"
	pd, err := r.base(b, pdName, "tidb-pd", "pd")
	if err != nil {
		return nil, err
	}
	pd.Command = []string{"--name=pd", "--data-dir=/data/pd", "--config=/etc/pd.toml",
		"--client-urls=http://0.0.0.0:2379", "--advertise-client-urls=http://" + pdName + ":2379",
		"--peer-urls=http://0.0.0.0:2380", "--advertise-peer-urls=http://" + pdName + ":2380",
		"--initial-cluster=pd=http://" + pdName + ":2380"}
	pd.Files = []stack.File{{Target: "/etc/pd.toml", Content: "[replication]\nmax-replicas = 1\n"}}
	pd.Volumes = []stack.Volume{{Name: pdName + "-data", Target: "/data/pd"}}
	pd.Health = &stack.Health{Test: []string{"CMD", "curl", "-sf", "http://127.0.0.1:2379/pd/api/v1/health"}, IntervalS: 2, TimeoutS: 3, Retries: 60}
	pd.MemEstimateMiB, pd.SlowStop = 256, true

	kv, err := r.base(b, kvName, "tidb-tikv", "tikv")
	if err != nil {
		return nil, err
	}
	kv.Command = []string{"--pd-endpoints=" + pdName + ":2379", "--addr=0.0.0.0:20160", "--advertise-addr=" + kvName + ":20160",
		"--status-addr=0.0.0.0:20180", "--data-dir=/data/tikv", "--config=/etc/tikv.toml"}
	kv.Files = []stack.File{{Target: "/etc/tikv.toml", Content: tikvConfig + "[readpool.unified]\nmax-thread-count = " + strconv.Itoa(max(1, c.CoresPerNode)) + "\n"}}
	kv.Volumes = []stack.Volume{{Name: kvName + "-data", Target: "/data/tikv"}}
	kv.Health = &stack.Health{Test: []string{"CMD", "curl", "-sf", "http://127.0.0.1:20180/status"}, IntervalS: 2, TimeoutS: 3, Retries: 90}
	kv.DependsOn = map[string]string{pdName: healthy}
	kv.MemEstimateMiB, kv.SlowStop = 2048, true

	db, err := r.base(b, b.ID, b.Kind, "tidb")
	if err != nil {
		return nil, err
	}
	db.Command = []string{"--store=tikv", "--path=" + pdName + ":2379", "--host=0.0.0.0", "-P", "4000", "--status=10080",
		"--config=/etc/tidb.toml"}
	db.Files = []stack.File{{Target: "/etc/tidb.toml", Content: "[instance]\nmax_connections = " + strconv.Itoa(c.MaxConnections+3) + "\n"}}
	db.Ports = []int{4000}
	db.Health = &stack.Health{Test: []string{"CMD", "curl", "-sf", "http://127.0.0.1:10080/status"}, IntervalS: 2, TimeoutS: 3, Retries: 90}
	db.DependsOn = map[string]string{kvName: healthy}
	db.CPUs, db.MemEstimateMiB = float64(c.CoresPerNode), 384
	return []stack.Service{pd, kv, db}, nil
}

// vitess renders one vttestserver (amd64 only, opt-in). The keyspace is named after MySQLDatabase so the stock
// schema lands where the checkout looks; vtgate's MySQL port is PORT+3. vttestserver has no authentication.
func (r *renderer) vitess(b Box) ([]stack.Service, error) {
	if err := r.dsqlGuard(b); err != nil {
		return nil, err
	}
	c, err := dsqlSettings(b)
	if err != nil {
		return nil, err
	}
	s, err := r.base(b, b.ID, b.Kind, "vitess")
	if err != nil {
		return nil, err
	}
	s.Platform = "linux/amd64"
	s.Command = []string{"/vt/bin/vttestserver", "--port=33574", "--keyspaces=" + MySQLDatabase, "--num_shards=1",
		"--mysql_bind_host=0.0.0.0", "--foreign_key_mode=allow", "--planner-version=gen4"}
	s.Ports = []int{33577}
	s.Health = &stack.Health{Test: []string{"CMD", "bash", "-c", "echo > /dev/tcp/127.0.0.1/33577"}, IntervalS: 3, TimeoutS: 3, Retries: 120}
	s.CPUs, s.MemEstimateMiB = float64(c.CoresPerNode), 1024 // measured 515-570 MiB under amd64 emulation
	_ = c.MaxConnections                                     // vtgate's pool is not capped here
	return []stack.Service{s}, nil
}

// yugabyte renders one yugabyted node. READ COMMITTED needs the tserver flag: without it the server silently runs
// snapshot isolation and answers 40001. Verified on 2026.1: migrations and the SQL strategies run unchanged; the CLI connects as yugabyte (password yugabyte).
func (r *renderer) yugabyte(b Box) ([]stack.Service, error) {
	if err := r.dsqlGuard(b); err != nil {
		return nil, err
	}
	c, err := dsqlSettings(b)
	if err != nil {
		return nil, err
	}
	s, err := r.base(b, b.ID, b.Kind, "yugabytedb")
	if err != nil {
		return nil, err
	}
	flags := []string{"yb_enable_read_committed_isolation=true", "ysql_max_connections=" + strconv.Itoa(c.MaxConnections+3)}
	s.Command = []string{"bin/yugabyted", "start", "--background=false",
		"--tserver_flags=" + strings.Join(flags, ",")}
	s.Ports = []int{5433}
	s.Health = &stack.Health{Test: []string{"CMD", "bash", "-c", "bin/ysqlsh -h $(hostname) -c 'SELECT 1'"}, IntervalS: 5, TimeoutS: 10, Retries: 120}
	s.CPUs, s.MemEstimateMiB = float64(c.CoresPerNode), 2048 // measured 450-575 MiB
	// No volume: yugabyted's ~/var does not exist in the image, so a named volume there is root-owned and the yugabyte user (uid 10001) cannot write it. Data lives in the container's layer.
	s.SlowStop = true
	return []stack.Service{s}, nil
}

// cockroach renders start-single-node. --insecure is acceptable only because SQL is published on 127.0.0.1 and the
// Compose network is private (D6 of P6a): there is no password to leak, and nothing outside this machine can connect.
// Verified on v25.2: --insecure refuses a non-local RPC address and requires its port to be 26257, so RPC stays on
// localhost:26257 and SQL listens apart, on 26258.
func (r *renderer) cockroach(b Box) ([]stack.Service, error) {
	if err := r.dsqlGuard(b); err != nil {
		return nil, err
	}
	c, err := dsqlSettings(b)
	if err != nil {
		return nil, err
	}
	s, err := r.base(b, b.ID, b.Kind, "cockroachdb")
	if err != nil {
		return nil, err
	}
	s.Command = []string{"start-single-node", "--insecure", "--listen-addr=localhost:26257", "--sql-addr=0.0.0.0:26258", "--http-addr=0.0.0.0:8080",
		"--store=/cockroach/cockroach-data", "--max-sql-memory=.25", "--cache=.25"}
	s.Ports = []int{26258}
	s.Health = &stack.Health{Test: []string{"CMD", "curl", "-sf", "http://127.0.0.1:8080/health?ready=1"}, IntervalS: 3, TimeoutS: 5, Retries: 90}
	s.CPUs, s.MemEstimateMiB = float64(c.CoresPerNode), 1024
	_ = c.MaxConnections // CockroachDB has no connection cap flag in single-node mode
	s.Volumes = []stack.Volume{{Name: b.ID + "-data", Target: "/cockroach/cockroach-data"}}
	s.SlowStop = true
	return []stack.Service{s}, nil
}
