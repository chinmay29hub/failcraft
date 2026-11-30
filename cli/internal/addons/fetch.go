package addons

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"regexp"
	"strings"

	"github.com/google/go-containerregistry/pkg/name"
	"github.com/google/go-containerregistry/pkg/v1/remote"
	chart "helm.sh/helm/v4/pkg/chart/v2"
	"helm.sh/helm/v4/pkg/chart/v2/loader"
)

// MaxChartBytes caps a chart download.
const MaxChartBytes = 50 << 20

// ChartLayer is the OCI media type of a packaged Helm chart.
const ChartLayer = "application/vnd.cncf.helm.chart.content.v1.tar+gzip"

var sha256RE = regexp.MustCompile(`^[0-9a-f]{64}$`)

// Fetch returns the add-on's chart, verified against its pinned sha256. The verified .tgz is cached at
// <cacheDir>/<sha256>.tgz and re-verified on every read. OCI pulls are anonymous (ruling P8-3); hc may be nil.
func Fetch(ctx context.Context, cacheDir string, a Addon, hc *http.Client) (*chart.Chart, error) {
	if !sha256RE.MatchString(a.SHA256) {
		return nil, fmt.Errorf("chart %s: sha256 %q is not pinned", a.Name, a.SHA256)
	}
	path := filepath.Join(cacheDir, a.SHA256+".tgz")
	data, err := os.ReadFile(path) //nolint:gosec // our cache, named by a validated digest
	switch {
	case err == nil:
		if Sum(data) != a.SHA256 {
			_ = os.Remove(path)
			return nil, fmt.Errorf("chart %s: sha256 mismatch in the cache (removed %s)", a.Name, path)
		}
	case errors.Is(err, os.ErrNotExist):
		if data, err = download(ctx, a.Source, hc); err != nil {
			return nil, fmt.Errorf("chart %s: %w", a.Name, err)
		}
		if got := Sum(data); got != a.SHA256 {
			return nil, fmt.Errorf("chart %s: sha256 mismatch: %s has %s, pinned %s", a.Name, a.Source, got, a.SHA256)
		}
		if err := writeCache(cacheDir, path, data); err != nil {
			return nil, fmt.Errorf("chart %s: cache: %w", a.Name, err)
		}
	default:
		return nil, err
	}
	ch, err := loader.LoadArchive(bytes.NewReader(data))
	if err != nil {
		return nil, fmt.Errorf("chart %s: %w", a.Name, err)
	}
	return ch, nil
}

// Sum is the hex sha256 of b.
func Sum(b []byte) string {
	s := sha256.Sum256(b)
	return hex.EncodeToString(s[:])
}

func writeCache(dir, path string, data []byte) error {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return err
	}
	f, err := os.CreateTemp(dir, ".chart-*") // 0600
	if err != nil {
		return err
	}
	_, werr := f.Write(data)
	if cerr := f.Close(); werr == nil {
		werr = cerr
	}
	if werr == nil {
		werr = os.Rename(f.Name(), path)
	}
	if werr != nil {
		_ = os.Remove(f.Name())
	}
	return werr
}

func download(ctx context.Context, source string, hc *http.Client) ([]byte, error) {
	switch {
	case strings.HasPrefix(source, "https://"):
		return GetHTTPS(ctx, source, hc, MaxChartBytes)
	case strings.HasPrefix(source, "oci://"):
		return pullOCI(ctx, strings.TrimPrefix(source, "oci://"), hc)
	default:
		return nil, fmt.Errorf("source %q: only https:// and oci:// sources are allowed", source)
	}
}

// GetHTTPS downloads an https URL, refusing a body larger than limit bytes.
func GetHTTPS(ctx context.Context, url string, hc *http.Client, limit int64) ([]byte, error) {
	if !strings.HasPrefix(url, "https://") {
		return nil, fmt.Errorf("%s: only https URLs are allowed", url)
	}
	if hc == nil {
		hc = http.DefaultClient
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, url, nil)
	if err != nil {
		return nil, err
	}
	resp, err := hc.Do(req) //nolint:gosec // https only; integrity comes from the pinned sha256
	if err != nil {
		return nil, err
	}
	defer func() { _ = resp.Body.Close() }()
	if resp.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("GET %s: %s", url, resp.Status)
	}
	data, err := io.ReadAll(io.LimitReader(resp.Body, limit+1))
	if err != nil {
		return nil, err
	}
	if int64(len(data)) > limit {
		return nil, fmt.Errorf("GET %s: larger than %d MiB", url, limit>>20)
	}
	return data, nil
}

// pullOCI fetches the chart layer of the artifact named by ref, which must carry a digest.
func pullOCI(ctx context.Context, ref string, hc *http.Client) ([]byte, error) {
	d, err := name.NewDigest(ref)
	if err != nil {
		return nil, fmt.Errorf("oci source %q must name a digest: %w", ref, err)
	}
	opts := []remote.Option{remote.WithContext(ctx)}
	if hc != nil && hc.Transport != nil {
		opts = append(opts, remote.WithTransport(hc.Transport))
	}
	return ChartLayerOf(d, opts...)
}

// ChartLayerOf pulls ref anonymously and returns its Helm chart layer.
func ChartLayerOf(ref name.Reference, opts ...remote.Option) ([]byte, error) {
	img, err := remote.Image(ref, opts...)
	if err != nil {
		return nil, err
	}
	m, err := img.Manifest()
	if err != nil {
		return nil, err
	}
	for _, l := range m.Layers {
		if l.MediaType != ChartLayer {
			continue
		}
		if l.Size > MaxChartBytes {
			return nil, fmt.Errorf("%s: chart layer is larger than %d MiB", ref, MaxChartBytes>>20)
		}
		layer, err := img.LayerByDigest(l.Digest)
		if err != nil {
			return nil, err
		}
		rc, err := layer.Compressed()
		if err != nil {
			return nil, err
		}
		defer func() { _ = rc.Close() }()
		data, err := io.ReadAll(io.LimitReader(rc, MaxChartBytes+1))
		if err != nil {
			return nil, err
		}
		if len(data) > MaxChartBytes {
			return nil, fmt.Errorf("%s: chart layer is larger than %d MiB", ref, MaxChartBytes>>20)
		}
		return data, nil
	}
	return nil, fmt.Errorf("%s has no %s layer", ref, ChartLayer)
}
