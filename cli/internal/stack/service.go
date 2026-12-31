// Package stack is the target-neutral description of the containers a design needs.
// Docker renders it as a Compose file here; the Kubernetes target renders it in internal/kube/render.
package stack

import (
	"crypto/rand"
	"encoding/hex"
	"fmt"
)

// Service is one container.
type Service struct {
	Name, Box, Kind string // Box "" for infrastructure; Kind = box kind or "toxiproxy" | "otel-lgtm"
	Image           string
	Platform        string // optional Compose platform, e.g. "linux/amd64"
	DevImage        bool   // → pull_policy "never"
	Command         []string
	Env             map[string]string
	Ports           []int // container ports, each published as "127.0.0.1::<port>"
	Health          *Health
	CPUs            float64           // 0 = no limit
	MemEstimateMiB  int               // for the pre-flight RAM check
	DependsOn       map[string]string // service → "service_healthy" | "service_started"
	Files           []File            // rendered inline as Compose configs
	Volumes         []Volume
	ExtraHosts      []string // Compose "extra_hosts", e.g. "host.docker.internal:host-gateway"
	Hardened        bool     // cap_drop [ALL] + security_opt [no-new-privileges:true]
	SlowStop        bool     // keeps Docker's default stop grace (10s) instead of the Hardened 2s: the service flushes state on shutdown
	CapAdd          []string // capabilities added back after the drop; each one is justified where it is set

	// Kubernetes only: RenderCompose refuses Replicas > 1 and ignores the rest.
	Replicas int           // 0 or 1 = one pod
	Entry    bool          // its first port is NodePort 30080
	Stateful bool          // StatefulSet; Volumes become 1 GiB volumeClaimTemplates (default StorageClass)
	Headless bool          // also Service "<name>-pods", clusterIP None
	PodName  bool          // env FAILCRAFT_POD_NAME from fieldRef metadata.name
	Kube     *KubeWorkload // explicitly modelled Kubernetes workload settings
	CNPG     *CNPG         // Kubernetes: a CloudNativePG Cluster instead of a StatefulSet
}

type Health struct {
	Test                         []string
	IntervalS, TimeoutS, Retries int
}

type File struct{ Target, Content string }

type Volume struct{ Name, Target string }

// Secrets are the per-stack database, broker and gate credentials in lowercase hex.
type Secrets struct {
	PGSuper   string `json:"pg_super"`
	PGApp     string `json:"pg_app"`
	Valkey    string `json:"valkey,omitempty"`
	RabbitMQ  string `json:"rabbitmq,omitempty"`
	MySQLRoot string `json:"mysql_root,omitempty"`
	MySQLApp  string `json:"mysql_app,omitempty"`
	Etcd      string `json:"etcd,omitempty"`
	GateKey   string `json:"gate_key,omitempty"`
}

func NewSecrets() (Secrets, error) {
	var s Secrets
	if err := fillSecrets(16, &s.PGSuper, &s.PGApp); err != nil {
		return Secrets{}, err
	}
	if err := s.fillAsyncSecrets(); err != nil {
		return Secrets{}, err
	}
	return s, nil
}

func (s Secrets) hasAsyncSecrets() bool {
	return s.Valkey != "" && s.RabbitMQ != "" && s.MySQLRoot != "" && s.MySQLApp != "" && s.Etcd != "" && s.gateKeyValid()
}

func (s Secrets) gateKeyValid() bool {
	decoded, err := hex.DecodeString(s.GateKey)
	return err == nil && len(decoded) == 32
}

func (s *Secrets) fillAsyncSecrets() error {
	if err := fillSecrets(16, &s.Valkey, &s.RabbitMQ, &s.MySQLRoot, &s.MySQLApp, &s.Etcd); err != nil {
		return err
	}
	if !s.gateKeyValid() {
		s.GateKey = ""
	}
	return fillSecrets(32, &s.GateKey)
}

func fillSecrets(size int, fields ...*string) error {
	for _, field := range fields {
		if *field != "" {
			continue
		}
		b := make([]byte, size)
		if _, err := rand.Read(b); err != nil {
			return fmt.Errorf("generate secret: %w", err)
		}
		*field = hex.EncodeToString(b)
	}
	return nil
}

// CNPG is a replicated Postgres run by the CloudNativePG operator. Image is the operator's Postgres image.
type CNPG struct {
	Instances      int
	MaxConnections int    // the server setting, reserved connections included
	InitSQL        string // runs once after initdb, as the superuser, in the application database
	OwnerPassword  string // the password of the database owner role failcraft (CNPG resets it from its secret, so SQL cannot set it)
}

// StartReplicas is how many pods a Kubernetes service starts with: an autoscaler raises the
// replicas to its minimum at once.
func (s Service) StartReplicas() int {
	n := max(1, s.Replicas)
	if s.CNPG != nil {
		n = max(n, s.CNPG.Instances)
	}
	if s.Kube != nil && s.Kube.Autoscale != nil {
		n = max(n, s.Kube.Autoscale.Min)
	}
	return n
}
