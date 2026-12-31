// Package profile validates and applies calibration profiles without stack or filesystem dependencies.
package profile

import (
	"errors"
	"fmt"
	"regexp"
	"time"
	"unicode/utf8"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
)

const idPattern = "^[a-z0-9][a-z0-9-]{0,63}$"

var idRE = regexp.MustCompile(idPattern)

// DefaultHTTPHopNS is what the engine charges per HTTP hop when a design sets no http_hop_ns; MaxHTTPHopNS is the
// engine's bound.
const DefaultHTTPHopNS, MaxHTTPHopNS uint64 = 1_000_000, 1_000_000_000

func ValidID(id string) bool { return idRE.MatchString(id) }

func Validate(p engine.Profile) error {
	switch {
	case p.SchemaVersion != 1:
		return fmt.Errorf("profile schema_version %d is not supported (want 1)", p.SchemaVersion)
	case p.Sim != "flashsale":
		return fmt.Errorf("profile is for sim %q, not \"flashsale\"", p.Sim)
	case !ValidID(p.ID):
		return fmt.Errorf("profile id %q must match %s", p.ID, idPattern)
	case p.Name == "" || utf8.RuneCountInString(p.Name) > 200:
		return errors.New("profile name must be 1–200 characters")
	case p.Source != "published" && p.Source != "calibrated":
		return fmt.Errorf("profile source %q must be \"published\" or \"calibrated\"", p.Source)
	}
	if _, err := time.Parse(time.RFC3339, p.Created); err != nil {
		return fmt.Errorf("profile created %q is not an RFC 3339 time", p.Created)
	}
	if p.HTTPHopNS != nil && *p.HTTPHopNS > MaxHTTPHopNS {
		return fmt.Errorf("http_hop_ns must be at most %d", MaxHTTPHopNS)
	}
	seen := make(map[string]bool, len(p.Components))
	for _, c := range p.Components {
		if c.Kind != "postgres" {
			return fmt.Errorf("unknown component kind %q", c.Kind)
		}
		if seen[c.Kind] {
			return fmt.Errorf("component %q appears twice", c.Kind)
		}
		seen[c.Kind] = true
		if c.CPUCoresCap != nil && *c.CPUCoresCap == 0 {
			return errors.New("cpu_cores_cap must be at least 1")
		}
	}
	return nil
}

func Ref(p engine.Profile) engine.ProfileRef {
	return engine.ProfileRef{ID: p.ID, Name: p.Name, Source: p.Source, Created: p.Created}
}
