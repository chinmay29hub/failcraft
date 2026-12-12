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
	Replicas int  // 0 or 1 = one pod
	Entry    bool // its first port is NodePort 30080
	Stateful bool // StatefulSet; Volumes become 1 GiB volumeClaimTemplates (default StorageClass)
	Headless bool // also Service "<name>-pods", clusterIP None
	PodName  bool // env FAILCRAFT_POD_NAME from fieldRef metadata.name
}

type Health struct {
	Test                         []string
	IntervalS, TimeoutS, Retries int
}

type File struct{ Target, Content string }

type Volume struct{ Name, Target string }

// Secrets are the two database passwords of one stack: 32 lowercase hex characters each.
type Secrets struct {
	PGSuper string `json:"pg_super"`
	PGApp   string `json:"pg_app"`
}

func NewSecrets() (Secrets, error) {
	var s Secrets
	for _, p := range []*string{&s.PGSuper, &s.PGApp} {
		b := make([]byte, 16)
		if _, err := rand.Read(b); err != nil {
			return Secrets{}, fmt.Errorf("generate secret: %w", err)
		}
		*p = hex.EncodeToString(b)
	}
	return s, nil
}
