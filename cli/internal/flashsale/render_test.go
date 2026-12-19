package flashsale

import (
	"bytes"
	"encoding/json"
	"io/fs"
	"net/netip"
	"os"
	"reflect"
	"strings"
	"testing"

	"github.com/jackc/pgx/v5/pgconn"

	"github.com/chinmay29hub/failcraft/cli/internal/images"
	"github.com/chinmay29hub/failcraft/cli/internal/preflight"
	"github.com/chinmay29hub/failcraft/cli/internal/stack"
)

var testSecrets = stack.Secrets{PGSuper: strings.Repeat("a", 32), PGApp: strings.Repeat("b", 32),
	Valkey: strings.Repeat("c", 32), RabbitMQ: strings.Repeat("d", 32), GateKey: strings.Repeat("e", 32)}

const goldenPath = "testdata/compose-preset1.golden.json"

func renderOpts(t *testing.T) RenderOptions {
	t.Helper()
	tbl, err := images.Load()
	if err != nil {
		t.Fatal(err)
	}
	return RenderOptions{Images: tbl, Secrets: testSecrets}
}

func servicesOf(t *testing.T, raw json.RawMessage) []stack.Service {
	t.Helper()
	svcs, err := Services(mustDesign(t, raw), renderOpts(t))
	if err != nil {
		t.Fatal(err)
	}
	return svcs
}

func byName(t *testing.T, svcs []stack.Service, name string) stack.Service {
	t.Helper()
	for _, s := range svcs {
		if s.Name == name {
			return s
		}
	}
	t.Fatalf("no service %q in %v", name, names(svcs))
	return stack.Service{}
}

func names(svcs []stack.Service) []string {
	var out []string
	for _, s := range svcs {
		out = append(out, s.Name)
	}
	return out
}

// composeOf renders raw and returns the Compose document's services as generic JSON.
func composeOf(t *testing.T, raw json.RawMessage) map[string]map[string]any {
	t.Helper()
	b, err := stack.RenderCompose("failcraft-flashsale", servicesOf(t, raw))
	if err != nil {
		t.Fatal(err)
	}
	var doc struct {
		Services map[string]map[string]any `json:"services"`
	}
	if err := json.Unmarshal(b, &doc); err != nil {
		t.Fatal(err)
	}
	return doc.Services
}

func setBox(t *testing.T, raw json.RawMessage, id string, f func(box map[string]any)) json.RawMessage {
	t.Helper()
	return edit(t, raw, func(b, l []any) ([]any, []any) {
		for _, x := range b {
			if m := x.(map[string]any); m["id"] == id {
				f(m)
			}
		}
		return b, l
	})
}

func jsonOf(t *testing.T, b []byte) any {
	t.Helper()
	var v any
	if err := json.Unmarshal(b, &v); err != nil {
		t.Fatalf("%v in %s", err, b)
	}
	return v
}

func TestRenderPreset1Golden(t *testing.T) {
	got, err := stack.RenderCompose("failcraft-"+SimID, servicesOf(t, presetRaw(t, 1)))
	if err != nil {
		t.Fatal(err)
	}
	if os.Getenv("UPDATE_GOLDENS") != "" {
		if err := os.WriteFile(goldenPath, got, 0o600); err != nil {
			t.Fatal(err)
		}
	}
	want, err := os.ReadFile(goldenPath)
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(got, want) {
		t.Fatalf("compose output differs from %s (UPDATE_GOLDENS=1 rewrites it)", goldenPath)
	}
}

