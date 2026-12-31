package images

import (
	"encoding/json"
	"os"
	"regexp"
	"slices"
	"strings"
	"testing"
)

func mustLoad(t *testing.T) Table {
	t.Helper()
	tbl, err := Load()
	if err != nil {
		t.Fatal(err)
	}
	if len(tbl) == 0 {
		t.Fatal("empty image table")
	}
	return tbl
}

var pinned = regexp.MustCompile(`^@sha256:[0-9a-f]{64}$`)

func TestEveryImageIsPinnedOrDevOnly(t *testing.T) {
	for name, im := range mustLoad(t) {
		if im.Tag == "" {
			if im.Ref != "" || im.DevRef == "" {
				t.Errorf("%s: dev-only entry needs empty tag/ref and a dev_ref, got %+v", name, im)
			}
			continue
		}
		rest, ok := strings.CutPrefix(im.Ref, im.Tag)
		if !ok || !pinned.MatchString(rest) {
			t.Errorf("%s: ref %q is not tag+@sha256:<64 hex>", name, im.Ref)
		}
	}
}

func TestNoForbiddenImages(t *testing.T) {
	for name, im := range mustLoad(t) {
		for _, s := range []string{im.Tag, im.Ref, im.DevRef} {
			if strings.Contains(s, "bitnami/") || strings.Contains(s, "localstack/") {
				t.Errorf("%s: forbidden image %q", name, s)
			}
		}
	}
}

func TestLicencesAreOSI(t *testing.T) {
	ok := map[string]bool{
		"PostgreSQL": true, "BSD-2-Clause": true, "BSD-3-Clause": true, "MIT": true,
		"Apache-2.0": true, "AGPL-3.0-only": true, "AGPL-3.0": true, "MPL-2.0": true, "ISC": true,
		"GPL-2.0": true, "GPL-3.0": true,
	}
	for name, im := range mustLoad(t) {
		if strings.Contains(im.OptIn, "licen") {
			continue // source-available or non-OSI: the user opts in, so the licence need not be OSI
		}
		if im.License == "" {
			t.Errorf("%s: no licence", name)
		}
		for _, l := range strings.Split(im.License, " AND ") {
			if !ok[l] {
				t.Errorf("%s: licence %q is not on the OSI list", name, l)
			}
		}
	}
}

func TestPinnedImagesHaveBothPlatforms(t *testing.T) {
	for name, im := range mustLoad(t) {
		if im.Ref == "" {
			continue
		}
		for _, p := range []string{"linux/amd64", "linux/arm64"} {
			if p == "linux/arm64" && strings.Contains(im.OptIn, "amd64 only") {
				continue
			}
			if im.Sizes[p] <= 0 {
				t.Errorf("%s: no size for %s", name, p)
			}
		}
	}
}

func TestResolveFallsBackToDevRef(t *testing.T) {
	tbl := mustLoad(t)
	ref, dev, err := tbl.Resolve("failcraft-services")
	if err != nil || ref != "failcraft-services:dev" || !dev {
		t.Fatalf("got (%q, %v, %v)", ref, dev, err)
	}
	ref, dev, err = tbl.Resolve("postgres")
	if err != nil || dev || !strings.HasPrefix(ref, "docker.io/library/postgres:18@sha256:") {
		t.Fatalf("got (%q, %v, %v)", ref, dev, err)
	}
	if _, _, err := tbl.Resolve("nope"); err == nil || !strings.Contains(err.Error(), "nope") {
		t.Fatalf("want error naming nope, got %v", err)
	}
}

func TestDownloadBytes(t *testing.T) {
	tbl := mustLoad(t)
	if n, ok := tbl.DownloadBytes("postgres", "linux/arm64"); !ok || n <= 0 {
		t.Fatalf("got (%d, %v)", n, ok)
	}
	if _, ok := tbl.DownloadBytes("postgres", "plan9/arm"); ok {
		t.Fatal("unknown platform reported ok")
	}
	if _, ok := tbl.DownloadBytes("nope", "linux/arm64"); ok {
		t.Fatal("unknown image reported ok")
	}
}

func TestHasPlatform(t *testing.T) {
	tbl := Table{
		"both":  {Sizes: map[string]int64{"linux/amd64": 10, "linux/arm64": 20}},
		"amd64": {Sizes: map[string]int64{"linux/amd64": 10, "linux/arm64": 0}},
	}
	if !tbl.HasPlatform("both", "linux/arm64") || !tbl.HasPlatform("amd64", "linux/amd64") {
		t.Fatal("expected platform to be reported available")
	}
	if tbl.HasPlatform("amd64", "linux/arm64") {
		t.Fatal("zero-size platform reported available")
	}
	if tbl.HasPlatform("amd64", "plan9/arm") || tbl.HasPlatform("nope", "linux/amd64") {
		t.Fatal("missing image/platform reported available")
	}
}

