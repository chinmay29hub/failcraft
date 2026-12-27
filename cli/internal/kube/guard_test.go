package kube

import (
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/pem"
	"errors"
	"math/big"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	clientcmdapi "k8s.io/client-go/tools/clientcmd/api"
)

// selfSigned returns a PEM certificate and key pair that tls.X509KeyPair accepts.
func selfSigned(t *testing.T) (certPEM, keyPEM []byte) {
	t.Helper()
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	tmpl := &x509.Certificate{
		SerialNumber: big.NewInt(1),
		Subject:      pkix.Name{CommonName: "kubernetes-admin"},
		NotBefore:    time.Now().Add(-time.Hour),
		NotAfter:     time.Now().Add(time.Hour),
		ExtKeyUsage:  []x509.ExtKeyUsage{x509.ExtKeyUsageClientAuth},
	}
	der, err := x509.CreateCertificate(rand.Reader, tmpl, tmpl, &key.PublicKey, key)
	if err != nil {
		t.Fatal(err)
	}
	keyDER, err := x509.MarshalECPrivateKey(key)
	if err != nil {
		t.Fatal(err)
	}
	return pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: der}),
		pem.EncodeToMemory(&pem.Block{Type: "EC PRIVATE KEY", Bytes: keyDER})
}

// kindConfig builds a valid kind-shaped kubeconfig for cluster name, pointing at server.
func kindConfig(t *testing.T, name, server string) *clientcmdapi.Config {
	t.Helper()
	certPEM, keyPEM := selfSigned(t)
	ctx := ContextName(name)
	cfg := clientcmdapi.NewConfig()
	cfg.Clusters[ctx] = &clientcmdapi.Cluster{Server: server, CertificateAuthorityData: certPEM}
	cfg.AuthInfos[ctx] = &clientcmdapi.AuthInfo{ClientCertificateData: certPEM, ClientKeyData: keyPEM}
	cfg.Contexts[ctx] = &clientcmdapi.Context{Cluster: ctx, AuthInfo: ctx}
	cfg.CurrentContext = ctx
	return cfg
}

func TestValidateName(t *testing.T) {
	for _, ok := range []string{"failcraft-flashsale", "failcraft-it-a1b2c3", "failcraft-" + strings.Repeat("a", 32)} {
		if err := ValidateName(ok); err != nil {
			t.Errorf("ValidateName(%q) = %v, want nil", ok, err)
		}
	}
	bad := []string{"kind", "dev", "failcraft", "failcraft-", "failcraft-Flash", "failcraft-x-", "gke_corp_prod",
		"failcraft-" + strings.Repeat("a", 33), "failcraft-../x"}
	for _, name := range bad {
		if err := ValidateName(name); !errors.Is(err, ErrRefused) {
			t.Errorf("ValidateName(%q) = %v, want ErrRefused", name, err)
		}
	}
}

func TestKubeconfigPathIsUnderHome(t *testing.T) {
	t.Setenv("HOME", t.TempDir())
	home := t.TempDir()
	got, err := KubeconfigPath(home, "failcraft-x")
	if err != nil {
		t.Fatal(err)
	}
	if want := filepath.Join(home, "kube", "failcraft-x.kubeconfig"); got != want {
		t.Fatalf("path = %q, want %q", got, want)
	}
	st, err := os.Stat(filepath.Join(home, "kube"))
	if err != nil {
		t.Fatal(err)
	}
	if st.Mode().Perm() != 0o700 {
		t.Fatalf("dir mode = %o, want 700", st.Mode().Perm())
	}
	if _, err := KubeconfigPath(home, "dev"); !errors.Is(err, ErrRefused) {
		t.Fatalf("foreign name: err = %v, want ErrRefused", err)
	}
}

