package kube

import (
	"bufio"
	"bytes"
	"fmt"
	"go/ast"
	"go/parser"
	"go/token"
	"io/fs"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"testing"
)

// The static scan (rulings P8-6, P8-8): only internal/kube may build a Kubernetes client, nothing may read
// an ambient kubeconfig, Helm env or docker credential helper, and nothing execs a cluster CLI.
// This file is the scan's only exemption.

const self = "cli/internal/kube/static_test.go"

type scanRule struct {
	re      *regexp.Regexp
	why     string
	allowed func(rel string) bool
	inFile  *regexp.Regexp // when set, the rule applies only to files that match it
}

func kubeDirect(rel string) bool { return filepath.ToSlash(filepath.Dir(rel)) == "cli/internal/kube" }

func kubeTest(rel string) bool {
	return strings.HasPrefix(rel, "cli/internal/kube/") && strings.HasSuffix(rel, "_test.go")
}

func kubePathAllowed(rel string) bool {
	return rel == "cli/internal/kube/guard.go" || rel == "cli/internal/kube/paths.go" || kubeTest(rel) ||
		strings.HasPrefix(rel, "cli/internal/kube/k8sit/") || strings.HasPrefix(rel, "cli/e2e/")
}

func nowhere(string) bool { return false }

var execImport = regexp.MustCompile(`"os/exec"`)

var scanRules = []scanRule{
	{regexp.MustCompile(`clientcmd\.`), "clientcmd outside internal/kube", kubeDirect, nil},
	{regexp.MustCompile(`"k8s\.io/client-go/tools/clientcmd"`), "clientcmd import outside internal/kube", kubeDirect, nil},
	{regexp.MustCompile(`NewDefaultClientConfigLoadingRules|RecommendedHomeFile|BuildConfigFromFlags|NewDefaultPathOptions|InClusterConfig|NewConfigFlags`),
		"ambient kubeconfig loader", nowhere, nil},
	{regexp.MustCompile(`RecommendedHomeDir|RecommendedConfigPathEnvVar`), "ambient kubeconfig location", nowhere, nil},
	{regexp.MustCompile(`"helm\.sh/helm/v4/pkg/cli"`), "Helm pkg/cli reads HELM_* and the default kubeconfig", nowhere, nil},
	{regexp.MustCompile(`"helm\.sh/helm/v4/pkg/registry(/[^"]*)?"`), "Helm registry client falls back to docker credential helpers", nowhere, nil},
	{regexp.MustCompile(`kube\.New\(nil\)|\.Init\(nil,`), "Helm nil getter falls back to the default kubeconfig", nowhere, nil},
	{regexp.MustCompile(`"KUBECONFIG"|"\.kube[/"]|"/\.kube|"~/\.kube|\$HOME/\.kube`), "ambient kubeconfig path", kubePathAllowed, nil},
	{regexp.MustCompile(`exec\.Command(Context)?\(.*"(kubectl|helm|kind|k3d|minikube|gcloud|kubectx|kubens)"`), "exec of a cluster CLI", nowhere, nil},
	{regexp.MustCompile(`(^|[\s(,={])"(helm|kind)"([\s),}]|$)`), "cluster CLI name in a file that execs", nowhere, execImport},
	{regexp.MustCompile(`authn\.DefaultKeychain|google\.Keychain`), "credentialed registry keychain (anonymous only, P8-3)", kubeTest, nil},
	{regexp.MustCompile(`WithAuthFromKeychain\(|docker-credential-`), "docker credential helper (anonymous only, P8-3)", nowhere, nil},
	{regexp.MustCompile(`ExportKubeConfig`), "kind ExportKubeConfig writes an ambient kubeconfig", kubeTest, nil},
	{regexp.MustCompile(`homedir\.HomeDir`), "client-go homedir", kubeTest, nil},
	{regexp.MustCompile(`os\.(Getenv|LookupEnv)\("HELM_`), "Helm environment", kubeTest, nil},
	{regexp.MustCompile(`"(kubectl|gcloud|k3d|minikube|kubectx|kubens)"`), "cluster CLI name", kubeTest, nil},
}

var k8sTagRE = regexp.MustCompile(`(?m)^//go:build\s.*\bk8s\b`)

