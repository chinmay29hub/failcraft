package main

import (
	"errors"
	"fmt"
	"io"
	"maps"
	"slices"
	"strings"
	"text/tabwriter"
	"time"

	"github.com/spf13/cobra"

	"github.com/chinmay29hub/failcraft/cli/internal/assets"
	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	realrun "github.com/chinmay29hub/failcraft/cli/internal/run"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func newListCmd(a *app) *cobra.Command {
	return &cobra.Command{
		Use:   "list",
		Short: "Show the sims, their designs, and the running stack",
		Args:  cobra.NoArgs,
		RunE: func(cmd *cobra.Command, _ []string) error {
			out := a.out
			_, _ = fmt.Fprintf(out, "SIMS\n  %s\n\nDESIGNS\n", flashsale.SimID)
			simFS, err := assets.Sim(flashsale.SimID)
			if err != nil {
				return err
			}
			presets, err := flashsale.ListPresets(simFS)
			if err != nil {
				return err
			}
			table := tabwriter.NewWriter(out, 0, 4, 2, ' ', 0)
			for _, p := range presets {
				verdict := "real"
				if d, err := flashsale.ParseDesign(p.Raw); err != nil {
					verdict = "simulation only (" + err.Error() + ")"
				} else if msgs := d.Unsupported(); len(msgs) > 0 {
					verdict = "simulation only (" + strings.Join(msgs, "; ") + ")"
					if onlyK8s(msgs) {
						verdict = "real only with --target k8s (a kind cluster); on Docker, simulation only"
						if k8s := append(d.UnsupportedFor("k8s"), d.KubeSimulationOnly()...); len(k8s) > 0 {
							verdict = "simulation only (" + strings.Join(k8s, "; ") + ")"
						}
					}
				}
				_, _ = fmt.Fprintf(table, "  %d\t%s\t%s\n", p.Number, p.ID, verdict)
			}
			if err := table.Flush(); err != nil {
				return err
			}
			_, _ = fmt.Fprintf(out, "\nSTACK\n  %s\n", a.stackLine(cmd, flashsale.SimID))
			a.printRuns(out)
			return nil
		},
	}
}

// onlyK8s reports whether every reason is "runs only on the Kubernetes target", so list can say it once.
func onlyK8s(msgs []string) bool {
	for _, m := range msgs {
		if !strings.Contains(m, "--target k8s") {
			return false
		}
	}
	return true
}

// printRuns lists the latest five saved runs with their check statuses.
func (a *app) printRuns(out io.Writer) {
	home, err := stack.Home()
	if err != nil {
		return
	}
	runs, err := realrun.List(home)
	if err != nil || len(runs) == 0 {
		return
	}
	_, _ = fmt.Fprint(out, "\nRUNS\n")
	for _, r := range runs[:min(len(runs), 5)] {
		var checks []string
		for _, id := range slices.Sorted(maps.Keys(r.Checks)) {
			checks = append(checks, id+"="+r.Checks[id])
		}
		_, _ = fmt.Fprintf(out, "  %s  %s\n", r.ID, strings.Join(checks, " "))
	}
}

// stackLine says whether a sim's stack is up, for how long, and how many containers are healthy.
func (a *app) stackLine(cmd *cobra.Command, sim string) string {
	home, err := stack.Home()
	if err != nil {
		return err.Error()
	}
	st, err := stack.LoadState(home, sim)
	if errors.Is(err, stack.ErrNoStack) {
		return "no stack is up"
	}
	if err != nil {
		return err.Error()
	}
	if st.Target == "k8s" { // Compose knows nothing about the pods
		return a.kubeStackLine(cmd.Context(), home, sim, st)
	}
	cs, err := a.docker.In(stack.Dir(home, sim)).ComposePs(cmd.Context(), st.Project)
	if err != nil {
		return fmt.Sprintf("design %s (docker unavailable: %v)", st.DesignID, err)
	}
	if len(cs) == 0 {
		return fmt.Sprintf("design %s, stopped (data kept; run `failcraft up %s` to start it)", st.DesignID, sim)
	}
	healthy := 0
	for _, c := range cs {
		if c.State == "running" && (c.Health == "" || c.Health == "healthy") {
			healthy++
		}
	}
	return fmt.Sprintf("design %s, up %s, %d/%d healthy", st.DesignID, upFor(st), healthy, len(cs))
}

// upFor is how long the stack has been up, in minutes.
func upFor(st stack.State) string {
	if d := time.Since(st.CreatedAt).Round(time.Minute); d >= time.Minute {
		return strings.TrimSuffix(d.String(), "0s") // 1h30m0s → 1h30m
	}
	return "<1m"
}