func TestKubeconfigPathRefusesDotKube(t *testing.T) {
	tmp := t.TempDir()
	t.Setenv("HOME", tmp)

	// Directly under $HOME/.kube: refused before anything is created there.
	_, err := KubeconfigPath(filepath.Join(tmp, ".kube", "fc"), "failcraft-x")
	if !errors.Is(err, ErrRefused) || !strings.Contains(err.Error(), ".kube") {
		t.Fatalf("err = %v, want ErrRefused mentioning .kube", err)
	}
	if _, statErr := os.Lstat(filepath.Join(tmp, ".kube")); !os.IsNotExist(statErr) {
		t.Fatalf("$HOME/.kube was created: %v", statErr)
	}

	// Through a symlink that resolves into $HOME/.kube.
	if err := os.MkdirAll(filepath.Join(tmp, ".kube"), 0o700); err != nil {
		t.Fatal(err)
	}
	link := filepath.Join(tmp, "innocent")
	if err := os.Symlink(filepath.Join(tmp, ".kube"), link); err != nil {
		t.Fatal(err)
	}
	if _, err := KubeconfigPath(link, "failcraft-x"); !errors.Is(err, ErrRefused) || !strings.Contains(err.Error(), ".kube") {
		t.Fatalf("symlinked home: err = %v, want ErrRefused mentioning .kube", err)
	}

	// A kubeconfig file that is itself a symlink.
	home := t.TempDir()
	if err := os.MkdirAll(filepath.Join(home, "kube"), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(filepath.Join(tmp, ".kube", "config"), filepath.Join(home, "kube", "failcraft-x.kubeconfig")); err != nil {
		t.Fatal(err)
	}
	if _, err := KubeconfigPath(home, "failcraft-x"); !errors.Is(err, ErrRefused) || !strings.Contains(err.Error(), "symlink") {
		t.Fatalf("symlinked file: err = %v, want ErrRefused mentioning symlink", err)
	}
}

func TestCheckAcceptsKindConfig(t *testing.T) {
	for _, server := range []string{"https://127.0.0.1:6443", "https://localhost:6443", "https://[::1]:6443"} {
		if err := Check(kindConfig(t, "failcraft-x", server), "failcraft-x"); err != nil {
			t.Errorf("%s: %v", server, err)
		}
	}
}

func TestCheckRefuses(t *testing.T) {
	const name = "failcraft-x"
	ctx := ContextName(name)
	cases := []struct {
		desc, cluster, reason string
		edit                  func(*clientcmdapi.Config)
	}{
		{"second context", name, "exactly one context", func(c *clientcmdapi.Config) {
			c.Contexts["gke_corp_prod"] = &clientcmdapi.Context{Cluster: ctx, AuthInfo: ctx}
		}},
		{"current-context", name, "kind-failcraft-x", func(c *clientcmdapi.Config) { c.CurrentContext = "kind-dev" }},
		{"foreign cluster name", "kind", "failcraft-", nil},
		{"public server", name, "loopback", func(c *clientcmdapi.Config) { c.Clusters[ctx].Server = "https://34.1.2.3:443" }},
		{"docker desktop", name, "loopback", func(c *clientcmdapi.Config) {
			c.Clusters[ctx].Server = "https://kubernetes.docker.internal:6443"
		}},
		{"plain http", name, "https", func(c *clientcmdapi.Config) { c.Clusters[ctx].Server = "http://127.0.0.1:6443" }},
		{"insecure", name, "insecure-skip-tls-verify", func(c *clientcmdapi.Config) { c.Clusters[ctx].InsecureSkipTLSVerify = true }},
		{"proxy", name, "proxy-url", func(c *clientcmdapi.Config) { c.Clusters[ctx].ProxyURL = "socks5://127.0.0.1:1080" }},
		{"tls server name", name, "tls-server-name", func(c *clientcmdapi.Config) { c.Clusters[ctx].TLSServerName = "gke.internal" }},
		{"no CA", name, "certificate-authority-data", func(c *clientcmdapi.Config) { c.Clusters[ctx].CertificateAuthorityData = nil }},
		{"missing cluster entry", name, "no cluster", func(c *clientcmdapi.Config) { c.Contexts[ctx].Cluster = "other" }},
		{"exec", name, "exec", func(c *clientcmdapi.Config) {
			c.AuthInfos[ctx].Exec = &clientcmdapi.ExecConfig{Command: "gke-gcloud-auth-plugin"}
		}},
		{"auth provider", name, "auth-provider", func(c *clientcmdapi.Config) {
			c.AuthInfos[ctx].AuthProvider = &clientcmdapi.AuthProviderConfig{Name: "gcp"}
		}},
		{"token", name, "token", func(c *clientcmdapi.Config) { c.AuthInfos[ctx].Token = "ya29.secret" }},
		{"token file", name, "token", func(c *clientcmdapi.Config) { c.AuthInfos[ctx].TokenFile = "/tmp/token" }},
		{"basic", name, "basic", func(c *clientcmdapi.Config) { c.AuthInfos[ctx].Username = "admin" }},
		{"impersonate", name, "impersonat", func(c *clientcmdapi.Config) { c.AuthInfos[ctx].Impersonate = "system:admin" }},
		{"impersonate groups", name, "impersonat", func(c *clientcmdapi.Config) {
			c.AuthInfos[ctx].ImpersonateGroups = []string{"system:masters"}
		}},
		{"no client cert", name, "client certificate", func(c *clientcmdapi.Config) { c.AuthInfos[ctx].ClientCertificateData = nil }},
	}
	for _, tc := range cases {
		t.Run(tc.desc, func(t *testing.T) {
			cfg := kindConfig(t, tc.cluster, "https://127.0.0.1:6443")
			if tc.edit != nil {
				tc.edit(cfg)
			}
			err := Check(cfg, tc.cluster)
			if !errors.Is(err, ErrRefused) {
				t.Fatalf("err = %v, want ErrRefused", err)
			}
			if !strings.Contains(err.Error(), tc.reason) {
				t.Fatalf("err = %q, want it to contain %q", err, tc.reason)
			}
			if !strings.HasPrefix(err.Error(), "refusing Kubernetes context ") {
				t.Fatalf("err = %q, want the refusal template", err)
			}
		})
	}
}
