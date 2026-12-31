package main

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"github.com/spf13/cobra"

	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func newExportCmd(a *app) *cobra.Command {
	var outFile string
	var force bool
	cmd := &cobra.Command{
		Use:   "export [run-id|latest]",
		Short: "Write a saved run's run.json.gz to a file",
		Args:  cobra.MaximumNArgs(1),
		RunE: func(_ *cobra.Command, args []string) error {
			home, err := stack.Home()
			if err != nil {
				return err
			}
			id := "latest"
			if len(args) == 1 {
				id = args[0]
			}
			if id == "latest" {
				runs, err := realrun.List(home)
				if err != nil {
					return err
				}
				if len(runs) == 0 {
					return fmt.Errorf("no runs yet: run `failcraft run`")
				}
				id = runs[0].ID
			}
			b, err := realrun.Open(home, id)
			if err != nil {
				return err
			}
			if outFile == "" {
				outFile = "./" + id + ".failcraft-run.json.gz"
			}
			flags := os.O_WRONLY | os.O_CREATE | os.O_EXCL // O_EXCL also refuses a symlink that points elsewhere
			stream := false
			fi, err := os.Stat(outFile)
			lfi, lerr := os.Lstat(outFile)
			switch {
			// /dev/stdout redirected to a file stats as that file; never create or remove under /dev
			case strings.HasPrefix(filepath.Clean(outFile), "/dev/") || err == nil && fi.Mode()&(os.ModeDevice|os.ModeNamedPipe) != 0:
				flags, stream = os.O_WRONLY, true
			case force && lerr == nil && lfi.Mode()&os.ModeSymlink != 0: // replace the link itself, never what it points to
				if err := os.Remove(outFile); err != nil {
					return err
				}
			case err == nil && fi.IsDir():
				return exitError{code: 2, err: fmt.Errorf("%s is a directory: give a file name with -o", outFile)}
			case force:
				if err := os.Remove(outFile); err != nil && !errors.Is(err, os.ErrNotExist) {
					return err
				}
			}
			f, err := os.OpenFile(outFile, flags, 0o600) //nolint:gosec // G304: the user chose this output path
			if errors.Is(err, os.ErrExist) {
				return fmt.Errorf("%s already exists: choose another file with -o, or pass --force to overwrite it", outFile)
			}
			if err != nil {
				return err
			}
			if _, err := f.Write(b); err != nil {
				_ = f.Close()
				return err
			}
			if err := f.Close(); err != nil {
				return err
			}
			if !stream { // the path would corrupt a stream that goes to stdout
				_, _ = fmt.Fprintln(a.out, outFile)
			}
			return nil
		},
	}
	cmd.Flags().StringVarP(&outFile, "output", "o", "", "file to write (default ./<id>.failcraft-run.json.gz)")
	cmd.Flags().BoolVar(&force, "force", false, "replace the output file if it exists")
	return cmd
}