func TestOnlyDesignBoxesStart(t *testing.T) {
	raw := edit(t, presetRaw(t, 1), func(b, l []any) ([]any, []any) {
		var bs, ls []any
		for _, x := range b {
			if x.(map[string]any)["kind"] != "payment" {
				bs = append(bs, x)
			}
		}
		for _, x := range l {
			if x.(map[string]any)["role"] != "payment_provider" {
				ls = append(ls, x)
			}
		}
		return bs, ls
	})
	svcs := servicesOf(t, raw)
	if got := names(svcs); !reflect.DeepEqual(got, []string{"lb", "checkout-1", "checkout-2", "pg", "fc-toxiproxy"}) {
		t.Fatalf("services = %v", got)
	}
	var cfg map[string]any
	if err := json.Unmarshal([]byte(byName(t, svcs, "checkout-1").Env["FAILCRAFT_CONFIG"]), &cfg); err != nil {
		t.Fatal(err)
	}
	if v, ok := cfg["payment"]; !ok || v != nil {
		t.Errorf(`"payment" = %v (present %v), want null`, v, ok)
	}
	if strings.Contains(byName(t, svcs, "fc-toxiproxy").Files[0].Content, "payment_provider") {
		t.Error("toxiproxy proxies a payment provider that is not in the design")
	}
}

func TestReplicasBecomeServices(t *testing.T) {
	raw := setBox(t, presetRaw(t, 1), "checkout", func(b map[string]any) { b["replicas"] = 3 })
	svcs := servicesOf(t, raw)
	for _, n := range []string{"checkout-1", "checkout-2", "checkout-3"} {
		byName(t, svcs, n)
	}
	if slicesContain(names(svcs), "checkout-4") || slicesContain(names(svcs), "checkout") {
		t.Errorf("unexpected services %v", names(svcs))
	}
	conf := byName(t, svcs, "lb").Files[0].Content
	if n := strings.Count(conf, "server checkout-"); n != 3 {
		t.Errorf("upstream has %d servers:\n%s", n, conf)
	}
	deps := byName(t, svcs, "lb").DependsOn
	if len(deps) != 3 || deps["checkout-3"] != "service_healthy" {
		t.Errorf("lb depends on %v", deps)
	}
}

func slicesContain(s []string, v string) bool {
	for _, x := range s {
		if x == v {
			return true
		}
	}
	return false
}

func TestLBAlgorithms(t *testing.T) {
	for algo, want := range map[string]string{
		"round_robin": "upstream checkout {\n    server",
		"least_conn":  "upstream checkout {\n    least_conn;\n    server",
		"p2c":         "upstream checkout {\n    random two least_conn;\n    server",
	} {
		raw := setBox(t, presetRaw(t, 1), "lb", func(b map[string]any) { b["algorithm"] = algo })
		if conf := byName(t, servicesOf(t, raw), "lb").Files[0].Content; !strings.Contains(conf, want) {
			t.Errorf("%s: config lacks %q:\n%s", algo, want, conf)
		}
	}
	raw := setBox(t, presetRaw(t, 1), "lb", func(b map[string]any) { b["algorithm"] = "ip_hash" })
	if _, err := Services(mustDesign(t, raw), renderOpts(t)); err == nil {
		t.Error("unknown algorithm accepted")
	}
}

func TestNginxNeverRetriesPosts(t *testing.T) {
	lb := byName(t, servicesOf(t, presetRaw(t, 1)), "lb")
	if len(lb.Files) != 1 || lb.Files[0].Target != "/etc/nginx/nginx.conf" {
		t.Fatalf("files = %+v", lb.Files)
	}
	for _, want := range []string{
		"proxy_next_upstream off;", "proxy_ignore_client_abort on;", "events { worker_connections 4096; }",
		"access_log off;", "keepalive 128;", "location = /fc-health { return 200; }", "proxy_read_timeout 120s;",
		`proxy_set_header Connection "";`, "proxy_http_version 1.1;", "proxy_pass http://checkout;",
	} {
		if !strings.Contains(lb.Files[0].Content, want) {
			t.Errorf("nginx.conf lacks %q", want)
		}
	}
}

