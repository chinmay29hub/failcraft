package calibrate

import (
	"encoding/json"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/profile"
)

// Apply returns a design with the profile's PostgreSQL settings applied.
func Apply(design json.RawMessage, p engine.Profile) (json.RawMessage, int, error) {
	return profile.Apply(design, p)
}
