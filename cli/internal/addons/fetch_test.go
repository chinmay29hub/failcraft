package addons

import (
	"archive/tar"
	"bytes"
	"compress/gzip"
	"context"
	"io"
	"log"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/google/go-containerregistry/pkg/name"
	"github.com/google/go-containerregistry/pkg/registry"
	"github.com/google/go-containerregistry/pkg/v1/empty"
	"github.com/google/go-containerregistry/pkg/v1/mutate"
	"github.com/google/go-containerregistry/pkg/v1/remote"
	"github.com/google/go-containerregistry/pkg/v1/static"
	"github.com/google/go-containerregistry/pkg/v1/types"
)

// chartTgz builds a packaged chart "x" 0.1.0 with one ConfigMap template.
func chartTgz(t *testing.T) []byte {
	t.Helper()
	var buf bytes.Buffer
	gz := gzip.NewWriter(&buf)
	tw := tar.NewWriter(gz)
	for _, f := range []struct{ name, data string }{
		{"x/Chart.yaml", "apiVersion: v2\nname: x\nversion: 0.1.0\n"},
		{"x/values.yaml", "k: v\n"},
		{"x/templates/cm.yaml", "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: x\ndata:\n  k: {{ .Values.k | quote }}\n"},
	} {
		if err := tw.WriteHeader(&tar.Header{Name: f.name, Mode: 0o644, Size: int64(len(f.data))}); err != nil {
			t.Fatal(err)
		}
		if _, err := tw.Write([]byte(f.data)); err != nil {
			t.Fatal(err)
		}
	}
	if err := tw.Close(); err != nil {
		t.Fatal(err)
	}
	if err := gz.Close(); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes()
}

func TestFetchVerifiesDigest(t *testing.T) {
	tgz := chartTgz(t)
	srv := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { _, _ = w.Write(tgz) }))
	ctx := context.Background()
	dir := filepath.Join(t.TempDir(), "charts")
	a := Addon{Name: "x", Chart: "x", Version: "0.1.0", Source: srv.URL + "/x-0.1.0.tgz", SHA256: Sum(tgz)}

	ch, err := Fetch(ctx, dir, a, srv.Client())
	if err != nil {
		t.Fatal(err)
	}
	if ch.Name() != "x" {
		t.Fatalf("chart name = %q, want x", ch.Name())
	}
	st, err := os.Stat(filepath.Join(dir, a.SHA256+".tgz"))
	if err != nil {
		t.Fatal(err)
	}
	if st.Mode().Perm() != 0o600 {
		t.Fatalf("cache file mode = %v, want 0600", st.Mode().Perm())
	}

	srv.Close()
	if ch, err := Fetch(ctx, dir, a, srv.Client()); err != nil || ch.Name() != "x" {
		t.Fatalf("Fetch from cache with the server closed = (%v, %v)", ch, err)
	}

	// A tampered cache file is removed and refused.
	if err := os.WriteFile(filepath.Join(dir, a.SHA256+".tgz"), []byte("tampered"), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := Fetch(ctx, dir, a, srv.Client()); err == nil || !strings.Contains(err.Error(), "sha256 mismatch") {
		t.Fatalf("Fetch of a tampered cache file = %v, want sha256 mismatch", err)
	}
	if _, err := os.Stat(filepath.Join(dir, a.SHA256+".tgz")); !os.IsNotExist(err) {
		t.Fatalf("tampered cache file still present: %v", err)
	}

	// A wrong pin downloads, refuses and caches nothing.
	srv2 := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { _, _ = w.Write(tgz) }))
	defer srv2.Close()
	bad := a
	bad.Source = srv2.URL + "/x-0.1.0.tgz"
	bad.SHA256 = strings.Repeat("0", 64)
	dir2 := t.TempDir()
	if _, err := Fetch(ctx, dir2, bad, srv2.Client()); err == nil || !strings.Contains(err.Error(), "chart x: sha256 mismatch") {
		t.Fatalf("Fetch with a wrong sha256 = %v, want sha256 mismatch", err)
	}
	if ents, _ := os.ReadDir(dir2); len(ents) != 0 {
		t.Fatalf("cache dir after a mismatch holds %v", ents)
	}
}

func TestFetchRefusesPlainHTTP(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(http.ResponseWriter, *http.Request) { t.Error("plain HTTP was fetched") }))
	defer srv.Close()
	a := Addon{Name: "x", Source: srv.URL + "/x-0.1.0.tgz", SHA256: strings.Repeat("0", 64)}
	if _, err := Fetch(context.Background(), t.TempDir(), a, srv.Client()); err == nil || !strings.Contains(err.Error(), "https") {
		t.Fatalf("Fetch over http = %v, want an https error", err)
	}
}

func TestFetchSizeLimit(t *testing.T) {
	chunk := make([]byte, 1<<20)
	srv := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		for range 51 {
			if _, err := w.Write(chunk); err != nil {
				return
			}
		}
	}))
	defer srv.Close()
	a := Addon{Name: "x", Source: srv.URL + "/x-0.1.0.tgz", SHA256: strings.Repeat("0", 64)}
	if _, err := Fetch(context.Background(), t.TempDir(), a, srv.Client()); err == nil || !strings.Contains(err.Error(), "larger than") {
		t.Fatalf("Fetch of 51 MiB = %v, want larger than", err)
	}
}

func TestFetchOCI(t *testing.T) {
	srv := httptest.NewServer(registry.New(registry.Logger(log.New(io.Discard, "", 0))))
	defer srv.Close()
	host := strings.TrimPrefix(srv.URL, "http://")
	tgz := chartTgz(t)

	img := mutate.MediaType(empty.Image, types.OCIManifestSchema1)
	img = mutate.ConfigMediaType(img, "application/vnd.cncf.helm.config.v1+json")
	img, err := mutate.Append(img, mutate.Addendum{Layer: static.NewLayer(tgz, ChartLayer), MediaType: ChartLayer})
	if err != nil {
		t.Fatal(err)
	}
	tag, err := name.ParseReference(host + "/charts/x:0.1.0")
	if err != nil {
		t.Fatal(err)
	}
	if err := remote.Write(tag, img); err != nil {
		t.Fatal(err)
	}
	digest, err := img.Digest()
	if err != nil {
		t.Fatal(err)
	}

	a := Addon{Name: "x", Chart: "x", Version: "0.1.0", Source: "oci://" + host + "/charts/x@" + digest.String(), SHA256: Sum(tgz)}
	ch, err := Fetch(context.Background(), t.TempDir(), a, nil)
	if err != nil {
		t.Fatal(err)
	}
	if ch.Name() != "x" {
		t.Fatalf("chart name = %q, want x", ch.Name())
	}

	a.Source = "oci://" + host + "/charts/x:0.1.0"
	if _, err := Fetch(context.Background(), t.TempDir(), a, nil); err == nil || !strings.Contains(err.Error(), "digest") {
		t.Fatalf("Fetch of an OCI tag = %v, want a digest error", err)
	}
}