// testsWithoutSetup names each Test function in src that does not reach k8sit.Setup, directly or through plain
// functions of the same file. Comments do not count.
func testsWithoutSetup(src []byte) ([]string, error) {
	f, err := parser.ParseFile(token.NewFileSet(), "", src, parser.SkipObjectResolution)
	if err != nil {
		return nil, err
	}
	calls := map[string][]string{} // function -> the plain functions it calls
	reaches := map[string]bool{}
	var tests []string
	for _, d := range f.Decls {
		fd, ok := d.(*ast.FuncDecl)
		if !ok || fd.Recv != nil || fd.Body == nil {
			continue
		}
		name := fd.Name.Name
		if strings.HasPrefix(name, "Test") {
			tests = append(tests, name)
		}
		ast.Inspect(fd.Body, func(n ast.Node) bool {
			c, ok := n.(*ast.CallExpr)
			if !ok {
				return true
			}
			switch fn := c.Fun.(type) {
			case *ast.Ident:
				calls[name] = append(calls[name], fn.Name)
			case *ast.SelectorExpr:
				if x, ok := fn.X.(*ast.Ident); ok && x.Name == "k8sit" && fn.Sel.Name == "Setup" {
					reaches[name] = true
				}
			}
			return true
		})
	}
	for changed := true; changed; {
		changed = false
		for fn, cs := range calls {
			if !reaches[fn] && slices.ContainsFunc(cs, func(c string) bool { return reaches[c] }) {
				reaches[fn], changed = true, true
			}
		}
	}
	return slices.DeleteFunc(tests, func(t string) bool { return reaches[t] }), nil
}

// scanFile returns one "file:line: why: text" entry per violation in src, a file at repo-relative path rel.
func scanFile(rel string, src []byte) []string {
	var out []string
	sc := bufio.NewScanner(bytes.NewReader(src))
	sc.Buffer(make([]byte, 0, 64*1024), 4*1024*1024)
	for n := 1; sc.Scan(); n++ {
		line := sc.Text()
		for _, r := range scanRules {
			if !r.allowed(rel) && (r.inFile == nil || r.inFile.Match(src)) && r.re.MatchString(line) {
				out = append(out, fmt.Sprintf("%s:%d: %s: %s", rel, n, r.why, strings.TrimSpace(line)))
			}
		}
	}
	if strings.HasSuffix(rel, "_test.go") && k8sTagRE.Match(src) {
		missing, err := testsWithoutSetup(src)
		if err != nil {
			out = append(out, fmt.Sprintf("%s:1: cannot parse a //go:build k8s test: %v", rel, err))
		}
		for _, name := range missing {
			out = append(out, fmt.Sprintf("%s: %s must call k8sit.Setup(t) (a //go:build k8s test)", rel, name))
		}
	}
	return out
}

func TestNoAmbientKubeAccess(t *testing.T) {
	root, err := filepath.Abs("../../..")
	if err != nil {
		t.Fatal(err)
	}
	var violations []string
	scanned := 0
	for _, mod := range []string{"cli", "services"} {
		err := filepath.WalkDir(filepath.Join(root, mod), func(path string, d fs.DirEntry, err error) error {
			if err != nil {
				return err
			}
			if d.IsDir() {
				if d.Name() == "node_modules" {
					return filepath.SkipDir
				}
				return nil
			}
			if !strings.HasSuffix(path, ".go") {
				return nil
			}
			rel, err := filepath.Rel(root, path)
			if err != nil {
				return err
			}
			rel = filepath.ToSlash(rel)
			if rel == self {
				return nil
			}
			src, err := os.ReadFile(path) //nolint:gosec // our own source tree
			if err != nil {
				return err
			}
			scanned++
			violations = append(violations, scanFile(rel, src)...)
			return nil
		})
		if err != nil {
			t.Fatal(err)
		}
	}
	if scanned < 50 {
		t.Fatalf("scanned only %d Go files under %s: wrong root?", scanned, root)
	}
	for _, v := range violations {
		t.Error(v)
	}

	gomod, err := os.ReadFile(filepath.Join(root, "services", "go.mod")) //nolint:gosec // our own go.mod
	if err != nil {
		t.Fatal(err)
	}
	for n, line := range strings.Split(string(gomod), "\n") {
		mod := strings.TrimPrefix(strings.TrimSpace(line), "require ")
		for _, banned := range []string{"k8s.io/", "sigs.k8s.io/", "helm.sh/"} {
			if strings.HasPrefix(mod, banned) {
				t.Errorf("services/go.mod:%d: services must not require %s modules: %s", n+1, banned, mod)
			}
		}
	}
}

