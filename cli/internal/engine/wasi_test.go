package engine

import (
	"context"
	"encoding/binary"
	"strings"
	"testing"
)

// wasiModule assembles a tiny WASI module whose _start writes msg to fd (1 stdout, 2 stderr) and then traps
// (unreachable) or returns: a stand-in for a Rust panic, or for an engine that drifted from the Go mirror.
func wasiModule(fd byte, msg string, trap bool) []byte {
	uleb := func(n int) []byte { // the sizes here stay far below 2^28
		var b []byte
		for {
			c := byte(n & 0x7f)
			n >>= 7
			if n == 0 {
				return append(b, c)
			}
			b = append(b, c|0x80)
		}
	}
	vec := func(b []byte) []byte { return append(uleb(len(b)), b...) }
	section := func(id byte, content ...byte) []byte { return append([]byte{id}, vec(content)...) }
	name := func(s string) []byte { return vec([]byte(s)) }
	cat := func(parts ...[]byte) (out []byte) {
		for _, p := range parts {
			out = append(out, p...)
		}
		return out
	}

	end := byte(0x0b) // return normally
	if trap {
		end = 0x00 // unreachable, then the body's end below
	}
	body := []byte{0x00, // no locals
		0x41, fd, 0x41, 0x00, 0x41, 0x01, 0x41, 0x10, // fd_write(fd, iovs=0, 1 iov, nwritten=16)
		0x10, 0x00, 0x1a, end, 0x0b}
	if !trap {
		body = body[:len(body)-1]
	}
	iov := make([]byte, 24) // {ptr 24, len}, then nwritten at 16; the message starts at 24
	binary.LittleEndian.PutUint32(iov[0:], 24)
	binary.LittleEndian.PutUint32(iov[4:], uint32(len(msg))) //nolint:gosec // short test strings
	data := append(iov, msg...)

	return cat(
		[]byte{0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00},
		section(1, cat([]byte{0x02}, []byte{0x60, 0x04, 0x7f, 0x7f, 0x7f, 0x7f, 0x01, 0x7f}, []byte{0x60, 0x00, 0x00})...),
		section(2, cat([]byte{0x01}, name("wasi_snapshot_preview1"), name("fd_write"), []byte{0x00, 0x00})...),
		section(3, 0x01, 0x01),
		section(5, 0x01, 0x00, 0x01),
		section(7, cat([]byte{0x02}, name("memory"), []byte{0x02, 0x00}, name("_start"), []byte{0x00, 0x01})...),
		section(10, cat([]byte{0x01}, vec(body))...),
		section(11, cat([]byte{0x01, 0x00, 0x41, 0x00, 0x0b}, vec(data))...),
	)
}

func newTestModule(t *testing.T, wasm []byte) *Engine {
	t.Helper()
	e, err := New(t.Context(), wasm)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = e.Close(context.Background()) })
	return e
}

// A Rust panic prints its message to stderr, then traps: the error must carry the message.
func TestTrapErrorCarriesStderr(t *testing.T) {
	e := newTestModule(t, wasiModule(2, "panicked at 'boom'\n", true))
	_, err := e.call(t.Context(), "run", nil)
	if err == nil || !strings.Contains(err.Error(), "panicked at 'boom'") {
		t.Fatalf("err = %v", err)
	}
}

// The done summary is decoded as strictly as Info and Schedule: an unknown field is an error.
func TestRunDecodesDoneStrictly(t *testing.T) {
	for _, line := range []string{
		`{"type":"done","summary":{"sim":"flashsale","bogus":1}}`,
		`{"type":"done","summary":{"sim":"flashsale"},"extra":true}`,
	} {
		e := newTestModule(t, wasiModule(1, line+"\n", false))
		if _, _, err := e.Run(t.Context(), nil); err == nil || !strings.Contains(err.Error(), "unknown field") {
			t.Errorf("%s: err = %v", line, err)
		}
	}
	e := newTestModule(t, wasiModule(1, `{"type":"done","summary":{"sim":"flashsale"}}`+"\n", false))
	if s, _, err := e.Run(t.Context(), nil); err != nil || s.Sim != "flashsale" {
		t.Fatalf("a well-formed done: (%+v, %v)", s, err)
	}
}