func TestPortsBindLoopbackOnly(t *testing.T) {
	seen := 0
	for name, s := range composeOf(t, presetRaw(t, 1)) {
		ports, _ := s["ports"].([]any)
		if len(ports) == 0 {
			t.Errorf("%s publishes no port", name)
		}
		for _, p := range ports {
			seen++
			if !strings.HasPrefix(p.(string), "127.0.0.1::") {
				t.Errorf("%s publishes %q", name, p)
			}
		}
	}
	if seen == 0 {
		t.Fatal("no ports")
	}
}

func TestImagesPinnedOrDev(t *testing.T) {
	devRef := ""
	tbl := renderOpts(t).Images
	if im := tbl["failcraft-services"]; im.DevRef != "" {
		devRef = im.DevRef
	}
	for name, s := range composeOf(t, presetRaw(t, 1)) {
		img := s["image"].(string)
		switch {
		case strings.Contains(img, "@sha256:"):
			if s["pull_policy"] != nil {
				t.Errorf("%s: pinned image has pull_policy %v", name, s["pull_policy"])
			}
		case img == devRef && s["pull_policy"] == "never":
		default:
			t.Errorf("%s: image %q is neither pinned nor the dev ref with pull_policy never", name, img)
		}
	}
}

// The postgres entrypoint chowns PGDATA as root, then drops to uid 999 (gosu), so it keeps exactly these five.
func TestPostgresHardened(t *testing.T) {
	pg := byName(t, servicesOf(t, presetRaw(t, 1)), "pg")
	if !pg.Hardened || !reflect.DeepEqual(pg.CapAdd, []string{"CHOWN", "DAC_OVERRIDE", "FOWNER", "SETGID", "SETUID"}) {
		t.Errorf("pg hardened=%v cap_add=%v", pg.Hardened, pg.CapAdd)
	}
}

func TestPostgresTuning(t *testing.T) {
	pg := composeOf(t, presetRaw(t, 1))["pg"]
	wantCmd := []any{"postgres", "-c", "max_connections=103", "-c", "superuser_reserved_connections=3"}
	if !reflect.DeepEqual(pg["command"], wantCmd) {
		t.Errorf("command = %v", pg["command"])
	}
	if pg["cpus"] != float64(4) {
		t.Errorf("cpus = %v", pg["cpus"])
	}
	if !reflect.DeepEqual(pg["volumes"], []any{"pg-data:/var/lib/postgresql"}) {
		t.Errorf("volumes = %v", pg["volumes"])
	}
	env := pg["environment"].(map[string]any)
	if env["POSTGRES_USER"] != "failcraft" || env["POSTGRES_DB"] != "failcraft" || env["POSTGRES_PASSWORD"] != testSecrets.PGSuper {
		t.Errorf("env = %v", env)
	}
	hc := pg["healthcheck"].(map[string]any)
	if !reflect.DeepEqual(hc["test"], []any{"CMD", "pg_isready", "-h", "127.0.0.1", "-U", "failcraft", "-d", "failcraft"}) ||
		hc["interval"] != "1s" || hc["timeout"] != "3s" || hc["retries"] != float64(120) {
		t.Errorf("healthcheck = %v", hc)
	}
}

