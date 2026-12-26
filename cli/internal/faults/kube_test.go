package faults

import (
	"context"
	"encoding/json"
	"strings"
	"testing"
	"time"

	appsv1 "k8s.io/api/apps/v1"
	corev1 "k8s.io/api/core/v1"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/apis/meta/v1/unstructured"
	"k8s.io/apimachinery/pkg/runtime"
	"k8s.io/apimachinery/pkg/runtime/schema"
	dynfake "k8s.io/client-go/dynamic/fake"
	"k8s.io/client-go/kubernetes/fake"
	ktesting "k8s.io/client-go/testing"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/kube"
)

const kns = "failcraft-flashsale"

func kpod(name, app, node string) *corev1.Pod {
	return &corev1.Pod{ObjectMeta: metav1.ObjectMeta{Name: name, Namespace: kns, Labels: map[string]string{nameLabel: app}},
		Spec: corev1.PodSpec{NodeName: node}}
}

func kdeploy(name string, replicas int32) *appsv1.Deployment {
	return &appsv1.Deployment{ObjectMeta: metav1.ObjectMeta{Name: name, Namespace: kns}, Spec: appsv1.DeploymentSpec{Replicas: &replicas}}
}

var kTargets = map[string]Target{
	"stock_store": {Workloads: []string{"pg"}},
	"checkout":    {Workloads: []string{"checkout"}},
}

func kexec(objs ...runtime.Object) (*Executor, *fake.Clientset, *dynfake.FakeDynamicClient) {
	cs := fake.NewClientset(append([]runtime.Object{
		kpod("pg-0", "pg", "n1"), kpod("checkout-a", "checkout", "n2"), kdeploy("checkout", 3),
		&corev1.Node{ObjectMeta: metav1.ObjectMeta{Name: "n1"}}, &corev1.Node{ObjectMeta: metav1.ObjectMeta{Name: "n2"}},
	}, objs...)...)
	dyn := dynfake.NewSimpleDynamicClientWithCustomListKinds(runtime.NewScheme(), map[schema.GroupVersionResource]string{
		chaosGVR("PodChaos"): "PodChaosList", chaosGVR("NetworkChaos"): "NetworkChaosList",
	})
	return &Executor{Kube: &kube.Cluster{Namespace: kns, Client: cs, Dynamic: dyn}, ChaosMesh: true, Sim: "flashsale", Targets: kTargets}, cs, dyn
}

func chaosObjs(t *testing.T, dyn *dynfake.FakeDynamicClient, kind string) []unstructured.Unstructured {
	t.Helper()
	l, err := dyn.Resource(chaosGVR(kind)).Namespace(kns).List(context.Background(), metav1.ListOptions{})
	if err != nil {
		t.Fatal(err)
	}
	return l.Items
}

func TestK8sKillDeletesPods(t *testing.T) {
	x, cs, _ := kexec()
	out := x.Run(context.Background(), time.Now(), []Fault{{Role: "stock_store", Kind: "kill"}})
	if len(out) != 1 || out[0].Kind != "kill" || out[0].Error != "" {
		t.Fatalf("applied = %+v", out)
	}
	var grace *int64
	for _, a := range cs.Actions() {
		if d, ok := a.(ktesting.DeleteActionImpl); ok && d.Name == "pg-0" {
			grace = d.DeleteOptions.GracePeriodSeconds
		}
	}
	if grace == nil || *grace != 0 {
		t.Fatalf("grace = %v", grace)
	}
	if pods, _ := cs.CoreV1().Pods(kns).List(context.Background(), metav1.ListOptions{}); len(pods.Items) != 1 {
		t.Fatalf("pods left: %d", len(pods.Items))
	}
}

func TestK8sScaleRevertsToPrevious(t *testing.T) {
	x, cs, _ := kexec()
	one := uint32(1)
	get := func() int32 {
		d, _ := cs.AppsV1().Deployments(kns).Get(context.Background(), "checkout", metav1.GetOptions{})
		return *d.Spec.Replicas
	}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() {
		x.Run(ctx, time.Now(), []Fault{{Role: "checkout", Kind: "scale", Replicas: &one, DurationMS: 60000}})
		close(done)
	}()
	deadline := time.Now().Add(2 * time.Second)
	for get() != 1 && time.Now().Before(deadline) {
		time.Sleep(10 * time.Millisecond)
	}
	if get() != 1 {
		t.Fatalf("replicas = %d, want 1", get())
	}
	cancel() // a cancelled run reverts at once
	<-done
	if get() != 3 {
		t.Fatalf("replicas after revert = %d, want 3", get())
	}
}