// TestScanRules proves each rule fires where it should and stays quiet where it is allowed.
func TestScanRules(t *testing.T) {
	cases := []struct {
		rel, src string
		hit      bool
	}{
		{"cli/cmd/failcraft/up.go", `cfg, _ := clientcmd.Load(b)`, true},
		{"cli/internal/kube/cluster.go", `cfg, _ := clientcmd.Load(b)`, false},
		{"cli/internal/kube/k8sit/setup.go", `cfg, _ := clientcmd.Load(b)`, true},
		{"cli/internal/kube/cluster.go", `r := clientcmd.NewDefaultClientConfigLoadingRules()`, true},
		{"cli/internal/kube/cluster.go", `p := clientcmd.RecommendedHomeFile`, true},
		{"cli/internal/kube/cluster.go", `c, _ := clientcmd.BuildConfigFromFlags("", p)`, true},
		{"cli/internal/kube/cluster.go", `c, _ := rest.InClusterConfig()`, true},
		{"cli/internal/kube/cluster.go", `f := genericclioptions.NewConfigFlags(true)`, true},
		{"cli/internal/kube/cluster.go", `o := clientcmd.NewDefaultPathOptions()`, true},
		{"cli/internal/helm/helm.go", `import "helm.sh/helm/v4/pkg/cli"`, true},
		{"cli/internal/helm/helm.go", `import "helm.sh/helm/v4/pkg/cli/values"`, false},
		{"cli/cmd/failcraft/up.go", `os.Getenv("KUBECONFIG")`, true},
		{"cli/cmd/failcraft/up.go", `filepath.Join(h, ".kube")`, true},
		{"cli/cmd/failcraft/up.go", `p := home + "/.kube/config"`, true},
		{"cli/internal/kube/paths.go", `filepath.Join(h, ".kube")`, false},
		{"cli/internal/kube/guard.go", `os.Unsetenv("KUBECONFIG")`, false},
		{"cli/internal/kube/cluster.go", `os.Getenv("KUBECONFIG")`, true},
		{"cli/internal/kube/k8sit/setup.go", `t.Setenv("KUBECONFIG", p)`, false},
		{"cli/e2e/k8s_test.go", `t.Setenv("KUBECONFIG", p)`, false},
		{"services/cmd/x/main.go", `os.Getenv("KUBECONFIG")`, true},
		{"cli/internal/kube/kind.go", `exec.Command("kind", "create")`, true},
		{"cli/internal/kube/kind.go", `exec.CommandContext(ctx, "helm", "install")`, true},
		{"cli/internal/kube/cluster_test.go", `exec.CommandContext(ctx, "kubectl", "get")`, true},
		{"cli/internal/images/pin.go", `remote.WithAuthFromKeychain(authn.DefaultKeychain)`, true},
		{"cli/internal/images/pin.go", `google.Keychain`, true},
		{"cli/internal/kube/kind.go", `p.ExportKubeConfig(name, path, false)`, true},
		{"cli/internal/kube/paths.go", `h := homedir.HomeDir()`, true},
		{"cli/internal/helm/helm.go", `ns := os.Getenv("HELM_NAMESPACE")`, true},
		{"cli/internal/helm/helm.go", `_, ok := os.LookupEnv("HELM_DRIVER")`, true},
		{"cli/internal/doctor/doctor.go", `tool := "kubectl"`, true},
		{"cli/internal/doctor/doctor_test.go", `want := "gcloud"`, true},
		{"cli/internal/kube/guard_test.go", `want := "gcloud"`, false},
		{"cli/internal/kube/guard_test.go", `Command: "gke-gcloud-auth-plugin"`, false},
		{"cli/internal/kube/kind.go", `name := "kind-" + cluster`, false},
		{"cli/e2e/k8s_test.go", "//go:build k8s\n\npackage e2e\n\nfunc TestUp(t *testing.T) {}\n", true},
		{"cli/e2e/k8s_test.go", "//go:build k8s\n\npackage e2e\n\nfunc TestUp(t *testing.T) {\n\tenv := k8sit.Setup(t)\n}\n", false},
		{"cli/e2e/k8s_test.go", "//go:build e2e && k8s\n\npackage e2e\n\nfunc TestUp(t *testing.T) {}\n", true},
		{"cli/e2e/up_test.go", "//go:build e2e\n\npackage e2e\n\nfunc TestUp(t *testing.T) {}\n", false},
		// FA: exec across nested parens, and bare CLI names where a file execs.
		{"cli/e2e/k8s_test.go", `exec.CommandContext(t.Context(), "kind", "delete")`, true},
		{"cli/cmd/failcraft/up.go", `c := exec.CommandContext(cmd.Context(), "helm", "install")`, true},
		{"cli/cmd/failcraft/up.go", `exec.CommandContext(context.Background(), "kubectl")`, true},
		{"cli/cmd/failcraft/up.go", "import \"os/exec\"\n\nvar tool = \"helm\"\n", true},
		{"cli/cmd/failcraft/up.go", "import \"os/exec\"\n\nvar args = []string{\"kind\", \"create\"}\n", true},
		{"cli/cmd/failcraft/up.go", "import \"os/exec\"\n\nconst c = `{\"kind\":\"constant\"}`\n\tKind string `json:\"kind\"`\n", false},
		{"cli/cmd/failcraft/up.go", `var tool = "helm"`, false},
		// FA: banned import paths, aliases included.
		{"cli/cmd/failcraft/up.go", `kc "k8s.io/client-go/tools/clientcmd"`, true},
		{"cli/internal/kube/k8sit/k8sit.go", `"k8s.io/client-go/tools/clientcmd"`, true},
		{"cli/internal/kube/cluster.go", `"k8s.io/client-go/tools/clientcmd"`, false},
		{"cli/internal/addons/addons.go", `"helm.sh/helm/v4/pkg/registry"`, true},
		{"cli/internal/kube/helm/helm.go", `hreg "helm.sh/helm/v4/pkg/registry"`, true},
		// FA: docker credential helpers and keychains.
		{"cli/internal/addons/addons.go", `bin := "docker-credential-" + helper`, true},
		{"cli/internal/addons/addons.go", `remote.WithAuthFromKeychain(kc)`, true},
		// FA: ~/.kube path variants and Helm's nil-getter fallbacks.
		{"cli/cmd/failcraft/up.go", `p := "~/.kube/config"`, true},
		{"cli/cmd/failcraft/up.go", `p := os.ExpandEnv("$HOME/.kube/config")`, true},
		{"cli/internal/kube/cluster.go", `d := clientcmd.RecommendedHomeDir`, true},
		{"cli/internal/kube/paths.go", `e := clientcmd.RecommendedConfigPathEnvVar`, true},
		{"cli/internal/kube/helm/helm.go", `kc := hkube.New(nil)`, true},
		{"cli/internal/kube/helm/helm.go", `err := cfg.Init(nil, ns, "secret")`, true},
		{"cli/internal/kube/helm/helm.go", `err := cfg.Init(getter, ns, "secret")`, false},
		// FA: every k8s test reaches k8sit.Setup itself, directly or through a helper of the same file.
		{"cli/e2e/k8s_test.go", "//go:build k8s\n\npackage e2e\n\nfunc TestA(t *testing.T) {\n\tk8sit.Setup(t)\n}\n\nfunc TestB(t *testing.T) {}\n", true},
		{"cli/e2e/k8s_test.go", "//go:build k8s\n\npackage e2e\n\nfunc TestA(t *testing.T) {\n\t// k8sit.Setup(t)\n}\n", true},
		{"cli/e2e/k8s_test.go", "//go:build k8s\n\npackage e2e\n\nfunc start(t *testing.T) { k8sit.Setup(t) }\n\nfunc TestA(t *testing.T) {\n\tstart(t)\n}\n", false},
	}
	for _, tc := range cases {
		got := scanFile(tc.rel, []byte(tc.src))
		if (len(got) > 0) != tc.hit {
			t.Errorf("scanFile(%s, %q) = %v, want hit=%v", tc.rel, tc.src, got, tc.hit)
		}
	}
}
