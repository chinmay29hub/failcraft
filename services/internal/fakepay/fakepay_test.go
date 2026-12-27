package fakepay

import (
	"bytes"
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"slices"
	"strings"
	"sync"
	"testing"

	"github.com/chinmay29hub/failcraft/services/internal/dist"
)

type vectors struct {
	Version int     `json:"version"`
	Cases   []vcase `json:"cases"`
}

type vcase struct {
	Name   string          `json:"name"`
	Seed   string          `json:"seed"`
	Config json.RawMessage `json:"config"`
	Steps  []step          `json:"steps"`
}

type step struct {
	Op             string          `json:"op"`
	Key            string          `json:"key"`
	Order          uint64          `json:"order"`
	Buyer          uint32          `json:"buyer"`
	Amount         uint64          `json:"amount"`
	Count          int             `json:"count"`
	Seed           string          `json:"seed"`
	Config         json.RawMessage `json:"config"`
	Expect         json.RawMessage `json:"expect"`
	ExpectStatuses []int           `json:"expect_statuses"`
}

type payExpect struct {
	Status        int    `json:"status"`
	PaymentStatus string `json:"payment_status"`
	Code          string `json:"code"`
	SameBodyAs    *int   `json:"same_body_as"`
	NoResponse    bool   `json:"no_response"`
}

type snapExpect struct {
	Payments []struct {
		Key    string `json:"key"`
		Status string `json:"status"`
	} `json:"payments"`
	Inflight int `json:"inflight"`
}

func strictUnmarshal(t *testing.T, data []byte, v any) {
	t.Helper()
	dec := json.NewDecoder(bytes.NewReader(data))
	dec.DisallowUnknownFields()
	if err := dec.Decode(v); err != nil {
		t.Fatal(err)
	}
}

// keep-alives off: net/http replays an Idempotency-Key POST on a reused connection when the server drops it.
var client = &http.Client{Transport: &http.Transport{DisableKeepAlives: true}}

func post(url, key string, body any) (int, []byte, error) {
	b, _ := json.Marshal(body)
	req, _ := http.NewRequestWithContext(context.Background(), http.MethodPost, url, bytes.NewReader(b))
	if key != "" {
		req.Header.Set("Idempotency-Key", key)
	}
	resp, err := client.Do(req)
	if err != nil {
		return 0, nil, err
	}
	defer func() { _ = resp.Body.Close() }()
	var out bytes.Buffer
	_, _ = out.ReadFrom(resp.Body)
	return resp.StatusCode, out.Bytes(), nil
}

