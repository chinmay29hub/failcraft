package flashsale

import (
	"encoding/json"
	"slices"
	"strings"
	"testing"
)

func TestRenderAdmissionPaths(t *testing.T) {
	for _, tc := range []struct {
		name       string
		preset     int
		skip       string
		admission  string
		binary     string
		passFilter bool
	}{
		{"waiting room", 9, "cdn", "room", "/waitingroom", false},
		{"lottery chain", 10, "limiter", "lottery", "/lottery", true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			d := mustDesign(t, presetRaw(t, tc.preset))
			next := d.HTTPNext(tc.skip)
			d.Boxes = slices.DeleteFunc(d.Boxes, func(b Box) bool { return b.ID == tc.skip })
			d.Links = slices.DeleteFunc(d.Links, func(l Link) bool { return l.From == tc.skip })
			for i := range d.Links {
				if d.Links[i].To == tc.skip {
					d.Links[i].To = next
				}
			}
			svcs, err := Services(d, renderOpts(t))
			if err != nil {
				t.Fatal(err)
			}
			room := byName(t, svcs, tc.admission)
			if !slices.Equal(room.Command, []string{tc.binary}) || !room.Hardened || room.DependsOn["lb"] != healthy ||
				room.Env["FAILCRAFT_GATE_KEY"] != testSecrets.GateKey || !strings.Contains(room.Env["FAILCRAFT_CONFIG"], `"upstream":"http://lb:8080"`) {
				t.Fatalf("unexpected admission wiring for %s", tc.admission)
			}
			if tc.passFilter {
				filter := byName(t, svcs, "filter")
				if filter.DependsOn["lottery"] != healthy || !strings.Contains(filter.Env["FAILCRAFT_CONFIG"], `"upstream":"http://lottery:8080"`) {
					t.Fatal("bot filter does not route to the lottery")
				}
			}
			checkout := byName(t, svcs, "checkout-1")
			var cfg struct {
				Admission []string `json:"admission"`
			}
			if err := json.Unmarshal([]byte(checkout.Env["FAILCRAFT_CONFIG"]), &cfg); err != nil || !slices.Equal(cfg.Admission, []string{tc.admission}) ||
				checkout.Env["FAILCRAFT_GATE_KEY"] != testSecrets.GateKey {
				t.Fatalf("checkout admission = %v, err = %v", cfg.Admission, err)
			}
		})
	}
}

func TestUnsupportedGateReplicas(t *testing.T) {
	d := Design{Boxes: []Box{{ID: "wr", Kind: "waiting_room", Raw: json.RawMessage(`{"replicas":2}`)}}}
	want := "box wr: replicas > 1 needs shared admission state (simulation only)"
	if got := d.Unsupported(); !slices.Equal(got, []string{want}) {
		t.Fatalf("Unsupported() = %v, want %q", got, want)
	}
}