func TestK8sCordonAndUncordon(t *testing.T) {
	x, cs, _ := kexec()
	node := func() *corev1.Node {
		n, _ := cs.CoreV1().Nodes().Get(context.Background(), "n1", metav1.GetOptions{})
		return n
	}
	revert, _, err := x.applyKube(context.Background(), Fault{Role: "stock_store", Kind: "cordon"})
	if err != nil || !node().Spec.Unschedulable {
		t.Fatalf("cordon: %v, unschedulable %v", err, node().Spec.Unschedulable)
	}
	if err := revert(context.Background()); err != nil || node().Spec.Unschedulable {
		t.Fatalf("uncordon: %v", err)
	}
}

func TestK8sDeployRedeploys(t *testing.T) {
	x, cs, _ := kexec()
	if _, _, err := x.applyKube(context.Background(), Fault{Role: "checkout", Kind: "deploy"}); err != nil {
		t.Fatal(err)
	}
	d, _ := cs.AppsV1().Deployments(kns).Get(context.Background(), "checkout", metav1.GetOptions{})
	if d.Spec.Template.Annotations["failcraft.dev/redeploy"] == "" {
		t.Fatalf("annotations = %v", d.Spec.Template.Annotations)
	}
}

func TestChaosMeshPauseCreatesPodChaos(t *testing.T) {
	x, _, dyn := kexec()
	revert, _, err := x.applyKube(context.Background(), Fault{Role: "stock_store", Kind: "pause", DurationMS: 5000})
	if err != nil {
		t.Fatal(err)
	}
	objs := chaosObjs(t, dyn, "PodChaos")
	if len(objs) != 1 {
		t.Fatalf("PodChaos = %d", len(objs))
	}
	spec := objs[0].Object["spec"].(map[string]any)
	sel := spec["selector"].(map[string]any)["labelSelectors"].(map[string]any)
	if spec["action"] != "pod-failure" || spec["mode"] != "all" || spec["duration"] != "5000ms" || sel[nameLabel] != "pg" ||
		objs[0].GetLabels()[simLabel] != "flashsale" {
		t.Fatalf("spec = %v labels %v", spec, objs[0].GetLabels())
	}
	if err := revert(context.Background()); err != nil || len(chaosObjs(t, dyn, "PodChaos")) != 0 {
		t.Fatalf("revert: %v", err)
	}
}

func TestChaosMeshLossAndPartition(t *testing.T) {
	x, _, dyn := kexec()
	if _, _, err := x.applyKube(context.Background(), Fault{Role: "stock_store", Kind: "loss", LossPct: 30, DurationMS: 1000}); err != nil {
		t.Fatal(err)
	}
	if _, _, err := x.applyKube(context.Background(), Fault{Role: "stock_store", Kind: "partition", DurationMS: 1000}); err != nil {
		t.Fatal(err)
	}
	var loss, part map[string]any
	for _, o := range chaosObjs(t, dyn, "NetworkChaos") {
		spec := o.Object["spec"].(map[string]any)
		if spec["action"] == "loss" {
			loss = spec
		} else {
			part = spec
		}
	}
	if loss == nil || loss["loss"].(map[string]any)["loss"] != "30" {
		t.Fatalf("loss = %v", loss)
	}
	target := part["target"].(map[string]any)["selector"].(map[string]any)["labelSelectors"].(map[string]any)
	if part["direction"] != "both" || target[nameLabel] != "checkout" {
		t.Fatalf("partition = %v", part)
	}
}

func TestValidateK8sKinds(t *testing.T) {
	six, big := uint32(6), uint32(101)
	for _, c := range []struct {
		f    Fault
		caps Capabilities
		want string
	}{
		{Fault{Role: "checkout", Kind: "scale", Replicas: &six, DurationMS: 1}, Capabilities{}, "needs --target k8s"},
		{Fault{Role: "stock_store", Kind: "pause", DurationMS: 1}, Capabilities{Kube: true}, "chaos_mesh"},
		{Fault{Role: "stock_store", Kind: "loss", LossPct: 0, DurationMS: 1}, Capabilities{Kube: true, ChaosMesh: true}, "loss_pct"},
		{Fault{Role: "stock_store", Kind: "loss", LossPct: 101, DurationMS: 1}, Capabilities{Kube: true, ChaosMesh: true}, "loss_pct"},
		{Fault{Role: "checkout", Kind: "scale", DurationMS: 1}, Capabilities{Kube: true}, "replicas"},
		{Fault{Role: "checkout", Kind: "scale", Replicas: &big, DurationMS: 1}, Capabilities{Kube: true}, "replicas"},
		{Fault{Role: "stock_store", Kind: "deploy"}, Capabilities{Kube: true}, "checkout only"},
	} {
		if err := Validate([]Fault{c.f}, kTargets, c.caps); err == nil || !strings.Contains(err.Error(), c.want) {
			t.Errorf("%+v: err = %v, want %q", c.f, err, c.want)
		}
	}
	good := []Fault{{Role: "checkout", Kind: "scale", Replicas: &six, DurationMS: 1}, {Role: "checkout", Kind: "deploy"},
		{Role: "stock_store", Kind: "partition", DurationMS: 1}}
	if err := Validate(good, kTargets, Capabilities{Kube: true, ChaosMesh: true}); err != nil {
		t.Fatal(err)
	}
}

