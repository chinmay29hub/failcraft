// Package images holds the pinned container images Failcraft runs.
package images

import (
	_ "embed"
	"encoding/json"
	"fmt"
	"regexp"
	"strings"
)

// ServicesImage is the first-party services image's name in the table.
const ServicesImage = "failcraft-services"

// servicesRef is the released services image, `ghcr.io/<owner>/failcraft-services@sha256:<digest>`. Only the
// release build sets it (-ldflags "-X github.com/chinmay29hub/failcraft/cli/internal/images.servicesRef=<ref>");
// without it the image is the locally built dev_ref.
var servicesRef string

var servicesRefPattern = regexp.MustCompile(`^ghcr\.io/[a-z0-9][a-z0-9._-]*/failcraft-services@sha256:[0-9a-f]{64}$`)

// Image is one entry of images.json.
type Image struct {
	Tag       string           `json:"tag"`
	Ref       string           `json:"ref"`
	DevRef    string           `json:"dev_ref,omitempty"`
	License   string           `json:"license"`
	OptIn     string           `json:"opt_in,omitempty"`
	Sizes     map[string]int64 `json:"sizes,omitempty"`
	BuildOnly bool             `json:"build_only,omitempty"`
}

// Table maps a short image name to its entry.
type Table map[string]Image

//go:embed images.json
var raw []byte

// Load reads the embedded images.json.
func Load() (Table, error) {
	var t Table
	if err := json.Unmarshal(raw, &t); err != nil {
		return nil, fmt.Errorf("images.json: %w", err)
	}
	if servicesRef != "" {
		if !servicesRefPattern.MatchString(servicesRef) {
			return nil, fmt.Errorf("images: release services ref %q is not a ghcr.io digest ref", servicesRef)
		}
		im := t[ServicesImage]
		im.Tag, _, _ = strings.Cut(servicesRef, "@")
		im.Ref, im.DevRef = servicesRef, ""
		// The release image is multi-arch. The sizes are approximate (compressed bytes of the v0.1.0 image) and
		// only feed the download estimate; without them the preflight reports "no linux/<arch> build".
		im.Sizes = map[string]int64{"linux/amd64": 90_547_876, "linux/arm64": 82_804_499}
		t[ServicesImage] = im
	}
	return t, nil
}

// Resolve returns the pinned ref, or the dev ref (dev == true) for images built locally.
func (t Table) Resolve(name string) (ref string, dev bool, err error) {
	im, ok := t[name]
	if !ok {
		return "", false, fmt.Errorf("unknown image %q", name)
	}
	if im.Ref == "" {
		return im.DevRef, true, nil
	}
	return im.Ref, false, nil
}

// DownloadBytes returns the compressed size of an image for a platform such as "linux/arm64".
func (t Table) DownloadBytes(name, platform string) (int64, bool) {
	n, ok := t[name].Sizes[platform]
	return n, ok && n > 0
}

// HasPlatform reports whether the named image has a build for platform such as "linux/arm64".
func (t Table) HasPlatform(name, platform string) bool {
	_, ok := t.DownloadBytes(name, platform)
	return ok
}
