package kube

import (
	"bytes"
	"context"
	"encoding/pem"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"

	"k8s.io/client-go/tools/clientcmd"
	clientcmdapi "k8s.io/client-go/tools/clientcmd/api"
)

const testCluster = "failcraft-x"

// fakeAPI is a TLS API server answering /version; count is the number of requests it saw.
func fakeAPI(t *testing.T) (ts *httptest.Server, count *atomic.Int64) {
	t.Helper()
	count = new(atomic.Int64)
	ts = httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		count.Add(1)
		if r.URL.Path != "/version" {
			http.NotFound(w, r)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		_, _ = fmt.Fprint(w, `{"major":"1","minor":"35","gitVersion":"v1.35.0"}`)
	}))
	t.Cleanup(ts.Close)
	return ts, count
}

// apiConfig is a kind-shaped kubeconfig trusting ts's certificate.
func apiConfig(t *testing.T, ts *httptest.Server) *clientcmdapi.Config {
	t.Helper()
	cfg := kindConfig(t, testCluster, ts.URL)
	cfg.Clusters[ContextName(testCluster)].CertificateAuthorityData =
		pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: ts.Certificate().Raw})
	return cfg
}

func serialize(t *testing.T, cfg *clientcmdapi.Config) []byte {
	t.Helper()
	data, err := clientcmd.Write(*cfg)
	if err != nil {
		t.Fatal(err)
	}
	return data
}

// writeKubeconfig writes cfg to <home>/kube/<testCluster>.kubeconfig with mode and returns home and the path.
func writeKubeconfig(t *testing.T, cfg *clientcmdapi.Config, mode os.FileMode) (home, path string) {
	t.Helper()
	t.Setenv("HOME", t.TempDir()) // never stat the real ~/.kube from a test
	home = t.TempDir()
	path = filepath.Join(home, "kube", testCluster+".kubeconfig")
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, serialize(t, cfg), mode); err != nil {
		t.Fatal(err)
	}
	if err := os.Chmod(path, mode); err != nil {
		t.Fatal(err)
	}
	return home, path
}

func liveOf(data []byte) LiveKubeconfig {
	return func(string) ([]byte, error) { return data, nil }
}

func TestOpenIgnoresAmbientKubeconfig(t *testing.T) {
	ts, count := fakeAPI(t)
	cfg := apiConfig(t, ts)
	home, _ := writeKubeconfig(t, cfg, 0o600)

	poisonCfg := kindConfig(t, "failcraft-x", "https://10.255.255.1")
	poisonCfg.Contexts["gke_corp_prod"] = poisonCfg.Contexts[ContextName("failcraft-x")]
	poisonCfg.CurrentContext = "gke_corp_prod"
	poisonBytes := serialize(t, poisonCfg)
	poison := filepath.Join(t.TempDir(), "poison")
	if err := os.WriteFile(poison, poisonBytes, 0o600); err != nil {
		t.Fatal(err)
	}
	t.Setenv("KUBECONFIG", poison)
	t.Setenv("HELM_KUBECONTEXT", "gke_corp_prod")

	c, err := Open(context.Background(), home, testCluster, "failcraft-flashsale", liveOf(serialize(t, cfg)))
	if err != nil {
		t.Fatal(err)
	}
	if c.REST.Host != ts.URL || c.APIBase != ts.URL {
		t.Fatalf("REST.Host = %q, APIBase = %q, want %q", c.REST.Host, c.APIBase, ts.URL)
	}
	if c.REST.QPS != 50 || c.REST.Burst != 100 {
		t.Fatalf("QPS/Burst = %v/%d, want 50/100", c.REST.QPS, c.REST.Burst)
	}
	if count.Load() == 0 {
		t.Fatal("Open did not reach the API server")
	}
	if c.Client == nil || c.Dynamic == nil || c.HTTP == nil || c.Name != testCluster || c.Namespace != "failcraft-flashsale" {
		t.Fatalf("incomplete cluster: %+v", c)
	}
	if v := os.Getenv("KUBECONFIG"); v != "" {
		t.Fatalf("KUBECONFIG = %q, want unset", v)
	}
	if v := os.Getenv("HELM_KUBECONTEXT"); v != "" {
		t.Fatalf("HELM_KUBECONTEXT = %q, want unset", v)
	}
	if got, err := os.ReadFile(poison); err != nil || !bytes.Equal(got, poisonBytes) { //nolint:gosec // test temp file
		t.Fatalf("poison kubeconfig changed (err %v)", err)
	}

	loader := c.RESTClientGetter().ToRawKubeConfigLoader()
	if ns, _, err := loader.Namespace(); err != nil || ns != "failcraft-flashsale" {
		t.Fatalf("getter namespace = %q, %v", ns, err)
	}
	raw, err := loader.RawConfig()
	if err != nil || raw.CurrentContext != ContextName(testCluster) || len(raw.Contexts) != 1 {
		t.Fatalf("getter raw config = %+v, %v", raw, err)
	}
	rc, err := c.RESTClientGetter().ToRESTConfig()
	if err != nil || rc.Host != ts.URL {
		t.Fatalf("getter REST config host = %v, %v", rc, err)
	}
}

