package kube

import (
	"os"
	"path/filepath"
	"strings"
)

// KubeconfigPath is <home>/kube/<cluster>.kubeconfig. It creates the directory 0700 and refuses a directory
// that resolves under $HOME/.kube, and a kubeconfig file that is a symlink.
func KubeconfigPath(home, cluster string) (string, error) {
	if err := ValidateName(cluster); err != nil {
		return "", err
	}
	dir := filepath.Join(home, "kube")
	if err := refuseDotKube(dir); err != nil { // before creating anything there
		return "", err
	}
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return "", err
	}
	if err := os.Chmod(dir, 0o700); err != nil { //nolint:gosec // a directory needs x; 0700 is owner-only
		return "", err
	}
	if err := refuseDotKube(dir); err != nil { // again, now that every component exists
		return "", err
	}
	path := filepath.Join(dir, cluster+".kubeconfig")
	if st, err := os.Lstat(path); err == nil && st.Mode()&os.ModeSymlink != 0 {
		return "", refuse("refusing kubeconfig %s: it is a symlink", path)
	}
	return path, nil
}

func refuseDotKube(dir string) error {
	userHome, err := os.UserHomeDir()
	if err != nil {
		return refuse("refusing kubeconfig directory %s: cannot find the home directory to rule out ~/.kube: %v", dir, err)
	}
	dotKube := resolve(filepath.Join(userHome, ".kube"))
	got := resolve(dir)
	if rel, err := filepath.Rel(dotKube, got); err == nil && rel != ".." && !strings.HasPrefix(rel, ".."+string(filepath.Separator)) {
		return refuse("refusing kubeconfig directory %s: it resolves under %s, which failcraft never touches", dir, dotKube)
	}
	return nil
}

// resolve is p made absolute with symlinks resolved in its longest existing prefix.
func resolve(p string) string {
	if abs, err := filepath.Abs(p); err == nil {
		p = abs
	}
	for cur := p; ; cur = filepath.Dir(cur) {
		if r, err := filepath.EvalSymlinks(cur); err == nil {
			rest, _ := filepath.Rel(cur, p)
			return filepath.Join(r, rest)
		}
		if filepath.Dir(cur) == cur {
			return p
		}
	}
}

// Isolate drops the inherited kubeconfig and Helm environment, so no library can fall back to them.
func Isolate() {
	_ = os.Unsetenv("KUBECONFIG")
	for _, kv := range os.Environ() {
		if k, _, _ := strings.Cut(kv, "="); strings.HasPrefix(k, "HELM_") {
			_ = os.Unsetenv(k)
		}
	}
}
