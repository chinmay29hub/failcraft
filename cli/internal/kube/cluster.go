package kube

import (
	"bytes"
	"context"
	"fmt"
	"net/http"
	"os"
	"time"

	"k8s.io/client-go/dynamic"
	"k8s.io/client-go/kubernetes"
	"k8s.io/client-go/rest"
	"k8s.io/client-go/tools/clientcmd"
	clientcmdapi "k8s.io/client-go/tools/clientcmd/api"
)

// LiveKubeconfig returns kind's own view of the cluster, read from its node container.
type LiveKubeconfig func(cluster string) ([]byte, error)

// Cluster is an open connection to failcraft's kind cluster, scoped to one namespace.
type Cluster struct {
	Name, Namespace, Kubeconfig string
	REST                        *rest.Config
	Client                      kubernetes.Interface
	Dynamic                     dynamic.Interface
	HTTP                        *http.Client // client-cert auth to the API server
	APIBase                     string       // REST.Host, e.g. "https://127.0.0.1:53123"

	raw clientcmdapi.Config
}

// Open is the only way to get a Kubernetes client. It reads <home>/kube/<cluster>.kubeconfig, checks it, compares
// it with kind's live view of the cluster, and only then contacts the API server.
func Open(ctx context.Context, home, cluster, namespace string, live LiveKubeconfig) (*Cluster, error) {
	Isolate()
	if err := ValidateName(cluster); err != nil {
		return nil, err
	}
	path, err := KubeconfigPath(home, cluster)
	if err != nil {
		return nil, err
	}
	data, err := os.ReadFile(path) //nolint:gosec // our own kubeconfig, checked by KubeconfigPath
	if err != nil {
		return nil, fmt.Errorf("read the kubeconfig of %s (run `failcraft up --target k8s`): %w", cluster, err)
	}
	if err := os.Chmod(path, 0o600); err != nil {
		return nil, err
	}
	cfg, err := clientcmd.Load(data)
	if err != nil {
		return nil, fmt.Errorf("parse %s: %w", path, err)
	}
	if err := check(cfg, cluster, path); err != nil {
		return nil, err
	}
	liveData, err := live(cluster)
	if err != nil {
		return nil, refuse("refusing %s: cannot read the kind cluster %q: %v", path, cluster, err)
	}
	if err := sameCluster(cfg, liveData, cluster); err != nil {
		return nil, refuse("refusing %s: it does not match the kind cluster %q: %v", path, cluster, err)
	}

	restCfg, err := clientcmd.NewNonInteractiveClientConfig(*cfg, ContextName(cluster), &clientcmd.ConfigOverrides{}, nil).ClientConfig()
	if err != nil {
		return nil, err
	}
	restCfg.QPS, restCfg.Burst = 50, 100
	client, err := kubernetes.NewForConfig(restCfg)
	if err != nil {
		return nil, err
	}
	dyn, err := dynamic.NewForConfig(restCfg)
	if err != nil {
		return nil, err
	}
	httpClient, err := rest.HTTPClientFor(restCfg)
	if err != nil {
		return nil, err
	}
	vctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	// Discovery().ServerVersion() without a context; same request, bounded.
	if err := client.Discovery().RESTClient().Get().AbsPath("/version").Do(vctx).Error(); err != nil {
		return nil, fmt.Errorf("reach the API server of %s at %s: %w", cluster, restCfg.Host, err)
	}
	return &Cluster{
		Name: cluster, Namespace: namespace, Kubeconfig: path,
		REST: restCfg, Client: client, Dynamic: dyn, HTTP: httpClient, APIBase: restCfg.Host,
		raw: *cfg,
	}, nil
}

// sameCluster compares the file's server and CA with kind's live kubeconfig for cluster.
func sameCluster(cfg *clientcmdapi.Config, liveData []byte, cluster string) error {
	liveCfg, err := clientcmd.Load(liveData)
	if err != nil {
		return err
	}
	name := ContextName(cluster)
	want, got := clusterOf(liveCfg, name), clusterOf(cfg, name)
	switch {
	case want == nil:
		return fmt.Errorf("kind has no context %q", name)
	case got.Server != want.Server:
		return fmt.Errorf("server %s, kind says %s", got.Server, want.Server)
	case !bytes.Equal(got.CertificateAuthorityData, want.CertificateAuthorityData):
		return fmt.Errorf("the certificate authority differs")
	}
	return nil
}

func clusterOf(cfg *clientcmdapi.Config, context string) *clientcmdapi.Cluster {
	if c := cfg.Contexts[context]; c != nil {
		return cfg.Clusters[c.Cluster]
	}
	return nil
}

// PodProxyURL is the API-server proxy URL of pod's port.
func (c *Cluster) PodProxyURL(pod string, port int) string {
	return fmt.Sprintf("%s/api/v1/namespaces/%s/pods/%s:%d/proxy", c.APIBase, c.Namespace, pod, port)
}

// ServiceProxyURL is the API-server proxy URL of svc's port.
func (c *Cluster) ServiceProxyURL(svc string, port int) string {
	return fmt.Sprintf("%s/api/v1/namespaces/%s/services/%s:%d/proxy", c.APIBase, c.Namespace, svc, port)
}
