package k8sit

import (
	"os"
	"path/filepath"
	"testing"
)

func TestNoDotKube(t *testing.T) {
	home := t.TempDir()
	if err := noDotKube(home); err != nil {
		t.Fatalf("a clean HOME: %v", err)
	}
	if err := os.Mkdir(filepath.Join(home, ".kube"), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := noDotKube(home); err == nil {
		t.Fatal("a HOME with .kube passed")
	}
}
