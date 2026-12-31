// Package preflight decides, before anything starts, whether this machine can run a design for real.
package preflight

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"runtime"
	"slices"
	"strconv"
	"strings"

	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/images"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

const MinCompose = "2.23.1"

// HeadroomMiB is room for the CLI and its traffic generator: peak CLI RSS × 1.5 + 512, rounded up to 64.
// measured 2026-11-30 on an Apple M1 Pro (16 GB), OrbStack with 8 CPUs and 8 GiB: peak 152 MiB.
const HeadroomMiB = 768

type Level int

const (
	OK Level = iota
	Warn
	Refuse
)

type Item struct {
	Check, Detail, Hint string
	Level               Level
}

type Report struct {
	Items         []Item
	Services      []string
	DownloadBytes int64
	MemMiB        int
	CPUs          float64
}

// Facts is everything Gather learned; Evaluate is pure over it.
type Facts struct {
	Info         docker.Info
	DockerErr    error
	Compose      string
	ComposeErr   error
	Present      map[string]bool // image ref → in the local store
	MemInUse     int64           // bytes used by containers outside this project
	UIPortErr    error
	NoCompose    bool     // the Kubernetes target does not use Compose: skip its check
	OptIn        []string // image names the user opted into via --opt-in
	EmulateAMD64 bool     // run amd64-only images under x86 emulation
}

// Gather asks Docker. uiPort 0 means the UI port is not checked.
func Gather(ctx context.Context, c docker.Client, svcs []stack.Service, project string, uiPort int) Facts {
	var f Facts
	f.Info, f.DockerErr = c.Info(ctx)
	f.Compose, f.ComposeErr = c.ComposeVersion(ctx)
	if f.DockerErr == nil {
		f.Present = map[string]bool{}
		for _, s := range svcs {
			if _, done := f.Present[s.Image]; done {
				continue
			}
			ok, err := c.ImagePresent(ctx, s.Image)
			if err != nil {
				f.DockerErr = err
				break
			}
			f.Present[s.Image] = ok
		}
		if f.DockerErr == nil {
			// Best effort: without the figure the memory check only compares against the total.
			f.MemInUse, _ = c.MemInUse(ctx, project+"-")
		}
	}
	if uiPort != 0 {
		var lc net.ListenConfig
		l, err := lc.Listen(ctx, "tcp", net.JoinHostPort("127.0.0.1", strconv.Itoa(uiPort)))
		if err == nil {
			err = l.Close()
		}
		f.UIPortErr = err
	}
	return f
}

