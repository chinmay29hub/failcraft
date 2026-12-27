package main

import (
	"slices"
	"testing"
)

func TestImageRefs(t *testing.T) {
	manifests := `kind: Deployment
spec:
  template:
    spec:
      containers:
        - name: a
          image: "ghcr.io/x/a:1.0"
        - image: ghcr.io/x/b:2.0
          name: b
      initContainers:
        - name: init
          image: ghcr.io/x/a:1.0
---
kind: CustomResourceDefinition
spec:
  versions:
    - schema:
        openAPIV3Schema:
          properties:
            image:
              description: The image.
              type: string
---
kind: ConfigMap
data:
  template: |
    containers:
      - image: "{{ .Values.image }}"
`
	want := []string{"ghcr.io/x/a:1.0", "ghcr.io/x/b:2.0"}
	if got := imageRefs(manifests); !slices.Equal(got, want) {
		t.Fatalf("imageRefs = %v, want %v", got, want)
	}
}

func TestMissingKeys(t *testing.T) {
	chart := map[string]any{"dashboard": map[string]any{"enabled": true}, "args": []any{}}
	vals := map[string]any{"dashboard": map[string]any{"enabled": false, "nope": 1}, "args": []any{"x"}, "profile": "ambient"}
	if got, want := missingKeys(vals, chart, ""), []string{"dashboard.nope", "profile"}; !slices.Equal(got, want) {
		t.Fatalf("missingKeys = %v, want %v", got, want)
	}
}
