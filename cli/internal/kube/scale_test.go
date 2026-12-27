package kube

import (
	"testing"
	"time"

	appsv1 "k8s.io/api/apps/v1"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/client-go/kubernetes/fake"
)

func TestScaleDeploymentToZeroWaitsForNoPods(t *testing.T) {
	one := int32(1)
	c := &Cluster{Namespace: "ns", Client: fake.NewClientset(&appsv1.Deployment{
		ObjectMeta: metav1.ObjectMeta{Name: "relay", Namespace: "ns"}, Spec: appsv1.DeploymentSpec{Replicas: &one}})}
	if err := c.ScaleDeployment(t.Context(), "relay", 0, 5*time.Second); err != nil { // the fake has no pods
		t.Fatal(err)
	}
	d, err := c.Client.AppsV1().Deployments("ns").Get(t.Context(), "relay", metav1.GetOptions{})
	if err != nil || *d.Spec.Replicas != 0 {
		t.Fatalf("deployment %v, err %v", d, err)
	}
	if err := c.ScaleDeployment(t.Context(), "absent", 0, time.Second); err == nil {
		t.Error("scaling a missing deployment succeeded")
	}
}
