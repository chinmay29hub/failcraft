package main

import (
	"fmt"
	"slices"

	"github.com/spf13/cobra"

	"github.com/chinmay29hub/failcraft/cli/internal/images"
)

func newPruneCmd(a *app) *cobra.Command {
	var yes bool
	cmd := &cobra.Command{
		Use:   "prune",
		Short: "Remove the container images Failcraft pulled or built",
		Args:  cobra.NoArgs,
		RunE: func(cmd *cobra.Command, _ []string) error {
			imgs, err := images.Load()
			if err != nil {
				return err
			}
			var refs []string
			for _, im := range imgs {
				for _, ref := range []string{im.Ref, im.DevRef} {
					if ref == "" || slices.Contains(refs, ref) {
						continue
					}
					ok, err := a.docker.ImagePresent(cmd.Context(), ref)
					if err != nil {
						return err
					}
					if ok {
						refs = append(refs, ref)
					}
				}
			}
			slices.Sort(refs)
			if len(refs) == 0 {
				_, _ = fmt.Fprintln(a.out, "no Failcraft images are present")
				return nil
			}
			for _, ref := range refs {
				_, _ = fmt.Fprintln(a.out, "  "+ref)
			}
			if err := a.confirm(fmt.Sprintf("Remove these %d images? [y/N] ", len(refs)), yes); err != nil {
				return err
			}
			failed := 0
			for _, ref := range refs {
				if err := a.docker.ImageRemove(cmd.Context(), ref); err != nil {
					failed++
					_, _ = fmt.Fprintf(a.errOut, "could not remove %s: %v\n", ref, err)
					continue
				}
				_, _ = fmt.Fprintln(a.out, "removed "+ref)
			}
			if failed > 0 {
				return fmt.Errorf("%d of %d images could not be removed", failed, len(refs))
			}
			return nil
		},
	}
	cmd.Flags().BoolVar(&yes, "yes", false, "do not ask for confirmation")
	return cmd
}
