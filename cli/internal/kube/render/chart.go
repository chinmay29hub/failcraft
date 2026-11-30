package render

import (
	"fmt"
	"strings"

	"helm.sh/helm/v4/pkg/chart/common"
	chart "helm.sh/helm/v4/pkg/chart/v2"
	"sigs.k8s.io/yaml"
)

// Chart wraps the manifests as a Helm chart: one template per manifest, holding its literal YAML with every
// "{{" escaped, so Helm renders our content (an nginx.conf, a JSON config) byte for byte.
func Chart(release, version string, ms []Manifest) (*chart.Chart, error) {
	md := &chart.Metadata{APIVersion: chart.APIVersionV2, Name: release, Version: version, Type: "application"}
	if err := md.Validate(); err != nil {
		return nil, fmt.Errorf("chart %s: %w", release, err)
	}
	ch := &chart.Chart{Metadata: md}
	for _, m := range sorted(ms) {
		y, err := yaml.Marshal(m.Obj)
		if err != nil {
			return nil, fmt.Errorf("%s %q: %w", m.Kind, m.Name, err)
		}
		ch.Templates = append(ch.Templates, &common.File{
			Name: "templates/" + strings.ToLower(m.Kind) + "-" + m.Name + ".yaml",
			Data: []byte(strings.ReplaceAll(string(y), "{{", `{{ "{{" }}`)),
		})
	}
	return ch, nil
}
