package kube

import (
	"context"
	"fmt"
	"time"

	apierrors "k8s.io/apimachinery/pkg/api/errors"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/apis/meta/v1/unstructured"
	"k8s.io/apimachinery/pkg/runtime/schema"
	"k8s.io/apimachinery/pkg/util/wait"
)

var gateways = schema.GroupVersionResource{Group: "gateway.networking.k8s.io", Version: "v1", Resource: "gateways"}

// WaitGatewayProgrammed waits for the controller to program this Gateway's current generation.
func (c *Cluster) WaitGatewayProgrammed(ctx context.Context, name string, timeout time.Duration) error {
	if c.Dynamic == nil {
		return fmt.Errorf("gateway %s is not programmed: Gateway API client is unavailable", name)
	}
	resource := c.Dynamic.Resource(gateways).Namespace(c.Namespace)
	err := wait.PollUntilContextTimeout(ctx, time.Second, timeout, true, func(ctx context.Context) (bool, error) {
		o, err := resource.Get(ctx, name, metav1.GetOptions{})
		if apierrors.IsNotFound(err) {
			return false, nil
		}
		if err != nil {
			return false, err
		}
		conditions, _, err := unstructured.NestedSlice(o.Object, "status", "conditions")
		if err != nil {
			return false, err
		}
		for _, entry := range conditions {
			if cond, ok := entry.(map[string]any); ok && cond["type"] == "Programmed" && cond["status"] == "True" {
				observed, _, err := unstructured.NestedInt64(cond, "observedGeneration")
				return observed >= o.GetGeneration(), err
			}
		}
		return false, nil
	})
	if err != nil {
		return fmt.Errorf("gateway %s is not programmed: %w", name, err)
	}
	return nil
}
