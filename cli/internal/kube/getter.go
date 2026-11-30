package kube

import (
	"k8s.io/apimachinery/pkg/api/meta"
	"k8s.io/cli-runtime/pkg/genericclioptions"
	"k8s.io/client-go/discovery"
	"k8s.io/client-go/discovery/cached/memory"
	"k8s.io/client-go/rest"
	"k8s.io/client-go/restmapper"
	"k8s.io/client-go/tools/clientcmd"
	clientcmdapi "k8s.io/client-go/tools/clientcmd/api"
)

// RESTClientGetter hands Helm the cluster's in-memory config: no kubeconfig file, no environment.
func (c *Cluster) RESTClientGetter() genericclioptions.RESTClientGetter { return getter{c} }

type getter struct{ c *Cluster }

func (g getter) ToRESTConfig() (*rest.Config, error) { return rest.CopyConfig(g.c.REST), nil }

func (g getter) ToDiscoveryClient() (discovery.CachedDiscoveryInterface, error) {
	dc, err := discovery.NewDiscoveryClientForConfig(rest.CopyConfig(g.c.REST))
	if err != nil {
		return nil, err
	}
	return memory.NewMemCacheClient(dc), nil
}

func (g getter) ToRESTMapper() (meta.RESTMapper, error) {
	dc, err := g.ToDiscoveryClient()
	if err != nil {
		return nil, err
	}
	return restmapper.NewDeferredDiscoveryRESTMapper(dc), nil
}

// ToRawKubeConfigLoader uses a nil loader: the in-memory config only, never $KUBECONFIG or ~/.kube.
func (g getter) ToRawKubeConfigLoader() clientcmd.ClientConfig {
	overrides := &clientcmd.ConfigOverrides{Context: clientcmdapi.Context{Namespace: g.c.Namespace}}
	return clientcmd.NewNonInteractiveClientConfig(g.c.raw, ContextName(g.c.Name), overrides, nil)
}
