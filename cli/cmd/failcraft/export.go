package main

import (
	"fmt"
	"os"

	"github.com/spf13/cobra"

	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func newExportCmd(a *app) *cobra.Command {
	var outFile string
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
			if err := os.WriteFile(outFile, b, 0o600); err != nil {
				return err
			}
			_, _ = fmt.Fprintln(a.out, outFile)
			return nil
		},
	}
	cmd.Flags().StringVarP(&outFile, "output", "o", "", "file to write (default ./<id>.failcraft-run.json.gz)")
	return cmd
}