func TestCheckoutGoesThroughToxiproxy(t *testing.T) {
	svcs := servicesOf(t, presetRaw(t, 1))
	co := byName(t, svcs, "checkout-2")
	wantDSN := "postgres://failcraft_app:" + testSecrets.PGApp + "@fc-toxiproxy:15432/failcraft?sslmode=disable&application_name=failcraft-checkout"
	if co.Env["FAILCRAFT_DSN"] != wantDSN {
		t.Errorf("DSN = %q", co.Env["FAILCRAFT_DSN"])
	}
	var cfg struct {
		Replica int `json:"replica"`
		Payment struct{ URL string }
	}
	if err := json.Unmarshal([]byte(co.Env["FAILCRAFT_CONFIG"]), &cfg); err != nil {
		t.Fatal(err)
	}
	if cfg.Payment.URL != "http://fc-toxiproxy:18080" || cfg.Replica != 2 {
		t.Errorf("config = %+v", cfg)
	}
	want := map[string]string{"pg": "service_healthy", "pay": "service_healthy", "fc-toxiproxy": "service_started"}
	if !reflect.DeepEqual(co.DependsOn, want) {
		t.Errorf("depends_on = %v", co.DependsOn)
	}
	tp := byName(t, svcs, "fc-toxiproxy")
	var proxies []map[string]any
	if err := json.Unmarshal([]byte(tp.Files[0].Content), &proxies); err != nil {
		t.Fatal(err)
	}
	wantProxies := []map[string]any{
		{"name": "stock_store-pg", "listen": "0.0.0.0:15432", "upstream": "pg:5432", "enabled": true},
		{"name": "payment_provider-pay", "listen": "0.0.0.0:18080", "upstream": "pay:8080", "enabled": true},
	}
	if !reflect.DeepEqual(proxies, wantProxies) {
		t.Errorf("proxies = %v", proxies)
	}
	if tp.Files[0].Target != "/config/toxiproxy.json" || !reflect.DeepEqual(tp.Ports, []int{8474}) ||
		!reflect.DeepEqual(tp.Command, []string{"-host=0.0.0.0", "-config=/config/toxiproxy.json"}) {
		t.Errorf("toxiproxy = %+v", tp)
	}
	if ProxyName("stock_store", "pg") != "stock_store-pg" {
		t.Error("ProxyName")
	}
}

func readFixture(t *testing.T, name string) any {
	t.Helper()
	b, err := fs.ReadFile(os.DirFS("../../../testdata/real"), name)
	if err != nil {
		t.Fatal(err)
	}
	return jsonOf(t, b)
}

func TestCheckoutConfigMatchesFixture(t *testing.T) {
	fix := readFixture(t, "checkout-config.json").(map[string]any)
	inner := fix["checkout"].(map[string]any)
	raw := presetRaw(t, 1)
	raw = setBox(t, raw, "checkout", func(b map[string]any) {
		for k, v := range inner {
			b[k] = v
		}
	})
	raw = setBox(t, raw, "pay", func(b map[string]any) { b["timeout_ms"] = 1000 })
	got := jsonOf(t, []byte(byName(t, servicesOf(t, raw), "checkout-1").Env["FAILCRAFT_CONFIG"]))
	if !reflect.DeepEqual(got, fix) {
		t.Errorf("FAILCRAFT_CONFIG = %v\nfixture = %v", got, fix)
	}
}

func TestFakepayConfigMatchesFixture(t *testing.T) {
	raw := setBox(t, presetRaw(t, 1), "pay", func(b map[string]any) {
		b["latency"] = map[string]any{"kind": "constant", "ns": 2000000}
		b["fail_prob"] = 0.1
	})
	pay := byName(t, servicesOf(t, raw), "pay")
	if !reflect.DeepEqual(jsonOf(t, []byte(pay.Env["FAILCRAFT_CONFIG"])), readFixture(t, "fakepay-config.json")) {
		t.Errorf("FAILCRAFT_CONFIG = %s", pay.Env["FAILCRAFT_CONFIG"])
	}
	if !reflect.DeepEqual(pay.Command, []string{"/fakepay"}) || !reflect.DeepEqual(pay.Health.Test, []string{"CMD", "/fakepay", "health"}) {
		t.Errorf("fakepay = %+v", pay)
	}
}

