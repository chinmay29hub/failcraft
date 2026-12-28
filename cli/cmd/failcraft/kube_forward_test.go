package main

import (
	"context"
	"io"
	"net"
	"sync"
	"testing"
	"time"
)

// echoServer answers every connection with its own name, as a stand-in for a store pod's forward.
func echoServer(t *testing.T, name string) (net.Listener, string) {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			_, _ = c.Write([]byte(name))
			_ = c.Close()
		}
	}()
	t.Cleanup(func() { _ = ln.Close() })
	return ln, ln.Addr().String()
}

func readName(t *testing.T, addr string) string {
	t.Helper()
	c, err := net.Dial("tcp", addr)
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = c.Close() }()
	b, _ := io.ReadAll(c)
	return string(b)
}

// A store pod that is killed and replaced mid-run: the relay's address stays, and the next connection reaches the
// new pod through a new forward.
func TestStoreRelayReforwardsToReplacementPod(t *testing.T) {
	ln1, addr1 := echoServer(t, "pod-1")
	_, addr2 := echoServer(t, "pod-2")
	var mu sync.Mutex
	pods, forwards, stops, replaced := []string{"pod-1"}, 0, 0, 0
	relay, addr, err := startStoreRelay(t.Context(),
		func(context.Context) ([]string, error) { mu.Lock(); defer mu.Unlock(); return pods, nil },
		func(_ context.Context, pod string) (string, func(), error) {
			mu.Lock()
			defer mu.Unlock()
			forwards++
			up := map[string]string{"pod-1": addr1, "pod-2": addr2}[pod]
			return up, func() { mu.Lock(); stops++; mu.Unlock() }, nil
		}, func(context.Context) { mu.Lock(); replaced++; mu.Unlock() })
	if err != nil {
		t.Fatal(err)
	}
	defer relay.stop()
	if got := readName(t, addr); got != "pod-1" {
		t.Fatalf("first connection reached %q", got)
	}
	_ = ln1.Close() // the pod dies: its forward refuses
	mu.Lock()
	pods = []string{"pod-2"}
	mu.Unlock()
	if got := readName(t, addr); got != "pod-2" {
		t.Fatalf("connection after the replacement reached %q", got)
	}
	mu.Lock()
	defer mu.Unlock()
	if replaced != 1 { // the first forward is not a replacement
		t.Fatalf("replaced hook ran %d times, want 1", replaced)
	}
	if forwards != 2 || stops != 1 {
		t.Fatalf("forwards %d, stopped %d: want 2 and 1 (the dead one)", forwards, stops)
	}
}

// Checkouts that read a store through a killed pod turn ready once the proxies are bounced: the start waits for them.
func TestWaitCheckoutsPollsUntilReady(t *testing.T) {
	calls := 0
	got, err := waitCheckouts(t.Context(), func(context.Context) ([]string, error) {
		calls++
		if calls < 2 {
			return nil, nil
		}
		return []string{"checkout-a"}, nil
	}, 5*time.Second)
	if err != nil || len(got) != 1 || calls != 2 {
		t.Fatalf("got %v after %d calls, err %v", got, calls, err)
	}
	if _, err := waitCheckouts(t.Context(), func(context.Context) ([]string, error) { return nil, nil }, 100*time.Millisecond); err == nil {
		t.Fatal("no checkout ever ready: want an error")
	}
}

// A killed store pod's replacement is noticed by polling alone, with no connection through the relay.
func TestWatchReplacedFiresOncePerNewReadyPod(t *testing.T) {
	var mu sync.Mutex
	pods, bounced := []string{"a"}, make(chan struct{}, 4)
	list := func(context.Context) ([]string, error) {
		mu.Lock()
		defer mu.Unlock()
		return pods, nil
	}
	set := func(p ...string) { mu.Lock(); pods = p; mu.Unlock() }
	go watchReplaced(t.Context(), list, time.Millisecond, func() { bounced <- struct{}{} })
	wait := func(want int) {
		t.Helper()
		time.Sleep(50 * time.Millisecond)
		if len(bounced) != want {
			t.Fatalf("bounces = %d, want %d", len(bounced), want)
		}
	}
	wait(0)
	set() // killed, none ready yet
	wait(0)
	set("b")
	wait(1)
	set("b")
	wait(1)
}
