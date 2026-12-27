package main

import (
	"context"
	"fmt"
	"io"
	"os/exec"
	"runtime"
)

// browserArgv is the command that opens url in the default browser.
func browserArgv(goos, url string) []string {
	switch goos {
	case "darwin":
		return []string{"open", url}
	case "windows":
		return []string{"rundll32", "url.dll,FileProtocolHandler", url}
	default:
		return []string{"xdg-open", url}
	}
}

// openBrowser starts the browser and does not wait for it. A failure only prints a note: the URL is on screen.
func openBrowser(ctx context.Context, errOut io.Writer, url string) {
	argv := browserArgv(runtime.GOOS, url)
	// WithoutCancel: stopping the UI must not kill a browser that xdg-open became.
	cmd := exec.CommandContext(context.WithoutCancel(ctx), argv[0], argv[1:]...) //nolint:gosec // fixed launcher, argv list, no shell
	if err := cmd.Start(); err != nil {
		_, _ = fmt.Fprintf(errOut, "could not open a browser (%v): open the URL above\n", err)
		return
	}
	go func() { _ = cmd.Wait() }()
}