func TestCleanupRemovesChaosObjects(t *testing.T) {
	x, cs, dyn := kexec()
	one := uint32(1)
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() {
		x.Run(ctx, time.Now(), []Fault{
			{Role: "checkout", Kind: "scale", Replicas: &one, DurationMS: 60000},
			{Role: "stock_store", Kind: "loss", LossPct: 5, DurationMS: 60000},
			{Role: "stock_store", Kind: "cordon", DurationMS: 60000},
		})
		close(done)
	}()
	time.Sleep(300 * time.Millisecond)
	cancel()
	<-done
	// The run reverted itself; Cleanup also copes with what a killed CLI leaves behind.
	if _, _, err := x.applyKube(context.Background(), Fault{Role: "stock_store", Kind: "pause", DurationMS: 1}); err != nil {
		t.Fatal(err)
	}
	if _, _, err := x.applyKube(context.Background(), Fault{Role: "checkout", Kind: "scale", Replicas: &one}); err != nil {
		t.Fatal(err)
	}
	if _, _, err := x.applyKube(context.Background(), Fault{Role: "stock_store", Kind: "cordon"}); err != nil {
		t.Fatal(err)
	}
	if err := x.Cleanup(context.Background()); err != nil {
		t.Fatal(err)
	}
	if n := len(chaosObjs(t, dyn, "PodChaos")) + len(chaosObjs(t, dyn, "NetworkChaos")); n != 0 {
		t.Fatalf("%d chaos objects left", n)
	}
	d, _ := cs.AppsV1().Deployments(kns).Get(context.Background(), "checkout", metav1.GetOptions{})
	n, _ := cs.CoreV1().Nodes().Get(context.Background(), "n1", metav1.GetOptions{})
	if *d.Spec.Replicas != 3 || n.Spec.Unschedulable {
		t.Fatalf("replicas %d, unschedulable %v", *d.Spec.Replicas, n.Spec.Unschedulable)
	}
}

func TestDesignChaosRunsOnTheTimeline(t *testing.T) {
	x, _, dyn := kexec()
	var c flashsale.ChaosSpec
	if err := json.Unmarshal([]byte(`{"id":"c","target":"stock_store","at_ms":0,"fault":{"kind":"loss","prob":0.25,"duration_ms":60000}}`), &c); err != nil {
		t.Fatal(err)
	}
	fs := FromChaos([]flashsale.ChaosSpec{c})
	if err := Validate(fs, kTargets, x.Caps()); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() { x.Run(ctx, time.Now(), fs); close(done) }()
	time.Sleep(200 * time.Millisecond)
	if n := len(chaosObjs(t, dyn, "NetworkChaos")); n != 1 {
		t.Fatalf("NetworkChaos = %d", n)
	}
	cancel()
	<-done
	if n := len(chaosObjs(t, dyn, "NetworkChaos")); n != 0 {
		t.Fatalf("%d left after the run", n)
	}
}

func TestFailoverDeletesPrimary(t *testing.T) {
	replica, primary := kpod("pg-1", "pg", "n1"), kpod("pg-2", "pg", "n2")
	replica.Labels["cnpg.io/cluster"], replica.Labels["cnpg.io/instanceRole"] = "pg", "replica"
	primary.Labels["cnpg.io/cluster"], primary.Labels["cnpg.io/instanceRole"] = "pg", "primary"
	x, cs, _ := kexec(replica, primary)
	x.Targets = map[string]Target{"stock_store": {Workloads: []string{"pg"}, CNPG: "pg"}}
	if err := Validate([]Fault{{Role: "stock_store", Kind: "failover"}}, x.Targets, Capabilities{}); err != nil { // on Docker it is Patroni
		t.Fatalf("on Docker: %v", err)
	}
	if err := Validate([]Fault{{Role: "stock_store", Kind: "failover"}}, x.Targets, x.Caps()); err != nil {
		t.Fatal(err)
	}
	out := x.Run(context.Background(), time.Now(), []Fault{{Role: "stock_store", Kind: "failover"}})
	if len(out) != 1 || out[0].Error != "" {
		t.Fatalf("applied %+v", out)
	}
	pods, _ := cs.CoreV1().Pods(kns).List(context.Background(), metav1.ListOptions{LabelSelector: "cnpg.io/instanceRole=primary"})
	if len(pods.Items) != 0 {
		t.Fatalf("primary still there: %d", len(pods.Items))
	}
	if _, err := cs.CoreV1().Pods(kns).Get(context.Background(), "pg-1", metav1.GetOptions{}); err != nil {
		t.Fatalf("the replica was deleted: %v", err)
	}
}