func TestHardening(t *testing.T) {
	doc := composeOf(t, presetRaw(t, 1))
	for name, s := range doc {
		if !reflect.DeepEqual(s["cap_drop"], []any{"ALL"}) || !reflect.DeepEqual(s["security_opt"], []any{"no-new-privileges:true"}) {
			t.Errorf("%s: hardening = %v %v", name, s["cap_drop"], s["security_opt"])
		}
		// postgres keeps Docker's default stop grace so a fast shutdown can finish its checkpoint
		if wantGrace := name != "pg"; (s["stop_grace_period"] == "2s") != wantGrace || (s["stop_grace_period"] != nil) != wantGrace {
			t.Errorf("%s: stop_grace_period = %v", name, s["stop_grace_period"])
		}
		if wantAdd := name == "pg"; (s["cap_add"] != nil) != wantAdd {
			t.Errorf("%s: cap_add = %v", name, s["cap_add"])
		}
	}
}

func TestEveryServiceCarriesLabelsAndNoRestart(t *testing.T) {
	for name, s := range composeOf(t, presetRaw(t, 1)) {
		l := s["labels"].(map[string]any)
		if l["dev.failcraft.sim"] != "flashsale" || l["dev.failcraft.kind"] == "" || l["dev.failcraft.box"] == nil || s["restart"] != "no" {
			t.Errorf("%s: labels %v restart %v", name, l, s["restart"])
		}
	}
	l := composeOf(t, presetRaw(t, 1))["checkout-1"]["labels"].(map[string]any)
	if l["dev.failcraft.box"] != "checkout" || l["dev.failcraft.kind"] != "checkout" {
		t.Errorf("checkout labels = %v", l)
	}
}

func TestInfraNameCollision(t *testing.T) {
	raw := setBox(t, presetRaw(t, 1), "pay", func(b map[string]any) { b["id"] = "fc-toxiproxy" })
	raw = edit(t, raw, func(b, l []any) ([]any, []any) {
		for _, x := range l {
			if m := x.(map[string]any); m["to"] == "pay" {
				m["to"] = "fc-toxiproxy"
			}
		}
		return b, l
	})
	_, err := Services(mustDesign(t, raw), renderOpts(t))
	if err == nil || !strings.Contains(err.Error(), "fc-toxiproxy") {
		t.Fatalf("err = %v", err)
	}
}

func TestObservabilityProfile(t *testing.T) {
	d := mustDesign(t, presetRaw(t, 1))
	render := func(obs bool) []stack.Service {
		o := renderOpts(t)
		o.Observability = obs
		svcs, err := Services(d, o)
		if err != nil {
			t.Fatal(err)
		}
		return svcs
	}
	on, off := render(true), render(false)
	lgtm := byName(t, on, "fc-lgtm")
	if lgtm.Kind != "otel-lgtm" || !reflect.DeepEqual(lgtm.Ports, []int{3000, 4318}) || lgtm.MemEstimateMiB != 1328 {
		t.Fatalf("fc-lgtm = %+v", lgtm)
	}
	if !lgtm.Hardened {
		t.Errorf("fc-lgtm is not hardened: %+v", lgtm)
	}
	for _, s := range on {
		if s.Kind != "checkout" && s.Kind != "payment" {
			continue
		}
		if s.Env["OTEL_EXPORTER_OTLP_ENDPOINT"] != "http://fc-lgtm:4318" || s.Env["OTEL_SERVICE_NAME"] != s.Name || s.DependsOn["fc-lgtm"] != "service_started" {
			t.Errorf("%s: env %v deps %v", s.Name, s.Env, s.DependsOn)
		}
	}
	for _, s := range off {
		if s.Name == "fc-lgtm" {
			t.Fatal("fc-lgtm present without observability")
		}
		for k := range s.Env {
			if strings.HasPrefix(k, "OTEL_") {
				t.Errorf("%s has %s without observability", s.Name, k)
			}
		}
	}
}

