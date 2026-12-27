// Package kube is the only package that builds a Kubernetes client. It talks to failcraft's own kind
// cluster through <FAILCRAFT_HOME>/kube/<cluster>.kubeconfig and refuses every other context.
package kube

import (
	"errors"
	"fmt"
	"net"
	"net/url"
	"regexp"

	clientcmdapi "k8s.io/client-go/tools/clientcmd/api"
)

// Prefix starts every cluster name failcraft manages.
const Prefix = "failcraft-"

// ErrRefused is wrapped by every guard error; callers map it to exit 2.
var ErrRefused = errors.New("refused")

var nameRE = regexp.MustCompile(`^failcraft-[a-z0-9]([a-z0-9-]{0,30}[a-z0-9])?$`)

type refusal struct{ msg string }

func (r *refusal) Error() string        { return r.msg }
func (r *refusal) Is(target error) bool { return target == ErrRefused }

func refuse(format string, a ...any) error { return &refusal{fmt.Sprintf(format, a...)} }

// ValidateName refuses any cluster name that is not one of failcraft's own.
func ValidateName(cluster string) error {
	if !nameRE.MatchString(cluster) {
		return refuse("refusing cluster name %q: failcraft only manages kind clusters named %s<lowercase letters, digits and ->, at most 42 characters", cluster, Prefix)
	}
	return nil
}

// ContextName is kind's context name for cluster.
func ContextName(cluster string) string { return "kind-" + cluster }

// Check accepts only a kubeconfig that kind wrote for cluster: one loopback https context, client-certificate auth.
func Check(cfg *clientcmdapi.Config, cluster string) error {
	return check(cfg, cluster, "<FAILCRAFT_HOME>/kube/"+cluster+".kubeconfig")
}

func check(cfg *clientcmdapi.Config, cluster, path string) error {
	want := ContextName(cluster)
	name := cfg.CurrentContext
	if name == "" {
		name = want
	}
	no := func(format string, a ...any) error {
		return refuse("refusing Kubernetes context %q: failcraft only uses its own kind cluster (%s*) through %s: %s",
			name, Prefix, path, fmt.Sprintf(format, a...))
	}
	if err := ValidateName(cluster); err != nil {
		return no("%v", err)
	}
	if len(cfg.Contexts) != 1 || len(cfg.Clusters) != 1 || len(cfg.AuthInfos) != 1 {
		return no("the kubeconfig must hold exactly one context, cluster and user (found %d, %d, %d)",
			len(cfg.Contexts), len(cfg.Clusters), len(cfg.AuthInfos))
	}
	if cfg.CurrentContext != want {
		return no("current-context is %q, want %q", cfg.CurrentContext, want)
	}
	kctx := cfg.Contexts[want]
	if kctx == nil {
		return no("context %q is missing", want)
	}
	cl := cfg.Clusters[kctx.Cluster]
	if cl == nil {
		return no("context %q names no cluster entry %q", want, kctx.Cluster)
	}
	user := cfg.AuthInfos[kctx.AuthInfo]
	if user == nil {
		return no("context %q names no user entry %q", want, kctx.AuthInfo)
	}

	u, err := url.Parse(cl.Server)
	if err != nil {
		return no("server %q does not parse: %v", cl.Server, err)
	}
	if u.Scheme != "https" {
		return no("server %q is not https", cl.Server)
	}
	if h := u.Hostname(); h != "localhost" && !isLoopbackIP(h) {
		return no("server %q is not a loopback address (127.0.0.1, localhost or ::1)", cl.Server)
	}
	switch {
	case cl.InsecureSkipTLSVerify:
		return no("insecure-skip-tls-verify is set")
	case cl.ProxyURL != "":
		return no("proxy-url is set")
	case cl.TLSServerName != "":
		return no("tls-server-name is set")
	case len(cl.CertificateAuthorityData) == 0:
		return no("the cluster has no certificate-authority-data")
	}

	switch {
	case user.Exec != nil:
		return no("the user runs an exec credential plugin")
	case user.AuthProvider != nil:
		return no("the user has an auth-provider")
	case user.Token != "" || user.TokenFile != "":
		return no("the user has a bearer token")
	case user.Username != "" || user.Password != "":
		return no("the user has basic auth")
	case user.Impersonate != "" || user.ImpersonateUID != "" || len(user.ImpersonateGroups) > 0 || len(user.ImpersonateUserExtra) > 0:
		return no("the user impersonates another identity")
	case len(user.ClientCertificateData) == 0 || len(user.ClientKeyData) == 0:
		return no("the user has no client certificate and key data")
	}
	return nil
}

func isLoopbackIP(h string) bool {
	ip := net.ParseIP(h)
	return ip != nil && (ip.Equal(net.IPv4(127, 0, 0, 1)) || ip.Equal(net.IPv6loopback))
}
