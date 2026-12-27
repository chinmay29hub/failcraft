package flashsale

import (
	"encoding/json"
	"fmt"
	"strconv"

	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func init() { register(KindTech{"mysql", ""}, (*renderer).mysql) }

// mysql renders the MySQL box: one container, max_connections as in the design plus 3 reserved for the CLI and
// the health check, InnoDB deadlock detection on (the design's deadlock_detect is a model knob for the real
// server's innodb_deadlock_detect), data on a named volume.
func (r *renderer) mysql(b Box) ([]stack.Service, error) {
	var c struct {
		MaxConnections int     `json:"max_connections"`
		CPUCores       float64 `json:"cpu_cores"`
		DeadlockDetect bool    `json:"deadlock_detect"`
		LockWaitMS     int     `json:"lock_wait_timeout_ms"`
	}
	if err := json.Unmarshal(b.Raw, &c); err != nil {
		return nil, fmt.Errorf("box %s: %w", b.ID, err)
	}
	if c.MaxConnections <= 0 || c.CPUCores <= 0 {
		return nil, fmt.Errorf("box %s: mysql needs max_connections > 0 and cpu_cores > 0", b.ID)
	}
	if r.k8s() {
		return nil, fmt.Errorf("box %s: mysql runs on the Docker target only for now", b.ID)
	}
	if r.o.OwnMySQL != nil {
		return nil, nil // the user's own server: no container
	}
	s, err := r.base(b, b.ID, "mysql", "mysql")
	if err != nil {
		return nil, err
	}
	detect := "OFF"
	if c.DeadlockDetect {
		detect = "ON"
	}
	s.Command = []string{"mysqld", "--max-connections=" + strconv.Itoa(c.MaxConnections+3), "--innodb-deadlock-detect=" + detect,
		"--innodb-lock-wait-timeout=" + strconv.Itoa(max(1, c.LockWaitMS/1000))}
	s.Env = map[string]string{"MYSQL_ROOT_PASSWORD": r.o.Secrets.MySQLRoot, "MYSQL_DATABASE": MySQLDatabase}
	s.Ports = []int{3306}
	// TCP, so it is not fooled by the init-time server, which listens on the socket only.
	s.Health = &stack.Health{Test: []string{"CMD", "mysqladmin", "ping", "-h", "127.0.0.1", "--silent"}, IntervalS: 2, TimeoutS: 3, Retries: 90}
	s.CPUs = c.CPUCores
	s.MemEstimateMiB = 512 // planner estimate (research: about 0.5 GB); Task 21 measures it
	s.Volumes = []stack.Volume{{Name: b.ID + "-data", Target: "/var/lib/mysql"}}
	// The entrypoint starts as root, chowns the data directory, then drops to mysql (gosu).
	s.Hardened, s.SlowStop = true, true
	s.CapAdd = []string{"CHOWN", "DAC_OVERRIDE", "FOWNER", "SETGID", "SETUID"}
	return []stack.Service{s}, nil
}
