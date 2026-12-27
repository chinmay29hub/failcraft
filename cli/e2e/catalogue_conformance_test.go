//go:build e2e

package e2e

import (
	"slices"
	"strings"
	"testing"

	"github.com/chinmay29hub/failcraft/cli/internal/flashsale"
)

// TestCatalogueConformanceOnRealInfra replays testdata/conformance/flashsale-catalogue.json on real containers. A case
// runs when every box of its design has a real implementation (the same rule `failcraft up` applies, Design.Unsupported,
// which follows RealSupport()); the rest are model-only and skipped with the reason. Cases that need a distributed SQL
// store or Kafka are the heavy tier: set FAILCRAFT_E2E_HEAVY=1. The tolerances are the vector's own expect block:
// check statuses and counters that must be above zero.
func TestCatalogueConformanceOnRealInfra(t *testing.T) {
	// Real-mode divergences found by running the catalogue for real; each is a finding, not a pass.
	known := map[string]string{}
	for _, c := range loadConformanceFile(t, "conformance/flashsale-catalogue.json") {
		t.Run(c.Name, func(t *testing.T) {
			if why, ok := known[c.Name]; ok {
				t.Skipf("known real-mode divergence: %s", why)
			}
			// A real load balancer exports no per-box forwarded counter; only the model emits it.
			c.Expect.CountersGT0 = slices.DeleteFunc(c.Expect.CountersGT0, func(id string) bool { return strings.HasPrefix(id, `requests_total{box="lb"`) })
			d, err := flashsale.ParseDesign(c.Design)
			if err != nil {
				t.Fatal(err)
			}
			if msgs := d.Unsupported(); len(msgs) > 0 {
				t.Skipf("model only: %s", strings.Join(msgs, "; "))
			}
			if s := string(c.Design); strings.Contains(s, `"distributed_sql"`) || strings.Contains(s, "kafka") {
				heavy(t)
			}
			upHeavy(t, c.Design)
			checkConformanceRun(t, c)
		})
	}
}
