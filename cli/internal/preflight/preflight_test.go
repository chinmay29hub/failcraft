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
	"pg":     {Tag: "pg:18", Ref: "pg:18@sha256:aa", Sizes: map[string]int64{"linux/arm64": 100 << 20, "linux/amd64": 110 << 20}},
	"web":    {Tag: "web:1", Ref: "web:1@sha256:bb", Sizes: map[string]int64{"linux/amd64": 5 << 20}},
	"arm":    {Tag: "arm:1", Ref: "arm:1@sha256:cc", Sizes: map[string]int64{"linux/arm64": 8 << 20}},
	"crdb":   {Tag: "crdb:1", Ref: "crdb:1@sha256:dd", OptIn: "license: CockroachDB Software License (source-available)", Sizes: map[string]int64{"linux/arm64": 50 << 20, "linux/amd64": 50 << 20}},
	"vitess": {Tag: "vitess:1", Ref: "vitess:1@sha256:ee", OptIn: "amd64 only; needs more than 4 GB", Sizes: map[string]int64{"linux/amd64": 80 << 20}},
	"dev":    {DevRef: "svc:dev"},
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
	if it.Hint != "re-run with --emulate-amd64 (slow x86 emulation)" {
		t.Fatalf("got hint %q, want --emulate-amd64 hint", it.Hint)
	}

	// An image without even linux/amd64 gets no --emulate-amd64 hint.
	armOnly := []stack.Service{svc("arm", "arm:1@sha256:cc", false, 10, 0)}
	f2 := okFacts(armOnly)
	f2.Present["arm:1@sha256:cc"] = false
	f2.Info.Architecture = "amd64"
	r2 := Evaluate(f2, armOnly, imgs)
	it2, _ := find(r2, "image arm:1@sha256:cc")
	if !r2.Refused() || it2.Hint != "" {
		t.Fatalf("got %+v, want empty hint when amd64 absent", it2)
	}
}

func TestEmulateAMD64WarnsAndCountsDownload(t *testing.T) {
	svcs := []stack.Service{
		svc("pg", "pg:18@sha256:aa", false, 10, 0),
		svc("web", "web:1@sha256:bb", false, 10, 0),
	}
	f := okFacts(svcs)
	f.Present["pg:18@sha256:aa"] = true
	f.Present["web:1@sha256:bb"] = false
	f.Info.Architecture = "aarch64"
	f.EmulateAMD64 = true

	r := Evaluate(f, svcs, imgs)
	if r.Refused() {
		t.Fatalf("unexpected refusal: %+v", r.Items)
	}
	it, ok := find(r, "image web:1@sha256:bb")
	if !ok || it.Level != Warn || it.Detail != "web runs under x86 emulation: slow, and timings will not match native" {
		t.Fatalf("got warn item %+v", it)
	}
	if r.DownloadBytes != 5<<20 {
		t.Fatalf("DownloadBytes = %d, want %d", r.DownloadBytes, 5<<20)
	}

	// Present locally still warns under emulation, with 0 download bytes.
	f.Present["web:1@sha256:bb"] = true
	r = Evaluate(f, svcs, imgs)
	if it, ok := find(r, "image web:1@sha256:bb"); !ok || it.Level != Warn || r.DownloadBytes != 0 {
		t.Fatalf("present emulated: item=%+v download=%d", it, r.DownloadBytes)
	}

	// Native amd64 host with EmulateAMD64 does not warn.
	f.Info.Architecture = "x86_64"
	r = Evaluate(f, svcs, imgs)
	if _, ok := find(r, "image web:1@sha256:bb"); ok {
		t.Fatalf("unexpected warning on native amd64 host: %+v", r.Items)
	}

	// Image lacking even linux/amd64 still refuses.
	armOnly := []stack.Service{svc("arm", "arm:1@sha256:cc", false, 10, 0)}
	fArm := okFacts(armOnly)
	fArm.Present["arm:1@sha256:cc"] = false
	fArm.Info.Architecture = "x86_64"
	fArm.EmulateAMD64 = true
	if r := Evaluate(fArm, armOnly, imgs); !r.Refused() {
		t.Fatalf("expected refusal when linux/amd64 missing: %+v", r.Items)
	}
}

