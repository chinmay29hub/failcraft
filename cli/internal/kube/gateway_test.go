package kube

import (
	"context"
	"errors"
	"strings"
	"testing"
	"time"

	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/apis/meta/v1/unstructured"
	"k8s.io/apimachinery/pkg/runtime"
	"k8s.io/apimachinery/pkg/runtime/schema"
	"k8s.io/client-go/dynamic/fake"
)

func TestWaitGatewayProgrammedRequiresCurrentGeneration(t *testing.T) {
	const ns = "failcraft-gateway-test"
	for _, tc := range []struct {
		name     string
		observed int64
		ready    bool
	}{
		{name: "current", observed: 2, ready: true},
		{name: "previous", observed: 1},
	} {
		t.Run(tc.name, func(t *testing.T) {
			g := &unstructured.Unstructured{Object: map[string]any{
				"apiVersion": "gateway.networking.k8s.io/v1", "kind": "Gateway",
				"metadata": map[string]any{"namespace": ns, "name": "gw", "generation": int64(2)},
				"status": map[string]any{"conditions": []any{map[string]any{
					"type": "Programmed", "status": "True", "observedGeneration": tc.observed,
				}}},
			}}
			client := fake.NewSimpleDynamicClientWithCustomListKinds(
				runtime.NewScheme(), map[schema.GroupVersionResource]string{gateways: "GatewayList"},
			)
			if _, err := client.Resource(gateways).Namespace(ns).Create(t.Context(), g, metav1.CreateOptions{}); err != nil {
				t.Fatal(err)
			}
			c := &Cluster{Namespace: ns, Dynamic: client}
			err := c.WaitGatewayProgrammed(t.Context(), "gw", 100*time.Millisecond)
			if tc.ready && err != nil {
				t.Fatal(err)
			}
			if !tc.ready && (!errors.Is(err, context.DeadlineExceeded) || !strings.Contains(err.Error(), "gateway gw is not programmed")) {
				t.Fatalf("stale Programmed condition: %v", err)
			}
		})
	}
}