func TestConformanceVectors(t *testing.T) {
	raw, err := os.ReadFile("../../../testdata/conformance/fakepay.json")
	if err != nil {
		t.Fatal(err)
	}
	var v vectors
	strictUnmarshal(t, raw, &v)
	if v.Version != 1 || len(v.Cases) != 7 {
		t.Fatalf("version %d, %d cases", v.Version, len(v.Cases))
	}
	for _, c := range v.Cases {
		t.Run(c.Name, func(t *testing.T) {
			cfg, err := ParseConfig(c.Config)
			if err != nil {
				t.Fatal(err)
			}
			ts := httptest.NewServer(New(cfg).Handler())
			defer ts.Close()
			if c.Seed != "" {
				if code, b, err := post(ts.URL+"/admin/reset", "", map[string]string{"seed": c.Seed}); err != nil || code != 200 {
					t.Fatalf("reset: %d %s %v", code, b, err)
				}
			}
			bodies := make([][]byte, len(c.Steps))
			for i, s := range c.Steps {
				pay := func() (int, []byte, error) {
					return post(ts.URL+"/v1/payments", s.Key, map[string]any{"order": s.Order, "buyer": max(s.Buyer, 1), "amount": s.Amount})
				}
				switch s.Op {
				case "pay":
					var e payExpect
					strictUnmarshal(t, s.Expect, &e)
					code, body, err := pay()
					if e.NoResponse {
						if err == nil {
							t.Fatalf("step %d: got response %d %s", i, code, body)
						}
						continue
					}
					if err != nil {
						t.Fatalf("step %d: %v", i, err)
					}
					bodies[i] = body
					var got struct {
						Status string `json:"status"`
						Error  struct{ Code string }
					}
					_ = json.Unmarshal(body, &got)
					if code != e.Status || got.Error.Code != e.Code || got.Status != e.PaymentStatus {
						t.Fatalf("step %d: got %d %s, want %+v", i, code, body, e)
					}
					if e.SameBodyAs != nil && !bytes.Equal(body, bodies[*e.SameBodyAs]) {
						t.Fatalf("step %d: body %s differs from step %d: %s", i, body, *e.SameBodyAs, bodies[*e.SameBodyAs])
					}
				case "pay_concurrent":
					var mu sync.Mutex
					var wg sync.WaitGroup
					var got []int
					for range s.Count {
						wg.Go(func() {
							code, _, _ := pay()
							mu.Lock()
							got = append(got, code)
							mu.Unlock()
						})
					}
					wg.Wait()
					slices.Sort(got)
					want := slices.Sorted(slices.Values(s.ExpectStatuses))
					if !slices.Equal(got, want) {
						t.Fatalf("step %d: statuses %v, want %v", i, got, want)
					}
				case "config":
					if code, b, err := post(ts.URL+"/admin/config", "", s.Config); err != nil || code != 200 {
						t.Fatalf("step %d: config %d %s %v", i, code, b, err)
					}
				case "reset":
					if code, b, err := post(ts.URL+"/admin/reset", "", map[string]string{"seed": s.Seed}); err != nil || code != 200 {
						t.Fatalf("step %d: reset %d %s %v", i, code, b, err)
					}
				case "snapshot":
					var e snapExpect
					strictUnmarshal(t, s.Expect, &e)
					req, _ := http.NewRequestWithContext(context.Background(), http.MethodGet, ts.URL+"/admin/snapshot", nil)
					resp, err := client.Do(req)
					if err != nil {
						t.Fatal(err)
					}
					var snap struct {
						Payments []struct{ Key, Status string }
						Inflight int
					}
					err = json.NewDecoder(resp.Body).Decode(&snap)
					_ = resp.Body.Close()
					if err != nil {
						t.Fatal(err)
					}
					if len(snap.Payments) != len(e.Payments) || snap.Inflight != e.Inflight {
						t.Fatalf("step %d: snapshot %+v, want %+v", i, snap, e)
					}
					for j, p := range e.Payments {
						if snap.Payments[j].Key != p.Key || snap.Payments[j].Status != p.Status {
							t.Fatalf("step %d: payment %d is %+v, want %+v", i, j, snap.Payments[j], p)
						}
					}
				default:
					t.Fatalf("step %d: unknown op %q", i, s.Op)
				}
			}
		})
	}
}

func TestConfigFixtureDecodesStrictly(t *testing.T) {
	raw, err := os.ReadFile("../../../testdata/real/fakepay-config.json")
	if err != nil {
		t.Fatal(err)
	}
	cfg, err := ParseConfig(raw)
	if err != nil {
		t.Fatal(err)
	}
	if cfg.BoxID != "pay" || cfg.Latency.Kind != "constant" || cfg.Latency.Ns != 2_000_000 || cfg.FailProb != 0.1 || cfg.ErrorProb != 0 || cfg.UnknownProb != 0 {
		t.Fatalf("got %+v", cfg)
	}
	extra := strings.Replace(string(raw), `"box_id"`, `"extra": 1, "box_id"`, 1)
	if _, err := ParseConfig([]byte(extra)); err == nil {
		t.Fatal("extra field accepted")
	}
	bad := strings.Replace(string(raw), `"fail_prob": 0.1`, `"fail_prob": 1.5`, 1)
	if bad == string(raw) {
		t.Fatal("fixture no longer holds fail_prob 0.1; update the test")
	}
	if _, err := ParseConfig([]byte(bad)); err == nil {
		t.Fatal("fail_prob 1.5 accepted")
	}
}

func TestBadKeyIs400(t *testing.T) {
	ts := httptest.NewServer(New(Config{BoxID: "pay", Latency: dist.Dist{Kind: "constant"}}).Handler())
	defer ts.Close()
	body := map[string]any{"order": 1, "buyer": 1, "amount": 1}
	for _, key := range []string{"", "has space", "bad/slash", strings.Repeat("a", 129)} {
		if code, b, err := post(ts.URL+"/v1/payments", key, body); err != nil || code != 400 {
			t.Errorf("key %q: %d %s %v", key, code, b, err)
		}
	}
	if code, _, _ := post(ts.URL+"/v1/payments", strings.Repeat("a", 128), body); code != 200 {
		t.Errorf("128-char key: %d", code)
	}
	if code, _, _ := post(ts.URL+"/v1/payments", "k", map[string]any{"order": 1, "bogus": 1}); code != 400 {
		t.Errorf("unknown body field: %d", code)
	}
}
