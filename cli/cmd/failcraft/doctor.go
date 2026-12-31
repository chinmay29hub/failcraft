package main

import (
	"errors"
	"fmt"

	"github.com/spf13/cobra"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/images"
	"github.com/chinmay29hub/failcraft/cli/internal/preflight"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func newDoctorCmd(a *app) *cobra.Command {
	var design, target, profile string
	cmd := &cobra.Command{
		Use:   "doctor [sim]",
		Short: "Check that this machine can run a design for real",
		Args:  cobra.MaximumNArgs(1),
		RunE: func(cmd *cobra.Command, args []string) error {
			sim := flashsale.SimID
			if len(args) == 1 {
				sim = args[0]
			}
			_, raw, d, err := realDesign(sim, design, target)
			if err != nil {
				return err
			}
			if err := a.validateDesign(cmd.Context(), sim, raw); err != nil {
				return err
			}
			switch target {
			case "docker":
				if cmd.Flags().Changed("profile") {
					return fmt.Errorf("--profile %q only applies to --target k8s (cluster size); the docker target has no cluster", profile)
				}
			case "k8s":
				return a.doctorKube(cmd.Context(), sim, d, profile)
			default:
				return exitError{code: 2, err: fmt.Errorf("unknown target %q: use docker or k8s", target)}
			}
			imgs, err := images.Load()
			if err != nil {
				return err
			}
			secrets, err := stack.NewSecrets()
			if err != nil {
				return err
			}
			svcs, err := flashsale.Services(d, flashsale.RenderOptions{Images: imgs, Secrets: secrets})
			if err != nil {
				return err
			}
			report := preflight.Evaluate(preflight.Gather(cmd.Context(), a.docker, svcs, "failcraft-"+sim, 0), svcs, imgs)
			report.Print(a.out)
			if report.Refused() {
				return exitError{code: 2, err: errors.New("doctor found problems that block a run")}
			}
			return nil
		},
	}
	cmd.Flags().StringVar(&design, "design", "1", "preset number or id, or the path of a design file")
	cmd.Flags().StringVar(&target, "target", "docker", "where to run: docker, or k8s (failcraft's own local kind cluster)")
	cmd.Flags().StringVar(&profile, "profile", "lean", "k8s cluster size: lean (1 node) or full (3 nodes)")
	return cmd
}
