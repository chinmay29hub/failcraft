package profile

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"reflect"
	"strconv"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
)

// Apply returns a design with the profile's HTTP hop time and its PostgreSQL settings (on every PostgreSQL box)
// applied.
func Apply(design json.RawMessage, p engine.Profile) (json.RawMessage, int, error) {
	if err := Validate(p); err != nil {
		return nil, 0, err
	}
	var doc map[string]any
	if err := decodeNumbers(design, &doc); err != nil {
		return nil, 0, fmt.Errorf("decode design: %w", err)
	}
	if doc == nil {
		return nil, 0, errors.New("design must be a JSON object")
	}
	var changed int
	if p.HTTPHopNS != nil {
		have := DefaultHTTPHopNS
		if n, ok := doc["http_hop_ns"].(json.Number); ok {
			have, _ = strconv.ParseUint(string(n), 10, 64) // a bad value fails the engine's own check
		}
		if have != *p.HTTPHopNS {
			doc["http_hop_ns"] = json.Number(strconv.FormatUint(*p.HTTPHopNS, 10))
			changed++
		}
	}
	if len(p.Components) > 0 {
		n, err := applyPostgres(doc, p.Components[0]) // Validate allows a single PostgreSQL component.
		if err != nil {
			return nil, 0, err
		}
		changed += n
	}
	if changed == 0 {
		return design, 0, nil
	}
	out, err := json.Marshal(doc)
	if err != nil {
		return nil, 0, err
	}
	return out, changed, nil
}

func applyPostgres(doc map[string]any, component engine.ComponentProfile) (int, error) {
	boxes, ok := doc["boxes"].([]any)
	if !ok {
		return 0, errors.New("design boxes must be an array")
	}
	times := map[string]any{}
	for field, raw := range map[string]json.RawMessage{"stmt_time": component.StmtTime, "commit_time": component.CommitTime} {
		if len(raw) == 0 {
			continue
		}
		var decoded any
		if err := decodeNumbers(raw, &decoded); err != nil {
			return 0, fmt.Errorf("decode profile %s: %w", field, err)
		}
		if decoded != nil {
			times[field] = decoded
		}
	}

	var changed int
	for i, v := range boxes {
		box, ok := v.(map[string]any)
		if !ok || box["kind"] != "postgres" {
			continue
		}
		for key, value := range times {
			if !reflect.DeepEqual(box[key], value) {
				box[key] = value
				changed++
			}
		}
		if component.CPUCoresCap != nil {
			count, _ := box["cpu_cores"].(json.Number)
			cores, err := strconv.ParseUint(string(count), 10, 32)
			if err != nil || cores == 0 {
				return 0, fmt.Errorf("PostgreSQL box %d cpu_cores must be a positive integer", i)
			}
			if cap := uint64(*component.CPUCoresCap); cores > cap {
				box["cpu_cores"] = json.Number(strconv.FormatUint(cap, 10))
				changed++
			}
		}
	}
	return changed, nil
}

func decodeNumbers(data []byte, target any) error {
	dec := json.NewDecoder(bytes.NewReader(data))
	dec.UseNumber()
	if err := dec.Decode(target); err != nil {
		return err
	}
	if err := dec.Decode(new(any)); !errors.Is(err, io.EOF) {
		return errors.New("expected one JSON value")
	}
	return nil
}
