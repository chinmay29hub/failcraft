package main

import (
	"context"
	"errors"
	"io"
	"net"
	"sync"
	"time"
)

// relayRetry bounds how long a connection waits for a replaced store pod to become ready and forwarded again.
const relayRetry = 60 * time.Second

// storeRelay is a stable 127.0.0.1 address in front of one pod port-forward. A store pod that is killed or
// replaced mid-run kills its forward; the next connection finds the dial refused, forwards to the new ready pod
// and goes on, so the stores' clients keep one address for the whole run.
// shortcut: a pod replaced while its old forward still accepts is noticed on the next refused dial only; upgrade if a store restart is ever seen to hang.
type storeRelay struct {
	pods    func(ctx context.Context) ([]string, error)
	forward func(ctx context.Context, pod string) (string, func(), error)
	// replaced, when set, runs after a connection forwarded to a replacement pod (not the first one).
	replaced func(ctx context.Context)

	mu       sync.Mutex
	upstream string
	stopFwd  func()
	gen      int

	ln     net.Listener
	once   sync.Once
	cancel context.CancelFunc
	wg     sync.WaitGroup
	conns  map[net.Conn]struct{}
}

// startStoreRelay forwards to the first ready pod and listens on a free local port.
func startStoreRelay(ctx context.Context, pods func(context.Context) ([]string, error), forward func(context.Context, string) (string, func(), error), replaced func(context.Context)) (*storeRelay, string, error) {
	r := &storeRelay{pods: pods, forward: forward, replaced: replaced}
	// A pod killed just before the run is not ready yet: wait for its replacement like a later connection does.
	rctx, cancel := context.WithTimeout(ctx, relayRetry)
	defer cancel()
	for {
		err := r.refresh(rctx, 0)
		if err == nil {
			break
		}
		select {
		case <-rctx.Done():
			return nil, "", err
		case <-time.After(500 * time.Millisecond):
		}
	}
	ln, err := (&net.ListenConfig{}).Listen(ctx, "tcp", "127.0.0.1:0")
	if err != nil {
		r.stopFwd()
		return nil, "", err
	}
	r.ln = ln
	r.conns = map[net.Conn]struct{}{}
	actx, cancel := context.WithCancel(context.WithoutCancel(ctx))
	r.cancel = cancel
	r.wg.Add(1)
	go r.accept(actx)
	return r, ln.Addr().String(), nil
}

// refresh re-forwards unless another connection already did since seen.
func (r *storeRelay) refresh(ctx context.Context, seen int) error {
	r.mu.Lock()
	defer r.mu.Unlock()
	if r.gen != seen {
		return nil
	}
	ps, err := r.pods(ctx)
	if err == nil && len(ps) == 0 {
		err = errors.New("no ready pod")
	}
	if err != nil {
		return err
	}
	up, stop, err := r.forward(ctx, ps[0])
	if err != nil {
		return err
	}
	if r.stopFwd != nil {
		r.stopFwd()
	}
	r.upstream, r.stopFwd = up, stop
	r.gen++
	if r.gen > 1 && r.replaced != nil {
		r.replaced(ctx)
	}
	return nil
}

func (r *storeRelay) dial(ctx context.Context) (net.Conn, error) {
	ctx, cancel := context.WithTimeout(ctx, relayRetry)
	defer cancel()
	for {
		r.mu.Lock()
		up, seen := r.upstream, r.gen
		r.mu.Unlock()
		conn, err := (&net.Dialer{Timeout: 5 * time.Second}).DialContext(ctx, "tcp", up)
		if err == nil {
			return conn, nil
		}
		if rerr := r.refresh(ctx, seen); rerr != nil {
			err = rerr
		}
		select {
		case <-ctx.Done():
			return nil, err
		case <-time.After(500 * time.Millisecond):
		}
	}
}

func (r *storeRelay) track(c net.Conn) {
	r.mu.Lock()
	r.conns[c] = struct{}{}
	r.mu.Unlock()
}

func (r *storeRelay) untrack(c net.Conn) {
	r.mu.Lock()
	delete(r.conns, c)
	r.mu.Unlock()
}

func (r *storeRelay) accept(ctx context.Context) {
	defer r.wg.Done()
	for {
		c, err := r.ln.Accept()
		if err != nil {
			return
		}
		r.wg.Add(1)
		go func() {
			defer r.wg.Done()
			r.track(c)
			defer r.untrack(c)
			up, err := r.dial(ctx)
			if err != nil {
				_ = c.Close()
				return
			}
			r.track(up)
			defer r.untrack(up)
			done := make(chan struct{})
			go func() { _, _ = io.Copy(up, c); _ = up.Close(); close(done) }()
			_, _ = io.Copy(c, up)
			_ = c.Close()
			_ = up.Close()
			<-done
		}()
	}
}

// stop shuts the relay down and waits for its goroutines, so no dial, refresh or copy
// outlives it (callers may then tear down what pods/forward close over).
func (r *storeRelay) stop() {
	r.once.Do(func() {
		r.cancel()
		_ = r.ln.Close()
		r.mu.Lock()
		for c := range r.conns {
			_ = c.Close()
		}
		r.mu.Unlock()
		r.wg.Wait()
		r.mu.Lock()
		defer r.mu.Unlock()
		if r.stopFwd != nil {
			r.stopFwd()
		}
	})
}