// Evaluate applies the refuse/warn rules.
func Evaluate(f Facts, svcs []stack.Service, imgs images.Table) Report {
	var r Report
	for _, s := range svcs {
		r.Services = append(r.Services, s.Name)
		r.MemMiB += s.MemEstimateMiB
		r.CPUs += s.CPUs
	}
	add := func(level Level, check, detail, hint string) {
		r.Items = append(r.Items, Item{Check: check, Detail: detail, Hint: hint, Level: level})
	}
	mac := runtime.GOOS == "darwin"

	switch {
	case errors.Is(f.DockerErr, docker.ErrNoDocker):
		hint := "install Docker Engine"
		if mac {
			hint = "install Docker Desktop, OrbStack, Colima or Rancher Desktop"
		}
		add(Refuse, "docker", "the docker CLI was not found", hint)
	case f.DockerErr != nil:
		hint := "sudo systemctl start docker (or join the docker group)"
		if mac {
			hint = "start Docker Desktop/OrbStack/Colima"
		}
		add(Refuse, "docker", "cannot reach the Docker daemon: "+f.DockerErr.Error(), hint)
	default:
		add(OK, "docker", fmt.Sprintf("engine %s, %s, %d CPUs, %d MiB", f.Info.ServerVersion, docker.Platform(f.Info), f.Info.NCPU, f.Info.MemTotal>>20), "")
	}

	switch {
	case f.NoCompose:
	case f.ComposeErr != nil || !versionAtLeast(f.Compose, MinCompose):
		detail := "not installed"
		if f.Compose != "" {
			detail = "version " + f.Compose
		}
		add(Refuse, "compose", detail, "install the Docker Compose plugin ≥ "+MinCompose)
	default:
		add(OK, "compose", "version "+f.Compose, "")
	}
	if f.UIPortErr != nil {
		add(Refuse, "ui port", f.UIPortErr.Error(), "free the port or pick another with --port")
	}
	if f.DockerErr != nil {
		return r
	}

	need := (int64(r.MemMiB) + HeadroomMiB) << 20
	switch free := f.Info.MemTotal - f.MemInUse; {
	case need > f.Info.MemTotal:
		add(Refuse, "memory", fmt.Sprintf("needs about %d MiB (with %d MiB headroom), Docker has %d MiB", need>>20, HeadroomMiB, f.Info.MemTotal>>20), "raise Docker's memory limit or run a smaller design")
	case need > free:
		add(Warn, "memory", fmt.Sprintf("needs about %d MiB, only %d MiB is free (other containers use %d MiB)", need>>20, free>>20, f.MemInUse>>20), "stop other containers first")
	default:
		add(OK, "memory", fmt.Sprintf("needs about %d MiB, %d MiB free", need>>20, free>>20), "")
	}
	if r.CPUs > float64(f.Info.NCPU) {
		add(Warn, "cpu", fmt.Sprintf("the design caps %.1f CPUs, Docker has %d", r.CPUs, f.Info.NCPU), "results will be limited by the machine")
	} else {
		add(OK, "cpu", fmt.Sprintf("the design caps %.1f CPUs, Docker has %d", r.CPUs, f.Info.NCPU), "")
	}

	var dsqlBoxes []string
	seenBox := map[string]bool{}
	for _, s := range svcs {
		if s.Kind == "distributed_sql" && s.Box != "" && !seenBox[s.Box] {
			seenBox[s.Box] = true
			dsqlBoxes = append(dsqlBoxes, s.Box)
		}
	}
	if len(dsqlBoxes) >= 2 && f.Info.MemTotal <= 16<<30 {
		slices.Sort(dsqlBoxes)
		add(Refuse, "distributed sql",
			fmt.Sprintf("16 GB machines run one distributed SQL database at a time (found: %s)", strings.Join(dsqlBoxes, ", ")),
			"remove one distributed SQL box or raise Docker's memory limit above 16 GiB")
	}

	platform := docker.Platform(f.Info)
	seen := map[string]bool{}
	for _, s := range svcs {
		if s.Image == "" || seen[s.Image] { // "" = a pseudo-service that only counts memory (EvaluateKube)
			continue
		}
		seen[s.Image] = true
		name, im, known := imageByRef(imgs, s.Image)
		if !s.DevImage && known && im.OptIn != "" && !slices.Contains(f.OptIn, name) {
			add(Refuse, "opt-in "+name, fmt.Sprintf("%s: %s", name, im.OptIn), "re-run with --opt-in "+name)
		}
		switch {
		case s.DevImage:
			if !f.Present[s.Image] {
				add(Refuse, "image "+s.Image, "not built", "build it: make services-image")
			}
		case known && !imgs.HasPlatform(name, platform):
			if f.EmulateAMD64 && imgs.HasPlatform(name, "linux/amd64") {
				add(Warn, "image "+s.Image, fmt.Sprintf("%s runs under x86 emulation: slow, and timings will not match native", name), "")
				if !f.Present[s.Image] {
					if n, ok := imgs.DownloadBytes(name, "linux/amd64"); ok {
						r.DownloadBytes += n
					}
				}
			} else if !f.Present[s.Image] {
				hint := ""
				if !f.EmulateAMD64 && imgs.HasPlatform(name, "linux/amd64") {
					hint = "re-run with --emulate-amd64 (slow x86 emulation)"
				}
				add(Refuse, "image "+s.Image, fmt.Sprintf("image %s has no %s build", s.Image, platform), hint)
			}
		case f.Present[s.Image]:
		case known:
			if n, ok := imgs.DownloadBytes(name, platform); ok {
				r.DownloadBytes += n
			}
		default:
			add(Refuse, "image "+s.Image, fmt.Sprintf("image %s has no %s build", s.Image, platform), "")
		}
	}
	add(OK, "images", fmt.Sprintf("%d MiB to download", r.DownloadBytes>>20), "")
	return r
}

