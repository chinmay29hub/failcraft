package main

import (
	"bytes"
	"fmt"
	"strings"
	"testing"
)

func testApp() (*app, *bytes.Buffer, *bytes.Buffer) {
	out, errOut := &bytes.Buffer{}, &bytes.Buffer{}
	return &app{in: strings.NewReader(""), out: out, errOut: errOut}, out, errOut
}

func TestVersionFlag(t *testing.T) {
	a, out, _ := testApp()
	if code := run([]string{"--version"}, a); code != 0 {
		t.Fatalf("exit %d", code)
	}
	if got := out.String(); got != "failcraft version dev\n" {
		t.Fatalf("got %q", got)
	}
}

func TestUnknownCommandExits1(t *testing.T) {
	a, _, errOut := testApp()
	if code := run([]string{"nope"}, a); code != 1 {
		t.Fatalf("exit %d", code)
	}
	if !strings.Contains(errOut.String(), `unknown command "nope"`) {
		t.Fatalf("got %q", errOut.String())
	}
}

func TestExitCodeUnwraps(t *testing.T) {
	if got := exitCode(fmt.Errorf("x: %w", exitError{code: 3})); got != 3 {
		t.Fatalf("got %d", got)
	}
	if got := exitCode(nil); got != 0 {
		t.Fatalf("got %d", got)
	}
	if got := exitCode(fmt.Errorf("plain")); got != 1 {
		t.Fatalf("got %d", got)
	}
}