func TestApplyEmulation(t *testing.T) {
	svcs := []stack.Service{
		svc("pg", "pg:18@sha256:aa", false, 10, 0),
		svc("web", "web:1@sha256:bb", false, 10, 0),
		svc("co", "svc:dev", true, 10, 0),
		{Name: "pseudo"},
	}
	ApplyEmulation(svcs, imgs, "linux/arm64")
	if svcs[0].Platform != "" {
		t.Errorf("pg platform = %q, want empty", svcs[0].Platform)
	}
	if svcs[1].Platform != "linux/amd64" {
		t.Errorf("web platform = %q, want linux/amd64", svcs[1].Platform)
	}
	if svcs[2].Platform != "" || svcs[3].Platform != "" {
		t.Errorf("dev/pseudo platforms = %q, %q", svcs[2].Platform, svcs[3].Platform)
	}

	// No-op on linux/amd64 host.
	svcs[1].Platform = ""
	ApplyEmulation(svcs, imgs, "linux/amd64")
	if svcs[1].Platform != "" {
		t.Errorf("amd64 host platform = %q, want empty", svcs[1].Platform)
	}
}

func TestOptInRequired(t *testing.T) {
	svcs := []stack.Service{svc("db", "crdb:1@sha256:dd", false, 10, 0)}
	f := okFacts(svcs)
	// Even when already present locally, opt-in is required.
	r := Evaluate(f, svcs, imgs)
	if !r.Refused() {
		t.Fatalf("expected opt-in refusal: %+v", r.Items)
	}
	it, ok := find(r, "opt-in crdb")
	if !ok || it.Level != Refuse ||
		it.Detail != "crdb: license: CockroachDB Software License (source-available)" ||
		it.Hint != "re-run with --opt-in crdb" {
		t.Fatalf("got opt-in item %+v", it)
	}

	// With opt-in granted, it passes.
	f.OptIn = []string{"crdb"}
	r = Evaluate(f, svcs, imgs)
	if r.Refused() {
		t.Fatalf("unexpected refusal with opt-in: %+v", r.Items)
	}
	if _, ok := find(r, "opt-in crdb"); ok {
		t.Fatalf("unexpected opt-in item when granted: %+v", r.Items)
	}

	// Combined: vitess on arm64 without opt-in and without emulate emits both refusals.
	vsvcs := []stack.Service{svc("vt", "vitess:1@sha256:ee", false, 10, 0)}
	fv := okFacts(vsvcs)
	fv.Present["vitess:1@sha256:ee"] = false
	rv := Evaluate(fv, vsvcs, imgs)
	if _, ok := find(rv, "opt-in vitess"); !ok {
		t.Fatalf("missing opt-in vitess item: %+v", rv.Items)
	}
	if it, ok := find(rv, "image vitess:1@sha256:ee"); !ok || it.Level != Refuse {
		t.Fatalf("missing platform refusal: %+v", rv.Items)
	}
}

func TestOneDistributedSQLRule(t *testing.T) {
	twoBoxes := []stack.Service{
		{Name: "tidb-1", Box: "tidb-box", Kind: "distributed_sql", Image: "pg:18@sha256:aa", MemEstimateMiB: 100},
		{Name: "yb-1", Box: "aurora-box", Kind: "distributed_sql", Image: "pg:18@sha256:aa", MemEstimateMiB: 100},
	}
	f := okFacts(twoBoxes) // 16 GiB
	r := Evaluate(f, twoBoxes, imgs)
	if !r.Refused() {
		t.Fatalf("expected refusal for 2 DSQL boxes on 16 GiB: %+v", r.Items)
	}
	it, ok := find(r, "distributed sql")
	if !ok || it.Level != Refuse || it.Detail != "16 GB machines run one distributed SQL database at a time (found: aurora-box, tidb-box)" {
		t.Fatalf("got item %+v", it)
	}

	// One box with multiple nodes is allowed on 16 GiB.
	multiNode := []stack.Service{
		{Name: "yb-1", Box: "yb", Kind: "distributed_sql", Image: "pg:18@sha256:aa", MemEstimateMiB: 100},
		{Name: "yb-2", Box: "yb", Kind: "distributed_sql", Image: "pg:18@sha256:aa", MemEstimateMiB: 100},
	}
	if r := Evaluate(okFacts(multiNode), multiNode, imgs); r.Refused() {
		t.Fatalf("single multi-node DSQL box refused: %+v", r.Items)
	}

	// > 16 GiB allows 2 distinct DSQL boxes.
	f32 := okFacts(twoBoxes)
	f32.Info.MemTotal = 32 * gib
	if r := Evaluate(f32, twoBoxes, imgs); r.Refused() {
		t.Fatalf("32 GiB refused 2 DSQL boxes: %+v", r.Items)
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
