package calibrate

import (
	"net"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"testing"
	"time"
)

// A stored config with webhooks on, a webhook_url and delayed capture: POST /admin/config merges and validates
// webhook_url against webhooks.kind, so the neutral body must reset every field. The stub above only records
// bodies; this runs the real fakepay (its handler is in an internal package of another module, so build the binary).
const busyConfig = `{"latency":{"kind":"constant","ns":7},"fail_prob":0.25,"error_prob":0.1,"unknown_outcome_prob":0.1,"rate_limit_per_s":9,
 "capture":{"kind":"delayed","after_ms":1000,"auto_void_ms":259200000},
 "pending":{"kind":"on","prob":0.1,"settle":{"kind":"constant","ns":60000000000},"settle_fail_prob":0.1,"status_check":{"first_after_ms":60000,"interval_ms":30000,"max_checks":3}},
 "webhooks":{"kind":"on","delay":{"kind":"constant","ns":1000000000},"duplicate_prob":0.1,"late_auth_prob":0.005,"late_auth_delay":{"kind":"constant","ns":600000000000}},
 "webhook_url":"http://127.0.0.1:9/webhooks/payments"}`

func TestFakepayOverheadAgainstRealFakepay(t *testing.T) {
	if testing.Short() {
		t.Skip("builds the fakepay binary")
	}
	bin := filepath.Join(t.TempDir(), "fakepay")
	build := exec.CommandContext(t.Context(), "go", "build", "-o", bin, "github.com/chinmay29hub/failcraft/services/cmd/fakepay") //nolint:gosec // fixed arguments
	if out, err := build.CombinedOutput(); err != nil {
		t.Fatalf("go build fakepay: %v\n%s", err, out)
	}
	l, err := (&net.ListenConfig{}).Listen(t.Context(), "tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	port := strconv.Itoa(l.Addr().(*net.TCPAddr).Port)
	_ = l.Close()
	cmd := exec.CommandContext(t.Context(), bin) //nolint:gosec // the binary this test just built
	cmd.Env = append(os.Environ(), "PORT="+port, "FAILCRAFT_CONFIG="+busyConfig)
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = cmd.Wait() }) // the context kills it first (LIFO: runs after cancel)
	base := "http://127.0.0.1:" + port
	c := &http.Client{Timeout: 5 * time.Second}

	getConfig := func() string {
		t.Helper()
		b, err := do(t.Context(), c, http.MethodGet, base+"/admin/config", "", nil)
		if err != nil {
			t.Fatal(err)
		}
		return string(b)
	}
	waitReady(t, c, base)
	before := getConfig()

	m, err := FakepayOverhead(t.Context(), c, base, 20)
	if err != nil {
		t.Fatalf("FakepayOverhead against a webhooks-on fakepay: %v", err)
	}
	if m.Latency.Count != 20 {
		t.Errorf("Count = %d, want 20", m.Latency.Count)
	}
	if after := getConfig(); after != before {
		t.Errorf("stored config not restored:\n before %s\n after  %s", before, after)
	}
}

func waitReady(t *testing.T, c *http.Client, base string) {
	t.Helper()
	for range 100 {
		if _, err := do(t.Context(), c, http.MethodGet, base+"/readyz", "", nil); err == nil {
			return
		}
		time.Sleep(100 * time.Millisecond)
	}
	t.Fatal("fakepay did not become ready")
}
