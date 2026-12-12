package stack

import (
	"encoding/json"
	"reflect"
	"regexp"
	"strings"
	"testing"
)

func TestSecretsAreRandomHex(t *testing.T) {
	re := regexp.MustCompile(`^[0-9a-f]{32}$`)
	a, err := NewSecrets()
	if err != nil {
		t.Fatal(err)
	}
	b, err := NewSecrets()
	if err != nil {
		t.Fatal(err)
	}
	for _, s := range []string{a.PGSuper, a.PGApp, b.PGSuper, b.PGApp} {
		if !re.MatchString(s) {
			t.Errorf("%q is not 32 lowercase hex chars", s)
		}
	}
	if a == b || a.PGSuper == a.PGApp {
		t.Errorf("secrets repeat: %+v %+v", a, b)
	}
}

func TestDuplicateServiceNames(t *testing.T) {
	_, err := RenderCompose("p", []Service{{Name: "a", Image: "x"}, {Name: "a", Image: "y"}})
	if err == nil || !strings.Contains(err.Error(), `duplicate service "a"`) {
		t.Fatalf("err = %v", err)
	}
}

func TestExtraHostsRendered(t *testing.T) {
	render := func(s Service) string {
		b, err := RenderCompose("p", []Service{s})
		if err != nil {
			t.Fatal(err)
		}
		return string(b)
	}
	if got := render(Service{Name: "a", Image: "x", ExtraHosts: []string{"host.docker.internal:host-gateway"}}); !strings.Contains(got, `"extra_hosts": [
        "host.docker.internal:host-gateway"
      ]`) {
		t.Errorf("extra_hosts missing:\n%s", got)
	}
	if got := render(Service{Name: "a", Image: "x"}); strings.Contains(got, "extra_hosts") {
		t.Errorf("extra_hosts rendered when empty:\n%s", got)
	}
}

func TestCapAddRendered(t *testing.T) {
	b, err := RenderCompose("p", []Service{{Name: "a", Image: "x", Hardened: true, CapAdd: []string{"CHOWN", "SETUID"}}, {Name: "b", Image: "x", Hardened: true}})
	if err != nil {
		t.Fatal(err)
	}
	var doc struct {
		Services map[string]struct {
			CapAdd  []string `json:"cap_add"`
			CapDrop []string `json:"cap_drop"`
		} `json:"services"`
	}
	if err := json.Unmarshal(b, &doc); err != nil {
		t.Fatal(err)
	}
	if got := doc.Services["a"]; !reflect.DeepEqual(got.CapAdd, []string{"CHOWN", "SETUID"}) || !reflect.DeepEqual(got.CapDrop, []string{"ALL"}) {
		t.Errorf("a = %+v", got)
	}
	if got := doc.Services["b"]; got.CapAdd != nil {
		t.Errorf("cap_add rendered when empty: %+v", got)
	}
}

func TestComposeRefusesReplicas(t *testing.T) {
	if _, err := RenderCompose("p", []Service{{Name: "a", Image: "x", Replicas: 1}}); err != nil {
		t.Fatalf("replicas 1: %v", err)
	}
	_, err := RenderCompose("p", []Service{{Name: "a", Image: "x", Replicas: 2}})
	if err == nil || !strings.Contains(err.Error(), "replicas") {
		t.Fatalf("err = %v", err)
	}
}

func TestPlatformRendered(t *testing.T) {
	b, err := RenderCompose("p", []Service{
		{Name: "emu", Image: "x", Platform: "linux/amd64"},
		{Name: "nat", Image: "y"},
	})
	if err != nil {
		t.Fatal(err)
	}
	var doc struct {
		Services map[string]struct {
			Platform string `json:"platform"`
		} `json:"services"`
	}
	if err := json.Unmarshal(b, &doc); err != nil {
		t.Fatal(err)
	}
	if doc.Services["emu"].Platform != "linux/amd64" {
		t.Errorf("emu platform = %q, want linux/amd64", doc.Services["emu"].Platform)
	}
	if strings.Contains(string(b), `"nat": {`+"\n      "+`"image": "y",`+"\n      "+`"platform"`) {
		t.Errorf("unexpected platform on nat:\n%s", b)
	}
	// Verify empty Platform omits the field entirely from the native service JSON.
	var rawDoc struct {
		Services map[string]map[string]any `json:"services"`
	}
	if err := json.Unmarshal(b, &rawDoc); err != nil {
		t.Fatal(err)
	}
	if _, exists := rawDoc.Services["nat"]["platform"]; exists {
		t.Errorf("platform key present when empty: %+v", rawDoc.Services["nat"])
	}
}