func TestOpenRefusesTamperedFile(t *testing.T) {
	ts, count := fakeAPI(t)
	good := apiConfig(t, ts)
	tampered := apiConfig(t, ts)
	tampered.Clusters[ContextName(testCluster)].Server = "https://10.0.0.1"
	home, _ := writeKubeconfig(t, tampered, 0o600)

	_, err := Open(context.Background(), home, testCluster, "ns", liveOf(serialize(t, good)))
	if !errors.Is(err, ErrRefused) {
		t.Fatalf("err = %v, want ErrRefused", err)
	}
	if n := count.Load(); n != 0 {
		t.Fatalf("API server saw %d requests, want 0", n)
	}
}

func TestOpenRefusesLoopbackImpostor(t *testing.T) {
	ts, count := fakeAPI(t)
	cfg := apiConfig(t, ts)
	home, _ := writeKubeconfig(t, cfg, 0o600)

	live := apiConfig(t, ts)
	live.Clusters[ContextName(testCluster)].Server = "https://127.0.0.1:1"
	_, err := Open(context.Background(), home, testCluster, "ns", liveOf(serialize(t, live)))
	if !errors.Is(err, ErrRefused) || !strings.Contains(err.Error(), "does not match") {
		t.Fatalf("server mismatch: err = %v, want ErrRefused \"does not match\"", err)
	}

	otherCA := kindConfig(t, testCluster, ts.URL) // same server, different CA
	_, err = Open(context.Background(), home, testCluster, "ns", liveOf(serialize(t, otherCA)))
	if !errors.Is(err, ErrRefused) || !strings.Contains(err.Error(), "does not match") {
		t.Fatalf("CA mismatch: err = %v, want ErrRefused \"does not match\"", err)
	}
	if n := count.Load(); n != 0 {
		t.Fatalf("API server saw %d requests, want 0", n)
	}
}

func TestOpenRefusesMissingCluster(t *testing.T) {
	ts, count := fakeAPI(t)
	home, _ := writeKubeconfig(t, apiConfig(t, ts), 0o600)
	live := func(string) ([]byte, error) { return nil, errors.New("no kind cluster named failcraft-x") }

	_, err := Open(context.Background(), home, testCluster, "ns", live)
	if !errors.Is(err, ErrRefused) {
		t.Fatalf("err = %v, want ErrRefused", err)
	}
	if n := count.Load(); n != 0 {
		t.Fatalf("API server saw %d requests, want 0", n)
	}
}

func TestOpenTightensMode(t *testing.T) {
	ts, _ := fakeAPI(t)
	cfg := apiConfig(t, ts)
	home, path := writeKubeconfig(t, cfg, 0o644)

	if _, err := Open(context.Background(), home, testCluster, "ns", liveOf(serialize(t, cfg))); err != nil {
		t.Fatal(err)
	}
	st, err := os.Stat(path)
	if err != nil {
		t.Fatal(err)
	}
	if st.Mode().Perm() != 0o600 {
		t.Fatalf("mode = %o, want 600", st.Mode().Perm())
	}
}
