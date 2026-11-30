package preflight

import (
	"bytes"
	"errors"
	"runtime"
	"strings"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/docker"
	"github.com/chinmay29hub/failcraft/cli/internal/images"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

const gib = int64(1) << 30

var imgs = images.Table{
	"pg":  {Tag: "pg:18", Ref: "pg:18@sha256:aa", Sizes: map[string]int64{"linux/arm64": 100 << 20, "linux/amd64": 110 << 20}},
	"web": {Tag: "web:1", Ref: "web:1@sha256:bb", Sizes: map[string]int64{"linux/amd64": 5 << 20}},
	"dev": {DevRef: "svc:dev"},
}

func svc(name, image string, dev bool, memMiB int, cpus float64) stack.Service {
	return stack.Service{Name: name, Image: image, DevImage: dev, MemEstimateMiB: memMiB, CPUs: cpus}
}

// okFacts is a healthy 16 GiB arm64 machine with every image present.
func okFacts(svcs []stack.Service) Facts {
	f := Facts{
		Info:    docker.Info{ServerVersion: "29.8.2", NCPU: 10, MemTotal: 16 * gib, Architecture: "aarch64"},
		Compose: "5.5.0",
		Present: map[string]bool{},
	}
	for _, s := range svcs {
		f.Present[s.Image] = true
	}
	return f
}

func find(r Report, check string) (Item, bool) {
	for _, it := range r.Items {
		if it.Check == check {
			return it, true
		}
	}
	return Item{}, false
}

func level(t *testing.T, r Report, check string) Level {
	t.Helper()
	it, ok := find(r, check)
	if !ok {
		t.Fatalf("no %q item in %+v", check, r.Items)
	}
	return it.Level
}

func TestDockerMissingRefusesWithHint(t *testing.T) {
	f := Facts{DockerErr: docker.ErrNoDocker, ComposeErr: docker.ErrNoDocker}
	r := Evaluate(f, nil, imgs)
	if !r.Refused() {
		t.Fatal("want refusal")
	}
	it, _ := find(r, "docker")
	want := "install Docker Desktop, OrbStack, Colima or Rancher Desktop"
	if runtime.GOOS != "darwin" {
		want = "install Docker Engine"
	}
	if it.Level != Refuse || !strings.Contains(it.Hint, want) {
		t.Fatalf("got %+v, want hint containing %q", it, want)
	}
}

func TestDaemonDownRefuses(t *testing.T) {
	f := Facts{DockerErr: errors.New("Cannot connect to the Docker daemon"), Compose: "5.5.0"}
	r := Evaluate(f, nil, imgs)
	it, _ := find(r, "docker")
	want := "start Docker Desktop/OrbStack/Colima"
	if runtime.GOOS != "darwin" {
		want = "sudo systemctl start docker (or join the docker group)"
	}
	if !r.Refused() || it.Level != Refuse || !strings.Contains(it.Hint, want) || !strings.Contains(it.Detail, "Cannot connect") {
		t.Fatalf("got %+v", it)
	}
}

func TestComposeVersionGate(t *testing.T) {
	for _, c := range []struct {
		ver  string
		want Level
	}{{"2.20.0", Refuse}, {"2.23.0", Refuse}, {"2.23.1", OK}, {"2.100.0", OK}, {"5.5.0", OK}, {"", Refuse}, {"garbage", Refuse}} {
		f := okFacts(nil)
		f.Compose = c.ver
		if got := level(t, Evaluate(f, nil, imgs), "compose"); got != c.want {
			t.Errorf("%q: got %v, want %v", c.ver, got, c.want)
		}
	}
	f := okFacts(nil)
	f.Compose, f.ComposeErr = "", errors.New("unknown command")
	it, _ := find(Evaluate(f, nil, imgs), "compose")
	if it.Level != Refuse || !strings.Contains(it.Hint, "Docker Compose plugin ≥ 2.23.1") {
		t.Fatalf("got %+v", it)
	}
}

func TestMemoryThresholds(t *testing.T) {
	big := []stack.Service{svc("a", "pg:18@sha256:aa", false, 3584, 1)} // 3.5 GiB
	f := okFacts(big)
	f.Info.MemTotal = 4 * gib
	if got := level(t, Evaluate(f, big, imgs), "memory"); got != Refuse {
		t.Errorf("4 GiB machine, 3.5 GiB estimate: got %v, want Refuse", got)
	}

	small := []stack.Service{svc("a", "pg:18@sha256:aa", false, 2048, 1)} // 2 GiB
	f = okFacts(small)
	f.MemInUse = 13*gib + gib/2 // 2.5 GiB free < 2 GiB + 1 GiB headroom
	if got := level(t, Evaluate(f, small, imgs), "memory"); got != Warn {
		t.Errorf("16 GiB machine, 13.5 GiB in use: got %v, want Warn", got)
	}
	f.MemInUse = 13 * gib // exactly 3 GiB free = 2 GiB + 1 GiB headroom: fits
	if got := level(t, Evaluate(f, small, imgs), "memory"); got != OK {
		t.Errorf("13 GiB in use: got %v, want OK", got)
	}
	f.MemInUse = 0
	if got := level(t, Evaluate(f, small, imgs), "memory"); got != OK {
		t.Errorf("idle machine: got %v, want OK", got)
	}
}

func TestCPUWarning(t *testing.T) {
	svcs := []stack.Service{svc("a", "pg:18@sha256:aa", false, 10, 6), svc("b", "pg:18@sha256:aa", false, 10, 5)}
	f := okFacts(svcs)
	f.Info.NCPU = 10
	r := Evaluate(f, svcs, imgs)
	if got := level(t, r, "cpu"); got != Warn || r.CPUs != 11 {
		t.Fatalf("level %v, CPUs %v", got, r.CPUs)
	}
	f.Info.NCPU = 11
	if got := level(t, Evaluate(f, svcs, imgs), "cpu"); got != OK {
		t.Fatalf("got %v", got)
	}
}

func TestDownloadCountsMissingOnly(t *testing.T) {
	svcs := []stack.Service{
		svc("pg-1", "pg:18@sha256:aa", false, 10, 0),
		svc("pg-2", "pg:18@sha256:aa", false, 10, 0), // same image twice counts once
		svc("web", "web:1@sha256:bb", false, 10, 0),
	}
	f := okFacts(svcs)
	f.Present["pg:18@sha256:aa"] = false
	f.Info.Architecture = "arm64"
	// pg is missing for arm64 → 100 MiB; web is present → 0 bytes (and has no arm64 build, which is irrelevant)
	r := Evaluate(f, svcs, imgs)
	if r.DownloadBytes != 100<<20 || r.Refused() {
		t.Fatalf("download %d, refused %v: %+v", r.DownloadBytes, r.Refused(), r.Items)
	}
	f.Present["pg:18@sha256:aa"] = true
	if r := Evaluate(f, svcs, imgs); r.DownloadBytes != 0 {
		t.Fatalf("all present: download %d", r.DownloadBytes)
	}
}

func TestMissingPlatformBuildRefuses(t *testing.T) {
	svcs := []stack.Service{svc("web", "web:1@sha256:bb", false, 10, 0)}
	f := okFacts(svcs)
	f.Present["web:1@sha256:bb"] = false
	f.Info.Architecture = "aarch64" // web has no linux/arm64 size
	r := Evaluate(f, svcs, imgs)
	it, _ := find(r, "image web:1@sha256:bb")
	if !r.Refused() || !strings.Contains(it.Detail, "has no linux/arm64 build") {
		t.Fatalf("got %+v", r.Items)
	}
}

func TestMissingDevImageRefuses(t *testing.T) {
	svcs := []stack.Service{svc("co", "svc:dev", true, 10, 0)}
	f := okFacts(svcs)
	f.Present["svc:dev"] = false
	r := Evaluate(f, svcs, imgs)
	it, _ := find(r, "image svc:dev")
	if !r.Refused() || it.Level != Refuse || !strings.Contains(it.Hint, "build it: make services-image") {
		t.Fatalf("got %+v", r.Items)
	}
	f.Present["svc:dev"] = true
	if Evaluate(f, svcs, imgs).Refused() {
		t.Fatal("present dev image must not refuse")
	}
}

func TestUIPortErrRefuses(t *testing.T) {
	f := okFacts(nil)
	f.UIPortErr = errors.New("address already in use")
	r := Evaluate(f, nil, imgs)
	if got := level(t, r, "ui port"); got != Refuse || !r.Refused() {
		t.Fatalf("got %v", got)
	}
	if _, ok := find(Evaluate(okFacts(nil), nil, imgs), "ui port"); ok {
		t.Fatal("no ui port item when it was not checked")
	}
}

func TestPrint(t *testing.T) {
	svcs := []stack.Service{svc("pg", "pg:18@sha256:aa", false, 256, 1.5)}
	f := okFacts(svcs)
	f.Present["pg:18@sha256:aa"] = false
	f.Compose = "2.0.0"
	var b bytes.Buffer
	Evaluate(f, svcs, imgs).Print(&b)
	got := b.String()
	for _, want := range []string{"✓ docker:", "✗ compose:", "    install the Docker Compose plugin", "pg", "100 MiB", "256 MiB", "1.5"} {
		if !strings.Contains(got, want) {
			t.Errorf("output lacks %q:\n%s", want, got)
		}
	}
}

func TestConfirm(t *testing.T) {
	for in, want := range map[string]bool{"y\n": true, "YES\n": true, " Yes \n": true, "\n": false, "": false, "no\n": false, "y": true} {
		var out bytes.Buffer
		got, err := Confirm(strings.NewReader(in), &out, "Continue? ")
		if err != nil || got != want {
			t.Errorf("%q: got (%v, %v), want %v", in, got, err, want)
		}
		if out.String() != "Continue? " {
			t.Errorf("prompt = %q", out.String())
		}
	}
}

func TestConfirmReadsOnlyOneLine(t *testing.T) {
	in := strings.NewReader("y\nn\n")
	if ok, _ := Confirm(in, &bytes.Buffer{}, "?"); !ok {
		t.Fatal("first answer is y")
	}
	if ok, _ := Confirm(in, &bytes.Buffer{}, "?"); ok {
		t.Fatal("second answer is n")
	}
}