// imageByRef finds the pinned entry for a ref.
func imageByRef(imgs images.Table, ref string) (string, images.Image, bool) {
	for name, im := range imgs {
		if im.Ref == ref {
			return name, im, true
		}
	}
	return "", images.Image{}, false
}

// ApplyEmulation sets Platform = "linux/amd64" on services whose pinned image lacks
// hostPlatform and provides a linux/amd64 build.
func ApplyEmulation(svcs []stack.Service, imgs images.Table, hostPlatform string) {
	if hostPlatform == "linux/amd64" {
		return
	}
	for i := range svcs {
		if svcs[i].DevImage || svcs[i].Image == "" {
			continue
		}
		if name, _, ok := imageByRef(imgs, svcs[i].Image); ok {
			if !imgs.HasPlatform(name, hostPlatform) && imgs.HasPlatform(name, "linux/amd64") {
				svcs[i].Platform = "linux/amd64"
			}
		}
	}
}

// versionAtLeast compares dotted numeric versions ("v" prefix and "-suffix" ignored); unreadable means false.
func versionAtLeast(have, min string) bool {
	h, ok1 := parseVersion(have)
	m, ok2 := parseVersion(min)
	if !ok1 || !ok2 {
		return false
	}
	return slices.Compare(h, m) >= 0
}

func parseVersion(v string) ([]int, bool) {
	v = strings.TrimPrefix(strings.TrimSpace(v), "v")
	v, _, _ = strings.Cut(v, "-")
	v, _, _ = strings.Cut(v, "+")
	parts := strings.Split(v, ".")
	if len(parts) != 3 {
		return nil, false
	}
	out := make([]int, 3)
	for i, p := range parts {
		n, err := strconv.Atoi(p)
		if err != nil || n < 0 {
			return nil, false
		}
		out[i] = n
	}
	return out, true
}

func (r Report) Refused() bool {
	return slices.ContainsFunc(r.Items, func(i Item) bool { return i.Level == Refuse })
}

func (r Report) Print(w io.Writer) {
	for _, it := range r.Items {
		mark := map[Level]string{OK: "✓", Warn: "!", Refuse: "✗"}[it.Level]
		_, _ = fmt.Fprintf(w, "%s %s: %s\n", mark, it.Check, it.Detail)
		if it.Hint != "" {
			_, _ = fmt.Fprintf(w, "    %s\n", it.Hint)
		}
	}
	_, _ = fmt.Fprintf(w, "services: %s\n", strings.Join(r.Services, ", "))
	_, _ = fmt.Fprintf(w, "download: %d MiB\n", r.DownloadBytes>>20)
	_, _ = fmt.Fprintf(w, "RAM estimate: %d MiB for the containers (the memory check adds %d MiB of headroom on top)\n", r.MemMiB, HeadroomMiB)
	_, _ = fmt.Fprintf(w, "CPUs: %.1f\n", r.CPUs)
}

// Confirm asks a yes/no question; only "y" or "yes" (any case) is yes. It reads one line and no more,
// so a later Confirm on the same reader sees the next line.
func Confirm(in io.Reader, out io.Writer, prompt string) (bool, error) {
	if _, err := io.WriteString(out, prompt); err != nil {
		return false, err
	}
	var line []byte
	one := make([]byte, 1)
	for {
		n, err := in.Read(one)
		if n == 1 {
			if one[0] == '\n' {
				break
			}
			line = append(line, one[0])
		}
		if err != nil {
			if errors.Is(err, io.EOF) {
				break
			}
			return false, err
		}
	}
	switch strings.ToLower(strings.TrimSpace(string(line))) {
	case "y", "yes":
		return true, nil
	}
	return false, nil
}
