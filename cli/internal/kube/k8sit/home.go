package k8sit

import (
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
)

// noDotKube fails when <home>/.kube exists: with HOME moved to a temp dir, that is where a fallback to kind's or
// client-go's default kubeconfig would land.
func noDotKube(home string) error {
	p := filepath.Join(home, ".kube")
	_, err := os.Lstat(p)
	switch {
	case err == nil:
		return fmt.Errorf("%s exists: something fell back to the default kubeconfig", p)
	case errors.Is(err, fs.ErrNotExist):
		return nil
	default:
		return err
	}
}
