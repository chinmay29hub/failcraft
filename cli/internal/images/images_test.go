package images

import (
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
		"Apache-2.0": true, "AGPL-3.0-only": true, "MPL-2.0": true, "ISC": true,
	}
	for name, im := range mustLoad(t) {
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
