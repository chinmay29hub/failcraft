// Command pin-images resolves every tag in images.json to its index digest and download sizes.
//
// Usage: go run ./cmd/pin-images [-only name]
package main

import (
	"bytes"
	"cmp"
	"context"
	"encoding/json"
	"flag"
	"fmt"
	"os"
	"os/signal"
	"path/filepath"
	"slices"
	"time"

	"github.com/google/go-containerregistry/pkg/name"
	v1 "github.com/google/go-containerregistry/pkg/v1"
	"github.com/google/go-containerregistry/pkg/v1/remote"

	"github.com/chinmay29hub/failcraft/cli/internal/images"
)

var platforms = []v1.Platform{{OS: "linux", Architecture: "amd64"}, {OS: "linux", Architecture: "arm64"}}

func main() {
	only := flag.String("only", "", "pin only this image name")
	file := flag.String("file", filepath.FromSlash("internal/images/images.json"), "images.json to rewrite")
	flag.Parse()
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt)
	defer stop()
	ctx, cancel := context.WithTimeout(ctx, 10*time.Minute)
	defer cancel()
	if err := pin(ctx, *file, *only); err != nil {
		fmt.Fprintln(os.Stderr, "pin-images:", err)
		os.Exit(1)
	}
}

func pin(ctx context.Context, file, only string) error {
	data, err := os.ReadFile(file) //nolint:gosec // developer tool, path from a flag
	if err != nil {
		return err
	}
	var tbl images.Table
	if err := json.Unmarshal(data, &tbl); err != nil {
		return fmt.Errorf("%s: %w", file, err)
	}
	if only != "" {
		if _, ok := tbl[only]; !ok {
			return fmt.Errorf("unknown image %q", only)
		}
	}
	for name, im := range tbl {
		if im.Tag == "" || (only != "" && name != only) {
			continue
		}
		_, _ = fmt.Fprintf(os.Stderr, "pinning %s (%s)\n", name, im.Tag)
		if im.Ref, im.Sizes, err = resolve(ctx, im.Tag); err != nil {
			return fmt.Errorf("%s: %w", name, err)
		}
		tbl[name] = im
	}
	// encoding/json sorts map keys.
	var buf bytes.Buffer
	enc := json.NewEncoder(&buf)
	enc.SetIndent("", "  ")
	if err := enc.Encode(tbl); err != nil {
		return err
	}
	return os.WriteFile(file, buf.Bytes(), 0o644) //nolint:gosec // checked-in source file
}

func resolve(ctx context.Context, tag string) (string, map[string]int64, error) {
	ref, err := name.ParseReference(tag)
	if err != nil {
		return "", nil, err
	}
	opts := []remote.Option{remote.WithContext(ctx)}
	desc, err := remote.Get(ref, opts...)
	if err != nil {
		return "", nil, err
	}
	if !desc.MediaType.IsIndex() { // a single-platform image (vitess): one size, for the platform its config names
		img, err := desc.Image()
		if err != nil {
			return "", nil, err
		}
		cfg, err := img.ConfigFile()
		if err != nil {
			return "", nil, err
		}
		n, err := imageBytes(img)
		if err != nil {
			return "", nil, err
		}
		return tag + "@" + desc.Digest.String(), map[string]int64{cfg.OS + "/" + cfg.Architecture: n}, nil
	}
	idx, err := desc.ImageIndex()
	if err != nil {
		return "", nil, err
	}
	digest, err := idx.Digest()
	if err != nil {
		return "", nil, err
	}
	im, err := idx.IndexManifest()
	if err != nil {
		return "", nil, err
	}
	sizes := map[string]int64{}
	for _, p := range platforms {
		if !hasPlatform(im, p) { // e.g. vitess: amd64 only, so it gets no arm64 size
			continue
		}
		img, err := remote.Image(ref, append(opts, remote.WithPlatform(p))...)
		if err != nil {
			return "", nil, fmt.Errorf("%s/%s: %w", p.OS, p.Architecture, err)
		}
		n, err := imageBytes(img)
		if err != nil {
			return "", nil, err
		}
		sizes[p.OS+"/"+p.Architecture] = n
	}
	return tag + "@" + digest.String(), sizes, nil
}

func hasPlatform(im *v1.IndexManifest, p v1.Platform) bool {
	for _, d := range im.Manifests {
		if d.Platform != nil && d.Platform.OS == p.OS && d.Platform.Architecture == p.Architecture {
			return true
		}
	}
	return false
}

// imageBytes is the sum of layer sizes plus the config blob size.
func imageBytes(img v1.Image) (int64, error) {
	m, err := img.Manifest()
	if err != nil {
		return 0, err
	}
	n := m.Config.Size
	for _, l := range slices.SortedFunc(slices.Values(m.Layers), func(a, b v1.Descriptor) int { return cmp.Compare(a.Digest.String(), b.Digest.String()) }) {
		n += l.Size
	}
	return n, nil
}