func TestOptInRoundTrip(t *testing.T) {
	in := Table{
		"cockroachdb": {
			Tag:     "cockroachdb/cockroach:v25.1",
			Ref:     "cockroachdb/cockroach:v25.1@sha256:aa",
			License: "BSL",
			OptIn:   "license: CockroachDB Software License (source-available)",
			Sizes:   map[string]int64{"linux/amd64": 100},
		},
		"postgres": {
			Tag:     "postgres:18",
			Ref:     "postgres:18@sha256:bb",
			License: "PostgreSQL",
			Sizes:   map[string]int64{"linux/arm64": 50},
		},
	}
	raw, err := json.Marshal(in)
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(raw), `"postgres":{"tag":"postgres:18","ref":"postgres:18@sha256:bb","license":"PostgreSQL","opt_in"`) {
		t.Fatalf("unexpected opt_in on postgres: %s", raw)
	}
	var out Table
	if err := json.Unmarshal(raw, &out); err != nil {
		t.Fatal(err)
	}
	if out["cockroachdb"].OptIn != in["cockroachdb"].OptIn || out["postgres"].OptIn != "" {
		t.Fatalf("round-trip mismatch: %+v", out)
	}
}

func TestDockerfileBaseImagesArePinned(t *testing.T) {
	tbl := mustLoad(t)
	raw, err := os.ReadFile("../../../services/Dockerfile")
	if err != nil {
		t.Fatal(err)
	}
	var got []string
	for _, line := range strings.Split(string(raw), "\n") {
		if f := strings.Fields(line); len(f) > 1 && f[0] == "FROM" {
			got = append(got, f[1])
		}
	}
	want := []string{tbl["golang"].Ref, tbl["distroless-static"].Ref}
	if !slices.Equal(got, want) {
		t.Errorf("Dockerfile FROM refs %v, want %v", got, want)
	}
}

func withServicesRef(t *testing.T, ref string) {
	t.Helper()
	old := servicesRef
	servicesRef = ref
	t.Cleanup(func() { servicesRef = old })
}

func TestLoadWithoutReleaseRefUsesDevImage(t *testing.T) {
	withServicesRef(t, "")
	if ref, dev, err := mustLoad(t).Resolve(ServicesImage); err != nil || !dev || ref != "failcraft-services:dev" {
		t.Fatalf("got %q dev=%v err=%v", ref, dev, err)
	}
}

func TestLoadOverlaysReleaseRef(t *testing.T) {
	want := "ghcr.io/acme/failcraft-services@sha256:" + strings.Repeat("a", 64)
	withServicesRef(t, want)
	tbl := mustLoad(t)
	if ref, dev, err := tbl.Resolve(ServicesImage); err != nil || dev || ref != want {
		t.Fatalf("got %q dev=%v err=%v", ref, dev, err)
	}
	if tbl[ServicesImage].Tag != "ghcr.io/acme/failcraft-services" {
		t.Fatalf("tag = %q", tbl[ServicesImage].Tag)
	}
	for _, platform := range []string{"linux/amd64", "linux/arm64"} {
		if !tbl.HasPlatform(ServicesImage, platform) {
			t.Fatalf("release image has no %s build in the table: doctor would refuse every run", platform)
		}
	}
}

func TestLoadRejectsBadReleaseRefs(t *testing.T) {
	for _, ref := range []string{
		"ghcr.io/acme/failcraft-services:v1.0.0",
		"docker.io/acme/failcraft-services@sha256:" + strings.Repeat("a", 64),
		"ghcr.io/acme/failcraft-services@sha256:abc",
	} {
		withServicesRef(t, ref)
		if _, err := Load(); err == nil || !strings.Contains(err.Error(), "not a ghcr.io digest ref") {
			t.Errorf("%s: err = %v", ref, err)
		}
	}
}

// A release build injects the ref through -ldflags, so the link-time symbol must exist under that exact path.
func TestServicesRefIsInjectableByLdflags(t *testing.T) {
	cfg, err := os.ReadFile("../../../.goreleaser.yaml")
	if err != nil {
		t.Skip("no .goreleaser.yaml beside the module")
	}
	if !strings.Contains(string(cfg), "-X github.com/chinmay29hub/failcraft/cli/internal/images.servicesRef=") {
		t.Fatal(".goreleaser.yaml does not set images.servicesRef")
	}
}
