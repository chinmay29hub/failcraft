package stack

import (
	"encoding/json"
	"fmt"
	"strings"
)

type composeDoc struct {
	Name     string                    `json:"name"`
	Services map[string]composeService `json:"services"`
	Configs  map[string]composeConfig  `json:"configs"`
	Volumes  map[string]struct{}       `json:"volumes"`
}

type composeConfig struct {
	Content string `json:"content"`
}

type composeService struct {
	Image           string                       `json:"image"`
	Platform        string                       `json:"platform,omitempty"`
	PullPolicy      string                       `json:"pull_policy,omitempty"`
	Restart         string                       `json:"restart"`
	Labels          map[string]string            `json:"labels"`
	Command         []string                     `json:"command,omitempty"`
	Environment     map[string]string            `json:"environment,omitempty"`
	Ports           []string                     `json:"ports,omitempty"`
	Healthcheck     *composeHealth               `json:"healthcheck,omitempty"`
	CPUs            float64                      `json:"cpus,omitempty"`
	DependsOn       map[string]composeDependency `json:"depends_on,omitempty"`
	Configs         []composeConfigRef           `json:"configs,omitempty"`
	Volumes         []string                     `json:"volumes,omitempty"`
	ExtraHosts      []string                     `json:"extra_hosts,omitempty"`
	CapAdd          []string                     `json:"cap_add,omitempty"`
	CapDrop         []string                     `json:"cap_drop,omitempty"`
	SecurityOpt     []string                     `json:"security_opt,omitempty"`
	StopGracePeriod string                       `json:"stop_grace_period,omitempty"`
}

type composeHealth struct {
	Test     []string `json:"test"`
	Interval string   `json:"interval"`
	Timeout  string   `json:"timeout"`
	Retries  int      `json:"retries"`
}

type composeDependency struct {
	Condition string `json:"condition"`
}

type composeConfigRef struct {
	Source string `json:"source"`
	Target string `json:"target"`
}

// esc stops Compose from interpolating "$" in values we pass through.
func esc(s string) string { return strings.ReplaceAll(s, "$", "$$") }

func escAll(in []string) []string {
	out := make([]string, len(in))
	for i, s := range in {
		out[i] = esc(s)
	}
	return out
}

// RenderCompose renders a Compose project as JSON (which Compose reads as YAML). Output is deterministic.
func RenderCompose(project string, svcs []Service) ([]byte, error) {
	doc := composeDoc{
		Name:     project,
		Services: map[string]composeService{},
		Configs:  map[string]composeConfig{},
		Volumes:  map[string]struct{}{},
	}
	sim := strings.TrimPrefix(project, "failcraft-") // the project is "failcraft-<sim>"
	for _, s := range svcs {
		if _, dup := doc.Services[s.Name]; dup {
			return nil, fmt.Errorf("duplicate service %q", s.Name)
		}
		if s.Replicas > 1 {
			return nil, fmt.Errorf("service %q: replicas > 1 is Kubernetes only (Compose runs one container per service)", s.Name)
		}
		cs := composeService{
			Image:    s.Image,
			Platform: s.Platform,
			Restart:  "no",
			Labels:   map[string]string{"dev.failcraft.sim": sim, "dev.failcraft.box": s.Box, "dev.failcraft.kind": s.Kind},
			Command:  escAll(s.Command),
			CPUs:     s.CPUs,
		}
		if s.DevImage {
			cs.PullPolicy = "never"
		}
		if len(s.Env) > 0 {
			cs.Environment = map[string]string{}
			for k, v := range s.Env {
				cs.Environment[k] = esc(v)
			}
		}
		for _, p := range s.Ports {
			cs.Ports = append(cs.Ports, fmt.Sprintf("127.0.0.1::%d", p))
		}
		if h := s.Health; h != nil {
			cs.Healthcheck = &composeHealth{Test: escAll(h.Test), Interval: fmt.Sprintf("%ds", h.IntervalS), Timeout: fmt.Sprintf("%ds", h.TimeoutS), Retries: h.Retries}
		}
		if len(s.DependsOn) > 0 {
			cs.DependsOn = map[string]composeDependency{}
			for dep, cond := range s.DependsOn {
				cs.DependsOn[dep] = composeDependency{Condition: cond}
			}
		}
		for i, f := range s.Files {
			id := fmt.Sprintf("%s-%d", s.Name, i)
			doc.Configs[id] = composeConfig{Content: esc(f.Content)}
			cs.Configs = append(cs.Configs, composeConfigRef{Source: id, Target: f.Target})
		}
		for _, v := range s.Volumes {
			doc.Volumes[v.Name] = struct{}{}
			cs.Volumes = append(cs.Volumes, v.Name+":"+v.Target)
		}
		cs.ExtraHosts = s.ExtraHosts
		if s.Hardened {
			cs.CapDrop = []string{"ALL"}
			cs.CapAdd = s.CapAdd
			cs.SecurityOpt = []string{"no-new-privileges:true"}
			if !s.SlowStop {
				cs.StopGracePeriod = "2s"
			}
		}
		doc.Services[s.Name] = cs
	}
	b, err := json.MarshalIndent(doc, "", "  ")
	if err != nil {
		return nil, err
	}
	return append(b, '\n'), nil
}
