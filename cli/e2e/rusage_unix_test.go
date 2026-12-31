//go:build e2e && unix

package e2e

import (
	"os"
	"runtime"
	"syscall"
)

// peakRSSMiB reads a finished process's peak resident memory.
func peakRSSMiB(ps *os.ProcessState) (float64, bool) {
	ru, ok := ps.SysUsage().(*syscall.Rusage)
	if !ok {
		return 0, false
	}
	if runtime.GOOS == "darwin" {
		return float64(ru.Maxrss) / (1 << 20), true // macOS reports bytes
	}
	return float64(ru.Maxrss) / (1 << 10), true // Linux reports KiB
}
