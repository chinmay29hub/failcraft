package kind

import (
	"context"
	"fmt"
	"net"

	"sigs.k8s.io/yaml"
)

// Profile sizes the cluster: "lean" is one control-plane node, "full" adds two workers.
type Profile string

// EntryNodePort is the NodePort of the entry service, mapped to 127.0.0.1:<EntryHostPort> (ruling P8-2).
const EntryNodePort = 30080

// Spec describes the cluster to create.
type Spec struct {
	Cluster       string
	Profile       Profile
	EntryHostPort int
}

type portMapping struct {
	ContainerPort int    `json:"containerPort"`
	HostPort      int    `json:"hostPort"`
	ListenAddress string `json:"listenAddress"`
	Protocol      string `json:"protocol"`
}

type node struct {
	Role              string        `json:"role"`
	ExtraPortMappings []portMapping `json:"extraPortMappings,omitempty"`
}

type clusterConfig struct {
	APIVersion string            `json:"apiVersion"`
	Kind       string            `json:"kind"`
	Networking map[string]string `json:"networking"`
	Nodes      []node            `json:"nodes"`
}

// Config is the kind.x-k8s.io/v1alpha4 cluster config for s. The API server and the entry port listen on
// loopback only.
func Config(s Spec) ([]byte, error) {
	if s.EntryHostPort < 1 || s.EntryHostPort > 65535 {
		return nil, fmt.Errorf("entry host port %d is out of range", s.EntryHostPort)
	}
	cp := node{Role: "control-plane", ExtraPortMappings: []portMapping{{
		ContainerPort: EntryNodePort, HostPort: s.EntryHostPort, ListenAddress: "127.0.0.1", Protocol: "TCP",
	}}}
	nodes := []node{cp}
	switch s.Profile {
	case "lean":
	case "full":
		nodes = append(nodes, node{Role: "worker"}, node{Role: "worker"})
	default:
		return nil, fmt.Errorf("unknown cluster profile %q (want lean or full)", s.Profile)
	}
	return yaml.Marshal(clusterConfig{
		APIVersion: "kind.x-k8s.io/v1alpha4",
		Kind:       "Cluster",
		Networking: map[string]string{"apiServerAddress": "127.0.0.1"},
		Nodes:      nodes,
	})
}

// FreePort is a TCP port free on 127.0.0.1 right now.
func FreePort() (int, error) {
	l, err := (&net.ListenConfig{}).Listen(context.Background(), "tcp", "127.0.0.1:0")
	if err != nil {
		return 0, err
	}
	defer func() { _ = l.Close() }()
	return l.Addr().(*net.TCPAddr).Port, nil
}