// Spec §5 Lean profile: a preset runs in about 5–7 GB on a 16 GB laptop, observability included.
func TestPresetsFitLeanProfile(t *testing.T) {
	for n := 1; n <= 8; n++ {
		for _, obs := range []bool{false, true} {
			o := renderOpts(t)
			o.Observability = obs
			svcs, err := Services(mustDesign(t, presetRaw(t, n)), o)
			if err != nil {
				t.Fatal(err)
			}
			total := preflight.HeadroomMiB
			for _, s := range svcs {
				total += s.MemEstimateMiB
			}
			if total > 7168 {
				t.Errorf("preset %d (observability %v) needs %d MiB, more than the 7168 MiB Lean profile", n, obs, total)
			}
		}
	}
}

func ownServices(t *testing.T, own OwnPostgres) []stack.Service {
	t.Helper()
	o := renderOpts(t)
	o.Own = &own
	svcs, err := Services(mustDesign(t, presetRaw(t, 1)), o)
	if err != nil {
		t.Fatal(err)
	}
	return svcs
}

func proxyUpstream(t *testing.T, tp stack.Service, name string) string {
	t.Helper()
	var proxies []struct{ Name, Upstream string }
	if err := json.Unmarshal([]byte(tp.Files[0].Content), &proxies); err != nil {
		t.Fatal(err)
	}
	for _, p := range proxies {
		if p.Name == name {
			return p.Upstream
		}
	}
	t.Fatalf("no proxy %q", name)
	return ""
}

func TestOwnInstanceRendersNoPostgres(t *testing.T) {
	svcs := ownServices(t, OwnPostgres{Addr: netip.MustParseAddr("127.0.0.1"), Port: 5432, Loopback: true})
	for _, s := range svcs {
		if s.Kind == "postgres" || len(s.Volumes) > 0 {
			t.Errorf("service %s (%s) must not render with an own instance", s.Name, s.Kind)
		}
	}
	tp := byName(t, svcs, "fc-toxiproxy")
	if got := proxyUpstream(t, tp, "stock_store-pg"); got != "host.docker.internal:5432" {
		t.Errorf("upstream = %q", got)
	}
	if !reflect.DeepEqual(tp.ExtraHosts, []string{"host.docker.internal:host-gateway"}) {
		t.Errorf("ExtraHosts = %v", tp.ExtraHosts)
	}
	if _, ok := byName(t, svcs, "checkout-1").DependsOn["pg"]; ok {
		t.Errorf("checkout still depends on the store: %v", byName(t, svcs, "checkout-1").DependsOn)
	}
}

func TestOwnInstancePrivateAddrUsedAsIs(t *testing.T) {
	svcs := ownServices(t, OwnPostgres{Addr: netip.MustParseAddr("10.0.0.7"), Port: 6543})
	tp := byName(t, svcs, "fc-toxiproxy")
	if got := proxyUpstream(t, tp, "stock_store-pg"); got != "10.0.0.7:6543" {
		t.Errorf("upstream = %q", got)
	}
	if len(tp.ExtraHosts) != 0 {
		t.Errorf("ExtraHosts = %v", tp.ExtraHosts)
	}
}

func TestOwnInstanceCheckoutDSN(t *testing.T) {
	const pw = "p@ss:w/rd?x" //nolint:gosec // test fixture, not a credential
	svcs := ownServices(t, OwnPostgres{Addr: netip.MustParseAddr("10.0.0.7"), Port: 6543, User: "us@er", Password: pw, Database: "my db", SSLMode: "require"})
	cfg, err := pgconn.ParseConfig(byName(t, svcs, "checkout-1").Env["FAILCRAFT_DSN"])
	if err != nil {
		t.Fatal(err)
	}
	if cfg.Host != "fc-toxiproxy" || cfg.Port != 15432 || cfg.User != "us@er" || cfg.Password != pw || cfg.Database != "my db" {
		t.Errorf("config = %s:%d %s %q %s", cfg.Host, cfg.Port, cfg.User, cfg.Password, cfg.Database)
	}
	if cfg.RuntimeParams["search_path"] != "failcraft_flashsale" || cfg.RuntimeParams["application_name"] != "failcraft-checkout" {
		t.Errorf("params = %v", cfg.RuntimeParams)
	}
	if cfg.TLSConfig == nil || len(cfg.Fallbacks) != 0 {
		t.Errorf("sslmode require not kept: tls=%v fallbacks=%d", cfg.TLSConfig, len(cfg.Fallbacks))
	}
	// An empty sslmode (not set by the checked DSN) means "prefer": TLS with a plain-text fallback.
	svcs = ownServices(t, OwnPostgres{Addr: netip.MustParseAddr("10.0.0.7"), Port: 6543, User: "u", Database: "d"})
	cfg, err = pgconn.ParseConfig(byName(t, svcs, "checkout-1").Env["FAILCRAFT_DSN"])
	if err != nil {
		t.Fatal(err)
	}
	if cfg.TLSConfig == nil || len(cfg.Fallbacks) != 1 {
		t.Errorf("prefer expected: tls=%v fallbacks=%d", cfg.TLSConfig, len(cfg.Fallbacks))
	}
}

