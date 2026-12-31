package flashsale

import (
	"context"
	"net"
	"strconv"
	"testing"
	"time"
)

// A host that accepts the connection and never answers must not hang the first look for long.
func TestInspectOwnGivesUpOnASilentServer(t *testing.T) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = ln.Close() }()
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			defer func() { _ = c.Close() }() // held open, never written to
		}
	}()
	old := ownConnectTimeout
	ownConnectTimeout = 300 * time.Millisecond
	t.Cleanup(func() { ownConnectTimeout = old })
	addr := ln.Addr().(*net.TCPAddr)
	o, err := ParseOwnPostgres(context.Background(), "postgres://u@127.0.0.1:"+strconv.Itoa(addr.Port)+"/d", fakeLookup(nil))
	if err != nil {
		t.Fatal(err)
	}
	m, err := ParseOwnMySQL(context.Background(), "u:p@tcp(127.0.0.1:"+strconv.Itoa(addr.Port)+")/d", fakeLookup(nil))
	if err != nil {
		t.Fatal(err)
	}
	for name, inspect := range map[string]func() error{
		"postgres": func() error { _, err := InspectOwn(context.Background(), o); return err },
		"mysql":    func() error { _, err := InspectOwnMySQL(context.Background(), m); return err },
	} {
		start := time.Now()
		if err := inspect(); err == nil {
			t.Errorf("%s: connected to a silent server", name)
		}
		if d := time.Since(start); d > 5*time.Second {
			t.Errorf("%s: took %s, want about %s", name, d, ownConnectTimeout)
		}
	}
}
