package main

import (
	"errors"
	"fmt"

	"github.com/spf13/cobra"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

func newDownCmd(a *app) *cobra.Command {
	var purge, yes bool
	cmd := &cobra.Command{
		Use:   "down [sim]",
		Short: "Stop a sim's containers; --purge also deletes its data",
		Args:  cobra.MaximumNArgs(1),
		RunE: func(cmd *cobra.Command, args []string) error {
			sim := flashsale.SimID
			if len(args) == 1 {
				sim = args[0]
			}
			if sim != flashsale.SimID {
				return fmt.Errorf("unknown sim %q: only %q has a stack", sim, flashsale.SimID)
			}
			home, err := stack.Home()
			if err != nil {
				return err
			}
			project, err := stack.ProjectName(sim)
			if err != nil {
				return err
			}
			// The state file names the project `up` used, whatever FAILCRAFT_PROJECT says now.
			// A corrupt file must not block `down --purge`, its documented remedy: the default project is used.
			st, err := stack.LoadState(home, sim)
			if err == nil && st.Project != "" {
				if err := stack.CheckProject(st.Project); err != nil {
					return fmt.Errorf("stack.json: %w", err)
				}
				project = st.Project
			} else if errors.Is(err, stack.ErrCorruptState) {
				_, _ = fmt.Fprintf(a.errOut, "warning: %v; using project %s\n", err, project)
			} else if err != nil && !errors.Is(err, stack.ErrNoStack) {
				return err
			}
			// Kubernetes when up said so, or when there is no (readable) state but failcraft's kind cluster exists.
			kubeStack := st.Target == "k8s"
			if errors.Is(err, stack.ErrNoStack) || errors.Is(err, stack.ErrCorruptState) {
				var lerr error
				if kubeStack, lerr = a.kindManager(home).Exists(project); lerr != nil {
					_, _ = fmt.Fprintf(a.errOut, "warning: %v; assuming no kind cluster\n", lerr)
				}
			}
			if kubeStack {
				return a.downKube(cmd.Context(), home, sim, project, purge, yes)
			}
			// Only --purge reaches an own instance; its DSN is checked again before use (D6).
			var own flashsale.OwnPostgres
			var ownErr error
			var ownMy flashsale.OwnMySQL
			if purge {
				prompt := fmt.Sprintf("delete all %s data? [y/N] ", sim)
				if st.OwnMySQL != "" {
					where := "your own mysql"
					if ownMy, ownErr = flashsale.ParseOwnMySQL(cmd.Context(), st.OwnMySQL, a.lookup); ownErr == nil {
						where = ownMy.Display()
					}
					prompt = fmt.Sprintf("delete all %s data, including database %s on %s? [y/N] ", sim, flashsale.MySQLDatabase, where)
				}
				if st.OwnPostgres != "" {
					where := "your own postgres"
					if own, ownErr = flashsale.ParseOwnPostgres(cmd.Context(), st.OwnPostgres, a.lookup); ownErr == nil {
						where = own.Database + " on " + ownHostPort(own)
					}
					prompt = fmt.Sprintf("delete all %s data, including schema %s in %s? [y/N] ", sim, flashsale.OwnSchema, where)
				}
				if err := a.confirm(prompt, yes); err != nil {
					return err
				}
			}
			// Compose finds the containers by project label, so this works with no state file.
			if err := a.docker.In(stack.Dir(home, sim)).ComposeDown(cmd.Context(), project, purge); err != nil {
				return err
			}
			if purge && st.OwnPostgres != "" {
				if ownErr == nil {
					ownErr = a.purgeOwn(cmd.Context(), own)
				}
				// A refusal (e.g. a foreign schema, which is kept) never suggests dropping the schema.
				if errors.Is(ownErr, flashsale.ErrOwnRefused) {
					return exitError{code: 2, err: ownErr}
				}
				if ownErr != nil {
					return fmt.Errorf("%w; drop it by hand: DROP SCHEMA %s CASCADE;", ownErr, flashsale.OwnSchema)
				}
			}
			if purge && st.OwnMySQL != "" {
				if ownErr == nil {
					ownErr = a.purgeOwnMySQL(cmd.Context(), ownMy)
				}
				if errors.Is(ownErr, flashsale.ErrOwnRefused) {
					return exitError{code: 2, err: ownErr}
				}
				if ownErr != nil {
					return fmt.Errorf("%w; drop it by hand: DROP DATABASE %s;", ownErr, flashsale.MySQLDatabase)
				}
			}
			if purge {
				if err := stack.RemoveState(home, sim); err != nil {
					return err
				}
			}
			_, _ = fmt.Fprintf(a.out, "%s is down (project %s)\n", sim, project)
			return nil
		},
	}
	cmd.Flags().BoolVar(&purge, "purge", false, "also delete the data volumes, the saved state and an own instance's schema")
	cmd.Flags().BoolVar(&yes, "yes", false, "do not ask for confirmation")
	return cmd
}