func TestDockerCheckoutDSNHasApplicationName(t *testing.T) {
	cfg, err := pgconn.ParseConfig(byName(t, servicesOf(t, presetRaw(t, 1)), "checkout-1").Env["FAILCRAFT_DSN"])
	if err != nil {
		t.Fatal(err)
	}
	if cfg.RuntimeParams["application_name"] != "failcraft-checkout" || cfg.Host != "fc-toxiproxy" {
		t.Errorf("config = %s %v", cfg.Host, cfg.RuntimeParams)
	}
}

func TestRenderTargets(t *testing.T) {
	d := mustDesign(t, presetRaw(t, 1))
	for target, want := range map[string]string{"k8s": "target k8s needs a namespace", "nomad": `unknown target "nomad"`} {
		o := renderOpts(t)
		o.Target = target
		if _, err := Services(d, o); err == nil || err.Error() != want {
			t.Errorf("target %s: err = %v", target, err)
		}
	}
	o := renderOpts(t)
	o.Target = "docker"
	docker, err := Services(d, o)
	if err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(docker, servicesOf(t, presetRaw(t, 1))) {
		t.Error(`target "docker" differs from ""`)
	}
}

func TestRenderAsyncPayment(t *testing.T) {
	raw := setBox(t, presetRaw(t, 1), "pay", func(b map[string]any) {
		b["error_prob"] = 0.1
		b["unknown_outcome_prob"] = 0.2
		b["rate_limit_per_s"] = 50
		b["capture"] = map[string]any{"kind": "delayed", "after_ms": 1000, "auto_void_ms": 600000}
		b["pending"] = map[string]any{"kind": "on", "status_check": map[string]any{
			"first_after_ms": 60000, "interval_ms": 30000, "max_checks": 3,
		}}
		b["webhooks"] = map[string]any{"kind": "on"}
	})
	svcs := servicesOf(t, raw)
	pay := byName(t, svcs, "pay")
	p := jsonOf(t, []byte(pay.Env["FAILCRAFT_CONFIG"])).(map[string]any)
	if p["webhook_url"] != "http://lb:8080/webhooks/payments" || p["rate_limit_per_s"] != float64(50) ||
		p["error_prob"] != 0.1 || p["unknown_outcome_prob"] != 0.2 {
		t.Fatalf("fakepay options: %v", p)
	}
	if _, depends := pay.DependsOn["lb"]; depends {
		t.Fatal("fakepay must not depend on its webhook target")
	}
	c := jsonOf(t, []byte(byName(t, svcs, "checkout-1").Env["FAILCRAFT_CONFIG"])).(map[string]any)
	link := c["payment"].(map[string]any)
	if link["capture"] != "delayed" || link["capture_after_ms"] != float64(1000) ||
		!reflect.DeepEqual(link["status_check"], p["pending"].(map[string]any)["status_check"]) {
		t.Fatalf("checkout payment link: %v", link)
	}
}
