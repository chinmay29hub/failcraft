//go:build e2e && !unix

package e2e

import "os"

// peakRSSMiB is unavailable off Unix: Windows has no Maxrss, so the CLI's peak RAM goes unrecorded.
func peakRSSMiB(*os.ProcessState) (float64, bool) { return 0, false }
