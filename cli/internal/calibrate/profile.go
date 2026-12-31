package calibrate

import (
	"bytes"
	"crypto/rand"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"time"

	"github.com/chinmay29hub/failcraft/cli/internal/engine"
	"github.com/chinmay29hub/failcraft/cli/internal/profile"
)

const (
	MaxProfileBytes = 1 << 20
	profilesDir     = "profiles"
)

var errProfileLarge = errors.New("profile file is larger than 1 MiB")

func Parse(data []byte) (engine.Profile, error) {
	if len(data) > MaxProfileBytes {
		return engine.Profile{}, errProfileLarge
	}
	var p engine.Profile
	dec := json.NewDecoder(bytes.NewReader(data))
	dec.DisallowUnknownFields()
	if err := dec.Decode(&p); err != nil {
		return engine.Profile{}, err
	}
	if err := dec.Decode(new(any)); !errors.Is(err, io.EOF) {
		return engine.Profile{}, errors.New("profile must contain exactly one JSON object")
	}
	if err := Validate(p); err != nil {
		return engine.Profile{}, err
	}
	return p, nil
}

func Validate(p engine.Profile) error {
	return profile.Validate(p)
}

func Ref(p engine.Profile) engine.ProfileRef {
	return profile.Ref(p)
}

// Save replaces a profile atomically inside the private profiles directory.
func Save(home string, p engine.Profile) (string, error) {
	if err := Validate(p); err != nil {
		return "", err
	}
	if p.Components == nil {
		p.Components = []engine.ComponentProfile{}
	}
	data, err := json.MarshalIndent(p, "", "  ")
	if err != nil {
		return "", err
	}
	data = append(data, '\n')
	if len(data) > MaxProfileBytes {
		return "", errProfileLarge
	}

	root, err := openProfiles(home, true)
	if err != nil {
		return "", err
	}
	defer func() { _ = root.Close() }()
	tmp := ".profile-" + rand.Text() + ".tmp"
	f, err := root.OpenFile(tmp, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o600)
	if err != nil {
		return "", err
	}
	defer func() { _ = root.Remove(tmp) }()
	_, err = f.Write(data)
	if err == nil {
		err = f.Sync()
	}
	if err := errors.Join(err, f.Close()); err != nil {
		return "", err
	}
	name := p.ID + ".json"
	if err := root.Rename(tmp, name); err != nil {
		return "", err
	}
	return filepath.Join(home, profilesDir, name), nil
}

func openProfiles(home string, create bool) (*os.Root, error) {
	if create {
		if err := os.MkdirAll(home, 0o700); err != nil {
			return nil, err
		}
	}
	root, err := os.OpenRoot(home)
	if err != nil {
		return nil, err
	}
	defer func() { _ = root.Close() }()
	if create {
		if err := root.Mkdir(profilesDir, 0o700); err != nil && !errors.Is(err, fs.ErrExist) {
			return nil, err
		}
	}
	info, err := root.Lstat(profilesDir)
	if err != nil {
		return nil, err
	}
	if !info.IsDir() {
		return nil, errors.New("profiles must be a directory inside FAILCRAFT_HOME")
	}
	return root.OpenRoot(profilesDir)
}

func List(home string) ([]engine.Profile, error) {
	return listProfiles(home, nil)
}

func listProfiles(home string, onInvalid func(string, error)) ([]engine.Profile, error) {
	profiles := []engine.Profile{}
	root, err := openProfiles(home, false)
	if errors.Is(err, fs.ErrNotExist) {
		return profiles, nil
	}
	if err != nil {
		return nil, err
	}
	defer func() { _ = root.Close() }()
	entries, err := fs.ReadDir(root.FS(), ".")
	if err != nil {
		return nil, err
	}
	for _, entry := range entries {
		name := entry.Name()
		if !strings.HasSuffix(name, ".json") {
			continue
		}
		p, err := readProfile(root.Stat, root.Open, name)
		if err != nil {
			if onInvalid == nil {
				return nil, fmt.Errorf("profile %q: %w", name, err)
			}
			onInvalid(name, err)
			continue
		}
		profiles = append(profiles, p)
	}
	slices.SortFunc(profiles, func(a, b engine.Profile) int {
		x, _ := time.Parse(time.RFC3339, a.Created) // List only accepts validated profiles.
		y, _ := time.Parse(time.RFC3339, b.Created)
		if order := y.Compare(x); order != 0 {
			return order
		}
		return strings.Compare(a.ID, b.ID)
	})
	return profiles, nil
}

func Resolve(home, arg string, published []byte) (engine.Profile, error) {
	switch arg {
	case "", "auto":
		profiles, err := listProfiles(home, func(name string, err error) {
			_, _ = fmt.Fprintf(os.Stderr, "warning: skipping profile %q: %v\n", name, err)
		})
		if err != nil {
			return engine.Profile{}, err
		}
		for _, p := range profiles {
			if p.Source == "calibrated" {
				return p, nil
			}
		}
		return Parse(published)
	case "published":
		return Parse(published)
	}
	if profile.ValidID(arg) {
		p, err := resolveID(home, arg)
		if !errors.Is(err, fs.ErrNotExist) {
			return p, err
		}
	}
	if strings.HasSuffix(arg, ".json") {
		return readProfile(os.Stat, os.Open, arg)
	}
	if profiles, err := listProfiles(home, func(string, error) {}); err == nil { // the newest profile with this --name
		for _, p := range profiles {
			if p.Source == "calibrated" && p.Name == arg {
				return p, nil
			}
		}
	}
	return engine.Profile{}, fmt.Errorf("no profile %q: use auto, published, a profile name or id from failcraft calibrate, or a .json path", arg)
}

func resolveID(home, id string) (engine.Profile, error) {
	root, err := openProfiles(home, false)
	if err != nil {
		return engine.Profile{}, err
	}
	defer func() { _ = root.Close() }()
	return readProfile(root.Stat, root.Open, id+".json")
}

func readProfile(stat func(string) (fs.FileInfo, error), open func(string) (*os.File, error), name string) (engine.Profile, error) {
	info, err := stat(name)
	if err != nil {
		return engine.Profile{}, err
	}
	if !info.Mode().IsRegular() {
		return engine.Profile{}, errors.New("profile must be a regular file")
	}
	if info.Size() > MaxProfileBytes {
		return engine.Profile{}, errProfileLarge
	}
	f, err := open(name)
	if err != nil {
		return engine.Profile{}, err
	}
	defer func() { _ = f.Close() }()
	data, err := io.ReadAll(io.LimitReader(f, MaxProfileBytes+1))
	if err != nil {
		return engine.Profile{}, err
	}
	return Parse(data)
}
